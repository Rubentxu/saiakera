//! Versioned media recipes over the ComfyUI capability
//! (SAI-231, key M05 of Media 2026-12-23 v2).
//!
//! A *capability* is the underlying operation
//! ([`crate::media_comfy::COMFY_BACKEND_BASE`], the headless
//! ComfyUI image over the job store); a *recipe* is a
//! versioned, typed parameterization of that capability. The
//! two are published separately and never conflated: every
//! descriptor and plan names both `capability` and
//! `recipe_id`/`recipe_version`, and the discovery registry
//! describes the recipe operations (`media-recipe-*`) apart
//! from the capability operation (`media-image`).
//!
//! **Typed descriptor, declarative plan (AC1).** A
//! [`MediaRecipeDescriptor`] spells the recipe's typed
//! inputs and outputs, its workflow template and the model
//! requirements beside it, reusing the SAI-228
//! `saiakera.comfy-graph-requirements.v1` shape verbatim (no
//! second requirements format, SAI-230). Compiling one typed
//! authoring request ([`ComfyRecipeRequest`], what the
//! TypeScript SDK spells) against an optional catalog
//! snapshot yields a declarative [`ComfyRecipePlan`]: the
//! bound workflow, the typed inputs it binds, the derived
//! requirements, the paid node classes it actually uses, the
//! caller authorizations and the catalog revision it was
//! authored under, all bound by one `plan_digest` (blake3 of
//! the canonical plan). An optional SAI-230 aggregate runtime
//! lock digest may ride in the plan verbatim; it is recorded
//! and digest-bound, never re-verified here (capture-time
//! verification is `media_deps::verify_runtime_lock`).
//!
//! **One operation, every transport (AC2).** The same library
//! functions back the CLI (`media recipe describe|plan|run`),
//! the TypeScript SDK (`comfyRecipeDescribe|Plan|Run`, which
//! shell the CLI) and the existing MCP surface
//! (`saiakera_discover` fields `comfy_recipe_describe` /
//! `comfy_recipe_plan` over the host-fixed endpoint). MCP
//! stays read-only by platform design: describe and plan are
//! published there byte-identical to the CLI/SDK reports;
//! executing a plan (a job-store submission through the
//! adopted endpoint) stays on the CLI/SDK transports, exactly
//! as `media image` execution never entered the MCP surface
//! in SAI-225/SAI-227. That limit is declared, not hidden.
//!
//! **Refusals before effects (AC3/AC5).** Compilation and
//! execution re-check, before any job is submitted: the plan
//! digest and recipe version (`comfy_recipe_stale_plan`), the
//! catalog revision the bound graph was authored against
//! (`comfy_prompt_stale` via SAI-228 validation, then
//! `comfy_recipe_stale_plan` when the snapshot moved), the
//! required model against the observed catalog
//! (`comfy_model_missing`), graph validity against the
//! snapshot, and every paid node class (declared by the
//! recipe, present in the bound graph) against the caller's
//! explicit authorizations
//! (`comfy_recipe_paid_node_unauthorized`). A snapshot-less
//! compile keeps node/model readiness `unknown` instead of
//! inventing it; execution against an observed snapshot
//! re-derives the same verdicts. The descriptor report
//! ([`MediaRecipeDescribeReport`]) exposes requirements and
//! readiness (`ready`/`blocked`/`unknown`, with separated
//! missing-model, missing-node and unauthorized-paid lists)
//! without installing or running anything.
//!
//! **The shipped recipe.** `character-portrait` v1 is the
//! approved SD1.5 built-in workflow of SAI-225 parameterized
//! by typed inputs: a short semantic request (`prompt`) plus
//! the checkpoint the server catalogs (`model`), with the
//! image parameters as typed numbers. It declares no paid
//! node classes; the paid gate is generic over descriptors
//! so a future recipe can declare them. Execution reuses
//! [`crate::media_comfy::submit_and_execute`] wholesale —
//! quota, idempotency, grants, reconciliation and the
//! verified artifact are the job contract's, not a new
//! runtime.

use crate::jobs::{JobError, JobGrant, JobStore};
use crate::media_comfy::{
    COMFY_INVALID_WORKFLOW, COMFY_MODEL_MISSING, ComfyCatalogSnapshot, ComfyConfig,
    ComfyGraphModelRequirement, ComfyGraphNodeRequirement, ComfyGraphRequirements,
    ComfyImageMaterial, ComfyOutcome, ImageParams, blake3_hex, builtin_workflow, canonical_json,
    submit_and_execute,
};
use crate::operation::OperationContext;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Schema of one versioned media recipe descriptor.
pub const COMFY_MEDIA_RECIPE_SCHEMA: &str = "saiakera.comfy-media-recipe.v1";
/// Schema of the recipe describe report (descriptor plus
/// readiness without installing or running anything).
pub const COMFY_RECIPE_DESCRIBE_SCHEMA: &str = "saiakera.comfy-media-recipe-describe.v1";
/// Schema of one compiled declarative recipe plan.
pub const COMFY_RECIPE_PLAN_SCHEMA: &str = "saiakera.comfy-recipe-plan.v1";
/// The capability every recipe here parameterizes: the
/// headless ComfyUI image backend, published separately from
/// any recipe that uses it.
pub const MEDIA_RECIPE_CAPABILITY: &str = crate::media_comfy::COMFY_BACKEND_BASE;
/// Recipe id of the shipped portrait recipe.
pub const PORTRAIT_RECIPE_ID: &str = "character-portrait";
/// Version of the shipped portrait recipe.
pub const PORTRAIT_RECIPE_VERSION: &str = "1";
/// The named recipe is not in the registry.
pub const COMFY_RECIPE_UNKNOWN: &str = "comfy_recipe_unknown";
/// The plan no longer matches what execution would run: its
/// digest, recipe version, template digest or catalog
/// revision moved since compilation. Recompile and review.
pub const COMFY_RECIPE_STALE_PLAN: &str = "comfy_recipe_stale_plan";
/// The bound graph uses a recipe-declared paid node class
/// the caller did not explicitly authorize. Refused before
/// any submission.
pub const COMFY_RECIPE_PAID_UNAUTHORIZED: &str = "comfy_recipe_paid_node_unauthorized";
/// The recipe request itself is outside its typed bounds
/// (missing required input, parameter out of range).
pub const COMFY_RECIPE_INVALID_REQUEST: &str = "comfy_recipe_invalid_request";

fn recipe_err(code: &'static str, message: impl Into<String>, path: Option<&str>) -> JobError {
    JobError {
        code,
        message: message.into(),
        path: path.map(str::to_string),
    }
}

