//! Revision-bound motion bake and replay (SAI-089):
//! physics as a compiler.
//!
//! A motion track is resolved **once** — by stepping the
//! SAI-088 Rapier world ([`bake_physics`]) or by evaluating a
//! SAI-075 directed clip through SAI-085 forward kinematics
//! ([`bake_directed`]) — and published as an immutable,
//! bounded [`MotionTrack`]: the resolved translation and
//! rotation (plus velocities for physics tracks) of every
//! body at every declared sample, stamped with its source
//! revision, rig/collider digest, solver/generator version,
//! settings, units and sample clock. Replay is pure reading:
//! [`MotionTrack::sample_mapped`] applies the SAI-076 shot
//! time mapping (normal, slow, freeze, reverse, repeat) to
//! the stored samples and interpolates translation linearly
//! and orientation by quaternion slerp. No replay entry point
//! takes a physics world — the type signature is the proof
//! that re-simulation cannot happen: reverse reading
//! addresses stored samples in descending order, never
//! re-integrates them. Baking a fall once therefore serves
//! any number of camera alternatives at zero extra
//! simulation cost.
//!
//! ## Identity: what invalidates a track (SAI-047 discipline)
//!
//! Two digests, both Blake3 over domain-separated canonical
//! bytes ([`crate::planner::hash_document_revision`], the
//! SAI-047/071 recipe — not public API, reused in-crate):
//!
//! - The **input digest** is the reuse key. It covers exactly
//!   the physical inputs: generator version, the
//!   rig/collider/initial-state digest of the descriptors
//!   (rigs, poses, root placements, colliders, properties,
//!   ground, insertion order — [`rig_collider_digest`]),
//!   the physics settings or the directed clip fingerprint
//!   plus rig and root placement, and the sample clock
//!   (dt, step count, world origin). A camera is never an
//!   input to a bake, so a camera-only edit cannot rotate
//!   the input digest: the same physical inputs hit the
//!   same track ([`MotionTrackStore::get_by_input`]). Any
//!   physical change — gravity, dt, solver iterations,
//!   joint modality, an initial pose, a collider — rotates
//!   it. The full film/document revision is recorded in the
//!   header as provenance (`source_revision`) and is
//!   deliberately **excluded** from the input digest (it
//!   names cameras too), while the content seal covers the
//!   whole header, so changing only `source_revision`
//!   rotates the content digest and the serialized length
//!   but never the input digest or the store key: a
//!   re-bake under a new source revision still hits the
//!   stored track, which keeps its original revision and
//!   seal. Callers that need a finer physical revision
//!   must change the physical inputs themselves (which
//!   rotate the input digest); `source_revision` alone
//!   never invalidates reuse.
//! - The **content digest** covers the header (minus
//!   itself) and every sample. Loading or validating a
//!   track recomputes it: a tampered, truncated or
//!   reordered sample set is [`CORRUPT_TRACK`], never a
//!   silent near-miss. Reuse against an expected input
//!   digest is [`STALE_TRACK`] on mismatch; a version this
//!   build cannot read is [`INCOMPATIBLE_TRACK`]. Exactly
//!   one implementation seals a track —
//!   `MotionTrack::sealed`, owned by this module — and
//!   every production construction path goes through it:
//!   both bakes here and the transition stitcher, which
//!   delivers its header shell and samples to it instead
//!   of keeping a second copy of the recipe (SAI-103).
//!
//! Semantic validity is explicit, not inherited from the
//! seal (SAI-097): the digest proves integrity only. A
//! correctly sealed track whose `steps_taken` disagrees
//! with its stored samples, whose body ids repeat, or
//! whose rotation quaternions are not unit within
//! [`QUATERNION_NORM_TOLERANCE`] is rejected as
//! [`INVALID_TRACK`] — checked after the seal, so the
//! same alteration left unsealed still reports
//! [`CORRUPT_TRACK`] (integrity) and a shape over the
//! consumer's caps reports [`BAKE_LIMIT_EXCEEDED`]
//! (resources): callers can tell the three failure
//! classes apart by code alone.
//!
//! ## Determinism class: recorded, never assumed
//!
//! SAI-088 measured its determinism scope and carried the
//! cross-platform risk here: with `enhanced-determinism`
//! and stepping single-threaded, repeating a build yields
//! bit-identical snapshots **on the measured platform**,
//! while f32 rounding, FMA contraction and libm
//! availability can diverge across targets/CPUs. Every
//! track therefore records its
//! [`DeterminismClass::SamePlatformBitIdentical`] class and
//! a `cross_platform_tolerance` in meters: cross-platform
//! replay comparisons are made within that tolerance,
//! never bit-wise. The class is a statement about the
//! stored samples (they are read back exactly on any
//! platform); it is not a promise that re-baking elsewhere
//! reproduces them bit-for-bit.
//!
//! ## Bounds, cancellation, publication
//!
//! Baking is bounded before anything is simulated:
//! [`BakeLimits`] caps steps, bodies, stored body-samples
//! and (on load) serialized bytes, on top of the SAI-088
//! structural caps in [`PhysicsConfig`]. Memory grows
//! linearly with samples × bodies, bounded by
//! `max_sample_values`; streaming is not provided.
//! Exceeding a cap is [`BAKE_LIMIT_EXCEEDED`] before any
//! step is taken. One resource policy binds every path
//! (SAI-097): generation checks the caps pre-simulation;
//! [`MotionTrack::from_bytes`], [`MotionTrack::load`],
//! [`MotionTrack::publish_with_limits`] and
//! [`MotionTrackStore::insert_with_limits`] check the
//! same consumer-supplied caps (bytes, steps, bodies,
//! stored body-samples, saturating arithmetic throughout)
//! at ingress and publication; `load` reads through a
//! capped reader on a single handle, so its memory is
//! bounded by construction whatever the file does.
//! Since SAI-103 the ordinary publication and store
//! entry points ([`MotionTrack::publish`],
//! [`MotionTrackStore::insert`]) apply
//! [`BakeLimits::default`] — the same defaults ingress
//! uses — so no public route is accidentally unlimited:
//! a track over the default shape or byte caps is
//! refused with [`BAKE_LIMIT_EXCEEDED`] and nothing is
//! written or stored, exactly as a consumer loading it
//! under the defaults would refuse it. Callers needing
//! a different policy use the `*_with_limits` forms
//! explicitly. Since SAI-116 the store entry points
//! count the incoming track's serialized bytes once,
//! through a writer bounded at `max_track_bytes` over a
//! discard sink (no second full buffer), and refuse
//! over-budget tracks before the hit test, the
//! resident-budget test and any eviction — on a hit
//! exactly as on a miss — while `publish` enforces the
//! same budget streaming into its temporary and
//! `load` / `from_bytes` compare the buffered document
//! length: one budget on every path, admitted at
//! exactly `max_track_bytes` and refused one byte
//! below it. The store's resident-byte budget (SAI-100)
//! stays a second, independent bound applied afterwards.
//! Since SAI-109 [`MotionTrack`]'s fields are private and
//! its only constructors are the
//! validating `sealed` and the `from_bytes` / `load`
//! frontier, every in-memory track is valid by
//! construction: publication and store insertion apply
//! only the consumer's caps and do not re-run the full
//! seal/semantic validation (the digest itself streams
//! through the hasher, never materializing the
//! document), while untrusted bytes still validate
//! fully at ingress.
//! The `*_with_context` bakes charge one
//! SAI-048 unit per body/joint built (inside SAI-088) and
//! one per step/sample taken, so cancellation or budget
//! exhaustion aborts with the operation code and returns
//! no track — a cancelled bake publishes nothing, in
//! memory or on disk. File publication reuses SAI-049
//! ([`crate::publish::publish_new`]): the JSON track is
//! streamed to a synced temporary through a counting
//! writer capped at `max_track_bytes` (SAI-104) and
//! hard-linked into place, so the destination appears
//! complete or not at all and an over-budget track aborts
//! the write at the budget — having materialized at most
//! the budget, in memory or on disk — with no destination
//! and no temporary left behind; a second publication to
//! the same path is [`TRACK_ALREADY_EXISTS`]. The declared file form is one
//! JSON document per track (suggested name
//! `<input-digest>.json` under a caller-chosen
//! motion-tracks directory); no catalog directory is
//! imposed by this module.
//!
//! The in-memory store is a cache over those published
//! tracks and is bounded in both dimensions (SAI-100):
//! [`MotionTrackStore`] retains at most a count of
//! tracks and at most a sum of per-entry resident
//! charges (see [`MotionTrackStore::resident_charge`]:
//! the larger of the lean structural estimate
//! [`MotionTrack::estimated_resident_bytes`] and the
//! serialized document size, plus map/queue bookkeeping,
//! all saturating arithmetic). Admission that would
//! breach either bound evicts oldest-inserted tracks
//! (FIFO in insertion order, never refreshed by a hit —
//! `get_by_input` takes `&self`) until it fits; a track
//! whose charge alone exceeds the byte budget is
//! refused whole with
//! [`TRACK_STORE_BYTE_BUDGET_EXCEEDED`], evicting
//! nothing. Eviction and refusal touch only the cache:
//! published on-disk tracks are untouched (publication
//! already happened), so a track evicted from the store
//! still loads from its destination. The input-digest
//! keying is unchanged — a hit still returns the
//! identical stored track, camera-only edits included.
//!
//! ## Feature honesty and the SAI-090 seam
//!
//! Physics baking needs the `rapier-backend` feature:
//! without it, [`bake_physics`] returns the SAI-088
//! [`BACKEND_DISABLED`](crate::motion::physics::BACKEND_DISABLED)
//! code explicitly, never a silent fallback. Directed
//! baking is clip evaluation plus FK — pure functions that
//! need no Rapier — and works in every build, which the
//! tests exercise in both configurations. Both sources
//! produce the same [`MotionTrack`] shape (directed tracks
//! store zero velocities): the directed-to-dynamic
//! transition of SAI-090 can therefore consume a baked
//! directed track and a baked physics track uniformly,
//! and blend between stored samples without either source
//! being re-evaluated. This module consumes only the
//! SAI-088 build/step/snapshot seam; no physics internals
//! are touched. Units throughout: meters, radians,
//! seconds, right-handed Y-up, quaternions `[x, y, z, w]`.

use crate::film::{Interpolation as FrameInterpolation, LocalFrame, ShotTimeMapping};
use crate::modules::transforms::Affine3;
use crate::motion::clip::ClipDef;
use crate::motion::physics::{
    JointModality, MotionKind, PhysicsConfig, PhysicsSceneDesc, PhysicsWorld,
};
use crate::motion::rig::Rig;
use crate::operation::{OperationContext, OperationError};
use glam::{Mat3, Quat, Vec3};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::error::Error;
use std::fmt;
use std::io::{Read, Write};
use std::path::Path;

#[cfg(test)]
mod tests;

/// The bake request is invalid: a non-finite or out-of-range
/// clock, an empty source revision, a clip that does not
/// validate against its rig, or limits that admit nothing.
pub const INVALID_BAKE: &str = "invalid_bake";
/// A structural bake cap — steps, bodies, stored
/// body-samples, or loaded bytes — would be exceeded.
/// Nothing is truncated and no step is
/// taken to discover it. (The in-memory store's count
/// bound with capacity zero also uses this code; its
/// byte bound does not — see
/// [`TRACK_STORE_BYTE_BUDGET_EXCEEDED`].)
pub const BAKE_LIMIT_EXCEEDED: &str = "bake_limit_exceeded";
/// One track's charged resident cost alone exceeds the
/// [`MotionTrackStore`] byte budget (SAI-100): the track
/// passed the consumer's [`BakeLimits`] ingress caps but
/// cannot ever fit this store, so it is refused whole
/// with the store left unchanged (no eviction is
/// attempted for a track that would not fit even an
/// empty store). Distinct from
/// [`BAKE_LIMIT_EXCEEDED`] (the track itself is over the
/// ingress caps) and from [`INVALID_TRACK`] /
/// [`CORRUPT_TRACK`] (the track is defective).
pub const TRACK_STORE_BYTE_BUDGET_EXCEEDED: &str = "track_store_byte_budget_exceeded";
/// The track's input digest is not the expected one: the
/// physical inputs changed since the track was baked, so
/// reusing it would replay a different action.
pub const STALE_TRACK: &str = "stale_track";
/// The stored bytes do not recompute to the published
/// content digest, or the sample set is truncated or
/// malformed: the track is rejected whole.
pub const CORRUPT_TRACK: &str = "corrupt_track";
/// The track version (or units) is one this build does not
/// read. Distinct from corruption: the bytes are intact,
/// the contract is not.
pub const INCOMPATIBLE_TRACK: &str = "incompatible_track";
/// A replay address outside the stored samples: a time
/// before the first or after the last sample, or a mapped
/// world frame the track does not hold. Never clamped,
/// never extrapolated (the SAI-076 range semantics).
pub const SAMPLE_OUT_OF_RANGE: &str = "sample_out_of_range";
/// A track already occupies the publication destination.
/// The existing track stays intact (SAI-049 semantics).
pub const TRACK_ALREADY_EXISTS: &str = "track_already_exists";
/// The track is semantically invalid although its bytes
/// may be intact and correctly sealed: duplicate body
/// ids, a non-unit rotation quaternion, or a
/// `steps_taken` that disagrees with the stored samples
/// (SAI-097). Distinct from [`CORRUPT_TRACK`] (integrity:
/// the seal does not recompute, the document is truncated
/// or malformed) and from [`BAKE_LIMIT_EXCEEDED`] (the
/// consumer's resource caps): a resealed-but-nonsensical
/// track is INVALID_TRACK, an altered-after-publication
/// track is CORRUPT_TRACK even when the alteration also
/// breaks semantics, because the seal is checked first.
pub const INVALID_TRACK: &str = "invalid_track";

