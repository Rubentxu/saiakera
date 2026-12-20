//! SAI-090 tests: ownership transfer pose+velocity
//! continuity in both directions, exactly-once velocity
//! application, impossible-transfer and declared-drop
//! paths, gap/overlap/conflict ownership failures,
//! pose-discontinuity failure, the stylized fall fixture
//! (settle + ground contact + bounded joint error),
//! replay-vs-direct equivalence within the declared
//! SAI-089 tolerances, cancellation/budget publishing
//! nothing, caps refusing before simulating, digest
//! rotation on ownership edits, and feature-off honesty.

use super::*;
use crate::film::{
    Interpolation as FrameInterpolation, LocalFrame, ShotTimeMapping, TimeRate, TimeSegment,
};
use crate::geometry::Radian;
#[cfg(feature = "rapier-backend")]
use crate::motion::bake::PHYSICS_CROSS_PLATFORM_TOLERANCE;
use crate::motion::bake::{
    BakeLimits, DIRECTED_CROSS_PLATFORM_TOLERANCE, DirectedBakeRequest, PhysicsBakeRequest,
    bake_directed,
};
use crate::motion::clip::{ClipDef, ClipId, Keyframe, LoopMode, RootMotionPolicy};
use crate::motion::contact::Collider;
use crate::motion::physics::{MotionKind, PhysicsConfig, PhysicsSceneDesc, RigDesc};
use crate::motion::rig::{Bone, BoneId, Joint, JointId, JointKind, Pose, Rig};
use crate::operation::{OPERATION_BUDGET_EXCEEDED, OPERATION_CANCELLED, OperationContext};
use crate::scene::Meter;

const DT: f32 = 1.0 / 60.0;

fn meters(x: f32, y: f32, z: f32) -> [Meter; 3] {
    [Meter(x), Meter(y), Meter(z)]
}

fn root_at(x: f32, y: f32, z: f32) -> Affine3 {
    Affine3 {
        linear: Mat3::IDENTITY,
        translation: Vec3::new(x, y, z),
    }
}

/// Two-bone revolute-Z chain `b0 → b1`, 1 m link (the
/// SAI-088/089 pendulum fixture shape).
fn chain_rig() -> Rig {
    Rig {
        bones: vec![
            Bone::new("b0", "i-b0", None, meters(0.0, 0.0, 0.0)),
            Bone::new("b1", "i-b1", Some(BoneId::new("b0")), meters(1.0, 0.0, 0.0)),
        ],
        joints: vec![Joint {
            id: JointId::new("j1"),
            parent_bone: BoneId::new("b0"),
            child_bone: BoneId::new("b1"),
            kind: JointKind::Revolute {
                axis: [0.0, 0.0, 1.0],
                min: Radian(-std::f32::consts::PI),
                max: Radian(std::f32::consts::PI),
            },
        }],
        attachments: Vec::new(),
    }
}

fn angle_pose(degrees: f32) -> Pose {
    Pose::rest().with_angle("j1", Radian::from_degrees(degrees))
}

/// Clip sweeping j1 0° → 40° by 0.5 s, then holding the
/// pose static to 1.0 s: end velocity is zero.
fn sweep_hold_clip() -> ClipDef {
    ClipDef::new(
        ClipId::new("sweep-hold"),
        1.0,
        LoopMode::Once,
        RootMotionPolicy::External,
        vec![
            Keyframe::new(0.0, Pose::rest()),
            Keyframe::new(0.5, angle_pose(40.0)),
            Keyframe::new(1.0, angle_pose(40.0)),
        ],
    )
}

/// Clip sweeping j1 0° → 40° linearly over the whole
/// second: still moving at the end.
#[cfg(feature = "rapier-backend")]
fn sweep_moving_clip() -> ClipDef {
    ClipDef::new(
        ClipId::new("sweep-moving"),
        1.0,
        LoopMode::Once,
        RootMotionPolicy::External,
        vec![
            Keyframe::new(0.0, Pose::rest()),
            Keyframe::new(1.0, angle_pose(40.0)),
        ],
    )
}

/// Clip holding j1 at a constant angle for 0.5 s.
fn constant_clip(id: &str, degrees: f32) -> ClipDef {
    ClipDef::new(
        ClipId::new(id),
        0.5,
        LoopMode::Once,
        RootMotionPolicy::External,
        vec![
            Keyframe::new(0.0, angle_pose(degrees)),
            Keyframe::new(0.5, angle_pose(degrees)),
        ],
    )
}

fn directed(rig: Rig, clip: ClipDef, steps: u64, root: Affine3) -> DirectedBakeRequest {
    DirectedBakeRequest::new("rev-test", rig, clip, DT, steps).with_placement(root, 0)
}

/// Physics template for the chain rig at `degrees`, root
/// fixed or dynamic, sphere colliders at bone origins.
fn pendulum_desc(degrees: f32, root_motion: MotionKind, root: Affine3) -> RigDesc {
    let rig = chain_rig();
    let pose = angle_pose(degrees);
    let world = rig.evaluate_from(&pose, root).unwrap();
    let bone_colliders = world
        .bones
        .iter()
        .map(|bw| {
            (
                bw.bone.clone(),
                Collider::sphere(
                    format!("c-{}", bw.bone),
                    "rig",
                    None,
                    bw.world.translation,
                    Meter(0.08),
                )
                .unwrap(),
            )
        })
        .collect();
    RigDesc {
        rig,
        pose,
        root_affine: root,
        root_motion,
        bone_colliders,
        bone_props: std::collections::BTreeMap::new(),
    }
}

fn physics_request(desc: PhysicsSceneDesc, steps: u64) -> PhysicsBakeRequest {
    PhysicsBakeRequest::new("rev-test", desc, PhysicsConfig::default(), steps)
}

fn chain_physics_request(
    degrees: f32,
    root_motion: MotionKind,
    root: Affine3,
    steps: u64,
) -> PhysicsBakeRequest {
    physics_request(
        PhysicsSceneDesc {
            ground: None,
            rigs: vec![pendulum_desc(degrees, root_motion, root)],
            bodies: Vec::new(),
        },
        steps,
    )
}

fn spec(intervals: Vec<IntervalSpec>) -> TransitionSpec {
    TransitionSpec::new("rev-test", intervals, DT)
}

fn resolve(spec: &TransitionSpec) -> Result<ResolvedTransition, TransitionError> {
    resolve_transition(spec, &BakeLimits::default())
}

