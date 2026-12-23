//! Managed ComfyUI runtime update and rollback
//! (SAI-234, key P05 of Media 2026-12-23 v2;
//! `doc-010` / `decision-009`).
//!
//! This module integrates the seams the earlier keys
//! shipped — the SAI-232 staged install transaction
//! ([`crate::media_install`]), the SAI-226 shared
//! lifecycle contract ([`crate::provider_lifecycle`]),
//! the SAI-233 shared model store
//! ([`crate::media_models`]) and the SAI-231 recipe
//! catalog ([`crate::media_recipe`]) — into one managed
//! update flow, without a new tracker, a second
//! resolver or any global Python mutation:
//!
//! 1. **Reconcile** ([`reconcile_comfy_store`]): stale
//!    stages are cleared and a missing history receipt
//!    is completed from the active generation's own
//!    manifest before anything is retried.
//! 2. **Stage separately**: the candidate is provisioned
//!    and probed inside a private 0700 stage under the
//!    cache lock; the active selection still names the
//!    previous generation throughout.
//! 3. **Verify before activation**: the staged real
//!    catalog and the shipped portrait recipe are smoked
//!    ([`CatalogRecipeSmoke`]: every template node class
//!    and the committed checkpoint cataloged, no image
//!    rendered — execution verification stays a job
//!    receipt, SAI-231) and the capability diff against
//!    the current generation is computed through the one
//!    shared [`capability_diff`]; losing a capability the
//!    desired profile requires refuses activation.
//! 4. **Activate atomically**: the shared SAI-232 commit
//!    (version directory, active selection, history
//!    receipt) switches the runtime. The previous
//!    generation is retained verbatim, so jobs already
//!    bound to it through
//!    [`crate::jobs::provider_bound_backend_name`] keep
//!    resolving it while new jobs bind the new identity.
//! 5. **Roll back exactly**: rollback reconciles first,
//!    restores a retained generation offline and reports
//!    its exact environment references from its own
//!    manifest (commit, Python, torch, toolchain,
//!    catalog revision, checkpoint digests) — never a
//!    Manager snapshot or a fresh lookup. Shared models
//!    survive every switch by digest (SAI-233): the
//!    optional mapping rewrite re-points the workspace
//!    `extra_model_paths.yaml` at the same verified
//!    blobs; external model files are only read.
//!
//! No code path here calls the server's global interrupt
//! (SAI-225 scoped cancellation stays the only cancel
//! route) and nothing outside the private store is
//! mutated. The staged probe launches only the staged
//! tree's own server on loopback and stops that child;
//! with a fake provisioner/smoke (tests) the flow makes
//! no network call at all, which reports state honestly.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::time::Instant;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::jobs::{JobError, MaintenanceGrant, PERMISSION_DENIED};
use crate::media_install::{
    COMFY_INSTALL_INVALID_REQUEST, COMFY_INSTALL_STALE_PLAN, ComfyEnvironmentRefs,
    ComfyInstallManifest, ComfyInstallPlan, ComfyInstallReceipt, ComfyInstallRequest,
    ComfyInstallToolchain, ComfyReconcileReport, ProbeObservation, comfy_active_manifest,
    commit_comfy_stage, environment_refs_of, observed_instance_of_manifest, plan_comfy_install,
    prepare_comfy_stage, reconcile_comfy_store, rollback_comfy_install,
};
use crate::media_models::{ModelMappingReceipt, render_extra_model_paths, write_extra_model_paths};
use crate::media_recipe::{
    PORTRAIT_RECIPE_ID, PORTRAIT_RECIPE_VERSION, recipe_by_id, workflow_class_types,
};
use crate::provider_lifecycle::{DesiredProfile, capability_diff};

