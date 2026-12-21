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
    INVALID_PROFILE, Mesh, MeshData, Meter, Radian, ShapeDescriptor, TOTAL_BUDGET_EXCEEDED, Vertex,
    content_id,
};
use crate::operation::OperationContext;
use glam::{Vec3, vec3};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::f32::consts::TAU;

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
        let profile: Vec<(f64, f64)> = self
            .profile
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
        for (i, point) in self.profile.iter().enumerate() {
            if !point[0].0.is_finite() || !point[1].0.is_finite() {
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
