//! Handoff seam (SAI-101), responsibility (a): ownership
//! interval validation and transfer preparation, including
//! exactly-once application.
//!
//! This seam owns the identity and execution invariants
//! of a handoff. [`validate`] derives the body universe
//! (the stored order every later seam must preserve)
//! from the typed ids each interval source declares —
//! rig bone and attachment ids, physics body ids, the
//! ground slab id — and refuses, before anything is
//! simulated: ownership gaps (a body with no owner in an
//! interval), declared-start gaps/overlaps, per-body
//! ownership conflicts, sample-clock disagreement (via
//! `clock`), ground disagreement, structural caps and
//! the `rapier-backend` feature gate. [`prepare_boundary`]
//! then prepares one incoming interval exactly once:
//! pose override only when the predecessor rig's bone and
//! joint id sets match the dynamic rig's, loose-body
//! velocity seeding by assignment through
//! [`VelocityTransfer`] (a second application is
//! `double_transfer`, never an addition), declared
//! velocity drops recorded per body, and the
//! pose-continuity gate. It mutates only the effective
//! request clone it returns; the caller's spec is never
//! touched, and no interval is baked here.
//!
//! Consumers (the facade in `mod`) keep using the same
//! top-level transition API; this surface is
//! `pub(super)` on purpose.

use super::clock::SampleClock;
use super::pose_math::{
    angular_velocity_between, frame_of_collider, mat3_to_quat, quat_of, rotation_angle,
};
use super::{
    BACKEND_DISABLED, DOUBLE_TRANSFER, DroppedVelocity, HandoffPolicy, IMPOSSIBLE_TRANSFER,
    INVALID_TRANSITION, IntervalSource, IntervalSpec, OWNERSHIP_CONFLICT, OWNERSHIP_GAP,
    OWNERSHIP_OVERLAP, Ownership, POSE_DISCONTINUITY, TRANSITION_LIMIT_EXCEEDED, TransitionError,
    TransitionSpec, VELOCITY_MISMATCH,
};
use crate::modules::transforms::Affine3;
use crate::motion::bake::{BakeLimits, DirectedBakeRequest, PhysicsBakeRequest, TrackSample};
use crate::motion::physics::{GroundDesc, PhysicsSceneDesc, RAPIER_BACKEND_ENABLED};
use crate::motion::rig::Rig;
use glam::{Mat3, Vec3};
use std::collections::{BTreeMap, BTreeSet};

/// One body's velocity at one boundary, applicable
/// exactly once. Applying **assigns** the velocity to the
/// target arrays (it never adds), and a second application
/// is [`DOUBLE_TRANSFER`] with the target untouched: the
/// exactly-once contract is enforced here, not by
/// convention, so a resolver path that tried to seed the
/// same handoff twice fails instead of doubling velocity.
#[derive(Clone, Debug, PartialEq)]
pub struct VelocityTransfer {
    /// Body whose velocity this carries.
    pub body: String,
    /// Linear velocity, m/s world space.
    pub linear_velocity: [f32; 3],
    /// Angular velocity, rad/s world space.
    pub angular_velocity: [f32; 3],
    applied: bool,
}

impl VelocityTransfer {
    /// A handoff velocity for `body`, not yet applied.
    pub fn new(
        body: impl Into<String>,
        linear_velocity: [f32; 3],
        angular_velocity: [f32; 3],
    ) -> Self {
        Self {
            body: body.into(),
            linear_velocity,
            angular_velocity,
            applied: false,
        }
    }
    /// Whether this transfer has been applied.
    pub fn is_applied(&self) -> bool {
        self.applied
    }
    /// Assigns the carried velocities to the target state
    /// arrays, exactly once. A second call is
    /// [`DOUBLE_TRANSFER`] and changes nothing.
    pub fn apply_once(
        &mut self,
        target_linear: &mut [f32; 3],
        target_angular: &mut [f32; 3],
    ) -> Result<(), TransitionError> {
        if self.applied {
            return Err(TransitionError::at(
                DOUBLE_TRANSFER,
                format!(
                    "the handoff velocity for body `{}` was already applied once; \
                     transfers assign by exactly-once application, never by addition",
                    self.body
                ),
                format!("body:{}", self.body),
            ));
        }
        *target_linear = self.linear_velocity;
        *target_angular = self.angular_velocity;
        self.applied = true;
        Ok(())
    }
}