/// Schema of the read-only managed-update plan (SAI-234).
pub const COMFY_UPDATE_PLAN_SCHEMA: &str = "saiakera.comfy-update-plan.v1";
/// Schema of the managed-update receipt (SAI-234).
pub const COMFY_UPDATE_RECEIPT_SCHEMA: &str = "saiakera.comfy-update-receipt.v1";
/// Schema of the managed-update rollback receipt (SAI-234).
pub const COMFY_UPDATE_ROLLBACK_SCHEMA: &str = "saiakera.comfy-update-rollback.v1";
/// Stable code: the staged candidate failed the recipe
/// smoke (unverified catalog, missing template node or
/// checkpoint); nothing was activated.
pub const COMFY_UPDATE_SMOKE_FAILED: &str = "comfy_update_smoke_failed";
/// Stable code: activating the candidate would lose a
/// capability the desired profile requires; the current
/// runtime stays active.
pub const COMFY_UPDATE_CAPABILITY_LOST: &str = "comfy_update_capability_lost";

fn update_err(code: &'static str, message: impl Into<String>) -> JobError {
    JobError {
        code,
        message: message.into(),
        path: None,
    }
}

fn grant_denied(e: JobError) -> JobError {
    JobError {
        code: PERMISSION_DENIED,
        message: e.message,
        path: None,
    }
}

fn canonical_string(value: &Value) -> String {
    match value {
        Value::Null => "null".to_string(),
        Value::Bool(flag) => flag.to_string(),
        Value::Number(number) => number.to_string(),
        Value::String(text) => serde_json::to_string(text).unwrap_or_default(),
        Value::Array(items) => {
            let parts: Vec<String> = items.iter().map(canonical_string).collect();
            format!("[{}]", parts.join(","))
        }
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            let parts: Vec<String> = keys
                .into_iter()
                .map(|key| {
                    format!(
                        "{}:{}",
                        serde_json::to_string(key).unwrap_or_default(),
                        canonical_string(&map[key])
                    )
                })
                .collect();
            format!("{{{}}}", parts.join(","))
        }
    }
}

fn canonical_digest(value: &Value) -> String {
    blake3::hash(canonical_string(value).as_bytes())
        .to_hex()
        .to_string()
}

/// Evidence handed to a recipe smoke: the private stage,
/// its workspace, the re-derived install plan, the
/// headless probe observation and the candidate manifest
/// (identity already computed, nothing committed).
#[derive(Clone, Copy)]
pub struct ComfySmokeContext<'a> {
    /// Private staging directory of the candidate.
    pub stage: &'a Path,
    /// Staged workspace inside the stage.
    pub workspace: &'a Path,
    /// Re-derived install plan the stage discharged.
    pub plan: &'a ComfyInstallPlan,
    /// Headless probe observation of the stage.
    pub probe: &'a ProbeObservation,
    /// Candidate manifest (digest computed, uncommitted).
    pub manifest: &'a ComfyInstallManifest,
}

/// What one recipe smoke actually verified on the staged
/// candidate: the recipe identity, the catalog revision
/// it was verified against, and the exact template nodes
/// and checkpoint models found cataloged. No image is
/// rendered by a smoke; execution verification remains
/// a job receipt (SAI-231).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ComfySmokeObservation {
    /// Recipe identity smoked (`character-portrait`).
    pub recipe_id: String,
    /// Recipe version smoked (`1`).
    pub recipe_version: String,
    /// Catalog revision the smoke verified against.
    pub catalog_revision: String,
    /// Template node classes found in the staged catalog.
    pub verified_nodes: Vec<String>,
    /// Committed checkpoint filenames found cataloged.
    pub verified_models: Vec<String>,
    /// Whole smoke wall-clock milliseconds.
    pub duration_ms: u64,
}

