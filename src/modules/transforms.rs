//! Hierarchical transforms, pivots and semantic part identity
//! (SAI-070).
//!
//! This module extends the canonical resolver of
//! [`super`] — it does not add a second scene model. A legacy
//! instance declares only `position` (its local translation, in
//! meters) plus an optional `parent`; that document keeps its
//! exact meaning here: identity rotation, unit scale and a zero
//! pivot compose to the same world positions the v1 translation
//! sum produced (see the legacy regression tests).
//!
//! ## Node model
//!
//! Each node may add a [`LocalTransform`] beside its `position`:
//! a rotation quaternion, a per-axis scale and an explicit pivot.
//! The node's local affine map from geometry points (offsets from
//! the node origin, in meters) into its parent's space is
//!
//! `local(p) = position + pivot + R*S*(p - pivot)`
//!
//! where `R` is the rotation, `S` the scale (applied first) and
//! `position` is the effective translation: the trajectory sample
//! at the resolved frame when the instance declares one, its
//! static `position` otherwise. World affines compose down the
//! parent chain: `world(child) = world(parent) ∘ local(child)`.
//! A parent's rotation and scale therefore move and deform the
//! whole subtree, deterministically, and sampling any frame in
//! any order recomputes the same pose (the resolver is a pure
//! function of the scene and the frame integer, as in SAI-012).
//!
//! ## Conventions (the documented contract)
//!
//! - Axes: right-handed, Y up — the same world the v1 camera
//!   base and the SAI-069 mesh generation already use.
//! - Units: lengths are meters ([`Meter`]); the pivot is a length
//!   triple in meters. Scale components are dimensionless and
//!   must be positive (a mirrored hierarchy flips handedness and
//!   is rejected, never silently applied). Angles enter only
//!   through quaternions, never as bare degrees.
//! - Quaternion wire form: `[x, y, z, w]`, Hamilton convention,
//!   rotating a vector `v` as `q * v * q⁻¹` (glam
//!   `Quat::from_xyzw`). The resolver normalizes the quaternion
//!   before use, so `[2x, 2y, 2z, 2w]` means the same rotation;
//!   a zero or non-finite quaternion is rejected. Example:
//!   `+90°` about Y is `[0, sin(45°), 0, cos(45°)]` and maps
//!   `+X` to `−Z`.
//! - Pivot: the point at offset `pivot` from the node origin is
//!   invariant under the node's own rotation/scale — it lands at
//!   `position + pivot` in parent space — while the origin itself
//!   orbits it. A zero pivot (the default) is the legacy case.
//!
//! ## Identity vs. renderable parts
//!
//! An instance id names a renderable part (one box or sphere).
//! Semantic identity is separate: `actor` names the actor the
//! part belongs to (default: the instance id itself, so legacy
//! documents give every instance its own actor) and `part` names
//! the part within the actor (for example `torso` or `proxy`).
//! `representation` is a free-form validated label for the kind
//! of stand-in (`proxy`, `articulated`, `cinematic`, …) — LOD
//! groundwork only; SAI-070 never branches geometry on it.
//!
//! Swapping a part's representation — different form, size or
//! label, same `actor`/`part` — therefore keeps the actor's
//! identity and every reference to it (camera target, subject)
//! intact, while `(actor, part)` stays unique in a scene: two
//! instances claiming the same part of the same actor would make
//! ownership ambiguous and are rejected with
//! [`AMBIGUOUS_OWNERSHIP`].
//!
//! ## Bounds and errors
//!
//! Traversal is bounded: hierarchy depth is capped at
//! [`MAX_HIERARCHY_DEPTH`] and the context-aware resolver
//! charges one operation-budget unit per instance (SAI-048), so
//! a hostile document fails with a stable code instead of
//! hanging. [`super::Assembly::validate`] rejects cycles
//! (existing `parent_cycle`), excessive depth, non-finite or
//! non-positive transform components and ambiguous ownership
//! before any pose is certified. The plain `resolve` entry
//! points stay total for unvalidated scenes — exactly like the
//! SAI-012 trajectory reserve, a cycle or an over-deep chain in
//! an unvalidated scene resolves deterministically from the
//! closing edge treated as a root; validation is the gate.

use super::{Resolved, SceneError, valid_id};
use crate::operation::{OperationContext, OperationError};
use crate::scene::Meter;
use glam::{Mat3, Quat, Vec3};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// The hierarchy declares a chain deeper than
/// [`MAX_HIERARCHY_DEPTH`].
pub const HIERARCHY_TOO_DEEP: &str = "hierarchy_too_deep";
/// A transform component is non-finite, the quaternion is zero,
/// or a scale component is not positive.
pub const INVALID_TRANSFORM: &str = "invalid_transform";
/// Two instances claim the same `(actor, part)` without saying
/// which one owns the part.
pub const AMBIGUOUS_OWNERSHIP: &str = "ambiguous_ownership";

/// Maximum parent-chain depth of a validated scene. The v1
/// instance cap (64) already bounds work; this cap names the
/// hierarchy limit itself so the rejection is stable and the
/// resolver's bounded walk never recurses.
pub const MAX_HIERARCHY_DEPTH: usize = 32;

