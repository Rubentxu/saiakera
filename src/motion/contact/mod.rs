//! Geometric queries and physical proxies (SAI-087).
//!
//! This module is a query layer over Saiakera's own shapes and
//! world transforms — it is not a physics engine and not a
//! second scene graph. A [`Collider`] is a render-independent
//! proxy derived from a SAI-069 [`ShapeDescriptor`] placed by a
//! SAI-070 [`Affine3`] ([`Collider::from_descriptor`]), or built
//! directly in world space. Queries answer, for a pair of
//! colliders, the signed distance in meters (positive:
//! separated, zero: touching, negative: penetrating), the
//! penetration depth and unit normal where defined, and the
//! closest surface points — the inputs IK contact targets
//! (SAI-086), a future bounded simulation (SAI-088) and
//! continuity checks consume. Ground contact is the same query
//! against the plane `y = ground_y` ([`ground_query`]).
//!
//! ## Supported shapes — and the rejection contract
//!
//! In scope are exactly the task's box / capsule / sphere
//! proxies. Cylinder, cone, frustum, ellipsoid and indexed-mesh
//! descriptors are rejected at derivation with
//! [`UNSUPPORTED_COLLIDER`] naming the kind: no unsupported
//! shape is ever silently approximated as a box (the SAI-069
//! rule, kept here). Pair queries over the three supported
//! kinds are all defined; a future kind joins by adding a
//! derivation and a kernel, never by falling back.
//!
//! Penetration depth and normal are exact for sphere–sphere,
//! sphere–capsule (segment distance), capsule–capsule
//! (segment–segment distance), box–sphere (local clamp) and
//! box–box (the 15 separating axes). Box–capsule penetration
//! depth is the minimum separation translation over a
//! documented candidate axis set — the three box axes, the
//! capsule axis, the three capsule-axis × box-axis directions
//! and the center direction — which is exact for face contacts
//! and a documented candidate-axis value otherwise; separation
//! distances are exact for every pair (closest-feature
//! enumeration). Where a depth comes from separating axes it
//! is the smallest translation along an axis that separates
//! the projections, not the width of their intersection: when
//! one shape contains the other the intersection width is too
//! small to separate them, and the exit distance is added. For
//! a unique minimum axis the reported normal points from the
//! first collider toward the second and reversing the pair
//! reverses it; when the minimum is tied or the centers
//! coincide the normal is not unique and the first candidate
//! in the kernel's fixed enumeration order wins (see
//! Determinism below), so a swapped query need not mirror it.
//! Reported points are surface points: for a penetrating pair
//! `point_b` may lie inside shape `a` along the normal, which
//! is how the depth is realized.
//!
//! ## Affines, scale and units
//!
//! Right-handed, Y up, meters everywhere ([`Meter`]); normals
//! are unit vectors in world space pointing from the first
//! collider toward the second. Derivation decomposes the
//! affine linear part into rotation × per-axis scale: a box
//! bakes scale into its half extents exactly; a sphere
//! requires uniform scale and a capsule requires equal X/Z
//! scale (its segment endpoints carry the Y scale), otherwise
//! [`NON_UNIFORM_SCALE`]. Shear, mirroring (negative
//! determinant) and non-finite components are
//! [`INVALID_COLLIDER`]. Rigid placements (identity scale, the
//! SAI-085 FK case) always derive.
//!
//! ## Determinism, tolerances and budgets
//!
//! Queries are pure functions of their inputs: no randomness,
//! no hash-map iteration, no threads. Batch search sorts
//! colliders by id and reports pairs in lexicographic
//! `(a, b)` order regardless of input order; every tie —
//! closest feature, minimum separating axis, coincident
//! centers — breaks toward the first candidate in a fixed
//! enumeration order, so repeating a query is bit-identical
//! and, for a unique normal, swapping the arguments mirrors
//! the report (tied minima and coincident centers keep the
//! first-candidate normal instead). Touching is
//! the band `|distance| <= `[`CONTACT_TOLERANCE`] meters
//! (1e-6, f32 rounding at meter scale); for pairs whose
//! characteristic size (the largest dimension of either
//! collider) is below 1 m the band scales down in proportion
//! (SAI-134), so uniform scaling preserves the reported
//! state and relative depth; at or above 1 m it is exactly
//! [`CONTACT_TOLERANCE`]. Scale comparisons use a 1e-6
//! relative tolerance. Degenerate directions
//! (coincident centers or segments) use a documented fixed
//! fallback axis instead of a zero normal. Cost is bounded
//! two ways: [`ContactOptions::max_pairs`] caps the pairs
//! examined — every pair in the scan, filtered same-actor
//! pairs included (exceeding is [`PAIR_BUDGET_EXCEEDED`],
//! never a silently truncated result) — and the
//! `*_with_context` entry points charge one SAI-048 unit
//! per examined pair through the shared
//! [`OperationContext`] before any filtering or geometry,
//! so cancellation or budget exhaustion on any pair,
//! filtered or tested, aborts with the operation code and
//! publishes nothing. Batch counters distinguish examined
//! pairs (all of them), tested pairs (geometry run) and
//! reported pairs (within margin); see
//! [`ContactBatchReport`].
//!
//! ## Parry backend (optional, feature-gated)
//!
//! With the `parry-backend` feature (off by default, so the
//! default and musl builds compile no new code), the
//! [`parry_backend`] module converts these colliders to
//! `parry3d` 0.31 shapes and answers the same [`PairReport`]
//! through Parry's dispatcher. Compatibility was verified by
//! building and running against the pinned `glam` 0.30: Parry
//! 0.31 uses its own glam line (`glamx` over glam 0.33), so the
//! two glam versions coexist in the lockfile and conversion
//! goes through `[f32; 3]` component arrays — the same bridge
//! the SAI-072 spike uses for Bevy. The analytic backend above
//! stays the default and the oracle the Parry results are
//! cross-checked against in tests; nothing depends on Parry
//! being enabled.
//!
//! ## Declared contact intervals (SAI-168)
//!
//! A director can state that two named colliders must be in
//! contact over a half-open interval of the motion-track
//! clock: a [`ContactExpectation`] names the pair by
//! [`ColliderId`], the clock ([`ContactClock::TrackSeconds`]),
//! the interval `[start_seconds, end_seconds)` and a gap
//! `tolerance` in meters, declared before anything is
//! measured. [`check_contact_interval`] then resolves only
//! that pair — looked up by id in each supplied
//! [`ContactFrame`], never by a silent all-pairs scan — and
//! measures it on the same analytic path as [`pair_query`]:
//! a sample satisfies the expectation when its signed
//! distance is at most the tolerance (penetrating samples
//! satisfy the gap test and report their penetration depth).
//! Extra scenery in a frame cannot suppress the check, and
//! the pair work is bounded by
//! [`ContactCheckOptions::max_pair_queries`] regardless of
//! how many pieces the scene holds.
//!
//! The typed [`ContactIntervalReport`] separates the verdict
//! from its coverage: it echoes the expectation, reports the
//! first and worst failing observation (earliest sample;
//! largest excess over the tolerance, ties to the earliest),
//! the units (meters, seconds), the evidence scope and the
//! per-sample coverage counts. Every in-interval sample is
//! examined, so a fault in a single middle frame is caught
//! with valid endpoints, while a release exactly at the
//! exclusive end needs no observation. Coverage precedes
//! verdict: a sample where a declared id is absent
//! ([`ContactEvidenceKind::AbsentSample`]), where its piece
//! has no physical proxy
//! ([`ContactEvidenceKind::Unsupported`]), an interval with
//! no samples, or a check stopped by its pair or operation
//! budget leaves the status
//! [`ContactCheckStatus::Incomplete`] — never `Passed` —
//! with the observations gathered so far still reported.
//! A penetrating box–capsule pair is flagged
//! [`ContactEvidenceKind::ApproximateProxy`] because its
//! depth is the documented candidate-axis value, unlike the
//! exact kernels. Unknown ids (present in no supplied
//! frame) are rejected outright. Inspection is pure: it
//! reads the supplied frames, steps no physics and changes
//! no visibility.

#[cfg(feature = "parry-backend")]
pub mod parry_backend;

use crate::geometry::{GeometryError, ShapeDescriptor};
use crate::modules::Resolved;
use crate::modules::transforms::Affine3;
use crate::operation::{OperationContext, OperationError};
use crate::scene::Meter;
use glam::{DVec3, Mat3, Vec3};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::error::Error;
use std::fmt;

#[cfg(test)]
mod tests;

/// The collider data is invalid: non-finite or non-positive
/// dimensions, a non-finite / singular / sheared / mirrored
/// affine, or a duplicate collider id in a batch.
pub const INVALID_COLLIDER: &str = "invalid_collider";
/// The descriptor kind has no physical proxy in this module
/// (cylinder, cone, frustum, ellipsoid, indexed mesh). It is
/// rejected, never approximated as a box.
pub const UNSUPPORTED_COLLIDER: &str = "unsupported_collider";
/// A sphere or capsule affine scales the axes its shape
/// requires to stay round by different amounts.
pub const NON_UNIFORM_SCALE: &str = "non_uniform_scale";
/// A batch query would examine more pairs than
/// [`ContactOptions::max_pairs`] allows.
pub const PAIR_BUDGET_EXCEEDED: &str = "pair_budget_exceeded";
/// The requested query combination is not defined here (for
/// example a backend dispatcher refusing a shape pairing).
pub const UNSUPPORTED_QUERY: &str = "unsupported_query";
/// A declared contact expectation is malformed: the same id
/// on both sides, a non-finite or empty/reversed half-open
/// interval, or a negative/non-finite tolerance (SAI-168).
pub const INVALID_CONTACT_EXPECTATION: &str = "invalid_contact_expectation";
/// A declared expectation id appears in no supplied frame:
/// the pair was never declared against this scene (SAI-168).
pub const UNKNOWN_COLLIDER: &str = "unknown_collider";
/// A supplied contact frame is malformed: a non-finite or
/// out-of-order sample time, or a duplicate piece id within
/// one frame (SAI-168).
pub const INVALID_CONTACT_SAMPLE: &str = "invalid_contact_sample";