/// The recipe-smoke seam: prove one staged candidate can
/// serve the shipped recipe's catalog before activation.
/// Implementations observe only; they never activate,
/// interrupt a server, or mutate anything. Tests
/// substitute deterministic fakes; production uses
/// [`CatalogRecipeSmoke`].
pub trait ComfySmokeChecker: Send + Sync {
    /// Smokes the staged candidate in `ctx`.
    fn smoke(&self, ctx: &ComfySmokeContext<'_>) -> Result<ComfySmokeObservation, JobError>;
}

/// Production smoke (SAI-234 AC1): the shipped recipe's
/// descriptor must validate, every template node class
/// and every plan-required node must be in the staged
/// probe's cataloged set, every committed checkpoint must
/// be cataloged by the staged server, and the probe
/// catalog revision must equal the candidate manifest's.
/// An unobserved catalog (empty cataloged set) fails
/// closed as unverified, never as a pass. Pure over the
/// probe observation: launches nothing, calls no server,
/// renders no image.
#[derive(Clone, Debug)]
pub struct CatalogRecipeSmoke {
    recipe_id: String,
}

impl CatalogRecipeSmoke {
    /// Smoke for the shipped portrait recipe.
    pub fn portrait() -> Self {
        Self {
            recipe_id: PORTRAIT_RECIPE_ID.to_string(),
        }
    }

    /// Smoke for one shipped recipe id.
    pub fn new(recipe_id: impl Into<String>) -> Self {
        Self {
            recipe_id: recipe_id.into(),
        }
    }
}

impl ComfySmokeChecker for CatalogRecipeSmoke {
    fn smoke(&self, ctx: &ComfySmokeContext<'_>) -> Result<ComfySmokeObservation, JobError> {
        let started = Instant::now();
        let failed = |detail: String| update_err(COMFY_UPDATE_SMOKE_FAILED, detail);
        let descriptor = recipe_by_id(&self.recipe_id).ok_or_else(|| {
            failed(format!(
                "no shipped recipe carries id `{}`; the staged candidate was not smoked and nothing was activated",
                self.recipe_id
            ))
        })?;
        descriptor
            .validate()
            .map_err(|e| failed(format!("recipe descriptor is invalid: {}", e.message)))?;
        if ctx.probe.catalog_revision.is_empty()
            || ctx.probe.catalog_revision != ctx.manifest.catalog_revision
        {
            return Err(failed(format!(
                "the staged probe catalog revision `{}` does not match the candidate manifest revision `{}`; the catalog was not verified verbatim and nothing was activated",
                ctx.probe.catalog_revision, ctx.manifest.catalog_revision
            )));
        }
        if ctx.probe.node_count == 0 {
            return Err(failed(
                "the staged probe observed an empty catalog; a recipe smoke over an unverified catalog is refused"
                    .to_string(),
            ));
        }
        let cataloged_nodes: BTreeSet<&str> = ctx
            .probe
            .cataloged_nodes
            .iter()
            .map(String::as_str)
            .collect();
        let mut missing: Vec<String> = Vec::new();
        let mut verified_nodes: Vec<String> = Vec::new();
        for class_type in workflow_class_types(&descriptor.workflow) {
            if cataloged_nodes.contains(class_type.as_str()) {
                verified_nodes.push(class_type);
            } else {
                missing.push(format!("template node `{class_type}`"));
            }
        }
        for node in &ctx.plan.required_nodes {
            if !cataloged_nodes.contains(node.as_str())
                && !verified_nodes.iter().any(|seen| seen == node)
            {
                missing.push(format!("required node `{node}`"));
            }
        }
        let cataloged_models: BTreeSet<&str> = ctx
            .probe
            .cataloged_models
            .iter()
            .chain(ctx.probe.checkpoints.iter())
            .map(String::as_str)
            .collect();
        let mut verified_models: Vec<String> = Vec::new();
        for checkpoint in &ctx.manifest.checkpoints {
            if cataloged_models.contains(checkpoint.filename.as_str()) {
                verified_models.push(checkpoint.filename.clone());
            } else {
                missing.push(format!("checkpoint `{}`", checkpoint.filename));
            }
        }
        if !missing.is_empty() {
            return Err(failed(format!(
                "the staged catalog does not serve recipe `{}`: missing {}; the candidate was not activated and the previous runtime stays active",
                self.recipe_id,
                missing.join(", ")
            )));
        }
        verified_nodes.sort();
        Ok(ComfySmokeObservation {
            recipe_id: descriptor.recipe_id.clone(),
            recipe_version: descriptor.recipe_version.clone(),
            catalog_revision: ctx.probe.catalog_revision.clone(),
            verified_nodes,
            verified_models,
            duration_ms: started.elapsed().as_millis() as u64,
        })
    }
}

/// Capability diff report of one update (SAI-234 AC1):
/// the shared [`capability_diff`] outcome between the
/// current generation and the staged candidate, in the
/// required/optional vocabulary of SAI-212 as reused by
/// the SAI-226 lifecycle. `lost_required` refuses
/// activation; `lost_optional` is reported degradation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ComfyCapabilityDiffReport {
    /// Capabilities gained by the candidate.
    pub gained_capabilities: Vec<String>,
    /// Capabilities lost by the candidate.
    pub lost_capabilities: Vec<String>,
    /// Lost capabilities the desired profile requires.
    pub lost_required_capabilities: Vec<String>,
    /// Lost capabilities the desired profile does not
    /// require (reported, never blocking).
    pub lost_optional_capabilities: Vec<String>,
}