/// Local rotation/scale/pivot of one node (SAI-070), declared
/// beside the instance `position` translation. Every field is
/// optional; an absent field is the identity for that part, so
/// `{"transform": {"rotation": [0, 0.7071, 0, 0.7071]}}` rotates
/// about the origin while keeping the legacy position.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LocalTransform {
    /// Rotation quaternion `[x, y, z, w]` (see the module
    /// conventions); normalized before use on resolve.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rotation: Option<[f32; 4]>,
    /// Per-axis scale in [x, y, z]; each component must be a
    /// positive finite number. Absent means `[1, 1, 1]`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scale: Option<[f32; 3]>,
    /// Pivot offset from the node origin, in meters; the point
    /// at this offset is invariant under this node's own
    /// rotation/scale. Absent means the origin.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pivot: Option<[Meter; 3]>,
}

impl LocalTransform {
    /// The identity local transform: no rotation, unit scale,
    /// zero pivot — the legacy translation-only node.
    pub fn identity() -> Self {
        Self::default()
    }

    /// Whether every component is absent (or explicitly the
    /// identity), so the node resolves exactly as v1 did.
    pub fn is_identity(&self) -> bool {
        let rotation_ok = self.rotation.is_none_or(|q| q == [0.0, 0.0, 0.0, 1.0]);
        let scale_ok = self.scale.is_none_or(|s| s == [1.0, 1.0, 1.0]);
        let pivot_ok = self.pivot.is_none_or(|p| p.iter().all(|v| v.0 == 0.0));
        rotation_ok && scale_ok && pivot_ok
    }

    /// Pivot offset in meters (zero when undeclared).
    pub fn pivot_vec(&self) -> Vec3 {
        self.pivot
            .map_or(Vec3::ZERO, |p| Vec3::new(p[0].0, p[1].0, p[2].0))
    }

    /// Sanitized linear part `R*S`. Declared values that
    /// validation would reject (zero/non-finite quaternion,
    /// non-finite or non-positive scale) fall back componentwise
    /// to the identity here, so resolving an unvalidated scene
    /// stays total and finite; [`Self::validate`] is the gate
    /// that names the rejection.
    pub fn linear(&self) -> Mat3 {
        let rotation = match self.rotation {
            Some(q) if q.iter().all(|v| v.is_finite()) => {
                let quat = Quat::from_xyzw(q[0], q[1], q[2], q[3]);
                let len_sq = quat.length_squared();
                if len_sq > 0.0 && len_sq.is_finite() {
                    Mat3::from_quat(quat.normalize())
                } else {
                    Mat3::IDENTITY
                }
            }
            _ => Mat3::IDENTITY,
        };
        let scale = self.scale.map_or(Vec3::ONE, |s| {
            Vec3::new(
                sanitize_scale(s[0]),
                sanitize_scale(s[1]),
                sanitize_scale(s[2]),
            )
        });
        rotation * Mat3::from_cols(Vec3::X * scale.x, Vec3::Y * scale.y, Vec3::Z * scale.z)
    }

    /// Local affine map into parent space for the given
    /// effective translation (the instance `position`, or its
    /// trajectory sample at the resolved frame):
    /// `p ↦ translation + pivot + R*S*(p − pivot)`.
    pub fn affine(&self, translation: Vec3) -> Affine3 {
        let linear = self.linear();
        let pivot = self.pivot_vec();
        Affine3 {
            linear,
            translation: translation + pivot - linear * pivot,
        }
    }

    /// Validates this transform for instance `i`: finite
    /// components everywhere, a non-zero quaternion and positive
    /// scale components, each rejection naming its datum path.
    pub fn validate(&self, i: usize) -> Result<(), SceneError> {
        let prefix = format!("instances[{i}].transform");
        if let Some(q) = &self.rotation {
            for (k, v) in q.iter().enumerate() {
                if !v.is_finite() {
                    return Err(SceneError::with_path(
                        INVALID_TRANSFORM,
                        "The rotation quaternion is not a finite number",
                        format!("{prefix}.rotation[{k}]"),
                    ));
                }
            }
            let len_sq: f32 = q.iter().map(|v| v * v).sum();
            if !(len_sq > 0.0 && len_sq.is_finite()) {
                return Err(SceneError::with_path(
                    INVALID_TRANSFORM,
                    "The rotation quaternion has zero length",
                    format!("{prefix}.rotation"),
                ));
            }
        }
        if let Some(s) = &self.scale {
            for (k, v) in s.iter().enumerate() {
                if !(v.is_finite() && *v > 0.0) {
                    return Err(SceneError::with_path(
                        INVALID_TRANSFORM,
                        "The scale component is not a positive finite number",
                        format!("{prefix}.scale[{k}]"),
                    ));
                }
            }
        }
        if let Some(p) = &self.pivot {
            for (k, v) in p.iter().enumerate() {
                if !v.0.is_finite() {
                    return Err(SceneError::with_path(
                        INVALID_TRANSFORM,
                        "The pivot is not a finite number of meters",
                        format!("{prefix}.pivot[{k}]"),
                    ));
                }
            }
        }
        Ok(())
    }
}

/// One validated scale component that survives sanitization, or
/// the unit fallback an unvalidated scene resolves with.
fn sanitize_scale(value: f32) -> f32 {
    if value.is_finite() && value > 0.0 {
        value
    } else {
        1.0
    }
}