/// Touching band at meter scale, in meters: a pair whose
/// characteristic size (see `touching_band`) is at least 1 m
/// and whose signed distance is within this of zero is
/// reported touching, not separated or penetrating. f32
/// rounding at meter scale is ~1e-7, so the band only absorbs
/// representation noise. Below 1 m characteristic size the
/// band scales down proportionally (SAI-134), keeping the
/// classification invariant under uniform scaling.
pub const CONTACT_TOLERANCE: f32 = 1.0e-6;
/// Relative tolerance of the uniform-scale checks, and
/// absolute tolerance (unit-dot) of the rotation
/// orthonormality check, in derivation.
pub const SCALE_TOLERANCE: f32 = 1.0e-6;
/// Orthonormality tolerance of a hand-built box rotation.
const ROTATION_TOLERANCE: f32 = 1.0e-4;
/// Default cap on pairs examined by one batch query.
pub const DEFAULT_MAX_PAIRS: u32 = 8192;

/// Contact error with stable code, message and datum path —
/// the same shape as `rig::RigError` and
/// `geometry::GeometryError`, serialized as
/// `{"error": {"code", "message", "path"}}`.
#[derive(Debug, Clone)]
pub struct ContactError {
    /// Stable code, readable without interpreting human text.
    pub code: &'static str,
    /// Explanation for the person reading the error.
    pub message: String,
    /// Path of the failing datum, like `affine.linear`.
    pub path: Option<String>,
}
impl ContactError {
    /// Error at `path` (like `affine.linear`).
    pub fn at(code: &'static str, message: impl Into<String>, path: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            path: Some(path.into()),
        }
    }
    /// Error without a single datum path.
    pub fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            path: None,
        }
    }
}
impl fmt::Display for ContactError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.path {
            Some(p) => write!(f, "{}: {} ({})", self.code, self.message, p),
            None => write!(f, "{}: {}", self.code, self.message),
        }
    }
}
impl Error for ContactError {}
impl Serialize for ContactError {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        #[derive(Serialize)]
        struct Body<'a> {
            error: Detail<'a>,
        }
        #[derive(Serialize)]
        struct Detail<'a> {
            code: &'a str,
            message: &'a str,
            path: Option<&'a str>,
        }
        Body {
            error: Detail {
                code: self.code,
                message: &self.message,
                path: self.path.as_deref(),
            },
        }
        .serialize(serializer)
    }
}
impl From<OperationError> for ContactError {
    /// SAI-048 aborts keep their stable code so callers see one
    /// code set across the resolver, rig and contact queries.
    fn from(err: OperationError) -> Self {
        Self::new(err.code, err.message)
    }
}
impl From<GeometryError> for ContactError {
    /// Descriptor defects keep their SAI-069 code, message
    /// and path.
    fn from(err: GeometryError) -> Self {
        match err.path {
            Some(path) => Self::at(err.code, err.message, path),
            None => Self::new(err.code, err.message),
        }
    }
}

/// Deterministic identifier of a collider, transparent over
/// `String` like the library's other concept ids (SAI-043).
/// Batch results are ordered by this id.
#[derive(
    Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(transparent)]
pub struct ColliderId(pub String);
impl ColliderId {
    /// Builds the identifier from any text.
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }
    /// The text of the identifier.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}
impl From<&str> for ColliderId {
    fn from(value: &str) -> Self {
        Self(value.to_string())
    }
}
impl From<String> for ColliderId {
    fn from(value: String) -> Self {
        Self(value)
    }
}
impl fmt::Display for ColliderId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// World-space shape of one physical proxy. Render geometry
/// stays separate: a collider is only the volume queries test
/// (the task's box/capsule/sphere set), never the mesh.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ColliderKind {
    /// Sphere: world center and radius in meters.
    Sphere {
        /// Center in world space, in meters.
        center: Vec3,
        /// Radius in meters; finite and positive.
        radius: Meter,
    },
    /// Capsule: the segment between `seg_a` and `seg_b` swept
    /// by a ball of `radius` meters. Coincident endpoints are
    /// a sphere of the same radius (the descriptor's
    /// zero-length capsule).
    Capsule {
        /// First segment endpoint in world space, in meters.
        seg_a: Vec3,
        /// Second segment endpoint in world space, in meters.
        seg_b: Vec3,
        /// Radius in meters; finite and positive.
        radius: Meter,
    },
    /// Oriented box: orthonormal `rotation` columns are the
    /// local axes in world space, `half_extents` the positive
    /// half sides in meters along those axes.
    Box {
        /// Center in world space, in meters.
        center: Vec3,
        /// Rotation matrix (unit, orthogonal columns).
        rotation: Mat3,
        /// Half extents in meters along the local axes.
        half_extents: Vec3,
    },
}

fn finite_vec(v: Vec3, path: &str) -> Result<(), ContactError> {
    if v.is_finite() {
        Ok(())
    } else {
        Err(ContactError::at(
            INVALID_COLLIDER,
            format!("{path} must be finite, in meters"),
            path.to_string(),
        ))
    }
}

fn positive_radius(radius: Meter) -> Result<f32, ContactError> {
    if radius.0.is_finite() && radius.0 > 0.0 {
        Ok(radius.0)
    } else {
        Err(ContactError::at(
            INVALID_COLLIDER,
            "radius must be finite and positive, in meters",
            "radius",
        ))
    }
}

/// One physical proxy: a stable id, its semantic identity
/// (`actor` / `part`, the SAI-070 ownership pair that
/// self-contact filtering reads) and its world-space kind.
/// When derived from a descriptor, identity is the caller's:
/// pass the SAI-070 `(actor, part)` of the host instance (or
/// a bone id's actor) so batch filtering groups a rig's
/// parts by actor.
#[derive(Clone, Debug, PartialEq)]
pub struct Collider {
    /// Stable identifier; batch order and duplicate checks
    /// read it.
    pub id: ColliderId,
    /// Semantic actor this proxy belongs to.
    pub actor: String,
    /// Declared part within the actor, if any.
    pub part: Option<String>,
    /// World-space proxy shape.
    pub kind: ColliderKind,
}

impl Collider {
    /// A sphere proxy at `center` with `radius` meters.
    pub fn sphere(
        id: impl Into<ColliderId>,
        actor: impl Into<String>,
        part: Option<String>,
        center: Vec3,
        radius: Meter,
    ) -> Result<Self, ContactError> {
        finite_vec(center, "center")?;
        positive_radius(radius)?;
        Ok(Self {
            id: id.into(),
            actor: actor.into(),
            part,
            kind: ColliderKind::Sphere { center, radius },
        })
    }

    /// A capsule proxy over the segment `seg_a`–`seg_b` with
    /// `radius` meters (coincident endpoints allowed: a
    /// sphere).
    pub fn capsule(
        id: impl Into<ColliderId>,
        actor: impl Into<String>,
        part: Option<String>,
        seg_a: Vec3,
        seg_b: Vec3,
        radius: Meter,
    ) -> Result<Self, ContactError> {
        finite_vec(seg_a, "seg_a")?;
        finite_vec(seg_b, "seg_b")?;
        positive_radius(radius)?;
        Ok(Self {
            id: id.into(),
            actor: actor.into(),
            part,
            kind: ColliderKind::Capsule {
                seg_a,
                seg_b,
                radius,
            },
        })
    }

    /// An oriented box proxy. `rotation` columns must be unit
    /// and mutually orthogonal (within 1e-4) and every half
    /// extent positive; scale belongs in the extents.
    pub fn cuboid(
        id: impl Into<ColliderId>,
        actor: impl Into<String>,
        part: Option<String>,
        center: Vec3,
        rotation: Mat3,
        half_extents: Vec3,
    ) -> Result<Self, ContactError> {
        finite_vec(center, "center")?;
        if !rotation.is_finite() {
            return Err(ContactError::at(
                INVALID_COLLIDER,
                "rotation must be finite",
                "rotation",
            ));
        }
        let cols = [rotation.col(0), rotation.col(1), rotation.col(2)];
        for (i, col) in cols.iter().enumerate() {
            if (col.length() - 1.0).abs() > ROTATION_TOLERANCE {
                return Err(ContactError::at(
                    INVALID_COLLIDER,
                    format!("rotation column {i} is not unit length"),
                    "rotation",
                ));
            }
        }
        for (i, j) in [(0, 1), (0, 2), (1, 2)] {
            if cols[i].dot(cols[j]).abs() > ROTATION_TOLERANCE {
                return Err(ContactError::at(
                    INVALID_COLLIDER,
                    "rotation columns are not orthogonal",
                    "rotation",
                ));
            }
        }
        if !(half_extents.is_finite()
            && half_extents.x > 0.0
            && half_extents.y > 0.0
            && half_extents.z > 0.0)
        {
            return Err(ContactError::at(
                INVALID_COLLIDER,
                "half_extents must be finite and positive, in meters",
                "half_extents",
            ));
        }
        Ok(Self {
            id: id.into(),
            actor: actor.into(),
            part,
            kind: ColliderKind::Box {
                center,
                rotation,
                half_extents,
            },
        })
    }

    /// Derives the proxy of a SAI-069 descriptor placed by a
    /// SAI-070 world affine. The descriptor is validated
    /// first (SAI-069 codes pass through); the affine is
    /// decomposed per the module docs. Kinds without a proxy
    /// are [`UNSUPPORTED_COLLIDER`], never a box stand-in.
    pub fn from_descriptor(
        id: impl Into<ColliderId>,
        actor: impl Into<String>,
        part: Option<String>,
        descriptor: &ShapeDescriptor,
        affine: &Affine3,
    ) -> Result<Self, ContactError> {
        descriptor.validate()?;
        let (rotation, scale) = decompose(affine)?;
        let id = id.into();
        let actor = actor.into();
        let center = affine.translation;
        let kind = match descriptor {
            ShapeDescriptor::Box { size } => ColliderKind::Box {
                center,
                rotation,
                half_extents: Vec3::new(
                    size[0].0 * scale.x * 0.5,
                    size[1].0 * scale.y * 0.5,
                    size[2].0 * scale.z * 0.5,
                ),
            },
            ShapeDescriptor::Sphere { radius, .. } => {
                if relative_spread(scale) > SCALE_TOLERANCE {
                    return Err(ContactError::at(
                        NON_UNIFORM_SCALE,
                        "a sphere proxy requires uniform affine scale",
                        "affine.linear",
                    ));
                }
                ColliderKind::Sphere {
                    center,
                    radius: Meter(radius.0 * scale.x),
                }
            }
            ShapeDescriptor::Capsule { radius, length, .. } => {
                if (scale.x - scale.z).abs() > SCALE_TOLERANCE * scale.x.max(scale.z) {
                    return Err(ContactError::at(
                        NON_UNIFORM_SCALE,
                        "a capsule proxy requires equal X/Z affine scale (its axis is Y)",
                        "affine.linear",
                    ));
                }
                let half = length.0 * 0.5;
                ColliderKind::Capsule {
                    seg_a: affine.apply_point(Vec3::new(0.0, -half, 0.0)),
                    seg_b: affine.apply_point(Vec3::new(0.0, half, 0.0)),
                    radius: Meter(radius.0 * scale.x),
                }
            }
            other => {
                return Err(ContactError::new(
                    UNSUPPORTED_COLLIDER,
                    format!(
                        "unsupported collider for `{}`: only box, capsule and sphere have physical proxies (never approximated as a box)",
                        other.kind_name()
                    ),
                ));
            }
        };
        Ok(Self {
            id,
            actor,
            part,
            kind,
        })
    }