impl From<crate::provider_lifecycle::CapabilityDiff> for ComfyCapabilityDiffReport {
    fn from(diff: crate::provider_lifecycle::CapabilityDiff) -> Self {
        Self {
            gained_capabilities: diff.gained_capabilities,
            lost_capabilities: diff.lost_capabilities,
            lost_required_capabilities: diff.lost_required_capabilities,
            lost_optional_capabilities: diff.lost_optional_capabilities,
        }
    }
}

/// Work counters proving what update planning did not
/// do: read-only tool probes only (inside the nested
/// install plan), no writes, no requests.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ComfyUpdatePlanCounters {
    /// Files written: always zero for a plan.
    pub staging_writes: u32,
    /// Requests to any source: always zero.
    pub requests_made: u32,
    /// Project world samples rendered: always zero.
    pub new_world_samples: u64,
}

/// The read-only managed-update plan (SAI-234 AC1): the
/// nested SAI-232 install plan for the candidate, the
/// current generation's exact environment references,
/// the desired-profile and recipe identities the smoke
/// and diff gates bind, and the `plan_digest` apply
/// must present unchanged. The capability diff itself
/// is computed at apply time over the staged candidate
/// (its capabilities are unobservable before staging);
/// the digest binds everything knowable beforehand, so
/// a changed current runtime or toolchain refuses as
/// stale. Computing it writes nothing: on an empty
/// store the current side reads as absent, honestly.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ComfyUpdatePlan {
    /// Plan schema (`saiakera.comfy-update-plan.v1`).
    pub schema: String,
    /// `"ready"` or `"degraded"` (the install plan's
    /// status; a missing current runtime is an unknown,
    /// not a degradation — first activation loses
    /// nothing).
    pub status: String,
    /// Always true: planning never writes.
    pub read_only: bool,
    /// Always false: planning never touches a network.
    pub network: bool,
    /// Digest over install plan, current instance,
    /// desired profile and smoke recipe: apply
    /// re-derives it before reconciling or staging.
    pub plan_digest: String,
    /// Nested reviewed install plan for the candidate.
    pub install_plan: ComfyInstallPlan,
    /// Active instance before the update, when any.
    pub current_instance_id: Option<String>,
    /// Exact environment references of the current
    /// generation, when verifiable.
    pub current_environment: Option<ComfyEnvironmentRefs>,
    /// Digest of the desired ComfyUI runtime profile.
    pub desired_profile_digest: String,
    /// Recipe the smoke gate verifies (`character-portrait`).
    pub recipe_id: String,
    /// Recipe version the smoke gate verifies (`1`).
    pub recipe_version: String,
    /// What could not be observed (no current runtime,
    /// unverifiable active manifest, install unknowns).
    pub unknowns: Vec<String>,
    /// Observed work counters (writes/requests zero).
    pub counters: ComfyUpdatePlanCounters,
}