/// Bodies a physics description will store, in SAI-088
/// snapshot (declaration) order (the SAI-089 helper,
/// recomputed here because it is private to `bake`).
fn physics_body_ids(desc: &PhysicsSceneDesc) -> Vec<String> {
    let mut ids = Vec::new();
    if let Some(ground) = &desc.ground {
        ids.push(ground.id.as_str().to_string());
    }
    for rig_desc in &desc.rigs {
        for bone in &rig_desc.rig.bones {
            ids.push(bone.id.as_str().to_string());
        }
        for attachment in &rig_desc.rig.attachments {
            ids.push(attachment.id.as_str().to_string());
        }
    }
    for body in &desc.bodies {
        ids.push(body.id.as_str().to_string());
    }
    ids
}

/// Bodies one interval declares ownership for, in its
/// source's stored order (ground included only for
/// dynamic sources; kinematics synthesize it later).
fn declared_bodies(interval: &IntervalSpec) -> Vec<String> {
    match &interval.source {
        IntervalSource::Kinematic(request) => request
            .rig
            .bones
            .iter()
            .map(|b| b.id.as_str().to_string())
            .chain(
                request
                    .rig
                    .attachments
                    .iter()
                    .map(|a| a.id.as_str().to_string()),
            )
            .collect(),
        IntervalSource::Dynamic(request) => physics_body_ids(&request.desc),
    }
}

/// The ground slab declared by the first dynamic interval
/// that has one, when every dynamic ground agrees.
fn spec_ground(spec: &TransitionSpec) -> Option<GroundDesc> {
    spec.intervals
        .iter()
        .find_map(|interval| match &interval.source {
            IntervalSource::Dynamic(request) => request.desc.ground.clone(),
            IntervalSource::Kinematic(_) => None,
        })
}

/// Body universe of the stitched track in stored order,
/// with the ownership-gap check: every non-ground body
/// must be declared by every interval (a body missing
/// from one interval has no owner there). Ground is
/// first when any dynamic interval declares it.
fn universe_bodies(spec: &TransitionSpec) -> Result<Vec<String>, TransitionError> {
    let mut universe: Vec<String> = Vec::new();
    for interval in &spec.intervals {
        for body in declared_bodies(interval) {
            if !universe.contains(&body) {
                universe.push(body);
            }
        }
    }
    if let Some(ground) = spec_ground(spec) {
        let ground_id = ground.id.as_str().to_string();
        universe.retain(|body| body != &ground_id);
        universe.insert(0, ground_id);
    }
    for (index, interval) in spec.intervals.iter().enumerate() {
        let declared = declared_bodies(interval);
        for body in &universe {
            let is_ground = spec_ground(spec).is_some_and(|g| g.id.as_str() == body);
            if !is_ground && !declared.contains(body) {
                return Err(TransitionError::at(
                    OWNERSHIP_GAP,
                    format!(
                        "body `{body}` has no declared ownership in interval {index} \
                         ({:?}); every body needs an owner in every interval",
                        interval.ownership()
                    ),
                    format!("intervals[{index}].body:{body}"),
                ));
            }
        }
    }
    Ok(universe)
}

