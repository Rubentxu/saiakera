//! Bounded deterministic mesh generation (SAI-069).
//!
//! Every function here is a pure function of its descriptor: the
//! vertex order, index order and [`super::MeshId`] depend only on
//! the declared numbers. There is no randomness (hence no seed
//! field), no map iteration and no clock. Each generator
//! estimates its vertex/triangle counts analytically, checks the
//! estimate against the [`super::Budget`] before allocating, and
//! only then builds — an oversized request is an explicit
//! structured error, never a clamped or truncated mesh.
//!
//! The `*_with_context` entry points thread the SAI-048
//! [`crate::operation::OperationContext`] seam: one charge per
//! generated mesh, consulted before that mesh is built, so a
//! cancelled or exhausted composite publishes nothing (the caller
//! receives the error, never a partial `Vec`). The plain entry
//! points delegate with an unlimited context, mirroring the rest
//! of the library.
//!
//! General CSG is not offered here (deferred, out of scope):
//! composing solids boolean-wise would need guarantees this
//! bounded generator deliberately does not claim.

use super::{
    Budget, DEFAULT_SEGMENTS, DEGENERATE_GEOMETRY, GeometryError, INVALID_DIMENSION,
    INVALID_PROFILE, MIN_HOLE_CLEARANCE_M, Mesh, MeshData, Meter, Radian, ShapeDescriptor,
    TOTAL_BUDGET_EXCEEDED, UNSUPPORTED_HOLE_CUT, Vertex, content_id,
};
use crate::modules::transforms::Affine3;
use crate::operation::OperationContext;
use glam::{Mat3, Vec3, vec3};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::f32::consts::TAU;
use std::sync::Arc;

/// Mirrors a `Meter` field list as plain meters (descriptor
/// fields stay [`Meter`]; only mesh output is plain arrays).
fn meters(values: [Meter; 3]) -> [f32; 3] {
    [values[0].0, values[1].0, values[2].0]
}

fn idx(count: usize) -> u32 {
    u32::try_from(count).unwrap_or(u32::MAX)
}

fn push(vertices: &mut Vec<Vertex>, position: Vec3, normal: Vec3) -> u32 {
    let index = idx(vertices.len());
    vertices.push(Vertex {
        position: position.to_array(),
        normal: normal.normalize_or_zero().to_array(),
    });
    index
}

fn tri(indices: &mut Vec<u32>, a: u32, b: u32, c: u32) {
    indices.extend_from_slice(&[a, b, c]);
}

/// Analytic `(vertices, triangles)` estimate of a descriptor,
/// computed from its validated counts (saturating at `u32::MAX`
/// so an absurd estimate is rejected by the budget, not wrapped).
pub fn estimate(descriptor: &ShapeDescriptor) -> (u32, u32) {
    let sat = |v: u64| u32::try_from(v).unwrap_or(u32::MAX);
    match descriptor {
        ShapeDescriptor::Box { .. } => (24, 12),
        ShapeDescriptor::Sphere {
            segments, rings, ..
        }
        | ShapeDescriptor::Ellipsoid {
            segments, rings, ..
        } => {
            let (s, r) = (u64::from(*segments), u64::from(*rings));
            (sat(2 + (r - 1) * s), sat(2 * s * (r - 1)))
        }
        ShapeDescriptor::Capsule {
            length,
            segments,
            hemisphere_rings,
            ..
        } => {
            let (s, h) = (u64::from(*segments), u64::from(*hemisphere_rings));
            // Ring rows: both hemisphere equators, plus the far
            // equator row only when the cylinder band has length.
            let ring_rows = if length.0 == 0.0 { 2 * h - 1 } else { 2 * h };
            (sat(2 + ring_rows * s), sat(2 * s * ring_rows))
        }
        ShapeDescriptor::Cylinder { segments, .. } => {
            let s = u64::from(*segments);
            (sat(4 * s + 2), sat(4 * s))
        }
        ShapeDescriptor::Cone { segments, .. } => {
            let s = u64::from(*segments);
            (sat(2 * s + 2), sat(2 * s))
        }
        ShapeDescriptor::Frustum {
            radius_bottom,
            radius_top,
            segments,
            ..
        } => {
            let s = u64::from(*segments);
            let (has_b, has_t) = (radius_bottom.0 > 0.0, radius_top.0 > 0.0);
            let side_v: u64 = if has_b { s } else { 1 } + if has_t { s } else { 1 };
            let cap_v: u64 = if has_b { s + 1 } else { 0 } + if has_t { s + 1 } else { 0 };
            let side_t: u64 = if has_b && has_t { 2 * s } else { s };
            let cap_t: u64 = if has_b { s } else { 0 } + if has_t { s } else { 0 };
            (sat(side_v + cap_v), sat(side_t + cap_t))
        }
        ShapeDescriptor::IndexedMesh(data) => (
            sat(u64::try_from(data.vertices.len()).unwrap_or(u64::MAX)),
            sat(u64::try_from(data.indices.len() / 3).unwrap_or(u64::MAX)),
        ),
        ShapeDescriptor::Revolution { profile, segments } => {
            // One ring of `segments` vertices per radius-positive
            // profile point, one pole vertex per axis point; one
            // band per profile segment (the loop is closed), a
            // fan where a band meets a pole and nothing along an
            // axis segment (it revolves onto itself).
            let s = u64::from(*segments);
            let mut vertices: u64 = 0;
            let mut triangles: u64 = 0;
            let n = profile.len();
            for point in profile {
                vertices += if point[0].0 == 0.0 { 1 } else { s };
            }
            for i in 0..n {
                let a = profile[i][0].0 == 0.0;
                let b = profile[(i + 1) % n][0].0 == 0.0;
                triangles += match (a, b) {
                    (true, true) => 0,
                    (false, false) => 2 * s,
                    _ => s,
                };
            }
            (sat(vertices), sat(triangles))
        }
    }
}

/// Canonical descriptor bytes hashed into the [`super::MeshId`].
/// Serde field order is declaration order, so equal descriptors
/// hash equally on every platform (floats print via ryu).
fn descriptor_id(descriptor: &ShapeDescriptor) -> super::MeshId {
    let bytes = serde_json::to_vec(descriptor).expect("descriptor serialization is infallible");
    content_id(&bytes)
}

/// Generates the mesh of `descriptor` under `budget` and `ctx`.
pub fn generate_with_context(
    descriptor: &ShapeDescriptor,
    budget: &Budget,
    ctx: &OperationContext,
) -> Result<Mesh, GeometryError> {
    descriptor.validate()?;
    let (vertices, triangles) = estimate(descriptor);
    budget.check_estimate(vertices, triangles)?;
    ctx.charge(1)?;
    build_mesh(descriptor, budget)
}

/// Generates the mesh of `descriptor` under `budget` with an
/// unlimited operation context (the plain library entry point).
pub fn generate(descriptor: &ShapeDescriptor, budget: &Budget) -> Result<Mesh, GeometryError> {
    generate_with_context(descriptor, budget, &OperationContext::unlimited())
}

/// Validation, estimate and construction shared by every entry
/// point; the context charge stays with the caller.
fn build_mesh(descriptor: &ShapeDescriptor, budget: &Budget) -> Result<Mesh, GeometryError> {
    descriptor.validate()?;
    let (vertices, triangles) = estimate(descriptor);
    budget.check_estimate(vertices, triangles)?;
    let mut verts: Vec<Vertex> = Vec::with_capacity(vertices as usize);
    let mut indices: Vec<u32> = Vec::with_capacity(triangles as usize * 3);
    match descriptor {
        ShapeDescriptor::Box { size } => build_box(meters(*size), &mut verts, &mut indices),
        ShapeDescriptor::Sphere {
            radius,
            segments,
            rings,
        } => build_sphere(radius.0, *segments, *rings, &mut verts, &mut indices),
        ShapeDescriptor::Capsule {
            radius,
            length,
            segments,
            hemisphere_rings,
        } => build_capsule(
            radius.0,
            length.0,
            *segments,
            *hemisphere_rings,
            &mut verts,
            &mut indices,
        ),
        ShapeDescriptor::Cylinder {
            radius,
            height,
            segments,
        } => build_frustum(
            radius.0,
            radius.0,
            height.0,
            *segments,
            &mut verts,
            &mut indices,
        ),
        ShapeDescriptor::Cone {
            radius,
            height,
            segments,
        } => build_frustum(radius.0, 0.0, height.0, *segments, &mut verts, &mut indices),
        ShapeDescriptor::Frustum {
            radius_bottom,
            radius_top,
            height,
            segments,
        } => build_frustum(
            radius_bottom.0,
            radius_top.0,
            height.0,
            *segments,
            &mut verts,
            &mut indices,
        ),
        ShapeDescriptor::Ellipsoid {
            radii,
            segments,
            rings,
        } => build_ellipsoid(meters(*radii), *segments, *rings, &mut verts, &mut indices),
        ShapeDescriptor::IndexedMesh(data) => build_indexed(data, &mut verts, &mut indices)?,
        ShapeDescriptor::Revolution { profile, segments } => {
            build_revolution(profile, *segments, &mut verts, &mut indices)
        }
    }
    let mesh = Mesh {
        id: descriptor_id(descriptor),
        source: descriptor.kind_name(),
        vertices: verts,
        indices,
    };
    mesh.validate(budget)?;
    Ok(mesh)
}

/// Box: six flat faces in the order +X, -X, +Y, -Y, +Z, -Z, each
/// from an origin corner plus edge vectors `u`, `v` with
/// `u x v` = the outward normal, so both triangles face outward.
fn build_box(size: [f32; 3], verts: &mut Vec<Vertex>, indices: &mut Vec<u32>) {
    let [sx, sy, sz] = size;
    let (hx, hy, hz) = (sx * 0.5, sy * 0.5, sz * 0.5);
    let faces: [(Vec3, Vec3, Vec3); 6] = [
        (vec3(hx, -hy, -hz), vec3(0.0, sy, 0.0), vec3(0.0, 0.0, sz)),
        (vec3(-hx, -hy, -hz), vec3(0.0, 0.0, sz), vec3(0.0, sy, 0.0)),
        (vec3(-hx, hy, -hz), vec3(0.0, 0.0, sz), vec3(sx, 0.0, 0.0)),
        (vec3(-hx, -hy, -hz), vec3(sx, 0.0, 0.0), vec3(0.0, 0.0, sz)),
        (vec3(-hx, -hy, hz), vec3(sx, 0.0, 0.0), vec3(0.0, sy, 0.0)),
        (vec3(-hx, -hy, -hz), vec3(0.0, sy, 0.0), vec3(sx, 0.0, 0.0)),
    ];
    for (origin, u, v) in faces {
        let normal = u.cross(v).normalize_or_zero();
        let base = verts.len();
        for corner in [origin, origin + u, origin + u + v, origin + v] {
            push(verts, corner, normal);
        }
        let b = idx(base);
        tri(indices, b, b + 1, b + 2);
        tri(indices, b, b + 2, b + 3);
    }
}

/// One row of a surface of revolution, top to bottom: axis height,
/// ring radius and the meridian normal `(nr, ny)`. Radius zero is
/// a pole (single vertex); its `ny` is then ±1.
struct Row {
    y: f32,
    radius: f32,
    nr: f32,
    ny: f32,
}

/// Shared builder of sphere and capsule. Bands use
/// `(upper_j, upper_{j+1}, lower_j)` / `(upper_{j+1}, lower_{j+1},
/// lower_j)`; pole fans close the ends the same way a sphere
/// does. All windings were derived for outward faces in the
/// right-handed Y-up frame and are covered by volume tests.
fn build_revolve(rows: &[Row], segments: u32, verts: &mut Vec<Vertex>, indices: &mut Vec<u32>) {
    let s = segments as usize;
    let mut starts: Vec<u32> = Vec::with_capacity(rows.len());
    for row in rows {
        starts.push(idx(verts.len()));
        if row.radius == 0.0 {
            push(verts, vec3(0.0, row.y, 0.0), vec3(0.0, row.ny, 0.0));
        } else {
            for j in 0..s {
                let theta = TAU * j as f32 / segments as f32;
                let (sin, cos) = theta.sin_cos();
                push(
                    verts,
                    vec3(row.radius * cos, row.y, row.radius * sin),
                    vec3(row.nr * cos, row.ny, row.nr * sin),
                );
            }
        }
    }
    for (r, pair) in rows.windows(2).enumerate() {
        let (upper, lower) = (&pair[0], &pair[1]);
        let (ua, la) = (starts[r], starts[r + 1]);
        if upper.radius == 0.0 {
            // Top pole fan: (pole, next, current) faces outward.
            for j in 0..s {
                let j1 = (j + 1) % s;
                tri(indices, ua, la + idx(j1), la + idx(j));
            }
        } else if lower.radius == 0.0 {
            // Bottom pole fan: (pole, current, next).
            for j in 0..s {
                let j1 = (j + 1) % s;
                tri(indices, la, ua + idx(j), ua + idx(j1));
            }
        } else {
            for j in 0..s {
                let j1 = (j + 1) % s;
                let (a, b, c, d) = (ua + idx(j), ua + idx(j1), la + idx(j1), la + idx(j));
                tri(indices, a, b, d);
                tri(indices, b, c, d);
            }
        }
    }
}

fn build_sphere(
    radius: f32,
    segments: u32,
    rings: u32,
    verts: &mut Vec<Vertex>,
    indices: &mut Vec<u32>,
) {
    let mut rows = vec![Row {
        y: radius,
        radius: 0.0,
        nr: 0.0,
        ny: 1.0,
    }];
    for i in 1..rings {
        let phi = core::f32::consts::PI * i as f32 / rings as f32;
        let (sin, cos) = phi.sin_cos();
        rows.push(Row {
            y: radius * cos,
            radius: radius * sin,
            nr: sin,
            ny: cos,
        });
    }
    rows.push(Row {
        y: -radius,
        radius: 0.0,
        nr: 0.0,
        ny: -1.0,
    });
    build_revolve(&rows, segments, verts, indices);
}

fn build_capsule(
    radius: f32,
    length: f32,
    segments: u32,
    hemisphere_rings: u32,
    verts: &mut Vec<Vertex>,
    indices: &mut Vec<u32>,
) {
    let half = length * 0.5;
    let mut rows = vec![Row {
        y: half + radius,
        radius: 0.0,
        nr: 0.0,
        ny: 1.0,
    }];
    for j in 1..=hemisphere_rings {
        let phi = core::f32::consts::FRAC_PI_2 * j as f32 / hemisphere_rings as f32;
        let (sin, cos) = phi.sin_cos();
        rows.push(Row {
            y: half + radius * cos,
            radius: radius * sin,
            nr: sin,
            ny: cos,
        });
    }
    if length > 0.0 {
        rows.push(Row {
            y: -half,
            radius,
            nr: 1.0,
            ny: 0.0,
        });
    }
    for j in 1..hemisphere_rings {
        let phi = core::f32::consts::FRAC_PI_2
            + core::f32::consts::FRAC_PI_2 * j as f32 / hemisphere_rings as f32;
        let (sin, cos) = phi.sin_cos();
        rows.push(Row {
            y: -half + radius * cos,
            radius: radius * sin,
            nr: sin,
            ny: cos,
        });
    }
    rows.push(Row {
        y: -half - radius,
        radius: 0.0,
        nr: 0.0,
        ny: -1.0,
    });
    build_revolve(&rows, segments, verts, indices);
}

