//! Stitching/composition seam: see `Stitcher` below.
//! Lives in its own module so the composition contract
//! (bake as-is, reorder to the handoff universe, store
//! the boundary once, seal once) is stated and tested in
//! one place, separate from handoff preparation and
//! residual measurement.

use super::clock::SampleClock;
use super::handoff::ValidatedSpec;
use super::pose_math::{quat_of, rotation_angle};
use super::{
    IntervalSource, OWNERSHIP_GAP, Ownership, TRANSITION_GENERATOR_VERSION,
    TRANSITION_SOLVER_VERSION, TransitionError, TransitionSpec,
};
use crate::motion::bake::{
    BakeLimits, DIRECTED_CROSS_PLATFORM_TOLERANCE, DIRECTED_SOLVER_VERSION, DeterminismClass,
    GENERATOR_VERSION, MotionTrack, PHYSICS_CROSS_PLATFORM_TOLERANCE, PHYSICS_SOLVER_VERSION,
    SampledBody, TRACK_UNITS, TRACK_VERSION, TrackHeader, TrackSample, TrackSourceKind,
    bake_directed_with_context, bake_physics_with_context, directed_input_digest,
    physics_input_digest,
};
use crate::motion::physics::{GroundDesc, PhysicsConfig};
use crate::operation::OperationContext;
use glam::Vec3;
use serde::Serialize;

fn push_chunk(buf: &mut Vec<u8>, chunk: &[u8]) {
    buf.extend_from_slice(&(chunk.len() as u64).to_le_bytes());
    buf.extend_from_slice(chunk);
}
fn push_str(buf: &mut Vec<u8>, value: &str) {
    push_chunk(buf, value.as_bytes());
}
fn push_u64(buf: &mut Vec<u8>, value: u64) {
    push_chunk(buf, &value.to_le_bytes());
}
fn push_f32(buf: &mut Vec<u8>, value: f32) {
    push_chunk(buf, &value.to_bits().to_le_bytes());
}
fn push_bool(buf: &mut Vec<u8>, value: bool) {
    push_chunk(buf, &[u8::from(value)]);
}

/// Input digest of a transition spec: the SAI-089 reuse
/// key discipline applied to ownership. Covers the
/// generator versions, each interval's ownership kind,
/// the interval source's own SAI-089 input digest,
/// declared starts, drop declarations, body overrides,
/// the shared sample clock and the handoff tolerances.
/// The source revision is provenance and excluded, as in
/// SAI-089: editing an interval's ownership rotates the
/// digest, a camera-only or revision-only edit does not.
pub fn transition_input_digest(spec: &TransitionSpec) -> String {
    let mut buf: Vec<u8> = Vec::new();
    push_str(&mut buf, "transition");
    push_u64(&mut buf, u64::from(TRANSITION_GENERATOR_VERSION));
    push_u64(&mut buf, u64::from(GENERATOR_VERSION));
    push_str(&mut buf, PHYSICS_SOLVER_VERSION);
    push_str(&mut buf, DIRECTED_SOLVER_VERSION);
    push_f32(&mut buf, spec.dt_secs);
    push_u64(&mut buf, u64::from(spec.world_origin));
    push_u64(&mut buf, spec.max_intervals);
    let h = &spec.handoff;
    push_f32(&mut buf, h.max_pose_error_m);
    push_f32(&mut buf, h.max_rotation_error_rad);
    push_f32(&mut buf, h.max_velocity_error_mps);
    push_f32(&mut buf, h.max_angular_velocity_error_radps);
    push_u64(&mut buf, spec.intervals.len() as u64);
    for interval in &spec.intervals {
        push_str(&mut buf, interval.ownership().stamp());
        match &interval.source {
            IntervalSource::Kinematic(request) => {
                push_str(&mut buf, &directed_input_digest(request));
            }
            IntervalSource::Dynamic(request) => {
                push_str(&mut buf, &physics_input_digest(request));
            }
        }
        push_u64(&mut buf, interval.declared_start.unwrap_or(u64::MAX));
        push_bool(&mut buf, interval.declare_velocity_drop);
        push_u64(&mut buf, interval.body_ownership.len() as u64);
        for (body, ownership) in &interval.body_ownership {
            push_str(&mut buf, body);
            push_str(&mut buf, ownership.stamp());
        }
    }
    crate::planner::hash_document_revision(b"saiakera:transition-input:v1", &buf)
}