/// Track document version; only this version is read.
pub const TRACK_VERSION: u32 = 1;
/// Bake generator version: bumped when the resolution
/// semantics change (what a step or a directed sample
/// means), rotating every input digest. A refactor that
/// preserves semantics does not bump it (SAI-047 policy).
pub const GENERATOR_VERSION: u32 = 1;
/// Solver stamp of physics tracks (the pinned Rapier).
pub const PHYSICS_SOLVER_VERSION: &str = "rapier3d-0.36.1";
/// Solver stamp of directed tracks (clip + FK evaluation;
/// no solver runs).
pub const DIRECTED_SOLVER_VERSION: &str = "saiakera-clip-fk-v1";
/// Declared units of every stored number.
pub const TRACK_UNITS: &str =
    "meter/radian/second; right-handed Y-up; quaternion [x, y, z, w] Hamilton";
/// Default cap on simulated steps (and therefore samples
/// minus one) of one bake: 60 s at 60 Hz.
pub const DEFAULT_MAX_BAKE_STEPS: u64 = 3_600;
/// Default cap on bodies stored per sample (the SAI-088
/// default world cap).
pub const DEFAULT_MAX_BAKE_BODIES: u32 = 256;
/// Default cap on stored body-samples (samples × bodies):
/// the linear memory bound of one track.
pub const DEFAULT_MAX_SAMPLE_VALUES: u64 = 1_000_000;
/// Default cap on the serialized size of one track read
/// from bytes, in bytes (32 MiB).
pub const DEFAULT_MAX_TRACK_BYTES: usize = 32 * 1024 * 1024;
/// Default capacity of an in-memory [`MotionTrackStore`],
/// in tracks (SAI-100: one of two simultaneous bounds —
/// see [`DEFAULT_MAX_STORE_RESIDENT_BYTES`]).
pub const DEFAULT_MAX_TRACKS: usize = 64;
/// Default resident-byte budget of an in-memory
/// [`MotionTrackStore`] (SAI-100): the sum of entry
/// charges (see [`MotionTrackStore::resident_charge`])
/// retained in the store never exceeds this. Set to
/// twice [`DEFAULT_MAX_TRACK_BYTES`] — the budget admits
/// two maximal serialized track documents (or one, with
/// headroom), and bounds retained charge at 1/32 of the
/// pre-SAI-100 count-only theoretical worst case
/// (64 tracks × 32 MiB serialized = 2 GiB), while
/// realistic tracks (tens of KiB charged; SAI-089/090/094
/// fixtures are 61–91 samples × 2–3 bodies) fill the
/// count bound long before this byte bound.
pub const DEFAULT_MAX_STORE_RESIDENT_BYTES: usize = 2 * DEFAULT_MAX_TRACK_BYTES;
/// Cross-platform comparison tolerance recorded on physics
/// tracks, in meters (SAI-088's carried risk: bit-identity
/// is same-platform only).
pub const PHYSICS_CROSS_PLATFORM_TOLERANCE: f32 = 1.0e-3;
/// Cross-platform comparison tolerance recorded on
/// directed tracks, in meters (pure f32 clip/FK math;
/// transcendentals in slerp can still diverge by ulps).
pub const DIRECTED_CROSS_PLATFORM_TOLERANCE: f32 = 1.0e-4;
/// Tolerance on the stored rotation quaternion norm:
/// `|rotation| − 1` must not exceed this (SAI-097).
/// The magnitude follows the existing replay tolerance
/// discipline (`PHYSICS_CROSS_PLATFORM_TOLERANCE` /
/// `ik::ORIENTATION_TOLERANCE`, both 1e-3): legitimate
/// producers land far inside it (Rapier-normalized
/// quaternions and matrix-derived quaternions are unit
/// to f32 rounding, ~1e-6), so the bound admits honest
/// rounding while rejecting scaled, zero or otherwise
/// non-rotation quaternions outright.
pub const QUATERNION_NORM_TOLERANCE: f32 = 1.0e-3;

/// Bake error with stable code, message and datum path —
/// the same shape as `rig::RigError`,
/// `contact::ContactError`, `physics::PhysicsError` and
/// `clip::ClipError`, serialized as
/// `{"error": {"code", "message", "path"}}`.
#[derive(Debug, Clone)]
pub struct BakeError {
    /// Stable code, readable without interpreting human text.
    pub code: &'static str,
    /// Explanation for the person reading the error.
    pub message: String,
    /// Path of the failing datum, like `steps` or
    /// `samples[12]`.
    pub path: Option<String>,
}
impl BakeError {
    /// Error at `path` (like `steps`).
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
impl fmt::Display for BakeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.path {
            Some(p) => write!(f, "{}: {} ({})", self.code, self.message, p),
            None => write!(f, "{}: {}", self.code, self.message),
        }
    }
}
impl Error for BakeError {}
impl Serialize for BakeError {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        #[derive(Serialize)]
        struct Detail<'a> {
            code: &'a str,
            message: &'a str,
            path: Option<&'a str>,
        }
        #[derive(Serialize)]
        struct Body<'a> {
            error: Detail<'a>,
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
impl From<OperationError> for BakeError {
    /// SAI-048 aborts keep their stable code so callers see
    /// one code set across the resolver, rig, contact,
    /// physics, clip and bake.
    fn from(err: OperationError) -> Self {
        Self::new(err.code, err.message)
    }
}
impl From<crate::motion::physics::PhysicsError> for BakeError {
    /// Defects found by SAI-088 (including
    /// `backend_disabled` in feature-off builds) keep their
    /// code, message and path: the bake consumes the
    /// physics seam, it does not re-judge it.
    fn from(err: crate::motion::physics::PhysicsError) -> Self {
        match err.path {
            Some(path) => Self::at(err.code, err.message, path),
            None => Self::new(err.code, err.message),
        }
    }
}
impl From<crate::motion::clip::ClipError> for BakeError {
    /// Clip defects keep their SAI-075 code, message and path.
    fn from(err: crate::motion::clip::ClipError) -> Self {
        match err.path {
            Some(path) => Self::at(err.code, err.message, path),
            None => Self::new(err.code, err.message),
        }
    }
}
impl From<crate::motion::rig::RigError> for BakeError {
    /// Rig defects keep their SAI-085 code, message and path.
    fn from(err: crate::motion::rig::RigError) -> Self {
        match err.path {
            Some(path) => Self::at(err.code, err.message, path),
            None => Self::new(err.code, err.message),
        }
    }
}

/// What a stored track guarantees about reproduction,
/// recorded in the header so no consumer has to assume it
/// (see the module docs on the SAI-088 determinism scope).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeterminismClass {
    /// Repeating the same bake on the same platform and
    /// build yields bit-identical samples (measured for
    /// the physics backend in SAI-088; clip/FK evaluation
    /// is a pure function by construction in SAI-075).
    /// Cross-platform, compare within the recorded
    /// tolerance, never bit-wise.
    SamePlatformBitIdentical,
}

/// How a track was resolved. Both kinds publish the same
/// [`MotionTrack`] shape.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TrackSourceKind {
    /// Fixed-step Rapier simulation (SAI-088 seam).
    Physics,
    /// Directed clip evaluation through rig FK (SAI-075 +
    /// SAI-085); velocities stored as zero.
    Directed,
}

/// Serializable mirror of the SAI-088 settings a physics
/// track was baked under. [`PhysicsConfig`] itself is
/// serialize-only upstream (not modified by this task), so
/// the track carries this document form; `modality` is the
/// snake-case joint modality name.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TrackPhysicsSettings {
    /// Fixed timestep, seconds (exact string float).
    #[serde(with = "exact_f32")]
    pub dt_secs: f32,
    /// Gravity, m/s² world space (exact string floats).
    #[serde(with = "exact_f32x3")]
    pub gravity: [f32; 3],
    /// Solver iterations per step.
    pub solver_iterations: u32,
    /// Joint modality name (`multibody` / `impulse`).
    pub modality: String,
    /// Structural caps the bake ran under.
    pub max_bodies: u32,
    /// Structural caps the bake ran under.
    pub max_joints: u32,
    /// Structural caps the bake ran under.
    pub max_colliders_per_body: u32,
    /// Structural caps the bake ran under.
    pub max_steps: u64,
}

/// Exact float (de)serialization for the track document.
///
/// `serde_json` parses numbers through `f64`, so a stored
/// `f32` can come back one ulp off (double rounding) —
/// enough to break the content seal on an honest
/// round-trip. Track floats therefore travel as decimal
/// strings: `Display` emits the shortest representation
/// that rounds to the value and `str::parse` is correctly
/// rounded, so write→read is the identity on every float.
/// The seal then covers exactly the values a loader gets.
mod exact_f32 {
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(value: &f32, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&value.to_string())
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<f32, D::Error> {
        let text = String::deserialize(deserializer)?;
        text.parse::<f32>()
            .map_err(|_| serde::de::Error::custom("invalid f32 value in track document"))
    }
}

/// Exact `f64` counterpart of [`exact_f32`].
mod exact_f64 {
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(value: &f64, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&value.to_string())
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<f64, D::Error> {
        let text = String::deserialize(deserializer)?;
        text.parse::<f64>()
            .map_err(|_| serde::de::Error::custom("invalid f64 value in track document"))
    }
}

/// Exact `[f32; 3]` (see [`exact_f32`]).
mod exact_f32x3 {
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    pub fn serialize<S: Serializer>(value: &[f32; 3], serializer: S) -> Result<S::Ok, S::Error> {
        let parts: Vec<String> = value.iter().map(|v| v.to_string()).collect();
        parts.serialize(serializer)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<[f32; 3], D::Error> {
        let parts = Vec::<String>::deserialize(deserializer)?;
        if parts.len() != 3 {
            return Err(serde::de::Error::custom(
                "expected exactly 3 components in track document",
            ));
        }
        let mut out = [0.0f32; 3];
        for (dst, text) in out.iter_mut().zip(parts.iter()) {
            *dst = text
                .parse::<f32>()
                .map_err(|_| serde::de::Error::custom("invalid f32 component in track document"))?;
        }
        Ok(out)
    }
}

/// Exact `[f32; 4]` (see [`exact_f32`]).
mod exact_f32x4 {
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    pub fn serialize<S: Serializer>(value: &[f32; 4], serializer: S) -> Result<S::Ok, S::Error> {
        let parts: Vec<String> = value.iter().map(|v| v.to_string()).collect();
        parts.serialize(serializer)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<[f32; 4], D::Error> {
        let parts = Vec::<String>::deserialize(deserializer)?;
        if parts.len() != 4 {
            return Err(serde::de::Error::custom(
                "expected exactly 4 components in track document",
            ));
        }
        let mut out = [0.0f32; 4];
        for (dst, text) in out.iter_mut().zip(parts.iter()) {
            *dst = text
                .parse::<f32>()
                .map_err(|_| serde::de::Error::custom("invalid f32 component in track document"))?;
        }
        Ok(out)
    }
}

fn settings_of(config: &PhysicsConfig) -> TrackPhysicsSettings {
    TrackPhysicsSettings {
        dt_secs: config.dt_secs,
        gravity: config.gravity,
        solver_iterations: config.solver_iterations,
        modality: match config.modality {
            JointModality::Multibody => "multibody".to_string(),
            JointModality::Impulse => "impulse".to_string(),
        },
        max_bodies: config.max_bodies,
        max_joints: config.max_joints,
        max_colliders_per_body: config.max_colliders_per_body,
        max_steps: config.max_steps,
    }
}

/// Structural caps of one bake and of track loading.
/// Validated before anything is simulated or read;
/// exceeding a cap is [`BAKE_LIMIT_EXCEEDED`], never a
/// truncation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BakeLimits {
    /// Most steps one bake may take (samples = steps + 1,
    /// the initial sample included).
    pub max_steps: u64,
    /// Most bodies stored per sample.
    pub max_bodies: u32,
    /// Most stored body-samples: `(steps + 1) × bodies`.
    /// This is the linear memory bound of one track.
    pub max_sample_values: u64,
    /// Most serialized bytes accepted by
    /// [`MotionTrack::from_bytes`] / [`MotionTrack::load`],
    /// enforced streaming by
    /// [`MotionTrack::publish_with_limits`] and by one
    /// bounded count on
    /// [`MotionTrackStore::insert_with_limits`] (SAI-116).
    pub max_track_bytes: usize,
}

impl Default for BakeLimits {
    fn default() -> Self {
        Self {
            max_steps: DEFAULT_MAX_BAKE_STEPS,
            max_bodies: DEFAULT_MAX_BAKE_BODIES,
            max_sample_values: DEFAULT_MAX_SAMPLE_VALUES,
            max_track_bytes: DEFAULT_MAX_TRACK_BYTES,
        }
    }
}

impl BakeLimits {
    /// Validates that every cap admits at least one sample
    /// of one body.
    pub fn validate(&self) -> Result<(), BakeError> {
        for (field, value) in [
            ("max_steps", self.max_steps),
            ("max_bodies", u64::from(self.max_bodies)),
            ("max_sample_values", self.max_sample_values),
        ] {
            if value == 0 {
                return Err(BakeError::at(
                    INVALID_BAKE,
                    format!("{field} must be at least 1"),
                    format!("limits.{field}"),
                ));
            }
        }
        if self.max_track_bytes == 0 {
            return Err(BakeError::at(
                INVALID_BAKE,
                "max_track_bytes must be at least 1",
                "limits.max_track_bytes",
            ));
        }
        Ok(())
    }