/// Computes the read-only managed-update plan: the
/// SAI-232 install plan (bounded tool probes, no writes)
/// plus the current generation read from its manifest.
/// Never creates the store, stages anything, or touches
/// a server.
pub fn plan_comfy_update(
    request: &ComfyInstallRequest,
    toolchain: &ComfyInstallToolchain,
) -> Result<ComfyUpdatePlan, JobError> {
    let install_plan = plan_comfy_install(request, toolchain)?;
    let mut unknowns: Vec<String> = install_plan.unknowns.clone();
    let current = comfy_active_manifest(&request.target_cache_dir)?;
    let (current_instance_id, current_environment) = match &current {
        Some(manifest) => (
            Some(manifest.instance_id.clone()),
            Some(environment_refs_of(manifest)),
        ),
        None => {
            unknowns.push(
                "no verifiable active runtime was observed; the update would be a first activation and the capability diff starts from empty"
                    .to_string(),
            );
            (None, None)
        }
    };
    let desired = DesiredProfile::comfy_runtime();
    let plan_digest = canonical_digest(&serde_json::json!({
        "install_plan_digest": install_plan.plan_digest,
        "current_instance_id": current_instance_id,
        "desired_profile_digest": desired.profile_digest(),
        "recipe_id": PORTRAIT_RECIPE_ID,
        "recipe_version": PORTRAIT_RECIPE_VERSION,
        "platform": crate::project::current_platform(),
    }));
    Ok(ComfyUpdatePlan {
        schema: COMFY_UPDATE_PLAN_SCHEMA.to_string(),
        status: install_plan.status.clone(),
        read_only: true,
        network: false,
        plan_digest,
        install_plan,
        current_instance_id,
        current_environment,
        desired_profile_digest: desired.profile_digest(),
        recipe_id: PORTRAIT_RECIPE_ID.to_string(),
        recipe_version: PORTRAIT_RECIPE_VERSION.to_string(),
        unknowns,
        counters: ComfyUpdatePlanCounters {
            staging_writes: 0,
            requests_made: 0,
            new_world_samples: 0,
        },
    })
}

/// Work counters of one managed update activation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ComfyUpdateCounters {
    /// Synced store writes committed (version, active,
    /// history — the shared SAI-232 commit count).
    pub staging_writes: u32,
    /// Whole activation wall-clock milliseconds (the
    /// shared install transaction's measure).
    pub duration_ms: u64,
    /// Requests to any source by this orchestration:
    /// always zero (provisioning downloads are counted
    /// as observed bytes in the nested install receipt).
    pub requests_made: u32,
    /// Project world samples rendered: always zero.
    pub new_world_samples: u64,
}

/// Successful managed-update receipt (SAI-234): the
/// reviewed plan discharged, the reconciliation that ran
/// before staging, the smoke and capability-diff gate
/// evidence, both generations' exact environment
/// references, the optional model-mapping rewrite, and
/// the nested shared install receipt. Jobs already
/// bound to the previous generation keep its identity
/// (retained verbatim); new jobs bind the new one
/// through the same `provider_bound_backend_name` seam.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ComfyUpdateReceipt {
    /// Receipt schema (`saiakera.comfy-update-receipt.v1`).
    pub schema: String,
    /// Reviewed update-plan digest this activation discharged.
    pub plan_digest: String,
    /// Instance replaced, when any; retained on disk.
    pub previous_instance_id: Option<String>,
    /// Newly active instance identity.
    pub instance_id: String,
    /// Whether the active selection names this instance.
    pub active: bool,
    /// Exact environment references of the new generation.
    pub environment: ComfyEnvironmentRefs,
    /// Exact environment references replaced, when any.
    pub previous_environment: Option<ComfyEnvironmentRefs>,
    /// Recipe-smoke evidence over the staged candidate.
    pub smoke: ComfySmokeObservation,
    /// Capability diff that gated the activation.
    pub capability_diff: ComfyCapabilityDiffReport,
    /// Reconciliation completed before staging (AC2).
    pub reconcile: ComfyReconcileReport,
    /// Model mapping rewritten after activation, when a
    /// profile/workspace mapping was requested (SAI-233).
    pub model_mapping: Option<ModelMappingReceipt>,
    /// A global server interrupt was issued: always
    /// false — no path in this flow interrupts anything.
    pub global_interrupt: bool,
    /// Nested shared SAI-232 install receipt.
    pub install_receipt: ComfyInstallReceipt,
    /// Observed work counters.
    pub counters: ComfyUpdateCounters,
}