    /// Bridge from a resolved SAI-070 instance (box or sphere
    /// form): its declared size/radius plus its composed
    /// world affine, carrying the resolved `(actor, part)`
    /// identity so rig parts group correctly. A resolved
    /// instance without its dimension is invalid input, not
    /// a guessed unit shape.
    pub fn from_resolved(
        resolved: &Resolved,
        id: impl Into<ColliderId>,
    ) -> Result<Self, ContactError> {
        let descriptor = match resolved.form {
            crate::modules::Form::Box => {
                let size = resolved.size.ok_or_else(|| {
                    ContactError::at(
                        INVALID_COLLIDER,
                        "a resolved box instance must carry its size, in meters",
                        "size",
                    )
                })?;
                ShapeDescriptor::Box {
                    size: [Meter(size[0]), Meter(size[1]), Meter(size[2])],
                }
            }
            crate::modules::Form::Sphere => {
                let radius = resolved.radius.ok_or_else(|| {
                    ContactError::at(
                        INVALID_COLLIDER,
                        "a resolved sphere instance must carry its radius, in meters",
                        "radius",
                    )
                })?;
                ShapeDescriptor::Sphere {
                    radius: Meter(radius),
                    segments: crate::geometry::DEFAULT_SEGMENTS,
                    rings: crate::geometry::DEFAULT_RINGS,
                }
            }
        };
        Self::from_descriptor(
            id,
            resolved.actor.clone(),
            resolved.part.clone(),
            &descriptor,
            &resolved.world_affine(),
        )
    }

    /// Places this collider by a rigid delta — rotation and
    /// translation only, the motion a baked body sample
    /// applies to a template collider captured at the track's
    /// first sample (SAI-168 consumers compose frames this
    /// way). A delta with scale, shear, mirroring or
    /// non-finite components is [`INVALID_COLLIDER`]: rigid
    /// placement never silently reshapes the proxy.
    pub fn placed_by_rigid_delta(&self, delta: &Affine3) -> Result<Self, ContactError> {
        let (_rotation, scale) = decompose(delta)?;
        if (scale.x - 1.0).abs() > ROTATION_TOLERANCE
            || (scale.y - 1.0).abs() > ROTATION_TOLERANCE
            || (scale.z - 1.0).abs() > ROTATION_TOLERANCE
        {
            return Err(ContactError::at(
                INVALID_COLLIDER,
                "a rigid placement must have unit scale on every axis (rotation and translation only)",
                "affine.linear",
            ));
        }
        let kind = match self.kind {
            ColliderKind::Sphere { center, radius } => ColliderKind::Sphere {
                center: delta.apply_point(center),
                radius,
            },
            ColliderKind::Capsule {
                seg_a,
                seg_b,
                radius,
            } => ColliderKind::Capsule {
                seg_a: delta.apply_point(seg_a),
                seg_b: delta.apply_point(seg_b),
                radius,
            },
            ColliderKind::Box {
                center,
                rotation,
                half_extents,
            } => ColliderKind::Box {
                center: delta.apply_point(center),
                rotation: delta.linear * rotation,
                half_extents,
            },
        };
        Ok(Self {
            id: self.id.clone(),
            actor: self.actor.clone(),
            part: self.part.clone(),
            kind,
        })
    }
}

/// `(max - min) / max` of the scale components; zero when
/// uniform.
fn relative_spread(scale: Vec3) -> f32 {
    let min = scale.x.min(scale.y).min(scale.z);
    let max = scale.x.max(scale.y).max(scale.z);
    if max > 0.0 { (max - min) / max } else { 0.0 }
}

/// Splits an affine linear part into an orthonormal rotation
/// (normalized columns) and the per-axis scale (column
/// lengths). Non-finite, singular, sheared or mirrored
/// inputs are [`INVALID_COLLIDER`]: validated SAI-070 scenes
/// never produce them, so this only refuses hand-built
/// affines.
fn decompose(affine: &Affine3) -> Result<(Mat3, Vec3), ContactError> {
    let linear = affine.linear;
    if !linear.is_finite() || !affine.translation.is_finite() {
        return Err(ContactError::at(
            INVALID_COLLIDER,
            "the affine must be finite",
            "affine.linear",
        ));
    }
    let cols = [linear.col(0), linear.col(1), linear.col(2)];
    let mut scale = Vec3::ZERO;
    let mut axes = [Vec3::ZERO; 3];
    for (i, col) in cols.iter().enumerate() {
        let len = col.length();
        if !(len.is_finite() && len > 0.0) {
            return Err(ContactError::at(
                INVALID_COLLIDER,
                format!("affine column {i} has zero or non-finite length"),
                "affine.linear",
            ));
        }
        scale[i] = len;
        axes[i] = *col / len;
    }
    for (i, j) in [(0, 1), (0, 2), (1, 2)] {
        if axes[i].dot(axes[j]).abs() > 1.0e-5 {
            return Err(ContactError::at(
                INVALID_COLLIDER,
                "the affine shears its axes; a collider proxy needs rotation and per-axis scale only",
                "affine.linear",
            ));
        }
    }
    let rotation = Mat3::from_cols(axes[0], axes[1], axes[2]);
    if rotation.determinant() <= 0.0 {
        return Err(ContactError::at(
            INVALID_COLLIDER,
            "the affine mirrors space (negative determinant); collider proxies keep handedness",
            "affine.linear",
        ));
    }
    Ok((rotation, scale))
}

/// Separation state of a queried pair, classified from the
/// signed distance with the scale-aware touching band (see
/// [`CONTACT_TOLERANCE`]) around zero.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PairState {
    /// Surfaces apart by more than the touching band.
    Separated,
    /// Surfaces within the touching band of zero distance.
    Touching,
    /// Surfaces closer than minus the touching band: the
    /// negative distance is minus the penetration depth.
    Penetrating,
}

/// The answer of one pair query. `a` and `b` are the queried
/// colliders in argument order; `normal` is a world-space
/// unit vector pointing from `a` toward `b`; the points are
/// surface points in meters (for a penetrating pair,
/// `point_b` lies inside `a` along the normal by the
/// penetration depth, per the module docs).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PairReport {
    /// First collider of the queried pair.
    pub a: ColliderId,
    /// Second collider of the queried pair.
    pub b: ColliderId,
    /// Separation classification.
    pub state: PairState,
    /// Signed distance in meters: positive separated,
    /// negative penetrating (absolute value is the
    /// penetration depth).
    pub distance: Meter,
    /// Unit normal from `a` toward `b`, world space.
    pub normal: [f32; 3],
    /// Surface point on `a`, in meters.
    pub point_a: [f32; 3],
    /// Surface point on `b`, in meters.
    pub point_b: [f32; 3],
}

impl PairReport {
    /// Penetration depth in meters: positive only when
    /// penetrating, zero otherwise.
    pub fn penetration_depth(&self) -> Meter {
        if self.state == PairState::Penetrating {
            Meter(-self.distance.0)
        } else {
            Meter(0.0)
        }
    }
    /// Separation in meters: positive only when separated.
    pub fn separation(&self) -> Meter {
        if self.state == PairState::Separated {
            self.distance
        } else {
            Meter(0.0)
        }
    }
}

/// Largest dimension of a kind, in meters: the characteristic
/// size the touching band scales with. A sphere uses its
/// diameter, a capsule its segment length plus diameter, a
/// box its longest side.
fn characteristic_size(kind: &ColliderKind) -> f32 {
    let size = match kind {
        ColliderKind::Sphere { radius, .. } => 2.0 * radius.0,
        ColliderKind::Capsule {
            seg_a,
            seg_b,
            radius,
        } => seg_a.distance(*seg_b) + 2.0 * radius.0,
        ColliderKind::Box { half_extents, .. } => {
            2.0 * half_extents.x.max(half_extents.y).max(half_extents.z)
        }
    };
    if size.is_finite() && size > 0.0 {
        size
    } else {
        0.0
    }
}

/// Touching band for one pair: [`CONTACT_TOLERANCE`] scaled by
/// the pair's characteristic size (the larger collider),
/// capped at the meter-scale band itself (SAI-134). At or
/// above 1 m characteristic size this is exactly
/// [`CONTACT_TOLERANCE`], the pre-SAI-134 meter contract;
/// below 1 m the band shrinks in proportion, so a uniformly
/// scaled fixture keeps its state and relative depth instead
/// of falling into the absolute band.
fn touching_band(a: &Collider, b: &Collider) -> f32 {
    let scale = characteristic_size(&a.kind).max(characteristic_size(&b.kind));
    CONTACT_TOLERANCE * scale.min(1.0)
}

fn classify(signed: f32, band: f32) -> PairState {
    if signed < -band {
        PairState::Penetrating
    } else if signed > band {
        PairState::Separated
    } else {
        PairState::Touching
    }
}

fn report(
    a: &Collider,
    b: &Collider,
    signed: f32,
    normal: Vec3,
    point_a: Vec3,
    point_b: Vec3,
) -> PairReport {
    PairReport {
        a: a.id.clone(),
        b: b.id.clone(),
        state: classify(signed, touching_band(a, b)),
        distance: Meter(signed),
        normal: normal.to_array(),
        point_a: point_a.to_array(),
        point_b: point_b.to_array(),
    }
}

/// Unit direction for degenerate cases (coincident centers
/// or segments): the coordinate axis least aligned with
/// `reference` (ties to the earlier axis), or +X with no
/// reference. Fixed order, so results repeat bit-identically.
fn fallback_axis(reference: Option<Vec3>) -> Vec3 {
    let axes = [Vec3::X, Vec3::Y, Vec3::Z];
    match reference {
        None => Vec3::X,
        Some(r) => {
            let len_sq = r.length_squared();
            let dir = if len_sq > 0.0 && len_sq.is_finite() {
                r / len_sq.sqrt()
            } else {
                return Vec3::X;
            };
            let mut best = Vec3::X;
            let mut best_dot = f32::MAX;
            for axis in axes {
                let d = axis.dot(dir).abs();
                if d < best_dot {
                    best_dot = d;
                    best = axis;
                }
            }
            best
        }
    }
}