/// Pre-simulation validation of the whole spec: revision,
/// clock agreement, per-interval source validation,
/// declared starts (gap/overlap), body overrides, ground
/// agreement, structural caps and the feature gate — in
/// that order, before any interval is baked. Cumulative
/// steps, the initial sample and the body-sample
/// product are checked arithmetic (SAI-123): overflow
/// refuses with [`TRANSITION_LIMIT_EXCEEDED`] here,
/// before allocation or simulation.
fn validate_spec(
    spec: &TransitionSpec,
    limits: &BakeLimits,
    universe: &[String],
) -> Result<(), TransitionError> {
    if spec.source_revision.is_empty() {
        return Err(TransitionError::at(
            INVALID_TRANSITION,
            "source_revision must name the source document revision (non-empty)",
            "source_revision",
        ));
    }
    if spec.intervals.is_empty() {
        return Err(TransitionError::at(
            INVALID_TRANSITION,
            "the spec declares no intervals; ownership must be declared for at least one interval",
            "intervals",
        ));
    }
    if !spec.dt_secs.is_finite() || spec.dt_secs <= 0.0 {
        return Err(TransitionError::at(
            INVALID_TRANSITION,
            "dt_secs must be finite and positive, in seconds",
            "dt_secs",
        ));
    }
    spec.handoff.validate()?;
    limits.validate()?;
    if spec.max_intervals == 0 {
        return Err(TransitionError::at(
            TRANSITION_LIMIT_EXCEEDED,
            "max_intervals must be at least 1",
            "max_intervals",
        ));
    }
    if spec.intervals.len() as u64 > spec.max_intervals {
        return Err(TransitionError::at(
            TRANSITION_LIMIT_EXCEEDED,
            format!(
                "the spec declares {} intervals and max_intervals is {}",
                spec.intervals.len(),
                spec.max_intervals
            ),
            "intervals",
        ));
    }
    let clock = SampleClock::from_spec(spec);
    let mut expected_start: u64 = 0;
    let mut reference_ground: Option<GroundDesc> = None;
    for (index, interval) in spec.intervals.iter().enumerate() {
        let path = format!("intervals[{index}]");
        clock.validate_interval(index, interval)?;
        match &interval.source {
            IntervalSource::Kinematic(request) => {
                request.clip.validate()?;
                request.clip.validate_against(&request.rig)?;
                if request.rig.bones.is_empty() && request.rig.attachments.is_empty() {
                    return Err(TransitionError::at(
                        INVALID_TRANSITION,
                        "the rig declares no bodies",
                        format!("{path}.rig"),
                    ));
                }
            }
            IntervalSource::Dynamic(request) => {
                request.config.validate()?;
                if request.steps > request.config.max_steps {
                    return Err(TransitionError::at(
                        TRANSITION_LIMIT_EXCEEDED,
                        format!(
                            "interval {index} needs {} steps and its physics config max_steps is {}",
                            request.steps, request.config.max_steps
                        ),
                        format!("{path}.steps"),
                    ));
                }
                if let Some(ground) = &request.desc.ground {
                    ground.validate("ground")?;
                    match &reference_ground {
                        None => reference_ground = Some(ground.clone()),
                        Some(reference) if reference != ground => {
                            return Err(TransitionError::at(
                                INVALID_TRANSITION,
                                format!(
                                    "interval {index} declares a different ground slab \
                                     (`{}`) than an earlier dynamic interval (`{}`)",
                                    ground.id, reference.id
                                ),
                                format!("{path}.desc.ground"),
                            ));
                        }
                        _ => {}
                    }
                }
            }
        }
        if let Some(declared) = interval.declared_start {
            if declared < expected_start {
                return Err(TransitionError::at(
                    OWNERSHIP_OVERLAP,
                    format!(
                        "interval {index} declares start sample {declared} but samples \
                         before {expected_start} already have an owner; intervals may \
                         not overlap"
                    ),
                    format!("{path}.declared_start"),
                ));
            }
            if declared > expected_start {
                return Err(TransitionError::at(
                    OWNERSHIP_GAP,
                    format!(
                        "interval {index} declares start sample {declared} but the \
                         previous interval ends at sample {expected_start}; samples \
                         in between would have no owner"
                    ),
                    format!("{path}.declared_start"),
                ));
            }
        }
        let declared = declared_bodies(interval);
        for (body, ownership) in &interval.body_ownership {
            if !declared.contains(body) {
                return Err(TransitionError::at(
                    INVALID_TRANSITION,
                    format!(
                        "interval {index} declares ownership for body `{body}` which \
                         its source does not store"
                    ),
                    format!("{path}.body:{body}"),
                ));
            }
            if *ownership != interval.ownership() {
                return Err(TransitionError::at(
                    OWNERSHIP_CONFLICT,
                    format!(
                        "interval {index} declares body `{body}` as {:?} but its \
                         source resolves {:?}; one body has one owner per interval",
                        ownership,
                        interval.ownership()
                    ),
                    format!("{path}.body:{body}"),
                ));
            }
        }
        // Checked cumulative accumulation (SAI-123): the
        // declared-start position of every later interval
        // and the whole-track step total derive from this
        // sum, so an overflowing total refuses here with
        // the typed limit error — never a debug panic or
        // a release wrap under the caps below.
        expected_start = expected_start
            .checked_add(interval.steps())
            .ok_or_else(|| {
                TransitionError::at(
                    TRANSITION_LIMIT_EXCEEDED,
                    format!(
                        "interval {index} steps {} make the cumulative step \
                         total overflow u64",
                        interval.steps()
                    ),
                    format!("{path}.steps"),
                )
            })?;
    }
    // The checked cumulative position after the last
    // interval is the whole-track step total.
    let total_steps = expected_start;
    if total_steps > limits.max_steps {
        return Err(TransitionError::at(
            TRANSITION_LIMIT_EXCEEDED,
            format!(
                "the transition needs {total_steps} steps and max_steps is {}",
                limits.max_steps
            ),
            "steps",
        ));
    }
    if universe.len() as u64 > u64::from(limits.max_bodies) {
        return Err(TransitionError::at(
            TRANSITION_LIMIT_EXCEEDED,
            format!(
                "the transition stores {} bodies per sample and max_bodies is {}",
                universe.len(),
                limits.max_bodies
            ),
            "bodies",
        ));
    }
    // The initial sample and the body-sample product are
    // checked before anything is allocated or simulated
    // (SAI-123): stored samples = (steps + 1) × bodies
    // must be representable, not merely under the cap, so
    // overflow refuses identically in debug and release.
    let bodies = universe.len() as u64;
    let samples = total_steps.checked_add(1).ok_or_else(|| {
        TransitionError::at(
            TRANSITION_LIMIT_EXCEEDED,
            format!(
                "the transition needs {total_steps} steps; adding the \
                 initial sample would overflow u64"
            ),
            "steps",
        )
    })?;
    let values = samples.checked_mul(bodies).ok_or_else(|| {
        TransitionError::at(
            TRANSITION_LIMIT_EXCEEDED,
            format!(
                "the transition would store ({total_steps} + 1) × {bodies} \
                 body-samples, overflowing u64, and max_sample_values \
                 is {}",
                limits.max_sample_values
            ),
            "steps",
        )
    })?;
    if values > limits.max_sample_values {
        return Err(TransitionError::at(
            TRANSITION_LIMIT_EXCEEDED,
            format!(
                "the transition would store {values} body-samples and max_sample_values is {}",
                limits.max_sample_values
            ),
            "steps",
        ));
    }
    let has_dynamic = spec
        .intervals
        .iter()
        .any(|interval| interval.ownership() == Ownership::Dynamic);
    if has_dynamic && !RAPIER_BACKEND_ENABLED {
        return Err(TransitionError::new(
            BACKEND_DISABLED,
            "a dynamic interval needs the Rapier backend; enable the \
             `rapier-backend` feature (kinematic-only specs resolve without it)",
        ));
    }
    Ok(())
}