/// Closed profile turned about Y (SAI-164): the generalized
/// [`build_revolve`] for a loop instead of an open meridian.
/// Bands run from profile point `i` to `i + 1` (wrapping), so
/// the closing segment is the solid's one seam edge; a band
/// between two axis points revolves onto itself and emits
/// nothing, and a band meeting an axis point is a pole fan.
/// Winding follows the (profile, angle) parameter orientation
/// `(current, next_profile, next_angle)` /
/// `(next_profile, next_profile_next_angle, next_angle)`,
/// which faces outward for the validated counter-clockwise
/// profile. Vertex normals average the two adjacent meridian
/// edge normals `(dy, -dr)`; an axis vertex carries the axial
/// part of that average.
fn build_revolution(
    profile: &[[Meter; 2]],
    segments: u32,
    verts: &mut Vec<Vertex>,
    indices: &mut Vec<u32>,
) {
    let s = segments as usize;
    let n = profile.len();
    let points: Vec<(f32, f32)> = profile.iter().map(|p| (p[0].0, p[1].0)).collect();
    // Meridian outward normal of edge i (point i -> i+1).
    let edge_normal = |i: usize| -> (f32, f32) {
        let (r0, y0) = points[i];
        let (r1, y1) = points[(i + 1) % n];
        let (dr, dy) = (r1 - r0, y1 - y0);
        let len = dy.hypot(dr);
        if len > 0.0 {
            (dy / len, -dr / len)
        } else {
            (0.0, 0.0)
        }
    };
    let mut starts: Vec<u32> = Vec::with_capacity(n);
    for (i, &(radius, y)) in points.iter().enumerate() {
        starts.push(idx(verts.len()));
        let (prev, next) = (edge_normal((i + n - 1) % n), edge_normal(i));
        let (mut nr, mut ny) = (prev.0 + next.0, prev.1 + next.1);
        let len = nr.hypot(ny);
        if len > 0.0 {
            nr /= len;
            ny /= len;
        } else {
            (nr, ny) = next;
        }
        if radius == 0.0 {
            let axial = if ny < 0.0 { -1.0 } else { 1.0 };
            push(verts, vec3(0.0, y, 0.0), vec3(0.0, axial, 0.0));
        } else {
            for j in 0..s {
                let theta = TAU * j as f32 / segments as f32;
                let (sin, cos) = theta.sin_cos();
                push(
                    verts,
                    vec3(radius * cos, y, radius * sin),
                    vec3(nr * cos, ny, nr * sin),
                );
            }
        }
    }
    for i in 0..n {
        let i1 = (i + 1) % n;
        let (a_pole, b_pole) = (points[i].0 == 0.0, points[i1].0 == 0.0);
        let (ua, la) = (starts[i], starts[i1]);
        match (a_pole, b_pole) {
            (true, true) => {}
            (true, false) => {
                // Axis -> ring fan: (pole, ring_j, ring_{j+1}).
                for j in 0..s {
                    let j1 = (j + 1) % s;
                    tri(indices, ua, la + idx(j), la + idx(j1));
                }
            }
            (false, true) => {
                // Ring -> axis fan: (ring_j, pole, ring_{j+1}).
                for j in 0..s {
                    let j1 = (j + 1) % s;
                    tri(indices, ua + idx(j), la, ua + idx(j1));
                }
            }
            (false, false) => {
                for j in 0..s {
                    let j1 = (j + 1) % s;
                    let (a, b, c, d) = (ua + idx(j), la + idx(j), la + idx(j1), ua + idx(j1));
                    tri(indices, a, b, d);
                    tri(indices, b, c, d);
                }
            }
        }
    }
}

/// Ellipsoid: the sphere topology with per-axis radii; normals
/// are the implicit-surface gradient `(x/rx^2, y/ry^2, z/rz^2)`
/// normalized (the center-to-point direction is not the normal
/// unless the radii agree).
fn build_ellipsoid(
    radii: [f32; 3],
    segments: u32,
    rings: u32,
    verts: &mut Vec<Vertex>,
    indices: &mut Vec<u32>,
) {
    let [rx, ry, rz] = radii;
    let s = segments as usize;
    let pole_top = push(verts, vec3(0.0, ry, 0.0), vec3(0.0, 1.0, 0.0));
    let mut starts: Vec<u32> = Vec::with_capacity(rings as usize - 1);
    for i in 1..rings {
        starts.push(idx(verts.len()));
        let phi = core::f32::consts::PI * i as f32 / rings as f32;
        let (sin, cos) = phi.sin_cos();
        for j in 0..s {
            let theta = TAU * j as f32 / segments as f32;
            let (st, ct) = theta.sin_cos();
            let position = vec3(rx * sin * ct, ry * cos, rz * sin * st);
            let normal = vec3(sin * ct / rx, cos / ry, sin * st / rz);
            push(verts, position, normal);
        }
    }
    let pole_bottom = push(verts, vec3(0.0, -ry, 0.0), vec3(0.0, -1.0, 0.0));
    for j in 0..s {
        let j1 = idx((j + 1) % s);
        tri(indices, pole_top, starts[0] + j1, starts[0] + idx(j));
    }
    for band in 0..starts.len().saturating_sub(1) {
        let (ua, la) = (starts[band], starts[band + 1]);
        for j in 0..s {
            let j1 = idx((j + 1) % s);
            let (a, b, c, d) = (ua + idx(j), ua + j1, la + j1, la + idx(j));
            tri(indices, a, b, d);
            tri(indices, b, c, d);
        }
    }
    let last = *starts.last().expect("rings >= 2 keeps one ring row");
    for j in 0..s {
        let j1 = idx((j + 1) % s);
        tri(indices, pole_bottom, last + idx(j), last + j1);
    }
}

/// Cylinder, cone and frustum share this builder (a cone is a
/// frustum whose top radius is zero, a cylinder one whose radii
/// agree). Side normals use the meridian formula
/// `(h*cos, rb-rt, h*sin)` normalized — radial for a cylinder,
/// tilted for a cone. An apex vertex carries the average of its
/// side normals around the axis: `(0, ±1, 0)`. Caps duplicate the
/// rim vertices with flat ±Y normals.
fn build_frustum(
    radius_bottom: f32,
    radius_top: f32,
    height: f32,
    segments: u32,
    verts: &mut Vec<Vertex>,
    indices: &mut Vec<u32>,
) {
    let s = segments as usize;
    let yb = -height * 0.5;
    let yt = height * 0.5;
    let side_normal = |theta: f32| {
        let (sin, cos) = theta.sin_cos();
        vec3(height * cos, radius_bottom - radius_top, height * sin)
    };
    let ring = |verts: &mut Vec<Vertex>, radius: f32, y: f32| -> u32 {
        let start = idx(verts.len());
        for j in 0..s {
            let theta = TAU * j as f32 / segments as f32;
            let (sin, cos) = theta.sin_cos();
            push(
                verts,
                vec3(radius * cos, y, radius * sin),
                side_normal(theta),
            );
        }
        start
    };
    let has_b = radius_bottom > 0.0;
    let has_t = radius_top > 0.0;
    let bottom = if has_b {
        ring(verts, radius_bottom, yb)
    } else {
        push(verts, vec3(0.0, yb, 0.0), vec3(0.0, -1.0, 0.0))
    };
    let top = if has_t {
        ring(verts, radius_top, yt)
    } else {
        push(verts, vec3(0.0, yt, 0.0), vec3(0.0, 1.0, 0.0))
    };
    for j in 0..s {
        let j1 = idx((j + 1) % s);
        let jj = idx(j);
        match (has_b, has_t) {
            (true, true) => {
                // Bottom ring first: (a, d, b) / (b, d, c) face
                // outward (the mirror of the top-first revolve).
                let (a, b, c, d) = (bottom + jj, bottom + j1, top + j1, top + jj);
                tri(indices, a, d, b);
                tri(indices, b, d, c);
            }
            (true, false) => tri(indices, bottom + jj, top, bottom + j1),
            (false, true) => tri(indices, bottom, top + jj, top + j1),
            (false, false) => unreachable!("validation rejects two zero radii"),
        }
    }
    if has_b {
        let center = push(verts, vec3(0.0, yb, 0.0), vec3(0.0, -1.0, 0.0));
        let rim = idx(verts.len());
        for j in 0..s {
            let theta = TAU * j as f32 / segments as f32;
            let (sin, cos) = theta.sin_cos();
            push(
                verts,
                vec3(radius_bottom * cos, yb, radius_bottom * sin),
                vec3(0.0, -1.0, 0.0),
            );
        }
        for j in 0..s {
            let j1 = idx((j + 1) % s);
            tri(indices, center, rim + idx(j), rim + j1);
        }
    }
    if has_t {
        let center = push(verts, vec3(0.0, yt, 0.0), vec3(0.0, 1.0, 0.0));
        let rim = idx(verts.len());
        for j in 0..s {
            let theta = TAU * j as f32 / segments as f32;
            let (sin, cos) = theta.sin_cos();
            push(
                verts,
                vec3(radius_top * cos, yt, radius_top * sin),
                vec3(0.0, 1.0, 0.0),
            );
        }
        for j in 0..s {
            let j1 = idx((j + 1) % s);
            tri(indices, center, rim + j1, rim + idx(j));
        }
    }
}

/// Indexed mesh: caller positions and indices verbatim, normals
/// accumulated area-weighted in index order. A vertex reached by
/// no non-degenerate triangle has no defined normal and is an
/// explicit error. Winding is preserved exactly as declared.
fn build_indexed(
    data: &MeshData,
    verts: &mut Vec<Vertex>,
    indices: &mut Vec<u32>,
) -> Result<(), GeometryError> {
    let positions: Vec<Vec3> = data
        .vertices
        .iter()
        .map(|p| vec3(p[0].0, p[1].0, p[2].0))
        .collect();
    let mut normals = vec![Vec3::ZERO; positions.len()];
    for tri3 in data.indices.as_chunks::<3>().0.iter() {
        let (a, b, c) = (
            positions[tri3[0] as usize],
            positions[tri3[1] as usize],
            positions[tri3[2] as usize],
        );
        let face = (b - a).cross(c - a);
        normals[tri3[0] as usize] += face;
        normals[tri3[1] as usize] += face;
        normals[tri3[2] as usize] += face;
    }
    for (i, (position, normal)) in positions.iter().zip(normals.iter()).enumerate() {
        let length_sq = normal.length_squared();
        if !length_sq.is_finite() || length_sq == 0.0 {
            return Err(GeometryError::at(
                DEGENERATE_GEOMETRY,
                format!("vertex {i} is reached by no non-degenerate triangle"),
                format!("vertices[{i}]"),
            ));
        }
        push(verts, *position, *normal);
    }
    indices.extend_from_slice(&data.indices);
    Ok(())
}

// ---------------------------------------------------------------------
// Operations (AC3): rod between points, extrusion, repeat, mirror.
// General CSG stays out of scope (see the module docs); none of
// these operations combines solids boolean-wise.
// ---------------------------------------------------------------------

/// A rod between two declared points: a flat-capped cylinder of
/// `radius` (meters) whose cap centers are exactly `from` and
/// `to` (meters). The frame around the axis is deterministic:
/// the helper axis is the world axis least aligned with the rod
/// (ties break X, then Y, then Z), so equal inputs orient equal
/// rods identically.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RodBetweenPoints {
    /// Start point in meters (center of the first cap).
    pub from: [Meter; 3],
    /// End point in meters (center of the second cap).
    pub to: [Meter; 3],
    /// Rod radius in meters; finite and positive.
    pub radius: Meter,
    /// Segments around the axis.
    #[serde(default = "default_segments_local")]
    pub segments: u32,
}

fn default_segments_local() -> u32 {
    DEFAULT_SEGMENTS
}

impl RodBetweenPoints {
    /// Validates points, radius and tessellation.
    pub fn validate(&self) -> Result<(), GeometryError> {
        for (name, point) in [("from", self.from), ("to", self.to)] {
            for (k, component) in point.iter().enumerate() {
                if !component.0.is_finite() {
                    return Err(GeometryError::at(
                        INVALID_DIMENSION,
                        format!("{name}[{k}] must be finite, in meters"),
                        format!("{name}[{k}]"),
                    ));
                }
            }
        }
        if !(self.radius.0.is_finite() && self.radius.0 > 0.0) {
            return Err(GeometryError::at(
                INVALID_DIMENSION,
                "radius must be finite and positive, in meters",
                "radius",
            ));
        }
        if !(super::MIN_SEGMENTS..=super::MAX_SEGMENTS).contains(&self.segments) {
            return Err(GeometryError::at(
                super::INVALID_TESSELLATION,
                format!(
                    "segments must be between {} and {}",
                    super::MIN_SEGMENTS,
                    super::MAX_SEGMENTS
                ),
                "segments",
            ));
        }
        let axis = vec3(
            self.to[0].0 - self.from[0].0,
            self.to[1].0 - self.from[1].0,
            self.to[2].0 - self.from[2].0,
        );
        let length = axis.length();
        if !length.is_finite() || length == 0.0 {
            return Err(GeometryError::at(
                DEGENERATE_GEOMETRY,
                "the rod endpoints coincide or overflow; a rod needs two distinct finite points",
                "to",
            ));
        }
        Ok(())
    }
}