/// Affine map `p ↦ linear * p + translation` between a node's
/// geometry space and its parent (or the world, once composed).
/// [`Resolved::world_linear`](super::Resolved) carries the
/// linear part and `world` the image of the origin, so legacy
/// consumers reading only the position see the v1 values.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Affine3 {
    /// Linear part (rotation composed with scale).
    pub linear: Mat3,
    /// Image of the local origin.
    pub translation: Vec3,
}

impl Affine3 {
    /// The identity map.
    pub fn identity() -> Self {
        Self {
            linear: Mat3::IDENTITY,
            translation: Vec3::ZERO,
        }
    }

    /// `self ∘ child`: apply `child` first, then `self`. This is
    /// the composition step that propagates a parent's rotation
    /// and scale to its children.
    pub fn compose(&self, child: &Affine3) -> Affine3 {
        Affine3 {
            linear: self.linear * child.linear,
            translation: self.linear * child.translation + self.translation,
        }
    }

    /// Maps a point from local geometry space.
    pub fn apply_point(&self, point: Vec3) -> Vec3 {
        self.linear * point + self.translation
    }

    /// Maps a direction/offset (no translation).
    pub fn apply_vector(&self, vector: Vec3) -> Vec3 {
        self.linear * vector
    }

    /// Inverse of the linear part, for ray casting in local
    /// space. Sanitized locals always compose to a positive
    /// determinant, so the inverse is finite; a singular input
    /// (only constructible by hand) yields the identity instead
    /// of non-finite components.
    pub fn inverse_linear(&self) -> Mat3 {
        let det = self.linear.determinant();
        if det.is_finite() && det != 0.0 {
            self.linear.inverse()
        } else {
            Mat3::IDENTITY
        }
    }
}

/// Effective semantic actor of an instance: the declared
/// `actor`, or the instance id itself (the legacy default, where
/// every instance is its own actor).
pub fn effective_actor(instance_id: &str, actor: Option<&str>) -> String {
    actor.map_or_else(|| instance_id.to_string(), str::to_string)
}

/// Validates the semantic identity fields of instance `i`:
/// when declared, `actor`, `part` and `representation` must be
/// scene identifiers ([`valid_id`]).
pub fn validate_identity(
    i: usize,
    actor: Option<&str>,
    part: Option<&str>,
    representation: Option<&str>,
) -> Result<(), SceneError> {
    for (field, value) in [
        ("actor", actor),
        ("part", part),
        ("representation", representation),
    ] {
        if let Some(v) = value
            && !valid_id(v)
        {
            return Err(SceneError::with_path(
                super::INVALID_SCENE,
                format!("Incorrect {field} identifier"),
                format!("instances[{i}].{field}"),
            ));
        }
    }
    Ok(())
}

/// Rejects two instances claiming the same `(actor, part)`:
/// records declared parts in declaration order and names the
/// second claim with [`AMBIGUOUS_OWNERSHIP`]. Instances without
/// a part never collide — they are the actor's own body.
pub fn check_part_ownership(
    claims: &mut BTreeMap<(String, String), usize>,
    i: usize,
    actor: &str,
    part: Option<&str>,
) -> Result<(), SceneError> {
    let Some(part) = part else {
        return Ok(());
    };
    let key = (actor.to_string(), part.to_string());
    if claims.insert(key, i).is_some() {
        return Err(SceneError::with_path(
            AMBIGUOUS_OWNERSHIP,
            format!("Two instances claim part {part} of actor {actor}"),
            format!("instances[{i}].part"),
        ));
    }
    Ok(())
}

/// Rejects a parent chain deeper than [`MAX_HIERARCHY_DEPTH`],
/// naming the first instance (in declaration order) whose chain
/// exceeds the cap. The walk is memoized and bounded by the
/// instance count, so it terminates even on a cyclic scene —
/// though [`super::Assembly::validate`] checks cycles first.
pub fn check_hierarchy_depth(
    index: &BTreeMap<&str, usize>,
    parents: &[Option<&str>],
) -> Result<(), SceneError> {
    let mut depth: Vec<Option<usize>> = vec![None; parents.len()];
    for start in 0..parents.len() {
        if depth[start].is_some() {
            continue;
        }
        let mut path: Vec<usize> = Vec::new();
        let mut current = start;
        let base = loop {
            if let Some(d) = depth[current] {
                break d;
            }
            if path.contains(&current) || path.len() > parents.len() {
                // A cycle (already rejected on the validated
                // path) or a walk longer than the scene: stop
                // here so the check itself stays total.
                break 0;
            }
            path.push(current);
            match parents[current] {
                Some(p) => match index.get(p) {
                    Some(&next) => current = next,
                    None => break 0,
                },
                None => break 0,
            }
        };
        let mut d = base;
        for &node in path.iter().rev() {
            if parents[node].is_some() {
                d += 1;
            }
            depth[node] = Some(d);
            if d > MAX_HIERARCHY_DEPTH {
                return Err(SceneError::with_path(
                    HIERARCHY_TOO_DEEP,
                    format!("The hierarchy exceeds {MAX_HIERARCHY_DEPTH} levels"),
                    format!("instances[{node}].parent"),
                ));
            }
        }
    }
    Ok(())
}

/// World position of an actor's anchor part: the first declared
/// instance (in resolution order) carrying the actor identity.
/// `None` when no part declares the actor. The anchor is a
/// reference convenience only — identity itself is the actor
/// name, stable across representation swaps of every part.
pub fn actor_world<'a>(resolved: &'a [Resolved], actor: &str) -> Option<&'a Resolved> {
    resolved.iter().find(|r| r.actor == actor)
}