    /// Pre-simulation bound check shared by both bake
    /// kinds: `steps` against the step cap, `bodies`
    /// against the body cap, and their product (initial
    /// sample included) against the value cap.
    fn check_shape(&self, steps: u64, bodies: u64, path: &str) -> Result<(), BakeError> {
        if steps > self.max_steps {
            return Err(BakeError::at(
                BAKE_LIMIT_EXCEEDED,
                format!(
                    "the {path} needs {steps} steps and max_steps is {}",
                    self.max_steps
                ),
                format!("{path}.steps"),
            ));
        }
        if bodies > u64::from(self.max_bodies) {
            return Err(BakeError::at(
                BAKE_LIMIT_EXCEEDED,
                format!(
                    "the {path} stores {bodies} bodies per sample and max_bodies is {}",
                    self.max_bodies
                ),
                format!("{path}.bodies"),
            ));
        }
        // Saturating throughout (SAI-097): a hostile header
        // declaring u64::MAX steps must saturate into a
        // limit refusal, never wrap into a small product.
        let values = steps.saturating_add(1).saturating_mul(bodies);
        if values > self.max_sample_values {
            return Err(BakeError::at(
                BAKE_LIMIT_EXCEEDED,
                format!(
                    "the {path} would store {values} body-samples and max_sample_values is {}",
                    self.max_sample_values
                ),
                format!("{path}.steps"),
            ));
        }
        Ok(())
    }

    /// The one resource policy applied at every track
    /// ingress and publication (SAI-097): the step, body
    /// and stored-body-sample caps of the consumer's
    /// limits, checked against the largest shape the
    /// track declares or stores (header declarations and
    /// actual sample vectors alike, so a header that
    /// understates its shape cannot slip under the caps;
    /// any residual disagreement between declaration and
    /// storage is then named by [`MotionTrack::validate`]).
    fn check_track_shape(&self, track: &MotionTrack) -> Result<(), BakeError> {
        let steps = track
            .header
            .steps_taken
            .max(track.header.sample_count.saturating_sub(1))
            .max(track.samples.len().saturating_sub(1) as u64);
        let mut bodies = track.header.body_ids.len() as u64;
        for sample in &track.samples {
            bodies = bodies.max(sample.bodies.len() as u64);
        }
        self.check_shape(steps, bodies, "track")
    }

    /// Serialized-byte cap of the one resource policy
    /// (SAI-116): counts the track's canonical JSON length
    /// through a [`BoundedWriter`] capped at
    /// `max_track_bytes` over a discard sink — one
    /// formatting pass, no document-sized buffer, aborting
    /// at the budget — and returns the exact length when
    /// the track fits (`length <= max_track_bytes`), so
    /// store insertion reuses it for the resident charge
    /// instead of serializing a second time. Over-budget
    /// is [`BAKE_LIMIT_EXCEEDED`], the same code ingress
    /// reports; the resident-byte store budget is a
    /// separate bound with its own code (SAI-100).
    fn check_track_bytes(&self, track: &MotionTrack) -> Result<usize, BakeError> {
        let (written, exceeded) = track.serialized_len_bounded(self.max_track_bytes);
        if exceeded {
            return Err(BakeError::at(
                BAKE_LIMIT_EXCEEDED,
                format!(
                    "the serialized track exceeds max_track_bytes of {} bytes \
                     (byte counting aborted at the budget; nothing was stored)",
                    self.max_track_bytes
                ),
                "track.bytes",
            ));
        }
        Ok(written)
    }
}

/// The stamp every published track carries. `input_digest`
/// is the reuse key (physical inputs only);
/// `content_digest` seals header-plus-samples;
/// `source_revision` is provenance: excluded from
/// `input_digest`, included in the content seal (see the
/// module docs).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TrackHeader {
    /// Track document version ([`TRACK_VERSION`]).
    pub version: u32,
    /// Bake generator version ([`GENERATOR_VERSION`]).
    pub generator_version: u32,
    /// Solver/evaluator stamp ([`PHYSICS_SOLVER_VERSION`]
    /// or [`DIRECTED_SOLVER_VERSION`]).
    pub solver_version: String,
    /// How the samples were resolved.
    pub source_kind: TrackSourceKind,
    /// Caller-supplied source revision (provenance; a
    /// full film revision names cameras too, which is why
    /// it is excluded from the input digest).
    pub source_revision: String,
    /// Digest of the rig/collider/initial-state inputs
    /// ([`rig_collider_digest`] for physics descriptors;
    /// for directed bakes, the digest of rig + clip
    /// fingerprint + root placement).
    pub rig_collider_digest: String,
    /// Reuse key over the physical inputs (see module docs).
    pub input_digest: String,
    /// Seal over this header (minus itself) and all samples.
    pub content_digest: String,
    /// Recorded determinism guarantee.
    pub determinism_class: DeterminismClass,
    /// Cross-platform comparison tolerance, meters.
    /// Re-baking elsewhere is compared within this, never
    /// bit-wise; reading the stored samples is exact.
    #[serde(with = "exact_f32")]
    pub cross_platform_tolerance: f32,
    /// Declared units ([`TRACK_UNITS`]).
    pub units: String,
    /// Sample clock: fixed timestep, seconds. Sample `i`
    /// sits at track time `i × dt_secs`.
    #[serde(with = "exact_f32")]
    pub dt_secs: f32,
    /// World frame of the first sample: stored samples
    /// answer world frames
    /// `[world_origin, world_origin + sample_count)`.
    pub world_origin: u32,
    /// Body identifiers in stored (declaration) order.
    pub body_ids: Vec<String>,
    /// Number of stored samples (`steps + 1`).
    pub sample_count: u64,
    /// Steps actually simulated/evaluated (samples − 1).
    pub steps_taken: u64,
    /// Physics settings, when the source is physics.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub physics_settings: Option<TrackPhysicsSettings>,
    /// SAI-075 clip fingerprint, when the source is directed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub directed_clip_fingerprint: Option<String>,
}

/// One body in one stored sample: resolved translation
/// (meters), rotation quaternion `[x, y, z, w]`, and —
/// for physics tracks — world velocities. Directed
/// tracks store zero velocities (FK has none to report).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SampledBody {
    /// Body this state belongs to (header order).
    pub body: BodyIdText,
    /// World translation, meters (exact string floats).
    #[serde(with = "exact_f32x3")]
    pub translation: [f32; 3],
    /// World rotation quaternion `[x, y, z, w]`, normalized
    /// (exact string floats).
    #[serde(with = "exact_f32x4")]
    pub rotation: [f32; 4],
    /// Linear velocity, m/s (zero for directed tracks).
    #[serde(with = "exact_f32x3")]
    pub linear_velocity: [f32; 3],
    /// Angular velocity, rad/s (zero for directed tracks).
    #[serde(with = "exact_f32x3")]
    pub angular_velocity: [f32; 3],
}

/// Transparent body identifier text (the stored form of
/// the physics [`BodyId`](crate::motion::physics::BodyId)
/// and the rig bone/attachment ids, which share one
/// namespace per world).
#[derive(Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct BodyIdText(pub String);
impl BodyIdText {
    /// Builds the identifier from any text.
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }
    /// The text of the identifier.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}
impl From<&str> for BodyIdText {
    fn from(value: &str) -> Self {
        Self(value.to_string())
    }
}
impl From<String> for BodyIdText {
    fn from(value: String) -> Self {
        Self(value)
    }
}
impl fmt::Display for BodyIdText {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// One stored sample: every body resolved at `time_seconds`
/// (`index × dt_secs`, computed as the f64 product at bake
/// time, SAI-088 style).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TrackSample {
    /// Track time of this sample, seconds (exact string float).
    #[serde(with = "exact_f64")]
    pub time_seconds: f64,
    /// Body states in header order.
    pub bodies: Vec<SampledBody>,
}

/// One replayed frame: the stored (or interpolated) body
/// states at a track time. Pure output of reading a track —
/// producing it steps no physics and evaluates no clip.
#[derive(Clone, Debug, PartialEq)]
pub struct ResolvedFrame {
    /// Track time this frame answers, seconds.
    pub time_seconds: f64,
    /// Body states in header order.
    pub bodies: Vec<SampledBody>,
}

impl ResolvedFrame {
    /// State of body `id`, when stored.
    pub fn body(&self, id: &str) -> Option<&SampledBody> {
        self.bodies.iter().find(|b| b.body.as_str() == id)
    }
    /// Rigid world placement of body `id` (identity scale):
    /// the SAI-070 [`Affine3`] a renderer composes under.
    pub fn affine_of(&self, id: &str) -> Option<Affine3> {
        let state = self.body(id)?;
        let quat = Quat::from_xyzw(
            state.rotation[0],
            state.rotation[1],
            state.rotation[2],
            state.rotation[3],
        )
        .normalize();
        Some(Affine3 {
            linear: Mat3::from_quat(quat),
            translation: Vec3::from_array(state.translation),
        })
    }
}

/// Immutable bounded motion track: header stamp plus the
/// stored samples in declaration order.
///
/// The fields are private (SAI-109): a track can only be
/// obtained through the validated paths of this module —
/// the canonical [`MotionTrack::sealed`] constructor
/// (both bakes and the transition stitcher) or read-back
/// by [`MotionTrack::from_bytes`] / [`MotionTrack::load`]
/// — and every path returns a track that already passed
/// [`MotionTrack::validate`]. There is no setter, no
/// public field and no `Deserialize` impl on this type,
/// so mutation-after-validation is unrepresentable
/// through the public API: an altered track exists only
/// as raw bytes or JSON, and re-entering through
/// `from_bytes` / `load` revalidates it at that frontier.
/// That is what lets `publish` and store insertion skip
/// re-validation for in-memory tracks (they still apply
/// the consumer's resource caps): integrity and semantic
/// validity are properties of the type's only
/// constructors, not a hope about stored state. Read the
/// pieces through [`MotionTrack::header`] /
/// [`MotionTrack::samples`].
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct MotionTrack {
    header: TrackHeader,
    samples: Vec<TrackSample>,
}

/// Untrusted ingress mirror of [`MotionTrack`]: the only
/// deserialization target for a track document. Fields
/// keep the document's exact names and order so ingress
/// parses the canonical bytes byte-for-byte;
/// [`MotionTrack::from_bytes`] converts it into a
/// `MotionTrack` only after full validation. Private:
/// outside this module the document form is reachable
/// only through `from_bytes` / `load` / `to_bytes`.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawMotionTrack {
    header: TrackHeader,
    samples: Vec<TrackSample>,
}

/// Header-plus-samples view the content digest seals (the
/// header with its own `content_digest` blanked).
#[derive(Serialize)]
struct ContentView<'a> {
    header: &'a TrackHeader,
    samples: &'a [TrackSample],
}

/// Domain separator of the content seal (SAI-103).
const CONTENT_DIGEST_DOMAIN: &[u8] = b"saiakera:motion-track-content:v1";

/// `io::Write` adapter feeding a Blake3 hasher
/// incrementally (SAI-109): the digest path streams the
/// canonical JSON through the serializer instead of
/// materializing the whole document first. A fixed
/// staging buffer groups the serializer's many small
/// token writes into hasher-sized chunks, so digest
/// memory stays O(1) in the track size (the immutable
/// header clone aside) whatever the document length.
struct HashWriter<'a> {
    hasher: &'a mut blake3::Hasher,
    stage: [u8; 8 * 1024],
    staged: usize,
}

impl<'a> HashWriter<'a> {
    fn new(hasher: &'a mut blake3::Hasher) -> Self {
        Self {
            hasher,
            stage: [0; 8 * 1024],
            staged: 0,
        }
    }

    /// Pushes any staged bytes into the hasher (called
    /// before finalizing; `flush` does the same).
    fn finish(&mut self) {
        if self.staged > 0 {
            self.hasher.update(&self.stage[..self.staged]);
            self.staged = 0;
        }
    }
}

impl Write for HashWriter<'_> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let mut rest = buf;
        while !rest.is_empty() {
            if self.staged == self.stage.len() {
                self.hasher.update(&self.stage);
                self.staged = 0;
            }
            let take = (self.stage.len() - self.staged).min(rest.len());
            self.stage[self.staged..self.staged + take].copy_from_slice(&rest[..take]);
            self.staged += take;
            rest = &rest[take..];
        }
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.finish();
        Ok(())
    }
}

/// The one content-seal recipe (SAI-103): domain-
/// separated Blake3 over the canonical JSON of the
/// header with its own `content_digest` blanked, plus
/// every sample in stored order. [`MotionTrack::sealed`]
/// is the only production caller that stamps a digest;
/// [`MotionTrack::validate`] recomputes it to check a
/// track. No other module may reimplement this recipe —
/// a second copy would seal with a potentially divergent
/// header view, sample order or domain string.
///
/// Since SAI-109 the hasher is fed streaming:
/// `serde_json::to_writer` pushes the identical byte
/// sequence the previous `serde_json::to_vec` produced
/// (same `ContentView`, same field order) through
/// [`HashWriter`] in serializer-sized writes, after the
/// same domain + document-version prefix
/// [`crate::planner::hash_document_revision`] applies —
/// so every existing digest is byte-identical and no
/// full-document buffer is ever materialized here.
fn compute_content_digest(header: &TrackHeader, samples: &[TrackSample]) -> String {
    let mut sealed = header.clone();
    sealed.content_digest = String::new();
    let mut hasher = blake3::Hasher::new();
    hasher.update(CONTENT_DIGEST_DOMAIN);
    hasher.update(&crate::planner::DOCUMENT_REVISION_VERSION.to_le_bytes());
    {
        let mut writer = HashWriter::new(&mut hasher);
        serde_json::to_writer(
            &mut writer,
            &ContentView {
                header: &sealed,
                samples,
            },
        )
        .expect("track content serializes");
        writer.finish();
    }
    hasher.finalize().to_hex().to_string()
}

/// Appends one length-prefixed chunk to a canonical byte
/// buffer, so field boundaries can never be ambiguous.
fn push_chunk(buf: &mut Vec<u8>, chunk: &[u8]) {
    buf.extend_from_slice(&(chunk.len() as u64).to_le_bytes());
    buf.extend_from_slice(chunk);
}

fn push_str(buf: &mut Vec<u8>, value: &str) {
    push_chunk(buf, value.as_bytes());
}

fn push_f32(buf: &mut Vec<u8>, value: f32) {
    push_chunk(buf, &value.to_bits().to_le_bytes());
}

fn push_u64(buf: &mut Vec<u8>, value: u64) {
    push_chunk(buf, &value.to_le_bytes());
}