/// Generates the rod mesh under `budget` and `ctx` (one charge).
pub fn rod_between_points_with_context(
    rod: &RodBetweenPoints,
    budget: &Budget,
    ctx: &OperationContext,
) -> Result<Mesh, GeometryError> {
    rod.validate()?;
    let s = u64::from(rod.segments);
    let (vertices, triangles) = (
        u32::try_from(4 * s + 2).unwrap_or(u32::MAX),
        u32::try_from(4 * s).unwrap_or(u32::MAX),
    );
    budget.check_estimate(vertices, triangles)?;
    ctx.charge(1)?;
    let from = vec3(rod.from[0].0, rod.from[1].0, rod.from[2].0);
    let to = vec3(rod.to[0].0, rod.to[1].0, rod.to[2].0);
    let axis = to - from;
    let length = axis.length();
    let t = axis / length;
    // Helper = world axis least aligned with t (first wins ties),
    // u = helper x t, v = u x t: the frame (u, t, v) has
    // determinant +1, so winding and volume sign are preserved.
    let mut helper = Vec3::X;
    let mut best = t.x.abs();
    for candidate in [Vec3::Y, Vec3::Z] {
        let alignment = t.dot(candidate).abs();
        if alignment < best {
            best = alignment;
            helper = candidate;
        }
    }
    let u = helper.cross(t).normalize_or_zero();
    let v = u.cross(t);
    let mut local_verts: Vec<Vertex> = Vec::with_capacity(vertices as usize);
    let mut indices: Vec<u32> = Vec::with_capacity(triangles as usize * 3);
    build_frustum(
        rod.radius.0,
        rod.radius.0,
        length,
        rod.segments,
        &mut local_verts,
        &mut indices,
    );
    let mut verts: Vec<Vertex> = Vec::with_capacity(local_verts.len());
    for vertex in &local_verts {
        let p = vec3(vertex.position[0], vertex.position[1], vertex.position[2]);
        let n = vec3(vertex.normal[0], vertex.normal[1], vertex.normal[2]);
        let rotate = |x: Vec3| u * x.x + t * x.y + v * x.z;
        verts.push(Vertex {
            position: (from + rotate(p + vec3(0.0, length * 0.5, 0.0))).to_array(),
            normal: rotate(n).normalize_or_zero().to_array(),
        });
    }
    let bytes = serde_json::to_vec(rod).expect("rod serialization is infallible");
    let mesh = Mesh {
        id: content_id(&bytes),
        source: "rod",
        vertices: verts,
        indices,
    };
    mesh.validate(budget)?;
    Ok(mesh)
}

/// Generates the rod mesh under `budget` with an unlimited context.
pub fn rod_between_points(rod: &RodBetweenPoints, budget: &Budget) -> Result<Mesh, GeometryError> {
    rod_between_points_with_context(rod, budget, &OperationContext::unlimited())
}

/// Extrusion of a planar profile along +Y. The profile is a
/// counter-clockwise (seen from +Y, in the (x, z) plane),
/// convex polygon in meters; the bottom ring sits at `y = 0` and
/// the top ring at `y = depth` (meters), rotated by `twist`
/// (radians, about the profile centroid) when nonzero. Walls are
/// flat-shaded quads; caps are centroid fans — valid exactly
/// because the profile is required convex, and a non-convex or
/// clockwise profile is an explicit [`INVALID_PROFILE`] error
/// rather than a silently wrong solid.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ExtrudeProfile {
    /// Profile points `[x, z]` in meters, in declared order:
    /// counter-clockwise and convex (collinear consecutive
    /// points are allowed; coincident ones are not).
    pub profile: Vec<[Meter; 2]>,
    /// Extrusion length along +Y in meters; finite and positive.
    pub depth: Meter,
    /// Total twist of the top ring about Y, in radians.
    #[serde(default)]
    pub twist: Radian,
}

impl ExtrudeProfile {
    /// Validates depth, twist and the profile polygon (in `f64`
    /// so large coordinates do not overflow the area test).
    pub fn validate(&self) -> Result<(), GeometryError> {
        if !(self.depth.0.is_finite() && self.depth.0 > 0.0) {
            return Err(GeometryError::at(
                INVALID_DIMENSION,
                "depth must be finite and positive, in meters",
                "depth",
            ));
        }
        if !self.twist.is_finite() {
            return Err(GeometryError::at(
                INVALID_DIMENSION,
                "twist must be finite, in radians",
                "twist",
            ));
        }
        validate_convex_profile(&self.profile)
    }
}

/// Validates one counter-clockwise convex profile polygon in
/// the `(x, z)` plane — the shared profile rules of the straight
/// extrusion and the SAI-166 plate (bounded count, finite
/// points, no coincident neighbours, positive area, convex), in
/// `f64` so large coordinates do not overflow the area test.
fn validate_convex_profile(profile: &[[Meter; 2]]) -> Result<(), GeometryError> {
    let profile: Vec<(f64, f64)> = profile
        .iter()
        .map(|p| (f64::from(p[0].0), f64::from(p[1].0)))
        .collect();
    if profile.len() < 3 || profile.len() > super::MAX_PROFILE_POINTS {
        return Err(GeometryError::at(
            INVALID_PROFILE,
            format!(
                "the profile needs between 3 and {} points",
                super::MAX_PROFILE_POINTS
            ),
            "profile",
        ));
    }
    for (i, point) in profile.iter().enumerate() {
        if !point.0.is_finite() || !point.1.is_finite() {
            return Err(GeometryError::at(
                INVALID_PROFILE,
                format!("profile point {i} must be finite, in meters"),
                format!("profile[{i}]"),
            ));
        }
    }
    let n = profile.len();
    let mut area2 = 0.0f64;
    for i in 0..n {
        let (x0, z0) = profile[i];
        let (x1, z1) = profile[(i + 1) % n];
        if x0 == x1 && z0 == z1 {
            return Err(GeometryError::at(
                INVALID_PROFILE,
                format!("profile points {i} and {} coincide", (i + 1) % n),
                format!("profile[{i}]"),
            ));
        }
        area2 += x0 * z1 - x1 * z0;
    }
    if !area2.is_finite() || area2 == 0.0 {
        return Err(GeometryError::at(
            INVALID_PROFILE,
            "the profile has zero area",
            "profile",
        ));
    }
    if area2 < 0.0 {
        return Err(GeometryError::at(
            INVALID_PROFILE,
            "the profile must be counter-clockwise in the (x, z) plane (positive shoelace area)",
            "profile",
        ));
    }
    for i in 0..n {
        let (x0, z0) = profile[i];
        let (x1, z1) = profile[(i + 1) % n];
        let (x2, z2) = profile[(i + 2) % n];
        let cross = (x1 - x0) * (z2 - z1) - (z1 - z0) * (x2 - x1);
        if !cross.is_finite() || cross < 0.0 {
            return Err(GeometryError::at(
                INVALID_PROFILE,
                format!("the profile is not convex at point {}", (i + 1) % n),
                format!("profile[{}]", (i + 1) % n),
            ));
        }
    }
    Ok(())
}

/// Generates the extrusion mesh under `budget` and `ctx`.
pub fn extrude_profile_with_context(
    extrude: &ExtrudeProfile,
    budget: &Budget,
    ctx: &OperationContext,
) -> Result<Mesh, GeometryError> {
    extrude.validate()?;
    let n = u64::try_from(extrude.profile.len()).unwrap_or(u64::MAX);
    let (vertices, triangles) = (
        u32::try_from(6 * n + 2).unwrap_or(u32::MAX),
        u32::try_from(4 * n).unwrap_or(u32::MAX),
    );
    budget.check_estimate(vertices, triangles)?;
    ctx.charge(1)?;
    let points: Vec<(f32, f32)> = extrude.profile.iter().map(|p| (p[0].0, p[1].0)).collect();
    let count = points.len();
    let (mut cx, mut cz) = (0.0f32, 0.0f32);
    for &(x, z) in &points {
        cx += x;
        cz += z;
    }
    cx /= count as f32;
    cz /= count as f32;
    let (sin, cos) = extrude.twist.0.sin_cos();
    let top_point = |&(x, z): &(f32, f32)| {
        let (dx, dz) = (x - cx, z - cz);
        (cx + dx * cos - dz * sin, cz + dx * sin + dz * cos)
    };
    let depth = extrude.depth.0;
    let mut verts: Vec<Vertex> = Vec::with_capacity(vertices as usize);
    let mut indices: Vec<u32> = Vec::with_capacity(triangles as usize * 3);
    // Flat walls: four duplicated vertices per edge, normal the
    // normalized sum of both triangle normals of the quad.
    for i in 0..count {
        let a = points[i];
        let b = points[(i + 1) % count];
        let ta = top_point(&a);
        let tb = top_point(&b);
        let (ba, bb) = (vec3(a.0, 0.0, a.1), vec3(b.0, 0.0, b.1));
        let (tta, ttb) = (vec3(ta.0, depth, ta.1), vec3(tb.0, depth, tb.1));
        let normal = ((tta - ba).cross(bb - ba) + (tta - bb).cross(ttb - bb)).normalize_or_zero();
        if normal.length_squared() == 0.0 || !normal.is_finite() {
            return Err(GeometryError::at(
                DEGENERATE_GEOMETRY,
                format!("extrusion wall {i} is degenerate"),
                format!("profile[{i}]"),
            ));
        }
        let base = idx(verts.len());
        push(&mut verts, ba, normal);
        push(&mut verts, tta, normal);
        push(&mut verts, bb, normal);
        push(&mut verts, ttb, normal);
        tri(&mut indices, base, base + 1, base + 2);
        tri(&mut indices, base + 2, base + 1, base + 3);
    }
    // Bottom cap fan (centroid, i, i+1) faces -Y.
    let center_b = push(&mut verts, vec3(cx, 0.0, cz), vec3(0.0, -1.0, 0.0));
    let ring_b = idx(verts.len());
    for &(x, z) in &points {
        push(&mut verts, vec3(x, 0.0, z), vec3(0.0, -1.0, 0.0));
    }
    for i in 0..count {
        let j1 = idx((i + 1) % count);
        tri(&mut indices, center_b, ring_b + idx(i), ring_b + j1);
    }
    // Top cap fan (centroid, i+1, i) faces +Y.
    let center_t = push(&mut verts, vec3(cx, depth, cz), vec3(0.0, 1.0, 0.0));
    let ring_t = idx(verts.len());
    for point in &points {
        let tp = top_point(point);
        push(&mut verts, vec3(tp.0, depth, tp.1), vec3(0.0, 1.0, 0.0));
    }
    for i in 0..count {
        let j1 = idx((i + 1) % count);
        tri(&mut indices, center_t, ring_t + j1, ring_t + idx(i));
    }
    let bytes = serde_json::to_vec(extrude).expect("extrusion serialization is infallible");
    let mesh = Mesh {
        id: content_id(&bytes),
        source: "extrusion",
        vertices: verts,
        indices,
    };
    mesh.validate(budget)?;
    Ok(mesh)
}

/// Generates the extrusion mesh under `budget`, unlimited context.
pub fn extrude_profile(extrude: &ExtrudeProfile, budget: &Budget) -> Result<Mesh, GeometryError> {
    extrude_profile_with_context(extrude, budget, &OperationContext::unlimited())
}

// ---------------------------------------------------------------------
// Path sweep (SAI-165): a convex profile carried along a polyline
// path — the curved sibling of the straight extrusion above.
// ---------------------------------------------------------------------

/// Turn limit of one sweep path vertex, as the dot product of
/// the incoming and outgoing unit tangents: consecutive
/// tangents with `dot <= CUSP_DOT_LIMIT` (a turn of about
/// 178 degrees or more) form an unsupported cusp, where the
/// bisector ring tangent would collapse. Wider bends, any
/// inflection and near-vertical tangents are supported.
const CUSP_DOT_LIMIT: f64 = -0.999;

/// A profile swept along a polyline path (SAI-165): the curved
/// generalization of [`ExtrudeProfile`], for a rail that follows
/// a bend instead of a straight axis.
///
/// The profile is a counter-clockwise (seen from the path's
/// forward side) convex polygon in meters, in the frame plane
/// spanned by the ring normal `u` and binormal `v`. The path is
/// a polyline in meters; one ring is emitted per path point,
/// framed by parallel transport (see the module docs of the
/// sweep builder), so uneven resampling of the same polyline
/// keeps the same cross-section orientation and a bend never
/// flips the frame. `cap_ends` is the explicit end semantics
/// of the open rail: `true` (the default) closes both ends
/// with flat centroid fans perpendicular to the end tangents;
/// `false` leaves the tube open at both ends.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SweepProfile {
    /// Profile points `[u, v]` in meters, in declared order:
    /// counter-clockwise in the frame plane and convex
    /// (collinear consecutive points allowed; coincident ones
    /// are not). [`circle_profile`] builds the round case.
    pub profile: Vec<[Meter; 2]>,
    /// Path points `[x, y, z]` in meters, in travelled order:
    /// at least two finite points, no zero-length segment, no
    /// cusp (see [`SweepProfile::validate`]).
    pub path: Vec<[Meter; 3]>,
    /// Whether both rail ends are capped flat. Defaults to
    /// `true`: an open rail has explicit cap semantics, never
    /// an accidental hole.
    #[serde(default = "default_cap_ends")]
    pub cap_ends: bool,
}

fn default_cap_ends() -> bool {
    true
}

/// Segment lengths of a sweep path in `f64`, locating the
/// first defect: the point count, a non-finite component, or
/// the zero-length segment starting at `path[i]`.
fn sweep_segment_lengths(path: &[[Meter; 3]]) -> Result<Vec<f64>, GeometryError> {
    let n = path.len();
    if !(2..=super::MAX_PATH_POINTS).contains(&n) {
        return Err(GeometryError::at(
            INVALID_DIMENSION,
            format!(
                "the sweep path needs between 2 and {} points",
                super::MAX_PATH_POINTS
            ),
            "path",
        ));
    }
    let mut lengths = Vec::with_capacity(n - 1);
    for i in 0..n {
        for (k, component) in path[i].iter().enumerate() {
            if !component.0.is_finite() {
                return Err(GeometryError::at(
                    INVALID_DIMENSION,
                    format!("path point {i} component {k} must be finite, in meters"),
                    format!("path[{i}][{k}]"),
                ));
            }
        }
        if i + 1 < n {
            let dx = f64::from(path[i + 1][0].0) - f64::from(path[i][0].0);
            let dy = f64::from(path[i + 1][1].0) - f64::from(path[i][1].0);
            let dz = f64::from(path[i + 1][2].0) - f64::from(path[i][2].0);
            let length = dx.hypot(dy).hypot(dz);
            if !length.is_finite() || length == 0.0 {
                return Err(GeometryError::at(
                    DEGENERATE_GEOMETRY,
                    format!(
                        "path segment {i} (path[{i}] -> path[{}]) has zero length; \
                         remove the duplicated point or move it",
                        i + 1
                    ),
                    format!("path[{i}]"),
                ));
            }
            lengths.push(length);
        }
    }
    Ok(lengths)
}

