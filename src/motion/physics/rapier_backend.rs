//! Rapier backend for `motion::physics` (SAI-088).
//!
//! Compiled only with the `rapier-backend` feature, which
//! enables the optional `rapier3d` dependency — the default
//! and musl builds compile none of this. rapier3d 0.36.1
//! stacks on the lockfile's single parry3d 0.31.1 and builds
//! alongside the pinned glam 0.30: every value crossing the
//! boundary goes through `[f32; 3]` component arrays (the
//! SAI-087 parry-backend bridge rule), and no Rapier type
//! appears in this crate's public API — consumers see
//! [`BodyState`]s and [`Affine3`]s only. The `parallel`
//! Rapier feature is never enabled: stepping is
//! single-threaded, which the determinism claim in the
//! module docs depends on.

use super::{
    BodyId, BodyProps, DEGENERATE_PHYSICS, INVALID_PHYSICS, JointModality, MotionKind,
    PHYSICS_LIMIT_EXCEEDED, PhysicsConfig, PhysicsError, PhysicsSceneDesc, Snapshot,
    UNSUPPORTED_TOPOLOGY, bone_depths, check_joint_supported, first_duplicate,
};
use crate::motion::contact::{Collider, ColliderKind};
use crate::motion::rig::{Bone, BoneId, Joint, JointKind};
use crate::operation::OperationContext;
use glam::{Mat3, Quat, Vec3};
use rapier3d::prelude::*;
use std::collections::BTreeMap;

/// Rapier vector (glamx, over glam 0.33) from components.
fn rvec(v: Vec3) -> Vector {
    Vector::new(v.x, v.y, v.z)
}

/// Crate vector from a Rapier vector, through components.
fn cvec(v: Vector) -> Vec3 {
    Vec3::new(v.x, v.y, v.z)
}

/// Rapier rotation from a `[x, y, z, w]` quaternion array.
fn rrot(q: [f32; 4]) -> Rotation {
    Rotation::from_xyzw(q[0], q[1], q[2], q[3]).normalize()
}

/// Rotation matrix → quaternion `[x, y, z, w]` (Shepperd's
/// method on components; the parry-backend helper, recomputed
/// here because that module is private to `contact`).
fn mat3_to_quat(m: Mat3) -> [f32; 4] {
    let c = m.to_cols_array();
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
        [0.25 * s, (m01 + m10) / s, (m12 + m21) / s, (m21 - m12) / s]
    } else if m11 > m22 {
        let s = (1.0 + m11 - m00 - m22).sqrt() * 2.0;
        [(m01 + m10) / s, 0.25 * s, (m12 + m21) / s, (m02 - m20) / s]
    } else {
        let s = (1.0 + m22 - m00 - m11).sqrt() * 2.0;
        [(m02 + m20) / s, (m12 + m21) / s, 0.25 * s, (m10 - m01) / s]
    }
}

/// Unit quaternion of a pure-rotation matrix, or `None` when
/// the matrix is not one (scaled, sheared, mirrored).
fn quat_of_rotation(m: Mat3, path: &str) -> Result<Quat, PhysicsError> {
    if !m.is_finite() {
        return Err(PhysicsError::at(
            INVALID_PHYSICS,
            "the placement rotation must be finite",
            path.to_string(),
        ));
    }
    let cols = [m.col(0), m.col(1), m.col(2)];
    for (i, col) in cols.iter().enumerate() {
        if (col.length() - 1.0).abs() > 1.0e-3 {
            return Err(PhysicsError::at(
                INVALID_PHYSICS,
                format!(
                    "placement column {i} is not unit length; physics bodies take a pure rotation (scale belongs in the colliders)"
                ),
                path.to_string(),
            ));
        }
    }
    for (i, j) in [(0, 1), (0, 2), (1, 2)] {
        if cols[i].dot(cols[j]).abs() > 1.0e-3 {
            return Err(PhysicsError::at(
                INVALID_PHYSICS,
                "the placement shears its axes; physics bodies take a pure rotation",
                path.to_string(),
            ));
        }
    }
    if m.determinant() <= 0.0 {
        return Err(PhysicsError::at(
            INVALID_PHYSICS,
            "the placement mirrors space (negative determinant); physics bodies keep handedness",
            path.to_string(),
        ));
    }
    let q = mat3_to_quat(m);
    Ok(Quat::from_xyzw(q[0], q[1], q[2], q[3]).normalize())
}