/// Incoming-start world affines of a kinematic interval:
/// its clip sample at time 0 through FK under the
/// composed root, exactly as the directed bake reads it.
fn kinematic_start_affines(
    request: &DirectedBakeRequest,
) -> Result<BTreeMap<String, Affine3>, TransitionError> {
    let sample = request.clip.sample(0.0)?;
    let root = request.root_affine.compose(&sample.root_local_affine());
    let world = request.rig.evaluate_from(&sample.pose, root)?;
    let mut affines = BTreeMap::new();
    for bone in &world.bones {
        affines.insert(bone.bone.as_str().to_string(), bone.world);
    }
    for attachment in &world.attachments {
        affines.insert(attachment.attachment.as_str().to_string(), attachment.world);
    }
    Ok(affines)
}

/// Incoming-start world affines of a dynamic request:
/// FK affines per rig, collider frames for loose bodies,
/// the fixed placement for ground.
fn dynamic_start_affines(
    request: &PhysicsBakeRequest,
) -> Result<BTreeMap<String, Affine3>, TransitionError> {
    let mut affines = BTreeMap::new();
    if let Some(ground) = &request.desc.ground {
        affines.insert(
            ground.id.as_str().to_string(),
            Affine3 {
                linear: Mat3::IDENTITY,
                translation: Vec3::new(0.0, ground.ground_y.0 - ground.thickness * 0.5, 0.0),
            },
        );
    }
    for rig_desc in &request.desc.rigs {
        let world = rig_desc
            .rig
            .evaluate_from(&rig_desc.pose, rig_desc.root_affine)?;
        for bone in &world.bones {
            affines.insert(bone.bone.as_str().to_string(), bone.world);
        }
        for attachment in &world.attachments {
            affines.insert(attachment.attachment.as_str().to_string(), attachment.world);
        }
    }
    for body in &request.desc.bodies {
        affines.insert(
            body.id.as_str().to_string(),
            frame_of_collider(&body.collider),
        );
    }
    Ok(affines)
}

/// Transferred velocity per body at a boundary: stored
/// velocities for a dynamic predecessor; finite
/// differences of the last two stored samples for a
/// kinematic predecessor (`known = false` when that
/// predecessor stored a single sample).
#[derive(Clone, Copy)]
struct TransferredVelocity {
    linear: Vec3,
    angular: Vec3,
    known: bool,
}

