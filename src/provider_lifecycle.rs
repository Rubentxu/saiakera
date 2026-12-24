//! Reuse of the existing provider lifecycle for optional
//! media environments (SAI-226, decision-009 proposed).
//!
//! SAI-214/215/216 already built a provider lifecycle for
//! the FFmpeg guide pair: discover candidates by probing
//! trusted names ([`crate::project::enumerate_provider_candidates_on`]),
//! plan read-only over data-only requirements
//! ([`crate::project::plan_tools_on`]), pin by explicit
//! adoption ([`crate::project::adopt_provider`]), verify a
//! locked pair verbatim
//! ([`crate::project::resolve_locked_provider_on`]), install
//! a managed bundle privately
//! ([`crate::guide::install_managed_provider`]), and plan /
//! apply / roll back a managed update with a capability-loss
//! diff ([`crate::guide::plan_managed_update`],
//! [`crate::guide::apply_managed_update`],
//! [`crate::guide::rollback_managed_update`]). SAI-226 does
//! not create a parallel registry or a second resolver: it
//! names the shared contract those operations already
//! follow, so a future optional Media provider (for
//! example a headless ComfyUI environment, SAI-225) is
//! driven through the same seams instead of a new tracker.
//!
//! Owner and seam per operation (concrete, SAI-226 AC1):
//!
//! | Operation | Owner today | Seam reused here |
//! |---|---|
//! | discover | `project` candidate scan over PATH with the bounded SAI-211 probe | [`ProviderAdapter::discover`] returns observed instances; [`FfmpegProviderAdapter`] delegates to the SAI-214 scan unchanged |
//! | plan (read-only) | `project::plan_tools_on` (SAI-214) and `guide::plan_managed_update` (SAI-216) | [`ProviderLifecycle::plan`] computes bounded actions, unknowns, space estimate and capability loss over `&self`: no writes, no requests |
//! | verify | `project::resolve_locked_provider_on` (identity-locked resolution) plus the managed profile probes (SAI-215/216) | [`ProviderAdapter::verify_instance`] re-observes one instance under its identity; the engine adds the generic checks (identity, provider, revocation, platform, required capabilities) |
//! | activate | `guide` managed commit under [`crate::jobs::MaintenanceGrant`] (SAI-215/216), binding new jobs through the pair digest (SAI-214/159) | [`ProviderLifecycle::activate`] requires the same maintenance grant and the reviewed plan digest, retains the previous generation, and names the jobs backend binding via [`ProviderLifecycle::jobs_backend_name`] ([`crate::jobs::provider_bound_backend_name`]) |
//! | rollback | `guide::rollback_managed_update` (SAI-216, offline, retained generations) | [`ProviderLifecycle::rollback`] re-activates a retained generation offline under the maintenance grant, refusing revoked or expired targets |
//!
//! Two vocabularies stay separate (doc-010): a
//! [`DesiredProfile`] is what a consumer *declares* (the
//! runtime profile); an [`ObservedInstance`] is what
//! discovery and verification *observed* (the runtime
//! instance). A verified instance is never the desired
//! profile restated: verification returns the
//! re-observed instance, and planning reports every
//! required capability the candidate did not observe as
//! an unknown instead of a silent pass.
//!
//! Scope honesty: the generation store of
//! [`ProviderLifecycle`] is in-memory and is the seam a
//! persistent adapter replaces; the on-disk managed store
//! remains the `guide` implementation for FFmpeg and is
//! not duplicated here. No ComfyUI installation, download
//! or execution adapter lives in this module (SAI-225).

use std::collections::{BTreeMap, BTreeSet};
use std::error::Error;
use std::ffi::OsString;
use std::fmt;

use serde::Serialize;

use crate::discovery::{CAPABILITY_FFPROBE, CAPABILITY_LIBX264};
use crate::jobs::{JobError, MaintenanceGrant};

/// Schema of a lifecycle plan (SAI-226).
pub const LIFECYCLE_PLAN_SCHEMA: &str = "saiakera.provider-lifecycle-plan.v1";
/// Schema of an activation receipt (SAI-226).
pub const LIFECYCLE_ACTIVATION_SCHEMA: &str = "saiakera.provider-lifecycle-activation.v1";
/// Schema of a rollback receipt (SAI-226).
pub const LIFECYCLE_ROLLBACK_SCHEMA: &str = "saiakera.provider-lifecycle-rollback.v1";
/// Stable code: the reviewed plan no longer matches the
/// current desired profile, generations or active selection.
pub const LIFECYCLE_PLAN_STALE: &str = "provider_plan_stale";
/// Stable code: activating the candidate would lose a
/// capability the desired profile requires.
pub const LIFECYCLE_CAPABILITY_LOST: &str = "provider_capability_lost";
/// Stable code: no observed generation carries that
/// instance identity.
pub const LIFECYCLE_INSTANCE_NOT_FOUND: &str = "provider_instance_not_found";
/// Stable code: the instance was revoked and is refused in
/// every direction (activate, verify, rollback).
pub const LIFECYCLE_INSTANCE_REVOKED: &str = "provider_instance_revoked";
/// Stable code: the instance expired before the reference
/// date and is refused.
pub const LIFECYCLE_INSTANCE_EXPIRED: &str = "provider_instance_expired";
/// Stable code: re-observation did not confirm the claimed
/// identity verbatim (no substitution is ever made).
pub const LIFECYCLE_VERIFY_FAILED: &str = "provider_verify_failed";
/// Stable code: the candidate stage exceeds the declared
/// space budget of the desired profile.
pub const LIFECYCLE_INSUFFICIENT_SPACE: &str = "provider_insufficient_space";
/// Stable code: no earlier retained generation exists to
/// roll back to.
pub const LIFECYCLE_NO_ROLLBACK_TARGET: &str = "provider_no_rollback_target";
/// Stable code: the request itself is malformed (empty
/// provider identity, mismatched provider, bad date).
pub const LIFECYCLE_INVALID_ARGUMENT: &str = "provider_invalid_argument";