fn push_vec3(buf: &mut Vec<u8>, value: Vec3) {
    push_f32(buf, value.x);
    push_f32(buf, value.y);
    push_f32(buf, value.z);
}

fn push_affine(buf: &mut Vec<u8>, affine: &Affine3) {
    for component in affine.linear.to_cols_array() {
        push_f32(buf, component);
    }
    push_vec3(buf, affine.translation);
}

fn push_collider(buf: &mut Vec<u8>, collider: &crate::motion::contact::Collider) {
    use crate::motion::contact::ColliderKind;
    push_str(buf, collider.id.as_str());
    push_str(buf, &collider.actor);
    push_str(buf, collider.part.as_deref().unwrap_or(""));
    match collider.kind {
        ColliderKind::Sphere { center, radius } => {
            push_str(buf, "sphere");
            push_vec3(buf, center);
            push_f32(buf, radius.0);
        }
        ColliderKind::Capsule {
            seg_a,
            seg_b,
            radius,
        } => {
            push_str(buf, "capsule");
            push_vec3(buf, seg_a);
            push_vec3(buf, seg_b);
            push_f32(buf, radius.0);
        }
        ColliderKind::Box {
            center,
            rotation,
            half_extents,
        } => {
            push_str(buf, "box");
            push_vec3(buf, center);
            for component in rotation.to_cols_array() {
                push_f32(buf, component);
            }
            push_vec3(buf, half_extents);
        }
    }
}

fn push_props(buf: &mut Vec<u8>, props: &crate::motion::physics::BodyProps) {
    push_f32(buf, props.friction);
    push_f32(buf, props.restitution);
    push_f32(buf, props.density);
    push_chunk(buf, &[u8::from(props.ccd)]);
}

/// Canonical digest of everything about a physics scene
/// description that can change the trajectory: ground,
/// each rig (declaration, initial pose, root placement,
/// root motion, bone colliders and property overrides in
/// order) and each loose body (collider, motion kind,
/// initial velocities, properties), in insertion order.
/// Two descriptions with the same digest are the same
/// initial state; any physical edit rotates it. Floats
/// enter as bit patterns, so the digest itself is
/// cross-platform stable for equal inputs.
pub fn rig_collider_digest(desc: &PhysicsSceneDesc) -> String {
    let mut buf: Vec<u8> = Vec::new();
    match &desc.ground {
        None => push_str(&mut buf, "no-ground"),
        Some(ground) => {
            push_str(&mut buf, "ground");
            push_str(&mut buf, ground.id.as_str());
            push_f32(&mut buf, ground.ground_y.0);
            push_f32(&mut buf, ground.half_extents_xz[0]);
            push_f32(&mut buf, ground.half_extents_xz[1]);
            push_f32(&mut buf, ground.thickness);
        }
    }
    push_u64(&mut buf, desc.rigs.len() as u64);
    for rig_desc in &desc.rigs {
        let rig_bytes = serde_json::to_vec(&rig_desc.rig).expect("rig serializes");
        push_chunk(&mut buf, &rig_bytes);
        let pose_bytes = serde_json::to_vec(&rig_desc.pose).expect("pose serializes");
        push_chunk(&mut buf, &pose_bytes);
        push_affine(&mut buf, &rig_desc.root_affine);
        push_str(
            &mut buf,
            match rig_desc.root_motion {
                MotionKind::Fixed => "fixed",
                MotionKind::Dynamic => "dynamic",
            },
        );
        push_u64(&mut buf, rig_desc.bone_colliders.len() as u64);
        for (bone, collider) in &rig_desc.bone_colliders {
            push_str(&mut buf, bone.as_str());
            push_collider(&mut buf, collider);
        }
        push_u64(&mut buf, rig_desc.bone_props.len() as u64);
        for (bone, props) in &rig_desc.bone_props {
            push_str(&mut buf, bone.as_str());
            push_props(&mut buf, props);
        }
    }
    push_u64(&mut buf, desc.bodies.len() as u64);
    for body in &desc.bodies {
        push_str(&mut buf, body.id.as_str());
        push_collider(&mut buf, &body.collider);
        push_str(
            &mut buf,
            match body.motion {
                MotionKind::Fixed => "fixed",
                MotionKind::Dynamic => "dynamic",
            },
        );
        push_vec3(&mut buf, Vec3::from_array(body.linear_velocity));
        push_vec3(&mut buf, Vec3::from_array(body.angular_velocity));
        push_props(&mut buf, &body.props);
    }
    crate::planner::hash_document_revision(b"saiakera:motion-track-rig:v1", &buf)
}

/// Bodies a physics description will store, in SAI-088
/// snapshot (declaration) order: ground, then per rig its
/// bones and attachments, then loose bodies.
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

/// One physics bake: descriptors, settings, step count
/// and world origin, plus the caller-supplied source
/// revision recorded as provenance. A camera never
/// appears here — that absence is what makes camera-only
/// edits reuse the track.
#[derive(Clone, Debug)]
pub struct PhysicsBakeRequest {
    /// Source revision stamp recorded in the header
    /// (provenance only; excluded from the input digest).
    pub source_revision: String,
    /// World descriptors (SAI-088 seam input).
    pub desc: PhysicsSceneDesc,
    /// Simulation settings (also the sample clock `dt`).
    pub config: PhysicsConfig,
    /// Steps to simulate; the track stores `steps + 1`
    /// samples (the initial state included).
    pub steps: u64,
    /// World frame of the first sample.
    pub world_origin: u32,
}

impl PhysicsBakeRequest {
    /// A bake of `steps` steps at world origin 0.
    pub fn new(
        source_revision: impl Into<String>,
        desc: PhysicsSceneDesc,
        config: PhysicsConfig,
        steps: u64,
    ) -> Self {
        Self {
            source_revision: source_revision.into(),
            desc,
            config,
            steps,
            world_origin: 0,
        }
    }
    /// This bake with its world origin set.
    pub fn with_world_origin(mut self, world_origin: u32) -> Self {
        self.world_origin = world_origin;
        self
    }
}

/// Input digest of a physics bake: generator version +
/// rig/collider digest + full settings + steps + world
/// origin. This is the store lookup key — equal digests
/// mean the stored track answers the same physical
/// question, whatever camera or document revision the
/// caller is currently editing.
pub fn physics_input_digest(request: &PhysicsBakeRequest) -> String {
    let mut buf: Vec<u8> = Vec::new();
    push_str(&mut buf, "physics");
    push_u64(&mut buf, u64::from(GENERATOR_VERSION));
    push_str(&mut buf, PHYSICS_SOLVER_VERSION);
    push_str(&mut buf, &rig_collider_digest(&request.desc));
    let s = settings_of(&request.config);
    push_f32(&mut buf, s.dt_secs);
    for component in s.gravity {
        push_f32(&mut buf, component);
    }
    push_u64(&mut buf, u64::from(s.solver_iterations));
    push_str(&mut buf, &s.modality);
    push_u64(&mut buf, u64::from(s.max_bodies));
    push_u64(&mut buf, u64::from(s.max_joints));
    push_u64(&mut buf, u64::from(s.max_colliders_per_body));
    push_u64(&mut buf, s.max_steps);
    push_u64(&mut buf, request.steps);
    push_u64(&mut buf, u64::from(request.world_origin));
    crate::planner::hash_document_revision(b"saiakera:motion-track-input:v1", &buf)
}

/// One directed bake: a SAI-075 clip evaluated through
/// SAI-085 FK at a declared sample clock. No Rapier is
/// involved in either build configuration.
#[derive(Clone, Debug)]
pub struct DirectedBakeRequest {
    /// Source revision stamp recorded in the header
    /// (provenance only; excluded from the input digest).
    pub source_revision: String,
    /// Rig the clip drives.
    pub rig: Rig,
    /// Clip to evaluate.
    pub clip: ClipDef,
    /// Caller root placement composed **once** over the
    /// clip root track (`root_affine ∘ clip_root`): under
    /// [`RootMotionPolicy::External`](crate::motion::clip::RootMotionPolicy::External)
    /// the clip root is the identity, so this is the whole
    /// placement; under `ClipOwned` the caller must not
    /// also carry the same motion here (SAI-075 rule).
    pub root_affine: Affine3,
    /// Sample clock timestep, seconds (finite, positive).
    pub dt_secs: f32,
    /// Samples beyond the initial one: the track stores
    /// `steps + 1` samples at `0, dt, …, steps × dt`.
    pub steps: u64,
    /// World frame of the first sample.
    pub world_origin: u32,
}

impl DirectedBakeRequest {
    /// A bake of `steps` samples at world origin 0 under
    /// the identity root placement.
    pub fn new(
        source_revision: impl Into<String>,
        rig: Rig,
        clip: ClipDef,
        dt_secs: f32,
        steps: u64,
    ) -> Self {
        Self {
            source_revision: source_revision.into(),
            rig,
            clip,
            root_affine: Affine3::identity(),
            dt_secs,
            steps,
            world_origin: 0,
        }
    }
    /// This bake with its root placement and world origin set.
    pub fn with_placement(mut self, root_affine: Affine3, world_origin: u32) -> Self {
        self.root_affine = root_affine;
        self.world_origin = world_origin;
        self
    }
}

/// Digest of the directed inputs that define the samples:
/// rig declaration, clip fingerprint, root placement and
/// sample clock. Stored in the header as the directed
/// track's rig/collider digest.
fn directed_rig_digest(request: &DirectedBakeRequest) -> String {
    let mut buf: Vec<u8> = Vec::new();
    let rig_bytes = serde_json::to_vec(&request.rig).expect("rig serializes");
    push_chunk(&mut buf, &rig_bytes);
    push_str(&mut buf, request.clip.fingerprint().as_str());
    push_affine(&mut buf, &request.root_affine);
    crate::planner::hash_document_revision(b"saiakera:motion-track-rig:v1", &buf)
}

/// Input digest of a directed bake (the store lookup key,
/// same discipline as [`physics_input_digest`]).
pub fn directed_input_digest(request: &DirectedBakeRequest) -> String {
    let mut buf: Vec<u8> = Vec::new();
    push_str(&mut buf, "directed");
    push_u64(&mut buf, u64::from(GENERATOR_VERSION));
    push_str(&mut buf, DIRECTED_SOLVER_VERSION);
    push_str(&mut buf, &directed_rig_digest(request));
    push_f32(&mut buf, request.dt_secs);
    push_u64(&mut buf, request.steps);
    push_u64(&mut buf, u64::from(request.world_origin));
    crate::planner::hash_document_revision(b"saiakera:motion-track-input:v1", &buf)
}

fn check_source_revision(value: &str) -> Result<(), BakeError> {
    if value.is_empty() {
        return Err(BakeError::at(
            INVALID_BAKE,
            "source_revision must name the source document revision (non-empty)",
            "source_revision",
        ));
    }
    Ok(())
}

#[cfg(feature = "rapier-backend")]
fn sampled_of(state: &crate::motion::physics::BodyState) -> SampledBody {
    SampledBody {
        body: BodyIdText(state.body.as_str().to_string()),
        translation: state.translation,
        rotation: state.rotation,
        linear_velocity: state.linear_velocity,
        angular_velocity: state.angular_velocity,
    }
}

/// [`bake_physics_with_context`] under an unlimited
/// context (structural caps still bind).
pub fn bake_physics(
    request: &PhysicsBakeRequest,
    limits: &BakeLimits,
) -> Result<MotionTrack, BakeError> {
    bake_physics_with_context(request, limits, &OperationContext::unlimited())
}

/// Resolves a physics bake once through the SAI-088 seam
/// (build, step, snapshot — no physics internals touched)
/// and seals the samples into an immutable track.
///
/// Order of refusal, all before any step is taken:
/// limits and config validation, step/body/value caps
/// (`max_steps` of the config included), then the build.
/// With the `rapier-backend` feature off, the build step
/// reports [`BACKEND_DISABLED`](crate::motion::physics::BACKEND_DISABLED)
/// explicitly. Under a context, one SAI-048 unit is charged
/// per built body/joint/collider (inside SAI-088) and one
/// per step; cancellation or budget exhaustion aborts with
/// the operation code and returns no track.
pub fn bake_physics_with_context(
    request: &PhysicsBakeRequest,
    limits: &BakeLimits,
    ctx: &OperationContext,
) -> Result<MotionTrack, BakeError> {
    limits.validate()?;
    check_source_revision(&request.source_revision)?;
    request.config.validate().map_err(BakeError::from)?;
    if request.steps > request.config.max_steps {
        return Err(BakeError::at(
            BAKE_LIMIT_EXCEEDED,
            format!(
                "the bake needs {} steps and the physics config max_steps is {}",
                request.steps, request.config.max_steps
            ),
            "steps",
        ));
    }
    let body_ids = physics_body_ids(&request.desc);
    if body_ids.is_empty() {
        return Err(BakeError::at(
            INVALID_BAKE,
            "the scene declares no bodies to bake",
            "desc",
        ));
    }
    limits.check_shape(request.steps, body_ids.len() as u64, "request")?;
    #[cfg(feature = "rapier-backend")]
    let samples = simulate_physics(request, ctx, &body_ids)?;
    #[cfg(not(feature = "rapier-backend"))]
    let _ = ctx;
    #[cfg(not(feature = "rapier-backend"))]
    let samples = physics_samples_unavailable(request)?;
    MotionTrack::sealed(
        TrackHeader {
            version: TRACK_VERSION,
            generator_version: GENERATOR_VERSION,
            solver_version: PHYSICS_SOLVER_VERSION.to_string(),
            source_kind: TrackSourceKind::Physics,
            source_revision: request.source_revision.clone(),
            rig_collider_digest: rig_collider_digest(&request.desc),
            input_digest: physics_input_digest(request),
            content_digest: String::new(),
            determinism_class: DeterminismClass::SamePlatformBitIdentical,
            cross_platform_tolerance: PHYSICS_CROSS_PLATFORM_TOLERANCE,
            units: TRACK_UNITS.to_string(),
            dt_secs: request.config.dt_secs,
            world_origin: request.world_origin,
            body_ids,
            sample_count: 0,
            steps_taken: 0,
            physics_settings: Some(settings_of(&request.config)),
            directed_clip_fingerprint: None,
        },
        samples,
    )
}