/// Pre-activation model-mapping gate (SAI-234 AC3 with
/// SAI-233): the output's parent must already exist (no
/// workspace directory is created implicitly) and every
/// model the profile binds must still verify by digest
/// (managed blob or external file, read-only). Rendering
/// is read-only; the write happens after activation.
fn gate_model_mapping(
    cache_dir: &Path,
    profile_id: &str,
    output_path: &Path,
) -> Result<(), JobError> {
    let parent: PathBuf = output_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."));
    if !parent.is_dir() {
        return Err(update_err(
            COMFY_INSTALL_INVALID_REQUEST,
            format!(
                "the model-mapping output directory {} does not exist; refusing to create workspace directories implicitly and refusing activation before staging commits",
                parent.display()
            ),
        ));
    }
    render_extra_model_paths(cache_dir, profile_id)?;
    Ok(())
}

/// Applies a reviewed managed update (SAI-234 AC1/AC2):
/// requires the maintenance grant and the exact update
/// `plan_digest`; reconciles interrupted operations,
/// stages the candidate separately, smokes its catalog
/// and recipe, computes the capability diff, and only
/// then activates through the shared atomic commit.
/// Every refusal before the commit discards the stage
/// and leaves the known-good active runtime (and every
/// retained generation, hence every bound job) untouched;
/// a crash inside the commit is left exactly as the
/// SAI-232 transaction leaves it for reconciliation.
/// `mapping`, when given, is `(profile_id, output_path)`:
/// bound models are verified before staging commits and
/// the workspace mapping is rewritten after activation;
/// if that rewrite fails, the previous runtime is
/// restored before the error surfaces.
#[allow(clippy::too_many_arguments)]
pub fn apply_comfy_update(
    request: &ComfyInstallRequest,
    toolchain: &ComfyInstallToolchain,
    presented_plan_digest: &str,
    grant: &MaintenanceGrant,
    today: &str,
    provisioner: &dyn crate::media_install::ComfyProvisioner,
    smoke: &dyn ComfySmokeChecker,
    mapping: Option<(&str, &Path)>,
) -> Result<ComfyUpdateReceipt, JobError> {
    if !crate::calendar::is_valid_date(today) {
        return Err(update_err(
            COMFY_INSTALL_INVALID_REQUEST,
            format!("today `{today}` is not a YYYY-MM-DD date"),
        ));
    }
    grant.require_maintenance().map_err(grant_denied)?;
    let plan = plan_comfy_update(request, toolchain)?;
    if presented_plan_digest != plan.plan_digest {
        return Err(update_err(
            COMFY_INSTALL_STALE_PLAN,
            format!(
                "update plan digest `{presented_plan_digest}` does not match the re-derived plan `{}`; re-run read-only `media update plan` and review the new digest before applying — nothing was reconciled, staged or activated",
                plan.plan_digest
            ),
        ));
    }
    let root = request.target_cache_dir.clone();
    let reconcile = reconcile_comfy_store(&root, grant, today)?;
    if let Some((profile_id, output_path)) = mapping {
        gate_model_mapping(&root, profile_id, output_path)?;
    }
    let staged = prepare_comfy_stage(
        request,
        toolchain,
        &plan.install_plan,
        &plan.install_plan.plan_digest,
        grant,
        today,
        provisioner,
    )?;
    // The runtime the plan reviewed must still be the
    // active one under the lock; anything else is stale
    // and the stage is discarded uncommitted.
    let current = comfy_active_manifest(&root)?;
    let current_id = current.as_ref().map(|m| m.instance_id.clone());
    if current_id != plan.current_instance_id {
        staged.discard();
        return Err(update_err(
            COMFY_INSTALL_STALE_PLAN,
            format!(
                "the active runtime changed under the reviewed update plan (planned `{}`, observed `{}`); the stage was discarded and nothing was activated — re-run `media update plan`",
                plan.current_instance_id.as_deref().unwrap_or("none"),
                current_id.as_deref().unwrap_or("none")
            ),
        ));
    }
    let previous_environment = current.as_ref().map(environment_refs_of);
    let candidate_environment = environment_refs_of(&staged.manifest);
    let ctx = ComfySmokeContext {
        stage: &staged.stage,
        workspace: &staged.workspace,
        plan: &staged.plan,
        probe: &staged.probe,
        manifest: &staged.manifest,
    };
    let smoke_observation = match smoke.smoke(&ctx) {
        Ok(observed) => observed,
        Err(e) => {
            staged.discard();
            return Err(e);
        }
    };
    let desired = DesiredProfile::comfy_runtime();
    let current_observed = current.as_ref().map(observed_instance_of_manifest);
    let candidate_observed = observed_instance_of_manifest(&staged.manifest);
    let diff_report: ComfyCapabilityDiffReport =
        capability_diff(current_observed.as_ref(), &candidate_observed, &desired).into();
    if !diff_report.lost_required_capabilities.is_empty() {
        staged.discard();
        return Err(update_err(
            COMFY_UPDATE_CAPABILITY_LOST,
            format!(
                "activating `{}` would lose required capabilities ({}); the stage was discarded, the current runtime stays active and bound jobs keep their generation",
                candidate_observed.instance_id,
                diff_report.lost_required_capabilities.join(", ")
            ),
        ));
    }
    let previous_instance_id = current_id.clone();
    let install_receipt = commit_comfy_stage(staged, request, today)?;
    let model_mapping = match mapping {
        None => None,
        Some((profile_id, output_path)) => {
            match write_extra_model_paths(&root, profile_id, output_path, grant) {
                Ok(receipt) => Some(receipt),
                Err(e) => {
                    let restored_note = match &previous_instance_id {
                        Some(previous_id) => {
                            match rollback_comfy_install(
                                &root,
                                Some(previous_id),
                                grant,
                                today,
                            ) {
                                Ok(_) => {
                                    "the previous runtime was restored before this error surfaced".to_string()
                                }
                                Err(rb) => format!(
                                    "restoring the previous runtime also failed ({}: {}); run `media update reconcile` and roll back explicitly",
                                    rb.code, rb.message
                                ),
                            }
                        }
                        None => {
                            "no previous runtime exists to restore; the new runtime stays active and the stale mapping still references the same verified shared blobs — re-run `media models map`"
                                .to_string()
                        }
                    };
                    return Err(JobError {
                        code: e.code,
                        message: format!(
                            "the model mapping could not be written after activation: {}; {}",
                            e.message, restored_note
                        ),
                        path: None,
                    });
                }
            }
        }
    };
    let staging_writes = install_receipt.counters.staging_writes;
    let duration_ms = install_receipt.counters.duration_ms;
    Ok(ComfyUpdateReceipt {
        schema: COMFY_UPDATE_RECEIPT_SCHEMA.to_string(),
        plan_digest: plan.plan_digest.clone(),
        previous_instance_id: install_receipt.previous_instance_id.clone(),
        instance_id: install_receipt.instance_id.clone(),
        active: install_receipt.active,
        environment: candidate_environment,
        previous_environment,
        smoke: smoke_observation,
        capability_diff: diff_report,
        reconcile,
        model_mapping,
        global_interrupt: false,
        install_receipt,
        counters: ComfyUpdateCounters {
            staging_writes,
            duration_ms,
            requests_made: 0,
            new_world_samples: 0,
        },
    })
}