/// Validates one sweep profile (the extrude rules in the frame
/// plane): bounded count, finite points, no coincident
/// neighbours, positive (counter-clockwise) area and convexity,
/// in `f64` so large coordinates cannot overflow the tests.
fn validate_sweep_profile(profile: &[[Meter; 2]]) -> Result<(), GeometryError> {
    let n = profile.len();
    if !(3..=super::MAX_PROFILE_POINTS).contains(&n) {
        return Err(GeometryError::at(
            INVALID_PROFILE,
            format!(
                "the sweep profile needs between 3 and {} points",
                super::MAX_PROFILE_POINTS
            ),
            "profile",
        ));
    }
    let mut points: Vec<(f64, f64)> = Vec::with_capacity(n);
    for (i, point) in profile.iter().enumerate() {
        if !point[0].0.is_finite() || !point[1].0.is_finite() {
            return Err(GeometryError::at(
                INVALID_PROFILE,
                format!("sweep profile point {i} must be finite, in meters"),
                format!("profile[{i}]"),
            ));
        }
        points.push((f64::from(point[0].0), f64::from(point[1].0)));
    }
    let mut area2 = 0.0f64;
    for i in 0..n {
        let (x0, y0) = points[i];
        let (x1, y1) = points[(i + 1) % n];
        if x0 == x1 && y0 == y1 {
            return Err(GeometryError::at(
                INVALID_PROFILE,
                format!("sweep profile points {i} and {} coincide", (i + 1) % n),
                format!("profile[{i}]"),
            ));
        }
        area2 += x0 * y1 - x1 * y0;
    }
    if !area2.is_finite() || area2 == 0.0 {
        return Err(GeometryError::at(
            INVALID_PROFILE,
            "the sweep profile has zero area",
            "profile",
        ));
    }
    if area2 < 0.0 {
        return Err(GeometryError::at(
            INVALID_PROFILE,
            "the sweep profile must be counter-clockwise in the (u, v) frame plane (positive shoelace area)",
            "profile",
        ));
    }
    for i in 0..n {
        let (x0, y0) = points[i];
        let (x1, y1) = points[(i + 1) % n];
        let (x2, y2) = points[(i + 2) % n];
        let cross = (x1 - x0) * (y2 - y1) - (y1 - y0) * (x2 - x1);
        if !cross.is_finite() || cross < 0.0 {
            return Err(GeometryError::at(
                INVALID_PROFILE,
                format!("the sweep profile is not convex at point {}", (i + 1) % n),
                format!("profile[{}]", (i + 1) % n),
            ));
        }
    }
    Ok(())
}

/// Unit tangent of path segment `i` in `f64` (the segment is
/// known non-zero once [`sweep_segment_lengths`] passed).
fn sweep_segment_tangent(path: &[[Meter; 3]], lengths: &[f64], i: usize) -> (f64, f64, f64) {
    let dx = f64::from(path[i + 1][0].0) - f64::from(path[i][0].0);
    let dy = f64::from(path[i + 1][1].0) - f64::from(path[i][1].0);
    let dz = f64::from(path[i + 1][2].0) - f64::from(path[i][2].0);
    (dx / lengths[i], dy / lengths[i], dz / lengths[i])
}

impl SweepProfile {
    /// Validates the profile polygon and the path: bounded
    /// counts, finite points, a counter-clockwise convex
    /// profile, no zero-length path segment (located at its
    /// start point) and no cusp — a vertex where the path
    /// turns back on itself (tangent dot at most
    /// [`CUSP_DOT_LIMIT`]) is an explicit error, never a
    /// collapsed ring.
    pub fn validate(&self) -> Result<(), GeometryError> {
        validate_sweep_profile(&self.profile)?;
        let lengths = sweep_segment_lengths(&self.path)?;
        for vertex in 1..self.path.len() - 1 {
            let incoming = sweep_segment_tangent(&self.path, &lengths, vertex - 1);
            let outgoing = sweep_segment_tangent(&self.path, &lengths, vertex);
            let dot = incoming.0 * outgoing.0 + incoming.1 * outgoing.1 + incoming.2 * outgoing.2;
            if !dot.is_finite() || dot <= CUSP_DOT_LIMIT {
                let degrees = if dot.is_finite() {
                    dot.clamp(-1.0, 1.0).acos().to_degrees()
                } else {
                    f64::NAN
                };
                return Err(GeometryError::at(
                    DEGENERATE_GEOMETRY,
                    format!(
                        "the sweep path cusps at path[{vertex}]: it turns {degrees:.1} degrees \
                         (tangent dot {dot:.6}), past the supported limit; round the bend \
                         with an intermediate point"
                    ),
                    format!("path[{vertex}]"),
                ));
            }
        }
        Ok(())
    }
}

/// Regular `segments`-gon of `radius` meters in the frame
/// plane (SAI-165): point `j` sits at angle `2 pi j / segments`
/// (counter-clockwise from the `u` axis), so the result passes
/// [`SweepProfile::validate`] as a rail profile — the round
/// case behind `circle(meters(r))` in the SDK.
pub fn circle_profile(radius: Meter, segments: u32) -> Result<Vec<[Meter; 2]>, GeometryError> {
    if !(radius.0.is_finite() && radius.0 > 0.0) {
        return Err(GeometryError::at(
            INVALID_DIMENSION,
            "radius must be finite and positive, in meters",
            "radius",
        ));
    }
    if !(super::MIN_SEGMENTS..=super::MAX_SEGMENTS).contains(&segments) {
        return Err(GeometryError::at(
            super::INVALID_TESSELLATION,
            format!(
                "segments must be between {} and {}",
                super::MIN_SEGMENTS,
                super::MAX_SEGMENTS
            ),
            "segments",
        ));
    }
    let mut profile = Vec::with_capacity(segments as usize);
    for j in 0..segments {
        let theta = TAU * j as f32 / segments as f32;
        let (sin, cos) = theta.sin_cos();
        profile.push([Meter(radius.0 * cos), Meter(radius.0 * sin)]);
    }
    Ok(profile)
}

/// One support station of a sweep layout (SAI-165): its index,
/// travelled arc distance in meters, interpolated position on
/// the path in meters and the unit tangent of the travelled
/// segment (the outgoing segment when the station lands
/// exactly on a path vertex other than the last).
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct SupportStation {
    /// Station index along the path (0-based).
    pub index: u32,
    /// Travelled distance from the path start, in meters.
    pub arc: Meter,
    /// Position on the path, in meters.
    pub position: [Meter; 3],
    /// Unit tangent of the travelled segment at the station.
    pub tangent: [f32; 3],
}

/// A support layout along one sweep path (SAI-165): stations at
/// travelled arcs `0, spacing, 2·spacing, …` up to the path
/// length, plus the exposed end remainder — the distance from
/// the last station to the path end, in `[0, spacing)`.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct SupportLayout {
    /// Support stations in travelled order.
    pub supports: Vec<SupportStation>,
    /// Total travelled path length in meters.
    pub total_length: Meter,
    /// Distance from the last support to the path end, meters.
    pub end_remainder: Meter,
}

/// Places supports by travelled distance along `path` at
/// `spacing` meters (SAI-165). The rule depends only on arc
/// length, never on how the path points are distributed:
/// resampling an equivalent path (extra or unevenly spaced
/// points on the same polyline) preserves every intended
/// support position within [`super::SUPPORT_SPACING_TOLERANCE_M`]
/// meters (arc arithmetic runs in `f64` over the declared
/// points). A spacing that would need more than
/// [`super::MAX_SUPPORTS`] stations is rejected before any
/// station is built, as is a zero-length path segment
/// (located at its start point).
pub fn support_layout(path: &[[Meter; 3]], spacing: Meter) -> Result<SupportLayout, GeometryError> {
    if !(spacing.0.is_finite() && spacing.0 > 0.0) {
        return Err(GeometryError::at(
            INVALID_DIMENSION,
            "spacing must be finite and positive, in meters",
            "spacing",
        ));
    }
    let lengths = sweep_segment_lengths(path)?;
    let mut cumulative: Vec<f64> = Vec::with_capacity(lengths.len() + 1);
    cumulative.push(0.0);
    for length in &lengths {
        cumulative.push(cumulative.last().unwrap() + length);
    }
    let total = *cumulative.last().unwrap();
    let step = f64::from(spacing.0);
    let ratio = total / step;
    if !ratio.is_finite() || ratio >= super::MAX_SUPPORTS as f64 {
        return Err(GeometryError::at(
            INVALID_DIMENSION,
            format!(
                "spacing {step} m over a {total:.6} m path needs more than {} supports; \
                 widen the spacing",
                super::MAX_SUPPORTS
            ),
            "spacing",
        ));
    }
    let last_index = ratio.floor() as u64;
    let mut supports = Vec::with_capacity((last_index + 1) as usize);
    let mut segment = 0usize;
    for index in 0..=last_index {
        let arc = ((index as f64) * step).min(total);
        while segment + 1 < lengths.len() && arc > cumulative[segment + 1] {
            segment += 1;
        }
        let t = ((arc - cumulative[segment]) / lengths[segment]).clamp(0.0, 1.0);
        let lerp = |k: usize| {
            f64::from(path[segment][k].0)
                + t * (f64::from(path[segment + 1][k].0) - f64::from(path[segment][k].0))
        };
        let tangent = sweep_segment_tangent(path, &lengths, segment);
        supports.push(SupportStation {
            index: u32::try_from(index).unwrap_or(u32::MAX),
            arc: Meter(arc as f32),
            position: [
                Meter(lerp(0) as f32),
                Meter(lerp(1) as f32),
                Meter(lerp(2) as f32),
            ],
            tangent: [tangent.0 as f32, tangent.1 as f32, tangent.2 as f32],
        });
    }
    let last_arc = (last_index as f64) * step;
    Ok(SupportLayout {
        supports,
        total_length: Meter(total as f32),
        end_remainder: Meter((total - last_arc.min(total)) as f32),
    })
}

/// Rotates `v` by the minimal arc from `from` to `to` (unit
/// vectors, never opposed — the cusp rule excludes that),
/// Rodrigues' formula about `from × to`.
fn sweep_rotate_arc(v: Vec3, from: Vec3, to: Vec3) -> Vec3 {
    let axis = from.cross(to);
    let sine = axis.length();
    if sine < 1e-8 {
        return v;
    }
    let k = axis / sine;
    let cosine = from.dot(to).clamp(-1.0, 1.0);
    let theta = cosine.acos();
    let (sin, cos) = theta.sin_cos();
    v * cos + k.cross(v) * sin + k * (k.dot(v) * (1.0 - cos))
}

/// One ring frame of a sweep: path centre, ring tangent (the
/// segment tangent at the ends, the bisector tangent at inner
/// vertices), and the parallel-transported normal/binormal
/// pair spanning the profile plane.
struct SweepFrame {
    center: Vec3,
    tangent: Vec3,
    normal: Vec3,
    binormal: Vec3,
}

/// Parallel-transport frames along the path (SAI-165). The
/// first normal is the world axis least aligned with the
/// first tangent (ties X, then Y, then Z — the rod rule)
/// projected into the ring plane, so a near-vertical start
/// tangent frames as deterministically as any other. Each
/// next normal is the previous one rotated by the minimal arc
/// between consecutive ring tangents (rotation-minimizing:
/// no twist is invented along straight runs, and an
/// inflection flips nothing because the tangent itself never
/// jumps). Extra collinear points on a segment therefore
/// reproduce its orientation exactly.
fn sweep_frames(path: &[[Meter; 3]], lengths: &[f64]) -> Vec<SweepFrame> {
    let segment_tangents: Vec<Vec3> = (0..lengths.len())
        .map(|i| {
            let t = sweep_segment_tangent(path, lengths, i);
            vec3(t.0 as f32, t.1 as f32, t.2 as f32).normalize_or_zero()
        })
        .collect();
    let ring_tangent = |vertex: usize| -> Vec3 {
        if vertex == 0 {
            segment_tangents[0]
        } else if vertex + 1 == segment_tangents.len() + 1 {
            *segment_tangents.last().unwrap()
        } else {
            (segment_tangents[vertex - 1] + segment_tangents[vertex]).normalize_or_zero()
        }
    };
    let mut frames: Vec<SweepFrame> = Vec::with_capacity(path.len());
    let mut normal = Vec3::ZERO;
    for (vertex, point) in path.iter().enumerate() {
        let tangent = ring_tangent(vertex);
        if vertex == 0 {
            let mut helper = Vec3::X;
            let mut best = tangent.x.abs();
            for candidate in [Vec3::Y, Vec3::Z] {
                let alignment = tangent.dot(candidate).abs();
                if alignment < best {
                    best = alignment;
                    helper = candidate;
                }
            }
            normal = (helper - tangent * helper.dot(tangent)).normalize_or_zero();
        } else {
            let previous = ring_tangent(vertex - 1);
            let rotated = sweep_rotate_arc(normal, previous, tangent);
            let projected = rotated - tangent * rotated.dot(tangent);
            normal = if projected.length_squared() > 1e-12 {
                projected.normalize_or_zero()
            } else {
                // Unreachable for a validated path (the rotated
                // normal stays perpendicular to the ring
                // tangent); keep the previous normal rather
                // than emit a zero frame.
                normal
            };
        }
        frames.push(SweepFrame {
            center: vec3(point[0].0, point[1].0, point[2].0),
            tangent,
            normal,
            binormal: tangent.cross(normal),
        });
    }
    frames
}

/// Analytic `(vertices, triangles)` of a sweep (saturating):
/// one profile ring per path point, plus per flat end cap a
/// duplicated rim and its centroid.
fn sweep_estimate(rings: usize, profile_points: usize, cap_ends: bool) -> (u32, u32) {
    let sat = |v: u64| u32::try_from(v).unwrap_or(u32::MAX);
    let (r, p) = (rings as u64, profile_points as u64);
    let caps = if cap_ends { 2 } else { 0 };
    (sat(r * p + caps * (p + 1)), sat((r - 1) * p * 2 + caps * p))
}