/// Lifecycle error with a stable code. Grant refusals keep
/// the SAI-215/216 `permiso_denegado` code verbatim.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LifecycleError {
    /// Stable code, readable without interpreting human text.
    pub code: String,
    /// Explanation and next action for the operator.
    pub message: String,
}

impl LifecycleError {
    /// Builds an error with a stable code.
    pub fn new(code: &str, message: impl Into<String>) -> Self {
        Self {
            code: code.to_string(),
            message: message.into(),
        }
    }
}

impl fmt::Display for LifecycleError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

impl Error for LifecycleError {}

impl From<JobError> for LifecycleError {
    fn from(e: JobError) -> Self {
        Self {
            code: e.code.to_string(),
            message: e.message,
        }
    }
}

/// The desired profile: what a consumer declares it needs
/// (doc-010 *runtime profile*). It names a provider, a
/// target and the capabilities that must be observed;
/// it never claims any of them installed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DesiredProfile {
    /// Provider identity (`ffmpeg`, a future media id).
    pub provider_id: String,
    /// Target the provider serves (`guide.mp4` for FFmpeg).
    pub target: String,
    /// Capabilities that must be observed in an instance
    /// for verification to pass (registry names, for
    /// example `ffmpeg.libx264`).
    pub required_capabilities: Vec<String>,
    /// Platform constraint, when declared; an instance on
    /// another platform never verifies against it.
    pub platform: Option<String>,
    /// Expanded-size budget in bytes for staging a
    /// candidate; `None` is unbounded (still reported).
    pub space_budget_bytes: Option<u64>,
}

impl DesiredProfile {
    /// The FFmpeg guide desired profile (SAI-214): the
    /// fixed guide pair requirement, expressed through the
    /// shared capability registry. The encoder itself
    /// stays owned by [`crate::project::GuideProviderProfile`];
    /// this projection only names its required capability.
    pub fn ffmpeg_guide() -> Self {
        Self {
            provider_id: "ffmpeg".to_string(),
            target: crate::project::GUIDE_TARGET.to_string(),
            required_capabilities: vec![CAPABILITY_LIBX264.to_string()],
            platform: None,
            space_budget_bytes: None,
        }
    }

    /// The ComfyUI dependency desired profile (SAI-230):
    /// a captured native `uv.lock` must be observable
    /// under its referenced identity. The aggregate lock
    /// itself stays owned by
    /// [`crate::media_deps::ComfyRuntimeLock`]; this
    /// projection only names the required capability, so
    /// generic plan/verify refuse a lock that cannot show
    /// a captured native lock.
    pub fn comfy_deps() -> Self {
        Self {
            provider_id: "comfy-deps".to_string(),
            target: "comfy-runtime".to_string(),
            required_capabilities: vec!["python.lock_captured".to_string()],
            platform: None,
            space_budget_bytes: None,
        }
    }

    /// The privately installed ComfyUI desired profile
    /// (SAI-232): a retained runtime whose staged probe
    /// verified the real node catalog. The store and
    /// manifests stay owned by
    /// [`crate::media_install`]; this projection only
    /// names the required capability, so generic
    /// plan/verify refuse a runtime that cannot show a
    /// verified catalog.
    pub fn comfy_runtime() -> Self {
        Self {
            provider_id: "comfy-ui".to_string(),
            target: "comfy-runtime".to_string(),
            required_capabilities: vec!["comfy.catalog_verified".to_string()],
            platform: None,
            space_budget_bytes: None,
        }
    }

    /// The creative model-profile desired profile
    /// (SAI-235): a pinned profile whose recorded
    /// resolution verified every model identity against
    /// the shared store. The manifest and its resolution
    /// stay owned by [`crate::media_models`]; this
    /// projection only names the required capability, so
    /// generic plan/verify refuse a profile that cannot
    /// show a verified resolution.
    pub fn creative_model_profile() -> Self {
        Self {
            provider_id: "comfy-model-profile".to_string(),
            target: "comfy-runtime".to_string(),
            required_capabilities: vec!["model.profile_verified".to_string()],
            platform: None,
            space_budget_bytes: None,
        }
    }

    /// Blake3 of the canonical desired profile: the
    /// fingerprint plan digests and stale checks bind.
    pub fn profile_digest(&self) -> String {
        canonical_digest(&serde_json::json!({
            "provider_id": self.provider_id,
            "target": self.target,
            "required_capabilities": sorted(&self.required_capabilities),
            "platform": self.platform,
            "space_budget_bytes": self.space_budget_bytes,
        }))
    }
}

/// One observed installation (doc-010 *runtime instance*):
/// what discovery or verification actually saw, under an
/// immutable identity. Declared and observed are never
/// conflated: an instance carries only observed facts,
/// including honestly-empty ones (`unknown` license, zero
/// size) that planning surfaces as unknowns.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ObservedInstance {
    /// Provider identity this instance belongs to.
    pub provider_id: String,
    /// Immutable instance identity: a content digest for
    /// digest-addressed providers (the FFmpeg pair digest
    /// for [`FfmpegProviderAdapter`]), an adapter-minted
    /// stable id otherwise.
    pub instance_id: String,
    /// Observed version identity (version line for FFmpeg).
    pub version: String,
    /// Observed platform identity; empty when unobserved.
    pub platform: String,
    /// Capabilities conclusively observed in this instance.
    pub capabilities: Vec<String>,
    /// Observed expanded size in bytes; zero is reported
    /// as a space unknown by planning, never invented.
    pub size_bytes: u64,
    /// Observed origin (`system`, `user-local`, `managed`,
    /// or an adapter-declared equivalent).
    pub origin: String,
    /// Observed ownership class (`system` or `user`).
    pub ownership: String,
    /// License text as observed (`unknown` when the
    /// provider names none, like SAI-214).
    pub license: String,
    /// Whether this instance was revoked; revoked instances
    /// are refused in every direction.
    pub revoked: bool,
    /// Expiry date (`YYYY-MM-DD`, inclusive) when the
    /// provider declares one.
    pub expires_on: Option<String>,
}