fn transferred_velocities(
    prev_samples: &[TrackSample],
    prev_ownership: Ownership,
    dt_secs: f32,
) -> BTreeMap<String, TransferredVelocity> {
    let mut out = BTreeMap::new();
    let last = prev_samples.last();
    let previous = if prev_samples.len() >= 2 {
        Some(&prev_samples[prev_samples.len() - 2])
    } else {
        None
    };
    if let Some(last) = last {
        for body in &last.bodies {
            let id = body.body.as_str().to_string();
            match prev_ownership {
                Ownership::Dynamic => out.insert(
                    id,
                    TransferredVelocity {
                        linear: Vec3::from_array(body.linear_velocity),
                        angular: Vec3::from_array(body.angular_velocity),
                        known: true,
                    },
                ),
                Ownership::Kinematic => match previous {
                    Some(prev) => {
                        let prev_body = prev.bodies.iter().find(|b| b.body.as_str() == id);
                        match prev_body {
                            Some(prev_body) => {
                                let linear = (Vec3::from_array(body.translation)
                                    - Vec3::from_array(prev_body.translation))
                                    / dt_secs;
                                let angular = angular_velocity_between(
                                    quat_of(prev_body),
                                    quat_of(body),
                                    dt_secs,
                                );
                                out.insert(
                                    id,
                                    TransferredVelocity {
                                        linear,
                                        angular,
                                        known: true,
                                    },
                                )
                            }
                            None => out.insert(
                                id,
                                TransferredVelocity {
                                    linear: Vec3::ZERO,
                                    angular: Vec3::ZERO,
                                    known: false,
                                },
                            ),
                        }
                    }
                    None => out.insert(
                        id,
                        TransferredVelocity {
                            linear: Vec3::ZERO,
                            angular: Vec3::ZERO,
                            known: false,
                        },
                    ),
                },
            };
        }
    }
    out
}

/// What the previous interval handed over, kept across
/// the loop iteration that consumes it.
pub(super) struct PrevInterval {
    pub(super) index: usize,
    pub(super) samples: Vec<TrackSample>,
    pub(super) ownership: Ownership,
    pub(super) kinematic_request: Option<DirectedBakeRequest>,
}

/// Velocity outcome of one boundary preparation:
/// residuals and declared drops.
pub(super) struct BoundaryOutcome {
    pub(super) velocity_error_mps: f32,
    pub(super) angular_velocity_error_radps: f32,
    pub(super) transferred_max_linear_speed_mps: f32,
    pub(super) transferred_max_angular_speed_radps: f32,
    pub(super) dropped: Vec<DroppedVelocity>,
}

impl BoundaryOutcome {
    fn observe(&mut self, transferred: &TransferredVelocity) {
        self.transferred_max_linear_speed_mps = self
            .transferred_max_linear_speed_mps
            .max(transferred.linear.length());
        self.transferred_max_angular_speed_radps = self
            .transferred_max_angular_speed_radps
            .max(transferred.angular.length());
    }
    fn observe_error(&mut self, linear_error: f32, angular_error: f32) {
        self.velocity_error_mps = self.velocity_error_mps.max(linear_error);
        self.angular_velocity_error_radps = self.angular_velocity_error_radps.max(angular_error);
    }
    fn record_drop(&mut self, body: &str, transferred: &TransferredVelocity) {
        self.dropped.push(DroppedVelocity {
            body: body.to_string(),
            linear_velocity: transferred.linear.to_array(),
            angular_velocity: transferred.angular.to_array(),
        });
    }
}

fn impossible(index: usize, body: &str, message: impl Into<String>) -> TransitionError {
    TransitionError::at(
        IMPOSSIBLE_TRANSFER,
        message.into(),
        format!("intervals[{index}].body:{body}"),
    )
}