/// Fixed ground body state synthesized into kinematic
/// samples: the slab centre, identity rotation, zero
/// velocity (the SAI-088 ground placement, constant).
fn ground_body(ground: &GroundDesc) -> SampledBody {
    SampledBody {
        body: crate::motion::bake::BodyIdText::new(ground.id.as_str()),
        translation: [0.0, ground.ground_y.0 - ground.thickness * 0.5, 0.0],
        rotation: [0.0, 0.0, 0.0, 1.0],
        linear_velocity: [0.0; 3],
        angular_velocity: [0.0; 3],
    }
}

/// Reorders one baked interval track into universe order,
/// synthesizing the fixed ground body where the source
/// kind does not store it. Rewrite of sample times to the
/// stitched clock happens at append time.
fn reorder_track(
    source: &MotionTrack,
    universe: &[String],
    ground: Option<&GroundDesc>,
) -> Vec<TrackSample> {
    let mut out = Vec::with_capacity(source.samples.len());
    for sample in &source.samples {
        let mut bodies = Vec::with_capacity(universe.len());
        for id in universe {
            if let Some(body) = sample.bodies.iter().find(|b| b.body.as_str() == id) {
                bodies.push(body.clone());
            } else if let Some(ground) = ground.filter(|g| g.id.as_str() == id) {
                bodies.push(ground_body(ground));
            }
        }
        out.push(TrackSample {
            time_seconds: sample.time_seconds,
            bodies,
        });
    }
    out
}

/// Serializable mirror of the SAI-088 settings, rebuilt
/// from a config (the SAI-089 document form).
fn track_settings(config: &PhysicsConfig) -> crate::motion::bake::TrackPhysicsSettings {
    crate::motion::bake::TrackPhysicsSettings {
        dt_secs: config.dt_secs,
        gravity: config.gravity,
        solver_iterations: config.solver_iterations,
        modality: match config.modality {
            crate::motion::physics::JointModality::Multibody => "multibody".to_string(),
            crate::motion::physics::JointModality::Impulse => "impulse".to_string(),
        },
        max_bodies: config.max_bodies,
        max_joints: config.max_joints,
        max_colliders_per_body: config.max_colliders_per_body,
        max_steps: config.max_steps,
    }
}

/// Content digest sealing, recomputed with the SAI-089
/// recipe (domain-separated Blake3 over the header with
/// its seal blanked, plus every sample): the stitched
/// track must pass [`MotionTrack::validate`] unchanged.
fn seal_content_digest(header: &TrackHeader, samples: &[TrackSample]) -> String {
    #[derive(Serialize)]
    struct ContentView<'a> {
        header: &'a TrackHeader,
        samples: &'a [TrackSample],
    }
    let mut sealed = header.clone();
    sealed.content_digest = String::new();
    let bytes = serde_json::to_vec(&ContentView {
        header: &sealed,
        samples,
    })
    .expect("track content serializes");
    crate::planner::hash_document_revision(b"saiakera:motion-track-content:v1", &bytes)
}

/// Rig/collider digest field of a stitched header: hash
/// over the body universe and every interval's source
/// digest (ownership enters through the input digest;
/// this field names the stored bodies' provenance).
fn transition_rig_digest(spec: &TransitionSpec, universe: &[String]) -> String {
    let mut buf: Vec<u8> = Vec::new();
    push_u64(&mut buf, universe.len() as u64);
    for body in universe {
        push_str(&mut buf, body);
    }
    for interval in &spec.intervals {
        match &interval.source {
            IntervalSource::Kinematic(request) => {
                push_str(&mut buf, &directed_input_digest(request));
            }
            IntervalSource::Dynamic(request) => {
                push_str(&mut buf, &physics_input_digest(request));
            }
        }
    }
    crate::planner::hash_document_revision(b"saiakera:transition-rig:v1", &buf)
}

/// Copy fidelity of one appended interval: how far the
/// stored (reordered, time-rewritten) samples drifted
/// from the interval source samples they were copied
/// from. Measured here, reported by the residual seam.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct ReplayDelta {
    pub(super) translation_m: f32,
    pub(super) rotation_rad: f32,
}