/// Unit normalization of a supplied direction, or `None`
/// when it is zero or non-finite. Backends validate their
/// normals through this before reporting them, so a degenerate
/// supplied direction never becomes an arbitrary normal.
fn unit_or_none(dir: Vec3) -> Option<Vec3> {
    let len_sq = dir.length_squared();
    if len_sq > 0.0 && len_sq.is_finite() {
        Some(dir / len_sq.sqrt())
    } else {
        None
    }
}

/// Direction from `from` to `to`, or the documented fallback
/// when they coincide.
fn direction_or_fallback(from: Vec3, to: Vec3, reference: Option<Vec3>) -> Vec3 {
    unit_or_none(to - from).unwrap_or_else(|| fallback_axis(reference))
}

/// Closest points between segments `p1-q1` and `p2-q2`
/// (Ericson's robust formulation); degenerate segments
/// degrade to point queries. Fixed clamp order keeps ties
/// deterministic.
///
/// The arithmetic runs in `f64` over the exact `f32` inputs
/// (SAI-134): the squared lengths `a`/`e` have units m^2 and
/// the determinant `a*e - b*b` m^4, so the pre-fix shared
/// absolute cutoff 1e-12 misjudged both at small scales —
/// at millimetre scale the crossing fixture's determinant
/// (~2e-13) fell under it while sin^2(angle) is 0.5, forcing
/// the parallel fallback and reporting separated,
/// order-dependent distances. Degeneracy is now exact (a
/// segment is a point iff its squared length is zero, at any
/// scale), and the parallel guard is relative:
/// `denom <= 1e-12 * a * e`, i.e. sin^2(angle) <= 1e-12,
/// which is dimensionless and scale-invariant. The `f64`
/// evaluation also keeps that cancellation accurate for
/// near-parallel segments, where `f32` would lose the
/// determinant entirely.
fn segment_closest(p1: Vec3, q1: Vec3, p2: Vec3, q2: Vec3) -> (Vec3, Vec3) {
    let to_d = |v: Vec3| DVec3::new(f64::from(v.x), f64::from(v.y), f64::from(v.z));
    let (p1, q1, p2, q2) = (to_d(p1), to_d(q1), to_d(p2), to_d(q2));
    let d1 = q1 - p1;
    let d2 = q2 - p2;
    let r = p1 - p2;
    let a = d1.length_squared();
    let e = d2.length_squared();
    let f = d2.dot(r);
    /// Relative parallel threshold on `denom / (a * e)`, which
    /// is sin^2 of the angle between the segments.
    const PARALLEL_REL_EPS: f64 = 1.0e-12;
    let (mut s, t);
    if a == 0.0 && e == 0.0 {
        s = 0.0;
        t = 0.0;
    } else if a == 0.0 {
        s = 0.0;
        t = (f / e).clamp(0.0, 1.0);
    } else {
        let c = d1.dot(r);
        if e == 0.0 {
            t = 0.0;
            s = (-c / a).clamp(0.0, 1.0);
        } else {
            let b = d1.dot(d2);
            let denom = a * e - b * b;
            s = if denom > PARALLEL_REL_EPS * a * e {
                ((b * f - c * e) / denom).clamp(0.0, 1.0)
            } else {
                0.0
            };
            t = ((b * s + f) / e).clamp(0.0, 1.0);
            s = ((b * t - c) / a).clamp(0.0, 1.0);
        }
    }
    let to_f = |p: DVec3, d: DVec3, u: f64| {
        let v = p + d * u;
        Vec3::new(v.x as f32, v.y as f32, v.z as f32)
    };
    (to_f(p1, d1, s), to_f(p2, d2, t))
}

/// Farthest surface point of a round proxy (sphere or
/// capsule segment) along unit `dir`; ties take `seg_a`.
fn round_support(center_or_a: Vec3, other: Option<Vec3>, radius: f32, dir: Vec3) -> Vec3 {
    let base = match other {
        None => center_or_a,
        Some(b) => {
            if b.dot(dir) > center_or_a.dot(dir) {
                b
            } else {
                center_or_a
            }
        }
    };
    base + dir * radius
}

/// Projection interval of a kind along unit `dir`:
/// `(min, max)` of `point · dir` over the volume.
fn kind_interval(kind: &ColliderKind, dir: Vec3) -> (f32, f32) {
    match kind {
        ColliderKind::Sphere { center, radius } => {
            let c = center.dot(dir);
            (c - radius.0, c + radius.0)
        }
        ColliderKind::Capsule {
            seg_a,
            seg_b,
            radius,
        } => {
            let x = seg_a.dot(dir);
            let y = seg_b.dot(dir);
            (x.min(y) - radius.0, x.max(y) + radius.0)
        }
        ColliderKind::Box {
            center,
            rotation,
            half_extents,
        } => {
            let c = center.dot(dir);
            let ext = rotation.col(0).dot(dir).abs() * half_extents.x
                + rotation.col(1).dot(dir).abs() * half_extents.y
                + rotation.col(2).dot(dir).abs() * half_extents.z;
            (c - ext, c + ext)
        }
    }
}

/// Support point (farthest surface point) of any kind along
/// unit `dir`; deterministic corner choice on ties.
fn support_point(kind: &ColliderKind, dir: Vec3) -> Vec3 {
    match kind {
        ColliderKind::Sphere { center, radius } => center + dir * radius.0,
        ColliderKind::Capsule {
            seg_a,
            seg_b,
            radius,
        } => round_support(*seg_a, Some(*seg_b), radius.0, dir),
        ColliderKind::Box {
            center,
            rotation,
            half_extents,
        } => {
            let pick = |axis: Vec3, half: f32| if axis.dot(dir) >= 0.0 { half } else { -half };
            let local = Vec3::new(
                pick(rotation.col(0), half_extents.x),
                pick(rotation.col(1), half_extents.y),
                pick(rotation.col(2), half_extents.z),
            );
            center + *rotation * local
        }
    }
}

/// Round–round kernel: two spheres/capsules reduce to their
/// core segments (a sphere is a degenerate segment).
fn round_pair(a: &Collider, b: &Collider) -> PairReport {
    let (core_a, core_b, ra, rb) = match (a.kind, b.kind) {
        (
            ColliderKind::Sphere {
                center: ca,
                radius: ra,
            },
            ColliderKind::Sphere {
                center: cb,
                radius: rb,
            },
        ) => ((ca, ca), (cb, cb), ra.0, rb.0),
        (
            ColliderKind::Sphere {
                center: ca,
                radius: ra,
            },
            ColliderKind::Capsule {
                seg_a,
                seg_b,
                radius: rb,
            },
        ) => ((ca, ca), (seg_a, seg_b), ra.0, rb.0),
        (
            ColliderKind::Capsule {
                seg_a,
                seg_b,
                radius: ra,
            },
            ColliderKind::Sphere {
                center: cb,
                radius: rb,
            },
        ) => ((seg_a, seg_b), (cb, cb), ra.0, rb.0),
        (
            ColliderKind::Capsule {
                seg_a: aa,
                seg_b: ab,
                radius: ra,
            },
            ColliderKind::Capsule {
                seg_a: ba,
                seg_b: bb,
                radius: rb,
            },
        ) => ((aa, ab), (ba, bb), ra.0, rb.0),
        _ => unreachable!("round_pair only receives round kinds"),
    };
    let (pa, pb) = segment_closest(core_a.0, core_a.1, core_b.0, core_b.1);
    let reference = if core_a.0.distance_squared(core_a.1) > 0.0 {
        Some(core_a.1 - core_a.0)
    } else if core_b.0.distance_squared(core_b.1) > 0.0 {
        Some(core_b.1 - core_b.0)
    } else {
        None
    };
    let normal = direction_or_fallback(pa, pb, reference);
    let signed = pa.distance(pb) - ra - rb;
    report(a, b, signed, normal, pa + normal * ra, pb - normal * rb)
}

/// Corners of a box in fixed sign order (x outer, z inner).
fn box_corners(center: Vec3, rotation: Mat3, half: Vec3) -> [Vec3; 8] {
    let mut corners = [Vec3::ZERO; 8];
    let mut i = 0;
    for sx in [-1.0f32, 1.0] {
        for sy in [-1.0f32, 1.0] {
            for sz in [-1.0f32, 1.0] {
                corners[i] = center + rotation * Vec3::new(sx * half.x, sy * half.y, sz * half.z);
                i += 1;
            }
        }
    }
    corners
}

/// The 12 edges as corner-index pairs, fixed order.
const BOX_EDGES: [(usize, usize); 12] = [
    (0, 1),
    (0, 2),
    (0, 4),
    (1, 3),
    (1, 5),
    (2, 3),
    (2, 6),
    (3, 7),
    (4, 5),
    (4, 6),
    (5, 7),
    (6, 7),
];

/// Smallest translation along unit `dir` that separates the
/// two projection intervals (negative when already separated
/// along it by that amount): the nearer of the two exits,
/// `min(max_a - min_b, max_b - min_a)`. For partial overlap
/// this is the intersection width, but when one interval
/// contains the other the width alone cannot separate them —
/// the contained interval must also travel its distance to
/// the nearer exit — so this adds that exit distance. It is
/// the projection radius sum minus the center distance along
/// `dir`, and the minimum over candidate axes is the
/// penetration depth (SAI-122).
fn interval_separation(ka: &ColliderKind, kb: &ColliderKind, dir: Vec3) -> f32 {
    let (min_a, max_a) = kind_interval(ka, dir);
    let (min_b, max_b) = kind_interval(kb, dir);
    (max_a - min_b).min(max_b - min_a)
}