/// Feature-off stand-in for [`simulate_physics`]: the
/// SAI-088 stub build refuses with `backend_disabled`,
/// which propagates verbatim.
#[cfg(not(feature = "rapier-backend"))]
fn physics_samples_unavailable(
    request: &PhysicsBakeRequest,
) -> Result<Vec<TrackSample>, BakeError> {
    match PhysicsWorld::build(&request.desc, &request.config) {
        Err(err) => Err(BakeError::from(err)),
        Ok(_) => unreachable!("the feature-off build always refuses with backend_disabled"),
    }
}

/// The simulation itself, feature-on only: build through
/// the SAI-088 seam, then snapshot the initial state and
/// one state per step. A context abort anywhere returns
/// no samples — the caller publishes no track.
#[cfg(feature = "rapier-backend")]
fn simulate_physics(
    request: &PhysicsBakeRequest,
    ctx: &OperationContext,
    body_ids: &[String],
) -> Result<Vec<TrackSample>, BakeError> {
    let mut world = PhysicsWorld::build_with_context(&request.desc, &request.config, ctx)
        .map_err(BakeError::from)?;
    let mut samples: Vec<TrackSample> =
        Vec::with_capacity(request.steps.saturating_add(1) as usize);
    let initial: Vec<SampledBody> = world.snapshot().bodies.iter().map(sampled_of).collect();
    debug_assert_eq!(
        initial.iter().map(|b| b.body.as_str()).collect::<Vec<_>>(),
        body_ids.iter().map(String::as_str).collect::<Vec<_>>()
    );
    samples.push(TrackSample {
        time_seconds: 0.0,
        bodies: initial,
    });
    for step in 1..=request.steps {
        world.step_with_context(ctx).map_err(BakeError::from)?;
        samples.push(TrackSample {
            time_seconds: step as f64 * f64::from(request.config.dt_secs),
            bodies: world.snapshot().bodies.iter().map(sampled_of).collect(),
        });
    }
    Ok(samples)
}

/// Rotation matrix → quaternion `[x, y, z, w]`, recomputed
/// here (the SAI-087/088 helpers are private to their
/// modules) for directed-track bodies.
fn mat3_to_quat(m: Mat3) -> [f32; 4] {
    let c = m.to_cols_array();
    let (m00, m10, m20) = (c[0], c[1], c[2]);
    let (m01, m11, m21) = (c[3], c[4], c[5]);
    let (m02, m12, m22) = (c[6], c[7], c[8]);
    let trace = m00 + m11 + m22;
    if trace > 0.0 {
        let s = (trace + 1.0).sqrt() * 2.0;
        [(m21 - m12) / s, (m02 - m20) / s, (m10 - m01) / s, 0.25 * s]
    } else if m00 > m11 && m00 > m22 {
        let s = (1.0 + m00 - m11 - m22).sqrt() * 2.0;
        [0.25 * s, (m01 + m10) / s, (m02 + m20) / s, (m21 - m12) / s]
    } else if m11 > m22 {
        let s = (1.0 + m11 - m00 - m22).sqrt() * 2.0;
        [(m01 + m10) / s, 0.25 * s, (m12 + m21) / s, (m02 - m20) / s]
    } else {
        let s = (1.0 + m22 - m00 - m11).sqrt() * 2.0;
        [(m02 + m20) / s, (m12 + m21) / s, 0.25 * s, (m10 - m01) / s]
    }
}

/// [`bake_directed_with_context`] under an unlimited context.
pub fn bake_directed(
    request: &DirectedBakeRequest,
    limits: &BakeLimits,
) -> Result<MotionTrack, BakeError> {
    bake_directed_with_context(request, limits, &OperationContext::unlimited())
}

/// Resolves a directed bake: the clip sampled at
/// `0, dt, …, steps × dt` (pure SAI-075 evaluation) and
/// each pose evaluated through SAI-085 FK under
/// `root_affine ∘ clip_root`. Works with or without the
/// `rapier-backend` feature — no solver runs. One SAI-048
/// unit is charged per sample under a context; an abort
/// returns no track. Bone/attachment declaration order is
/// the stored body order; velocities are zero (FK reports
/// none — declaring them would invent data).
pub fn bake_directed_with_context(
    request: &DirectedBakeRequest,
    limits: &BakeLimits,
    ctx: &OperationContext,
) -> Result<MotionTrack, BakeError> {
    limits.validate()?;
    check_source_revision(&request.source_revision)?;
    if !request.dt_secs.is_finite() || request.dt_secs <= 0.0 {
        return Err(BakeError::at(
            INVALID_BAKE,
            "dt_secs must be finite and positive, in seconds",
            "dt_secs",
        ));
    }
    request.clip.validate().map_err(BakeError::from)?;
    request
        .clip
        .validate_against(&request.rig)
        .map_err(BakeError::from)?;
    if request.rig.bones.is_empty() && request.rig.attachments.is_empty() {
        return Err(BakeError::at(
            INVALID_BAKE,
            "the rig declares no bodies to bake",
            "rig",
        ));
    }
    let body_ids: Vec<String> = request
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
        .collect();
    limits.check_shape(request.steps, body_ids.len() as u64, "request")?;
    let mut samples: Vec<TrackSample> =
        Vec::with_capacity(request.steps.saturating_add(1) as usize);
    for step in 0..=request.steps {
        ctx.charge(1).map_err(BakeError::from)?;
        let t = step as f64 * f64::from(request.dt_secs);
        let sample = request.clip.sample(t).map_err(BakeError::from)?;
        let root = request.root_affine.compose(&sample.root_local_affine());
        let world = request
            .rig
            .evaluate_from(&sample.pose, root)
            .map_err(BakeError::from)?;
        let mut bodies: Vec<SampledBody> = Vec::with_capacity(body_ids.len());
        for bone_world in &world.bones {
            bodies.push(SampledBody {
                body: BodyIdText(bone_world.bone.as_str().to_string()),
                translation: bone_world.world.translation.to_array(),
                rotation: mat3_to_quat(bone_world.world.linear),
                linear_velocity: [0.0; 3],
                angular_velocity: [0.0; 3],
            });
        }
        for att_world in &world.attachments {
            bodies.push(SampledBody {
                body: BodyIdText(att_world.attachment.as_str().to_string()),
                translation: att_world.world.translation.to_array(),
                rotation: mat3_to_quat(att_world.world.linear),
                linear_velocity: [0.0; 3],
                angular_velocity: [0.0; 3],
            });
        }
        samples.push(TrackSample {
            time_seconds: t,
            bodies,
        });
    }
    MotionTrack::sealed(
        TrackHeader {
            version: TRACK_VERSION,
            generator_version: GENERATOR_VERSION,
            solver_version: DIRECTED_SOLVER_VERSION.to_string(),
            source_kind: TrackSourceKind::Directed,
            source_revision: request.source_revision.clone(),
            rig_collider_digest: directed_rig_digest(request),
            input_digest: directed_input_digest(request),
            content_digest: String::new(),
            determinism_class: DeterminismClass::SamePlatformBitIdentical,
            cross_platform_tolerance: DIRECTED_CROSS_PLATFORM_TOLERANCE,
            units: TRACK_UNITS.to_string(),
            dt_secs: request.dt_secs,
            world_origin: request.world_origin,
            body_ids,
            sample_count: 0,
            steps_taken: 0,
            physics_settings: None,
            directed_clip_fingerprint: Some(request.clip.fingerprint().as_str().to_string()),
        },
        samples,
    )
}

fn lerp_frame(a: &TrackSample, b: &TrackSample, u: f32, time_seconds: f64) -> ResolvedFrame {
    let u = u.clamp(0.0, 1.0);
    let bodies = a
        .bodies
        .iter()
        .zip(b.bodies.iter())
        .map(|(sa, sb)| {
            let lerp3 = |x: [f32; 3], y: [f32; 3]| {
                [
                    x[0] + (y[0] - x[0]) * u,
                    x[1] + (y[1] - x[1]) * u,
                    x[2] + (y[2] - x[2]) * u,
                ]
            };
            let qa = Quat::from_xyzw(
                sa.rotation[0],
                sa.rotation[1],
                sa.rotation[2],
                sa.rotation[3],
            )
            .normalize();
            let mut qb = Quat::from_xyzw(
                sb.rotation[0],
                sb.rotation[1],
                sb.rotation[2],
                sb.rotation[3],
            )
            .normalize();
            if qa.dot(qb) < 0.0 {
                qb = -qb;
            }
            let q = qa.slerp(qb, u).normalize();
            SampledBody {
                body: sa.body.clone(),
                translation: lerp3(sa.translation, sb.translation),
                rotation: [q.x, q.y, q.z, q.w],
                linear_velocity: lerp3(sa.linear_velocity, sb.linear_velocity),
                angular_velocity: lerp3(sa.angular_velocity, sb.angular_velocity),
            }
        })
        .collect();
    ResolvedFrame {
        time_seconds,
        bodies,
    }
}

/// Saturating addition for resident-cost accounting
/// (SAI-100): overflow sticks at `usize::MAX`, which any
/// finite budget refuses, instead of wrapping into a
/// small admissible charge.
fn sat_add(a: usize, b: usize) -> usize {
    a.saturating_add(b)
}

/// Saturating multiplication counterpart of [`sat_add`].
fn sat_mul(a: usize, b: usize) -> usize {
    a.saturating_mul(b)
}

/// Reads at most `max_bytes + 1` bytes from `reader`
/// through a capped reader (the SAI-039 `Read::take`
/// pattern): memory is bounded by construction whatever
/// the source does afterwards — a file grown between
/// open and read exhausts the cap and is refused by the
/// caller, never buffered whole (SAI-097). Saturating
/// arithmetic keeps `max_bytes == usize::MAX` from
/// wrapping the cap to zero.
fn read_bounded(reader: &mut impl Read, max_bytes: usize) -> std::io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    Read::take(&mut *reader, (max_bytes as u64).saturating_add(1)).read_to_end(&mut bytes)?;
    Ok(bytes)
}

/// Counting sink for bounded track serialization
/// (SAI-104): forwards writes to `inner` while the running
/// total stays within `budget`; the first write that would
/// cross the budget is truncated to the remaining allowance,
/// recorded (`exceeded`), and refused — so the sink never
/// holds more than `budget` bytes and serialization aborts
/// before any oversized document is materialized, in memory
/// or on disk. Invariant: `written <= budget` at all times
/// (a `usize::MAX` budget counts without ever refusing, for
/// exact-length measurement over a discard sink). The
/// refusal surfaces to `serde_json` as an I/O error; callers
/// observe the abort through [`BoundedWriter::exceeded`] and
/// [`BoundedWriter::written`], never through the error kind.
struct BoundedWriter<W: Write> {
    inner: W,
    budget: usize,
    written: usize,
    exceeded: bool,
}

impl<W: Write> BoundedWriter<W> {
    fn new(inner: W, budget: usize) -> Self {
        Self {
            inner,
            budget,
            written: 0,
            exceeded: false,
        }
    }

    /// Bytes accepted by the sink so far (at most `budget`).
    fn written(&self) -> usize {
        self.written
    }

    /// Whether a write was refused for crossing the budget.
    fn exceeded(&self) -> bool {
        self.exceeded
    }
}

impl<W: Write> Write for BoundedWriter<W> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        if self.exceeded {
            return Err(std::io::Error::other(
                "serialized track exceeds max_track_bytes",
            ));
        }
        let remaining = self.budget - self.written;
        if buf.len() > remaining {
            if remaining > 0 {
                self.inner.write_all(&buf[..remaining])?;
                self.written += remaining;
            }
            self.exceeded = true;
            return Err(std::io::Error::other(
                "serialized track exceeds max_track_bytes",
            ));
        }
        self.inner.write_all(buf)?;
        self.written += buf.len();
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.inner.flush()
    }
}

fn exact_frame(sample: &TrackSample) -> ResolvedFrame {
    ResolvedFrame {
        time_seconds: sample.time_seconds,
        bodies: sample.bodies.clone(),
    }
}