/// Shortest-arc quaternion rotating `from` onto unit `to`
/// (both finite; `from` non-zero). Deterministic, including
/// the antiparallel case glam resolves by a fixed axis.
fn arc_quat(from: Vec3, to: Vec3) -> Quat {
    Quat::from_rotation_arc(from.normalize(), to.normalize())
}

/// Body frame (translation + rotation) derived from a
/// world-space collider: sphere center; capsule midpoint
/// with local Y along the segment (identity for a
/// zero-length segment, which SAI-087 reads as a sphere);
/// box center and rotation.
fn frame_of_collider(collider: &Collider) -> (Vec3, Quat) {
    match collider.kind {
        ColliderKind::Sphere { center, .. } => (center, Quat::IDENTITY),
        ColliderKind::Capsule { seg_a, seg_b, .. } => {
            let mid = (seg_a + seg_b) * 0.5;
            let dir = seg_b - seg_a;
            let rot = if dir.length_squared() > 0.0 && dir.is_finite() {
                arc_quat(Vec3::Y, dir)
            } else {
                Quat::IDENTITY
            };
            (mid, rot)
        }
        ColliderKind::Box {
            center, rotation, ..
        } => {
            let q = mat3_to_quat(rotation);
            (center, Quat::from_xyzw(q[0], q[1], q[2], q[3]).normalize())
        }
    }
}

/// Rapier collider builder for `collider` re-expressed in a
/// body frame (`body_t`, `body_r`): the missing SAI-087 → physics
/// conversion, owned here because `contact` internals are not
/// touched by this task. Sphere/box centers and capsule
/// endpoints map by `Rᵀ·(p − t)`; the box rotation becomes
/// `Rᵀ·R_box`. Properties apply to every collider of the body.
fn local_collider(
    collider: &Collider,
    body_t: Vec3,
    body_r: Quat,
    props: &BodyProps,
) -> ColliderBuilder {
    let inv = body_r.inverse();
    let base = match collider.kind {
        ColliderKind::Sphere { center, radius } => {
            ColliderBuilder::ball(radius.0).translation(rvec(inv * (center - body_t)))
        }
        ColliderKind::Capsule {
            seg_a,
            seg_b,
            radius,
        } => ColliderBuilder::capsule_from_endpoints(
            rvec(inv * (seg_a - body_t)),
            rvec(inv * (seg_b - body_t)),
            radius.0,
        ),
        ColliderKind::Box {
            center,
            rotation,
            half_extents,
        } => {
            let local_center = inv * (center - body_t);
            let local_rot = Mat3::from_quat(inv) * rotation;
            let q = mat3_to_quat(local_rot);
            let quat = Quat::from_xyzw(q[0], q[1], q[2], q[3]).normalize();
            let (axis, angle) = quat.to_axis_angle();
            ColliderBuilder::cuboid(half_extents.x, half_extents.y, half_extents.z)
                .translation(rvec(local_center))
                .rotation(rvec(axis * angle))
        }
    };
    base.friction(props.friction)
        .restitution(props.restitution)
        .density(props.density)
}

/// Rigid-body builder for a body at frame (`t`, `r`) with
/// sleep and damping disabled: Rapier defaults are already
/// undamped, and pinning them keeps the known-answer tests
/// (and any bake) independent of builder-default drift.
/// Sleeping is off because a sleeping link's wake step is a
/// platform-sensitive event the determinism claim excludes.
fn body_builder(motion: MotionKind, t: Vec3, props: &BodyProps) -> RigidBodyBuilder {
    let builder = match motion {
        MotionKind::Fixed => RigidBodyBuilder::fixed(),
        MotionKind::Dynamic => RigidBodyBuilder::dynamic(),
    };
    builder
        .translation(rvec(t))
        .linear_damping(0.0)
        .angular_damping(0.0)
        .can_sleep(false)
        .ccd_enabled(props.ccd)
}

/// Pivot of a bone as a vector (its proximal joint point).
fn pivot_of(bone: &Bone) -> Vec3 {
    Vec3::new(bone.pivot[0].0, bone.pivot[1].0, bone.pivot[2].0)
}