impl ObservedInstance {
    /// Whether `capability` was conclusively observed.
    pub fn has_capability(&self, capability: &str) -> bool {
        self.capabilities.iter().any(|c| c == capability)
    }

    /// Whether the instance is expired at `today`
    /// (`YYYY-MM-DD` string comparison is chronological).
    pub fn is_expired(&self, today: &str) -> bool {
        self.expires_on
            .as_deref()
            .is_some_and(|expires| expires < today)
    }
}

fn sorted(values: &[String]) -> Vec<String> {
    let mut owned: Vec<String> = values.to_vec();
    owned.sort();
    owned.dedup();
    owned
}

fn canonical_digest(value: &serde_json::Value) -> String {
    blake3::hash(value.to_string().as_bytes())
        .to_hex()
        .to_string()
}

/// Capability diff between an active instance and a
/// candidate, in the shared required/optional vocabulary
/// (SAI-234: the one diff implementation behind
/// [`ProviderLifecycle::plan`] and the ComfyUI managed
/// update gate in `media_update`; SAI-248: also the
/// FFmpeg managed update gate in `guide`, fed with the
/// union of `Required` capability edges as its required
/// set; SAI-258: the `guide` gate now calls
/// [`capability_diff_against`] with its present-capability
/// sets directly, without projecting them onto a dummy
/// [`ObservedInstance`] the diff never reads beyond
/// `capabilities`). The required set is the caller's declaration:
/// the FFmpeg managed gate deliberately requires more
/// than the single-profile
/// [`DesiredProfile::ffmpeg_guide`] (it also promises
/// the rgb-master and narration profiles), while the
/// ComfyUI gate requires its runtime profile.
/// A lost capability the
/// desired profile requires is `lost_required` (activation
/// refuses); every other loss is `lost_optional` (reported,
/// never blocking). `None` current means first activation:
/// nothing can be lost.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct CapabilityDiff {
    /// Capabilities observed in the candidate but not in
    /// the current active instance.
    pub gained_capabilities: Vec<String>,
    /// Capabilities observed in the current active
    /// instance but not in the candidate.
    pub lost_capabilities: Vec<String>,
    /// Lost capabilities the desired profile requires.
    pub lost_required_capabilities: Vec<String>,
    /// Lost capabilities the desired profile does not
    /// require.
    pub lost_optional_capabilities: Vec<String>,
}

/// Computes the capability diff of activating
/// `candidate_observed` over `current_observed` (or over
/// nothing) against the `required` capability set: gained,
/// lost, lost-required and lost-optional, each sorted and
/// deduplicated. This is the minimal shared entry
/// (SAI-258): it takes exactly the capability sets the
/// classification reads — the current and candidate
/// *observed* sets and the caller's *required* set, all
/// registry capability names as [`String`] slices, the
/// same vocabulary `ObservedInstance::capabilities` and
/// `DesiredProfile::required_capabilities` already use.
/// `None` current means first activation: nothing can be
/// lost. Declared requirements never count as observed.
pub fn capability_diff_against(
    current_observed: Option<&[String]>,
    candidate_observed: &[String],
    required: &[String],
) -> CapabilityDiff {
    let current_caps: BTreeSet<&str> = current_observed
        .map(|caps| caps.iter().map(String::as_str).collect())
        .unwrap_or_default();
    let candidate_caps: BTreeSet<&str> = candidate_observed.iter().map(String::as_str).collect();
    let gained_capabilities: Vec<String> = candidate_caps
        .difference(&current_caps)
        .map(|c| c.to_string())
        .collect();
    let lost_capabilities: Vec<String> = current_caps
        .difference(&candidate_caps)
        .map(|c| c.to_string())
        .collect();
    let lost_required_capabilities: Vec<String> = lost_capabilities
        .iter()
        .filter(|c| required.contains(c))
        .cloned()
        .collect();
    let lost_optional_capabilities: Vec<String> = lost_capabilities
        .iter()
        .filter(|c| !required.contains(c))
        .cloned()
        .collect();
    CapabilityDiff {
        gained_capabilities,
        lost_capabilities,
        lost_required_capabilities,
        lost_optional_capabilities,
    }
}

/// Computes the capability diff of activating `candidate`
/// over `current` (or over nothing) against `desired`.
/// Pure set algebra over observed capabilities, sorted;
/// declared requirements never count as observed. This is
/// the instance-level entry for callers holding real
/// [`ObservedInstance`]s and a [`DesiredProfile`]; it
/// delegates to [`capability_diff_against`] over their
/// capability sets, so both entries classify identically.
pub fn capability_diff(
    current: Option<&ObservedInstance>,
    candidate: &ObservedInstance,
    desired: &DesiredProfile,
) -> CapabilityDiff {
    capability_diff_against(
        current.map(|c| c.capabilities.as_slice()),
        &candidate.capabilities,
        &desired.required_capabilities,
    )
}

/// The provider-specific seam. An adapter knows how to
/// *observe* its provider (discover) and how to
/// *re-observe one claimed instance under its identity*
/// (verify); it knows nothing about planning, activation
/// order, grants or rollback, which the shared engine
/// owns once for every provider. Verification must never
/// substitute another instance: a mismatch is an error,
/// exactly like the SAI-214 locked resolution.
pub trait ProviderAdapter {
    /// Provider identity (`ffmpeg`, a future media id).
    fn provider_id(&self) -> &str;
    /// Observes every candidate instance for `desired`.
    /// Discovery launches no project code and downloads
    /// nothing; whether it may probe is the adapter's
    /// contract (the FFmpeg adapter only probes trusted
    /// `ffmpeg`/`ffprobe` names through SAI-211).
    fn discover(&self, desired: &DesiredProfile) -> Vec<ObservedInstance>;
    /// Re-observes the instance claiming `instance_id`
    /// under that exact identity and returns the fresh
    /// observation. Returning a different instance, or
    /// succeeding on absence, breaks the contract.
    fn verify_instance(
        &self,
        desired: &DesiredProfile,
        instance: &ObservedInstance,
    ) -> Result<ObservedInstance, LifecycleError>;
}