/// One typed named field of a recipe: an input the author
/// supplies or an output the execution publishes. `ty` is a
/// plain English type spelling (`string`, `integer`,
/// `number`, the published schema name for outputs).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MediaRecipeField {
    /// Field name, exactly as the typed request spells it.
    pub name: String,
    /// Plain type spelling (`string`, `integer`, `number`, ...).
    pub ty: String,
    /// Physical unit when the value carries one (`px`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
    /// Whether the typed authoring request must name it.
    pub required: bool,
    /// Enforced bound in words, when the dispatcher has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limits: Option<String>,
}

fn field(
    name: &str,
    ty: &str,
    unit: Option<&str>,
    required: bool,
    limits: Option<&str>,
) -> MediaRecipeField {
    MediaRecipeField {
        name: name.to_string(),
        ty: ty.to_string(),
        unit: unit.map(str::to_string),
        required,
        limits: limits.map(str::to_string),
    }
}

/// The versioned recipe definition: capability, typed
/// inputs/outputs, workflow template with its digest, the
/// declared requirements in the shared SAI-228 shape, and
/// the node classes the recipe itself declares as paid.
/// Serializing and re-reading changes nothing (round-trip).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MediaRecipeDescriptor {
    /// Descriptor schema (`saiakera.comfy-media-recipe.v1`).
    pub schema: String,
    /// Recipe identity, distinct from [`Self::capability`].
    pub recipe_id: String,
    /// Recipe version; a plan compiled under another version
    /// is stale by definition.
    pub recipe_version: String,
    /// Underlying capability this recipe parameterizes
    /// ([`MEDIA_RECIPE_CAPABILITY`]), never the recipe name.
    pub capability: String,
    /// One-line English summary.
    pub summary: String,
    /// Typed inputs the authoring request supplies.
    pub inputs: Vec<MediaRecipeField>,
    /// Typed outputs execution publishes.
    pub outputs: Vec<MediaRecipeField>,
    /// Workflow template in ComfyUI API format (SAI-225
    /// sentinels allowed), parameterized by the inputs.
    pub workflow: Value,
    /// Blake3 of the canonical template document.
    pub workflow_digest: String,
    /// Declared requirements of the template
    /// (`saiakera.comfy-graph-requirements.v1`); snapshot-less
    /// derivation keeps every status `unknown`.
    pub requirements: ComfyGraphRequirements,
    /// Node class types this recipe declares as paid: any
    /// plan whose bound graph uses one needs that exact class
    /// in the caller's authorizations, at compile and at run.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub paid_node_classes: Vec<String>,
}

/// Distinct node class types in node-id order.
pub(crate) fn workflow_class_types(workflow: &Value) -> Vec<String> {
    let Some(nodes) = workflow.as_object() else {
        return Vec::new();
    };
    let mut ids: Vec<&String> = nodes.keys().collect();
    ids.sort();
    let mut classes: Vec<String> = Vec::new();
    for id in ids {
        if let Some(class_type) = nodes[id]
            .get("class_type")
            .and_then(Value::as_str)
            .filter(|text| !text.is_empty())
            && !classes.iter().any(|seen| seen == class_type)
        {
            classes.push(class_type.to_string());
        }
    }
    classes
}

/// Snapshot-less requirements: node packages stay `unknown`
/// (nothing was observed); a literal model name bound from a
/// typed input is `declared` with its name, a template
/// sentinel stays `unknown`. Never upgraded by guessing.
fn unknown_requirements(
    workflow: &Value,
    model: Option<&str>,
    unresolved: &[&str],
) -> ComfyGraphRequirements {
    let Some(nodes) = workflow.as_object() else {
        return ComfyGraphRequirements {
            schema: crate::media_comfy::COMFY_GRAPH_REQUIREMENTS_SCHEMA.to_string(),
            catalog_revision: String::new(),
            nodes: Vec::new(),
            node_packages: Vec::new(),
            models: vec![ComfyGraphModelRequirement {
                name: None,
                status: "unknown".to_string(),
                detail: "workflow is not a node graph; model requirement unresolved".to_string(),
            }],
            unresolved: unresolved.iter().map(|text| (*text).to_string()).collect(),
        };
    };
    let mut ids: Vec<&String> = nodes.keys().collect();
    ids.sort();
    let node_reqs: Vec<ComfyGraphNodeRequirement> = ids
        .iter()
        .filter_map(|id| {
            nodes[*id]
                .get("class_type")
                .and_then(Value::as_str)
                .filter(|text| !text.is_empty())
                .map(|class_type| ComfyGraphNodeRequirement {
                    node_id: (*id).clone(),
                    class_type: class_type.to_string(),
                    python_module: None,
                    status: "unknown".to_string(),
                })
        })
        .collect();
    let model_req = match model {
        Some(name) => ComfyGraphModelRequirement {
            name: Some(name.to_string()),
            status: "declared".to_string(),
            detail: String::new(),
        },
        None => ComfyGraphModelRequirement {
            name: None,
            status: "unknown".to_string(),
            detail: "model is bound from the typed `model` input at plan time; the template names no literal checkpoint"
                .to_string(),
        },
    };
    ComfyGraphRequirements {
        schema: crate::media_comfy::COMFY_GRAPH_REQUIREMENTS_SCHEMA.to_string(),
        catalog_revision: String::new(),
        nodes: node_reqs,
        node_packages: Vec::new(),
        models: vec![model_req],
        unresolved: unresolved.iter().map(|text| (*text).to_string()).collect(),
    }
}

impl MediaRecipeDescriptor {
    /// Validates the descriptor as data: published schema,
    /// non-empty identity/capability, a bounded well-shaped
    /// template, and a template digest that still matches.
    ///
    /// # Errors
    /// [`COMFY_RECIPE_INVALID_REQUEST`] for an unpublished
    /// schema, empty identity or a digest mismatch;
    /// [`COMFY_INVALID_WORKFLOW`] for a malformed template.
    pub fn validate(&self) -> Result<(), JobError> {
        if self.schema != COMFY_MEDIA_RECIPE_SCHEMA {
            return Err(recipe_err(
                COMFY_RECIPE_INVALID_REQUEST,
                format!(
                    "descriptor schema \"{}\" is not {COMFY_MEDIA_RECIPE_SCHEMA}",
                    self.schema
                ),
                Some("schema"),
            ));
        }
        for (label, value) in [
            ("recipe_id", self.recipe_id.as_str()),
            ("recipe_version", self.recipe_version.as_str()),
            ("capability", self.capability.as_str()),
        ] {
            if value.trim().is_empty() {
                return Err(recipe_err(
                    COMFY_RECIPE_INVALID_REQUEST,
                    format!("descriptor {label} is empty"),
                    Some(label),
                ));
            }
        }
        let probe = ComfyImageMaterial {
            workflow: self.workflow.clone(),
            prompt: "probe".to_string(),
            negative_prompt: String::new(),
            model: "probe.safetensors".to_string(),
            cfg: 7.0,
        };
        probe.validate()?;
        if probe.workflow_digest() != self.workflow_digest {
            return Err(recipe_err(
                COMFY_RECIPE_INVALID_REQUEST,
                "descriptor workflow_digest does not match its template; the descriptor is stale or tampered",
                Some("workflow_digest"),
            ));
        }
        Ok(())
    }