/// Generic joint for one rig joint between bone bodies at
/// FK rotations `rot_parent`/`rot_child` (world). Anchors:
/// the child joint point in the parent frame
/// (`rest_translation + child.pivot`, invariant under the
/// child's rotation and fixed in the parent) and
/// `child.pivot` in the child frame. Joint frames coincide in
/// world space at build: frame1 carries the rig axis when
/// the joint has one (rotating joint X onto it), frame2 is
/// `R_childᵀ · R_parent · frame1`. Revolute angle limits map
/// to the AngX limit (a zero-width limit pair becomes a
/// fixed joint); prismatic limits to LinX; spherical maps
/// to a ball joint only when [`check_joint_supported`]
/// admits it. Contacts between the linked bodies stay off:
/// adjacent bone colliders are one actor's parts, not a
/// collision pair.
fn rig_joint(
    joint: &Joint,
    parent_pivot: Vec3,
    child_pivot: Vec3,
    rot_parent: Quat,
    rot_child: Quat,
) -> Result<GenericJoint, PhysicsError> {
    let quat_array = |q: Quat| [q.x, q.y, q.z, q.w];
    let frames = |f1: Quat| {
        let f2 = rot_child.inverse() * rot_parent * f1;
        (
            Pose::from_parts(rvec(parent_pivot), rrot(quat_array(f1))),
            Pose::from_parts(rvec(child_pivot), rrot(quat_array(f2))),
        )
    };
    let axis_frame = |axis: [f32; 3], path: &str| -> Result<Quat, PhysicsError> {
        let a = Vec3::from_array(axis);
        if !a.is_finite() || a.length_squared() <= 0.0 {
            return Err(PhysicsError::at(
                INVALID_PHYSICS,
                "the joint axis is not a finite non-zero vector",
                path.to_string(),
            ));
        }
        Ok(arc_quat(Vec3::X, a))
    };
    let pi = std::f32::consts::PI;
    let (mask, f1, limits): (JointAxesMask, Quat, Option<(JointAxis, [f32; 2])>) = match &joint.kind
    {
        JointKind::Fixed => (JointAxesMask::LOCKED_FIXED_AXES, Quat::IDENTITY, None),
        JointKind::Revolute { axis, min, max } => {
            let f1 = axis_frame(*axis, "joint.axis")?;
            if min.0 == max.0 {
                // Zero-width limits: the hinge is locked.
                (JointAxesMask::LOCKED_FIXED_AXES, f1, None)
            } else if min.0 <= -pi + 1.0e-6 && max.0 >= pi - 1.0e-6 {
                (JointAxesMask::LOCKED_REVOLUTE_AXES, f1, None)
            } else {
                (
                    JointAxesMask::LOCKED_REVOLUTE_AXES,
                    f1,
                    Some((JointAxis::AngX, [min.0, max.0])),
                )
            }
        }
        JointKind::Spherical { .. } => (JointAxesMask::LOCKED_SPHERICAL_AXES, Quat::IDENTITY, None),
        JointKind::Prismatic { axis, min, max } => {
            let f1 = axis_frame(*axis, "joint.axis")?;
            (
                JointAxesMask::LOCKED_PRISMATIC_AXES,
                f1,
                Some((JointAxis::LinX, [min.0, max.0])),
            )
        }
    };
    let (frame1, frame2) = frames(f1);
    let mut builder = GenericJointBuilder::new(mask)
        .local_frame1(frame1)
        .local_frame2(frame2)
        .contacts_enabled(false);
    if let Some((axis, range)) = limits {
        builder = builder.limits(axis, range);
    }
    Ok(builder.build())
}

/// Fixed generic joint binding an attachment body to its
/// bone body: relative transform `F` in the bone frame
/// (anchor1 = F translation, frame1 identity; anchor2 =
/// origin, frame2 = `R_attachmentᵀ · R_bone`).
fn attachment_joint(bone_rot: Quat, att_rot: Quat, rel_translation: Vec3) -> GenericJoint {
    let quat_array = |q: Quat| [q.x, q.y, q.z, q.w];
    let f2 = att_rot.inverse() * bone_rot;
    GenericJointBuilder::new(JointAxesMask::LOCKED_FIXED_AXES)
        .local_frame1(Pose::from_parts(
            rvec(rel_translation),
            rrot(quat_array(Quat::IDENTITY)),
        ))
        .local_frame2(Pose::from_parts(rvec(Vec3::ZERO), rrot(quat_array(f2))))
        .contacts_enabled(false)
        .build()
}

