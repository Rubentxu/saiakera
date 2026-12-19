//! Residual assessment seam (SAI-101), responsibility
//! (c): joint, contact, pose/velocity and replay
//! residuals of a resolved transition.
//!
//! Everything here is measurement over stored samples
//! and the templates that produced them; this seam never
//! writes a sample, a velocity or a digest. Identity
//! correspondence is read, not derived: joint error
//! matches rig bones (typed `BoneId`s) to stored bodies
//! by id string, and ground placement matches template
//! colliders to stored bodies by id while preserving
//! each collider's actor/part verbatim from its
//! template. Pose/velocity boundary numbers arrive
//! measured from the handoff seam (`PreparedBoundary`);
//! this seam owns only their assembly into
//! [`TransitionResidual`] together with the joint and
//! contact measurements it makes itself, and the
//! whole-track [`ResidualReport`] bounds in [`assess`].

use super::handoff::{PreparedBoundary, PrevInterval};
use super::pose_math::{affine_of, frame_of_collider};
use super::{Ownership, ResidualReport, TransitionError, TransitionResidual};
use crate::modules::transforms::Affine3;
use crate::motion::bake::{PhysicsBakeRequest, SampledBody, TrackSample};
use crate::motion::contact::{Collider, ColliderKind};
use crate::motion::physics::GroundDesc;
use crate::motion::rig::{Bone, Rig};
use glam::Vec3;

/// Max segment-length error of one rig at one stored
/// sample: |parent-pivot world − child-pivot world|
/// against the SAI-085 segment length (the measurement
/// the SAI-088 tests apply to snapshots).
fn joint_error_at(rig: &Rig, bodies: &[SampledBody]) -> f32 {
    let affine_of_id = |id: &str| -> Option<Affine3> {
        bodies.iter().find(|b| b.body.as_str() == id).map(affine_of)
    };
    let mut worst = 0.0f32;
    for joint in &rig.joints {
        let rest = rig.segment_length(joint.child_bone.as_str());
        let (Some(parent), Some(child), Some(rest)) = (
            rig.bones.iter().find(|b| b.id == joint.parent_bone),
            rig.bones.iter().find(|b| b.id == joint.child_bone),
            rest,
        ) else {
            continue;
        };
        let (Some(parent_affine), Some(child_affine)) = (
            affine_of_id(parent.id.as_str()),
            affine_of_id(child.id.as_str()),
        ) else {
            continue;
        };
        let pivot = |bone: &Bone| Vec3::new(bone.pivot[0].0, bone.pivot[1].0, bone.pivot[2].0);
        let pa = parent_affine.apply_point(pivot(parent));
        let ca = child_affine.apply_point(pivot(child));
        worst = worst.max((pa.distance(ca) - rest).abs());
    }
    worst
}

/// One collider in its body-local reference frame: the
/// template collider and the body affine at which the
/// physics builder localized it (`Rᵀ·(p − t)` per point).
struct ColliderRef {
    body: String,
    collider: Collider,
    build_affine: Affine3,
}

/// References from the first dynamic interval's effective
/// request (after any handoff pose override, matching
/// how the builder localized the colliders).
fn build_collider_refs(request: &PhysicsBakeRequest) -> Result<Vec<ColliderRef>, TransitionError> {
    let mut refs = Vec::new();
    for rig_desc in &request.desc.rigs {
        let world = rig_desc
            .rig
            .evaluate_from(&rig_desc.pose, rig_desc.root_affine)?;
        for (bone, collider) in &rig_desc.bone_colliders {
            if let Some(bone_world) = world.bone(bone.as_str()) {
                refs.push(ColliderRef {
                    body: bone.as_str().to_string(),
                    collider: collider.clone(),
                    build_affine: bone_world.world,
                });
            }
        }
    }
    for body in &request.desc.bodies {
        refs.push(ColliderRef {
            body: body.id.as_str().to_string(),
            collider: body.collider.clone(),
            build_affine: frame_of_collider(&body.collider),
        });
    }
    Ok(refs)
}

/// Places template colliders at one stored sample's body
/// affines: points map by `R_sample·R_buildᵀ·(p − t_build)
/// + t_sample`; box rotations by `R_sample·R_buildᵀ·R_box`.
fn place_colliders(refs: &[ColliderRef], bodies: &[SampledBody]) -> Vec<Collider> {
    let mut out = Vec::with_capacity(refs.len());
    for reference in refs {
        let Some(sample_body) = bodies.iter().find(|b| b.body.as_str() == reference.body) else {
            continue;
        };
        let sample_affine = affine_of(sample_body);
        let build_inv = reference.build_affine.linear.inverse();
        let rel = sample_affine.linear * build_inv;
        let place_point = |p: Vec3| -> Vec3 {
            sample_affine.translation + rel * (p - reference.build_affine.translation)
        };
        let kind = match reference.collider.kind {
            ColliderKind::Sphere { center, radius } => ColliderKind::Sphere {
                center: place_point(center),
                radius,
            },
            ColliderKind::Capsule {
                seg_a,
                seg_b,
                radius,
            } => ColliderKind::Capsule {
                seg_a: place_point(seg_a),
                seg_b: place_point(seg_b),
                radius,
            },
            ColliderKind::Box {
                center,
                rotation,
                half_extents,
            } => ColliderKind::Box {
                center: place_point(center),
                rotation: rel * rotation,
                half_extents,
            },
        };
        out.push(Collider {
            id: reference.collider.id.clone(),
            actor: reference.collider.actor.clone(),
            part: reference.collider.part.clone(),
            kind,
        });
    }
    out
}