impl MotionTrack {
    /// Publication stamp of this track (see
    /// [`TrackHeader`]). Read-only: the fields are
    /// private, so the stamp a validated track carries
    /// cannot be edited after construction (SAI-109).
    pub fn header(&self) -> &TrackHeader {
        &self.header
    }
    /// Stored samples in declaration order, index `0`
    /// at track time 0. Read-only slice (SAI-109).
    pub fn samples(&self) -> &[TrackSample] {
        &self.samples
    }
    /// The reuse key of this track (its input digest).
    pub fn input_digest(&self) -> &str {
        &self.header.input_digest
    }
    /// The content seal of this track.
    pub fn content_digest(&self) -> &str {
        &self.header.content_digest
    }
    /// The canonical validated constructor (SAI-103):
    /// the single construction and sealing path owned by
    /// `MotionTrack`. Every production producer delivers
    /// its header shell plus samples here — the physics
    /// and directed bakes in this module, and the
    /// transition stitcher, which computes no seal of its
    /// own — so the header serialization the seal covers,
    /// the prior-digest exclusion, the sample order, the
    /// hash domain and the format version exist in exactly
    /// one place (`compute_content_digest`).
    ///
    /// The supplied `header.sample_count`, `steps_taken`
    /// and `content_digest` are overwritten from `samples`
    /// (callers may pass a blank shell): `sample_count` is
    /// `samples.len()`, `steps_taken` is `sample_count - 1`
    /// (saturating), and `content_digest` is the recomputed
    /// seal. Samples whose bodies do not match
    /// `header.body_ids` in count and order are refused as
    /// [`CORRUPT_TRACK`] before sealing. The sealed track
    /// must then pass [`MotionTrack::validate`] — integrity
    /// and, after the seal, semantic validity — or no track
    /// is returned: generation that produces a semantically
    /// invalid track (e.g. a non-unit quaternion from a
    /// scaled root) publishes nothing instead of entering
    /// circulation.
    ///
    /// Resource caps are not checked here: they are the
    /// generating caller's policy, already enforced
    /// pre-simulation by the bakes (and, for a stitched
    /// track, by the transition handoff check over the
    /// total shape). Consumers enforce their caps at
    /// ingress and publication — under the defaults in
    /// [`MotionTrack::publish`] / [`MotionTrackStore::insert`],
    /// or explicitly via the `*_with_limits` forms.
    pub fn sealed(mut header: TrackHeader, samples: Vec<TrackSample>) -> Result<Self, BakeError> {
        header.sample_count = samples.len() as u64;
        header.steps_taken = header.sample_count.saturating_sub(1);
        for (index, sample) in samples.iter().enumerate() {
            if sample.bodies.len() != header.body_ids.len()
                || sample
                    .bodies
                    .iter()
                    .zip(header.body_ids.iter())
                    .any(|(b, id)| b.body.as_str() != id)
            {
                return Err(BakeError::at(
                    CORRUPT_TRACK,
                    "sample bodies do not match the declared body order",
                    format!("samples[{index}]"),
                ));
            }
        }
        header.content_digest = compute_content_digest(&header, &samples);
        let track = MotionTrack { header, samples };
        track.validate()?;
        Ok(track)
    }
    /// Whether this track answers the physical inputs
    /// identified by `expected_input_digest` (see
    /// [`physics_input_digest`] / [`directed_input_digest`]).
    pub fn matches_inputs(&self, expected_input_digest: &str) -> bool {
        self.header.input_digest == expected_input_digest
    }
    /// Stored samples count.
    pub fn sample_count(&self) -> u64 {
        self.header.sample_count
    }
    /// Last stored track time, seconds (`(n − 1) × dt`).
    pub fn duration_seconds(&self) -> f64 {
        f64::from(self.header.dt_secs) * self.header.sample_count.saturating_sub(1) as f64
    }

    /// Estimated resident bytes of this track's lean
    /// in-memory form (SAI-100), saturating throughout.
    ///
    /// Formula (all lengths are the actual stored
    /// lengths; `size_of` is this build's):
    ///
    /// - `size_of::<MotionTrack>()` — the header inline
    ///   plus the samples `Vec` handle;
    /// - every header string's heap length (solver stamp,
    ///   source revision, both digests, units, the
    ///   optional clip fingerprint and the optional
    ///   physics modality);
    /// - `body_ids`: one `String` handle per id plus its
    ///   heap length;
    /// - the samples buffer: `samples.len() ×
    ///   size_of::<TrackSample>()`;
    /// - per sample, its bodies buffer:
    ///   `bodies.len() × size_of::<SampledBody>()`, plus
    ///   each sampled body's id heap length.
    ///
    /// Why this model: a validated track's resident form
    /// is exactly those arrays and strings — there is no
    /// other heap state — so struct sizes price the
    /// inline/fixed part and string lengths price the
    /// heap part, with no per-track serialization.
    ///
    /// Error bounds. Against true resident allocation
    /// this is a *lower* estimate: it counts `len`, not
    /// `capacity`, for every `Vec`/`String` buffer (true
    /// allocations are `capacity >= len`, and `Vec`
    /// growth slack is below 2× the counted array), and
    /// it ignores allocator rounding (one small rounding
    /// per bodies buffer and per id string). Against the
    /// serialized JSON document it has no fixed ordering:
    /// JSON prints each `f32` as decimal text, so for
    /// the representative fixture shapes the document is
    /// larger (measured ≈1.7× this estimate on directed
    /// tracks), while a track of very short numbers can
    /// invert that locally per body. The store charge
    /// therefore takes the larger of the two — see
    /// [`MotionTrackStore::resident_charge`] — so the
    /// accounted cost is never below either figure.
    /// Saturating arithmetic means a hostile shape
    /// saturates to `usize::MAX` (refused by any finite
    /// budget), never wraps into an admissible value.
    pub fn estimated_resident_bytes(&self) -> usize {
        let mut total = std::mem::size_of::<MotionTrack>();
        let header = &self.header;
        for text in [
            &header.solver_version,
            &header.source_revision,
            &header.rig_collider_digest,
            &header.input_digest,
            &header.content_digest,
            &header.units,
        ] {
            total = sat_add(total, text.len());
        }
        if let Some(fingerprint) = &header.directed_clip_fingerprint {
            total = sat_add(total, fingerprint.len());
        }
        if let Some(settings) = &header.physics_settings {
            total = sat_add(total, settings.modality.len());
        }
        total = sat_add(
            total,
            sat_mul(header.body_ids.len(), std::mem::size_of::<String>()),
        );
        for id in &header.body_ids {
            total = sat_add(total, id.len());
        }
        total = sat_add(
            total,
            sat_mul(self.samples.len(), std::mem::size_of::<TrackSample>()),
        );
        for sample in &self.samples {
            total = sat_add(
                total,
                sat_mul(sample.bodies.len(), std::mem::size_of::<SampledBody>()),
            );
            for body in &sample.bodies {
                total = sat_add(total, body.body.0.len());
            }
        }
        total
    }

    /// Full integrity and semantic check of a track
    /// value: version and units compatibility, shape
    /// (sample count, uniform body order, finite values,
    /// sample clock), the content seal, and — after the
    /// seal, because the seal proves integrity only —
    /// semantic validity (SAI-097: `steps_taken` against
    /// the stored samples, duplicate body ids, unit
    /// rotation quaternions) as [`INVALID_TRACK`]. Order
    /// matters for the code a caller sees: an unreadable
    /// version is [`INCOMPATIBLE_TRACK`] even though its
    /// seal would also fail; a readable-but-tampered
    /// track is [`CORRUPT_TRACK`]; a correctly sealed
    /// track whose samples are nonetheless nonsensical
    /// is [`INVALID_TRACK`]. Resource caps are not
    /// checked here (they belong to the consumer's
    /// [`BakeLimits`]): see [`MotionTrack::validate_with_limits`].
    pub fn validate(&self) -> Result<(), BakeError> {
        if self.header.version != TRACK_VERSION {
            return Err(BakeError::at(
                INCOMPATIBLE_TRACK,
                format!(
                    "track version {} is not read by this build (version {TRACK_VERSION})",
                    self.header.version
                ),
                "header.version",
            ));
        }
        if self.header.units != TRACK_UNITS {
            return Err(BakeError::at(
                INCOMPATIBLE_TRACK,
                format!(
                    "track units `{}` are not `{TRACK_UNITS}`",
                    self.header.units
                ),
                "header.units",
            ));
        }
        if !self.header.dt_secs.is_finite() || self.header.dt_secs <= 0.0 {
            return Err(BakeError::at(
                CORRUPT_TRACK,
                "the sample clock dt_secs is not finite and positive",
                "header.dt_secs",
            ));
        }
        if self.samples.len() as u64 != self.header.sample_count || self.header.sample_count == 0 {
            return Err(BakeError::at(
                CORRUPT_TRACK,
                format!(
                    "track declares {} samples and stores {} (truncated or padded)",
                    self.header.sample_count,
                    self.samples.len()
                ),
                "samples",
            ));
        }
        if self.header.body_ids.is_empty() {
            return Err(BakeError::at(
                CORRUPT_TRACK,
                "the track declares no bodies",
                "header.body_ids",
            ));
        }
        let dt = f64::from(self.header.dt_secs);
        for (index, sample) in self.samples.iter().enumerate() {
            if sample.bodies.len() != self.header.body_ids.len()
                || sample
                    .bodies
                    .iter()
                    .zip(self.header.body_ids.iter())
                    .any(|(b, id)| b.body.as_str() != id.as_str())
            {
                return Err(BakeError::at(
                    CORRUPT_TRACK,
                    "sample bodies do not match the declared body order",
                    format!("samples[{index}]"),
                ));
            }
            let expected_time = index as f64 * dt;
            if !sample.time_seconds.is_finite()
                || (sample.time_seconds - expected_time).abs()
                    > 1.0e-9 * expected_time.abs().max(1.0)
            {
                return Err(BakeError::at(
                    CORRUPT_TRACK,
                    "sample time does not lie on the declared sample clock",
                    format!("samples[{index}].time_seconds"),
                ));
            }
            for body in &sample.bodies {
                let finite = body.translation.iter().all(|v| v.is_finite())
                    && body.rotation.iter().all(|v| v.is_finite())
                    && body.linear_velocity.iter().all(|v| v.is_finite())
                    && body.angular_velocity.iter().all(|v| v.is_finite());
                if !finite {
                    return Err(BakeError::at(
                        CORRUPT_TRACK,
                        "a stored body state is not finite",
                        format!("samples[{index}]"),
                    ));
                }
            }
        }
        let sealed = compute_content_digest(&self.header, &self.samples);
        if sealed != self.header.content_digest {
            return Err(BakeError::at(
                CORRUPT_TRACK,
                "the content digest does not recompute: the track was altered, truncated or reordered after publication",
                "header.content_digest",
            ));
        }
        // Semantic validity (SAI-097), checked after the
        // seal: the digest proves the bytes are the ones
        // that were published, not that they mean a valid
        // track. A resealed-but-nonsensical track fails
        // here as INVALID_TRACK; the same alteration
        // without resealing already failed above as
        // CORRUPT_TRACK. sample_count >= 1 is established
        // by the shape checks above.
        let expected_steps = self.header.sample_count.saturating_sub(1);
        if self.header.steps_taken != expected_steps {
            return Err(BakeError::at(
                INVALID_TRACK,
                format!(
                    "steps_taken is {} but the track stores {} samples ({expected_steps} steps)",
                    self.header.steps_taken, self.header.sample_count
                ),
                "header.steps_taken",
            ));
        }
        let mut seen_bodies: BTreeSet<&str> = BTreeSet::new();
        for (position, body_id) in self.header.body_ids.iter().enumerate() {
            if !seen_bodies.insert(body_id.as_str()) {
                return Err(BakeError::at(
                    INVALID_TRACK,
                    format!("body id `{body_id}` is declared more than once"),
                    format!("header.body_ids[{position}]"),
                ));
            }
        }
        for (index, sample) in self.samples.iter().enumerate() {
            for (body_index, body) in sample.bodies.iter().enumerate() {
                // f64 accumulation: f32 squares of large
                // finite components overflow to infinity,
                // which would masquerade as a norm failure
                // mode instead of a plain too-large norm.
                let norm_squared: f64 = body
                    .rotation
                    .iter()
                    .map(|component| {
                        let component = f64::from(*component);
                        component * component
                    })
                    .sum();
                let norm = norm_squared.sqrt();
                if !norm.is_finite() || (norm - 1.0).abs() > f64::from(QUATERNION_NORM_TOLERANCE) {
                    return Err(BakeError::at(
                        INVALID_TRACK,
                        format!(
                            "the rotation quaternion of body `{}` has norm {norm}, \
                             outside the unit tolerance {QUATERNION_NORM_TOLERANCE}",
                            body.body
                        ),
                        format!("samples[{index}].bodies[{body_index}].rotation"),
                    ));
                }
            }
        }
        Ok(())
    }

    /// [`MotionTrack::validate`] under the consumer's
    /// resource policy (SAI-097): the limits themselves
    /// are validated, then the track's step/body/sample
    /// shape is checked against them
    /// ([`BAKE_LIMIT_EXCEEDED`]), then the full integrity
    /// and semantic checks run. This is the one policy
    /// every ingress and publication path applies;
    /// generation applies the same caps before simulating.
    pub fn validate_with_limits(&self, limits: &BakeLimits) -> Result<(), BakeError> {
        limits.validate()?;
        limits.check_track_shape(self)?;
        self.validate()
    }

    /// Refuses reuse when the expected physical inputs are
    /// not the ones this track was baked from
    /// ([`STALE_TRACK`]). Camera-only edits never reach
    /// this check: they do not change the expected digest.
    pub fn validate_for_reuse(&self, expected_input_digest: &str) -> Result<(), BakeError> {
        self.validate()?;
        if !self.matches_inputs(expected_input_digest) {
            return Err(BakeError::at(
                STALE_TRACK,
                "the track was baked from different physical inputs (its input digest differs); re-bake instead of replaying a different action",
                "header.input_digest",
            ));
        }
        Ok(())
    }

    /// The stored sample at `index`, verbatim — the pure
    /// reading every other replay form is built on.
    /// Out of range is [`SAMPLE_OUT_OF_RANGE`].
    pub fn sample_exact(&self, index: u64) -> Result<ResolvedFrame, BakeError> {
        let sample = self.samples.get(index as usize).ok_or_else(|| {
            BakeError::at(
                SAMPLE_OUT_OF_RANGE,
                format!(
                    "sample index {index} is outside the stored {} samples",
                    self.samples.len()
                ),
                "index",
            )
        })?;
        Ok(exact_frame(sample))
    }

    /// Interpolated frame at track time `t` seconds:
    /// translation and velocities lerp, orientation slerps
    /// (sign-aligned, normalized — the SAI-075/085
    /// convention), between the two surrounding stored
    /// samples. At a stored sample time the stored values
    /// are returned verbatim. Outside
    /// `[0, duration]` is [`SAMPLE_OUT_OF_RANGE`]: never
    /// clamped, never extrapolated. Pure reading: this
    /// method takes no world and steps nothing.
    pub fn sample_at_seconds(&self, t: f64) -> Result<ResolvedFrame, BakeError> {
        if !t.is_finite() || t < 0.0 || t > self.duration_seconds() {
            return Err(BakeError::at(
                SAMPLE_OUT_OF_RANGE,
                format!(
                    "track time {t} s is outside the stored [0, {}] s",
                    self.duration_seconds()
                ),
                "time_seconds",
            ));
        }
        let dt = f64::from(self.header.dt_secs);
        let position = t / dt;
        let lo = position.floor() as usize;
        let frac = (position - lo as f64) as f32;
        if frac <= 0.0 || lo + 1 >= self.samples.len() {
            return Ok(exact_frame(&self.samples[lo.min(self.samples.len() - 1)]));
        }
        Ok(lerp_frame(
            &self.samples[lo],
            &self.samples[lo + 1],
            frac,
            t,
        ))
    }