/// A built Rapier world: step it with [`PhysicsWorld::step`]
/// (or `run_steps`) and read resolved states with
/// [`PhysicsWorld::snapshot`]. Bodies are addressed by the
/// [`BodyId`]s of the descriptors — Rapier handles never
/// leave this module.
pub struct PhysicsWorld {
    config: PhysicsConfig,
    params: IntegrationParameters,
    pipeline: PhysicsPipeline,
    islands: IslandManager,
    broad_phase: BroadPhaseBvh,
    narrow_phase: NarrowPhase,
    bodies: RigidBodySet,
    colliders: ColliderSet,
    impulse_joints: ImpulseJointSet,
    multibody_joints: MultibodyJointSet,
    soft_bodies: SoftBodySet,
    ccd_solver: CCDSolver,
    /// Declaration order of every body (snapshot order).
    order: Vec<BodyId>,
    handles: BTreeMap<BodyId, RigidBodyHandle>,
    step_count: u64,
}

/// One validated rig subtree ready to insert: FK world
/// affines in bone declaration order plus attachment worlds.
struct PreparedRig {
    world: crate::motion::rig::RigWorld,
}

fn charge(ctx: Option<&OperationContext>, what: &str) -> Result<(), PhysicsError> {
    if let Some(ctx) = ctx {
        ctx.charge(1).map_err(|e| {
            PhysicsError::new(
                e.code,
                format!(
                    "{what} aborted by the shared operation budget: {}",
                    e.message
                ),
            )
        })?;
    }
    Ok(())
}

impl PhysicsWorld {
    /// Builds a world from descriptors under `config`,
    /// without a shared operation context (no cancellation,
    /// no cumulative budget — the structural caps in
    /// `config` still bind).
    pub fn build(desc: &PhysicsSceneDesc, config: &PhysicsConfig) -> Result<Self, PhysicsError> {
        Self::build_inner(desc, config, None)
    }

    /// [`PhysicsWorld::build`] under a shared SAI-048
    /// context: one unit charged per body and per joint
    /// inserted (before the insert), plus one per collider
    /// attached. An abort publishes no world.
    pub fn build_with_context(
        desc: &PhysicsSceneDesc,
        config: &PhysicsConfig,
        ctx: &OperationContext,
    ) -> Result<Self, PhysicsError> {
        Self::build_inner(desc, config, Some(ctx))
    }