/// Prepares a dynamic interval for its incoming handoff:
/// rig pose override from a kinematic predecessor, loose
/// velocity seeding (exactly once, by assignment), and
/// the rig-velocity seam rule (see the module docs).
#[allow(clippy::too_many_arguments)]
fn prepare_dynamic(
    index: usize,
    interval: &IntervalSpec,
    effective: &mut PhysicsBakeRequest,
    prev: &PrevInterval,
    transferred: &BTreeMap<String, TransferredVelocity>,
    policy: &HandoffPolicy,
    universe: &[String],
    ground_id: Option<&str>,
    clock: &SampleClock,
) -> Result<BoundaryOutcome, TransitionError> {
    // Pose override: a kinematic predecessor's end pose
    // (clip sample at its end time + composed root) is
    // exactly the FK pose the dynamic rig starts from.
    if prev.ownership == Ownership::Kinematic
        && effective.desc.rigs.len() == 1
        && let Some(kreq) = &prev.kinematic_request
    {
        let rig_desc = &mut effective.desc.rigs[0];
        let prev_ids: BTreeSet<String> = kreq
            .rig
            .bones
            .iter()
            .map(|b| b.id.as_str().to_string())
            .chain(
                kreq.rig
                    .attachments
                    .iter()
                    .map(|a| a.id.as_str().to_string()),
            )
            .collect();
        let next_ids: BTreeSet<String> = rig_desc
            .rig
            .bones
            .iter()
            .map(|b| b.id.as_str().to_string())
            .chain(
                rig_desc
                    .rig
                    .attachments
                    .iter()
                    .map(|a| a.id.as_str().to_string()),
            )
            .collect();
        let prev_joints: BTreeSet<String> = kreq
            .rig
            .joints
            .iter()
            .map(|j| j.id.as_str().to_string())
            .collect();
        let next_joints: BTreeSet<String> = rig_desc
            .rig
            .joints
            .iter()
            .map(|j| j.id.as_str().to_string())
            .collect();
        if prev_ids == next_ids && prev_joints == next_joints {
            let t_end = clock.time_seconds(kreq.steps);
            let sample = kreq.clip.sample(t_end)?;
            rig_desc.pose = sample.pose.clone();
            rig_desc.root_affine = kreq.root_affine.compose(&sample.root_local_affine());
        }
    }
    let loose_ids: BTreeSet<String> = effective
        .desc
        .bodies
        .iter()
        .map(|b| b.id.as_str().to_string())
        .collect();
    let mut outcome = BoundaryOutcome {
        velocity_error_mps: 0.0,
        angular_velocity_error_radps: 0.0,
        transferred_max_linear_speed_mps: 0.0,
        transferred_max_angular_speed_radps: 0.0,
        dropped: Vec::new(),
    };
    for body in universe {
        if Some(body.as_str()) == ground_id {
            continue;
        }
        let Some(tr) = transferred.get(body) else {
            continue;
        };
        outcome.observe(tr);
        if !tr.known && !interval.declare_velocity_drop {
            return Err(impossible(
                index,
                body,
                format!(
                    "interval {index} body `{body}`: the outgoing velocity at the \
                     handoff is unknown (the predecessor stored a single sample); \
                     declare a velocity drop or give the predecessor a step"
                ),
            ));
        }
        if loose_ids.contains(body) {
            let desc_body = effective
                .desc
                .bodies
                .iter_mut()
                .find(|b| b.id.as_str() == body)
                .expect("loose id set came from this descriptor");
            let template_linear = Vec3::from_array(desc_body.linear_velocity);
            let template_angular = Vec3::from_array(desc_body.angular_velocity);
            let linear_error = (tr.linear - template_linear).length();
            let angular_error = (tr.angular - template_angular).length();
            if interval.declare_velocity_drop {
                if linear_error > policy.max_velocity_error_mps
                    || angular_error > policy.max_angular_velocity_error_radps
                {
                    outcome.record_drop(body, tr);
                }
                outcome.observe_error(linear_error, angular_error);
            } else {
                if linear_error > policy.max_velocity_error_mps
                    || angular_error > policy.max_angular_velocity_error_radps
                {
                    return Err(TransitionError::at(
                        VELOCITY_MISMATCH,
                        format!(
                            "interval {index} body `{body}`: template velocity \
                             {template_linear:?} / {template_angular:?} disagrees with \
                             the transferred handoff {:?} / {:?} beyond tolerance; \
                             the spec declares two different handoffs",
                            tr.linear, tr.angular
                        ),
                        format!("intervals[{index}].body:{body}"),
                    ));
                }
                let mut transfer = VelocityTransfer::new(
                    body.clone(),
                    tr.linear.to_array(),
                    tr.angular.to_array(),
                );
                transfer.apply_once(
                    &mut desc_body.linear_velocity,
                    &mut desc_body.angular_velocity,
                )?;
                outcome.observe_error(0.0, 0.0);
            }
        } else {
            // Rig bone / attachment: the SAI-088 seam has
            // no velocity setter for these bodies.
            let linear_speed = tr.linear.length();
            let angular_speed = tr.angular.length();
            if linear_speed > policy.max_velocity_error_mps
                || angular_speed > policy.max_angular_velocity_error_radps
            {
                if interval.declare_velocity_drop {
                    outcome.record_drop(body, tr);
                    outcome.observe_error(linear_speed, angular_speed);
                } else {
                    return Err(impossible(
                        index,
                        body,
                        format!(
                            "interval {index} body `{body}`: transferring velocity \
                             {linear_speed:.6} m/s (angular {angular_speed:.6} rad/s) \
                             into dynamic ownership is impossible through the SAI-088 \
                             seam, which seeds rig poses but not rig velocities; \
                             declare a velocity drop on this interval or hand off \
                             from rest"
                        ),
                    ));
                }
            } else {
                outcome.observe_error(linear_speed, angular_speed);
            }
        }
    }
    Ok(outcome)
}