/// Exactly-once contract at the primitive level: applying
/// a velocity transfer assigns it; applying again is
/// `double_transfer` and leaves the target untouched (no
/// addition, no double application).
#[test]
fn velocity_transfer_applies_exactly_once() {
    let mut transfer = VelocityTransfer::new("ball", [1.0, 2.0, 3.0], [0.1, 0.0, 0.0]);
    let mut linear = [0.0; 3];
    let mut angular = [0.0; 3];
    transfer.apply_once(&mut linear, &mut angular).unwrap();
    assert_eq!(linear, [1.0, 2.0, 3.0]);
    assert_eq!(angular, [0.1, 0.0, 0.0]);
    assert!(transfer.is_applied());
    let err = transfer.apply_once(&mut linear, &mut angular).unwrap_err();
    assert_eq!(err.code, DOUBLE_TRANSFER);
    assert!(err.message.contains("ball"), "{err}");
    assert_eq!(
        linear,
        [1.0, 2.0, 3.0],
        "second application changes nothing"
    );
}

/// Kinematic → kinematic pose continuity is measured and
/// a pose jump beyond tolerance fails explicitly, naming
/// interval and body (feature-independent).
#[test]
fn pose_discontinuity_fails_explicitly() {
    let first = directed(chain_rig(), sweep_hold_clip(), 60, root_at(0.0, 2.0, 0.0));
    let second = directed(
        chain_rig(),
        constant_clip("jump", -30.0),
        30,
        root_at(0.0, 2.0, 0.0),
    );
    let spec = spec(vec![
        IntervalSpec::kinematic(first),
        IntervalSpec::kinematic(second),
    ]);
    let err = resolve(&spec).unwrap_err();
    assert_eq!(err.code, POSE_DISCONTINUITY, "{err}");
    assert!(err.message.contains("interval 1"), "{err}");
    assert!(err.message.contains("b1"), "{err}");
}

/// Declared interval starts: a start ahead of the
/// cumulative position is an ownership gap; behind it an
/// overlap. Both fail before any bake.
#[test]
fn declared_start_gap_and_overlap_fail_explicitly() {
    let make = |start: u64| {
        spec(vec![
            IntervalSpec::kinematic(directed(
                chain_rig(),
                sweep_hold_clip(),
                60,
                root_at(0.0, 2.0, 0.0),
            )),
            IntervalSpec::kinematic(directed(
                chain_rig(),
                constant_clip("hold40", 40.0),
                30,
                root_at(0.0, 2.0, 0.0),
            ))
            .with_declared_start(start),
        ])
    };
    let gap = resolve(&make(61)).unwrap_err();
    assert_eq!(gap.code, OWNERSHIP_GAP, "{gap}");
    assert!(gap.message.contains("interval 1"), "{gap}");
    let overlap = resolve(&make(30)).unwrap_err();
    assert_eq!(overlap.code, OWNERSHIP_OVERLAP, "{overlap}");
    assert!(overlap.message.contains("interval 1"), "{overlap}");
    // The contiguous declaration resolves.
    assert!(resolve(&make(60)).is_ok());
}

/// A body missing from one interval has no owner there:
/// ownership gap naming interval and body.
#[test]
fn body_missing_from_interval_is_ownership_gap() {
    let single = Rig {
        bones: vec![Bone::new("b0", "i-b0", None, meters(0.0, 0.0, 0.0))],
        joints: Vec::new(),
        attachments: Vec::new(),
    };
    let clip = ClipDef::new(
        ClipId::new("single"),
        0.5,
        LoopMode::Once,
        RootMotionPolicy::External,
        vec![
            Keyframe::new(0.0, Pose::rest()),
            Keyframe::new(0.5, Pose::rest()),
        ],
    );
    let spec = spec(vec![
        IntervalSpec::kinematic(directed(single, clip, 30, root_at(0.0, 2.0, 0.0))),
        IntervalSpec::dynamic(chain_physics_request(
            0.0,
            MotionKind::Dynamic,
            root_at(0.0, 2.0, 0.0),
            10,
        )),
    ]);
    let err = resolve(&spec).unwrap_err();
    assert_eq!(err.code, OWNERSHIP_GAP, "{err}");
    assert!(err.message.contains("b1"), "{err}");
    assert!(err.message.contains("interval 0"), "{err}");
}

/// A per-body override contradicting the interval source
/// is an ownership conflict; the matching declaration is
/// accepted.
#[test]
fn body_ownership_override_conflict_fails() {
    let bad = spec(vec![
        IntervalSpec::kinematic(directed(
            chain_rig(),
            sweep_hold_clip(),
            60,
            root_at(0.0, 2.0, 0.0),
        ))
        .with_body_ownership("b1", Ownership::Dynamic),
    ]);
    let err = resolve(&bad).unwrap_err();
    assert_eq!(err.code, OWNERSHIP_CONFLICT, "{err}");
    assert!(err.message.contains("b1"), "{err}");

    let good = spec(vec![
        IntervalSpec::kinematic(directed(
            chain_rig(),
            sweep_hold_clip(),
            60,
            root_at(0.0, 2.0, 0.0),
        ))
        .with_body_ownership("b1", Ownership::Kinematic),
    ]);
    assert!(resolve(&good).is_ok());
}

/// Structural validation: empty intervals, a sample-clock
/// mismatch, and an empty source revision are invalid,
/// before any simulation.
#[test]
fn invalid_specs_fail_before_simulating() {
    let empty = TransitionSpec::new("rev-test", Vec::new(), DT);
    assert_eq!(resolve(&empty).unwrap_err().code, INVALID_TRANSITION);

    let mut bad_clock = spec(vec![IntervalSpec::kinematic(directed(
        chain_rig(),
        sweep_hold_clip(),
        60,
        root_at(0.0, 2.0, 0.0),
    ))]);
    bad_clock.dt_secs = 1.0 / 30.0;
    let err = resolve(&bad_clock).unwrap_err();
    assert_eq!(err.code, INVALID_TRANSITION, "{err}");
    assert!(err.message.contains("interval 0"), "{err}");

    let mut bad_revision = spec(vec![IntervalSpec::kinematic(directed(
        chain_rig(),
        sweep_hold_clip(),
        60,
        root_at(0.0, 2.0, 0.0),
    ))]);
    bad_revision.source_revision = String::new();
    assert_eq!(resolve(&bad_revision).unwrap_err().code, INVALID_TRANSITION);
}

/// Bake caps refuse the whole transition before any
/// interval is simulated.
#[test]
fn limits_refuse_before_simulating() {
    let spec = spec(vec![IntervalSpec::kinematic(directed(
        chain_rig(),
        sweep_hold_clip(),
        60,
        root_at(0.0, 2.0, 0.0),
    ))]);
    let limits = BakeLimits {
        max_steps: 10,
        ..BakeLimits::default()
    };
    let err = resolve_transition(&spec, &limits).unwrap_err();
    assert_eq!(err.code, TRANSITION_LIMIT_EXCEEDED, "{err}");
}