    fn build_inner(
        desc: &PhysicsSceneDesc,
        config: &PhysicsConfig,
        ctx: Option<&OperationContext>,
    ) -> Result<Self, PhysicsError> {
        config.validate()?;
        // ---- Validate everything before inserting anything.
        if let Some(ground) = &desc.ground {
            ground.validate("ground")?;
        }
        let mut prepared: Vec<PreparedRig> = Vec::with_capacity(desc.rigs.len());
        let mut body_ids: Vec<String> = Vec::new();
        let mut collider_ids: Vec<&str> = Vec::new();
        let mut total_bodies: u64 = if desc.ground.is_some() { 1 } else { 0 };
        let mut total_joints: u64 = 0;
        if let Some(ground) = &desc.ground {
            body_ids.push(ground.id.as_str().to_string());
        }
        for (ri, rig_desc) in desc.rigs.iter().enumerate() {
            let prefix = format!("rigs[{ri}]");
            // FK validates the rig and the pose (SAI-085 codes
            // pass through) and places every body.
            let world = rig_desc
                .rig
                .evaluate_from(&rig_desc.pose, rig_desc.root_affine)
                .map_err(PhysicsError::from)?;
            for bone_world in &world.bones {
                let rot = quat_of_rotation(
                    bone_world.world.linear,
                    &format!("{prefix}.bone:{}.rotation", bone_world.bone),
                )?;
                let _ = rot;
                if !bone_world.world.translation.is_finite() {
                    return Err(PhysicsError::at(
                        INVALID_PHYSICS,
                        "a bone body placement is not finite, in meters",
                        format!("{prefix}.bone:{}", bone_world.bone),
                    ));
                }
            }
            // Per-bone colliders and props: known bones only,
            // within the per-body collider cap.
            let mut per_bone: BTreeMap<&str, u32> = BTreeMap::new();
            for (bone, collider) in &rig_desc.bone_colliders {
                if !rig_desc.rig.bones.iter().any(|b| &b.id == bone) {
                    return Err(PhysicsError::at(
                        INVALID_PHYSICS,
                        format!("collider attached to unknown bone `{bone}`"),
                        format!("{prefix}.bone_colliders"),
                    ));
                }
                let count = per_bone.entry(bone.as_str()).or_insert(0);
                *count += 1;
                if *count > config.max_colliders_per_body {
                    return Err(PhysicsError::at(
                        PHYSICS_LIMIT_EXCEEDED,
                        format!(
                            "bone `{bone}` carries more than max_colliders_per_body ({}) colliders",
                            config.max_colliders_per_body
                        ),
                        format!("{prefix}.bone_colliders"),
                    ));
                }
                collider_ids.push(collider.id.as_str());
            }
            for (bone, props) in &rig_desc.bone_props {
                if !rig_desc.rig.bones.iter().any(|b| &b.id == bone) {
                    return Err(PhysicsError::at(
                        INVALID_PHYSICS,
                        format!("property override for unknown bone `{bone}`"),
                        format!("{prefix}.bone_props"),
                    ));
                }
                props.validate(&format!("{prefix}.bone_props:{bone}"))?;
            }
            // Every dynamic bone needs a collider to carry mass.
            for bone in &rig_desc.rig.bones {
                let dynamic = bone.parent.is_some() || rig_desc.root_motion == MotionKind::Dynamic;
                if dynamic && !per_bone.contains_key(bone.id.as_str()) {
                    return Err(PhysicsError::at(
                        INVALID_PHYSICS,
                        format!(
                            "dynamic bone `{}` has no collider; a massless dynamic body is a degenerate setup",
                            bone.id
                        ),
                        format!("{prefix}.bone:{}", bone.id),
                    ));
                }
            }
            // Joint support + degenerate segments.
            for (ji, joint) in rig_desc.rig.joints.iter().enumerate() {
                check_joint_supported(&joint.kind, &format!("{prefix}.joints[{ji}].kind"))?;
                let swingy = matches!(
                    joint.kind,
                    JointKind::Revolute { .. } | JointKind::Spherical { .. }
                );
                if swingy
                    && let Some(len) = rig_desc.rig.segment_length(joint.child_bone.as_str())
                    && len <= 1.0e-9
                {
                    return Err(PhysicsError::at(
                        DEGENERATE_PHYSICS,
                        format!(
                            "joint `{}` has a zero-length segment; its swing is undefined",
                            joint.id
                        ),
                        format!("{prefix}.joints[{ji}]"),
                    ));
                }
            }
            total_bodies += (rig_desc.rig.bones.len() + rig_desc.rig.attachments.len()) as u64;
            total_joints += (rig_desc.rig.joints.len() + rig_desc.rig.attachments.len()) as u64;
            for bone in &rig_desc.rig.bones {
                body_ids.push(bone.id.as_str().to_string());
            }
            for att in &rig_desc.rig.attachments {
                body_ids.push(att.id.as_str().to_string());
            }
            prepared.push(PreparedRig { world });
        }
        for (bi, body) in desc.bodies.iter().enumerate() {
            let prefix = format!("bodies[{bi}]");
            if !body.linear_velocity.iter().all(|v| v.is_finite())
                || !body.angular_velocity.iter().all(|v| v.is_finite())
            {
                return Err(PhysicsError::at(
                    INVALID_PHYSICS,
                    "initial velocities must be finite",
                    prefix.clone(),
                ));
            }
            body.props.validate(&prefix)?;
            collider_ids.push(body.collider.id.as_str());
            body_ids.push(body.id.as_str().to_string());
            total_bodies += 1;
        }
        {
            let refs: Vec<&str> = body_ids.iter().map(String::as_str).collect();
            if let Some(dup) = first_duplicate(&refs) {
                return Err(PhysicsError::at(
                    INVALID_PHYSICS,
                    format!("duplicate body id `{dup}` in one world"),
                    "bodies",
                ));
            }
        }
        if let Some(dup) = first_duplicate(&collider_ids) {
            return Err(PhysicsError::at(
                INVALID_PHYSICS,
                format!("duplicate collider id `{dup}` in one world"),
                "colliders",
            ));
        }
        if total_bodies > u64::from(config.max_bodies) {
            return Err(PhysicsError::at(
                PHYSICS_LIMIT_EXCEEDED,
                format!(
                    "the scene declares {total_bodies} bodies and max_bodies is {}",
                    config.max_bodies
                ),
                "max_bodies",
            ));
        }
        if total_joints > u64::from(config.max_joints) {
            return Err(PhysicsError::at(
                PHYSICS_LIMIT_EXCEEDED,
                format!(
                    "the scene declares {total_joints} joints and max_joints is {}",
                    config.max_joints
                ),
                "max_joints",
            ));
        }
        Self::insert_all(desc, config, ctx, prepared)
    }