    /// Frame a SAI-076 shot time mapping reads at local
    /// frame `local`, answered from stored samples only.
    ///
    /// The mapping's exact world position (SAI-076 keeps it
    /// rational; no clamp, no extrapolation) is addressed
    /// against the track's `[world_origin, world_origin +
    /// sample_count)` window: `Hold`/`Nearest` return the
    /// sampled stored frame verbatim; `Linear` interpolates
    /// between the surrounding stored samples at the exact
    /// fractional position. A freeze segment (rate 0)
    /// therefore returns the same stored frame for every
    /// local frame, slow motion walks the stored samples
    /// fractionally, and a reverse segment (negative rate)
    /// reads them in descending order — in every case by
    /// addressing, never by re-integrating. A local frame
    /// outside the mapping's segments, or a position the
    /// track does not hold, is [`SAMPLE_OUT_OF_RANGE`].
    /// The mapping is assumed film-validated (SAI-076
    /// validation stays the film's); this reader only
    /// addresses it, in any order, any number of times.
    pub fn sample_mapped(
        &self,
        mapping: &ShotTimeMapping,
        local: LocalFrame,
    ) -> Result<ResolvedFrame, BakeError> {
        let out_of_range = |what: &str| {
            BakeError::at(
                SAMPLE_OUT_OF_RANGE,
                format!(
                    "{what} is outside the stored world window [{}, {})",
                    self.header.world_origin,
                    self.header.world_origin as u64 + self.header.sample_count
                ),
                "local",
            )
        };
        match mapping.interpolation {
            FrameInterpolation::Linear => {
                let exact = mapping
                    .exact_at(local)
                    .ok_or_else(|| out_of_range("the local frame"))?;
                let position = exact.to_f64() - f64::from(self.header.world_origin);
                let last = self.samples.len().saturating_sub(1) as f64;
                if !position.is_finite() || position < 0.0 || position > last {
                    return Err(out_of_range("the exact world position"));
                }
                let lo = position.floor() as usize;
                let frac = (position - lo as f64) as f32;
                if frac <= 0.0 || lo + 1 >= self.samples.len() {
                    Ok(exact_frame(&self.samples[lo.min(self.samples.len() - 1)]))
                } else {
                    Ok(lerp_frame(
                        &self.samples[lo],
                        &self.samples[lo + 1],
                        frac,
                        position * f64::from(self.header.dt_secs),
                    ))
                }
            }
            FrameInterpolation::Hold | FrameInterpolation::Nearest => {
                let world = mapping
                    .sampled_at(local)
                    .ok_or_else(|| out_of_range("the local frame"))?;
                let index = u64::from(world.get())
                    .checked_sub(u64::from(self.header.world_origin))
                    .ok_or_else(|| out_of_range("the sampled world frame"))?;
                self.sample_exact(index)
            }
        }
    }

    /// Canonical JSON bytes of this track (the declared
    /// file form: one document per track). Kept for
    /// read-back and interchange callers; publication does
    /// not use it — `publish` streams the same bytes through
    /// a bounded counting writer instead (SAI-104), so the
    /// publish peak is the track plus a small serializer
    /// buffer, never the track plus its whole document.
    pub fn to_bytes(&self) -> Vec<u8> {
        serde_json::to_vec(self).expect("track serializes")
    }

    /// Exact length of [`MotionTrack::to_bytes`] without
    /// materializing the document (SAI-104): serializes
    /// through a counting discard sink, so the cost is the
    /// formatting pass only, with no document-sized buffer.
    fn serialized_len(&self) -> usize {
        let mut counter = BoundedWriter::new(std::io::sink(), usize::MAX);
        serde_json::to_writer(&mut counter, self).expect("track serializes");
        counter.written()
    }

    /// Bounded variant of [`MotionTrack::serialized_len`]
    /// (SAI-116): counts through a [`BoundedWriter`] capped
    /// at `budget` over a discard sink. Returns
    /// `(written, exceeded)`: when the document fits,
    /// `written` is the exact length and `exceeded` is
    /// false; when it crosses the budget, counting aborts
    /// at the budget (`written == budget`) and `exceeded`
    /// is true — the true length is never materialized or
    /// fully counted on the refusal path. The discard sink
    /// never errors, so a writer error here can only be
    /// the budget refusal.
    fn serialized_len_bounded(&self, budget: usize) -> (usize, bool) {
        let mut bounded = BoundedWriter::new(std::io::sink(), budget);
        let _ = serde_json::to_writer(&mut bounded, self);
        (bounded.written(), bounded.exceeded())
    }

    /// Reads a track from bytes under `limits`: rejects
    /// oversized input before parsing
    /// ([`BAKE_LIMIT_EXCEEDED`]), unparseable or truncated
    /// bytes as [`CORRUPT_TRACK`], a shape over the
    /// consumer's step/body/sample caps as
    /// [`BAKE_LIMIT_EXCEEDED`] (SAI-097: the same caps
    /// generation enforces), and any track failing
    /// [`MotionTrack::validate`] with that check's code.
    pub fn from_bytes(bytes: &[u8], limits: &BakeLimits) -> Result<Self, BakeError> {
        limits.validate()?;
        if bytes.len() > limits.max_track_bytes {
            return Err(BakeError::at(
                BAKE_LIMIT_EXCEEDED,
                format!(
                    "the track document is {} bytes and max_track_bytes is {}",
                    bytes.len(),
                    limits.max_track_bytes
                ),
                "bytes",
            ));
        }
        // Untrusted frontier (SAI-109): parse into the
        // private ingress mirror, never directly into
        // `MotionTrack` (which has no `Deserialize`
        // impl), and convert only after full validation
        // under the consumer's limits — so every track
        // that reaches a caller here is proven valid,
        // whatever the bytes claimed.
        let raw: RawMotionTrack = serde_json::from_slice(bytes).map_err(|err| {
            BakeError::at(
                CORRUPT_TRACK,
                format!("the track document does not parse (truncated or malformed): {err}"),
                "bytes",
            )
        })?;
        let track = MotionTrack {
            header: raw.header,
            samples: raw.samples,
        };
        track.validate_with_limits(limits)?;
        Ok(track)
    }

    /// Publishes this track at `destination` through the
    /// SAI-049 pattern (synced temporary + hard link): the
    /// destination appears complete or not at all, and a
    /// second publication to the same path is
    /// [`TRACK_ALREADY_EXISTS`] with the first track intact.
    /// The track needs no re-validation before
    /// publication (SAI-109): it was fully validated at
    /// construction (`sealed` / `from_bytes` are the only
    /// paths, and the fields are private), so a corrupt
    /// or semantically invalid track cannot be
    /// represented in memory at all — only the
    /// consumer's resource caps are re-checked here.
    /// Since SAI-103 this ordinary entry point applies
    /// [`BakeLimits::default`] — the same defaults ingress
    /// uses — so a track over the default shape or byte
    /// caps is refused with [`BAKE_LIMIT_EXCEEDED`] and
    /// nothing is written, exactly as a consumer loading
    /// it under the defaults would refuse it. Callers
    /// that need a different policy use
    /// [`MotionTrack::publish_with_limits`] explicitly.
    pub fn publish(&self, destination: &Path) -> Result<(), BakeError> {
        self.publish_inner(destination, &BakeLimits::default())
    }

    /// [`MotionTrack::publish`] under the consumer's
    /// limits (SAI-097): the track's step/body/sample
    /// shape is checked against `limits` before anything
    /// is written, and its serialized byte size is enforced
    /// while streaming into the synced temporary (SAI-104):
    /// a track over `max_track_bytes` aborts the write at
    /// the budget with [`BAKE_LIMIT_EXCEEDED`], having
    /// materialized at most the budget, and nothing is
    /// published — so a track this consumer would refuse
    /// to load is never published by it either.
    pub fn publish_with_limits(
        &self,
        destination: &Path,
        limits: &BakeLimits,
    ) -> Result<(), BakeError> {
        self.publish_inner(destination, limits)
    }

    fn publish_inner(&self, destination: &Path, limits: &BakeLimits) -> Result<(), BakeError> {
        limits.validate()?;
        limits.check_track_shape(self)?;
        // No `validate()` re-run (SAI-109): with private
        // fields and `sealed()` / `from_bytes` as the only
        // constructors, every `MotionTrack` value in
        // memory already passed full validation at
        // construction and cannot have changed since —
        // integrity and semantic validity hold by
        // construction. What remains call-specific is
        // the consumer's resource policy, checked just
        // above (shape caps here, the byte cap while
        // streaming below). Bytes arriving from outside
        // still validate fully at the `from_bytes` /
        // `load` frontier before any track exists.
        // Bounded streaming publication (SAI-104): the
        // canonical JSON streams straight into the synced
        // temporary through a counting writer capped at
        // `max_track_bytes`, so a track over the byte budget
        // aborts the write having materialized at most the
        // budget — in memory or on disk — instead of first
        // building the whole oversized document and only
        // then measuring it. The destination is linked only
        // after the whole document fits (the SAI-049
        // discipline is unchanged): an abort removes the
        // temporary and leaves the destination absent or,
        // when it already existed, byte-identical. Slack is
        // zero: the counting writer never accepts more than
        // the budget, so the abort point is exact.
        let budget = limits.max_track_bytes;
        let written = std::cell::Cell::new(0usize);
        let exceeded = std::cell::Cell::new(false);
        let result = crate::publish::publish_new(destination, |file| {
            // The counting writer stays outermost (the
            // budget decision is exact at acceptance); the
            // buffer below it only groups the serializer's
            // many small token writes into file-sized
            // chunks — accepted bytes still never exceed
            // the budget on disk.
            let mut bounded =
                BoundedWriter::new(std::io::BufWriter::with_capacity(64 * 1024, file), budget);
            let outcome: std::io::Result<()> = (|| {
                serde_json::to_writer(&mut bounded, self).map_err(|err| {
                    std::io::Error::other(format!(
                        "cannot serialize the track for publication: {err}"
                    ))
                })?;
                bounded.flush()
            })();
            written.set(bounded.written());
            exceeded.set(bounded.exceeded());
            outcome
        });
        match result {
            Ok(()) => Ok(()),
            Err(_) if exceeded.get() => Err(BakeError::at(
                BAKE_LIMIT_EXCEEDED,
                format!(
                    "the serialized track exceeds max_track_bytes of {budget} bytes \
                     (serialization aborted after {} bytes; nothing was published)",
                    written.get()
                ),
                "destination",
            )),
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => Err(BakeError::at(
                TRACK_ALREADY_EXISTS,
                format!("a track already occupies {}", destination.display()),
                "destination",
            )),
            Err(err) => Err(BakeError::at(
                INVALID_BAKE,
                format!(
                    "cannot publish the track to {}: {err}",
                    destination.display()
                ),
                "destination",
            )),
        }
    }

    /// Loads a published track from `destination` under
    /// `limits`. The file is opened once and read through
    /// a capped reader ([`read_bounded`], the SAI-039
    /// pattern): at most `max_track_bytes + 1` bytes are
    /// ever buffered, so a file grown (or swapped)
    /// between open and read is refused as
    /// [`BAKE_LIMIT_EXCEEDED`] instead of reserving
    /// unbounded memory — no metadata-then-read race
    /// (SAI-097). The buffered bytes then pass the full
    /// [`MotionTrack::from_bytes`] checks.
    pub fn load(destination: &Path, limits: &BakeLimits) -> Result<Self, BakeError> {
        limits.validate()?;
        let unreadable = |err: std::io::Error| {
            BakeError::at(
                CORRUPT_TRACK,
                format!("cannot read the track at {}: {err}", destination.display()),
                "destination",
            )
        };
        let mut file = std::fs::File::open(destination).map_err(unreadable)?;
        let bytes = read_bounded(&mut file, limits.max_track_bytes).map_err(unreadable)?;
        if bytes.len() > limits.max_track_bytes {
            return Err(BakeError::at(
                BAKE_LIMIT_EXCEEDED,
                format!(
                    "the track file exceeds max_track_bytes of {} bytes",
                    limits.max_track_bytes
                ),
                "destination",
            ));
        }
        Self::from_bytes(&bytes, limits)
    }
}

/// The two simultaneous bounds of a
/// [`MotionTrackStore`] (SAI-100): at most
/// `max_tracks` retained tracks and at most
/// `max_resident_bytes` of summed entry charges
/// ([`MotionTrackStore::resident_charge`]). Zero in
/// either bound admits nothing (the store refuses every
/// new track); that is a configuration, never a wrap or
/// an implicit infinity.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MotionTrackStoreLimits {
    /// Most tracks retained at once.
    pub max_tracks: usize,
    /// Most summed entry charge retained at once, in
    /// estimated resident bytes.
    pub max_resident_bytes: usize,
}

impl MotionTrackStoreLimits {
    /// Store limits of `max_tracks` tracks and
    /// `max_resident_bytes` charged resident bytes.
    pub fn new(max_tracks: usize, max_resident_bytes: usize) -> Self {
        Self {
            max_tracks,
            max_resident_bytes,
        }
    }
}

impl Default for MotionTrackStoreLimits {
    fn default() -> Self {
        Self {
            max_tracks: DEFAULT_MAX_TRACKS,
            max_resident_bytes: DEFAULT_MAX_STORE_RESIDENT_BYTES,
        }
    }
}