/// One baked interval staged for stitching: the SAI-089
/// source track as baked, and its samples reordered to
/// the handoff body universe (ground synthesized where
/// the source kind does not store it).
pub(super) struct BakedInterval {
    pub(super) source_track: MotionTrack,
    pub(super) reordered: Vec<TrackSample>,
}

impl BakedInterval {
    /// Bodies of the interval's first stored sample (the
    /// incoming boundary sample its predecessor is
    /// measured against).
    pub(super) fn first_bodies(&self) -> &[SampledBody] {
        &self.reordered[0].bodies
    }
}

/// Composition seam (SAI-101), responsibility (b):
/// produces the resolved track samples and digests.
///
/// `Stitcher` owns the accumulating stitched samples.
/// [`Stitcher::bake`] runs one prepared interval through
/// the SAI-089 bake entrances exactly as the monolith
/// did (directed or physics, same limits and context
/// charges) and reorders the result to the handoff body
/// universe; [`Stitcher::append`] stores it once (the
/// shared boundary sample is the predecessor's, skipped
/// here), charges one operation unit per stored sample
/// and rewrites sample times on the owned sample clock;
/// [`Stitcher::seal`] builds and seals the header —
/// input digest, rig digest, content digest, solver
/// stamp, determinism class and tolerance — and
/// validates the finished track before returning it.
///
/// Bake-seam finding (reported, not edited here): the
/// SAI-089 helpers this seam recomputes — the physics
/// body-id listing, the content-seal recipe and the
/// rig-digest recipe — are private to `bake`, so the
/// transition seam keeps its single local implementation
/// of each (body listing in `handoff`, seal/digests
/// here). Exporting them from `bake` would remove the
/// duplication across the seam; until then this module
/// is the one place a recipe change must be mirrored.
pub(super) struct Stitcher {
    universe: Vec<String>,
    ground: Option<GroundDesc>,
    ground_id: Option<String>,
    clock: SampleClock,
    samples: Vec<TrackSample>,
    first_physics_settings: Option<crate::motion::bake::TrackPhysicsSettings>,
}