/// Box–sphere kernel, box first: clamp the center into the
/// local box; an interior center exits through its nearest
/// face (smallest margin, first axis on ties).
fn box_sphere_pair(box_c: &Collider, sphere_c: &Collider) -> PairReport {
    let (center, rotation, half, sc, sr) = match (box_c.kind, sphere_c.kind) {
        (
            ColliderKind::Box {
                center,
                rotation,
                half_extents,
            },
            ColliderKind::Sphere {
                center: sc,
                radius: sr,
            },
        ) => (center, rotation, half_extents, sc, sr.0),
        _ => unreachable!("box_sphere_pair only receives box and sphere"),
    };
    let to_local = rotation.transpose();
    let local = to_local * (sc - center);
    let clamped = local.clamp(-half, half);
    if clamped != local {
        // Center outside: closest box point governs.
        let delta_local = local - clamped;
        let dist_core = delta_local.length();
        let normal = rotation * (delta_local / dist_core);
        let signed = dist_core - sr;
        let point_a = center + rotation * clamped;
        let point_b = sc - normal * sr;
        report(box_c, sphere_c, signed, normal, point_a, point_b)
    } else {
        // Center inside (or on) the box: nearest face exit.
        let margins = [
            half.x - local.x.abs(),
            half.y - local.y.abs(),
            half.z - local.z.abs(),
        ];
        let mut axis = 0usize;
        for i in 1..3 {
            if margins[i] < margins[axis] {
                axis = i;
            }
        }
        let component = [local.x, local.y, local.z][axis];
        let sign = if component >= 0.0 { 1.0 } else { -1.0 };
        let mut axis_local = Vec3::ZERO;
        axis_local[axis] = sign;
        let normal = rotation * axis_local;
        let signed = -(margins[axis] + sr);
        let mut face_local = local;
        face_local[axis] = sign * [half.x, half.y, half.z][axis];
        let point_a = center + rotation * face_local;
        let point_b = sc - normal * sr;
        report(box_c, sphere_c, signed, normal, point_a, point_b)
    }
}

/// Exact closest points between two boxes: B-vertices to A
/// (clamp), A-vertices to B, and the 12×12 edge pairs, in
/// that fixed order with strict-less updates.
fn box_box_closest(
    a_center: Vec3,
    a_rot: Mat3,
    a_half: Vec3,
    b_center: Vec3,
    b_rot: Mat3,
    b_half: Vec3,
) -> (f32, Vec3, Vec3) {
    let a_corners = box_corners(a_center, a_rot, a_half);
    let b_corners = box_corners(b_center, b_rot, b_half);
    let mut best = f32::MAX;
    let mut best_pair = (a_corners[0], b_corners[0]);
    let mut consider = |dist: f32, pa: Vec3, pb: Vec3| {
        if dist < best {
            best = dist;
            best_pair = (pa, pb);
        }
    };
    let to_a = a_rot.transpose();
    for corner in b_corners {
        let local = to_a * (corner - a_center);
        let clamped = local.clamp(-a_half, a_half);
        let point_a = a_center + a_rot * clamped;
        consider(point_a.distance(corner), point_a, corner);
    }
    let to_b = b_rot.transpose();
    for corner in a_corners {
        let local = to_b * (corner - b_center);
        let clamped = local.clamp(-b_half, b_half);
        let point_b = b_center + b_rot * clamped;
        consider(corner.distance(point_b), corner, point_b);
    }
    for &(i, j) in &BOX_EDGES {
        for &(k, l) in &BOX_EDGES {
            let (pa, pb) = segment_closest(a_corners[i], a_corners[j], b_corners[k], b_corners[l]);
            consider(pa.distance(pb), pa, pb);
        }
    }
    (best, best_pair.0, best_pair.1)
}

/// Box–box kernel: the 15 separating axes decide penetration
/// (minimum separation translation, first axis on ties);
/// separation falls back to the exact closest-feature
/// enumeration.
fn box_box_pair(a: &Collider, b: &Collider) -> PairReport {
    let (a_center, a_rot, a_half, b_center, b_rot, b_half) = match (a.kind, b.kind) {
        (
            ColliderKind::Box {
                center: ac,
                rotation: ar,
                half_extents: ah,
            },
            ColliderKind::Box {
                center: bc,
                rotation: br,
                half_extents: bh,
            },
        ) => (ac, ar, ah, bc, br, bh),
        _ => unreachable!("box_box_pair only receives boxes"),
    };
    let a_axes = [a_rot.col(0), a_rot.col(1), a_rot.col(2)];
    let b_axes = [b_rot.col(0), b_rot.col(1), b_rot.col(2)];
    let mut axes: Vec<Vec3> = Vec::with_capacity(15);
    axes.extend(a_axes);
    axes.extend(b_axes);
    for x in a_axes {
        for y in b_axes {
            let cross = x.cross(y);
            let len_sq = cross.length_squared();
            if len_sq > 1.0e-12 {
                axes.push(cross / len_sq.sqrt());
            }
        }
    }
    let between = b_center - a_center;
    let mut min_separation = f32::MAX;
    let mut min_axis = a_axes[0];
    let mut separated = false;
    for axis in &axes {
        let separation = interval_separation(&a.kind, &b.kind, *axis);
        if separation < -touching_band(a, b) {
            separated = true;
        }
        if separation < min_separation {
            min_separation = separation;
            min_axis = *axis;
        }
    }
    if separated {
        let (dist, pa, pb) = box_box_closest(a_center, a_rot, a_half, b_center, b_rot, b_half);
        let normal = direction_or_fallback(pa, pb, Some(between));
        report(a, b, dist, normal, pa, pb)
    } else {
        let mut normal = min_axis;
        if normal.dot(between) < 0.0 {
            normal = -normal;
        }
        let point_a = support_point(&a.kind, normal);
        let point_b = support_point(&b.kind, -normal);
        report(a, b, -min_separation, normal, point_a, point_b)
    }
}

/// Whether segment `p-q` (box-local coordinates) meets the
/// solid box `[-half, half]`, slab test over `t ∈ [0, 1]`.
fn segment_meets_box(p: Vec3, q: Vec3, half: Vec3) -> bool {
    let dir = q - p;
    let mut t_min = 0.0f32;
    let mut t_max = 1.0f32;
    for i in 0..3 {
        let (o, d, h) = (p[i], dir[i], half[i]);
        if d.abs() <= 1.0e-12 {
            if o < -h || o > h {
                return false;
            }
        } else {
            let inv = 1.0 / d;
            let mut t0 = (-h - o) * inv;
            let mut t1 = (h - o) * inv;
            if t0 > t1 {
                std::mem::swap(&mut t0, &mut t1);
            }
            t_min = t_min.max(t0);
            t_max = t_max.min(t1);
            if t_min > t_max {
                return false;
            }
        }
    }
    true
}

/// Mirror of a report with the pair swapped: ids and points
/// trade places and the normal flips, the signed distance
/// does not change.
fn swapped(mut rep: PairReport) -> PairReport {
    std::mem::swap(&mut rep.a, &mut rep.b);
    std::mem::swap(&mut rep.point_a, &mut rep.point_b);
    rep.normal = [-rep.normal[0], -rep.normal[1], -rep.normal[2]];
    rep
}

/// Box–capsule kernel, box first. Separation distance is
/// exact (endpoint clamps and box edges against the core
/// segment); penetration depth is the minimum separation
/// translation over the module-documented candidate axes.
fn box_capsule_pair(box_c: &Collider, cap_c: &Collider) -> PairReport {
    let (center, rotation, half, seg_a, seg_b, radius) = match (box_c.kind, cap_c.kind) {
        (
            ColliderKind::Box {
                center,
                rotation,
                half_extents,
            },
            ColliderKind::Capsule {
                seg_a,
                seg_b,
                radius,
            },
        ) => (center, rotation, half_extents, seg_a, seg_b, radius.0),
        _ => unreachable!("box_capsule_pair only receives box and capsule"),
    };
    let to_local = rotation.transpose();
    let la = to_local * (seg_a - center);
    let lb = to_local * (seg_b - center);
    let seg_mid = (seg_a + seg_b) * 0.5;
    let penetrating = segment_meets_box(la, lb, half) || {
        let qa = la.clamp(-half, half);
        let qb = lb.clamp(-half, half);
        la.distance(qa) < radius || lb.distance(qb) < radius
    };
    if !penetrating {
        // Exact separation: endpoint clamps plus edge pairs.
        let mut best_core = f32::MAX;
        let mut best_pair = (center, seg_a);
        let mut consider = |core: f32, pa: Vec3, seg_point: Vec3| {
            if core < best_core {
                best_core = core;
                best_pair = (pa, seg_point);
            }
        };
        for (endpoint_local, endpoint_world) in [(la, seg_a), (lb, seg_b)] {
            let clamped = endpoint_local.clamp(-half, half);
            let pa = center + rotation * clamped;
            consider(pa.distance(endpoint_world), pa, endpoint_world);
        }
        let corners = box_corners(center, rotation, half);
        for &(i, j) in &BOX_EDGES {
            let (pa, pb) = segment_closest(corners[i], corners[j], seg_a, seg_b);
            consider(pa.distance(pb), pa, pb);
        }
        let (pa, seg_point) = best_pair;
        let normal = direction_or_fallback(pa, seg_point, Some(seg_mid - center));
        let signed = best_core - radius;
        let pb = seg_point - normal * radius;
        return report(box_c, cap_c, signed, normal, pa, pb);
    }
    // Penetrating: documented candidate axes, support
    // intervals decide the minimum separation translation.
    let cap_dir = seg_b - seg_a;
    let cap_len_sq = cap_dir.length_squared();
    let cap_axis = if cap_len_sq > 0.0 {
        cap_dir / cap_len_sq.sqrt()
    } else {
        Vec3::ZERO
    };
    let box_axes = [rotation.col(0), rotation.col(1), rotation.col(2)];
    let mut axes: Vec<Vec3> = Vec::with_capacity(8);
    axes.extend(box_axes);
    if cap_len_sq > 0.0 {
        axes.push(cap_axis);
        for axis in box_axes {
            let cross = cap_axis.cross(axis);
            let len_sq = cross.length_squared();
            if len_sq > 1.0e-12 {
                axes.push(cross / len_sq.sqrt());
            }
        }
    }
    let center_dir = seg_mid - center;
    if center_dir.length_squared() > 1.0e-12 {
        axes.push(center_dir.normalize());
    }
    let mut min_separation = f32::MAX;
    let mut min_axis = box_axes[0];
    for axis in &axes {
        let separation = interval_separation(&box_c.kind, &cap_c.kind, *axis);
        if separation < min_separation {
            min_separation = separation;
            min_axis = *axis;
        }
    }
    let mut normal = min_axis;
    if normal.dot(seg_mid - center) < 0.0 {
        normal = -normal;
    }
    let point_a = support_point(&box_c.kind, normal);
    let point_b = support_point(&cap_c.kind, -normal);
    report(
        box_c,
        cap_c,
        -min_separation.max(0.0),
        normal,
        point_a,
        point_b,
    )
}