/// Pixel measure of one semantic actor over its parts (SAI-070,
/// AC3): `isolated_px` counts each pixel hit by any of the
/// actor's parts exactly once — the union of the part masks,
/// never their sum — and `visible_px` counts the pixels where
/// the nearest hit overall belongs to the actor. Overlapping
/// parts of the same actor (a torso inside a proxy shell, say)
/// therefore cannot double-count a pixel.
#[derive(Clone, Debug)]
pub struct ActorMeasurement {
    /// Semantic actor measured.
    pub actor: String,
    /// Renderable parts carrying the actor identity.
    pub parts: usize,
    /// Pixels hit by at least one part (union, counted once).
    pub isolated_px: u32,
    /// Pixels whose nearest hit belongs to the actor.
    pub visible_px: u32,
    /// `isolated_px - visible_px`.
    pub occluded_px: u32,
}

/// Measures one actor's mask union against a resolved scene.
/// Pure function of the resolved poses and the camera, like
/// [`super::draw_with`]: reordering frames or instances changes
/// no count (nearest-hit ties keep the smallest instance id).
pub fn measure_actor(
    resolved: &[Resolved],
    camera: &super::ResolvedCamera,
    actor: &str,
) -> ActorMeasurement {
    let core = measure_matching(resolved, camera, &|r| r.actor == actor);
    ActorMeasurement {
        actor: actor.to_string(),
        parts: core.parts,
        isolated_px: core.isolated_px,
        visible_px: core.visible_px,
        occluded_px: core.isolated_px - core.visible_px,
    }
}

/// One covering instance in a [`GroupMeasurement`]: how many of
/// the group's pixels it covers and the depth of the closest
/// covered point, in centimeters.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GroupOccluder {
    /// Instance identifier of the covering part.
    pub by: String,
    /// Group pixels covered by that instance.
    pub px: u32,
    /// Depth of the closest covered point, in centimeters.
    pub depth_cm: u32,
}

/// Pixel measure of a group of semantic actors over their parts
/// (SAI-077): the union generalization of [`measure_actor`] to
/// several SAI-070 actor identities. `isolated_px` counts each
/// pixel hit by any part of any actor in the group exactly
/// once — never the sum over actors or parts — and
/// `visible_px` counts pixels whose nearest hit belongs to the
/// group. One pass measures the whole group per frame however
/// many constraints later judge the observation, so bounded
/// cost does not grow with the number of constraints.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GroupMeasurement {
    /// Actors measured, sorted and deduplicated.
    pub actors: Vec<String>,
    /// Renderable parts carrying any of the actors.
    pub parts: usize,
    /// Pixels hit by at least one group part (union, counted once).
    pub isolated_px: u32,
    /// Pixels whose nearest hit belongs to the group.
    pub visible_px: u32,
    /// `isolated_px - visible_px`.
    pub occluded_px: u32,
    /// Whether any group pixel touches the frame edge.
    pub clipped: bool,
    /// Covering instances, sorted by instance identifier.
    pub occluders: Vec<GroupOccluder>,
}

/// Measures a group of actors' mask union against a resolved
/// scene in a single pass. Pure and deterministic like
/// [`measure_actor`]: reordering instances changes no count
/// and the occluder breakdown is sorted by instance identifier.
pub fn measure_group(
    resolved: &[Resolved],
    camera: &super::ResolvedCamera,
    actors: &[String],
) -> GroupMeasurement {
    let mut group: Vec<String> = actors.to_vec();
    group.sort();
    group.dedup();
    let core = measure_matching(resolved, camera, &|r| group.contains(&r.actor));
    let occluders: Vec<GroupOccluder> = core
        .occluders
        .into_iter()
        .map(|(by, (px, depth))| GroupOccluder {
            by,
            px,
            depth_cm: (100.0 * depth).round() as u32,
        })
        .collect();
    GroupMeasurement {
        actors: group,
        parts: core.parts,
        isolated_px: core.isolated_px,
        visible_px: core.visible_px,
        occluded_px: core.isolated_px - core.visible_px,
        clipped: core.clipped,
        occluders,
    }
}

struct CoreMeasure {
    parts: usize,
    isolated_px: u32,
    visible_px: u32,
    clipped: bool,
    occluders: std::collections::BTreeMap<String, (u32, f32)>,
}