    /// Paid node classes this recipe's graph actually uses,
    /// in workflow class order: the intersection of the
    /// bound graph's class types with [`Self::paid_node_classes`].
    pub fn paid_nodes_in(&self, workflow: &Value) -> Vec<String> {
        workflow_class_types(workflow)
            .into_iter()
            .filter(|class_type| self.paid_node_classes.iter().any(|paid| paid == class_type))
            .collect()
    }
}

/// The shipped portrait recipe (`character-portrait` v1):
/// the approved built-in SD1.5 workflow of SAI-225
/// parameterized by typed inputs, declaring no paid nodes.
pub fn portrait_recipe() -> MediaRecipeDescriptor {
    let workflow = builtin_workflow();
    let probe = ComfyImageMaterial {
        workflow: workflow.clone(),
        prompt: String::new(),
        negative_prompt: String::new(),
        model: String::new(),
        cfg: 7.0,
    };
    MediaRecipeDescriptor {
        schema: COMFY_MEDIA_RECIPE_SCHEMA.to_string(),
        recipe_id: PORTRAIT_RECIPE_ID.to_string(),
        recipe_version: PORTRAIT_RECIPE_VERSION.to_string(),
        capability: MEDIA_RECIPE_CAPABILITY.to_string(),
        summary: "Character portrait from a short semantic request: the approved built-in SD1.5 workflow parameterized by typed inputs (prompt, checkpoint model, seed, steps, cfg, size)".to_string(),
        inputs: vec![
            field("prompt", "string", None, true, Some("short semantic request; at most 8192 bytes")),
            field("negative_prompt", "string", None, false, Some("at most 8192 bytes; empty by default")),
            field("model", "string", None, true, Some("checkpoint filename the server catalogs")),
            field("seed", "integer", None, false, Some("0..65535 in v1, generative seed field; default 42")),
            field("steps", "integer", None, false, Some("1..65535; default 20")),
            field("cfg", "number", None, false, Some("finite, 0..100; default 7.0")),
            field("width", "integer", Some("px"), false, Some("16..8192; default 512")),
            field("height", "integer", Some("px"), false, Some("16..8192; default 512")),
        ],
        outputs: vec![
            field("image", "saiakera.jobs-report.v1 artifact", None, true, Some("verified image bytes behind the job artifact handle")),
            field("job", "saiakera.jobs-report.v1", None, true, None),
            field("comfy_evidence", "saiakera.comfy-evidence.v1", None, true, Some("server version, prompt id, workflow digest, duration")),
        ],
        workflow_digest: probe.workflow_digest(),
        requirements: unknown_requirements(
            &workflow,
            None,
            &["no catalog snapshot observed for the descriptor; node packages unknown"],
        ),
        paid_node_classes: Vec::new(),
        workflow,
    }
}

/// Every recipe this build ships, in registry order.
pub fn media_recipes() -> Vec<MediaRecipeDescriptor> {
    vec![portrait_recipe()]
}

/// The descriptor for one recipe id, when this build ships it.
pub fn recipe_by_id(recipe_id: &str) -> Option<MediaRecipeDescriptor> {
    media_recipes()
        .into_iter()
        .find(|recipe| recipe.recipe_id == recipe_id)
}

/// Builds the pinned creative-profile manifest serving
/// one recipe descriptor (SAI-235): the recipe reference
/// binds the descriptor's declared requirements digest
/// and catalog revision, and the caller supplies the
/// exact model entries, node pins, Python requirements
/// and platform-lock reference (P03/P04 identities stay
/// the caller's captured facts, never re-derived here).
/// The result still passes through
/// [`crate::media_models::CreativeModelProfile::validate`]
/// at save/resolution time.
pub fn creative_profile_for_recipe(
    descriptor: &MediaRecipeDescriptor,
    profile_id: &str,
    profile_version: &str,
    platform_lock: crate::media_models::CreativeProfileLockRef,
    models: Vec<crate::media_models::CreativeProfileModel>,
    node_pins: Vec<crate::media_deps::NodePackPin>,
    python_requirements: Vec<String>,
) -> crate::media_models::CreativeModelProfile {
    let requirements = descriptor.requirements.clone();
    crate::media_models::CreativeModelProfile {
        schema: crate::media_models::MODEL_CREATIVE_PROFILE_SCHEMA.to_string(),
        profile_id: profile_id.to_string(),
        profile_version: profile_version.to_string(),
        platform_lock,
        recipe: Some(crate::media_models::CreativeProfileRecipeRef {
            recipe_id: descriptor.recipe_id.clone(),
            recipe_version: descriptor.recipe_version.clone(),
            catalog_revision: requirements.catalog_revision.clone(),
            requirements_digest: crate::media_models::creative_requirements_digest(&requirements),
        }),
        models,
        node_pins,
        python_requirements,
        requirements: Some(requirements),
    }
}

/// Readiness of one recipe under one observation, with the
/// axes kept separate: a missing model is not a missing node
/// and neither is an unauthorized paid node.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MediaRecipeReadiness {
    /// `"ready"`, `"blocked"` or `"unknown"` (nothing was
    /// observed, so nothing can be claimed ready).
    pub status: String,
    /// Bounded English reasons behind the status.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reasons: Vec<String>,
    /// Required model filenames the snapshot does not catalog.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub missing_models: Vec<String>,
    /// Template node class types the snapshot does not catalog.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub missing_nodes: Vec<String>,
    /// Paid node classes in use that the caller did not
    /// explicitly authorize.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub paid_unauthorized: Vec<String>,
}

/// Descriptor plus readiness (AC5): what the recipe needs at
/// runtime and whether an observed catalog already satisfies
/// it, obtained without installing or running anything.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MediaRecipeDescribeReport {
    /// Report schema (`saiakera.comfy-media-recipe-describe.v1`).
    pub schema: String,
    /// The recipe descriptor itself.
    pub recipe: MediaRecipeDescriptor,
    /// Catalog revision readiness was judged under; empty
    /// when no snapshot was observed.
    pub catalog_revision: String,
    /// Model filename the readiness was judged for, when named.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Separated readiness verdict and reasons.
    pub readiness: MediaRecipeReadiness,
}