/// Cancellation and budget exhaustion publish nothing:
/// the resolver returns the operation code and no track.
#[test]
fn cancellation_and_budget_publish_nothing() {
    let spec = spec(vec![
        IntervalSpec::kinematic(directed(
            chain_rig(),
            sweep_hold_clip(),
            60,
            root_at(0.0, 2.0, 0.0),
        )),
        IntervalSpec::kinematic(directed(
            chain_rig(),
            constant_clip("hold40", 40.0),
            30,
            root_at(0.0, 2.0, 0.0),
        )),
    ]);
    let cancelled_ctx = OperationContext::new(120_000);
    cancelled_ctx.token().cancel();
    let err =
        resolve_transition_with_context(&spec, &BakeLimits::default(), &cancelled_ctx).unwrap_err();
    assert_eq!(err.code, OPERATION_CANCELLED, "{err}");

    let tiny_ctx = OperationContext::new(1);
    let err =
        resolve_transition_with_context(&spec, &BakeLimits::default(), &tiny_ctx).unwrap_err();
    assert_eq!(err.code, OPERATION_BUDGET_EXCEEDED, "{err}");
}

fn segment(
    local_start: u32,
    local_end: u32,
    num: i64,
    den: u32,
    world_at_start: i64,
) -> TimeSegment {
    TimeSegment {
        local_start,
        local_end,
        rate: TimeRate {
            numerator: num,
            denominator: den,
        },
        world_at_start,
    }
}

/// Replay-vs-direct equivalence: stitched samples equal
/// direct clip+FK sampling within the directed tolerance
/// (1e-4 m), the report's replay residual records the
/// measured copy error, and SAI-076 mapped replay
/// (forward and reverse) reads stored samples only.
#[test]
fn replay_matches_direct_sampling_within_tolerances() {
    let rig = chain_rig();
    let root = root_at(0.0, 2.0, 0.0);
    let spec = spec(vec![
        IntervalSpec::kinematic(directed(rig.clone(), sweep_hold_clip(), 60, root)),
        IntervalSpec::kinematic(directed(
            rig.clone(),
            constant_clip("hold40", 40.0),
            30,
            root,
        )),
    ]);
    let resolved = resolve(&spec).unwrap();
    let track = &resolved.track;
    assert_eq!(track.sample_count(), 91);
    track.validate().unwrap();
    assert!(
        resolved.report.replay_max_translation_error_m <= DIRECTED_CROSS_PLATFORM_TOLERANCE,
        "replay error {}",
        resolved.report.replay_max_translation_error_m
    );
    assert_eq!(
        track.header().cross_platform_tolerance,
        DIRECTED_CROSS_PLATFORM_TOLERANCE
    );
    // Direct clip+FK at t = 0.5 s equals stored sample 30.
    let clip = sweep_hold_clip();
    let sample = clip.sample(0.5).unwrap();
    let world = rig
        .evaluate_from(&sample.pose, root.compose(&sample.root_local_affine()))
        .unwrap();
    let direct_b1 = world.bone("b1").unwrap().world.translation;
    let stored = track.sample_exact(30).unwrap();
    let stored_b1 = Vec3::from_array(stored.body("b1").unwrap().translation);
    assert!(
        stored_b1.distance(direct_b1) <= DIRECTED_CROSS_PLATFORM_TOLERANCE,
        "stored {stored_b1:?} vs direct {direct_b1:?}"
    );
    // Direct SAI-089 bake of the first interval matches too.
    let direct_track = bake_directed(
        &directed(chain_rig(), sweep_hold_clip(), 60, root),
        &BakeLimits::default(),
    )
    .unwrap();
    let direct30 = direct_track.sample_exact(30).unwrap();
    assert_eq!(
        stored.body("b1").unwrap().translation,
        direct30.body("b1").unwrap().translation
    );
    // SAI-076 mapped replay: forward identity, then reverse
    // reads stored samples in descending order.
    let forward = ShotTimeMapping {
        interpolation: FrameInterpolation::Linear,
        segments: vec![segment(0, 91, 1, 1, 0)],
    };
    let at90 = track.sample_mapped(&forward, LocalFrame(90)).unwrap();
    assert_eq!(at90.bodies, track.sample_exact(90).unwrap().bodies);
    let reverse = ShotTimeMapping {
        interpolation: FrameInterpolation::Linear,
        segments: vec![segment(0, 91, -1, 1, 90)],
    };
    let rev0 = track.sample_mapped(&reverse, LocalFrame(0)).unwrap();
    assert_eq!(rev0.bodies, track.sample_exact(90).unwrap().bodies);
    let rev90 = track.sample_mapped(&reverse, LocalFrame(90)).unwrap();
    assert_eq!(rev90.bodies, track.sample_exact(0).unwrap().bodies);
    // Freeze: rate 0 returns the same stored frame throughout.
    let freeze = ShotTimeMapping {
        interpolation: FrameInterpolation::Linear,
        segments: vec![segment(0, 10, 0, 1, 30)],
    };
    let f0 = track.sample_mapped(&freeze, LocalFrame(0)).unwrap();
    let f9 = track.sample_mapped(&freeze, LocalFrame(9)).unwrap();
    assert_eq!(f0.bodies, f9.bodies);
    assert_eq!(f0.bodies, track.sample_exact(30).unwrap().bodies);
}

/// Ownership edits rotate the transition input digest
/// (SAI-089 store semantics: physical change misses);
/// a source-revision-only edit does not (provenance hit).
#[test]
fn ownership_edit_rotates_input_digest() {
    let kinematic_only = spec(vec![IntervalSpec::kinematic(directed(
        chain_rig(),
        sweep_hold_clip(),
        60,
        root_at(0.0, 2.0, 0.0),
    ))]);
    let kinematic_next = spec(vec![
        IntervalSpec::kinematic(directed(
            chain_rig(),
            sweep_hold_clip(),
            60,
            root_at(0.0, 2.0, 0.0),
        )),
        IntervalSpec::kinematic(directed(
            chain_rig(),
            constant_clip("hold40", 40.0),
            30,
            root_at(0.0, 2.0, 0.0),
        )),
    ]);
    let dynamic_next = spec(vec![
        IntervalSpec::kinematic(directed(
            chain_rig(),
            sweep_hold_clip(),
            60,
            root_at(0.0, 2.0, 0.0),
        )),
        IntervalSpec::dynamic(chain_physics_request(
            40.0,
            MotionKind::Dynamic,
            root_at(0.0, 2.0, 0.0),
            30,
        )),
    ]);
    let digest_k = transition_input_digest(&kinematic_next);
    let digest_d = transition_input_digest(&dynamic_next);
    assert_ne!(digest_k, digest_d, "ownership edit must rotate the digest");

    let mut revision_only = kinematic_next.clone();
    revision_only.source_revision = "rev-other".to_string();
    assert_eq!(
        transition_input_digest(&revision_only),
        digest_k,
        "source revision is provenance, excluded like SAI-089"
    );

    let resolved = resolve(&kinematic_only).unwrap();
    assert_eq!(
        resolved.input_digest(),
        transition_input_digest(&kinematic_only)
    );
    let mut store = crate::motion::bake::MotionTrackStore::with_default_capacity();
    store.insert(resolved.track.clone()).unwrap();
    assert!(
        store
            .get_by_input(&transition_input_digest(&kinematic_only))
            .is_some()
    );
    assert!(store.get_by_input(&digest_d).is_none());
}