/// Successful managed-update rollback receipt (SAI-234
/// AC3): the exact environment references restored from
/// the target's own manifest, the references replaced,
/// any history reconciliation the rollback completed
/// first, and the optional model-mapping rewrite.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ComfyUpdateRollbackReceipt {
    /// Receipt schema (`saiakera.comfy-update-rollback.v1`).
    pub schema: String,
    /// Instance active before the rollback, when any.
    pub from_instance_id: Option<String>,
    /// Instance restored.
    pub to_instance_id: String,
    /// ComfyUI version restored.
    pub version: String,
    /// Exact environment references restored verbatim.
    pub environment: ComfyEnvironmentRefs,
    /// Exact environment references replaced, when the
    /// previous active generation was verifiable.
    pub previous_environment: Option<ComfyEnvironmentRefs>,
    /// History receipts reconciliation completed first.
    pub completed_history_receipts: u32,
    /// Model mapping rewritten after the restore, when
    /// a profile/workspace mapping was requested.
    pub model_mapping: Option<ModelMappingReceipt>,
    /// Requests made: rollback is offline, always zero.
    pub requests_made: u32,
    /// A global server interrupt was issued: always
    /// false — rollback never interrupts any server.
    pub global_interrupt: bool,
    /// Project world samples rendered: always zero.
    pub new_world_samples: u64,
}