/// Queries one pair of colliders: signed distance, state,
/// normal (from `a` toward `b`) and surface points. Pure and
/// deterministic; `pair_query(b, a)` mirrors the report when
/// the normal is unique (tied minima and coincident centers
/// keep the first-candidate normal instead).
pub fn pair_query(a: &Collider, b: &Collider) -> PairReport {
    match (&a.kind, &b.kind) {
        (ColliderKind::Box { .. }, ColliderKind::Box { .. }) => box_box_pair(a, b),
        (ColliderKind::Box { .. }, ColliderKind::Sphere { .. }) => box_sphere_pair(a, b),
        (ColliderKind::Sphere { .. }, ColliderKind::Box { .. }) => swapped(box_sphere_pair(b, a)),
        (ColliderKind::Box { .. }, ColliderKind::Capsule { .. }) => box_capsule_pair(a, b),
        (ColliderKind::Capsule { .. }, ColliderKind::Box { .. }) => swapped(box_capsule_pair(b, a)),
        _ => round_pair(a, b),
    }
}

/// [`pair_query`] charging one SAI-048 unit to `ctx` first;
/// cancellation or budget exhaustion aborts with the
/// operation code and publishes nothing.
pub fn pair_query_with_context(
    ctx: &OperationContext,
    a: &Collider,
    b: &Collider,
) -> Result<PairReport, ContactError> {
    ctx.charge(1).map_err(ContactError::from)?;
    Ok(pair_query(a, b))
}

/// Options of a batch contact search.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ContactOptions {
    /// Keep pairs whose colliders share an actor (self-
    /// contact: parts of one rigged actor). Default `false`:
    /// same-actor pairs are charged and counted as
    /// examined, then filtered out before geometric
    /// testing, since adjacent parts of one actor routinely
    /// overlap by construction.
    pub include_same_actor: bool,
    /// Report pairs whose signed distance is at most this
    /// margin, in meters (negative values report only
    /// penetrating pairs). Default zero: touching or worse.
    pub contact_margin: Meter,
    /// Maximum pairs examined, filtered same-actor pairs
    /// included. Exceeding it is [`PAIR_BUDGET_EXCEEDED`],
    /// never a truncated result.
    pub max_pairs: u32,
}
impl Default for ContactOptions {
    fn default() -> Self {
        Self {
            include_same_actor: false,
            contact_margin: Meter(0.0),
            max_pairs: DEFAULT_MAX_PAIRS,
        }
    }
}

/// Result of a batch contact search with its work
/// counters (SAI-098). Every pair in the scan is examined:
/// counted against [`ContactOptions::max_pairs`] and, on
/// the `*_with_context` entry points, charged one SAI-048
/// unit before any filtering — so budget exhaustion
/// ([`PAIR_BUDGET_EXCEEDED`] or the operation budget code)
/// or cancellation aborts the whole search with no result,
/// never a partial one. A pair is then either filtered
/// (same actor, unless
/// [`ContactOptions::include_same_actor`]) or tested
/// (geometric query run); tested pairs within
/// [`ContactOptions::contact_margin`] are reported.
/// Invariant: `examined_pairs == tested_pairs +
/// filtered_pairs` and `reports.len() <= tested_pairs`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ContactBatchReport {
    /// Reported pairs, in sorted-id lexicographic order.
    pub reports: Vec<PairReport>,
    /// Every pair considered in the scan, filtered
    /// same-actor pairs included.
    pub examined_pairs: u64,
    /// Examined pairs whose geometric query ran (all
    /// examined pairs when same-actor pairs are kept).
    pub tested_pairs: u64,
    /// Examined pairs skipped before geometry by the
    /// same-actor filter (zero when same-actor pairs are
    /// kept).
    pub filtered_pairs: u64,
}

/// Batch contact search over `colliders`: every tested
/// pair (in sorted-id lexicographic order) whose signed
/// distance is within `options.contact_margin`, minus
/// same-actor pairs unless requested. Every pair in the
/// scan — filtered ones included — counts against
/// `max_pairs`. Duplicate ids are [`INVALID_COLLIDER`];
/// the pair cap is documented on [`ContactOptions`].
/// Input order never affects the output.
pub fn find_contacts(
    colliders: &[Collider],
    options: &ContactOptions,
) -> Result<Vec<PairReport>, ContactError> {
    Ok(find_contacts_detailed(colliders, options)?.reports)
}

/// [`find_contacts`] additionally charging one SAI-048 unit
/// per examined pair to `ctx` before filtering or querying
/// it, so cancellation or budget exhaustion on any pair
/// aborts the search with the operation code.
pub fn find_contacts_with_context(
    ctx: &OperationContext,
    colliders: &[Collider],
    options: &ContactOptions,
) -> Result<Vec<PairReport>, ContactError> {
    Ok(find_contacts_with_context_detailed(ctx, colliders, options)?.reports)
}

/// [`find_contacts`] with its work counters; see
/// [`ContactBatchReport`].
pub fn find_contacts_detailed(
    colliders: &[Collider],
    options: &ContactOptions,
) -> Result<ContactBatchReport, ContactError> {
    find_contacts_inner(colliders, options, None)
}

/// [`find_contacts_with_context`] with its work counters;
/// see [`ContactBatchReport`].
pub fn find_contacts_with_context_detailed(
    ctx: &OperationContext,
    colliders: &[Collider],
    options: &ContactOptions,
) -> Result<ContactBatchReport, ContactError> {
    find_contacts_inner(colliders, options, Some(ctx))
}

fn find_contacts_inner(
    colliders: &[Collider],
    options: &ContactOptions,
    ctx: Option<&OperationContext>,
) -> Result<ContactBatchReport, ContactError> {
    if !options.contact_margin.0.is_finite() {
        return Err(ContactError::at(
            INVALID_COLLIDER,
            "contact_margin must be finite, in meters",
            "contact_margin",
        ));
    }
    let mut sorted: Vec<&Collider> = colliders.iter().collect();
    sorted.sort_by(|x, y| x.id.cmp(&y.id));
    for pair in sorted.windows(2) {
        if pair[0].id == pair[1].id {
            return Err(ContactError::at(
                INVALID_COLLIDER,
                format!("duplicate collider id `{}` in one batch", pair[0].id),
                "colliders",
            ));
        }
    }
    let mut examined: u64 = 0;
    let mut tested: u64 = 0;
    let mut filtered: u64 = 0;
    let mut out = Vec::new();
    for i in 0..sorted.len() {
        for j in (i + 1)..sorted.len() {
            let (a, b) = (sorted[i], sorted[j]);
            // Every pair in the scan is examined: counted
            // against the pair cap and charged (which also
            // observes cancellation) before the same-actor
            // filter decides whether geometry runs (SAI-098).
            examined += 1;
            if examined > u64::from(options.max_pairs) {
                return Err(ContactError::new(
                    PAIR_BUDGET_EXCEEDED,
                    format!(
                        "the batch would examine more than {} pairs (cap in ContactOptions::max_pairs)",
                        options.max_pairs
                    ),
                ));
            }
            if let Some(ctx) = ctx {
                ctx.charge(1).map_err(ContactError::from)?;
            }
            if !options.include_same_actor && a.actor == b.actor {
                filtered += 1;
                continue;
            }
            tested += 1;
            let rep = pair_query(a, b);
            if rep.distance.0 <= options.contact_margin.0 {
                out.push(rep);
            }
        }
    }
    Ok(ContactBatchReport {
        reports: out,
        examined_pairs: examined,
        tested_pairs: tested,
        filtered_pairs: filtered,
    })
}

/// Ground contact of one collider against the plane
/// `y = ground_y`: signed clearance of its lowest point.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GroundReport {
    /// Collider measured.
    pub collider: ColliderId,
    /// Lowest point minus `ground_y`, in meters: positive
    /// airborne, negative below ground.
    pub clearance: Meter,
    /// Lowest point in world space, in meters.
    pub point: [f32; 3],
    /// Whether the collider penetrates the ground by more
    /// than the scale-aware touching band (see
    /// [`CONTACT_TOLERANCE`]).
    pub penetrating: bool,
}

/// Measures one collider against the ground plane
/// `y = ground_y` (the floor every SAI-086 contact target
/// ultimately rests on). Exact for all three kinds: support
/// extent in −Y.
pub fn ground_query(collider: &Collider, ground_y: Meter) -> Result<GroundReport, ContactError> {
    if !ground_y.0.is_finite() {
        return Err(ContactError::at(
            INVALID_COLLIDER,
            "ground_y must be finite, in meters",
            "ground_y",
        ));
    }
    let point = match collider.kind {
        ColliderKind::Sphere { center, radius } => center - Vec3::Y * radius.0,
        ColliderKind::Capsule {
            seg_a,
            seg_b,
            radius,
        } => {
            let lower = if seg_b.y < seg_a.y { seg_b } else { seg_a };
            lower - Vec3::Y * radius.0
        }
        ColliderKind::Box {
            center,
            rotation,
            half_extents,
        } => {
            let pick = |axis: Vec3, half: f32| if axis.y >= 0.0 { -half } else { half };
            let local = Vec3::new(
                pick(rotation.col(0), half_extents.x),
                pick(rotation.col(1), half_extents.y),
                pick(rotation.col(2), half_extents.z),
            );
            center + rotation * local
        }
    };
    let clearance = point.y - ground_y.0;
    let band = CONTACT_TOLERANCE * characteristic_size(&collider.kind).min(1.0);
    Ok(GroundReport {
        collider: collider.id.clone(),
        clearance: Meter(clearance),
        point: point.to_array(),
        penetrating: clearance < -band,
    })
}

/// Ground contact of a set, sorted by collider id, keeping
/// colliders whose clearance is at most `margin` (the
/// resting and below-ground ones at the default zero).
/// Duplicate ids are [`INVALID_COLLIDER`], as in
/// [`find_contacts`].
pub fn check_ground(
    colliders: &[Collider],
    ground_y: Meter,
    margin: Meter,
) -> Result<Vec<GroundReport>, ContactError> {
    if !margin.0.is_finite() {
        return Err(ContactError::at(
            INVALID_COLLIDER,
            "margin must be finite, in meters",
            "margin",
        ));
    }
    let mut sorted: Vec<&Collider> = colliders.iter().collect();
    sorted.sort_by(|x, y| x.id.cmp(&y.id));
    for pair in sorted.windows(2) {
        if pair[0].id == pair[1].id {
            return Err(ContactError::at(
                INVALID_COLLIDER,
                format!("duplicate collider id `{}` in one batch", pair[0].id),
                "colliders",
            ));
        }
    }
    let mut out = Vec::new();
    for collider in sorted {
        let rep = ground_query(collider, ground_y)?;
        if rep.clearance.0 <= margin.0 {
            out.push(rep);
        }
    }
    Ok(out)
}

// ---------------------------------------------------------------------
// Declared contact intervals (SAI-168): expectation and
// inspection over timed collider frames.