/// Feature-off honesty: a dynamic interval without the
/// `rapier-backend` feature fails explicitly with
/// `backend_disabled`, before any bake.
#[cfg(not(feature = "rapier-backend"))]
#[test]
fn dynamic_ownership_without_backend_fails_explicitly() {
    let spec = spec(vec![IntervalSpec::dynamic(chain_physics_request(
        0.0,
        MotionKind::Dynamic,
        root_at(0.0, 2.0, 0.0),
        10,
    ))]);
    let err = resolve(&spec).unwrap_err();
    assert_eq!(err.code, BACKEND_DISABLED, "{err}");
    assert_eq!(err.code, crate::motion::physics::BACKEND_DISABLED);
}

/// Directed → dynamic continuity at a release from rest:
/// boundary pose equals the directed end pose, the
/// transferred (zero) velocity is exact, nothing is
/// dropped, and physics evolves from the next sample.
#[cfg(feature = "rapier-backend")]
#[test]
fn directed_to_dynamic_continuity_at_rest_release() {
    let root = root_at(0.0, 2.0, 0.0);
    let kinematic = directed(chain_rig(), sweep_hold_clip(), 60, root);
    let dynamic = chain_physics_request(0.0, MotionKind::Dynamic, root, 60);
    let spec = spec(vec![
        IntervalSpec::kinematic(kinematic.clone()),
        IntervalSpec::dynamic(dynamic),
    ]);
    let resolved = resolve(&spec).unwrap();
    let track = &resolved.track;
    assert_eq!(track.sample_count(), 121);
    assert_eq!(track.header().body_ids, ["b0", "b1"]);
    assert_eq!(
        track.header().cross_platform_tolerance,
        PHYSICS_CROSS_PLATFORM_TOLERANCE
    );
    track.validate().unwrap();
    let transition = &resolved.report.transitions[0];
    assert_eq!(transition.from_ownership, Ownership::Kinematic);
    assert_eq!(transition.to_ownership, Ownership::Dynamic);
    assert_eq!(transition.boundary_sample, 60);
    assert!(
        transition.pose_error_m <= DIRECTED_CROSS_PLATFORM_TOLERANCE,
        "pose error {}",
        transition.pose_error_m
    );
    assert!(
        transition.velocity_error_mps <= spec.handoff.max_velocity_error_mps,
        "velocity error {}",
        transition.velocity_error_mps
    );
    assert!(
        transition.dropped.is_empty(),
        "nothing dropped: {:?}",
        transition.dropped
    );
    // Boundary pose is the directed end pose, verbatim.
    let direct = bake_directed(&kinematic, &BakeLimits::default()).unwrap();
    let boundary = track.sample_exact(60).unwrap();
    let direct_end = direct.sample_exact(60).unwrap();
    assert_eq!(
        boundary.body("b1").unwrap().translation,
        direct_end.body("b1").unwrap().translation
    );
    assert_eq!(boundary.body("b1").unwrap().linear_velocity, [0.0; 3]);
    // Physics takes over from the next sample: b1 moves.
    let next = track.sample_exact(61).unwrap();
    let moved = Vec3::from_array(next.body("b1").unwrap().translation)
        .distance(Vec3::from_array(boundary.body("b1").unwrap().translation));
    assert!(
        moved > 0.0,
        "dynamic interval must evolve after the boundary"
    );
    // Replay residual stays within the physics tolerance.
    assert!(
        resolved.report.replay_max_translation_error_m <= PHYSICS_CROSS_PLATFORM_TOLERANCE,
        "replay {}",
        resolved.report.replay_max_translation_error_m
    );
}

/// A moving directed release into dynamic rig ownership
/// is impossible through the SAI-088 seam (no rig velocity
/// setter) and fails naming interval and body; declaring
/// the drop records it per body and resolves.
#[cfg(feature = "rapier-backend")]
#[test]
fn moving_directed_release_to_dynamic_rig_requires_declared_drop() {
    let root = root_at(0.0, 2.0, 0.0);
    let make = |declare_drop: bool| {
        spec(vec![
            IntervalSpec::kinematic(directed(chain_rig(), sweep_moving_clip(), 60, root)),
            IntervalSpec::dynamic(chain_physics_request(0.0, MotionKind::Dynamic, root, 30))
                .with_velocity_drop_declared(declare_drop),
        ])
    };
    let err = resolve(&make(false)).unwrap_err();
    assert_eq!(err.code, IMPOSSIBLE_TRANSFER, "{err}");
    assert!(err.message.contains("interval 1"), "{err}");
    assert!(err.message.contains("b1"), "{err}");

    let resolved = resolve(&make(true)).unwrap();
    let transition = &resolved.report.transitions[0];
    let dropped_b1 = transition
        .dropped
        .iter()
        .find(|d| d.body == "b1")
        .expect("b1 velocity drop is recorded");
    let dropped_angular = Vec3::from_array(dropped_b1.angular_velocity).length();
    assert!(dropped_angular > 0.1, "angular drop {dropped_angular}");
    assert!(
        transition.transferred_max_angular_speed_radps > 0.1,
        "transferred {}",
        transition.transferred_max_angular_speed_radps
    );
}