/// One bounded proposed effect of a plan: stage, verify,
/// switch or retain, with the bytes staging it needs.
/// Plans propose at most these four kinds, in this order,
/// so an operator reviews the whole transaction before
/// any grant is spent.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct LifecycleAction {
    /// Action kind (`stage_candidate`, `verify_candidate`,
    /// `switch_active`, `retain_previous`, or
    /// `confirm_active` when nothing would change).
    pub kind: &'static str,
    /// Human-readable detail of this bounded step.
    pub detail: String,
    /// Bytes this step stages (only staging is nonzero).
    pub space_bytes: u64,
}

/// Work counters proving what a plan or activation did
/// not do: planning is read-only by construction
/// (`&self` receiver), and every counter is reported
/// instead of implied.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct LifecycleCounters {
    /// Instances the last discovery observed.
    pub discovered: usize,
    /// Requests made to any source: always zero here.
    /// Fetching is a staging concern of the persistent
    /// store (SAI-215), never of this contract.
    pub requests_made: u32,
    /// Mutations this call committed (generation record,
    /// active switch, history append). Zero for plans.
    pub writes: u32,
    /// Project world samples rendered: always zero; no
    /// lifecycle path renders a project frame.
    pub new_world_samples: u64,
}

/// The read-only lifecycle plan (SAI-226 AC3): bounded
/// actions, unknowns, a space estimate and the capability
/// loss/required-loss diff, plus the `plan_digest` an
/// activation must present unchanged. Computing it
/// writes nothing and makes no request.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct LifecyclePlan {
    /// Report schema (`saiakera.provider-lifecycle-plan.v1`).
    pub schema: &'static str,
    /// Provider identity the plan serves.
    pub provider_id: String,
    /// Target the plan serves.
    pub target: String,
    /// Always true: planning never writes.
    pub read_only: bool,
    /// Always false: planning never touches a network.
    pub network: bool,
    /// Fingerprint of the desired profile planned against.
    pub desired_profile_digest: String,
    /// Active instance before activation, when any.
    pub current_instance_id: Option<String>,
    /// Candidate instance the plan would activate.
    pub candidate_instance_id: String,
    /// Bounded proposed effects, in execution order.
    pub actions: Vec<LifecycleAction>,
    /// What could not be observed or decided from the
    /// evidence at hand (unobserved required capability,
    /// unknown license, zero observed size).
    pub unknowns: Vec<String>,
    /// Bytes an activation would stage for the candidate
    /// (zero when the candidate is already retained).
    pub space_estimate_bytes: u64,
    /// Capabilities observed in the candidate but not in
    /// the current active instance.
    pub gained_capabilities: Vec<String>,
    /// Capabilities observed in the current active
    /// instance but not in the candidate.
    pub lost_capabilities: Vec<String>,
    /// Lost capabilities the desired profile requires;
    /// activation refuses while this is non-empty.
    pub lost_required_capabilities: Vec<String>,
    /// Digest over desired profile, current and candidate
    /// identities and their capability sets: what
    /// activation re-derives and compares.
    pub plan_digest: String,
    /// Observed work counters (writes and requests zero).
    pub counters: LifecycleCounters,
}

/// Successful activation receipt: the previous instance
/// it replaces (retained, never deleted) and the active
/// instance subsequent jobs bind to.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ActivationReceipt {
    /// Report schema (`saiakera.provider-lifecycle-activation.v1`).
    pub schema: &'static str,
    /// Provider identity activated.
    pub provider_id: String,
    /// Instance replaced, when any; it stays retained as
    /// a generation so bound jobs and rollback keep
    /// resolving it verbatim.
    pub previous_instance_id: Option<String>,
    /// Newly active instance identity.
    pub active_instance_id: String,
    /// The reviewed plan this activation discharged.
    pub plan_digest: String,
    /// Observed work counters.
    pub counters: LifecycleCounters,
}

/// Successful rollback receipt: offline by construction
/// (zero requests), naming the restored generation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct RollbackReceipt {
    /// Report schema (`saiakera.provider-lifecycle-rollback.v1`).
    pub schema: &'static str,
    /// Provider identity rolled back.
    pub provider_id: String,
    /// Instance active before the rollback, when any.
    pub from_instance_id: Option<String>,
    /// Instance restored.
    pub to_instance_id: String,
    /// Requests made: rollback is offline, always zero.
    pub requests_made: u32,
    /// Project world samples rendered: always zero.
    pub new_world_samples: u64,
    /// Observed work counters.
    pub counters: LifecycleCounters,
}

/// The shared lifecycle engine over one adapter and an
/// in-memory generation store. Generations are retained
/// forever within a store's life (activation never
/// deletes the previous instance), mirroring the SAI-216
/// rule that a job bound to the old pair keeps resolving
/// it while new jobs bind the new one. A persistent
/// adapter replaces this store; the transaction order
/// (plan, grant + digest check, verify, switch, retain,
/// history) is the contract and does not change.
pub struct ProviderLifecycle<A: ProviderAdapter> {
    adapter: A,
    generations: BTreeMap<String, ObservedInstance>,
    active: Option<String>,
    history: Vec<String>,
    discovered: usize,
}

impl<A: ProviderAdapter> ProviderLifecycle<A> {
    /// An empty lifecycle over `adapter`: no generations,
    /// no active instance, no history.
    pub fn new(adapter: A) -> Self {
        Self {
            adapter,
            generations: BTreeMap::new(),
            active: None,
            history: Vec::new(),
            discovered: 0,
        }
    }

    /// The adapter this lifecycle drives.
    pub fn adapter(&self) -> &A {
        &self.adapter
    }