/// Default cap on pair queries of one interval check,
/// independent of the total pieces in the supplied frames.
pub const DEFAULT_MAX_CONTACT_CHECKS: u64 = 8192;
/// Distance unit every [`ContactIntervalReport`] measurement
/// is declared in.
pub const CONTACT_DISTANCE_UNIT: &str = "meters";
/// Evidence scope of an interval report: the analytic pair
/// query over the declared pair at the supplied sampled
/// track times — no simulation stepped, no visibility
/// measured (decision-007: coverage stays with the measure
/// that produced it).
pub const CONTACT_EVIDENCE_SCOPE: &str = "analytic_pair_query_at_sampled_track_times";

/// Clock an expectation's interval is declared on. The one
/// native clock samples carry is the motion-track clock:
/// seconds, sample `index × dt_secs` as stored by the bake
/// (`TrackSample::time_seconds`). Frame-based consumers
/// convert their frame to this clock exactly as the bake
/// does before declaring; mixing clocks is rejected by
/// construction, never converted silently.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ContactClock {
    /// Track time in seconds (`index × dt_secs` of the bake).
    TrackSeconds,
}
impl ContactClock {
    /// Unit of the interval/sample times on this clock.
    pub fn time_unit(&self) -> &'static str {
        match self {
            ContactClock::TrackSeconds => "seconds",
        }
    }
}

/// A director-declared contact expectation (SAI-168): the
/// named pair `a`/`b` must be in contact throughout the
/// half-open interval `[start_seconds, end_seconds)` on
/// `clock`, where contact allows a signed distance of at
/// most `tolerance` meters (a gap larger than the tolerance
/// fails; penetration satisfies the gap test and is
/// reported as penetration). Declared — with its numeric
/// tolerance published — before anything is measured.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ContactExpectation {
    /// First collider of the declared pair.
    pub a: ColliderId,
    /// Second collider of the declared pair.
    pub b: ColliderId,
    /// Clock the interval times are declared on.
    pub clock: ContactClock,
    /// Inclusive interval start, in `clock` units (seconds).
    pub start_seconds: f64,
    /// Exclusive interval end, in `clock` units (seconds):
    /// a sample exactly at the end is not required to hold
    /// contact, so a hand may release there.
    pub end_seconds: f64,
    /// Largest allowed signed distance, in meters: zero
    /// demands touching-or-penetrating; positive values
    /// allow that much gap.
    pub tolerance: Meter,
}
impl ContactExpectation {
    /// Builds and validates an expectation.
    pub fn new(
        a: impl Into<ColliderId>,
        b: impl Into<ColliderId>,
        clock: ContactClock,
        start_seconds: f64,
        end_seconds: f64,
        tolerance: Meter,
    ) -> Result<Self, ContactError> {
        let expectation = Self {
            a: a.into(),
            b: b.into(),
            clock,
            start_seconds,
            end_seconds,
            tolerance,
        };
        expectation.validate()?;
        Ok(expectation)
    }

    /// Rejects a self-pair, a non-finite or empty/reversed
    /// interval, and a negative or non-finite tolerance,
    /// with [`INVALID_CONTACT_EXPECTATION`].
    pub fn validate(&self) -> Result<(), ContactError> {
        if self.a == self.b {
            return Err(ContactError::at(
                INVALID_CONTACT_EXPECTATION,
                format!(
                    "a contact expectation needs two different colliders, got `{}` twice",
                    self.a
                ),
                "b",
            ));
        }
        if !self.start_seconds.is_finite() || !self.end_seconds.is_finite() {
            return Err(ContactError::at(
                INVALID_CONTACT_EXPECTATION,
                "the interval bounds must be finite, in seconds on the declared clock",
                "start_seconds",
            ));
        }
        if self.end_seconds <= self.start_seconds {
            return Err(ContactError::at(
                INVALID_CONTACT_EXPECTATION,
                format!(
                    "the half-open interval [{}, {}) is empty or reversed, in seconds",
                    self.start_seconds, self.end_seconds
                ),
                "end_seconds",
            ));
        }
        if !self.tolerance.0.is_finite() || self.tolerance.0 < 0.0 {
            return Err(ContactError::at(
                INVALID_CONTACT_EXPECTATION,
                "the tolerance must be finite and non-negative, in meters",
                "tolerance",
            ));
        }
        Ok(())
    }

    /// Whether `time_seconds` (on [`Self::clock`]) falls in
    /// the half-open interval: start inclusive, end
    /// exclusive.
    pub fn contains(&self, time_seconds: f64) -> bool {
        time_seconds >= self.start_seconds && time_seconds < self.end_seconds
    }
}

/// One piece of a [`ContactFrame`]: a derived physical proxy,
/// or a declared piece whose shape has no proxy (the caller
/// maps an [`UNSUPPORTED_COLLIDER`] derivation rejection to
/// the second form, keeping the rejection code as evidence).
/// The inspection distinguishes the two instead of treating
/// an unsupported piece as absent or, worse, as contacting.
#[derive(Clone, Debug, PartialEq)]
pub enum ContactPiece {
    /// A derived box/capsule/sphere collider.
    Collider(Collider),
    /// A named piece with no physical proxy in this module.
    Unsupported {
        /// Stable identifier of the unsupported piece.
        id: ColliderId,
        /// Derivation rejection code (for example
        /// [`UNSUPPORTED_COLLIDER`]).
        code: String,
    },
}
impl ContactPiece {
    /// Stable identifier of the piece.
    pub fn id(&self) -> &ColliderId {
        match self {
            ContactPiece::Collider(collider) => &collider.id,
            ContactPiece::Unsupported { id, .. } => id,
        }
    }
    /// The collider, when the piece has a proxy.
    pub fn collider(&self) -> Option<&Collider> {
        match self {
            ContactPiece::Collider(collider) => Some(collider),
            ContactPiece::Unsupported { .. } => None,
        }
    }
}

/// The colliders resolved at one instant of the track clock:
/// a caller-resolved sample (from a bake replay, a rehearsal
/// resolution, or direct construction) at `time_seconds`.
/// Frames are supplied in clock order; the inspection never
/// steps the scene that produced them.
#[derive(Clone, Debug, PartialEq)]
pub struct ContactFrame {
    /// Sample time on the track clock, in seconds.
    pub time_seconds: f64,
    /// Every piece resolved at this instant, in any order;
    /// the declared pair is looked up by id.
    pub pieces: Vec<ContactPiece>,
}
impl ContactFrame {
    /// A frame holding only derived colliders.
    pub fn new(time_seconds: f64, colliders: Vec<Collider>) -> Self {
        Self {
            time_seconds,
            pieces: colliders.into_iter().map(ContactPiece::Collider).collect(),
        }
    }
    /// The piece with `id`, when present in this frame.
    pub fn piece(&self, id: &ColliderId) -> Option<&ContactPiece> {
        self.pieces.iter().find(|piece| piece.id() == id)
    }
}

/// How one in-interval sample was actually checked — the
/// evidence behind its observation, kept distinct so an
/// absent or approximate sample can never read as a verified
/// exact contact.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ContactEvidenceKind {
    /// Both declared colliders were present and the analytic
    /// [`pair_query`] measured them (exact separation; exact
    /// penetration depth except for the box–capsule pair,
    /// flagged [`Self::ApproximateProxy`] instead).
    ExactPairQuery,
    /// A penetrating box–capsule pair: the separation is
    /// exact, but the penetration depth is the documented
    /// candidate-axis value of the box–capsule kernel, not
    /// an exact kernel depth.
    ApproximateProxy,
    /// A declared id is absent from this sample: nothing was
    /// measured at this instant.
    AbsentSample,
    /// A declared piece is present but has no physical proxy
    /// ([`ContactPiece::Unsupported`]): nothing was measured.
    Unsupported,
}

/// What was observed at one in-interval sample. Measured
/// observations carry the `pair_query` state, signed
/// distance, separation, penetration depth and excess over
/// the declared tolerance (`distance − tolerance`, in
/// meters; positive is a failure) in meters, plus the
/// report normal and surface points. Absent/unsupported
/// observations carry `None` measurements — absence of
/// evidence is shown, never filled in.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ContactObservation {
    /// Sample time on the declared clock, in seconds.
    pub time_seconds: f64,
    /// How this sample was checked.
    pub evidence: ContactEvidenceKind,
    /// Separation classification, when measured.
    pub state: Option<PairState>,
    /// Signed distance in meters (positive separated,
    /// negative penetrating), when measured.
    pub distance: Option<Meter>,
    /// Separation in meters (zero unless separated), when
    /// measured.
    pub separation: Option<Meter>,
    /// Penetration depth in meters (zero unless
    /// penetrating), when measured.
    pub penetration: Option<Meter>,
    /// `distance − tolerance` in meters, when measured:
    /// positive means the sample violates the expectation
    /// by that much.
    pub excess: Option<Meter>,
    /// Unit normal from `a` toward `b`, world space, when
    /// measured.
    pub normal: Option<[f32; 3]>,
    /// Surface point on `a`, in meters, when measured.
    pub point_a: Option<[f32; 3]>,
    /// Surface point on `b`, in meters, when measured.
    pub point_b: Option<[f32; 3]>,
}
impl ContactObservation {
    /// Whether this sample was measured and violates the
    /// expectation (excess over the tolerance).
    pub fn is_failure(&self) -> bool {
        matches!(self.excess, Some(excess) if excess.0 > 0.0)
    }
}

/// Verdict of an interval check, with coverage decided
/// first (see [`ContactIntervalReport`]): `Passed` and
/// `Failed` claim complete coverage of the interval;
/// anything short of that is `Incomplete`, however the
/// measured samples looked.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ContactCheckStatus {
    /// Every in-interval sample was measured exactly and
    /// satisfied the expectation.
    Passed,
    /// Every in-interval sample was measured and at least
    /// one violated the expectation (`first_failure` /
    /// `worst_failure` carry the evidence).
    Failed,
    /// Coverage is incomplete — absent or unsupported
    /// samples, no samples in the interval, or a check
    /// stopped by its budget. The verdict is unresolved;
    /// observations gathered so far are still reported.
    Incomplete,
}