/// Rolls a managed update back with exact environment
/// references (SAI-234 AC3): reconciles interrupted
/// operations, restores the retained generation offline
/// through the shared SAI-232 rollback (whose receipt
/// carries the target manifest's exact references —
/// commit, Python, torch, toolchain, catalog revision,
/// checkpoint digests — never a Manager snapshot), then
/// rewrites the optional workspace model mapping at the
/// same verified shared blobs. Bound models are verified
/// before the switch, so changed external or managed
/// bytes refuse with the selection untouched. No global
/// interrupt is issued and nothing outside the private
/// store (external model files included, read-only) is
/// mutated. If the mapping rewrite itself fails after
/// the restore, the restored runtime stays active — its
/// previous mapping still references the same shared
/// blobs — and the error names the pending `media models
/// map` re-run instead of pretending success.
pub fn rollback_comfy_update(
    cache_dir: &Path,
    to_instance_id: Option<&str>,
    grant: &MaintenanceGrant,
    today: &str,
    mapping: Option<(&str, &Path)>,
) -> Result<ComfyUpdateRollbackReceipt, JobError> {
    if !crate::calendar::is_valid_date(today) {
        return Err(update_err(
            COMFY_INSTALL_INVALID_REQUEST,
            format!("today `{today}` is not a YYYY-MM-DD date"),
        ));
    }
    grant.require_maintenance().map_err(grant_denied)?;
    if let Some((profile_id, output_path)) = mapping {
        gate_model_mapping(cache_dir, profile_id, output_path)?;
    }
    let previous_environment = comfy_active_manifest(cache_dir)?
        .as_ref()
        .map(environment_refs_of);
    let inner = rollback_comfy_install(cache_dir, to_instance_id, grant, today)?;
    let model_mapping = match mapping {
        None => None,
        Some((profile_id, output_path)) => {
            match write_extra_model_paths(cache_dir, profile_id, output_path, grant) {
                Ok(receipt) => Some(receipt),
                Err(e) => {
                    return Err(JobError {
                        code: e.code,
                        message: format!(
                            "the runtime was restored to `{}` but the model mapping could not be rewritten: {}; the previous mapping still references the same verified shared blobs — re-run `media models map`",
                            inner.to_instance_id, e.message
                        ),
                        path: None,
                    });
                }
            }
        }
    };
    Ok(ComfyUpdateRollbackReceipt {
        schema: COMFY_UPDATE_ROLLBACK_SCHEMA.to_string(),
        from_instance_id: inner.from_instance_id.clone(),
        to_instance_id: inner.to_instance_id.clone(),
        version: inner.version.clone(),
        environment: inner.environment.clone(),
        previous_environment,
        completed_history_receipts: inner.completed_history_receipts,
        model_mapping,
        requests_made: 0,
        global_interrupt: false,
        new_world_samples: 0,
    })
}