/// Shared single-pass union measure behind [`measure_actor`]
/// and [`measure_group`]: `in_group` selects the parts whose
/// masks union into `isolated_px`.
fn measure_matching(
    resolved: &[Resolved],
    camera: &super::ResolvedCamera,
    in_group: &dyn Fn(&Resolved) -> bool,
) -> CoreMeasure {
    let ids: Vec<String> = resolved.iter().map(|r| r.id.clone()).collect();
    let parts = resolved.iter().filter(|r| in_group(r)).count();
    let mut isolated = 0u32;
    let mut visible = 0u32;
    let mut clipped = false;
    let mut occluders: std::collections::BTreeMap<String, (u32, f32)> =
        std::collections::BTreeMap::new();
    for y in 0..crate::scene::H {
        for x in 0..crate::scene::W {
            let d = camera.ray(x, y);
            let mut first: Option<(f32, usize)> = None;
            let mut own: Option<(f32, usize)> = None;
            for (i, r) in resolved.iter().enumerate() {
                let Some((t, _)) = super::impact(r, camera.eye, d) else {
                    continue;
                };
                first = super::better(first, t, i, &ids);
                if in_group(r) {
                    own = super::better(own, t, i, &ids);
                }
            }
            if own.is_some() {
                isolated += 1;
                if x == 0 || y == 0 || x == crate::scene::W - 1 || y == crate::scene::H - 1 {
                    clipped = true;
                }
                if first.map(|(_, i)| i) == own.map(|(_, i)| i) {
                    visible += 1;
                } else if let Some((t, i)) = first {
                    let entry = occluders
                        .entry(resolved[i].id.clone())
                        .or_insert((0, f32::INFINITY));
                    entry.0 += 1;
                    entry.1 = entry.1.min(t);
                }
            }
        }
    }
    CoreMeasure {
        parts,
        isolated_px: isolated,
        visible_px: visible,
        clipped,
        occluders,
    }
}

/// Converts an operation abort into the scene error shape,
/// preserving its stable code.
impl From<OperationError> for SceneError {
    fn from(err: OperationError) -> Self {
        SceneError {
            code: err.code,
            message: err.message,
            path: None,
        }
    }
}