    fn insert_all(
        desc: &PhysicsSceneDesc,
        config: &PhysicsConfig,
        ctx: Option<&OperationContext>,
        prepared: Vec<PreparedRig>,
    ) -> Result<Self, PhysicsError> {
        let params = IntegrationParameters {
            dt: config.dt_secs,
            num_solver_iterations: config.solver_iterations as usize,
            ..Default::default()
        };
        let mut world = PhysicsWorld {
            config: *config,
            params,
            pipeline: PhysicsPipeline::new(),
            islands: IslandManager::new(),
            broad_phase: BroadPhaseBvh::new(),
            narrow_phase: NarrowPhase::new(),
            bodies: RigidBodySet::new(),
            colliders: ColliderSet::new(),
            impulse_joints: ImpulseJointSet::new(),
            multibody_joints: MultibodyJointSet::new(),
            soft_bodies: SoftBodySet::new(),
            ccd_solver: CCDSolver::new(),
            order: Vec::new(),
            handles: BTreeMap::new(),
            step_count: 0,
        };
        // Ground slab: fixed body, cuboid collider at origin.
        if let Some(ground) = &desc.ground {
            charge(ctx, "ground body insert")?;
            let half_t = ground.thickness * 0.5;
            let t = Vec3::new(0.0, ground.ground_y.0 - half_t, 0.0);
            let handle = world.bodies.insert(
                body_builder(
                    MotionKind::Fixed,
                    t,
                    &BodyProps {
                        friction: 0.5,
                        restitution: 0.0,
                        density: 1.0,
                        ccd: false,
                    },
                )
                .build(),
            );
            charge(ctx, "ground collider attach")?;
            world.colliders.insert_with_parent(
                ColliderBuilder::cuboid(
                    ground.half_extents_xz[0],
                    half_t,
                    ground.half_extents_xz[1],
                )
                .friction(0.5)
                .build(),
                handle,
                &mut world.bodies,
            );
            world.order.push(ground.id.clone());
            world.handles.insert(ground.id.clone(), handle);
        }
        // Rig subtrees: bone bodies at FK frames, their
        // colliders in bone frames, joints in depth order.
        for (rig_desc, prep) in desc.rigs.iter().zip(prepared.iter()) {
            let rig = &rig_desc.rig;
            let props_of = |bone: &BoneId| -> BodyProps {
                rig_desc.bone_props.get(bone).copied().unwrap_or_default()
            };
            for bone_world in &prep.world.bones {
                charge(ctx, "rig body insert")?;
                let bone = rig
                    .bones
                    .iter()
                    .find(|b| b.id == bone_world.bone)
                    .expect("FK worlds name rig bones");
                let motion = if bone.parent.is_none() {
                    rig_desc.root_motion
                } else {
                    MotionKind::Dynamic
                };
                let props = props_of(&bone.id);
                let rot = quat_of_rotation(bone_world.world.linear, "bone.rotation")?;
                let mut rb = body_builder(motion, bone_world.world.translation, &props).build();
                rb.set_rotation(rrot([rot.x, rot.y, rot.z, rot.w]), false);
                let handle = world.bodies.insert(rb);
                let id = BodyId::new(bone.id.as_str());
                world.order.push(id.clone());
                world.handles.insert(id, handle);
                for (cbone, collider) in &rig_desc.bone_colliders {
                    if *cbone == bone.id {
                        charge(ctx, "bone collider attach")?;
                        world.colliders.insert_with_parent(
                            local_collider(collider, bone_world.world.translation, rot, &props)
                                .build(),
                            handle,
                            &mut world.bodies,
                        );
                    }
                }
            }
            // Attachment bodies at their FK affines, bound to
            // their bone by a fixed joint (inserted below with
            // the bone joints, in depth order by bone).
            for att_world in &prep.world.attachments {
                charge(ctx, "attachment body insert")?;
                let rot = quat_of_rotation(att_world.world.linear, "attachment.rotation")?;
                let mut rb = body_builder(
                    MotionKind::Dynamic,
                    att_world.world.translation,
                    &BodyProps::default(),
                )
                .additional_mass_properties(MassProperties::new(
                    Vector::ZERO,
                    1.0,
                    Vector::splat(1.0),
                ))
                .build();
                rb.set_rotation(rrot([rot.x, rot.y, rot.z, rot.w]), false);
                let handle = world.bodies.insert(rb);
                let id = BodyId::new(att_world.attachment.as_str());
                world.order.push(id.clone());
                world.handles.insert(id, handle);
            }
            // Joints, parents before children (depth order,
            // declaration order breaking ties via stable sort
            // on the rig's own joint slice).
            let depths = bone_depths(rig);
            let mut joints: Vec<&Joint> = rig.joints.iter().collect();
            joints.sort_by_key(|j| depths.get(&j.child_bone).copied().unwrap_or(0));
            for joint in &joints {
                charge(ctx, "joint insert")?;
                let parent = rig
                    .bones
                    .iter()
                    .find(|b| b.id == joint.parent_bone)
                    .expect("rig validated");
                let child = rig
                    .bones
                    .iter()
                    .find(|b| b.id == joint.child_bone)
                    .expect("rig validated");
                let rot_of = |bone: &BoneId| -> Quat {
                    let bw = prep
                        .world
                        .bone(bone.as_str())
                        .expect("FK covers every bone");
                    quat_of_rotation(bw.world.linear, "bone.rotation").expect("validated above")
                };
                let child_pivot = pivot_of(child);
                // Anchor on the parent body: the child joint
                // point expressed in the parent frame
                // (`rest_translation + child.pivot`, the
                // SAI-085 segment endpoint). The bony pivot of
                // the parent is its own joint, not this one.
                let anchor1 = Vec3::new(
                    child.rest_translation[0].0,
                    child.rest_translation[1].0,
                    child.rest_translation[2].0,
                ) + child_pivot;
                let _ = parent;
                let generic = rig_joint(
                    joint,
                    anchor1,
                    child_pivot,
                    rot_of(&parent.id),
                    rot_of(&child.id),
                )?;
                let h1 = world.handles[&BodyId::new(parent.id.as_str())];
                let h2 = world.handles[&BodyId::new(child.id.as_str())];
                insert_joint(
                    &mut world,
                    config.modality,
                    h1,
                    h2,
                    generic,
                    &format!("joint `{}`", joint.id),
                )?;
            }
            // Attachment fixed joints.
            for att in &rig.attachments {
                charge(ctx, "attachment joint insert")?;
                let bone_world = prep.world.bone(att.bone.as_str()).expect("FK covers");
                let att_world = prep.world.attachment(att.id.as_str()).expect("FK covers");
                let bone_rot = quat_of_rotation(bone_world.world.linear, "bone.rotation")?;
                let att_rot = quat_of_rotation(att_world.world.linear, "attachment.rotation")?;
                let rel_t = bone_rot.inverse()
                    * (att_world.world.translation - bone_world.world.translation);
                let generic = attachment_joint(bone_rot, att_rot, rel_t);
                let h1 = world.handles[&BodyId::new(att.bone.as_str())];
                let h2 = world.handles[&BodyId::new(att.id.as_str())];
                insert_joint(
                    &mut world,
                    config.modality,
                    h1,
                    h2,
                    generic,
                    &format!("attachment `{}`", att.id),
                )?;
            }
        }
        // Loose bodies: frame derived from their collider.
        for body in &desc.bodies {
            charge(ctx, "loose body insert")?;
            let (t, rot) = frame_of_collider(&body.collider);
            let mut rb = body_builder(body.motion, t, &body.props).build();
            rb.set_rotation(rrot([rot.x, rot.y, rot.z, rot.w]), false);
            rb.set_linvel(rvec(Vec3::from_array(body.linear_velocity)), false);
            rb.set_angvel(rvec(Vec3::from_array(body.angular_velocity)), false);
            let handle = world.bodies.insert(rb);
            charge(ctx, "loose collider attach")?;
            world.colliders.insert_with_parent(
                local_collider(&body.collider, t, rot, &body.props).build(),
                handle,
                &mut world.bodies,
            );
            world.order.push(body.id.clone());
            world.handles.insert(body.id.clone(), handle);
        }
        Ok(world)
    }