/// Dynamic → kinematic continuity at rest (pendulum
/// hanging at equilibrium): the boundary sample carries
/// the outgoing (zero) velocity, pose residual is at
/// FK/contact rounding, nothing is dropped.
#[cfg(feature = "rapier-backend")]
#[test]
fn dynamic_to_kinematic_continuity_at_rest() {
    let root = root_at(0.0, 3.0, 0.0);
    // -90° hangs the link straight down: equilibrium.
    let spec = spec(vec![
        IntervalSpec::dynamic(chain_physics_request(-90.0, MotionKind::Fixed, root, 30)),
        IntervalSpec::kinematic(directed(
            chain_rig(),
            constant_clip("hang", -90.0),
            30,
            root,
        )),
    ]);
    let resolved = resolve(&spec).unwrap();
    let transition = &resolved.report.transitions[0];
    assert_eq!(transition.from_ownership, Ownership::Dynamic);
    assert_eq!(transition.to_ownership, Ownership::Kinematic);
    assert_eq!(transition.boundary_sample, 30);
    assert!(
        transition.pose_error_m <= PHYSICS_CROSS_PLATFORM_TOLERANCE,
        "pose error {}",
        transition.pose_error_m
    );
    assert!(
        transition.velocity_error_mps <= spec.handoff.max_velocity_error_mps,
        "velocity error {}",
        transition.velocity_error_mps
    );
    assert!(transition.dropped.is_empty());
    let boundary = resolved.track.sample_exact(30).unwrap();
    let boundary_speed = Vec3::from_array(boundary.body("b1").unwrap().linear_velocity).length();
    assert!(
        boundary_speed <= spec.handoff.max_velocity_error_mps,
        "boundary velocity carried once: {boundary_speed}"
    );
}

/// Three-bone chain for a genuinely swinging pendulum
/// (a single link's mass sits on its own pivot and
/// cannot swing).
#[cfg(feature = "rapier-backend")]
fn chain3_rig() -> Rig {
    Rig {
        bones: vec![
            Bone::new("b0", "i-b0", None, meters(0.0, 0.0, 0.0)),
            Bone::new("b1", "i-b1", Some(BoneId::new("b0")), meters(1.0, 0.0, 0.0)),
            Bone::new("b2", "i-b2", Some(BoneId::new("b1")), meters(1.0, 0.0, 0.0)),
        ],
        joints: vec![
            Joint {
                id: JointId::new("j1"),
                parent_bone: BoneId::new("b0"),
                child_bone: BoneId::new("b1"),
                kind: JointKind::Revolute {
                    axis: [0.0, 0.0, 1.0],
                    min: Radian(-std::f32::consts::PI),
                    max: Radian(std::f32::consts::PI),
                },
            },
            Joint {
                id: JointId::new("j2"),
                parent_bone: BoneId::new("b1"),
                child_bone: BoneId::new("b2"),
                kind: JointKind::Revolute {
                    axis: [0.0, 0.0, 1.0],
                    min: Radian(-std::f32::consts::PI),
                    max: Radian(std::f32::consts::PI),
                },
            },
        ],
        attachments: Vec::new(),
    }
}

/// A swinging dynamic release into kinematic ownership
/// has nowhere for its velocity to go: impossible
/// transfer; with the drop declared, preparation passes
/// and the (moved) pose then fails continuity instead.
#[cfg(feature = "rapier-backend")]
#[test]
fn moving_dynamic_to_kinematic_requires_declared_drop() {
    let root = root_at(0.0, 3.0, 0.0);
    let pose = Pose::rest()
        .with_angle("j1", Radian::from_degrees(80.0))
        .with_angle("j2", Radian::from_degrees(15.0));
    let rig = chain3_rig();
    let world = rig.evaluate_from(&pose, root).unwrap();
    let bone_colliders = world
        .bones
        .iter()
        .map(|bw| {
            (
                bw.bone.clone(),
                Collider::sphere(
                    format!("c-{}", bw.bone),
                    "rig",
                    None,
                    bw.world.translation,
                    Meter(0.08),
                )
                .unwrap(),
            )
        })
        .collect();
    let dynamic = physics_request(
        PhysicsSceneDesc {
            ground: None,
            rigs: vec![RigDesc {
                rig: rig.clone(),
                pose: pose.clone(),
                root_affine: root,
                root_motion: MotionKind::Fixed,
                bone_colliders,
                bone_props: std::collections::BTreeMap::new(),
            }],
            bodies: Vec::new(),
        },
        30,
    );
    let clip = ClipDef::new(
        ClipId::new("hold-pendulum"),
        0.5,
        LoopMode::Once,
        RootMotionPolicy::External,
        vec![Keyframe::new(0.0, pose.clone()), Keyframe::new(0.5, pose)],
    );
    let make = |declare_drop: bool| {
        spec(vec![
            IntervalSpec::dynamic(dynamic.clone()),
            IntervalSpec::kinematic(directed(rig.clone(), clip.clone(), 30, root))
                .with_velocity_drop_declared(declare_drop),
        ])
    };
    // Velocity preparation runs before the pose check, so
    // the moving release fails as impossible transfer.
    let err = resolve(&make(false)).unwrap_err();
    assert_eq!(err.code, IMPOSSIBLE_TRANSFER, "{err}");
    assert!(err.message.contains("interval 1"), "{err}");
    // Declaring the drop admits the velocity handoff; the
    // pendulum has meanwhile moved, so pose continuity is
    // the failure that remains.
    let err = resolve(&make(true)).unwrap_err();
    assert_eq!(err.code, POSE_DISCONTINUITY, "{err}");
}