/// Prepares a kinematic interval for its incoming
/// handoff: directed ownership has no velocity state, so
/// a moving handoff is impossible unless declared dropped.
fn prepare_kinematic(
    index: usize,
    interval: &IntervalSpec,
    transferred: &BTreeMap<String, TransferredVelocity>,
    policy: &HandoffPolicy,
    universe: &[String],
    ground_id: Option<&str>,
) -> Result<BoundaryOutcome, TransitionError> {
    let mut outcome = BoundaryOutcome {
        velocity_error_mps: 0.0,
        angular_velocity_error_radps: 0.0,
        transferred_max_linear_speed_mps: 0.0,
        transferred_max_angular_speed_radps: 0.0,
        dropped: Vec::new(),
    };
    for body in universe {
        if Some(body.as_str()) == ground_id {
            continue;
        }
        let Some(tr) = transferred.get(body) else {
            continue;
        };
        outcome.observe(tr);
        if !tr.known && !interval.declare_velocity_drop {
            return Err(impossible(
                index,
                body,
                format!(
                    "interval {index} body `{body}`: the outgoing velocity at the \
                     handoff is unknown (the predecessor stored a single sample); \
                     declare a velocity drop or give the predecessor a step"
                ),
            ));
        }
        let linear_speed = tr.linear.length();
        let angular_speed = tr.angular.length();
        outcome.observe_error(linear_speed, angular_speed);
        if linear_speed > policy.max_velocity_error_mps
            || angular_speed > policy.max_angular_velocity_error_radps
        {
            if interval.declare_velocity_drop {
                outcome.record_drop(body, tr);
            } else {
                return Err(impossible(
                    index,
                    body,
                    format!(
                        "interval {index} body `{body}`: transferring velocity \
                         {linear_speed:.6} m/s (angular {angular_speed:.6} rad/s) \
                         into kinematic ownership is impossible: directed FK has \
                         no dynamic velocity state; declare a velocity drop on \
                         this interval or hand off from rest"
                    ),
                ));
            }
        }
    }
    Ok(outcome)
}

/// Pose/rotation residual between the outgoing last
/// sample and an incoming start-affine map.
pub(super) struct PoseResidual {
    pub(super) translation_m: f32,
    pub(super) rotation_rad: f32,
    pub(super) worst_body: String,
    pub(super) worst_rotation_body: String,
}

fn pose_residual(
    prev_last: &TrackSample,
    next_affines: &BTreeMap<String, Affine3>,
    universe: &[String],
    ground_id: Option<&str>,
) -> PoseResidual {
    let mut translation_m = 0.0f32;
    let mut rotation_rad = 0.0f32;
    let mut worst_body = String::new();
    let mut worst_rotation_body = String::new();
    for body in universe {
        if Some(body.as_str()) == ground_id {
            continue;
        }
        let (Some(prev_body), Some(next)) = (
            prev_last.bodies.iter().find(|b| b.body.as_str() == body),
            next_affines.get(body),
        ) else {
            continue;
        };
        let dist = Vec3::from_array(prev_body.translation).distance(next.translation);
        let rot = rotation_angle(quat_of(prev_body), mat3_to_quat(next.linear));
        if dist > translation_m {
            translation_m = dist;
            worst_body = body.clone();
        }
        if rot > rotation_rad {
            rotation_rad = rot;
            worst_rotation_body = body.clone();
        }
    }
    PoseResidual {
        translation_m,
        rotation_rad,
        worst_body,
        worst_rotation_body,
    }
}

