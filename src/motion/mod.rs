//! Articulation: typed rigs over the canonical scene (SAI-085).
//!
//! This tree adds the rig layer on top of SAI-070's hierarchical
//! transforms — it is not a second scene graph. A [`rig::Rig`]
//! names bones after existing assembly instances, joints after
//! the parent links those instances already declare, and
//! attachments as rigid bindings of further instances to a bone
//! frame. Forward kinematics is a pure function of the rig, an
//! explicit [`rig::Pose`] and an optional root placement: the
//! world clock stays an input the caller resolves into a pose
//! (SAI-075), never internal mutable playback state here, so
//! evaluating any frame in any order gives the same transforms.
//! Animation evolution, physics and rendering stay separate
//! (SAI-086..091); nothing here simulates or draws.

/// Typed rig and joint constraints (SAI-085): bones, fixed /
/// revolute / spherical joints (prismatic only for mechanism
/// fixtures), swing/twist limits, rigid attachments and
/// deterministic forward kinematics over SAI-070 affines.
pub mod rig;

/// Bounded analytic inverse kinematics and contact targets
/// (SAI-086): two-bone (planar revolute+revolute and
/// spherical+revolute) solving over SAI-085 rigs, with
/// explicit bend planes, joint/swing/twist limits and
/// FK-measured residual diagnostics — unreachable, singular
/// and conflicting targets are reported, never silently
/// stretched or claimed.
pub mod ik;

/// Revision-bound motion bake and replay (SAI-089):
/// physics as a compiler. Resolves motion once — Rapier
/// simulation (SAI-088 seam) or directed clip evaluation
/// (SAI-075 + SAI-085 FK) — into an immutable bounded
/// [`bake::MotionTrack`] stamped with source revision,
/// rig/collider digest, solver/generator version,
/// settings, units and sample clock, then replays it by
/// pure reading (SAI-076 frozen/slow/reverse/reordered
/// sampling over stored samples, never re-simulated).
/// Reuse is by input digest: camera-only edits hit,
/// physical changes miss and re-bake.
pub mod bake;
/// Deterministic poses and procedural action clips (SAI-075):
/// timed keyframe tracks over rig [`rig::Pose`]s, sampled as a
/// pure function of world time (no playback state), with
/// explicit interpolation curves, looping/boundary rules and
/// root-motion ownership; the standard idle/walk/run/turn/
/// look/crouch/evade presets as catalog data under
/// `standard/actions/`.
pub mod clip;
/// Geometric queries and physical proxies (SAI-087):
/// box/capsule/sphere colliders derived from SAI-069
/// descriptors placed by SAI-070 affines, with signed
/// distance, penetration depth/normal and ground-contact
/// queries for IK targets, future physics and continuity
/// checks. Deterministic, budget-bounded through SAI-048,
/// and optionally cross-checked through Parry behind the
/// `parry-backend` feature (off by default).
pub mod contact;
/// One evade-impact-settled-fall recipe (SAI-169): brief
/// SDK intent to typed descriptor, authored clip over the
/// existing humanoid rig, SAI-090 transfer at the impact
/// (directed fallback explicitly labelled when Rapier is
/// absent), declared tolerances evaluated as five guide
/// constraints over SAI-168 contact intervals, one film
/// root with the 144/96 hold clock and SAI-149 orbit,
/// rigid replay verification and pure-reading hand anchors
/// with explicit planar absence.
pub mod evade_fall;
/// Optional bounded Rapier simulation (SAI-088): fixed-step
/// rigid bodies, multibody/impulse joints and ground contact
/// built from SAI-085 rigs and SAI-087 colliders, publishing
/// resolved states outside the renderer. Off by default
/// behind `rapier-backend`; the modality choice (multibody
/// vs impulse) and the measured determinism scope are
/// declared in the module docs.
pub mod physics;
/// Explicit kinematic/dynamic ownership transitions
/// (SAI-090): declared ownership per interval and body,
/// exactly-once pose/velocity handoff at boundaries
/// (impossible transfers and undeclared drops fail with
/// structured errors), resolved once through the SAI-089
/// bake seam into one stitched track with a residual
/// report (pose/joint/ground-contact/replay), plus the
/// original stylized loss-of-balance-and-fall fixture.
/// Dynamic intervals need `rapier-backend`; kinematic-only
/// specs resolve in every build.
pub mod transition;