/// Loose-body dynamic → dynamic: the transferred velocity
/// seeds the next interval exactly once (assignment); a
/// template declaring a different velocity is a mismatch.
#[cfg(feature = "rapier-backend")]
#[test]
fn loose_body_velocity_transfer_is_exact_and_checked() {
    use crate::motion::physics::{BodyDesc, GroundDesc};
    let ball = |center: Vec3, velocity: [f32; 3]| {
        let mut body = BodyDesc::dynamic(
            "ball",
            Collider::sphere("c-ball", "ball", None, center, Meter(0.25)).unwrap(),
        );
        body.linear_velocity = velocity;
        body
    };
    let make = |vel2: [f32; 3]| {
        spec(vec![
            IntervalSpec::dynamic(physics_request(
                PhysicsSceneDesc {
                    ground: None,
                    rigs: Vec::new(),
                    bodies: vec![ball(Vec3::new(0.0, 2.0, 0.0), [1.0, 0.0, 0.0])],
                },
                0,
            )),
            IntervalSpec::dynamic(physics_request(
                PhysicsSceneDesc {
                    ground: Some(GroundDesc::new(Meter(0.0))),
                    rigs: Vec::new(),
                    bodies: vec![ball(Vec3::new(0.0, 2.0, 0.0), vel2)],
                },
                30,
            )),
        ])
    };
    let resolved = resolve(&make([1.0, 0.0, 0.0])).unwrap();
    let transition = &resolved.report.transitions[0];
    assert_eq!(transition.velocity_error_mps, 0.0);
    assert_eq!(transition.transferred_max_linear_speed_mps, 1.0);
    let boundary = resolved.track.sample_exact(0).unwrap();
    assert_eq!(
        boundary.body("ball").unwrap().linear_velocity,
        [1.0, 0.0, 0.0]
    );
    assert!(transition.dropped.is_empty());
    // Ground synthesized into the first interval's sample.
    assert!(boundary.body("ground").is_some());
    // SAI-123 AC1: the second interval introduces the floor.
    // Its effective colliders/ground measure the boundary
    // sample (the first interval declares no ground), the
    // whole-track minimum, and the final sample — matching
    // an independent `ground_query` over the stored ball
    // translations at the template radius.
    let ball_clearance = |sample: u64| {
        let frame = resolved.track.sample_exact(sample).unwrap();
        let ball = frame.body("ball").unwrap();
        let collider = Collider::sphere(
            "c-ball",
            "ball",
            None,
            Vec3::from_array(ball.translation),
            Meter(0.25),
        )
        .unwrap();
        crate::motion::contact::ground_query(&collider, Meter(0.0))
            .unwrap()
            .clearance
            .0
    };
    let last = resolved.track.sample_count() - 1;
    assert_eq!(
        transition.ground_clearance_m,
        Some(ball_clearance(0)),
        "boundary clearance measured with the incoming ground"
    );
    assert_eq!(
        resolved.report.final_ground_clearance_m,
        Some(ball_clearance(last)),
        "final clearance matches ground_query"
    );
    let expected_min = (0..=last).map(ball_clearance).fold(f32::INFINITY, f32::min);
    assert_eq!(
        resolved.report.min_ground_clearance_m,
        Some(expected_min),
        "minimum includes every applicable sample"
    );

    let err = resolve(&make([2.0, 0.0, 0.0])).unwrap_err();
    assert_eq!(err.code, VELOCITY_MISMATCH, "{err}");
    assert!(err.message.contains("ball"), "{err}");
}

/// SAI-123 AC2: ground is measured with each interval's
/// effective colliders and ground, not the first dynamic
/// interval's probe. A later interval declaring a larger
/// ball radius changes the final/minimum clearance by
/// exactly the radius delta; a later interval declaring
/// no ground contributes no clearance past the boundary;
/// and out-of-order replay reads cannot change the
/// stored samples the report measured. The shared
/// boundary sample is owned by the outgoing interval:
/// its clearance uses the outgoing radius.
#[cfg(feature = "rapier-backend")]
#[test]
fn ground_probe_uses_each_interval_effective_colliders() {
    use crate::motion::physics::{BodyDesc, GroundDesc};
    let ball = |radius: f32, velocity: [f32; 3]| {
        let mut body = BodyDesc::dynamic(
            "ball",
            Collider::sphere(
                "c-ball",
                "ball",
                None,
                Vec3::new(0.0, 2.0, 0.0),
                Meter(radius),
            )
            .unwrap(),
        );
        body.linear_velocity = velocity;
        body
    };
    let scene = |ground: Option<GroundDesc>, radius: f32| PhysicsSceneDesc {
        ground,
        rigs: Vec::new(),
        bodies: vec![ball(radius, [1.0, 0.0, 0.0])],
    };
    let clearance_at = |resolved: &ResolvedTransition, sample: u64, radius: f32| {
        let frame = resolved.track.sample_exact(sample).unwrap();
        let ball = frame.body("ball").unwrap();
        let collider = Collider::sphere(
            "c-ball",
            "ball",
            None,
            Vec3::from_array(ball.translation),
            Meter(radius),
        )
        .unwrap();
        crate::motion::contact::ground_query(&collider, Meter(0.0))
            .unwrap()
            .clearance
            .0
    };
    let ground = || Some(GroundDesc::new(Meter(0.0)));

    // Changed radius: 0.25 m in interval 0, 0.5 m in
    // interval 1 (both declare the same floor).
    let changed = resolve(&spec(vec![
        IntervalSpec::dynamic(physics_request(scene(ground(), 0.25), 0)),
        IntervalSpec::dynamic(physics_request(scene(ground(), 0.5), 30)),
    ]))
    .unwrap();
    let last = changed.track.sample_count() - 1;
    assert_eq!(
        changed.report.transitions[0].ground_clearance_m,
        Some(clearance_at(&changed, 0, 0.25)),
        "shared boundary sample is owned by the outgoing interval"
    );
    assert_eq!(
        changed.report.final_ground_clearance_m,
        Some(clearance_at(&changed, last, 0.5)),
        "final clearance uses the last interval's radius"
    );
    let expected_min = (0..=last)
        .map(|i| clearance_at(&changed, i, if i == 0 { 0.25 } else { 0.5 }))
        .fold(f32::INFINITY, f32::min);
    assert_eq!(changed.report.min_ground_clearance_m, Some(expected_min));
    // Reordered replay is pure reading: scrambled exact
    // reads return the same bodies, and the clearance
    // recomputed from a late read still matches the report.
    let final_first = changed.track.sample_exact(last).unwrap().bodies;
    let boundary_late = changed.track.sample_exact(0).unwrap().bodies;
    let final_again = changed.track.sample_exact(last).unwrap().bodies;
    assert_eq!(final_first, final_again);
    assert_eq!(boundary_late, changed.track.sample_exact(0).unwrap().bodies);
    assert_eq!(
        changed.report.final_ground_clearance_m,
        Some(clearance_at(&changed, last, 0.5))
    );

    // Missing ground later: interval 1 declares none, so
    // its stored samples contribute no clearance and the
    // final clearance is absent; only the boundary sample
    // (owned by interval 0, which declares the floor)
    // is measured.
    let missing = resolve(&spec(vec![
        IntervalSpec::dynamic(physics_request(scene(ground(), 0.25), 0)),
        IntervalSpec::dynamic(physics_request(scene(None, 0.25), 30)),
    ]))
    .unwrap();
    let boundary_clearance = clearance_at(&missing, 0, 0.25);
    assert_eq!(
        missing.report.transitions[0].ground_clearance_m,
        Some(boundary_clearance)
    );
    assert_eq!(
        missing.report.min_ground_clearance_m,
        Some(boundary_clearance)
    );
    assert_eq!(
        missing.report.final_ground_clearance_m, None,
        "final interval declares no ground"
    );
}