/// Assesses one recipe against an optional observed snapshot
/// and a named model: pure and read-only. Without a snapshot
/// the verdict stays `unknown` (except a statically known
/// unauthorized paid node, which blocks either way).
pub fn describe_recipe(
    descriptor: &MediaRecipeDescriptor,
    snapshot: Option<&ComfyCatalogSnapshot>,
    model: Option<&str>,
    authorized: &[String],
) -> MediaRecipeDescribeReport {
    let paid_unauthorized: Vec<String> = descriptor
        .paid_nodes_in(&descriptor.workflow)
        .into_iter()
        .filter(|class_type| !authorized.iter().any(|entry| entry == class_type))
        .collect();
    let mut reasons: Vec<String> = Vec::new();
    let mut missing_models: Vec<String> = Vec::new();
    let mut missing_nodes: Vec<String> = Vec::new();
    let status = match snapshot {
        None => {
            reasons.push(
                "catalog snapshot not observed (pass --catalog or an adopted endpoint); node and model readiness unknown"
                    .to_string(),
            );
            if model.is_none() {
                reasons.push(
                    "the recipe requires a `model` input and none was named for this assessment"
                        .to_string(),
                );
            }
            if paid_unauthorized.is_empty() {
                "unknown".to_string()
            } else {
                reasons.push(format!(
                    "paid node classes in use without explicit authorization: {}",
                    paid_unauthorized.join(", ")
                ));
                "blocked".to_string()
            }
        }
        Some(snapshot) => {
            for class_type in workflow_class_types(&descriptor.workflow) {
                if !snapshot.catalogs_node(&class_type) {
                    missing_nodes.push(class_type);
                }
            }
            if !missing_nodes.is_empty() {
                reasons.push(format!(
                    "template node classes not cataloged: {}",
                    missing_nodes.join(", ")
                ));
            }
            match model {
                Some(name) if snapshot.catalogs_model(name) => {}
                Some(name) => {
                    missing_models.push(name.to_string());
                    reasons.push(format!(
                        "required model \"{name}\" is not cataloged by the observed snapshot"
                    ));
                }
                None => reasons.push(
                    "the recipe requires a `model` input and none was named for this assessment"
                        .to_string(),
                ),
            }
            if !paid_unauthorized.is_empty() {
                reasons.push(format!(
                    "paid node classes in use without explicit authorization: {}",
                    paid_unauthorized.join(", ")
                ));
            }
            if missing_models.is_empty()
                && missing_nodes.is_empty()
                && paid_unauthorized.is_empty()
                && model.is_some()
            {
                reasons.push(
                    "every template node and the named model are cataloged and every paid node is authorized; still not execution-verified (verification is a job receipt)"
                        .to_string(),
                );
                "ready".to_string()
            } else {
                "blocked".to_string()
            }
        }
    };
    MediaRecipeDescribeReport {
        schema: COMFY_RECIPE_DESCRIBE_SCHEMA.to_string(),
        recipe: descriptor.clone(),
        catalog_revision: snapshot.map_or_else(String::new, |snap| snap.revision().to_string()),
        model: model.map(str::to_string),
        readiness: MediaRecipeReadiness {
            status,
            reasons,
            missing_models,
            missing_nodes,
            paid_unauthorized,
        },
    }
}

fn default_seed() -> u32 {
    42
}
fn default_steps() -> u32 {
    20
}
fn default_cfg() -> f64 {
    7.0
}
fn default_size() -> u16 {
    512
}

/// One typed authoring request for a recipe: what the
/// TypeScript SDK (and the CLI flags) spell, bound verbatim
/// into the compiled plan. Numeric fields carry the recipe's
/// published defaults when the author omits them.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ComfyRecipeRequest {
    /// Positive prompt, the short semantic request.
    #[serde(default)]
    pub prompt: String,
    /// Negative prompt text (may be empty).
    #[serde(default)]
    pub negative_prompt: String,
    /// Checkpoint filename the template loads.
    #[serde(default)]
    pub model: String,
    /// KSampler seed (`0..=65535` in v1, generative seed field).
    #[serde(default = "default_seed")]
    pub seed: u32,
    /// Sampling steps (`1..=65535`).
    #[serde(default = "default_steps")]
    pub steps: u32,
    /// Classifier-free guidance scale.
    #[serde(default = "default_cfg")]
    pub cfg: f64,
    /// Width in pixels.
    #[serde(default = "default_size")]
    pub width: u16,
    /// Height in pixels.
    #[serde(default = "default_size")]
    pub height: u16,
    /// Resource ids the caller explicitly authorizes (paid
    /// node classes must appear here verbatim).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub authorized: Vec<String>,
    /// Optional SAI-230 aggregate runtime lock digest
    /// (`saiakera.comfy-runtime-lock.v1`) this plan was
    /// authored against; recorded verbatim, bound by the
    /// plan digest, never re-verified here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runtime_lock_digest: Option<String>,
}

impl Default for ComfyRecipeRequest {
    fn default() -> Self {
        Self {
            prompt: String::new(),
            negative_prompt: String::new(),
            model: String::new(),
            seed: default_seed(),
            steps: default_steps(),
            cfg: default_cfg(),
            width: default_size(),
            height: default_size(),
            authorized: Vec::new(),
            runtime_lock_digest: None,
        }
    }
}

impl ComfyRecipeRequest {
    fn params(&self) -> Result<ImageParams, JobError> {
        let params = ImageParams {
            seed: self.seed,
            steps: self.steps,
            width: self.width,
            height: self.height,
        };
        // The shared bounds validation, directly on the
        // typed parameters (SAI-260: no job-input round-trip).
        params.validate().map_err(|error| {
            recipe_err(
                COMFY_RECIPE_INVALID_REQUEST,
                format!("recipe parameters are invalid: {}", error.message),
                Some("params"),
            )
        })?;
        Ok(params)
    }
}

/// One compiled declarative recipe plan: recipe identity and
/// capability, the typed inputs, the bound workflow beside
/// its template and bound digests, the derived requirements
/// in the shared SAI-228 shape, the paid node classes in
/// use, the compile-time authorizations, and the plan digest
/// binding all of it. Serializing and re-reading changes
/// nothing (round-trip).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ComfyRecipePlan {
    /// Plan schema (`saiakera.comfy-recipe-plan.v1`).
    pub schema: String,
    /// Recipe identity this plan was compiled for.
    pub recipe_id: String,
    /// Recipe version this plan was compiled under.
    pub recipe_version: String,
    /// Capability the recipe parameterizes (distinct from
    /// the recipe identity above).
    pub capability: String,
    /// Typed input: positive prompt.
    pub prompt: String,
    /// Typed input: negative prompt.
    pub negative_prompt: String,
    /// Typed input: checkpoint filename.
    pub model: String,
    /// Typed input: seed.
    pub seed: u32,
    /// Typed input: steps.
    pub steps: u32,
    /// Typed input: cfg.
    pub cfg: f64,
    /// Typed input: width in pixels.
    pub width: u16,
    /// Typed input: height in pixels.
    pub height: u16,
    /// Bound API graph (template sentinels substituted),
    /// ready to submit unchanged.
    pub workflow: Value,
    /// Blake3 of the descriptor's template document.
    pub template_digest: String,
    /// Blake3 of the canonical bound workflow.
    pub workflow_digest: String,
    /// Catalog revision the requirements were derived under;
    /// empty when compiled snapshot-less.
    pub catalog_revision: String,
    /// Declared requirements of the bound graph
    /// (`saiakera.comfy-graph-requirements.v1`).
    pub requirements: ComfyGraphRequirements,
    /// Paid node classes the bound graph actually uses.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub paid_nodes: Vec<String>,
    /// Authorizations recorded at compile time.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub authorized: Vec<String>,
    /// SAI-230 aggregate runtime lock digest recorded at
    /// compile time, when one was declared.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runtime_lock_digest: Option<String>,
    /// Blake3 of the canonical plan (this field empty).
    pub plan_digest: String,
}