/// One stored track plus the charge accounted for it at
/// insertion (SAI-100). The charge is recorded, never
/// recomputed at eviction: a stored track cannot be
/// mutated through the store (`get_by_input` lends
/// `&MotionTrack`), so the recorded charge stays exact
/// for the store's whole accounting lifetime.
#[derive(Debug)]
struct StoredTrack {
    track: MotionTrack,
    charge_bytes: usize,
}

/// Per-entry bookkeeping allowance in
/// [`MotionTrackStore::resident_charge`] (SAI-100): the
/// FIFO queue's `String` slot plus an amortized
/// `BTreeMap` node share. An allowance, not an exact
/// count — map internals are not the store's contract;
/// the allowance errs on the charged side for the
/// node sizes `std` uses here.
const STORE_BOOKKEEPING_OVERHEAD_BYTES: usize = 64;

/// Bounded in-memory reuse store keyed by input digest:
/// the cache a renderer or a second camera consults before
/// paying for a bake. Camera-only edits hit because they
/// never change the key; any physical change misses and
/// the caller re-bakes. Insertion validates the track.
///
/// Two bounds bind simultaneously (SAI-100):
/// [`MotionTrackStoreLimits::max_tracks`] entries and
/// [`MotionTrackStoreLimits::max_resident_bytes`] of
/// summed entry charges. Admitting a track that would
/// breach either bound evicts oldest-inserted tracks
/// first (FIFO insertion order; a hit — by lookup or by
/// re-inserting the same input digest — does not
/// refresh position, because lookup takes `&self`).
/// The same insertion sequence therefore always evicts
/// the same tracks. A single track whose charge alone
/// exceeds the byte budget is refused with
/// [`TRACK_STORE_BYTE_BUDGET_EXCEEDED`] and nothing is
/// evicted; a zero track capacity refuses with
/// [`BAKE_LIMIT_EXCEEDED`] as before. Eviction only
/// drops the in-memory entry: a published on-disk track
/// is untouched and still loads. (Behavior change from
/// the pre-SAI-100 count-only store, whose full store
/// refused new tracks: declared here and in the task
/// report; the `new`/`with_default_capacity`
/// constructors keep their signatures and defaults
/// gain the byte bound on top.)
///
/// `MotionTrackStore::default()` is the deny-all store
/// (zero capacity, zero byte budget), as it was with
/// zero count capacity before SAI-100.
#[derive(Debug, Default)]
pub struct MotionTrackStore {
    tracks: BTreeMap<String, StoredTrack>,
    /// Input digests in first-insertion order; the FIFO
    /// eviction queue. Its length always equals
    /// `tracks.len()` and its charges sum to
    /// `resident_bytes` — every mutation path updates
    /// the three together.
    insertion_order: VecDeque<String>,
    /// Summed entry charges of retained tracks.
    resident_bytes: usize,
    capacity: usize,
    max_resident_bytes: usize,
}

impl MotionTrackStore {
    /// An empty store holding at most `capacity` tracks
    /// under the default byte budget
    /// ([`DEFAULT_MAX_STORE_RESIDENT_BYTES`]).
    pub fn new(capacity: usize) -> Self {
        Self::with_limits(MotionTrackStoreLimits {
            max_tracks: capacity,
            max_resident_bytes: DEFAULT_MAX_STORE_RESIDENT_BYTES,
        })
    }
    /// An empty store with the default limits
    /// ([`DEFAULT_MAX_TRACKS`] tracks and
    /// [`DEFAULT_MAX_STORE_RESIDENT_BYTES`] charged
    /// resident bytes).
    pub fn with_default_capacity() -> Self {
        Self::with_limits(MotionTrackStoreLimits::default())
    }
    /// An empty store under `limits` (SAI-100).
    pub fn with_limits(limits: MotionTrackStoreLimits) -> Self {
        Self {
            tracks: BTreeMap::new(),
            insertion_order: VecDeque::new(),
            resident_bytes: 0,
            capacity: limits.max_tracks,
            max_resident_bytes: limits.max_resident_bytes,
        }
    }
    /// An empty store of at most `capacity` tracks and
    /// at most `max_resident_bytes` charged resident
    /// bytes (SAI-100 convenience form of
    /// [`MotionTrackStore::with_limits`]).
    pub fn with_byte_budget(capacity: usize, max_resident_bytes: usize) -> Self {
        Self::with_limits(MotionTrackStoreLimits::new(capacity, max_resident_bytes))
    }
    /// The bounds this store admits under.
    pub fn limits(&self) -> MotionTrackStoreLimits {
        MotionTrackStoreLimits {
            max_tracks: self.capacity,
            max_resident_bytes: self.max_resident_bytes,
        }
    }
    /// Tracks currently stored.
    pub fn len(&self) -> usize {
        self.tracks.len()
    }
    /// Whether the store holds no track.
    pub fn is_empty(&self) -> bool {
        self.tracks.is_empty()
    }
    /// Capacity in tracks.
    pub fn capacity(&self) -> usize {
        self.capacity
    }
    /// Byte budget in charged resident bytes.
    pub fn max_resident_bytes(&self) -> usize {
        self.max_resident_bytes
    }
    /// Summed entry charges of the tracks currently
    /// retained (the accounted resident cost; never
    /// above [`MotionTrackStore::max_resident_bytes`]
    /// except when the budget itself is `usize::MAX`
    /// and saturating addition has stuck — see
    /// [`MotionTrackStore::resident_charge`]).
    pub fn resident_bytes(&self) -> usize {
        self.resident_bytes
    }
    /// The charge a track would be accounted at if
    /// stored (SAI-100): saturating
    /// `max(lean estimate, serialized size) + 2 × key
    /// length + bookkeeping allowance`, where the lean
    /// estimate is
    /// [`MotionTrack::estimated_resident_bytes`], the
    /// serialized size is the exact canonical JSON length
    /// counted through a discard sink without materializing
    /// the document (SAI-104; identical value to
    /// `track.to_bytes().len()`), the
    /// key term prices the two extra copies of the
    /// input digest the store keeps (the map key and
    /// the FIFO queue entry), and the allowance
    /// ([`STORE_BOOKKEEPING_OVERHEAD_BYTES`]) prices the
    /// queue slot and an amortized map node.
    ///
    /// Taking the larger of lean and serialized keeps
    /// the charge on the safe side of both figures: the
    /// lean estimate undercounts by capacity slack and
    /// allocator rounding (see its error bounds), and
    /// the serialized size is the document figure the
    /// ingress caps already use — for fixture-shaped
    /// tracks the serialized size dominates (≈1.7×
    /// lean), for short-numbered bodies the lean
    /// struct arrays dominate, and the maximum covers
    /// either at the cost of one serialization per
    /// insertion attempt: since SAI-116 insertion counts
    /// the serialized bytes once, bounded at
    /// `max_track_bytes`, and reuses that exact count
    /// here instead of serializing a second time. The
    /// charge bounds *retained* cost; the transient
    /// buffers of validating and serializing the incoming
    /// track itself are the caller's and are separately
    /// bounded at ingress by [`BakeLimits`].
    pub fn resident_charge(track: &MotionTrack) -> usize {
        Self::charge_with_serialized(track, track.serialized_len())
    }

    /// [`MotionTrackStore::resident_charge`] with the
    /// serialized length already counted (SAI-116): store
    /// insertion reuses the bounded byte-count pass that
    /// enforces `max_track_bytes`, so an admitted track is
    /// serialized exactly once per insertion attempt.
    fn charge_with_serialized(track: &MotionTrack, serialized: usize) -> usize {
        let lean = track.estimated_resident_bytes();
        let body = lean.max(serialized);
        let key_bytes = sat_mul(2, track.header.input_digest.len());
        sat_add(sat_add(body, key_bytes), STORE_BOOKKEEPING_OVERHEAD_BYTES)
    }
    /// The track baked from exactly these physical inputs,
    /// when stored — a cache hit. `None` is a miss: bake
    /// (and then [`MotionTrackStore::insert`]).
    pub fn get_by_input(&self, input_digest: &str) -> Option<&MotionTrack> {
        self.tracks.get(input_digest).map(|entry| &entry.track)
    }
    /// Stores `track` under its input digest and returns
    /// that digest. Re-inserting the same inputs is a hit,
    /// not an error: the stored track is kept (identical
    /// object, no growth, no eviction, no order refresh).
    /// Admitting a new track that would breach the count
    /// or byte bound evicts oldest-inserted tracks (FIFO)
    /// until it fits (SAI-100; pre-SAI-100 a full store
    /// refused instead). A zero-capacity store refuses
    /// with [`BAKE_LIMIT_EXCEEDED`]; a track whose charge
    /// alone exceeds the byte budget refuses with
    /// [`TRACK_STORE_BYTE_BUDGET_EXCEEDED`] and evicts
    /// nothing. Either refusal stores nothing new and
    /// leaves accounting untouched. Since SAI-103 this
    /// ordinary entry point applies
    /// [`BakeLimits::default`] — the same defaults ingress
    /// uses — so a track over the default caps is refused
    /// with [`BAKE_LIMIT_EXCEEDED`] before any hit, budget
    /// or eviction logic runs, and never causes an
    /// eviction. The serialized byte cap binds on a hit
    /// exactly as on a miss (SAI-116): re-inserting an
    /// already-stored digest under a policy whose
    /// `max_track_bytes` is below the incoming track's
    /// encoded length is refused with
    /// [`BAKE_LIMIT_EXCEEDED`] and the stored entry is
    /// preserved untouched. Callers that need a different
    /// policy use
    /// [`MotionTrackStore::insert_with_limits`] explicitly
    /// (SAI-097); the store budget is a second, distinct
    /// bound applied after the ingress caps, so a track
    /// can pass ingress and still be refused — or admitted
    /// by evicting — here. No integrity re-validation
    /// runs (SAI-109): the track was validated at
    /// construction and, its fields being private, cannot
    /// have been altered since; only the caps apply.
    pub fn insert(&mut self, track: MotionTrack) -> Result<String, BakeError> {
        self.insert_inner(track, &BakeLimits::default())
    }

    /// [`MotionTrackStore::insert`] under the consumer's
    /// limits (SAI-097): the track's step/body/sample
    /// shape is checked against `limits` and its
    /// serialized byte length is counted once, bounded
    /// at `max_track_bytes` (SAI-116), before the
    /// store's hit, budget and eviction logic run, so a
    /// track over this consumer's caps is never stored
    /// and never causes an eviction. A corrupt or
    /// semantically invalid track cannot reach this
    /// entry point at all (SAI-109): no such
    /// `MotionTrack` value can be constructed — bytes
    /// are refused at the `from_bytes` frontier instead.
    pub fn insert_with_limits(
        &mut self,
        track: MotionTrack,
        limits: &BakeLimits,
    ) -> Result<String, BakeError> {
        self.insert_inner(track, limits)
    }

    /// Drops the oldest-inserted entry and subtracts its
    /// recorded charge. Saturating subtraction keeps a
    /// (should-be-impossible) accounting drift from
    /// wrapping; the queue/map/charges invariant is
    /// maintained by every caller path here.
    fn evict_oldest(&mut self) {
        if let Some(oldest) = self.insertion_order.pop_front()
            && let Some(evicted) = self.tracks.remove(&oldest)
        {
            self.resident_bytes = self.resident_bytes.saturating_sub(evicted.charge_bytes);
        }
    }

    fn insert_inner(
        &mut self,
        track: MotionTrack,
        limits: &BakeLimits,
    ) -> Result<String, BakeError> {
        // Consumer caps only (SAI-109): as in
        // `publish_inner`, the incoming track is
        // sealed-by-construction, so the integrity and
        // semantic half of `validate_with_limits` would
        // re-prove what the only constructors already
        // proved; the shape half is call-specific and
        // stays.
        limits.validate()?;
        limits.check_track_shape(&track)?;
        // Serialized-byte cap (SAI-116), checked before
        // the hit test exactly like the shape caps above:
        // one bounded counting pass over a discard sink
        // (no second full buffer), aborted at
        // `max_track_bytes`. A hit under a tighter
        // consumer policy is refused here and the stored
        // entry — key, FIFO position and charge — is left
        // untouched, as is every other entry: refusal
        // precedes capacity, budget and eviction logic,
        // so nothing is evicted for a track this consumer
        // would refuse to load. The exact length of an
        // admitted track is reused for the resident
        // charge below (one serialization per insertion
        // attempt, hit or miss; the hit path keeps the
        // stored charge and discards the count).
        let serialized = limits.check_track_bytes(&track)?;
        let key = track.header.input_digest.clone();
        if self.tracks.contains_key(&key) {
            return Ok(key);
        }
        if self.capacity == 0 {
            return Err(BakeError::at(
                BAKE_LIMIT_EXCEEDED,
                "the track store capacity is 0 tracks and admits nothing",
                "store",
            ));
        }
        let charge = Self::charge_with_serialized(&track, serialized);
        if charge > self.max_resident_bytes {
            return Err(BakeError::at(
                TRACK_STORE_BYTE_BUDGET_EXCEEDED,
                format!(
                    "the track charges {charge} resident bytes and the store byte budget is {}",
                    self.max_resident_bytes
                ),
                "store",
            ));
        }
        // Evict FIFO until both bounds admit the new
        // entry. Terminates: capacity >= 1 and
        // charge <= budget, so the empty store admits.
        while !self.insertion_order.is_empty()
            && (self.tracks.len() >= self.capacity
                || sat_add(self.resident_bytes, charge) > self.max_resident_bytes)
        {
            self.evict_oldest();
        }
        debug_assert_eq!(self.insertion_order.len(), self.tracks.len());
        debug_assert!(self.tracks.len() < self.capacity);
        debug_assert!(sat_add(self.resident_bytes, charge) <= self.max_resident_bytes);
        self.resident_bytes = sat_add(self.resident_bytes, charge);
        self.insertion_order.push_back(key.clone());
        self.tracks.insert(
            key.clone(),
            StoredTrack {
                track,
                charge_bytes: charge,
            },
        );
        Ok(key)
    }
}