/// A spec that passed pre-simulation validation, plus
/// everything later seams need from it: the body
/// universe in stored order, the (single, agreed) ground
/// slab and its id, every declared rig (for residual
/// measurement), and the shared sample clock.
pub(super) struct ValidatedSpec {
    pub(super) universe: Vec<String>,
    pub(super) ground: Option<GroundDesc>,
    pub(super) ground_id: Option<String>,
    pub(super) rigs: Vec<Rig>,
    pub(super) clock: SampleClock,
}

/// Validates a whole spec before any interval is baked
/// and collects the validated context. Validation order
/// is part of the diagnostics contract (see
/// `validate_spec`): universe/ownership completeness
/// first, then shape, clock, caps and the feature gate
/// in the order the monolith reported them.
pub(super) fn validate(
    spec: &TransitionSpec,
    limits: &BakeLimits,
) -> Result<ValidatedSpec, TransitionError> {
    let universe = universe_bodies(spec)?;
    validate_spec(spec, limits, &universe)?;
    let ground = spec_ground(spec);
    let ground_id = ground.as_ref().map(|g| g.id.as_str().to_string());
    let mut rigs: Vec<Rig> = Vec::new();
    for interval in &spec.intervals {
        match &interval.source {
            IntervalSource::Kinematic(request) => rigs.push(request.rig.clone()),
            IntervalSource::Dynamic(request) => {
                for rig_desc in &request.desc.rigs {
                    rigs.push(rig_desc.rig.clone());
                }
            }
        }
    }
    Ok(ValidatedSpec {
        universe,
        ground,
        ground_id,
        rigs,
        clock: SampleClock::from_spec(spec),
    })
}

/// One prepared incoming interval: the effective source
/// to bake (pose override and velocity seeding already
/// applied exactly once), the velocity outcome of the
/// boundary, and the measured pose residual that gated
/// the handoff.
pub(super) struct PreparedBoundary {
    pub(super) effective: IntervalSource,
    pub(super) outcome: BoundaryOutcome,
    pub(super) pose: PoseResidual,
}

/// Prepares the boundary before `interval` (index
/// `index >= 1`) from its predecessor: transferred
/// velocities, exactly-once preparation, incoming-start
/// affines and the pose-continuity gate. Reads only
/// `prev`'s stored samples and request; returns the
/// effective source clone to bake.
pub(super) fn prepare_boundary(
    index: usize,
    interval: &IntervalSpec,
    prev: &PrevInterval,
    validated: &ValidatedSpec,
    policy: &HandoffPolicy,
) -> Result<PreparedBoundary, TransitionError> {
    let mut effective = interval.source.clone();
    let transferred =
        transferred_velocities(&prev.samples, prev.ownership, validated.clock.dt_secs());
    let outcome = match &mut effective {
        IntervalSource::Dynamic(request) => prepare_dynamic(
            index,
            interval,
            request,
            prev,
            &transferred,
            policy,
            &validated.universe,
            validated.ground_id.as_deref(),
            &validated.clock,
        )?,
        IntervalSource::Kinematic(_) => prepare_kinematic(
            index,
            interval,
            &transferred,
            policy,
            &validated.universe,
            validated.ground_id.as_deref(),
        )?,
    };
    let next_affines = match &effective {
        IntervalSource::Kinematic(request) => kinematic_start_affines(request)?,
        IntervalSource::Dynamic(request) => dynamic_start_affines(request)?,
    };
    let prev_last = prev
        .samples
        .last()
        .expect("a baked interval stores at least one sample");
    let pose = pose_residual(
        prev_last,
        &next_affines,
        &validated.universe,
        validated.ground_id.as_deref(),
    );
    if pose.translation_m > policy.max_pose_error_m
        || pose.rotation_rad > policy.max_rotation_error_rad
    {
        // Name the body responsible for the exceeded
        // dimension (a bone rotating about its own
        // pivot can jump in rotation at zero
        // translation error).
        let culprit = if pose.translation_m > policy.max_pose_error_m {
            &pose.worst_body
        } else {
            &pose.worst_rotation_body
        };
        return Err(TransitionError::at(
            POSE_DISCONTINUITY,
            format!(
                "interval {index} body `{culprit}`: pose at the boundary differs by \
                 {:.6} m / {:.6} rad, beyond the declared handoff tolerance \
                 {:.6} m / {:.6} rad; the incoming interval would teleport \
                 the body",
                pose.translation_m,
                pose.rotation_rad,
                policy.max_pose_error_m,
                policy.max_rotation_error_rad
            ),
            format!("intervals[{index}].body:{culprit}"),
        ));
    }
    Ok(PreparedBoundary {
        effective,
        outcome,
        pose,
    })
}