    /// Discovers candidate instances through the adapter
    /// and records each observation as a retained
    /// generation under its immutable identity. Returns
    /// the observations in discovery order. Recording an
    /// observation is not activation: nothing becomes
    /// active without [`Self::activate`].
    pub fn discover(&mut self, desired: &DesiredProfile) -> Vec<ObservedInstance> {
        let observed = self.adapter.discover(desired);
        self.discovered = observed.len();
        for instance in &observed {
            self.generations
                .insert(instance.instance_id.clone(), instance.clone());
        }
        observed
    }

    /// The observed instance under `instance_id`, when a
    /// generation carries it.
    pub fn instance(&self, instance_id: &str) -> Option<&ObservedInstance> {
        self.generations.get(instance_id)
    }

    /// Number of retained generations (never shrinks on
    /// activation or rollback).
    pub fn generation_count(&self) -> usize {
        self.generations.len()
    }

    /// Activation history in order, last entry active.
    pub fn history(&self) -> &[String] {
        &self.history
    }

    /// The currently active observed instance, when any.
    /// This is an observation, never a desired profile:
    /// it changes only through activate/rollback.
    pub fn active_instance(&self) -> Option<&ObservedInstance> {
        self.active.as_ref().and_then(|id| self.generations.get(id))
    }

    fn known_instance(&self, instance_id: &str) -> Result<&ObservedInstance, LifecycleError> {
        self.generations.get(instance_id).ok_or_else(|| {
            LifecycleError::new(
                LIFECYCLE_INSTANCE_NOT_FOUND,
                format!(
                    "no observed generation carries instance `{instance_id}` for provider `{}`; \
                     run discovery first and name an observed identity — nothing was substituted",
                    self.adapter.provider_id()
                ),
            )
        })
    }

    /// Read-only plan (AC3): bounded actions, unknowns,
    /// space estimate and capability loss for activating
    /// `candidate_instance_id` against `desired`. Takes
    /// `&self`, mutates nothing and makes no request;
    /// the counters report both zeroes.
    pub fn plan(
        &self,
        desired: &DesiredProfile,
        candidate_instance_id: &str,
    ) -> Result<LifecyclePlan, LifecycleError> {
        if desired.provider_id != self.adapter.provider_id() {
            return Err(LifecycleError::new(
                LIFECYCLE_INVALID_ARGUMENT,
                format!(
                    "desired provider `{}` does not match this lifecycle's provider `{}`; \
                     a profile is never silently retargeted",
                    desired.provider_id,
                    self.adapter.provider_id()
                ),
            ));
        }
        if candidate_instance_id.is_empty() {
            return Err(LifecycleError::new(
                LIFECYCLE_INVALID_ARGUMENT,
                "candidate instance identity must not be empty",
            ));
        }
        let candidate = self.known_instance(candidate_instance_id)?;
        let current = self.active_instance();
        let diff = capability_diff(current, candidate, desired);
        let gained = diff.gained_capabilities;
        let lost = diff.lost_capabilities;
        let lost_required = diff.lost_required_capabilities;

        let already_active = current.is_some_and(|c| c.instance_id == candidate.instance_id);
        let space_estimate = if already_active {
            0
        } else {
            candidate.size_bytes
        };
        let mut actions = Vec::new();
        if already_active {
            actions.push(LifecycleAction {
                kind: "confirm_active",
                detail: format!(
                    "instance `{candidate_instance_id}` is already active; no switch would occur"
                ),
                space_bytes: 0,
            });
        } else {
            actions.push(LifecycleAction {
                kind: "stage_candidate",
                detail: format!(
                    "stage candidate `{candidate_instance_id}` ({} bytes observed)",
                    candidate.size_bytes
                ),
                space_bytes: candidate.size_bytes,
            });
            actions.push(LifecycleAction {
                kind: "verify_candidate",
                detail: "re-observe the candidate under its identity and check the desired profile"
                    .to_string(),
                space_bytes: 0,
            });
            actions.push(LifecycleAction {
                kind: "switch_active",
                detail: "switch the active selection to the verified candidate".to_string(),
                space_bytes: 0,
            });
            if current.is_some() {
                actions.push(LifecycleAction {
                    kind: "retain_previous",
                    detail: "retain the previous generation for bound jobs and rollback"
                        .to_string(),
                    space_bytes: 0,
                });
            }
        }

        let mut unknowns: Vec<String> = Vec::new();
        for capability in &desired.required_capabilities {
            if !candidate.has_capability(capability) {
                unknowns.push(format!(
                    "required capability `{capability}` was not observed in candidate `{candidate_instance_id}`"
                ));
            }
        }
        if candidate.license == "unknown" {
            unknowns.push(format!(
                "candidate `{candidate_instance_id}` license is unobserved (`unknown`)"
            ));
        }
        if candidate.size_bytes == 0 {
            unknowns.push(format!(
                "candidate `{candidate_instance_id}` size is unobserved (0 bytes); the space estimate cannot be trusted"
            ));
        }
        if candidate.platform.is_empty() {
            unknowns.push(format!(
                "candidate `{candidate_instance_id}` platform is unobserved"
            ));
        }

        let plan_digest = canonical_digest(&serde_json::json!({
            "desired_profile_digest": desired.profile_digest(),
            "current_instance_id": self.active,
            "candidate_instance_id": candidate.instance_id,
            "candidate_capabilities": sorted(&candidate.capabilities),
            "current_capabilities": current
                .map(|c| sorted(&c.capabilities))
                .unwrap_or_default(),
            "lost_required_capabilities": lost_required,
        }));

        Ok(LifecyclePlan {
            schema: LIFECYCLE_PLAN_SCHEMA,
            provider_id: desired.provider_id.clone(),
            target: desired.target.clone(),
            read_only: true,
            network: false,
            desired_profile_digest: desired.profile_digest(),
            current_instance_id: self.active.clone(),
            candidate_instance_id: candidate.instance_id.clone(),
            actions,
            unknowns,
            space_estimate_bytes: space_estimate,
            gained_capabilities: gained,
            lost_capabilities: lost,
            lost_required_capabilities: lost_required,
            plan_digest,
            counters: LifecycleCounters {
                discovered: self.discovered,
                requests_made: 0,
                writes: 0,
                new_world_samples: 0,
            },
        })
    }