/// SAI-123 AC3: cumulative steps are checked-added while
/// validating, before any bake. Two intervals whose step
/// total overflows `u64` refuse with the typed limit
/// error in every build — never a debug panic or a
/// release wrap past the cap — and a benign multi-interval
/// total over `max_steps` refuses as well.
#[test]
fn cumulative_step_overflow_is_refused_before_simulating() {
    let root = root_at(0.0, 2.0, 0.0);
    let overflowing = spec(vec![
        IntervalSpec::kinematic(directed(chain_rig(), sweep_hold_clip(), u64::MAX - 1, root)),
        IntervalSpec::kinematic(directed(chain_rig(), sweep_hold_clip(), 2, root)),
    ]);
    let err = resolve(&overflowing).unwrap_err();
    assert_eq!(err.code, TRANSITION_LIMIT_EXCEEDED, "{err}");
    assert!(err.message.contains("overflow"), "{err}");

    let over_cap = spec(vec![
        IntervalSpec::kinematic(directed(chain_rig(), sweep_hold_clip(), 30, root)),
        IntervalSpec::kinematic(directed(chain_rig(), sweep_hold_clip(), 30, root)),
    ]);
    let limits = BakeLimits {
        max_steps: 50,
        ..BakeLimits::default()
    };
    let err = resolve_transition(&over_cap, &limits).unwrap_err();
    assert_eq!(err.code, TRANSITION_LIMIT_EXCEEDED, "{err}");
    assert!(err.message.contains("60"), "{err}");
}

/// SAI-123 AC3: the initial sample (`steps + 1`) and the
/// body-sample product are checked before allocation,
/// even when both caps are `u64::MAX`: a total of
/// `u64::MAX` steps cannot add its initial sample, and
/// `(u64::MAX / 2 + 1) * 3` cannot be represented. Both
/// refuse with the typed limit error and no track.
#[test]
fn initial_sample_and_sample_product_overflow_are_refused() {
    let root = root_at(0.0, 2.0, 0.0);
    let ceiling = BakeLimits {
        max_steps: u64::MAX,
        max_sample_values: u64::MAX,
        ..BakeLimits::default()
    };
    let initial = spec(vec![IntervalSpec::kinematic(directed(
        chain_rig(),
        sweep_hold_clip(),
        u64::MAX,
        root,
    ))]);
    let err = resolve_transition(&initial, &ceiling).unwrap_err();
    assert_eq!(err.code, TRANSITION_LIMIT_EXCEEDED, "{err}");
    assert!(err.message.contains("overflow"), "{err}");

    let three_bones = Rig {
        bones: vec![
            Bone::new("b0", "i-b0", None, meters(0.0, 0.0, 0.0)),
            Bone::new("b1", "i-b1", Some(BoneId::new("b0")), meters(1.0, 0.0, 0.0)),
            Bone::new("b2", "i-b2", Some(BoneId::new("b1")), meters(1.0, 0.0, 0.0)),
        ],
        joints: vec![
            Joint {
                id: JointId::new("j1"),
                parent_bone: BoneId::new("b0"),
                child_bone: BoneId::new("b1"),
                kind: JointKind::Revolute {
                    axis: [0.0, 0.0, 1.0],
                    min: Radian(-std::f32::consts::PI),
                    max: Radian(std::f32::consts::PI),
                },
            },
            Joint {
                id: JointId::new("j2"),
                parent_bone: BoneId::new("b1"),
                child_bone: BoneId::new("b2"),
                kind: JointKind::Revolute {
                    axis: [0.0, 0.0, 1.0],
                    min: Radian(-std::f32::consts::PI),
                    max: Radian(std::f32::consts::PI),
                },
            },
        ],
        attachments: Vec::new(),
    };
    let rest_clip = ClipDef::new(
        ClipId::new("rest3"),
        0.5,
        LoopMode::Once,
        RootMotionPolicy::External,
        vec![
            Keyframe::new(0.0, Pose::rest()),
            Keyframe::new(0.5, Pose::rest()),
        ],
    );
    let product = spec(vec![IntervalSpec::kinematic(directed(
        three_bones,
        rest_clip,
        u64::MAX / 2,
        root,
    ))]);
    let err = resolve_transition(&product, &ceiling).unwrap_err();
    assert_eq!(err.code, TRANSITION_LIMIT_EXCEEDED, "{err}");
    assert!(err.message.contains("overflow"), "{err}");
}