impl ComfyRecipePlan {
    fn request(&self) -> ComfyRecipeRequest {
        ComfyRecipeRequest {
            prompt: self.prompt.clone(),
            negative_prompt: self.negative_prompt.clone(),
            model: self.model.clone(),
            seed: self.seed,
            steps: self.steps,
            cfg: self.cfg,
            width: self.width,
            height: self.height,
            authorized: self.authorized.clone(),
            runtime_lock_digest: self.runtime_lock_digest.clone(),
        }
    }

    fn params(&self) -> Result<ImageParams, JobError> {
        self.request().params()
    }

    /// Prompt material the bound workflow came from:
    /// descriptor template plus the plan's typed inputs.
    fn material(&self, descriptor: &MediaRecipeDescriptor) -> ComfyImageMaterial {
        ComfyImageMaterial {
            workflow: descriptor.workflow.clone(),
            prompt: self.prompt.clone(),
            negative_prompt: self.negative_prompt.clone(),
            model: self.model.clone(),
            cfg: self.cfg,
        }
    }

    /// Recomputed plan digest (this plan with the digest
    /// field empty), the value execution re-derives.
    pub fn compute_digest(&self) -> String {
        let mut probe = self.clone();
        probe.plan_digest = String::new();
        let value = serde_json::to_value(&probe).unwrap_or(Value::Null);
        blake3_hex(canonical_json(&value).as_bytes())
    }

    fn bind_digest(&self) -> String {
        blake3_hex(canonical_json(&self.workflow).as_bytes())
    }
}