/// Builds the sweep mesh of a validated descriptor. Bands run
/// `(ring_j, ring_{j+1}, next_j)` / `(ring_{j+1}, next_{j+1},
/// next_j)` — outward for the counter-clockwise profile in
/// the right-handed `(normal, binormal, tangent)` frame; end
/// caps are centroid fans facing outward along the end
/// tangents (valid because the profile is convex).
fn build_sweep(
    sweep: &SweepProfile,
    verts: &mut Vec<Vertex>,
    indices: &mut Vec<u32>,
) -> Result<(), GeometryError> {
    let lengths = sweep_segment_lengths(&sweep.path)?;
    let frames = sweep_frames(&sweep.path, &lengths);
    let points: Vec<(f32, f32)> = sweep.profile.iter().map(|p| (p[0].0, p[1].0)).collect();
    let count = points.len();
    // Profile-plane vertex normals: average of the adjacent
    // edge outward normals `(dv, -du)`, like the revolution.
    let edge_normal = |i: usize| -> (f32, f32) {
        let (u0, v0) = points[i];
        let (u1, v1) = points[(i + 1) % count];
        let len = (v1 - v0).hypot(u1 - u0);
        if len > 0.0 {
            ((v1 - v0) / len, -(u1 - u0) / len)
        } else {
            (0.0, 0.0)
        }
    };
    let (mut cu, mut cv) = (0.0f32, 0.0f32);
    for &(u, v) in &points {
        cu += u;
        cv += v;
    }
    cu /= count as f32;
    cv /= count as f32;
    let profile_normals: Vec<(f32, f32)> = (0..count)
        .map(|i| {
            let prev = edge_normal((i + count - 1) % count);
            let next = edge_normal(i);
            let (nu, nv) = (prev.0 + next.0, prev.1 + next.1);
            let len = nu.hypot(nv);
            if len > 0.0 {
                (nu / len, nv / len)
            } else if next != (0.0, 0.0) {
                next
            } else {
                let (du, dv) = (points[i].0 - cu, points[i].1 - cv);
                let radial = du.hypot(dv);
                if radial > 0.0 {
                    (du / radial, dv / radial)
                } else {
                    (1.0, 0.0)
                }
            }
        })
        .collect();
    let mut starts: Vec<u32> = Vec::with_capacity(frames.len());
    for frame in &frames {
        starts.push(idx(verts.len()));
        for (j, &(u, v)) in points.iter().enumerate() {
            let (nu, nv) = profile_normals[j];
            push(
                verts,
                frame.center + frame.normal * u + frame.binormal * v,
                frame.normal * nu + frame.binormal * nv,
            );
        }
    }
    for band in 0..starts.len() - 1 {
        let (ua, la) = (starts[band], starts[band + 1]);
        for j in 0..count {
            let j1 = idx((j + 1) % count);
            let jj = idx(j);
            let (a, b, c, d) = (ua + jj, ua + j1, la + j1, la + jj);
            tri(indices, a, b, d);
            tri(indices, b, c, d);
        }
    }
    if sweep.cap_ends {
        // Start cap faces against the first tangent.
        let first = &frames[0];
        let center = verts.len();
        push(
            verts,
            first.center + first.normal * cu + first.binormal * cv,
            -first.tangent,
        );
        let rim = verts.len();
        for &(u, v) in &points {
            push(
                verts,
                first.center + first.normal * u + first.binormal * v,
                -first.tangent,
            );
        }
        for j in 0..count {
            let j1 = idx((j + 1) % count);
            tri(indices, idx(center), rim as u32 + j1, rim as u32 + idx(j));
        }
        // End cap faces along the last tangent.
        let last = frames.last().unwrap();
        let center = verts.len();
        push(
            verts,
            last.center + last.normal * cu + last.binormal * cv,
            last.tangent,
        );
        let rim = verts.len();
        for &(u, v) in &points {
            push(
                verts,
                last.center + last.normal * u + last.binormal * v,
                last.tangent,
            );
        }
        for j in 0..count {
            let j1 = idx((j + 1) % count);
            tri(indices, idx(center), rim as u32 + idx(j), rim as u32 + j1);
        }
    }
    Ok(())
}

/// Generates the sweep mesh under `budget` and `ctx` (one
/// charge, checked before building — a cancelled or
/// over-budget sweep publishes nothing).
pub fn sweep_profile_with_context(
    sweep: &SweepProfile,
    budget: &Budget,
    ctx: &OperationContext,
) -> Result<Mesh, GeometryError> {
    sweep.validate()?;
    let (vertices, triangles) =
        sweep_estimate(sweep.path.len(), sweep.profile.len(), sweep.cap_ends);
    budget.check_estimate(vertices, triangles)?;
    ctx.charge(1)?;
    let mut verts: Vec<Vertex> = Vec::with_capacity(vertices as usize);
    let mut indices: Vec<u32> = Vec::with_capacity(triangles as usize * 3);
    build_sweep(sweep, &mut verts, &mut indices)?;
    let bytes = serde_json::to_vec(sweep).expect("sweep serialization is infallible");
    let mesh = Mesh {
        id: content_id(&bytes),
        source: "sweep",
        vertices: verts,
        indices,
    };
    mesh.validate(budget)?;
    Ok(mesh)
}

/// Generates the sweep mesh under `budget`, unlimited context.
pub fn sweep_profile(sweep: &SweepProfile, budget: &Budget) -> Result<Mesh, GeometryError> {
    sweep_profile_with_context(sweep, budget, &OperationContext::unlimited())
}

// ---------------------------------------------------------------------
// Through-hole mounting plate (SAI-166): one circular hole cut
// clean through a planar convex extrusion. General solid
// booleans stay out of scope (see the module docs); this is the
// single bounded cut — a regular-polygon hole strictly inside
// the profile, opening through both caps.
//
// Cap triangulation — evaluation before choosing (SAI-166):
//
// * `earcutr` 0.4.3 — the Rust port of Mapbox's earcut
//   triangulation, hole-aware, ISC license, pure Rust over
//   itertools + num-traits (the maintained option downstream
//   crates such as `geo` build their triangulation on). CHOSEN.
// * `geo`/`spade` Delaunay triangulation (MIT/Apache-2.0) — a
//   far heavier transitive tree whose unconstrained/Steiner
//   capability this validated convex scope never uses; its
//   tie-breaking would still need the same area proof below.
// * An in-crate bridge + ear-clip — zero dependencies, but a
//   reinvention whose fragile part is exactly what this scope
//   allows: collinear consecutive profile points (legal in the
//   extrusion rules) make hand-rolled ear/containment
//   predicates easy to get silently wrong.
//
// License and portable build: earcutr ships under ISC
// (permissive; its notice travels with the crate), this crate's
// MIT OR Apache-2.0 terms are unchanged, and Cargo.lock gains
// only earcutr + itertools (num-traits and either were already
// locked). The crate is pure Rust with no build script and no
// C/system dependency, so the default build and the portable
// musl build compile it untouched; no feature gates it. The
// builder additionally proves the triangulation before
// publishing: the cap triangles' signed area must equal the
// profile area minus the hole-polygon area, or generation
// fails with `degenerate_geometry` — a wrong cap is an error,
// never a silent skin.
// ---------------------------------------------------------------------

/// The hole cut of a [`PlateWithHole`] (SAI-166). Only the
/// through cut is supported: a hole declared `Blind` is an
/// explicit [`UNSUPPORTED_HOLE_CUT`] rejection at its `depth`,
/// never approximated as through (and never as blind).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PlateHole {
    /// A circular hole cut clean through both plate faces:
    /// center `[x, z]` in meters in the profile plane, radius
    /// in meters and `segments` around the circle.
    Through {
        /// Hole center `[x, z]` in meters (profile plane).
        center: [Meter; 2],
        /// Hole radius in meters; finite and positive, and
        /// strictly inside the profile with more than
        /// [`MIN_HOLE_CLEARANCE_M`] of ligament to every edge.
        radius: Meter,
        /// Segments around the hole circle.
        #[serde(default = "default_segments_local")]
        segments: u32,
    },
    /// A blind hole stopping inside the plate. Declared so the
    /// rejection is located at the datum; never generated.
    Blind {
        /// Hole center `[x, z]` in meters (profile plane).
        center: [Meter; 2],
        /// Hole radius in meters.
        radius: Meter,
        /// Blind depth in meters (unsupported).
        depth: Meter,
        /// Segments around the hole circle.
        #[serde(default = "default_segments_local")]
        segments: u32,
    },
}

/// A planar convex plate with one circular through-hole
/// (SAI-166): the straight [`ExtrudeProfile`] solid minus the
/// declared through hole. The profile is the same
/// counter-clockwise convex polygon in meters in the `(x, z)`
/// plane, extruded from `y = 0` to `depth` (meters); the hole
/// axis is parallel to Y segment by segment, so the opening
/// traverses both faces and the solid stays one closed,
/// orientable component of genus one. There is no twist: a
/// twisted top ring would misalign the hole walls.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PlateWithHole {
    /// Profile points `[x, z]` in meters, in declared order:
    /// counter-clockwise and convex (the extrusion rules).
    pub profile: Vec<[Meter; 2]>,
    /// Plate thickness along +Y in meters; finite and positive.
    pub depth: Meter,
    /// The hole cut: through (supported) or blind (rejected).
    pub hole: PlateHole,
}

/// Area in square meters of the regular `segments`-gon of the
/// given radius (SAI-166): `(segments / 2) · r² · sin(2π /
/// segments)`, computed in `f64` from the declared values. This
/// is the declared polygonal tolerance of the through hole: the
/// generated plate volume equals `(profile area − this area) ·
/// depth` to floating-point rounding, and against the circular
/// `πr²` the polygon underestimates the hole by the factor
/// `sin(2π / segments) / (2π / segments)` (about 0.64 % of the
/// hole at 32 segments, vanishing as segments grow).
pub fn hole_polygon_area(radius: Meter, segments: u32) -> f64 {
    let m = f64::from(segments);
    let r = f64::from(radius.0);
    0.5 * m * r * r * (2.0 * core::f64::consts::PI / m).sin()
}

/// Distance in meters from point `p` to segment `ab`, in `f64`.
fn point_segment_distance(p: (f64, f64), a: (f64, f64), b: (f64, f64)) -> f64 {
    let (dx, dz) = (b.0 - a.0, b.1 - a.1);
    let length_sq = dx * dx + dz * dz;
    let t = if length_sq > 0.0 {
        (((p.0 - a.0) * dx + (p.1 - a.1) * dz) / length_sq).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let (qx, qz) = (a.0 + t * dx, a.1 + t * dz);
    (p.0 - qx).hypot(p.1 - qz)
}

impl PlateWithHole {
    /// Validates depth, the convex profile and the hole before
    /// any mesh is built: a blind cut is rejected at
    /// `hole.depth`, a non-finite center or an invalid radius at
    /// its datum, an out-of-range segment count at
    /// `hole.segments`, a center outside the profile at
    /// `hole.center`, and a hole that touches or crosses any
    /// profile edge (clearance at or below
    /// [`MIN_HOLE_CLEARANCE_M`]) at `hole.radius`, naming the
    /// edge — no coincident face, sliver ligament or silent
    /// skin is ever generated.
    pub fn validate(&self) -> Result<(), GeometryError> {
        if !(self.depth.0.is_finite() && self.depth.0 > 0.0) {
            return Err(GeometryError::at(
                INVALID_DIMENSION,
                "depth must be finite and positive, in meters",
                "depth",
            ));
        }
        validate_convex_profile(&self.profile)?;
        let (center, radius, segments) = match &self.hole {
            PlateHole::Through {
                center,
                radius,
                segments,
            } => (*center, *radius, *segments),
            PlateHole::Blind { depth, .. } => {
                return Err(GeometryError::at(
                    UNSUPPORTED_HOLE_CUT,
                    format!(
                        "a blind hole of depth {} m is not supported: plate holes cut \
                         clean through both faces; declare a through hole",
                        depth.0
                    ),
                    "hole.depth",
                ));
            }
        };
        for (k, component) in center.iter().enumerate() {
            if !component.0.is_finite() {
                return Err(GeometryError::at(
                    INVALID_DIMENSION,
                    format!("hole center component {k} must be finite, in meters"),
                    format!("hole.center[{k}]"),
                ));
            }
        }
        if !(radius.0.is_finite() && radius.0 > 0.0) {
            return Err(GeometryError::at(
                INVALID_DIMENSION,
                "hole radius must be finite and positive, in meters",
                "hole.radius",
            ));
        }
        if !(super::MIN_SEGMENTS..=super::MAX_SEGMENTS).contains(&segments) {
            return Err(GeometryError::at(
                super::INVALID_TESSELLATION,
                format!(
                    "hole segments must be between {} and {}",
                    super::MIN_SEGMENTS,
                    super::MAX_SEGMENTS
                ),
                "hole.segments",
            ));
        }
        let points: Vec<(f64, f64)> = self
            .profile
            .iter()
            .map(|p| (f64::from(p[0].0), f64::from(p[1].0)))
            .collect();
        let c = (f64::from(center[0].0), f64::from(center[1].0));
        let n = points.len();
        // Strictly inside a counter-clockwise convex polygon:
        // left of every directed edge.
        for i in 0..n {
            let a = points[i];
            let b = points[(i + 1) % n];
            let cross = (b.0 - a.0) * (c.1 - a.1) - (b.1 - a.1) * (c.0 - a.0);
            if !cross.is_finite() || cross <= 0.0 {
                return Err(GeometryError::at(
                    INVALID_DIMENSION,
                    format!(
                        "the hole center is outside the plate profile (edge {i}: profile[{i}] -> profile[{}])",
                        (i + 1) % n
                    ),
                    "hole.center",
                ));
            }
        }
        let r = f64::from(radius.0);
        for i in 0..n {
            let clearance = point_segment_distance(c, points[i], points[(i + 1) % n]) - r;
            if !clearance.is_finite() || clearance <= MIN_HOLE_CLEARANCE_M {
                return Err(GeometryError::at(
                    INVALID_DIMENSION,
                    format!(
                        "the hole touches or crosses profile edge {i} (profile[{i}] -> profile[{}]): clearance {clearance:.6} m must exceed {MIN_HOLE_CLEARANCE_M} m; move the center or shrink the radius",
                        (i + 1) % n
                    ),
                    "hole.radius",
                ));
            }
        }
        Ok(())
    }
}

/// Analytic `(vertices, triangles)` bound of a plate
/// (saturating): four flat-wall vertices per profile and hole
/// edge, one duplicated cap ring per face, and per cap at most
/// `profile + hole + 2` triangles — a safe upper bound on the
/// earcut triangulation (bridging a hole into the outer loop
/// duplicates two endpoints), checked against the budget
/// before anything is allocated.
fn plate_estimate(profile_points: usize, hole_segments: u32) -> (u32, u32) {
    let sat = |v: u64| u32::try_from(v).unwrap_or(u32::MAX);
    let ring = u64::try_from(profile_points).unwrap_or(u64::MAX) + u64::from(hole_segments);
    (sat(6 * ring), sat(2 * ring + 2 * (ring + 2)))
}

/// Signed area in the `(x, z)` plane of the hole polygon of a
/// validated through hole, in `f64` (negative: the hole ring is
/// generated clockwise, opposite the counter-clockwise profile).
fn plate_hole_area2(center: (f64, f64), radius: f64, segments: u32) -> f64 {
    let mut area2 = 0.0f64;
    let point = |j: u32| -> (f64, f64) {
        let phi = 2.0 * core::f64::consts::PI * f64::from(j) / f64::from(segments);
        (center.0 + radius * phi.cos(), center.1 - radius * phi.sin())
    };
    for j in 0..segments {
        let (x0, z0) = point(j);
        let (x1, z1) = point((j + 1) % segments);
        area2 += x0 * z1 - x1 * z0;
    }
    area2
}

/// Triangulates the annular caps of a validated plate with
/// earcutr and proves the result: the signed triangle area
/// must equal the profile area minus the hole-polygon area
/// (relative tolerance `1e-6`). Zero-area triangles (a
/// collinear profile point can produce one) are dropped; any
/// other mismatch — a missing triangle, an overlap, an
/// out-of-range index — is a `degenerate_geometry` error, so a
/// wrong cap can never publish as a silent skin. Returns
/// counter-clockwise triangles in the `(x, z)` plane over the
/// concatenated rings (`profile` then hole indices).
fn plate_cap_triangles(
    outer: &[(f32, f32)],
    center: (f64, f64),
    radius: f64,
    segments: u32,
) -> Result<Vec<[u32; 3]>, GeometryError> {
    let mut flat: Vec<f64> = Vec::with_capacity(2 * (outer.len() + segments as usize));
    for &(x, z) in outer {
        flat.push(f64::from(x));
        flat.push(f64::from(z));
    }
    let hole_point = |j: u32| -> (f64, f64) {
        let phi = 2.0 * core::f64::consts::PI * f64::from(j) / f64::from(segments);
        (center.0 + radius * phi.cos(), center.1 - radius * phi.sin())
    };
    for j in 0..segments {
        let (x, z) = hole_point(j);
        flat.push(x);
        flat.push(z);
    }
    let all: Vec<(f64, f64)> = flat
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| (pair[0], pair[1]))
        .collect();
    let raw = earcutr::earcut(&flat, &[outer.len()], 2).map_err(|error| {
        GeometryError::at(
            DEGENERATE_GEOMETRY,
            format!("the cap triangulation failed ({error}); no plate is published"),
            "hole",
        )
    })?;
    let mut triangles: Vec<[u32; 3]> = Vec::with_capacity(raw.len() / 3);
    let mut signed_area = 0.0f64;
    for tri in raw.as_chunks::<3>().0 {
        let mut corners = [0u32; 3];
        for (slot, index) in corners.iter_mut().zip(tri.iter()) {
            *slot = u32::try_from(*index).map_err(|_| {
                GeometryError::at(
                    DEGENERATE_GEOMETRY,
                    "the cap triangulation returned an out-of-range index; no plate is published",
                    "hole",
                )
            })?;
            if usize::try_from(*slot).unwrap_or(usize::MAX) >= all.len() {
                return Err(GeometryError::at(
                    DEGENERATE_GEOMETRY,
                    "the cap triangulation returned an out-of-range index; no plate is published",
                    "hole",
                ));
            }
        }
        let (a, b, c) = (
            all[corners[0] as usize],
            all[corners[1] as usize],
            all[corners[2] as usize],
        );
        let cross = (b.0 - a.0) * (c.1 - a.1) - (b.1 - a.1) * (c.0 - a.0);
        if cross == 0.0 {
            continue;
        }
        signed_area += cross * 0.5;
        triangles.push(corners);
    }
    // Orientation convention: counter-clockwise in (x, z) (the
    // bottom cap faces -Y with these, the top cap reverses).
    if signed_area < 0.0 {
        for tri in &mut triangles {
            tri.swap(1, 2);
        }
        signed_area = -signed_area;
    }
    let mut outer_area2 = 0.0f64;
    for i in 0..outer.len() {
        let (x0, z0) = all[i];
        let (x1, z1) = all[(i + 1) % outer.len()];
        outer_area2 += x0 * z1 - x1 * z0;
    }
    let expected = outer_area2 * 0.5 + plate_hole_area2(center, radius, segments) * 0.5;
    let tolerance = expected.abs() * 1e-6 + 1e-12;
    if !signed_area.is_finite() || (signed_area - expected).abs() > tolerance {
        return Err(GeometryError::at(
            DEGENERATE_GEOMETRY,
            format!(
                "the cap triangulation covers {signed_area} m^2 instead of the plate area {expected} m^2; no plate is published"
            ),
            "hole",
        ));
    }
    Ok(triangles)
}