impl Stitcher {
    /// A stitcher over the validated body universe,
    /// ground and sample clock.
    pub(super) fn new(validated: &ValidatedSpec) -> Self {
        Self {
            universe: validated.universe.clone(),
            ground: validated.ground.clone(),
            ground_id: validated.ground_id.clone(),
            clock: validated.clock,
            samples: Vec::new(),
            first_physics_settings: None,
        }
    }
    /// Samples stitched so far (the boundary index of
    /// the next interval is `len() - 1` before appending).
    pub(super) fn len(&self) -> usize {
        self.samples.len()
    }
    /// Stitched samples so far, for residual assessment.
    pub(super) fn samples(&self) -> &[TrackSample] {
        &self.samples
    }
    /// Bakes one prepared interval through SAI-089 and
    /// reorders it to the universe, refusing a sample
    /// whose stored body count is not the universe
    /// (a body with no owner there). The first dynamic
    /// interval's physics settings are captured for the
    /// sealed header, before its bake, as before.
    pub(super) fn bake(
        &mut self,
        index: usize,
        effective: &IntervalSource,
        limits: &BakeLimits,
        ctx: &OperationContext,
    ) -> Result<BakedInterval, TransitionError> {
        let source_track = match effective {
            IntervalSource::Kinematic(request) => bake_directed_with_context(request, limits, ctx)?,
            IntervalSource::Dynamic(request) => {
                if self.first_physics_settings.is_none() {
                    self.first_physics_settings = Some(track_settings(&request.config));
                }
                bake_physics_with_context(request, limits, ctx)?
            }
        };
        let reordered = reorder_track(&source_track, &self.universe, self.ground.as_ref());
        for (sample_index, sample) in reordered.iter().enumerate() {
            if sample.bodies.len() != self.universe.len() {
                return Err(TransitionError::at(
                    OWNERSHIP_GAP,
                    format!(
                        "interval {index} sample {sample_index} stores {} bodies and \
                         the scene declares {}; a body has no owner there",
                        sample.bodies.len(),
                        self.universe.len()
                    ),
                    format!("intervals[{index}]"),
                ));
            }
        }
        Ok(BakedInterval {
            source_track,
            reordered,
        })
    }
    /// Appends a baked interval's samples, skipping its
    /// first sample when it shares the boundary with the
    /// predecessor. Charges one unit per stored sample
    /// and measures copy fidelity against the source
    /// samples it copies from (excluding the fixed
    /// ground body, which is synthesized, not copied).
    pub(super) fn append(
        &mut self,
        baked: &BakedInterval,
        skip_first: bool,
        ctx: &OperationContext,
    ) -> Result<ReplayDelta, TransitionError> {
        let mut delta = ReplayDelta::default();
        for (local_index, sample) in baked.reordered.iter().enumerate() {
            if skip_first && local_index == 0 {
                continue;
            }
            ctx.charge(1)?;
            if let Some(source_sample) = baked.source_track.samples.get(local_index) {
                for body in &sample.bodies {
                    if Some(body.body.as_str()) == self.ground_id.as_deref() {
                        continue;
                    }
                    if let Some(source_body) = source_sample
                        .bodies
                        .iter()
                        .find(|b| b.body.as_str() == body.body.as_str())
                    {
                        let dist = Vec3::from_array(body.translation)
                            .distance(Vec3::from_array(source_body.translation));
                        delta.translation_m = delta.translation_m.max(dist);
                        delta.rotation_rad = delta
                            .rotation_rad
                            .max(rotation_angle(quat_of(body), quat_of(source_body)));
                    }
                }
            }
            let global_index = self.samples.len() as u64;
            self.samples.push(TrackSample {
                time_seconds: self.clock.time_seconds(global_index),
                bodies: sample.bodies.clone(),
            });
        }
        Ok(delta)
    }
    /// Seals the stitched samples into the resolved
    /// track: header (solver stamp from the interval
    /// ownership mix, digests, tolerance by presence of
    /// dynamic intervals, first dynamic settings),
    /// content digest, and `MotionTrack::validate`.
    pub(super) fn seal(self, spec: &TransitionSpec) -> Result<MotionTrack, TransitionError> {
        let any_dynamic = spec
            .intervals
            .iter()
            .any(|interval| interval.ownership() == Ownership::Dynamic);
        let any_kinematic = spec
            .intervals
            .iter()
            .any(|interval| interval.ownership() == Ownership::Kinematic);
        let solver_stamp = match (any_dynamic, any_kinematic) {
            (true, true) => format!(
                "{TRANSITION_SOLVER_VERSION}:{}+{}",
                PHYSICS_SOLVER_VERSION, DIRECTED_SOLVER_VERSION
            ),
            (true, false) => format!("{TRANSITION_SOLVER_VERSION}:{PHYSICS_SOLVER_VERSION}"),
            _ => format!("{TRANSITION_SOLVER_VERSION}:{DIRECTED_SOLVER_VERSION}"),
        };
        let mut header = TrackHeader {
            version: TRACK_VERSION,
            generator_version: GENERATOR_VERSION,
            solver_version: solver_stamp,
            source_kind: if any_dynamic {
                TrackSourceKind::Physics
            } else {
                TrackSourceKind::Directed
            },
            source_revision: spec.source_revision.clone(),
            rig_collider_digest: transition_rig_digest(spec, &self.universe),
            input_digest: transition_input_digest(spec),
            content_digest: String::new(),
            determinism_class: DeterminismClass::SamePlatformBitIdentical,
            cross_platform_tolerance: if any_dynamic {
                PHYSICS_CROSS_PLATFORM_TOLERANCE
            } else {
                DIRECTED_CROSS_PLATFORM_TOLERANCE
            },
            units: TRACK_UNITS.to_string(),
            dt_secs: spec.dt_secs,
            world_origin: spec.world_origin,
            body_ids: self.universe,
            sample_count: 0,
            steps_taken: 0,
            physics_settings: self.first_physics_settings,
            directed_clip_fingerprint: None,
        };
        header.sample_count = self.samples.len() as u64;
        header.steps_taken = header.sample_count.saturating_sub(1);
        header.content_digest = seal_content_digest(&header, &self.samples);
        let track = MotionTrack {
            header,
            samples: self.samples,
        };
        track.validate()?;
        Ok(track)
    }
}