/// Compiles one typed authoring request into a declarative
/// plan. With a snapshot, the bound graph is validated
/// against it first (missing model, then graph validity);
/// without one, requirements stay `unknown` and execution
/// re-checks live. Nothing is submitted or executed.
///
/// # Errors
/// [`COMFY_RECIPE_INVALID_REQUEST`] for a missing required
/// input or out-of-range parameter;
/// [`COMFY_RECIPE_PAID_UNAUTHORIZED`] for a paid node class
/// in use that `request.authorized` does not name;
/// [`COMFY_MODEL_MISSING`] when the snapshot does not catalog
/// the named model; [`COMFY_PROMPT_STALE`] (SAI-228) when
/// `expected_revision` names another snapshot;
/// [`COMFY_INVALID_WORKFLOW`] when the bound graph is
/// invalid against the snapshot.
pub fn compile_recipe_plan(
    descriptor: &MediaRecipeDescriptor,
    request: &ComfyRecipeRequest,
    snapshot: Option<&ComfyCatalogSnapshot>,
    expected_revision: Option<&str>,
) -> Result<ComfyRecipePlan, JobError> {
    descriptor.validate()?;
    if request.prompt.trim().is_empty() {
        return Err(recipe_err(
            COMFY_RECIPE_INVALID_REQUEST,
            "recipe request requires a non-empty `prompt` (the short semantic request)",
            Some("prompt"),
        ));
    }
    if request.model.trim().is_empty() {
        return Err(recipe_err(
            COMFY_RECIPE_INVALID_REQUEST,
            "recipe request requires a non-empty `model` (the template binds a checkpoint)",
            Some("model"),
        ));
    }
    let params = request.params()?;
    let material = ComfyImageMaterial {
        workflow: descriptor.workflow.clone(),
        prompt: request.prompt.clone(),
        negative_prompt: request.negative_prompt.clone(),
        model: request.model.clone(),
        cfg: request.cfg,
    };
    material.validate()?;
    let bound = material.bind(params)?;
    let paid_nodes = descriptor.paid_nodes_in(&bound);
    let unauthorized: Vec<&String> = paid_nodes
        .iter()
        .filter(|class_type| !request.authorized.iter().any(|entry| entry == *class_type))
        .collect();
    if !unauthorized.is_empty() {
        return Err(recipe_err(
            COMFY_RECIPE_PAID_UNAUTHORIZED,
            format!(
                "recipe graph uses paid node classes {} that the request did not authorize; name them explicitly in `authorized` to compile",
                unauthorized
                    .iter()
                    .map(|text| text.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            Some("authorized"),
        ));
    }
    let (requirements, catalog_revision) = match snapshot {
        Some(snapshot) => {
            if !snapshot.catalogs_model(&request.model) {
                return Err(recipe_err(
                    COMFY_MODEL_MISSING,
                    format!(
                        "required model \"{}\" is not cataloged by the observed snapshot; no plan was compiled",
                        request.model
                    ),
                    Some("model"),
                ));
            }
            let report = snapshot.validate_prompt(&bound, expected_revision)?;
            if !report.valid {
                let first = report
                    .diagnostics
                    .iter()
                    .find(|diag| diag.severity == "error")
                    .or_else(|| report.diagnostics.first());
                let detail = first.map_or_else(
                    || "unknown validation failure".to_string(),
                    |diag| format!("{} ({})", diag.message, diag.code),
                );
                return Err(recipe_err(
                    COMFY_INVALID_WORKFLOW,
                    format!(
                        "bound recipe graph is invalid against catalog revision {}: {detail}",
                        snapshot.revision()
                    ),
                    Some("workflow"),
                ));
            }
            (report.requirements, snapshot.revision().to_string())
        }
        None => (
            unknown_requirements(
                &bound,
                Some(&request.model),
                &["compiled snapshot-less; node packages unknown until a catalog is observed"],
            ),
            String::new(),
        ),
    };
    let mut plan = ComfyRecipePlan {
        schema: COMFY_RECIPE_PLAN_SCHEMA.to_string(),
        recipe_id: descriptor.recipe_id.clone(),
        recipe_version: descriptor.recipe_version.clone(),
        capability: descriptor.capability.clone(),
        prompt: request.prompt.clone(),
        negative_prompt: request.negative_prompt.clone(),
        model: request.model.clone(),
        seed: request.seed,
        steps: request.steps,
        cfg: request.cfg,
        width: request.width,
        height: request.height,
        workflow_digest: blake3_hex(canonical_json(&bound).as_bytes()),
        workflow: bound,
        template_digest: descriptor.workflow_digest.clone(),
        catalog_revision,
        requirements,
        paid_nodes,
        authorized: request.authorized.clone(),
        runtime_lock_digest: request.runtime_lock_digest.clone(),
        plan_digest: String::new(),
    };
    plan.plan_digest = plan.compute_digest();
    Ok(plan)
}

/// The pre-effect execution gate, shared by the CLI (before
/// it opens the job store) and by [`execute_recipe_plan`]:
/// schema, recipe identity/version, template and bound
/// digests, plan digest, paid authorization against the
/// run-time caller list, and — when a snapshot is observed —
/// catalog-revision staleness, model presence and bound
/// graph validity. Returns only when execution may proceed.
///
/// # Errors
/// [`COMFY_RECIPE_INVALID_REQUEST`] for a foreign document;
/// [`COMFY_RECIPE_STALE_PLAN`] for any digest, version or
/// catalog-revision drift; [`COMFY_RECIPE_PAID_UNAUTHORIZED`]
/// for a paid node class `authorized` does not name;
/// [`COMFY_MODEL_MISSING`] / [`COMFY_INVALID_WORKFLOW`] from
/// snapshot re-validation.
pub fn validate_recipe_plan(
    plan: &ComfyRecipePlan,
    descriptor: &MediaRecipeDescriptor,
    snapshot: Option<&ComfyCatalogSnapshot>,
    authorized: &[String],
) -> Result<(), JobError> {
    if plan.schema != COMFY_RECIPE_PLAN_SCHEMA {
        return Err(recipe_err(
            COMFY_RECIPE_INVALID_REQUEST,
            format!(
                "document schema \"{}\" is not {COMFY_RECIPE_PLAN_SCHEMA}; compile a plan with `media recipe plan` first",
                plan.schema
            ),
            Some("schema"),
        ));
    }
    if plan.recipe_id != descriptor.recipe_id
        || plan.recipe_version != descriptor.recipe_version
        || plan.capability != descriptor.capability
    {
        return Err(recipe_err(
            COMFY_RECIPE_STALE_PLAN,
            format!(
                "plan was compiled for recipe \"{}\" v{} over capability \"{}\"; this build runs \"{}\" v{} over \"{}\" — recompile",
                plan.recipe_id,
                plan.recipe_version,
                plan.capability,
                descriptor.recipe_id,
                descriptor.recipe_version,
                descriptor.capability
            ),
            Some("recipe_id"),
        ));
    }
    if plan.compute_digest() != plan.plan_digest {
        return Err(recipe_err(
            COMFY_RECIPE_STALE_PLAN,
            "plan_digest does not match the plan contents; the plan is stale or tampered — recompile from typed inputs",
            Some("plan_digest"),
        ));
    }
    if plan.template_digest != descriptor.workflow_digest {
        return Err(recipe_err(
            COMFY_RECIPE_STALE_PLAN,
            "plan template_digest does not match the current recipe template — recompile",
            Some("template_digest"),
        ));
    }
    if plan.bind_digest() != plan.workflow_digest {
        return Err(recipe_err(
            COMFY_RECIPE_STALE_PLAN,
            "bound workflow digest does not match the workflow in the plan — recompile",
            Some("workflow_digest"),
        ));
    }
    let params = plan.params().map_err(|error| {
        recipe_err(
            COMFY_RECIPE_STALE_PLAN,
            format!("plan parameters are no longer runnable: {}", error.message),
            Some("params"),
        )
    })?;
    let material = plan.material(descriptor);
    let rebound = material.bind(params).map_err(|error| {
        recipe_err(
            COMFY_RECIPE_STALE_PLAN,
            format!(
                "plan inputs no longer bind the recipe template: {}",
                error.message
            ),
            Some("prompt"),
        )
    })?;
    if rebound != plan.workflow {
        return Err(recipe_err(
            COMFY_RECIPE_STALE_PLAN,
            "bound workflow does not match the plan's typed inputs — recompile",
            Some("workflow"),
        ));
    }
    // Effective paid set: the union (in workflow order) of
    // what the current descriptor declares paid and what the
    // digest-bound plan recorded. A recipe revision that newly
    // declares a paid class therefore gates old plans too, and
    // a plan compiled with paid declarations against a
    // descriptor variant still gates on its recorded set. The
    // plan digest binds the recorded set against accidental
    // drift; the run-time authorization below is the gate.
    let derived_paid = descriptor.paid_nodes_in(&plan.workflow);
    let effective_paid: Vec<String> = workflow_class_types(&plan.workflow)
        .into_iter()
        .filter(|class_type| {
            derived_paid.iter().any(|paid| paid == class_type)
                || plan.paid_nodes.iter().any(|paid| paid == class_type)
        })
        .collect();
    let unauthorized: Vec<&String> = effective_paid
        .iter()
        .filter(|class_type| !authorized.iter().any(|entry| entry == *class_type))
        .collect();
    if !unauthorized.is_empty() {
        return Err(recipe_err(
            COMFY_RECIPE_PAID_UNAUTHORIZED,
            format!(
                "recipe execution uses paid node classes {} without explicit authorization; name them in --authorized to proceed (nothing was submitted)",
                unauthorized
                    .iter()
                    .map(|text| text.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            Some("authorized"),
        ));
    }
    if let Some(snapshot) = snapshot {
        if !plan.catalog_revision.is_empty() && plan.catalog_revision != snapshot.revision() {
            return Err(recipe_err(
                COMFY_RECIPE_STALE_PLAN,
                format!(
                    "plan was compiled against catalog revision \"{}\"; the authoritative snapshot is \"{}\" — recompile before executing",
                    plan.catalog_revision,
                    snapshot.revision()
                ),
                Some("catalog_revision"),
            ));
        }
        if !snapshot.catalogs_model(&plan.model) {
            return Err(recipe_err(
                COMFY_MODEL_MISSING,
                format!(
                    "required model \"{}\" is not cataloged by the observed snapshot; nothing was submitted",
                    plan.model
                ),
                Some("model"),
            ));
        }
        let report = snapshot.validate_prompt(&plan.workflow, Some(snapshot.revision()))?;
        if !report.valid {
            let first = report
                .diagnostics
                .iter()
                .find(|diag| diag.severity == "error")
                .or_else(|| report.diagnostics.first());
            let detail = first.map_or_else(
                || "unknown validation failure".to_string(),
                |diag| format!("{} ({})", diag.message, diag.code),
            );
            return Err(recipe_err(
                COMFY_INVALID_WORKFLOW,
                format!(
                    "bound recipe graph is invalid against catalog revision {}: {detail}; nothing was submitted",
                    snapshot.revision()
                ),
                Some("workflow"),
            ));
        }
    }
    Ok(())
}

/// Outcome of executing one validated recipe plan: the plan
/// identity plus the SAI-225 job outcome unchanged.
#[derive(Clone, Debug)]
pub struct ComfyRecipeOutcome {
    /// Compiled plan digest that was executed.
    pub plan_digest: String,
    /// Recipe identity that produced the image.
    pub recipe_id: String,
    /// Recipe version that produced the image.
    pub recipe_version: String,
    /// Capability the recipe parameterized.
    pub capability: String,
    /// Job execution outcome (view, receipt, handle, evidence).
    pub outcome: ComfyOutcome,
}

/// Validates the plan (see [`validate_recipe_plan`]) and, only
/// when every gate passes, submits and executes its bound
/// inputs through the existing job contract
/// ([`submit_and_execute`]). Refusals happen before the store
/// is touched by this call.
///
/// # Errors
/// Every [`validate_recipe_plan`] refusal, plus the job
/// store's and renderer's own stable codes once execution
/// legitimately starts.
#[allow(clippy::too_many_arguments)]
pub fn execute_recipe_plan(
    plan: &ComfyRecipePlan,
    descriptor: &MediaRecipeDescriptor,
    snapshot: Option<&ComfyCatalogSnapshot>,
    authorized: &[String],
    store: &JobStore,
    grant: &JobGrant,
    date: &str,
    quota: crate::budget::Amount,
    expires_on: &str,
    idempotency_key: &str,
    config: ComfyConfig,
    ctx: &OperationContext,
    hook: &mut dyn FnMut(crate::jobs::ExecPoint) -> Result<(), JobError>,
) -> Result<ComfyRecipeOutcome, JobError> {
    validate_recipe_plan(plan, descriptor, snapshot, authorized)?;
    let params = plan.params()?;
    let material = plan.material(descriptor);
    let outcome = submit_and_execute(
        store,
        grant,
        date,
        &material,
        params,
        quota,
        expires_on,
        idempotency_key,
        config,
        ctx,
        hook,
    )?;
    Ok(ComfyRecipeOutcome {
        plan_digest: plan.plan_digest.clone(),
        recipe_id: plan.recipe_id.clone(),
        recipe_version: plan.recipe_version.clone(),
        capability: plan.capability.clone(),
        outcome,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const PINNED_CATALOG: &str = include_str!("../sdk/typescript/fixtures/comfy-object-info.json");

    fn pinned_snapshot() -> ComfyCatalogSnapshot {
        let doc: Value = serde_json::from_str(PINNED_CATALOG).expect("pinned catalog parses");
        ComfyCatalogSnapshot::from_object_info(&doc).expect("pinned snapshot")
    }

    fn moved_snapshot() -> ComfyCatalogSnapshot {
        let mut doc: Value = serde_json::from_str(PINNED_CATALOG).expect("pinned catalog parses");
        doc.as_object_mut()
            .expect("catalog object")
            .insert(
                "ExtraLaterNode".to_string(),
                json!({"input": {"required": {}}, "output": ["IMAGE"], "python_module": "custom_nodes.extra"}),
            );
        ComfyCatalogSnapshot::from_object_info(&doc).expect("moved snapshot")
    }

    fn request() -> ComfyRecipeRequest {
        ComfyRecipeRequest {
            prompt: "portrait of a lighthouse keeper at dawn".to_string(),
            negative_prompt: "blurry".to_string(),
            model: "pinned.safetensors".to_string(),
            seed: 7,
            steps: 20,
            cfg: 7.0,
            width: 512,
            height: 512,
            authorized: Vec::new(),
            runtime_lock_digest: None,
        }
    }

    #[test]
    fn portrait_descriptor_distinguishes_capability_from_recipe() {
        let recipe = portrait_recipe();
        recipe.validate().expect("descriptor validates");
        assert_eq!(recipe.schema, COMFY_MEDIA_RECIPE_SCHEMA);
        assert_eq!(recipe.recipe_id, PORTRAIT_RECIPE_ID);
        assert_eq!(recipe.recipe_version, PORTRAIT_RECIPE_VERSION);
        assert_eq!(recipe.capability, MEDIA_RECIPE_CAPABILITY);
        assert_ne!(recipe.capability, recipe.recipe_id);
        let prompt = recipe
            .inputs
            .iter()
            .find(|field| field.name == "prompt")
            .expect("prompt input");
        assert!(prompt.required);
        assert!(
            recipe
                .inputs
                .iter()
                .any(|field| field.name == "model" && field.required)
        );
        assert!(recipe.outputs.iter().any(|field| field.name == "image"));
        assert!(recipe.paid_node_classes.is_empty());
        assert_eq!(
            recipe.requirements.schema,
            crate::media_comfy::COMFY_GRAPH_REQUIREMENTS_SCHEMA
        );
        assert!(
            recipe
                .requirements
                .nodes
                .iter()
                .all(|node| node.status == "unknown")
        );
        let roundtrip: MediaRecipeDescriptor =
            serde_json::from_value(serde_json::to_value(&recipe).expect("descriptor value"))
                .expect("descriptor round-trip");
        assert_eq!(roundtrip, recipe);
        assert_eq!(
            recipe_by_id(PORTRAIT_RECIPE_ID).expect("shipped recipe"),
            recipe
        );
        assert!(recipe_by_id("no-such-recipe").is_none());
    }

    #[test]
    fn compile_snapshot_less_keeps_requirements_unknown_and_digest_bound() {
        let recipe = portrait_recipe();
        let plan = compile_recipe_plan(&recipe, &request(), None, None).expect("compiles");
        assert_eq!(plan.schema, COMFY_RECIPE_PLAN_SCHEMA);
        assert_eq!(plan.capability, recipe.capability);
        assert!(plan.catalog_revision.is_empty());
        assert!(
            plan.requirements
                .nodes
                .iter()
                .all(|node| node.status == "unknown")
        );
        assert_eq!(
            plan.requirements.models[0].name.as_deref(),
            Some("pinned.safetensors")
        );
        assert_eq!(plan.requirements.models[0].status, "declared");
        assert_eq!(
            plan.workflow["4"]["inputs"]["ckpt_name"],
            json!("pinned.safetensors")
        );
        assert_eq!(
            plan.workflow["6"]["inputs"]["text"],
            json!("portrait of a lighthouse keeper at dawn")
        );
        assert_eq!(plan.workflow["3"]["inputs"]["seed"], json!(7));
        assert_eq!(plan.compute_digest(), plan.plan_digest);
        validate_recipe_plan(&plan, &recipe, None, &[]).expect("gate passes snapshot-less");
        let roundtrip: ComfyRecipePlan =
            serde_json::from_value(serde_json::to_value(&plan).expect("plan value"))
                .expect("plan round-trip");
        assert_eq!(roundtrip, plan);
    }

    #[test]
    fn compile_enforces_the_v1_executable_seed_bound() {
        // SAI-245: a recipe plan is an execution contract, so
        // compile-time authoring refuses the seeds the v1 job
        // input cannot execute — before any plan exists. 0 and
        // 65535 bind exactly; 65536 meets the stable recipe
        // refusal code with the seed named, never a clamped
        // or rounded value in the bound workflow.
        let recipe = portrait_recipe();
        for seed in [0u32, 65_535] {
            let mut ok = request();
            ok.seed = seed;
            let plan = compile_recipe_plan(&recipe, &ok, None, None)
                .expect("seed inside the v1 bound compiles");
            assert_eq!(plan.seed, seed);
            assert_eq!(plan.workflow["3"]["inputs"]["seed"], json!(seed));
            validate_recipe_plan(&plan, &recipe, None, &[]).expect("gate passes");
        }
        let mut over = request();
        over.seed = 65_536;
        let err = compile_recipe_plan(&recipe, &over, None, None)
            .expect_err("seed 65536 cannot compile into an executable plan");
        assert_eq!(err.code, COMFY_RECIPE_INVALID_REQUEST);
        assert!(
            err.message
                .contains("seed 65536 exceeds the v1 executable range 0..=65535"),
            "{}",
            err.message
        );
        assert_eq!(err.path.as_deref(), Some("params"));
    }

    #[test]
    fn compile_with_snapshot_derives_observed_requirements() {
        let recipe = portrait_recipe();
        let snapshot = pinned_snapshot();
        let plan = compile_recipe_plan(&recipe, &request(), Some(&snapshot), None)
            .expect("compiles against the pinned catalog");
        assert_eq!(plan.catalog_revision, snapshot.revision());
        assert!(
            plan.requirements
                .nodes
                .iter()
                .all(|node| node.status == "observed")
        );
        assert!(
            plan.requirements
                .node_packages
                .iter()
                .any(|pkg| pkg == "comfy.sd")
        );
        assert_eq!(
            plan.requirements.schema,
            crate::media_comfy::COMFY_GRAPH_REQUIREMENTS_SCHEMA
        );
        validate_recipe_plan(&plan, &recipe, Some(&snapshot), &[]).expect("gate passes");
    }

    #[test]
    fn compile_rejects_missing_model_stale_revision_and_bad_requests() {
        let recipe = portrait_recipe();
        let snapshot = pinned_snapshot();
        let mut bad_model = request();
        bad_model.model = "absent.safetensors".to_string();
        let err = compile_recipe_plan(&recipe, &bad_model, Some(&snapshot), None)
            .expect_err("missing model refuses");
        assert_eq!(err.code, COMFY_MODEL_MISSING);
        let err = compile_recipe_plan(
            &recipe,
            &request(),
            Some(&snapshot),
            Some("0".repeat(64).as_str()),
        )
        .expect_err("stale expected revision refuses");
        assert_eq!(err.code, crate::media_comfy::COMFY_PROMPT_STALE);
        let mut no_prompt = request();
        no_prompt.prompt.clear();
        let err =
            compile_recipe_plan(&recipe, &no_prompt, None, None).expect_err("prompt required");
        assert_eq!(err.code, COMFY_RECIPE_INVALID_REQUEST);
        let mut no_model = request();
        no_model.model.clear();
        let err = compile_recipe_plan(&recipe, &no_model, None, None).expect_err("model required");
        assert_eq!(err.code, COMFY_RECIPE_INVALID_REQUEST);
        let mut zero_steps = request();
        zero_steps.steps = 0;
        let err = compile_recipe_plan(&recipe, &zero_steps, None, None).expect_err("steps bound");
        assert_eq!(err.code, COMFY_RECIPE_INVALID_REQUEST);
    }

    #[test]
    fn paid_nodes_gate_compile_and_execution() {
        let mut recipe = portrait_recipe();
        recipe.paid_node_classes = vec!["KSampler".to_string()];
        recipe.validate().expect("paid descriptor still validates");
        let err = compile_recipe_plan(&recipe, &request(), None, None)
            .expect_err("unauthorized paid node refuses compile");
        assert_eq!(err.code, COMFY_RECIPE_PAID_UNAUTHORIZED);
        let mut authorized_request = request();
        authorized_request.authorized = vec!["KSampler".to_string()];
        let plan = compile_recipe_plan(&recipe, &authorized_request, None, None)
            .expect("explicit authorization compiles");
        assert_eq!(plan.paid_nodes, vec!["KSampler".to_string()]);
        let err = validate_recipe_plan(&plan, &recipe, None, &[])
            .expect_err("run without authorization refuses");
        assert_eq!(err.code, COMFY_RECIPE_PAID_UNAUTHORIZED);
        validate_recipe_plan(&plan, &recipe, None, &["KSampler".to_string()])
            .expect("run with authorization passes");
    }

    #[test]
    fn execution_gate_rejects_tampered_and_stale_plans() {
        let recipe = portrait_recipe();
        let snapshot = pinned_snapshot();
        let plan =
            compile_recipe_plan(&recipe, &request(), Some(&snapshot), None).expect("compiles");
        let mut tampered = plan.clone();
        tampered.prompt = "a different portrait entirely".to_string();
        let err = validate_recipe_plan(&tampered, &recipe, Some(&snapshot), &[])
            .expect_err("tampered plan is stale");
        assert_eq!(err.code, COMFY_RECIPE_STALE_PLAN);
        let moved = moved_snapshot();
        assert_ne!(moved.revision(), snapshot.revision());
        let err = validate_recipe_plan(&plan, &recipe, Some(&moved), &[])
            .expect_err("moved catalog makes the plan stale");
        assert_eq!(err.code, COMFY_RECIPE_STALE_PLAN);
        let mut foreign = plan.clone();
        foreign.schema = "saiakera.something-else.v1".to_string();
        let err = validate_recipe_plan(&foreign, &recipe, None, &[]).expect_err("foreign document");
        assert_eq!(err.code, COMFY_RECIPE_INVALID_REQUEST);
    }

    #[test]
    fn describe_readiness_tracks_observation_without_running() {
        let recipe = portrait_recipe();
        let snapshot = pinned_snapshot();
        let unseen = describe_recipe(&recipe, None, Some("pinned.safetensors"), &[]);
        assert_eq!(unseen.readiness.status, "unknown");
        assert_eq!(unseen.catalog_revision, "");
        assert_eq!(unseen.recipe.recipe_id, PORTRAIT_RECIPE_ID);
        let ready = describe_recipe(&recipe, Some(&snapshot), Some("pinned.safetensors"), &[]);
        assert_eq!(
            ready.readiness.status, "ready",
            "{:?}",
            ready.readiness.reasons
        );
        assert_eq!(ready.catalog_revision, snapshot.revision());
        let unnamed = describe_recipe(&recipe, Some(&snapshot), None, &[]);
        assert_eq!(unnamed.readiness.status, "blocked");
        let absent = describe_recipe(&recipe, Some(&snapshot), Some("absent.safetensors"), &[]);
        assert_eq!(absent.readiness.status, "blocked");
        assert_eq!(
            absent.readiness.missing_models,
            vec!["absent.safetensors".to_string()]
        );
    }
}