/// Charges one budget unit of this resolver to `ctx` when
/// present; the plain entry points pass `None` (unlimited).
pub fn charge_node(ctx: Option<&OperationContext>) -> Result<(), SceneError> {
    match ctx {
        Some(ctx) => ctx.charge(1).map_err(SceneError::from),
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::modules::{Assembly, Camera, CameraMode, Form, Instance, Road};
    use crate::operation::{OPERATION_BUDGET_EXCEEDED, OPERATION_CANCELLED, OperationContext};

    /// sin/cos of 45 degrees: the half-turn quaternion parts.
    const S: f32 = std::f32::consts::FRAC_1_SQRT_2;

    fn inst(id: &str, form: Form, position: [f32; 3]) -> Instance {
        let (size, radius) = match form {
            Form::Box => (Some([1.0, 1.0, 1.0]), None),
            Form::Sphere => (None, Some(0.5)),
        };
        Instance {
            id: id.to_string(),
            form,
            size,
            radius,
            position,
            parent: None,
            trajectory: None,
            transform: None,
            actor: None,
            part: None,
            representation: None,
        }
    }

    fn assembly(instances: Vec<Instance>, subject: &str) -> Assembly {
        Assembly {
            version: 1,
            name: "t".to_string(),
            road: Road {
                x_limits: [-9.0, 9.0],
                z_limits: [-1.5, 1.5],
            },
            camera: Camera {
                eye: [0.0, 24.0, 0.0],
                eye_end: None,
                target: [0.0, 0.0, 0.0],
                target_actor: None,
                fov_deg: 38.0,
                up: Some([0.0, 0.0, -1.0]),
                mode: CameraMode::Fixed,
            },
            subject: subject.to_string(),
            instances,
            rig: None,
            clip: None,
            motion_track: None,
        }
    }

    fn resolved<'a>(scene: &'a [Resolved], id: &str) -> &'a Resolved {
        scene.iter().find(|r| r.id == id).expect("resolved")
    }

    fn assert_vec(actual: Vec3, expected: Vec3) {
        assert!(
            (actual - expected).length() < 1e-5,
            "expected {expected:?}, got {actual:?}"
        );
    }

    /// AC2 known answer: +90 degrees about Y maps +X to -Z, so a
    /// child at local (1,0,0) of a rotated parent at the origin
    /// lands at (0,0,-1), and its own +X extent lands at -Z too.
    #[test]
    fn parent_rotation_propagates_to_child() {
        let mut parent = inst("p", Form::Box, [0.0, 0.0, 0.0]);
        parent.transform = Some(LocalTransform {
            rotation: Some([0.0, S, 0.0, S]),
            scale: None,
            pivot: None,
        });
        let mut child = inst("c", Form::Sphere, [1.0, 0.0, 0.0]);
        child.parent = Some("p".to_string());
        let scene = assembly(vec![parent, child], "c");
        scene.validate().unwrap();
        let out = super::super::resolve(&scene);
        assert_vec(resolved(&out, "c").world, Vec3::new(0.0, 0.0, -1.0));
        assert_vec(
            resolved(&out, "c").world_affine().apply_point(Vec3::X),
            Vec3::new(0.0, 0.0, -2.0),
        );
    }

    /// Scale propagates through the chain and the pivot point
    /// stays invariant under its own node's rotation.
    #[test]
    fn scale_and_pivot_known_answers() {
        let mut parent = inst("p", Form::Box, [10.0, 0.0, 0.0]);
        parent.transform = Some(LocalTransform {
            rotation: None,
            scale: Some([2.0, 2.0, 2.0]),
            pivot: None,
        });
        let mut child = inst("c", Form::Box, [1.0, 0.0, 0.0]);
        child.parent = Some("p".to_string());
        let scene = assembly(vec![parent, child], "c");
        let out = super::super::resolve(&scene);
        assert_vec(resolved(&out, "c").world, Vec3::new(12.0, 0.0, 0.0));
        // Unit box scaled by 2: half extent 1.0 in world X.
        let b = resolved(&out, "c").bounds();
        assert!((b.max[0] - 13.0).abs() < 1e-5, "{b:?}");
        assert!((b.min[0] - 11.0).abs() < 1e-5, "{b:?}");

        // Pivot: 180 degrees about Y around pivot (1,0,0) at the
        // origin: the pivot stays at (1,0,0), the origin orbits
        // to (2,0,0).
        let pivot = LocalTransform {
            rotation: Some([0.0, 1.0, 0.0, 0.0]),
            scale: None,
            pivot: Some([Meter(1.0), Meter(0.0), Meter(0.0)]),
        };
        let affine = pivot.affine(Vec3::ZERO);
        assert_vec(affine.translation, Vec3::new(2.0, 0.0, 0.0));
        assert_vec(
            affine.apply_point(Vec3::new(1.0, 0.0, 0.0)),
            Vec3::new(1.0, 0.0, 0.0),
        );
        assert_vec(affine.apply_point(Vec3::ZERO), Vec3::new(2.0, 0.0, 0.0));
    }

    /// Quaternion convention (AC1): [x,y,z,w], Hamilton,
    /// right-handed Y-up; +90 degrees about Z maps +X to +Y and
    /// a non-unit quaternion means the same rotation.
    #[test]
    fn quaternion_convention_and_normalization() {
        for q in [[0.0, 0.0, S, S], [0.0, 0.0, 2.0 * S, 2.0 * S]] {
            let t = LocalTransform {
                rotation: Some(q),
                scale: None,
                pivot: None,
            };
            assert_vec(t.affine(Vec3::ZERO).apply_vector(Vec3::X), Vec3::Y);
        }
    }

    /// Three-level chain, hand-composed: grandparent +90° about
    /// Y at (1,0,0), parent at local (1,0,0) rotated +90° about
    /// Z, child at local (1,0,0) lands at (1,1,-1).
    #[test]
    fn three_level_chain_known_answer() {
        let mut gp = inst("gp", Form::Box, [1.0, 0.0, 0.0]);
        gp.transform = Some(LocalTransform {
            rotation: Some([0.0, S, 0.0, S]),
            scale: None,
            pivot: None,
        });
        let mut p = inst("p", Form::Box, [1.0, 0.0, 0.0]);
        p.parent = Some("gp".to_string());
        p.transform = Some(LocalTransform {
            rotation: Some([0.0, 0.0, S, S]),
            scale: None,
            pivot: None,
        });
        let mut c = inst("c", Form::Sphere, [1.0, 0.0, 0.0]);
        c.parent = Some("p".to_string());
        let scene = assembly(vec![gp, p, c], "c");
        let out = super::super::resolve(&scene);
        assert_vec(resolved(&out, "p").world, Vec3::new(1.0, 0.0, -1.0));
        assert_vec(resolved(&out, "c").world, Vec3::new(1.0, 1.0, -1.0));
    }

    /// AC1 legacy regression: the published v1 document (no
    /// `transform`/`actor` fields anywhere) resolves to the same
    /// worlds as the translation sum, with identity linear
    /// parts and each instance as its own actor; serializing it
    /// back introduces no new keys.
    #[test]
    fn legacy_translation_only_document_resolves_identically() {
        let scene: Assembly =
            serde_json::from_str(include_str!("../../examples/modulos.json")).unwrap();
        scene.validate().unwrap();
        let out = super::super::resolve(&scene);
        for (id, expected) in [
            ("M1", Vec3::new(-6.0, -0.3, 0.0)),
            ("M2", Vec3::new(0.0, -0.3, 0.0)),
            ("M3", Vec3::new(6.0, -0.3, 0.0)),
            ("L1", Vec3::new(-6.0, 1.0, 1.25)),
            ("L2", Vec3::new(0.0, 1.0, 1.25)),
            ("L3", Vec3::new(6.0, 1.0, 1.25)),
        ] {
            let r = resolved(&out, id);
            assert_vec(r.world, expected);
            assert_eq!(r.world_linear, glam::Mat3::IDENTITY, "{id}");
            assert_eq!(r.actor, id, "{id} defaults to its own actor");
            assert_eq!(r.part, None, "{id}");
            assert_eq!(r.representation, None, "{id}");
        }
        let value = serde_json::to_value(&scene.instances[0]).unwrap();
        for key in ["transform", "actor", "part", "representation"] {
            assert!(value.get(key).is_none(), "legacy keys stay absent: {key}");
        }
    }

    /// Identity vs. renderable part: swapping form, size and
    /// representation under the same (actor, part) keeps the
    /// actor identity, its anchor and every reference to the
    /// instance id (camera target) intact.
    #[test]
    fn actor_identity_stable_across_representation_swap() {
        let build = |form: Form, representation: &str| {
            let mut part = inst("body-1", form, [0.0, 1.0, 0.0]);
            part.actor = Some("hero".to_string());
            part.part = Some("torso".to_string());
            part.representation = Some(representation.to_string());
            let mut scene = assembly(vec![part], "body-1");
            scene.camera.target_actor = Some("body-1".to_string());
            scene
        };
        let proxy = build(Form::Box, "proxy");
        let cinematic = build(Form::Sphere, "cinematic");
        proxy.validate().unwrap();
        cinematic.validate().unwrap();
        let a = super::super::resolve(&proxy);
        let b = super::super::resolve(&cinematic);
        assert_eq!(resolved(&a, "body-1").actor, "hero");
        assert_eq!(resolved(&b, "body-1").actor, "hero");
        assert_eq!(resolved(&a, "body-1").part.as_deref(), Some("torso"));
        assert_eq!(resolved(&b, "body-1").part.as_deref(), Some("torso"));
        assert_eq!(
            resolved(&a, "body-1").representation.as_deref(),
            Some("proxy")
        );
        assert_eq!(
            resolved(&b, "body-1").representation.as_deref(),
            Some("cinematic")
        );
        // Same declared position: the anchor world is unchanged
        // and the camera actor target resolves equally.
        assert_eq!(
            actor_world(&a, "hero").map(|r| r.id.as_str()),
            Some("body-1")
        );
        assert_eq!(
            actor_world(&b, "hero").map(|r| r.id.as_str()),
            Some("body-1")
        );
        assert_eq!(
            super::super::resolve_target(&proxy.camera, &a).unwrap(),
            super::super::resolve_target(&cinematic.camera, &b).unwrap()
        );
    }

    /// AC2 bounded rejection: depth past the cap, non-positive
    /// scale, a zero quaternion, a non-finite pivot and a
    /// doubly-claimed part each fail with their stable code and
    /// datum path — and an unvalidated cycle still resolves
    /// (total, deterministic) instead of hanging.
    #[test]
    fn cycles_depth_and_invalid_transforms_rejected() {
        // Depth: a 40-link chain (cap is 32; scene cap is 64).
        let mut chain = Vec::new();
        for k in 0..40 {
            let mut node = inst(&format!("n{k}"), Form::Sphere, [0.0, 0.0, 0.0]);
            if k > 0 {
                node.parent = Some(format!("n{}", k - 1));
            }
            chain.push(node);
        }
        let deep = assembly(chain, "n39");
        let err = deep.validate().unwrap_err();
        assert_eq!(err.code, HIERARCHY_TOO_DEEP);
        assert!(err.path.as_deref().unwrap().ends_with(".parent"), "{err}");

        // Non-positive scale.
        let mut bad_scale = inst("a", Form::Box, [0.0, 0.0, 0.0]);
        bad_scale.transform = Some(LocalTransform {
            rotation: None,
            scale: Some([1.0, 0.0, 1.0]),
            pivot: None,
        });
        let err = assembly(vec![bad_scale], "a").validate().unwrap_err();
        assert_eq!(err.code, INVALID_TRANSFORM);
        assert_eq!(err.path.as_deref(), Some("instances[0].transform.scale[1]"));

        // Zero quaternion.
        let mut zero_q = inst("a", Form::Box, [0.0, 0.0, 0.0]);
        zero_q.transform = Some(LocalTransform {
            rotation: Some([0.0, 0.0, 0.0, 0.0]),
            scale: None,
            pivot: None,
        });
        let err = assembly(vec![zero_q], "a").validate().unwrap_err();
        assert_eq!(err.code, INVALID_TRANSFORM);
        assert_eq!(err.path.as_deref(), Some("instances[0].transform.rotation"));

        // Non-finite pivot component.
        let mut nan_pivot = inst("a", Form::Box, [0.0, 0.0, 0.0]);
        nan_pivot.transform = Some(LocalTransform {
            rotation: None,
            scale: None,
            pivot: Some([Meter(f32::NAN), Meter(0.0), Meter(0.0)]),
        });
        let err = assembly(vec![nan_pivot], "a").validate().unwrap_err();
        assert_eq!(err.code, INVALID_TRANSFORM);
        assert_eq!(err.path.as_deref(), Some("instances[0].transform.pivot[0]"));

        // Doubly-claimed part.
        let mut first = inst("a", Form::Box, [0.0, 0.0, 0.0]);
        first.actor = Some("hero".to_string());
        first.part = Some("torso".to_string());
        let mut second = inst("b", Form::Box, [1.0, 0.0, 0.0]);
        second.actor = Some("hero".to_string());
        second.part = Some("torso".to_string());
        let err = assembly(vec![first, second], "a").validate().unwrap_err();
        assert_eq!(err.code, AMBIGUOUS_OWNERSHIP);
        assert_eq!(err.path.as_deref(), Some("instances[1].part"));

        // Unvalidated cycle: resolve stays total (no hang, no
        // panic) and deterministic across calls.
        let mut x = inst("x", Form::Box, [1.0, 0.0, 0.0]);
        x.parent = Some("y".to_string());
        let mut y = inst("y", Form::Box, [0.0, 1.0, 0.0]);
        y.parent = Some("x".to_string());
        let cyclic = assembly(vec![x, y], "x");
        assert_eq!(
            cyclic.validate().unwrap_err().code,
            super::super::PARENT_CYCLE
        );
        let once = super::super::resolve(&cyclic);
        let twice = super::super::resolve(&cyclic);
        assert_eq!(once.len(), 2);
        assert_eq!(resolved(&once, "x").world, resolved(&twice, "x").world);
        assert_eq!(resolved(&once, "y").world, resolved(&twice, "y").world);
    }

    /// AC3: sampling frames out of order (random access through
    /// a rotating parent with a trajectory) gives exactly the
    /// poses sequential sampling gives — the resolver keeps no
    /// state between calls.
    #[test]
    fn random_access_frames_match_sequential() {
        use crate::modules::{Interp, Key, Trajectory};
        let mut parent = inst("p", Form::Box, [0.0, 0.0, 0.0]);
        parent.transform = Some(LocalTransform {
            rotation: Some([0.0, S, 0.0, S]),
            scale: None,
            pivot: None,
        });
        parent.trajectory = Some(Trajectory {
            keys: vec![
                Key {
                    frame: 0,
                    position: [0.0, 0.0, 0.0],
                    interpolation: Interp::Linear,
                },
                Key {
                    frame: 10,
                    position: [10.0, 0.0, 0.0],
                    interpolation: Interp::Linear,
                },
            ],
        });
        let mut child = inst("c", Form::Sphere, [1.0, 0.0, 0.0]);
        child.parent = Some("p".to_string());
        let scene = assembly(vec![parent, child], "c");
        let sequential: Vec<Vec3> = [0u32, 5, 10]
            .iter()
            .map(|&f| resolved(&super::super::resolve_at(&scene, f), "c").world)
            .collect();
        // Known answers: frame 0 parent at origin, child rotated
        // to (0,0,-1); frame 10 parent at (10,0,0) -> child
        // (10,0,-1); frame 5 midway (5,0,-1).
        assert_vec(sequential[0], Vec3::new(0.0, 0.0, -1.0));
        assert_vec(sequential[1], Vec3::new(5.0, 0.0, -1.0));
        assert_vec(sequential[2], Vec3::new(10.0, 0.0, -1.0));
        for &frame in &[10u32, 0, 5, 10, 5, 0] {
            let out = super::super::resolve_at(&scene, frame);
            let expected = sequential[[0u32, 5, 10].iter().position(|&f| f == frame).unwrap()];
            assert_eq!(resolved(&out, "c").world, expected, "frame {frame}");
        }
    }

    /// AC3: two overlapping parts of one actor union their
    /// masks — the actor count is strictly below the sum of the
    /// part counts and equals the visible count when nothing
    /// occludes them.
    #[test]
    fn actor_mask_unions_parts_without_double_counting() {
        let mut torso = inst("torso-1", Form::Sphere, [-0.3, 0.0, 0.0]);
        torso.radius = Some(1.0);
        torso.actor = Some("hero".to_string());
        torso.part = Some("torso".to_string());
        let mut head = inst("head-1", Form::Sphere, [0.3, 0.0, 0.0]);
        head.radius = Some(1.0);
        head.actor = Some("hero".to_string());
        head.part = Some("head".to_string());
        let mut scene = assembly(vec![torso, head], "torso-1");
        scene.camera = Camera {
            eye: [0.0, 0.0, 10.0],
            eye_end: None,
            target: [0.0, 0.0, 0.0],
            target_actor: None,
            fov_deg: 38.0,
            up: Some([0.0, 1.0, 0.0]),
            mode: CameraMode::Fixed,
        };
        let out = super::super::resolve(&scene);
        let camera = super::super::ResolvedCamera::new(&scene.camera).unwrap();
        let union = measure_actor(&out, &camera, "hero");
        assert_eq!(union.parts, 2);
        assert!(union.isolated_px > 0, "{union:?}");
        assert_eq!(union.visible_px, union.isolated_px, "{union:?}");
        // Each part measured alone (its own resolved slice).
        let mut sum = 0u32;
        let mut biggest = 0u32;
        for id in ["torso-1", "head-1"] {
            let only: Vec<Resolved> = out.iter().filter(|r| r.id == id).cloned().collect();
            let m = measure_actor(&only, &camera, "hero");
            sum += m.isolated_px;
            biggest = biggest.max(m.isolated_px);
        }
        assert!(
            union.isolated_px < sum,
            "union {} must be below the double-counted sum {}",
            union.isolated_px,
            sum
        );
        assert!(union.isolated_px >= biggest, "{union:?}");
    }

    /// Bounded traversal (SAI-048 seam): a too-small budget and
    /// a cancelled token both abort resolution with their
    /// stable codes and no partial result; an unlimited context
    /// agrees with the plain entry point.
    #[test]
    fn context_budget_and_cancellation_abort_resolution() {
        let scene = assembly(
            vec![
                inst("a", Form::Box, [0.0, 0.0, 0.0]),
                inst("b", Form::Box, [1.0, 0.0, 0.0]),
                inst("c", Form::Box, [2.0, 0.0, 0.0]),
            ],
            "a",
        );
        let tiny = OperationContext::new(1);
        let err = super::super::resolve_with_context(&scene, &tiny).unwrap_err();
        assert_eq!(err.code, OPERATION_BUDGET_EXCEEDED);

        let ctx = OperationContext::new(100);
        ctx.token().cancel();
        let err = super::super::resolve_with_context(&scene, &ctx).unwrap_err();
        assert_eq!(err.code, OPERATION_CANCELLED);

        let plain = super::super::resolve(&scene);
        let via_ctx =
            super::super::resolve_with_context(&scene, &OperationContext::unlimited()).unwrap();
        assert_eq!(plain.len(), via_ctx.len());
        for (a, b) in plain.iter().zip(&via_ctx) {
            assert_eq!(a.id, b.id);
            assert_eq!(a.world, b.world);
            assert_eq!(a.world_linear, b.world_linear);
        }
    }
}