/// The stylized fall fixture (AC2): the figure loses
/// balance from a held lean, falls to the ground and
/// settles — limbs stay connected (joint error bounded
/// at 1e-3 m; measured ≈8.5e-6 m), ground contact occurs
/// (final clearance at contact, penetration sub-mm),
/// velocities decay to a bounded rest state, and the
/// boundary handoff is exact. Thresholds carry >10x
/// margin over the measured values on this platform;
/// cross-platform comparisons use the recorded physics
/// tolerance, never bit-identity.
#[cfg(feature = "rapier-backend")]
#[test]
fn stylized_fall_settles_with_contact_and_bounded_joints() {
    let spec = stylized_fall_spec("rev-test").unwrap();
    let resolved = resolve(&spec).unwrap();
    let track = &resolved.track;
    let report = &resolved.report;
    assert_eq!(track.sample_count(), 373);
    assert_eq!(
        track.header().body_ids,
        [
            "ground",
            "pelvis",
            "torso",
            "head",
            "thigh_l",
            "shin_l",
            "thigh_r",
            "shin_r",
            "upper_arm_l",
            "forearm_l",
            "upper_arm_r",
            "forearm_r"
        ]
    );
    track.validate().unwrap();
    assert_eq!(
        track.header().cross_platform_tolerance,
        PHYSICS_CROSS_PLATFORM_TOLERANCE
    );
    assert!(
        track.header().solver_version.contains("transition"),
        "{}",
        track.header().solver_version
    );

    let transition = &report.transitions[0];
    assert_eq!(transition.boundary_sample, 72);
    assert_eq!(transition.from_ownership, Ownership::Kinematic);
    assert_eq!(transition.to_ownership, Ownership::Dynamic);
    assert!(
        transition.pose_error_m <= DIRECTED_CROSS_PLATFORM_TOLERANCE,
        "pose error {}",
        transition.pose_error_m
    );
    assert_eq!(transition.velocity_error_mps, 0.0);
    assert_eq!(transition.transferred_max_linear_speed_mps, 0.0);
    assert!(transition.dropped.is_empty());
    assert!(
        transition.joint_error_m <= 1.0e-3,
        "boundary joint {}",
        transition.joint_error_m
    );
    assert_eq!(transition.ground_penetration_m, Some(0.0));

    // Connected limbs throughout, ground contact at the
    // end (clearance at contact, penetration < 1 cm).
    assert!(
        report.max_joint_error_m <= 1.0e-3,
        "max joint error {}",
        report.max_joint_error_m
    );
    let min_clearance = report
        .min_ground_clearance_m
        .expect("ground residuals recorded");
    assert!(min_clearance >= -0.01, "penetration bound {min_clearance}");
    let final_clearance = report
        .final_ground_clearance_m
        .expect("final clearance recorded");
    assert!(
        (-0.01..=0.01).contains(&final_clearance),
        "final contact clearance {final_clearance}"
    );

    // It fell: head and pelvis end far below their
    // boundary heights; it was airborne-fast mid-fall.
    let boundary = track.sample_exact(72).unwrap();
    let last = track.sample_exact(track.sample_count() - 1).unwrap();
    assert!(
        boundary.body("ground").is_some(),
        "ground synthesized under kinematic samples"
    );
    assert_eq!(
        boundary.body("ground").unwrap().translation,
        [0.0, -0.5, 0.0]
    );
    let pelvis_drop = boundary.body("pelvis").unwrap().translation[1]
        - last.body("pelvis").unwrap().translation[1];
    assert!(pelvis_drop > 0.5, "pelvis fell {pelvis_drop} m");
    assert!(
        last.body("head").unwrap().translation[1] < 0.6,
        "head ends low: {:?}",
        last.body("head").unwrap().translation
    );
    let mut peak_speed = 0.0f32;
    for i in 72..track.sample_count() {
        let frame = track.sample_exact(i).unwrap();
        for body in &frame.bodies {
            if body.body.as_str() == "ground" {
                continue;
            }
            peak_speed = peak_speed.max(Vec3::from_array(body.linear_velocity).length());
        }
    }
    assert!(peak_speed > 0.5, "mid-fall speed {peak_speed}");

    // It settled: final and late-window speeds bounded.
    assert!(
        report.final_max_linear_speed_mps <= 0.1,
        "final linear speed {}",
        report.final_max_linear_speed_mps
    );
    assert!(
        report.final_max_angular_speed_radps <= 0.2,
        "final angular speed {}",
        report.final_max_angular_speed_radps
    );
    let mut late_linear = 0.0f32;
    let mut late_angular = 0.0f32;
    for i in (track.sample_count() - 60)..track.sample_count() {
        let frame = track.sample_exact(i).unwrap();
        for body in &frame.bodies {
            if body.body.as_str() == "ground" {
                continue;
            }
            late_linear = late_linear.max(Vec3::from_array(body.linear_velocity).length());
            late_angular = late_angular.max(Vec3::from_array(body.angular_velocity).length());
        }
    }
    assert!(late_linear <= 0.1, "late linear {late_linear}");
    assert!(late_angular <= 0.2, "late angular {late_angular}");
    assert!(
        report.replay_max_translation_error_m <= PHYSICS_CROSS_PLATFORM_TOLERANCE,
        "replay {}",
        report.replay_max_translation_error_m
    );
    // Copied samples replay with no rotation mismatch: the
    // residual stays far below the declared rotation
    // tolerance (acos(dot) noise at identical quaternions
    // must not masquerade as rotation error).
    assert!(
        report.replay_max_rotation_error_rad <= spec.handoff.max_rotation_error_rad,
        "replay rotation {}",
        report.replay_max_rotation_error_rad
    );
}

/// Clock seam (SAI-101): an interval whose source starts
/// at a different world origin than the spec declares is
/// refused explicitly before any bake, naming the
/// interval — a stitched track has one world clock.
#[test]
fn world_origin_mismatch_fails_explicitly() {
    let request = DirectedBakeRequest::new("rev-test", chain_rig(), sweep_hold_clip(), DT, 60)
        .with_placement(root_at(0.0, 2.0, 0.0), 7);
    let spec = spec(vec![IntervalSpec::kinematic(request)]);
    let err = resolve(&spec).unwrap_err();
    assert_eq!(err.code, INVALID_TRANSITION, "{err}");
    assert!(err.message.contains("interval 0"), "{err}");
    assert!(err.message.contains("world origin 7"), "{err}");
}

/// Random-access replay (SAI-101, SAI-077/096
/// invariants): stored samples are pure readings —
/// querying them out of order, repeatedly, exactly or
/// through a reversed montage mapping returns identical
/// bodies every time, and every sample stores bodies in
/// header order.
#[test]
fn random_access_replay_is_order_independent() {
    let root = root_at(0.0, 2.0, 0.0);
    let spec = spec(vec![
        IntervalSpec::kinematic(directed(chain_rig(), sweep_hold_clip(), 60, root)),
        IntervalSpec::kinematic(directed(
            chain_rig(),
            constant_clip("hold40", 40.0),
            30,
            root,
        )),
    ]);
    let resolved = resolve(&spec).unwrap();
    let track = &resolved.track;
    assert_eq!(track.sample_count(), 91);
    // Position invariant: body order is header order in
    // every stored sample.
    for i in 0..track.sample_count() {
        let frame = track.sample_exact(i).unwrap();
        assert_eq!(
            frame.bodies.len(),
            track.header().body_ids.len(),
            "sample {i}"
        );
        for (body, id) in frame.bodies.iter().zip(&track.header().body_ids) {
            assert_eq!(body.body.as_str(), id.as_str(), "sample {i} body order");
        }
    }
    // Scrambled repeated exact reads are identical.
    let mut seen: Vec<(u64, Vec<crate::motion::bake::SampledBody>)> = Vec::new();
    for i in [40_u64, 0, 90, 7, 40, 90, 1, 89, 0] {
        let frame = track.sample_exact(i).unwrap();
        let first = seen
            .iter()
            .find(|(idx, _)| *idx == i)
            .map(|(_, bodies)| bodies.clone());
        match first {
            Some(first) => assert_eq!(frame.bodies, first, "sample {i} changed between reads"),
            None => seen.push((i, frame.bodies.clone())),
        }
    }
    // Mapped reads out of order match exact reads:
    // forward identity, then reverse (montage frame f
    // reads stored sample 90 - f).
    let forward = ShotTimeMapping {
        interpolation: FrameInterpolation::Linear,
        segments: vec![segment(0, 91, 1, 1, 0)],
    };
    let reverse = ShotTimeMapping {
        interpolation: FrameInterpolation::Linear,
        segments: vec![segment(0, 91, -1, 1, 90)],
    };
    for f in [90_u64, 0, 45, 90, 7, 0] {
        let mapped = track.sample_mapped(&forward, LocalFrame(f as u32)).unwrap();
        assert_eq!(
            mapped.bodies,
            track.sample_exact(f).unwrap().bodies,
            "forward {f}"
        );
        let mapped = track.sample_mapped(&reverse, LocalFrame(f as u32)).unwrap();
        assert_eq!(
            mapped.bodies,
            track.sample_exact(90 - f).unwrap().bodies,
            "reverse {f}"
        );
    }
}