/// Builds the plate mesh of a validated descriptor: flat outer
/// walls like the straight extrusion, flat hole walls from the
/// clockwise hole ring (their normals point into the void,
/// away from the solid), and both caps from the proven earcut
/// triangulation — counter-clockwise in `(x, z)` on the bottom
/// face (`-Y`), reversed on the top face (`+Y`). Cap vertices
/// are duplicated per face with flat normals, like the
/// extrusion caps.
fn build_plate(
    plate: &PlateWithHole,
    verts: &mut Vec<Vertex>,
    indices: &mut Vec<u32>,
) -> Result<(), GeometryError> {
    let (center, radius, segments) = match &plate.hole {
        PlateHole::Through {
            center,
            radius,
            segments,
        } => (*center, *radius, *segments),
        PlateHole::Blind { .. } => unreachable!("validation rejects blind holes"),
    };
    let outer: Vec<(f32, f32)> = plate.profile.iter().map(|p| (p[0].0, p[1].0)).collect();
    let hole: Vec<(f32, f32)> = (0..segments)
        .map(|j| {
            let theta = TAU * j as f32 / segments as f32;
            let (sin, cos) = theta.sin_cos();
            (center[0].0 + radius.0 * cos, center[1].0 - radius.0 * sin)
        })
        .collect();
    let depth = plate.depth.0;
    let wall = |ring: &[(f32, f32)],
                verts: &mut Vec<Vertex>,
                indices: &mut Vec<u32>|
     -> Result<(), GeometryError> {
        let count = ring.len();
        for i in 0..count {
            let (ax, az) = ring[i];
            let (bx, bz) = ring[(i + 1) % count];
            let (ba, bb) = (vec3(ax, 0.0, az), vec3(bx, 0.0, bz));
            let (tta, ttb) = (vec3(ax, depth, az), vec3(bx, depth, bz));
            let normal =
                ((tta - ba).cross(bb - ba) + (tta - bb).cross(ttb - bb)).normalize_or_zero();
            if normal.length_squared() == 0.0 || !normal.is_finite() {
                return Err(GeometryError::at(
                    DEGENERATE_GEOMETRY,
                    format!("plate wall {i} is degenerate"),
                    "profile",
                ));
            }
            let base = idx(verts.len());
            push(verts, ba, normal);
            push(verts, tta, normal);
            push(verts, bb, normal);
            push(verts, ttb, normal);
            tri(indices, base, base + 1, base + 2);
            tri(indices, base + 2, base + 1, base + 3);
        }
        Ok(())
    };
    wall(&outer, verts, indices)?;
    wall(&hole, verts, indices)?;
    let triangles = plate_cap_triangles(
        &outer,
        (f64::from(center[0].0), f64::from(center[1].0)),
        f64::from(radius.0),
        segments,
    )?;
    let ring_points: Vec<(f32, f32)> = outer.iter().chain(hole.iter()).copied().collect();
    let bottom = idx(verts.len());
    for &(x, z) in &ring_points {
        push(verts, vec3(x, 0.0, z), vec3(0.0, -1.0, 0.0));
    }
    for tri3 in &triangles {
        tri(
            indices,
            bottom + tri3[0],
            bottom + tri3[1],
            bottom + tri3[2],
        );
    }
    let top = idx(verts.len());
    for &(x, z) in &ring_points {
        push(verts, vec3(x, depth, z), vec3(0.0, 1.0, 0.0));
    }
    for tri3 in &triangles {
        tri(indices, top + tri3[0], top + tri3[2], top + tri3[1]);
    }
    Ok(())
}

/// Generates the plate mesh under `budget` and `ctx` (one
/// charge, checked before building — a cancelled or
/// over-budget plate publishes nothing).
pub fn plate_with_hole_with_context(
    plate: &PlateWithHole,
    budget: &Budget,
    ctx: &OperationContext,
) -> Result<Mesh, GeometryError> {
    plate.validate()?;
    let segments = match &plate.hole {
        PlateHole::Through { segments, .. } => *segments,
        PlateHole::Blind { .. } => unreachable!("validation rejects blind holes"),
    };
    let (vertices, triangles) = plate_estimate(plate.profile.len(), segments);
    budget.check_estimate(vertices, triangles)?;
    ctx.charge(1)?;
    let mut verts: Vec<Vertex> = Vec::with_capacity(vertices as usize);
    let mut indices: Vec<u32> = Vec::with_capacity(triangles as usize * 3);
    build_plate(plate, &mut verts, &mut indices)?;
    let bytes = serde_json::to_vec(plate).expect("plate serialization is infallible");
    let mesh = Mesh {
        id: content_id(&bytes),
        source: "plate_with_hole",
        vertices: verts,
        indices,
    };
    mesh.validate(budget)?;
    Ok(mesh)
}

/// Generates the plate mesh under `budget`, unlimited context.
pub fn plate_with_hole(plate: &PlateWithHole, budget: &Budget) -> Result<Mesh, GeometryError> {
    plate_with_hole_with_context(plate, budget, &OperationContext::unlimited())
}

/// Repeats a descriptor's mesh along a regular step: copy `i`
/// (0-based) is translated by `step * i` (meters), with a
/// deterministic id from the base id, the copy index and the step
/// bits. Expansion is bounded before anything is copied: the
/// count is capped ([`super::MAX_REPEAT_COUNT`]) and the summed
/// triangles must fit [`Budget::max_total_triangles`]. The first
/// copy charges the base generation; each extra copy charges one
/// more unit through `ctx`, consulted before that copy is made,
/// so a cancelled repeat returns the error and no partial `Vec`.
pub fn repeat_with_context(
    descriptor: &ShapeDescriptor,
    step: [Meter; 3],
    count: u32,
    budget: &Budget,
    ctx: &OperationContext,
) -> Result<Vec<Mesh>, GeometryError> {
    descriptor.validate()?;
    for (k, component) in step.iter().enumerate() {
        if !component.0.is_finite() {
            return Err(GeometryError::at(
                INVALID_DIMENSION,
                format!("step[{k}] must be finite, in meters"),
                format!("step[{k}]"),
            ));
        }
    }
    if count == 0 || count > super::MAX_REPEAT_COUNT {
        return Err(GeometryError::at(
            INVALID_DIMENSION,
            format!("count must be between 1 and {}", super::MAX_REPEAT_COUNT),
            "count",
        ));
    }
    let (vertices, triangles) = estimate(descriptor);
    budget.check_estimate(vertices, triangles)?;
    let total = u64::from(triangles) * u64::from(count);
    if total > u64::from(budget.max_total_triangles) {
        return Err(GeometryError::new(
            TOTAL_BUDGET_EXCEEDED,
            format!(
                "{count} copies of {triangles} triangles need {total} and the total budget allows {}",
                budget.max_total_triangles
            ),
        ));
    }
    let base = build_mesh(descriptor, budget)?;
    let mut copies: Vec<Mesh> = Vec::with_capacity(count as usize);
    for i in 0..count {
        ctx.charge(1)?;
        let offset = vec3(
            step[0].0 * i as f32,
            step[1].0 * i as f32,
            step[2].0 * i as f32,
        );
        let mut vertices2: Vec<Vertex> = Vec::with_capacity(base.vertices.len());
        for vertex in &base.vertices {
            let p = vec3(vertex.position[0], vertex.position[1], vertex.position[2]) + offset;
            vertices2.push(Vertex {
                position: p.to_array(),
                normal: vertex.normal,
            });
        }
        let mut id_bytes: Vec<u8> = Vec::with_capacity(64 + 4 + 12);
        id_bytes.extend_from_slice(base.id.as_str().as_bytes());
        id_bytes.extend_from_slice(&i.to_le_bytes());
        for component in step {
            id_bytes.extend_from_slice(&component.0.to_bits().to_le_bytes());
        }
        copies.push(Mesh {
            id: content_id(&id_bytes),
            source: base.source,
            vertices: vertices2,
            indices: base.indices.clone(),
        });
    }
    Ok(copies)
}

/// Repeats a descriptor's mesh along `step`, unlimited context.
pub fn repeat(
    descriptor: &ShapeDescriptor,
    step: [Meter; 3],
    count: u32,
    budget: &Budget,
) -> Result<Vec<Mesh>, GeometryError> {
    repeat_with_context(
        descriptor,
        step,
        count,
        budget,
        &OperationContext::unlimited(),
    )
}

/// One shared-prototype repetition (SAI-167): the single
/// resident prototype mesh plus one placement affine per
/// copy. Copy `i` is `transforms[i]` applied to the
/// prototype — the offset lives in the transform exactly
/// once, never baked into a per-copy vertex array.
#[derive(Clone, Debug)]
pub struct SharedRepeat {
    /// The one resident prototype, built once and shared by
    /// every copy (`Arc` identity is the sharing evidence).
    pub prototype: Arc<Mesh>,
    /// Placement affine per copy, in copy order: pure
    /// translations `step * i` for the linear repeat.
    pub transforms: Vec<Affine3>,
}

/// Shared-prototype form of [`repeat_with_context`]
/// (SAI-167): same validation, same logical-total budget
/// and same per-copy context charges as the expanded
/// repeat — one charge per copy, consulted before that
/// copy's transform is produced, so a cancelled shared
/// repeat returns the error and no partial result — but
/// the prototype mesh is built once and retained under
/// [`Arc`], and each copy is only its affine. The logical
/// expansion (`prototype triangles × count`) is rejected
/// over [`Budget::max_total_triangles`] exactly as the
/// expanded form rejects it: sharing residency never
/// admits a logically larger scene.
pub fn repeat_shared_with_context(
    descriptor: &ShapeDescriptor,
    step: [Meter; 3],
    count: u32,
    budget: &Budget,
    ctx: &OperationContext,
) -> Result<SharedRepeat, GeometryError> {
    descriptor.validate()?;
    for (k, component) in step.iter().enumerate() {
        if !component.0.is_finite() {
            return Err(GeometryError::at(
                INVALID_DIMENSION,
                format!("step[{k}] must be finite, in meters"),
                format!("step[{k}]"),
            ));
        }
    }
    if count == 0 || count > super::MAX_REPEAT_COUNT {
        return Err(GeometryError::at(
            INVALID_DIMENSION,
            format!("count must be between 1 and {}", super::MAX_REPEAT_COUNT),
            "count",
        ));
    }
    let (vertices, triangles) = estimate(descriptor);
    budget.check_estimate(vertices, triangles)?;
    let total = u64::from(triangles) * u64::from(count);
    if total > u64::from(budget.max_total_triangles) {
        return Err(GeometryError::new(
            TOTAL_BUDGET_EXCEEDED,
            format!(
                "{count} copies of {triangles} triangles need {total} and the total budget allows {}",
                budget.max_total_triangles
            ),
        ));
    }
    let base = build_mesh(descriptor, budget)?;
    let mut transforms: Vec<Affine3> = Vec::with_capacity(count as usize);
    for i in 0..count {
        ctx.charge(1)?;
        transforms.push(Affine3 {
            linear: Mat3::IDENTITY,
            translation: vec3(
                step[0].0 * i as f32,
                step[1].0 * i as f32,
                step[2].0 * i as f32,
            ),
        });
    }
    Ok(SharedRepeat {
        prototype: Arc::new(base),
        transforms,
    })
}

/// Shared-prototype repeat along `step`, unlimited
/// context (SAI-167).
pub fn repeat_shared(
    descriptor: &ShapeDescriptor,
    step: [Meter; 3],
    count: u32,
    budget: &Budget,
) -> Result<SharedRepeat, GeometryError> {
    repeat_shared_with_context(
        descriptor,
        step,
        count,
        budget,
        &OperationContext::unlimited(),
    )
}