    /// The configuration this world was built under.
    pub fn config(&self) -> &PhysicsConfig {
        &self.config
    }

    /// Steps taken so far.
    pub fn step_count(&self) -> u64 {
        self.step_count
    }

    /// Bodies in the world (ground, rig bones, attachments,
    /// loose bodies).
    pub fn body_count(&self) -> usize {
        self.order.len()
    }

    /// One fixed step of `config.dt_secs`. Past
    /// `config.max_steps` this is [`PHYSICS_LIMIT_EXCEEDED`]
    /// and nothing advances.
    pub fn step(&mut self) -> Result<(), PhysicsError> {
        self.step_inner(None)
    }

    /// [`PhysicsWorld::step`] under a shared SAI-048
    /// context: cancellation is consulted and one unit
    /// charged before the step moves anything.
    pub fn step_with_context(&mut self, ctx: &OperationContext) -> Result<(), PhysicsError> {
        self.step_inner(Some(ctx))
    }

    fn step_inner(&mut self, ctx: Option<&OperationContext>) -> Result<(), PhysicsError> {
        if self.step_count >= self.config.max_steps {
            return Err(PhysicsError::at(
                PHYSICS_LIMIT_EXCEEDED,
                format!(
                    "step {} would exceed max_steps ({})",
                    self.step_count + 1,
                    self.config.max_steps
                ),
                "max_steps",
            ));
        }
        charge(ctx, "physics step")?;
        let gravity = rvec(Vec3::from_array(self.config.gravity));
        self.pipeline.step(
            gravity,
            &self.params,
            &mut self.islands,
            &mut self.broad_phase,
            &mut self.narrow_phase,
            &mut self.bodies,
            &mut self.colliders,
            &mut self.impulse_joints,
            &mut self.multibody_joints,
            &mut self.soft_bodies,
            &mut self.ccd_solver,
            &(),
            &(),
        );
        self.step_count += 1;
        Ok(())
    }