    /// Verifies one retained generation: the adapter
    /// re-observes it under its identity, then the generic
    /// checks run (provider match, revocation, required
    /// platform, required capabilities). Returns the fresh
    /// observation; the stored generation is refreshed
    /// only by activation. Verification alone never
    /// activates anything.
    pub fn verify(
        &self,
        desired: &DesiredProfile,
        instance_id: &str,
    ) -> Result<ObservedInstance, LifecycleError> {
        let claimed = self.known_instance(instance_id)?.clone();
        let fresh = self.adapter.verify_instance(desired, &claimed)?;
        if fresh.instance_id != claimed.instance_id {
            return Err(LifecycleError::new(
                LIFECYCLE_VERIFY_FAILED,
                format!(
                    "verification of `{instance_id}` returned a different instance `{}`; \
                     substitution is refused",
                    fresh.instance_id
                ),
            ));
        }
        if fresh.provider_id != desired.provider_id {
            return Err(LifecycleError::new(
                LIFECYCLE_VERIFY_FAILED,
                format!(
                    "instance `{instance_id}` belongs to provider `{}`; desired provider is `{}`",
                    fresh.provider_id, desired.provider_id
                ),
            ));
        }
        if fresh.revoked {
            return Err(LifecycleError::new(
                LIFECYCLE_INSTANCE_REVOKED,
                format!(
                    "instance `{instance_id}` is revoked; restore a trusted generation or re-discover an approved candidate"
                ),
            ));
        }
        if let Some(wanted) = &desired.platform
            && fresh.platform != *wanted
        {
            return Err(LifecycleError::new(
                LIFECYCLE_VERIFY_FAILED,
                format!(
                    "instance `{instance_id}` platform `{}` does not match desired platform `{wanted}`",
                    fresh.platform
                ),
            ));
        }
        let missing: Vec<&String> = desired
            .required_capabilities
            .iter()
            .filter(|c| !fresh.has_capability(c))
            .collect();
        if !missing.is_empty() {
            return Err(LifecycleError::new(
                LIFECYCLE_VERIFY_FAILED,
                format!(
                    "instance `{instance_id}` does not satisfy the desired profile; \
                     unobserved required capabilities: {}",
                    missing
                        .iter()
                        .map(|c| c.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
            ));
        }
        Ok(fresh)
    }

    /// Activates a previously planned candidate (AC2):
    /// requires the maintenance grant and the exact
    /// reviewed `plan_digest` over unchanged inputs,
    /// refuses a lost required capability, a stale plan
    /// and an over-budget stage, verifies the candidate,
    /// then switches active, retains the previous
    /// generation and appends history. On any refusal
    /// the active selection is untouched.
    pub fn activate(
        &mut self,
        desired: &DesiredProfile,
        candidate_instance_id: &str,
        plan_digest: &str,
        grant: &MaintenanceGrant,
    ) -> Result<ActivationReceipt, LifecycleError> {
        grant.require_maintenance()?;
        let plan = self.plan(desired, candidate_instance_id)?;
        if plan.plan_digest != plan_digest {
            return Err(LifecycleError::new(
                LIFECYCLE_PLAN_STALE,
                format!(
                    "plan digest `{plan_digest}` does not match the current plan `{}`; \
                     re-run read-only planning and review the new digest before activating",
                    plan.plan_digest
                ),
            ));
        }
        if !plan.lost_required_capabilities.is_empty() {
            return Err(LifecycleError::new(
                LIFECYCLE_CAPABILITY_LOST,
                format!(
                    "activating `{candidate_instance_id}` would lose required capabilities ({}); \
                     the current instance stays active",
                    plan.lost_required_capabilities.join(", ")
                ),
            ));
        }
        if let Some(budget) = desired.space_budget_bytes
            && plan.space_estimate_bytes > budget
        {
            return Err(LifecycleError::new(
                LIFECYCLE_INSUFFICIENT_SPACE,
                format!(
                    "staging `{candidate_instance_id}` needs {} observed bytes, over the {} byte budget; \
                     nothing was staged",
                    plan.space_estimate_bytes, budget
                ),
            ));
        }
        let fresh = self.verify(desired, candidate_instance_id)?;
        self.generations
            .insert(fresh.instance_id.clone(), fresh.clone());
        let previous = self.active.clone();
        self.active = Some(fresh.instance_id.clone());
        if previous.as_deref() != Some(fresh.instance_id.as_str()) {
            self.history.push(fresh.instance_id.clone());
        }
        Ok(ActivationReceipt {
            schema: LIFECYCLE_ACTIVATION_SCHEMA,
            provider_id: desired.provider_id.clone(),
            previous_instance_id: previous,
            active_instance_id: fresh.instance_id,
            plan_digest: plan.plan_digest,
            counters: LifecycleCounters {
                discovered: self.discovered,
                requests_made: 0,
                writes: 3,
                new_world_samples: 0,
            },
        })
    }

    /// Rolls back to a retained generation, fully
    /// offline (AC2): `to_instance_id` when named, else
    /// the most recent history entry that is not active.
    /// Requires the maintenance grant; a revoked or
    /// expired-at-`today` target is refused with the
    /// active selection untouched. The generation rolled
    /// away from stays retained.
    pub fn rollback(
        &mut self,
        to_instance_id: Option<&str>,
        grant: &MaintenanceGrant,
        today: &str,
    ) -> Result<RollbackReceipt, LifecycleError> {
        grant.require_maintenance()?;
        if !crate::calendar::is_valid_date(today) {
            return Err(LifecycleError::new(
                LIFECYCLE_INVALID_ARGUMENT,
                format!("today `{today}` is not a YYYY-MM-DD date"),
            ));
        }
        let target_id = match to_instance_id {
            Some(id) => id.to_string(),
            None => self
                .history
                .iter()
                .rev()
                .find(|id| Some((*id).as_str()) != self.active.as_deref())
                .cloned()
                .ok_or_else(|| {
                    LifecycleError::new(
                        LIFECYCLE_NO_ROLLBACK_TARGET,
                        "no earlier retained generation exists in history; \
                     activate a candidate first or name an explicit retained instance",
                    )
                })?,
        };
        let target = self.known_instance(&target_id)?.clone();
        if target.revoked {
            return Err(LifecycleError::new(
                LIFECYCLE_INSTANCE_REVOKED,
                format!(
                    "rollback target `{target_id}` is revoked and refused; \
                     keep the current instance active and restore a trusted generation instead"
                ),
            ));
        }
        if target.is_expired(today) {
            return Err(LifecycleError::new(
                LIFECYCLE_INSTANCE_EXPIRED,
                format!(
                    "rollback target `{target_id}` expired on {}; re-validate or re-install it before rolling back",
                    target.expires_on.as_deref().unwrap_or_default()
                ),
            ));
        }
        let from = self.active.clone();
        self.active = Some(target_id.clone());
        self.history.push(target_id.clone());
        Ok(RollbackReceipt {
            schema: LIFECYCLE_ROLLBACK_SCHEMA,
            provider_id: self.adapter.provider_id().to_string(),
            from_instance_id: from,
            to_instance_id: target_id,
            requests_made: 0,
            new_world_samples: 0,
            counters: LifecycleCounters {
                discovered: self.discovered,
                requests_made: 0,
                writes: 2,
                new_world_samples: 0,
            },
        })
    }

    /// Mints the jobs backend name binding new work to
    /// the active instance (SAI-214/159 seam): the active
    /// `instance_id` as the pair digest and `desired`'s
    /// profile digest, through the one
    /// [`crate::jobs::provider_bound_backend_name`]. A
    /// later activation mints a different name for new
    /// jobs while jobs already bound keep their name.
    pub fn jobs_backend_name(
        &self,
        base: &str,
        desired: &DesiredProfile,
    ) -> Result<String, JobError> {
        let active = self.active_instance().ok_or_else(|| JobError {
            code: crate::jobs::INVALID_ARGUMENT,
            message: "no active provider instance to bind a job backend to".to_string(),
            path: None,
        })?;
        crate::jobs::provider_bound_backend_name(
            base,
            &active.instance_id,
            &desired.profile_digest(),
        )
    }
}

/// The existing FFmpeg provider behind the shared seam
/// (SAI-226 AC2: behavior unchanged). Discovery delegates
/// verbatim to the SAI-214 candidate scan over an explicit
/// PATH value; verification re-runs that scan and accepts
/// only the same pair digest (the same rule as
/// [`crate::project::resolve_locked_provider_on`], without
/// a lock file). Managed activation and rollback for
/// FFmpeg stay owned by `guide` (SAI-215/216) and are not
/// reimplemented here.
pub struct FfmpegProviderAdapter {
    path_var: OsString,
}

impl FfmpegProviderAdapter {
    /// Adapter over an explicit PATH value (deterministic
    /// in tests, like `plan_tools_on`).
    pub fn on_path(path_var: OsString) -> Self {
        Self { path_var }
    }

    /// Adapter over the process `PATH` (empty when unset).
    pub fn system_path() -> Self {
        Self {
            path_var: std::env::var_os("PATH").unwrap_or_default(),
        }
    }

    fn observed(candidates: &[crate::project::ProviderCandidate]) -> Vec<ObservedInstance> {
        candidates
            .iter()
            .filter(|c| c.compatible)
            .filter_map(|c| {
                let pair_digest = c.pair_digest.as_ref()?;
                let mut capabilities = Vec::new();
                if c.listed {
                    capabilities.push(CAPABILITY_LIBX264.to_string());
                }
                if c.verifier_compatible {
                    capabilities.push(CAPABILITY_FFPROBE.to_string());
                }
                Some(ObservedInstance {
                    provider_id: "ffmpeg".to_string(),
                    instance_id: pair_digest.clone(),
                    version: c.version_line.clone().unwrap_or_default(),
                    platform: crate::project::current_platform(),
                    capabilities,
                    size_bytes: c.size_bytes.unwrap_or_default()
                        + c.verifier_size_bytes.unwrap_or_default(),
                    origin: c.origin.clone(),
                    ownership: c.ownership.clone(),
                    license: c.license.clone(),
                    revoked: false,
                    expires_on: None,
                })
            })
            .collect()
    }
}

impl ProviderAdapter for FfmpegProviderAdapter {
    fn provider_id(&self) -> &str {
        "ffmpeg"
    }

    fn discover(&self, _desired: &DesiredProfile) -> Vec<ObservedInstance> {
        let candidates = crate::project::enumerate_provider_candidates_on(&self.path_var);
        Self::observed(&candidates)
    }

    fn verify_instance(
        &self,
        _desired: &DesiredProfile,
        instance: &ObservedInstance,
    ) -> Result<ObservedInstance, LifecycleError> {
        let candidates = crate::project::enumerate_provider_candidates_on(&self.path_var);
        Self::observed(&candidates)
            .into_iter()
            .find(|fresh| fresh.instance_id == instance.instance_id)
            .ok_or_else(|| {
                LifecycleError::new(
                    LIFECYCLE_VERIFY_FAILED,
                    format!(
                        "locked pair `{}` is no longer present verbatim on PATH; \
                     restore the exact locked binary or re-run `tools adopt` explicitly — \
                     no other pair was substituted",
                        &instance.instance_id[..instance.instance_id.len().min(16)]
                    ),
                )
            })
    }
}

/// The observed instance a SAI-214 lock entry names,
/// without probing anything: pair digest as identity,
/// the profile encoder and any locked verifier as
/// capabilities, provenance and component sizes carried
/// over verbatim. This is the desired-vs-observed seam
/// for FFmpeg: [`crate::project::LockedTarget::profile`]
/// stays the declared profile, this projection is the
/// observed installation it pinned.
pub fn observed_instance_of_locked(target: &crate::project::LockedTarget) -> ObservedInstance {
    let mut capabilities = vec![format!("ffmpeg.{}", target.profile.encoder)];
    let size_bytes: u64 = target.components.iter().map(|c| c.size_bytes).sum();
    if target
        .components
        .iter()
        .any(|c| c.program == crate::headless_encode::FFPROBE_PROGRAM)
    {
        capabilities.push(CAPABILITY_FFPROBE.to_string());
    }
    ObservedInstance {
        provider_id: "ffmpeg".to_string(),
        instance_id: target.pair_digest.clone(),
        version: target
            .components
            .iter()
            .find(|c| c.program == crate::headless_encode::FFMPEG_PROGRAM)
            .map(|c| c.version_line.clone())
            .unwrap_or_default(),
        platform: target.platform.clone(),
        capabilities,
        size_bytes,
        origin: target.provenance.origin.clone(),
        ownership: target.provenance.ownership.clone(),
        license: target.provenance.license.clone(),
        revoked: false,
        expires_on: None,
    }
}

/// The observed instance a captured aggregate runtime
/// lock names, without probing anything (SAI-230): the
/// aggregate lock digest as identity, the resolving `uv`
/// version as version, capabilities only where the lock
/// captured them (`python.lock_captured` when a native
/// lock is referenced, `comfy.deps_mapping` when node
/// packs were observed or pinned), wheel sizes summed
/// where the native lock carried them, and the lock's
/// own license status verbatim. Declared-vs-observed
/// stays honest: an `unknown` platform projects empty
/// so generic planning surfaces it as an unknown.
pub fn observed_instance_of_runtime_lock(
    lock: &crate::media_deps::ComfyRuntimeLock,
) -> ObservedInstance {
    let mut capabilities = Vec::new();
    if !lock.native_lock.digest_blake3.is_empty() && lock.native_lock.digest_blake3 != "unknown" {
        capabilities.push("python.lock_captured".to_string());
    }
    if lock
        .node_packs
        .iter()
        .any(|pack| pack.status == "observed" || pack.status == "declared")
    {
        capabilities.push("comfy.deps_mapping".to_string());
    }
    let size_bytes: u64 = lock
        .wheels
        .iter()
        .filter_map(|wheel| wheel.size_bytes)
        .sum();
    ObservedInstance {
        provider_id: "comfy-deps".to_string(),
        instance_id: lock.lock_digest.clone(),
        version: lock.native_lock.tool_version.clone(),
        platform: if lock.environment.platform_status == "unknown" {
            String::new()
        } else {
            lock.environment.platform.clone()
        },
        capabilities,
        size_bytes,
        origin: "captured".to_string(),
        ownership: "user".to_string(),
        license: lock.license_status.clone(),
        revoked: false,
        expires_on: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::{GuideProviderProfile, LockedComponent, LockedTarget, ProviderProvenance};

    fn locked_target() -> LockedTarget {
        LockedTarget {
            target: "guide.mp4".to_string(),
            platform: "x86_64-unknown-linux-gnu".to_string(),
            profile: GuideProviderProfile {
                encoder: "libx264".to_string(),
                preset: "fast".to_string(),
                crf: 17,
                pixel_format: "yuv420p".to_string(),
                container: "mp4".to_string(),
            },
            pair_digest: "a".repeat(64),
            verifier_status: "verified".to_string(),
            components: vec![
                LockedComponent {
                    program: "ffmpeg".to_string(),
                    version_line: "ffmpeg version 9.0 Copyright test".to_string(),
                    size_bytes: 100,
                    blake3_hex: "b".repeat(64),
                    encoder: Some("libx264".to_string()),
                },
                LockedComponent {
                    program: "ffprobe".to_string(),
                    version_line: "ffprobe version 9.0 Copyright test".to_string(),
                    size_bytes: 50,
                    blake3_hex: "c".repeat(64),
                    encoder: None,
                },
            ],
            provenance: ProviderProvenance {
                origin: "managed".to_string(),
                ownership: "user".to_string(),
                restorable: true,
                non_restorable_reason: None,
                trusted_artifact_digest: Some("d".repeat(64)),
                license: "GPL-3.0-or-later".to_string(),
            },
        }
    }

    /// SAI-226 AC2 (FFmpeg side, mapping): the desired
    /// guide profile and the observed locked instance
    /// stay separate values with separate identities.
    #[test]
    fn sai226_locked_target_maps_to_observed_instance() {
        let target = locked_target();
        let observed = observed_instance_of_locked(&target);
        assert_eq!(observed.provider_id, "ffmpeg");
        assert_eq!(observed.instance_id, target.pair_digest);
        assert_eq!(observed.size_bytes, 150);
        assert_eq!(
            observed.capabilities,
            vec![
                CAPABILITY_LIBX264.to_string(),
                CAPABILITY_FFPROBE.to_string()
            ]
        );
        assert_eq!(observed.origin, "managed");
        assert_eq!(observed.license, "GPL-3.0-or-later");

        let desired = DesiredProfile::ffmpeg_guide();
        assert_eq!(desired.provider_id, "ffmpeg");
        assert_eq!(desired.target, "guide.mp4");
        assert_eq!(
            desired.required_capabilities,
            vec![CAPABILITY_LIBX264.to_string()]
        );
        // Desired digest differs from the observed pair
        // digest: declaring a profile never mints an
        // observed identity.
        assert_ne!(desired.profile_digest(), observed.instance_id);
        assert_eq!(desired.profile_digest(), desired.profile_digest());
    }

    /// SAI-226 AC1: changing a declared requirement
    /// changes the desired digest, so a plan reviewed
    /// against another profile can never discharge.
    #[test]
    fn sai226_profile_digest_is_sensitive_to_requirements() {
        let base = DesiredProfile::ffmpeg_guide();
        let mut stricter = base.clone();
        stricter
            .required_capabilities
            .push(crate::discovery::CAPABILITY_LIBX264RGB.to_string());
        assert_ne!(base.profile_digest(), stricter.profile_digest());
        let mut same = base.clone();
        same.required_capabilities.reverse();
        assert_eq!(base.profile_digest(), same.profile_digest());
    }
}