/// Coordinate plane of a [`mirror`]: reflection through the
/// origin plane perpendicular to this axis.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum MirrorAxis {
    /// Reflect x (positions and normals), keep y and z.
    X,
    /// Reflect y, keep x and z.
    Y,
    /// Reflect z, keep x and y.
    Z,
}
impl MirrorAxis {
    /// Stable wire name of the axis.
    pub fn name(self) -> &'static str {
        match self {
            Self::X => "x",
            Self::Y => "y",
            Self::Z => "z",
        }
    }
    fn flip(self, value: [f32; 3]) -> [f32; 3] {
        match self {
            Self::X => [-value[0], value[1], value[2]],
            Self::Y => [value[0], -value[1], value[2]],
            Self::Z => [value[0], value[1], -value[2]],
        }
    }
}

/// Mirrors a validated mesh across the origin plane of `axis`.
/// Reflection alone would reverse every winding, so each
/// triangle's last two corners swap: the copy faces outward
/// again (signed volume flips once with the geometry, never
/// twice). The copy gets a deterministic id from the base id,
/// the marker `mirror` and the axis; mirroring twice returns the
/// original bytes under a third id, bit for bit (sign flips are
/// exact in IEEE 754).
pub fn mirror(mesh: &Mesh, axis: MirrorAxis, budget: &Budget) -> Result<Mesh, GeometryError> {
    mesh.validate(budget)?;
    let vertices: Vec<Vertex> = mesh
        .vertices
        .iter()
        .map(|vertex| Vertex {
            position: axis.flip(vertex.position),
            normal: axis.flip(vertex.normal),
        })
        .collect();
    let mut indices: Vec<u32> = Vec::with_capacity(mesh.indices.len());
    for tri3 in mesh.indices.as_chunks::<3>().0.iter() {
        indices.extend_from_slice(&[tri3[0], tri3[2], tri3[1]]);
    }
    let mut id_bytes: Vec<u8> = Vec::with_capacity(64 + 8);
    id_bytes.extend_from_slice(mesh.id.as_str().as_bytes());
    id_bytes.extend_from_slice(b":mirror:");
    id_bytes.extend_from_slice(axis.name().as_bytes());
    let mirrored = Mesh {
        id: content_id(&id_bytes),
        source: mesh.source,
        vertices,
        indices,
    };
    mirrored.validate(budget)?;
    Ok(mirrored)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geometry::{
        INVALID_INDEX, MAX_REPEAT_COUNT, MeshData, TOTAL_BUDGET_EXCEEDED, TRIANGLE_BUDGET_EXCEEDED,
        VERTEX_BUDGET_EXCEEDED,
    };
    use crate::operation::{OPERATION_BUDGET_EXCEEDED, OPERATION_CANCELLED};

    fn m(value: f32) -> Meter {
        Meter(value)
    }
    fn p3(x: f32, y: f32, z: f32) -> Vec3 {
        vec3(x, y, z)
    }
    fn position(mesh: &Mesh, index: u32) -> Vec3 {
        let v = mesh.vertices[index as usize].position;
        p3(v[0], v[1], v[2])
    }
    fn normal(mesh: &Mesh, index: u32) -> Vec3 {
        let v = mesh.vertices[index as usize].normal;
        p3(v[0], v[1], v[2])
    }

    /// Signed volume (divergence theorem): positive exactly when
    /// the closed mesh winds counter-clockwise from outside.
    fn signed_volume(mesh: &Mesh) -> f64 {
        let mut total = 0.0f64;
        for tri3 in mesh.indices.as_chunks::<3>().0.iter() {
            let (a, b, c) = (
                position(mesh, tri3[0]),
                position(mesh, tri3[1]),
                position(mesh, tri3[2]),
            );
            total += f64::from(a.dot(b.cross(c))) / 6.0;
        }
        total
    }

    /// AC2 battery for generated solids: finite unit normals,
    /// bounded indices, no zero-area or repeated-index faces,
    /// every face agrees with its corner normals, volume > 0.
    fn assert_closed_outward(mesh: &Mesh, source: &str) {
        assert_eq!(mesh.source, source);
        mesh.validate(&Budget::default()).unwrap();
        for vertex in &mesh.vertices {
            let n = p3(vertex.normal[0], vertex.normal[1], vertex.normal[2]);
            assert!(
                (n.length() - 1.0).abs() < 1e-4,
                "non-unit normal {n} in {source}"
            );
        }
        for tri3 in mesh.indices.as_chunks::<3>().0.iter() {
            let (a, b, c) = (
                position(mesh, tri3[0]),
                position(mesh, tri3[1]),
                position(mesh, tri3[2]),
            );
            let face = (b - a).cross(c - a);
            assert!(face.length() > 0.0, "zero-area face in {source}");
            for corner in tri3 {
                assert!(
                    face.dot(normal(mesh, *corner)) > 0.0,
                    "face disagrees with corner normal in {source}"
                );
            }
        }
        assert!(signed_volume(mesh) > 0.0, "inward winding in {source}");
    }

    fn assert_volume(mesh: &Mesh, expected: f64, rel_tol: f64) {
        let volume = signed_volume(mesh);
        let rel = (volume - expected).abs() / expected;
        assert!(
            rel < rel_tol,
            "volume {volume} vs analytic {expected} (rel {rel}) in {}",
            mesh.source
        );
    }

    /// AC1+AC2: each new primitive generates a closed outward
    /// solid whose volume matches its analytic value.
    #[test]
    fn generated_primitives_are_closed_outward_and_sized() {
        let pi = core::f64::consts::PI;
        let cases: [(ShapeDescriptor, f64, f64); 9] = [
            (
                ShapeDescriptor::Box {
                    size: [m(2.0), m(3.0), m(4.0)],
                },
                24.0,
                1e-5,
            ),
            (
                ShapeDescriptor::Sphere {
                    radius: m(1.0),
                    segments: 32,
                    rings: 24,
                },
                4.0 * pi / 3.0,
                0.06,
            ),
            (
                ShapeDescriptor::Capsule {
                    radius: m(0.5),
                    length: m(2.0),
                    segments: 32,
                    hemisphere_rings: 12,
                },
                pi * 0.25 * 2.0 + 4.0 * pi * 0.125 / 3.0,
                0.06,
            ),
            (
                ShapeDescriptor::Capsule {
                    radius: m(1.0),
                    length: m(0.0),
                    segments: 24,
                    hemisphere_rings: 12,
                },
                4.0 * pi / 3.0,
                0.08,
            ),
            (
                ShapeDescriptor::Cylinder {
                    radius: m(0.5),
                    height: m(2.0),
                    segments: 32,
                },
                pi * 0.25 * 2.0,
                0.04,
            ),
            (
                ShapeDescriptor::Cone {
                    radius: m(1.0),
                    height: m(3.0),
                    segments: 32,
                },
                pi,
                0.04,
            ),
            (
                ShapeDescriptor::Frustum {
                    radius_bottom: m(1.0),
                    radius_top: m(0.5),
                    height: m(2.0),
                    segments: 32,
                },
                pi * 2.0 / 3.0 * (1.0 + 0.5 + 0.25),
                0.04,
            ),
            (
                ShapeDescriptor::Frustum {
                    radius_bottom: m(0.0),
                    radius_top: m(1.0),
                    height: m(2.0),
                    segments: 32,
                },
                pi * 2.0 / 3.0,
                0.04,
            ),
            (
                ShapeDescriptor::Ellipsoid {
                    radii: [m(1.0), m(2.0), m(3.0)],
                    segments: 32,
                    rings: 24,
                },
                4.0 * pi * 6.0 / 3.0,
                0.06,
            ),
        ];
        for (descriptor, expected, rel) in &cases {
            let mesh = generate(descriptor, &Budget::default()).unwrap();
            assert_closed_outward(&mesh, descriptor.kind_name());
            let (vertices, triangles) = estimate(descriptor);
            assert_eq!(mesh.vertices.len() as u32, vertices, "{descriptor:?}");
            assert_eq!(mesh.triangles() as u32, triangles, "{descriptor:?}");
            assert_volume(&mesh, *expected, *rel);
        }
    }

    /// AC2: vertex/triangle counts are the analytic ones per kind.
    #[test]
    fn counts_match_analytic_estimate_per_kind() {
        let budget = Budget::default();
        let cases: [(ShapeDescriptor, u32, u32); 6] = [
            (
                ShapeDescriptor::Box {
                    size: [m(1.0), m(1.0), m(1.0)],
                },
                24,
                12,
            ),
            (
                ShapeDescriptor::Sphere {
                    radius: m(1.0),
                    segments: 16,
                    rings: 12,
                },
                178,
                352,
            ),
            (
                ShapeDescriptor::Cylinder {
                    radius: m(1.0),
                    height: m(1.0),
                    segments: 16,
                },
                66,
                64,
            ),
            (
                ShapeDescriptor::Cone {
                    radius: m(1.0),
                    height: m(1.0),
                    segments: 16,
                },
                34,
                32,
            ),
            (
                ShapeDescriptor::Capsule {
                    radius: m(1.0),
                    length: m(1.0),
                    segments: 16,
                    hemisphere_rings: 8,
                },
                258,
                512,
            ),
            (
                ShapeDescriptor::Capsule {
                    radius: m(1.0),
                    length: m(0.0),
                    segments: 16,
                    hemisphere_rings: 8,
                },
                242,
                480,
            ),
        ];
        for (descriptor, vertices, triangles) in &cases {
            assert_eq!(
                estimate(descriptor),
                (*vertices, *triangles),
                "{descriptor:?}"
            );
            let mesh = generate(descriptor, &budget).unwrap();
            assert_eq!(mesh.vertices.len() as u32, *vertices);
            assert_eq!(mesh.triangles() as u32, *triangles);
        }
    }

    /// Determinism: equal descriptors generate equal meshes with
    /// equal ids and byte-identical canonical bytes, twice over;
    /// a different radius names a different mesh.
    #[test]
    fn generation_is_deterministic_byte_identical() {
        let budget = Budget::default();
        for descriptor in [
            ShapeDescriptor::Sphere {
                radius: m(0.75),
                segments: 20,
                rings: 14,
            },
            ShapeDescriptor::Frustum {
                radius_bottom: m(1.0),
                radius_top: m(0.25),
                height: m(1.5),
                segments: 18,
            },
            ShapeDescriptor::Ellipsoid {
                radii: [m(1.0), m(0.5), m(2.0)],
                segments: 12,
                rings: 10,
            },
        ] {
            let first = generate(&descriptor, &budget).unwrap();
            let second = generate(&descriptor, &budget).unwrap();
            assert_eq!(first, second);
            assert_eq!(first.canonical_bytes(), second.canonical_bytes());
            assert_eq!(first.id.as_str().len(), 64);
        }
        let one = generate(
            &ShapeDescriptor::Sphere {
                radius: m(1.0),
                segments: 16,
                rings: 12,
            },
            &budget,
        )
        .unwrap();
        let two = generate(
            &ShapeDescriptor::Sphere {
                radius: m(2.0),
                segments: 16,
                rings: 12,
            },
            &budget,
        )
        .unwrap();
        assert_ne!(one.id, two.id);
    }

    /// AC2 (budgets): over-budget estimates are refused with the
    /// budget's stable code before any mesh exists.
    #[test]
    fn budgets_reject_estimates_with_stable_codes() {
        let sphere = ShapeDescriptor::Sphere {
            radius: m(1.0),
            segments: 16,
            rings: 12,
        };
        let tight_tri = Budget {
            max_triangles: 10,
            ..Budget::default()
        };
        assert_eq!(
            generate(&sphere, &tight_tri).unwrap_err().code,
            TRIANGLE_BUDGET_EXCEEDED
        );
        let tight_vert = Budget {
            max_vertices: 10,
            ..Budget::default()
        };
        assert_eq!(
            generate(&sphere, &tight_vert).unwrap_err().code,
            VERTEX_BUDGET_EXCEEDED
        );
    }

    /// Extremes saturate the estimate instead of wrapping: the
    /// largest tessellation is refused by the default budget and
    /// builds exactly the estimated counts under a wide one.
    #[test]
    fn extreme_tessellation_estimates_never_wrap() {
        let descriptor = ShapeDescriptor::Sphere {
            radius: m(1.0),
            segments: 256,
            rings: 256,
        };
        assert_eq!(
            generate(&descriptor, &Budget::default()).unwrap_err().code,
            TRIANGLE_BUDGET_EXCEEDED
        );
        let wide = Budget {
            max_triangles: u32::MAX,
            max_vertices: u32::MAX,
            max_total_triangles: u32::MAX,
        };
        let mesh = generate(&descriptor, &wide).unwrap();
        let (vertices, triangles) = estimate(&descriptor);
        assert_eq!(mesh.vertices.len() as u32, vertices);
        assert_eq!(mesh.triangles() as u32, triangles);
    }

    /// SAI-048 seam: cancellation and exhausted shared budget
    /// surface with their own stable codes through geometry.
    #[test]
    fn operation_context_codes_surface_through_generation() {
        let descriptor = ShapeDescriptor::Box {
            size: [m(1.0), m(1.0), m(1.0)],
        };
        let cancelled = OperationContext::new(10);
        cancelled.token().clone().cancel();
        let err = generate_with_context(&descriptor, &Budget::default(), &cancelled).unwrap_err();
        assert_eq!(err.code, OPERATION_CANCELLED);
        let exhausted = OperationContext::new(0);
        let err = generate_with_context(&descriptor, &Budget::default(), &exhausted).unwrap_err();
        assert_eq!(err.code, OPERATION_BUDGET_EXCEEDED);
    }

    /// AC3: a rod spans exactly its declared points at the
    /// declared radius, keeps outward winding on a diagonal, and
    /// regenerates byte-identically; coincident endpoints refuse.
    #[test]
    fn rod_spans_declared_points_deterministically() {
        let budget = Budget::default();
        let rod = RodBetweenPoints {
            from: [m(0.0), m(0.0), m(0.0)],
            to: [m(3.0), m(4.0), m(0.0)],
            radius: m(0.25),
            segments: 24,
        };
        let mesh = rod_between_points(&rod, &budget).unwrap();
        assert_closed_outward(&mesh, "rod");
        assert_volume(&mesh, core::f64::consts::PI * 0.0625 * 5.0, 0.05);
        let from = p3(0.0, 0.0, 0.0);
        let axis = p3(3.0, 4.0, 0.0).normalize();
        let mut min_s = f32::MAX;
        let mut max_s = f32::MIN;
        let mut max_radial = 0.0f32;
        for vertex in &mesh.vertices {
            let p = p3(vertex.position[0], vertex.position[1], vertex.position[2]);
            let along = (p - from).dot(axis);
            min_s = min_s.min(along);
            max_s = max_s.max(along);
            let radial = (p - from - axis * along).length();
            max_radial = max_radial.max(radial);
        }
        assert!(min_s.abs() < 1e-4, "rod starts at {min_s}");
        assert!((max_s - 5.0).abs() < 1e-4, "rod ends at {max_s}");
        assert!((max_radial - 0.25).abs() < 1e-3, "rod radius {max_radial}");
        let again = rod_between_points(&rod, &budget).unwrap();
        assert_eq!(mesh, again);
        assert_eq!(mesh.canonical_bytes(), again.canonical_bytes());

        // Vertical rod: the helper-axis choice must stay stable.
        let vertical = RodBetweenPoints {
            from: [m(1.0), m(-1.0), m(2.0)],
            to: [m(1.0), m(1.0), m(2.0)],
            radius: m(0.5),
            segments: 12,
        };
        let mesh = rod_between_points(&vertical, &budget).unwrap();
        assert_closed_outward(&mesh, "rod");
        assert_eq!(mesh, rod_between_points(&vertical, &budget).unwrap());

        let coincident = RodBetweenPoints {
            from: [m(1.0), m(1.0), m(1.0)],
            to: [m(1.0), m(1.0), m(1.0)],
            radius: m(0.5),
            segments: 12,
        };
        assert_eq!(
            rod_between_points(&coincident, &budget).unwrap_err().code,
            DEGENERATE_GEOMETRY
        );
    }

    /// AC3: extrusion volume is profile area times depth; twist
    /// rotates the top ring about the centroid deterministically.
    #[test]
    fn extrusion_volume_and_twist_are_deterministic() {
        let budget = Budget::default();
        let square = vec![
            [m(0.0), m(0.0)],
            [m(2.0), m(0.0)],
            [m(2.0), m(1.0)],
            [m(0.0), m(1.0)],
        ];
        let plain = ExtrudeProfile {
            profile: square.clone(),
            depth: m(3.0),
            twist: Radian::ZERO,
        };
        let mesh = extrude_profile(&plain, &budget).unwrap();
        assert_closed_outward(&mesh, "extrusion");
        assert_volume(&mesh, 6.0, 1e-5);

        let twisted = ExtrudeProfile {
            twist: Radian::from_degrees(30.0),
            ..plain.clone()
        };
        let mesh = extrude_profile(&twisted, &budget).unwrap();
        assert_closed_outward(&mesh, "extrusion");
        assert_eq!(mesh, extrude_profile(&twisted, &budget).unwrap());
        // (0,0) rotated 30 degrees about centroid (1, 0.5).
        let expected = p3(0.38397, 3.0, -0.43301);
        let found = mesh.vertices.iter().any(|v| {
            (v.position[0] - expected.x).abs() < 1e-4
                && (v.position[1] - expected.y).abs() < 1e-4
                && (v.position[2] - expected.z).abs() < 1e-4
        });
        assert!(found, "twisted top vertex missing");
    }

    /// AC3/AC2: clockwise, concave, duplicated and flat profiles
    /// and a zero depth are explicit errors, never wrong solids.
    #[test]
    fn extrusion_refuses_bad_profiles_explicitly() {
        let budget = Budget::default();
        let clockwise = ExtrudeProfile {
            profile: vec![
                [m(0.0), m(0.0)],
                [m(0.0), m(1.0)],
                [m(2.0), m(1.0)],
                [m(2.0), m(0.0)],
            ],
            depth: m(1.0),
            twist: Radian::ZERO,
        };
        assert_eq!(
            extrude_profile(&clockwise, &budget).unwrap_err().code,
            INVALID_PROFILE
        );
        let concave = ExtrudeProfile {
            profile: vec![
                [m(0.0), m(0.0)],
                [m(2.0), m(0.0)],
                [m(2.0), m(1.0)],
                [m(1.0), m(1.0)],
                [m(1.0), m(2.0)],
                [m(0.0), m(2.0)],
            ],
            depth: m(1.0),
            twist: Radian::ZERO,
        };
        assert_eq!(
            extrude_profile(&concave, &budget).unwrap_err().code,
            INVALID_PROFILE
        );
        let duplicated = ExtrudeProfile {
            profile: vec![
                [m(0.0), m(0.0)],
                [m(0.0), m(0.0)],
                [m(2.0), m(0.0)],
                [m(0.0), m(2.0)],
            ],
            depth: m(1.0),
            twist: Radian::ZERO,
        };
        assert_eq!(
            extrude_profile(&duplicated, &budget).unwrap_err().code,
            INVALID_PROFILE
        );
        let flat = ExtrudeProfile {
            profile: vec![[m(0.0), m(0.0)], [m(1.0), m(0.0)], [m(2.0), m(0.0)]],
            depth: m(1.0),
            twist: Radian::ZERO,
        };
        assert_eq!(
            extrude_profile(&flat, &budget).unwrap_err().code,
            INVALID_PROFILE
        );
        let zero_depth = ExtrudeProfile {
            depth: m(0.0),
            ..clockwise.clone()
        };
        assert_eq!(
            extrude_profile(&zero_depth, &budget).unwrap_err().code,
            INVALID_DIMENSION
        );
        // A convex triangle is the smallest honest profile.
        let triangle = ExtrudeProfile {
            profile: vec![[m(0.0), m(0.0)], [m(2.0), m(0.0)], [m(0.0), m(2.0)]],
            depth: m(1.0),
            twist: Radian::ZERO,
        };
        let mesh = extrude_profile(&triangle, &budget).unwrap();
        assert_closed_outward(&mesh, "extrusion");
        assert_volume(&mesh, 2.0, 1e-5);
    }

    /// AC3: repeat translates copies exactly, ids are distinct
    /// and reruns are identical; counts and totals are bounded.
    #[test]
    fn repeat_translates_with_deterministic_ids_and_bounds() {
        let budget = Budget::default();
        let descriptor = ShapeDescriptor::Box {
            size: [m(1.0), m(2.0), m(3.0)],
        };
        let step = [m(2.0), m(0.5), m(0.0)];
        let copies = repeat(&descriptor, step, 3, &budget).unwrap();
        assert_eq!(copies.len(), 3);
        let base = generate(&descriptor, &budget).unwrap();
        for (i, copy) in copies.iter().enumerate() {
            assert_eq!(copy.indices, base.indices);
            assert_eq!(copy.source, "box");
            for (got, want) in copy.vertices.iter().zip(&base.vertices) {
                assert_eq!(got.position[0], want.position[0] + 2.0 * i as f32);
                assert_eq!(got.position[1], want.position[1] + 0.5 * i as f32);
                assert_eq!(got.position[2], want.position[2]);
                assert_eq!(got.normal, want.normal);
            }
        }
        let mut ids: Vec<&str> = copies.iter().map(|c| c.id.as_str()).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), 3, "repeat ids must differ per copy");
        assert_eq!(copies, repeat(&descriptor, step, 3, &budget).unwrap());

        let err = repeat(&descriptor, step, 0, &budget).unwrap_err();
        assert_eq!(err.code, INVALID_DIMENSION);
        assert_eq!(err.path.as_deref(), Some("count"));
        let err = repeat(&descriptor, step, MAX_REPEAT_COUNT + 1, &budget).unwrap_err();
        assert_eq!(err.code, INVALID_DIMENSION);

        let tight_total = Budget {
            max_total_triangles: 30,
            ..Budget::default()
        };
        assert_eq!(
            repeat(&descriptor, step, 3, &tight_total).unwrap_err().code,
            TOTAL_BUDGET_EXCEEDED
        );
        // Cancellation seam: one unit of budget cannot fund three
        // copies, and the caller gets the error, not a prefix.
        let ctx = OperationContext::new(1);
        let err = repeat_with_context(&descriptor, step, 3, &budget, &ctx).unwrap_err();
        assert_eq!(err.code, OPERATION_BUDGET_EXCEEDED);
    }

    /// SAI-167: the shared-prototype repeat places every
    /// legacy copy exactly (transform applied to the one
    /// prototype), charges identically, and rejects the
    /// same over-quota logical expansions.
    #[test]
    fn repeat_shared_matches_expanded_repeat() {
        let budget = Budget::default();
        let descriptor = ShapeDescriptor::Box {
            size: [m(0.7), m(1.1), m(0.35)],
        };
        let step = [m(1.2), m(0.0), m(0.25)];
        let legacy_ctx = OperationContext::new(100);
        let legacy = repeat_with_context(&descriptor, step, 4, &budget, &legacy_ctx).unwrap();
        let shared_ctx = OperationContext::new(100);
        let shared =
            repeat_shared_with_context(&descriptor, step, 4, &budget, &shared_ctx).unwrap();
        assert_eq!(shared_ctx.used(), legacy_ctx.used(), "identical charges");
        assert_eq!(shared.transforms.len(), 4);
        for (i, transform) in shared.transforms.iter().enumerate() {
            for (got, want) in shared.prototype.vertices.iter().zip(&legacy[i].vertices) {
                let placed = transform.apply_point(Vec3::from_array(got.position));
                assert_eq!(placed.to_array(), want.position, "copy {i} vertex");
                assert_eq!(got.normal, want.normal);
            }
            assert_eq!(shared.prototype.indices, legacy[i].indices);
        }
        // Deterministic: equal inputs share nothing but content.
        let again = repeat_shared(&descriptor, step, 4, &budget).unwrap();
        assert_eq!(again.prototype, shared.prototype);
        assert_eq!(again.transforms, shared.transforms);
        assert!(!Arc::ptr_eq(&again.prototype, &shared.prototype));

        let tight_total = Budget {
            max_total_triangles: 30,
            ..Budget::default()
        };
        assert_eq!(
            repeat_shared(&descriptor, step, 4, &tight_total)
                .unwrap_err()
                .code,
            TOTAL_BUDGET_EXCEEDED
        );
        assert_eq!(
            repeat_shared(&descriptor, step, MAX_REPEAT_COUNT + 1, &budget)
                .unwrap_err()
                .code,
            INVALID_DIMENSION
        );
        let cancelled = OperationContext::new(1);
        assert_eq!(
            repeat_shared_with_context(&descriptor, step, 4, &budget, &cancelled)
                .unwrap_err()
                .code,
            OPERATION_BUDGET_EXCEEDED
        );
    }

    /// AC3/AC2: mirror reflects positions and normals, restores
    /// outward winding, is an exact involution on bytes, and
    /// refuses invalid input meshes instead of mirroring them.
    #[test]
    fn mirror_restores_winding_and_is_exact_involution() {
        let budget = Budget::default();
        let descriptor = ShapeDescriptor::Box {
            size: [m(2.0), m(1.0), m(4.0)],
        };
        let original = generate(&descriptor, &budget).unwrap();
        for axis in [MirrorAxis::X, MirrorAxis::Y, MirrorAxis::Z] {
            let mirrored = mirror(&original, axis, &budget).unwrap();
            assert_closed_outward(&mirrored, "box");
            assert_ne!(mirrored.id, original.id);
            let back = mirror(&mirrored, axis, &budget).unwrap();
            assert_eq!(back.canonical_bytes(), original.canonical_bytes());
            assert_eq!(back.indices, original.indices);
        }
        let flipped_x = mirror(&original, MirrorAxis::X, &budget).unwrap();
        for (got, want) in flipped_x.vertices.iter().zip(&original.vertices) {
            assert_eq!(got.position[0], -want.position[0]);
            assert_eq!(got.position[1], want.position[1]);
            assert_eq!(got.position[2], want.position[2]);
            assert_eq!(got.normal[0], -want.normal[0]);
            assert_eq!(got.normal[1], want.normal[1]);
            assert_eq!(got.normal[2], want.normal[2]);
        }
        let bad = Mesh {
            id: super::super::MeshId::new("bad"),
            source: "box",
            vertices: vec![
                Vertex {
                    position: [0.0, 0.0, 0.0],
                    normal: [0.0, 1.0, 0.0],
                },
                Vertex {
                    position: [1.0, 0.0, 0.0],
                    normal: [0.0, 1.0, 0.0],
                },
                Vertex {
                    position: [0.0, 1.0, 0.0],
                    normal: [0.0, 1.0, 0.0],
                },
            ],
            indices: vec![0, 1, 9],
        };
        assert_eq!(
            mirror(&bad, MirrorAxis::X, &budget).unwrap_err().code,
            INVALID_INDEX
        );
    }

    /// AC1/AC2: a bounded indexed mesh keeps its positions and
    /// winding, gains finite outward normals, and every invalid
    /// declaration (bounds, finiteness, repeats, unreachable
    /// vertices) is an explicit coded error.
    #[test]
    fn indexed_mesh_validates_and_refuses_explicitly() {
        let budget = Budget::default();
        let source = generate(
            &ShapeDescriptor::Box {
                size: [m(2.0), m(3.0), m(4.0)],
            },
            &budget,
        )
        .unwrap();
        let data = MeshData {
            vertices: source
                .vertices
                .iter()
                .map(|v| [m(v.position[0]), m(v.position[1]), m(v.position[2])])
                .collect(),
            indices: source.indices.clone(),
        };
        let mesh = generate(&ShapeDescriptor::IndexedMesh(data.clone()), &budget).unwrap();
        assert_eq!(mesh.source, "indexed_mesh");
        assert_eq!(mesh.indices, source.indices);
        for (got, want) in mesh.vertices.iter().zip(&source.vertices) {
            assert_eq!(got.position, want.position);
            let p = p3(got.position[0], got.position[1], got.position[2]);
            let n = p3(got.normal[0], got.normal[1], got.normal[2]);
            assert!(n.dot(p) > 0.0, "indexed normal must point outward");
        }
        assert_eq!(
            mesh,
            generate(&ShapeDescriptor::IndexedMesh(data.clone()), &budget).unwrap()
        );

        let out_of_bounds = MeshData {
            indices: {
                let mut indices = data.indices.clone();
                indices[0] = 999;
                indices
            },
            ..data.clone()
        };
        assert_eq!(
            generate(&ShapeDescriptor::IndexedMesh(out_of_bounds), &budget)
                .unwrap_err()
                .code,
            INVALID_INDEX
        );
        let repeated = MeshData {
            indices: {
                let mut indices = data.indices.clone();
                indices[1] = indices[0];
                indices
            },
            ..data.clone()
        };
        assert_eq!(
            generate(&ShapeDescriptor::IndexedMesh(repeated), &budget)
                .unwrap_err()
                .code,
            INVALID_INDEX
        );
        let mut non_finite = data.clone();
        non_finite.vertices[0][1] = m(f32::INFINITY);
        assert_eq!(
            generate(&ShapeDescriptor::IndexedMesh(non_finite), &budget)
                .unwrap_err()
                .code,
            DEGENERATE_GEOMETRY
        );
        let mut isolated = data.clone();
        isolated.vertices.push([m(9.0), m(9.0), m(9.0)]);
        assert_eq!(
            generate(&ShapeDescriptor::IndexedMesh(isolated), &budget)
                .unwrap_err()
                .code,
            DEGENERATE_GEOMETRY
        );
    }
}