/// Minimum SAI-087 ground clearance at one sample, meters
/// (negative = penetration), or `None` without ground /
/// colliders.
fn ground_clearance_at(
    refs: &[ColliderRef],
    ground: Option<&GroundDesc>,
    bodies: &[SampledBody],
) -> Option<f32> {
    let ground = ground?;
    if refs.is_empty() {
        return None;
    }
    let placed = place_colliders(refs, bodies);
    let mut worst: Option<f32> = None;
    for collider in &placed {
        if let Ok(report) = crate::motion::contact::ground_query(collider, ground.ground_y) {
            worst = Some(worst.map_or(report.clearance.0, |w: f32| w.min(report.clearance.0)));
        }
    }
    worst
}

/// Ground-contact probe for residual measurement: the
/// template colliders of the first dynamic interval
/// (after any handoff pose override, matching how the
/// builder localized them) plus that interval's ground.
/// Measures only; never alters samples.
pub(super) struct GroundProbe {
    refs: Vec<ColliderRef>,
    ground: Option<GroundDesc>,
}

impl GroundProbe {
    /// Builds the probe from the first dynamic interval's
    /// effective request.
    pub(super) fn build(request: &PhysicsBakeRequest) -> Result<Self, TransitionError> {
        Ok(Self {
            refs: build_collider_refs(request)?,
            ground: request.desc.ground.clone(),
        })
    }
    /// Minimum SAI-087 ground clearance at one sample's
    /// body affines, meters (negative = penetration), or
    /// `None` without ground / colliders.
    pub(super) fn clearance_at(&self, bodies: &[SampledBody]) -> Option<f32> {
        ground_clearance_at(&self.refs, self.ground.as_ref(), bodies)
    }
}

/// Assembles the residual record of one boundary from
/// the handoff outcome and pose measurement, the joint
/// error at the two boundary samples, and the ground
/// clearance at the (shared) boundary sample.
pub(super) fn boundary_residual(
    prev: &PrevInterval,
    prepared: &PreparedBoundary,
    to_ownership: Ownership,
    incoming_first_bodies: &[SampledBody],
    rigs: &[Rig],
    probe: Option<&GroundProbe>,
    boundary_sample: u64,
) -> TransitionResidual {
    let prev_last = prev
        .samples
        .last()
        .expect("a baked interval stores at least one sample");
    let mut joint_error = 0.0f32;
    for rig in rigs {
        joint_error = joint_error.max(joint_error_at(rig, &prev_last.bodies));
        joint_error = joint_error.max(joint_error_at(rig, incoming_first_bodies));
    }
    let clearance = probe.and_then(|probe| probe.clearance_at(&prev_last.bodies));
    TransitionResidual {
        from_interval: prev.index,
        to_interval: prev.index + 1,
        from_ownership: prev.ownership,
        to_ownership,
        boundary_sample,
        pose_error_m: prepared.pose.translation_m,
        rotation_error_rad: prepared.pose.rotation_rad,
        velocity_error_mps: prepared.outcome.velocity_error_mps,
        angular_velocity_error_radps: prepared.outcome.angular_velocity_error_radps,
        transferred_max_linear_speed_mps: prepared.outcome.transferred_max_linear_speed_mps,
        transferred_max_angular_speed_radps: prepared.outcome.transferred_max_angular_speed_radps,
        dropped: prepared.outcome.dropped.clone(),
        joint_error_m: joint_error,
        ground_clearance_m: clearance,
        ground_penetration_m: clearance.map(|c| (-c).max(0.0)),
    }
}

/// Whole-track residual bounds over the stitched
/// samples: max joint segment error, ground clearance
/// extrema, final rest speeds, and the replay copy
/// error accumulated while stitching. Pure measurement
/// over stored samples; sample order does not matter
/// except for the final sample.
pub(super) fn assess(
    samples: &[TrackSample],
    rigs: &[Rig],
    probe: Option<&GroundProbe>,
    ground_id: Option<&str>,
    transitions: Vec<TransitionResidual>,
    replay_translation: f32,
    replay_rotation: f32,
) -> ResidualReport {
    let mut max_joint_error = 0.0f32;
    for sample in samples {
        for rig in rigs {
            max_joint_error = max_joint_error.max(joint_error_at(rig, &sample.bodies));
        }
    }
    let (mut min_clearance, mut final_clearance) = (None::<f32>, None::<f32>);
    if let Some(probe) = probe {
        for sample in samples {
            if let Some(clearance) = probe.clearance_at(&sample.bodies) {
                min_clearance = Some(min_clearance.map_or(clearance, |c| c.min(clearance)));
            }
        }
        if let Some(last) = samples.last() {
            final_clearance = probe.clearance_at(&last.bodies);
        }
    }
    let (mut final_linear, mut final_angular) = (0.0f32, 0.0f32);
    if let Some(last) = samples.last() {
        for body in &last.bodies {
            if Some(body.body.as_str()) == ground_id {
                continue;
            }
            final_linear = final_linear.max(Vec3::from_array(body.linear_velocity).length());
            final_angular = final_angular.max(Vec3::from_array(body.angular_velocity).length());
        }
    }
    ResidualReport {
        transitions,
        max_joint_error_m: max_joint_error,
        min_ground_clearance_m: min_clearance,
        final_ground_clearance_m: final_clearance,
        final_max_linear_speed_mps: final_linear,
        final_max_angular_speed_radps: final_angular,
        replay_max_translation_error_m: replay_translation,
        replay_max_rotation_error_rad: replay_rotation,
    }
}