/// Work and coverage accounting of an interval check: how
/// many supplied frames fell in the interval and how each
/// was disposed of. `pair_queries` counts the declared-pair
/// queries actually run — one per measured sample, bounded
/// by [`ContactCheckOptions::max_pair_queries`] however many
/// pieces the frames hold.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ContactCheckCoverage {
    /// Clock the interval and sample times were read on.
    pub clock: ContactClock,
    /// Frames supplied to the check, in-interval or not.
    pub frames_supplied: u64,
    /// Supplied frames whose time falls in the half-open
    /// interval.
    pub samples_in_interval: u64,
    /// In-interval samples where the declared pair was
    /// measured (`pair_queries` runs these).
    pub samples_checked: u64,
    /// In-interval samples missing a declared id.
    pub samples_absent: u64,
    /// In-interval samples where a declared piece has no
    /// proxy.
    pub samples_unsupported: u64,
    /// Declared-pair queries run by the check.
    pub pair_queries: u64,
    /// The check stopped early because the pair-query cap
    /// or the operation budget was exhausted: remaining
    /// in-interval samples were not examined.
    pub budget_exhausted: bool,
    /// Whether coverage is complete: at least one sample in
    /// the interval, every one of them measured, and no
    /// budget exhaustion. Only a complete check may carry a
    /// `Passed`/`Failed` verdict.
    pub complete: bool,
}

/// Options of an interval check.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ContactCheckOptions {
    /// Maximum declared-pair queries one check may run,
    /// however many pieces the frames hold. Reaching the
    /// cap stops the check as incomplete (never as a silent
    /// truncation).
    pub max_pair_queries: u64,
}
impl Default for ContactCheckOptions {
    fn default() -> Self {
        Self {
            max_pair_queries: DEFAULT_MAX_CONTACT_CHECKS,
        }
    }
}

/// Typed answer of one interval check: the echoed
/// expectation, the verdict, its coverage, every
/// in-interval observation examined (in supplied frame
/// order), and the first/worst failure when one was
/// measured. Distances/penetration/excess/tolerance are in
/// [`CONTACT_DISTANCE_UNIT`]; times are in the declared
/// clock's unit ([`ContactClock::time_unit`]).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ContactIntervalReport {
    /// The expectation that was checked, echoed verbatim.
    pub expectation: ContactExpectation,
    /// Verdict, coverage first (see [`ContactCheckStatus`]).
    pub status: ContactCheckStatus,
    /// Work/coverage accounting of the check.
    pub coverage: ContactCheckCoverage,
    /// Every in-interval observation examined, in frame
    /// order; stops where a budget stopped the check.
    pub observations: Vec<ContactObservation>,
    /// First violating measured observation, when any was
    /// measured (earliest in frame order).
    pub first_failure: Option<ContactObservation>,
    /// Worst violating measured observation, when any was
    /// measured (largest excess; ties to the earliest).
    pub worst_failure: Option<ContactObservation>,
    /// Unit of every distance-like field, in meters.
    pub distance_unit: &'static str,
    /// Unit of every time field, from the declared clock.
    pub time_unit: &'static str,
    /// What was measured, where: see
    /// [`CONTACT_EVIDENCE_SCOPE`].
    pub evidence_scope: &'static str,
}

/// Checks one declared [`ContactExpectation`] against timed
/// collider [`ContactFrame`]s (SAI-168): every supplied frame
/// inside the half-open interval is resolved by piece id and
/// measured with [`pair_query`] on the existing analytic
/// path. The declared pair is always queried as declared —
/// the same-actor batch filter of [`find_contacts`] does not
/// apply, because the director named this pair — and no
/// other pair is examined, so the work is one query per
/// measured sample however crowded the scene is. Frames
/// must be in non-decreasing clock order with unique piece
/// ids per frame. Unknown ids (present in no frame) are
/// rejected with [`UNKNOWN_COLLIDER`]; a check that cannot
/// cover the interval reports
/// [`ContactCheckStatus::Incomplete`] instead of passing.
/// Pure inspection: the frames are read, never mutated, and
/// no physics is stepped.
pub fn check_contact_interval(
    expectation: &ContactExpectation,
    frames: &[ContactFrame],
    options: &ContactCheckOptions,
) -> Result<ContactIntervalReport, ContactError> {
    check_contact_interval_inner(expectation, frames, options, None)
}

/// [`check_contact_interval`] additionally charging one
/// SAI-048 unit per in-interval sample examined to `ctx`.
/// Cancellation or budget exhaustion stops the check as
/// incomplete (observations so far are still reported), per
/// the SAI-168 contract, instead of aborting it.
pub fn check_contact_interval_with_context(
    ctx: &OperationContext,
    expectation: &ContactExpectation,
    frames: &[ContactFrame],
    options: &ContactCheckOptions,
) -> Result<ContactIntervalReport, ContactError> {
    check_contact_interval_inner(expectation, frames, options, Some(ctx))
}

fn check_contact_interval_inner(
    expectation: &ContactExpectation,
    frames: &[ContactFrame],
    options: &ContactCheckOptions,
    ctx: Option<&OperationContext>,
) -> Result<ContactIntervalReport, ContactError> {
    expectation.validate()?;
    let mut known: std::collections::BTreeSet<ColliderId> = std::collections::BTreeSet::new();
    let mut previous_time: Option<f64> = None;
    for frame in frames {
        if !frame.time_seconds.is_finite() {
            return Err(ContactError::at(
                INVALID_CONTACT_SAMPLE,
                "a contact frame time must be finite, in seconds on the declared clock",
                "time_seconds",
            ));
        }
        if let Some(previous) = previous_time
            && frame.time_seconds < previous
        {
            return Err(ContactError::at(
                INVALID_CONTACT_SAMPLE,
                format!(
                    "contact frames must be supplied in clock order ({} s after {} s)",
                    frame.time_seconds, previous
                ),
                "time_seconds",
            ));
        }
        previous_time = Some(frame.time_seconds);
        let mut ids: Vec<&ColliderId> = frame.pieces.iter().map(ContactPiece::id).collect();
        ids.sort();
        for pair in ids.windows(2) {
            if pair[0] == pair[1] {
                return Err(ContactError::at(
                    INVALID_CONTACT_SAMPLE,
                    format!("duplicate piece id `{}` in one contact frame", pair[0]),
                    "pieces",
                ));
            }
        }
        for id in ids {
            known.insert(id.clone());
        }
    }
    for (id, path) in [(&expectation.a, "a"), (&expectation.b, "b")] {
        if !known.contains(id) {
            return Err(ContactError::at(
                UNKNOWN_COLLIDER,
                format!("unknown collider id `{id}`: present in no supplied contact frame"),
                path,
            ));
        }
    }

    let samples_in_interval = frames
        .iter()
        .filter(|frame| expectation.contains(frame.time_seconds))
        .count() as u64;
    let mut observations: Vec<ContactObservation> = Vec::new();
    let mut samples_checked: u64 = 0;
    let mut samples_absent: u64 = 0;
    let mut samples_unsupported: u64 = 0;
    let mut pair_queries: u64 = 0;
    let mut budget_exhausted = false;

    'frames: for frame in frames {
        if !expectation.contains(frame.time_seconds) {
            continue;
        }
        if let Some(ctx) = ctx
            && ctx.charge(1).is_err()
        {
            budget_exhausted = true;
            break;
        }
        let piece_a = frame.piece(&expectation.a);
        let piece_b = frame.piece(&expectation.b);
        let (Some(piece_a), Some(piece_b)) = (piece_a, piece_b) else {
            samples_absent += 1;
            observations.push(ContactObservation {
                time_seconds: frame.time_seconds,
                evidence: ContactEvidenceKind::AbsentSample,
                state: None,
                distance: None,
                separation: None,
                penetration: None,
                excess: None,
                normal: None,
                point_a: None,
                point_b: None,
            });
            continue;
        };
        let (Some(collider_a), Some(collider_b)) = (piece_a.collider(), piece_b.collider()) else {
            samples_unsupported += 1;
            observations.push(ContactObservation {
                time_seconds: frame.time_seconds,
                evidence: ContactEvidenceKind::Unsupported,
                state: None,
                distance: None,
                separation: None,
                penetration: None,
                excess: None,
                normal: None,
                point_a: None,
                point_b: None,
            });
            continue;
        };
        if pair_queries >= options.max_pair_queries {
            budget_exhausted = true;
            break 'frames;
        }
        pair_queries += 1;
        samples_checked += 1;
        let rep = pair_query(collider_a, collider_b);
        let approximate = rep.state == PairState::Penetrating
            && matches!(
                (&collider_a.kind, &collider_b.kind),
                (ColliderKind::Box { .. }, ColliderKind::Capsule { .. })
                    | (ColliderKind::Capsule { .. }, ColliderKind::Box { .. })
            );
        observations.push(ContactObservation {
            time_seconds: frame.time_seconds,
            evidence: if approximate {
                ContactEvidenceKind::ApproximateProxy
            } else {
                ContactEvidenceKind::ExactPairQuery
            },
            state: Some(rep.state),
            distance: Some(rep.distance),
            separation: Some(rep.separation()),
            penetration: Some(rep.penetration_depth()),
            excess: Some(Meter(rep.distance.0 - expectation.tolerance.0)),
            normal: Some(rep.normal),
            point_a: Some(rep.point_a),
            point_b: Some(rep.point_b),
        });
    }

    let mut first_failure: Option<ContactObservation> = None;
    let mut worst_failure: Option<ContactObservation> = None;
    for observation in &observations {
        if !observation.is_failure() {
            continue;
        }
        if first_failure.is_none() {
            first_failure = Some(observation.clone());
        }
        let worse = match (&worst_failure, observation.excess) {
            (None, _) => true,
            (Some(worst), Some(excess)) => {
                excess.0 > worst.excess.map_or(f32::MIN, |worst_excess| worst_excess.0)
            }
            (Some(_), None) => false,
        };
        if worse {
            worst_failure = Some(observation.clone());
        }
    }

    let complete = !budget_exhausted
        && samples_in_interval > 0
        && samples_checked == samples_in_interval
        && samples_absent == 0
        && samples_unsupported == 0;
    let status = if !complete {
        ContactCheckStatus::Incomplete
    } else if first_failure.is_some() {
        ContactCheckStatus::Failed
    } else {
        ContactCheckStatus::Passed
    };
    Ok(ContactIntervalReport {
        expectation: expectation.clone(),
        status,
        coverage: ContactCheckCoverage {
            clock: expectation.clock,
            frames_supplied: frames.len() as u64,
            samples_in_interval,
            samples_checked,
            samples_absent,
            samples_unsupported,
            pair_queries,
            budget_exhausted,
            complete,
        },
        observations,
        first_failure,
        worst_failure,
        distance_unit: CONTACT_DISTANCE_UNIT,
        time_unit: expectation.clock.time_unit(),
        evidence_scope: CONTACT_EVIDENCE_SCOPE,
    })
}