    /// `n` fixed steps. The count is checked against the
    /// remaining step budget up front — an over-cap request
    /// steps nothing — but a mid-run context abort leaves
    /// the steps already taken in place (stepping is the
    /// state; only the return reports the abort).
    pub fn run_steps(&mut self, n: u64) -> Result<(), PhysicsError> {
        self.run_inner(n, None)
    }

    /// [`PhysicsWorld::run_steps`] under a shared context
    /// (one unit charged per step taken).
    pub fn run_steps_with_context(
        &mut self,
        n: u64,
        ctx: &OperationContext,
    ) -> Result<(), PhysicsError> {
        self.run_inner(n, Some(ctx))
    }

    fn run_inner(&mut self, n: u64, ctx: Option<&OperationContext>) -> Result<(), PhysicsError> {
        let remaining = self.config.max_steps - self.step_count;
        if n > remaining {
            return Err(PhysicsError::at(
                PHYSICS_LIMIT_EXCEEDED,
                format!(
                    "run_steps({n}) exceeds the remaining step budget ({remaining} of max_steps {})",
                    self.config.max_steps
                ),
                "max_steps",
            ));
        }
        for _ in 0..n {
            self.step_inner(ctx)?;
        }
        Ok(())
    }

    /// Resolved states of every body, in declaration order —
    /// the publication a renderer or the SAI-089 bake reads.
    /// Pure read: stepping order cannot be disturbed by it.
    pub fn snapshot(&self) -> Snapshot {
        let bodies = self
            .order
            .iter()
            .map(|id| {
                let rb = &self.bodies[self.handles[id]];
                let rot = rb.rotation();
                super::BodyState {
                    body: id.clone(),
                    translation: cvec(rb.translation()).to_array(),
                    rotation: [rot.x, rot.y, rot.z, rot.w],
                    linear_velocity: cvec(rb.linvel()).to_array(),
                    angular_velocity: cvec(rb.angvel()).to_array(),
                }
            })
            .collect();
        Snapshot {
            step: self.step_count,
            time_seconds: self.step_count as f64 * f64::from(self.config.dt_secs),
            bodies,
        }
    }
}

/// Inserts one joint under the configured modality. A
/// multibody refusal is [`UNSUPPORTED_TOPOLOGY`] — the
/// graph is not a tree, or a body is already linked
/// elsewhere; rewiring silently would change the declared
/// mechanism, so the caller hears about it.
fn insert_joint(
    world: &mut PhysicsWorld,
    modality: JointModality,
    h1: RigidBodyHandle,
    h2: RigidBodyHandle,
    generic: GenericJoint,
    what: &str,
) -> Result<(), PhysicsError> {
    match modality {
        JointModality::Multibody => {
            world
                .multibody_joints
                .insert(h1, h2, generic, true)
                .map(|_| ())
                .ok_or_else(|| {
                    PhysicsError::at(
                        UNSUPPORTED_TOPOLOGY,
                        format!(
                            "{what} was refused by multibody articulation (the joint graph is not a tree, or a body is already linked elsewhere); refusing to rewire it silently — try JointModality::Impulse for non-tree graphs"
                        ),
                        "joints",
                    )
                })
        }
        JointModality::Impulse => {
            world.impulse_joints.insert(h1, h2, generic, true);
            Ok(())
        }
    }
}
