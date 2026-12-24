//! Parameter variations and measured cache observation
//! (SAI-236): immutable derivation, output-target selection,
//! input classification, affinity and run observation.
//! Extracted from `media_comfy.rs` in SAI-262 behind the
//! unchanged `media_comfy` facade; execution is delegated
//! to the SAI-225 submit path in `super::execution`.

use super::catalog::node_output_types;
use super::execution::{ComfyEvidence, ComfyOutcome, submit_and_execute};
use super::{
    COMFY_OUTPUT_TARGET_UNSUPPORTED, COMFY_VARIATION_INVALID,
    ComfyCatalogSnapshot, ComfyConfig, ComfyImageMaterial, ImageParams, blake3_hex,
    canonical_json, job_err,
};
use crate::jobs::{ExecPoint, JobError, JobGrant, JobIntention, JobStore};
use crate::operation::OperationContext;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

// ---------------------------------------------------------------------------
// SAI-236 (key M07): immutable parameter variations over one
// approved base, supported-output selection, measured cache
// observations and cold/warm affinity comparison. Everything
// here is derivation or measurement over the SAI-225 adapter:
// execution still goes through [`submit_and_execute`] and the
// job store, ComfyUI still owns node caching and VRAM, and no
// run ever claims a cache hit Saiakera did not observe.

/// Schema of the input-classification report (SAI-236).
pub const COMFY_INPUT_CLASSIFICATION_SCHEMA: &str = "saiakera.comfy-input-classification.v1";
/// Schema of one measured variation-run observation (SAI-236).
pub const COMFY_RUN_OBSERVATION_SCHEMA: &str = "saiakera.comfy-run-observation.v1";
/// Schema of the cold/warm run comparison (SAI-236).
pub const COMFY_COLD_WARM_SCHEMA: &str = "saiakera.comfy-cold-warm.v1";
/// Cap on variations derived in one batch (SAI-236).
pub const MAX_VARIATIONS: usize = 32;

/// One typed parameter change applied to a variation clone.
/// The workflow template itself is never overridden: a
/// variation changes parameters, not graph structure (a new
/// structure is a new material, derived outside this API).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub enum ParamOverride {
    /// KSampler seed (`0..=65535` in v1, the seed field's range).
    Seed(u32),
    /// Sampling steps.
    Steps(u32),
    /// Width in pixels.
    Width(u16),
    /// Height in pixels.
    Height(u16),
    /// Classifier-free guidance scale.
    Cfg(f64),
    /// Positive prompt text.
    Prompt(String),
    /// Negative prompt text.
    NegativePrompt(String),
    /// Checkpoint filename.
    Model(String),
}

impl ParamOverride {
    fn field(&self) -> &'static str {
        match self {
            Self::Seed(_) => "seed",
            Self::Steps(_) => "steps",
            Self::Width(_) => "width",
            Self::Height(_) => "height",
            Self::Cfg(_) => "cfg",
            Self::Prompt(_) => "prompt",
            Self::NegativePrompt(_) => "negative_prompt",
            Self::Model(_) => "model",
        }
    }
}

/// One variation derivation request: the overrides to apply
/// and the output node ids to request (empty means every
/// supported image sink of the bound graph).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct VariationSpec {
    /// Parameter changes, in application order; each field
    /// may appear at most once.
    #[serde(default)]
    pub overrides: Vec<ParamOverride>,
    /// Requested output node ids (empty = all supported).
    #[serde(default)]
    pub targets: Vec<String>,
}

/// One immutable derived variation: cloned material and
/// parameters with overrides applied, the overrides and
/// requested targets recorded, and a deterministic id
/// binding all of it. Deriving never mutates the base.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ComfyVariation {
    /// Blake3 of the canonical derivation (workflow digest,
    /// material fingerprint, parameters, requested targets).
    pub variation_id: String,
    /// Workflow template digest inherited from the base.
    pub workflow_digest: String,
    /// Material fingerprint after overrides.
    pub material_fingerprint: String,
    /// Bound prompt material (clone; the base is untouched).
    pub material: ComfyImageMaterial,
    /// Bound image parameters after overrides.
    pub params: ImageParams,
    /// Overrides that produced this variation, verbatim.
    pub overrides: Vec<ParamOverride>,
    /// Requested output node ids, sorted (empty = all
    /// supported sinks).
    pub requested_targets: Vec<String>,
}

fn variation_err(message: impl Into<String>, path: Option<&str>) -> JobError {
    JobError {
        code: COMFY_VARIATION_INVALID,
        message: message.into(),
        path: path.map(str::to_string),
    }
}

/// Derives one immutable variation from a base material and
/// base parameters. Overrides apply to clones only; the
/// result is revalidated through the submission paths
/// (parameter bounds, material shape, sentinel binding).
///
/// # Errors
/// [`COMFY_VARIATION_INVALID`] for a repeated override field,
/// duplicate requested targets or invalid parameters;
/// [`COMFY_OUTPUT_TARGET_UNSUPPORTED`] when an explicitly
/// requested target is not a supported image sink of the
/// bound graph; [`super::COMFY_INVALID_WORKFLOW`] when the base
/// material or its binding is invalid.
pub fn derive_variation(
    base_material: &ComfyImageMaterial,
    base_params: ImageParams,
    overrides: &[ParamOverride],
    requested_targets: &[String],
    snapshot: Option<&ComfyCatalogSnapshot>,
) -> Result<ComfyVariation, JobError> {
    let mut material = base_material.clone();
    let mut params = base_params;
    let mut seen: Vec<&'static str> = Vec::new();
    for item in overrides {
        let field = item.field();
        if seen.contains(&field) {
            return Err(variation_err(
                format!("field \"{field}\" is overridden twice in one variation"),
                Some(field),
            ));
        }
        seen.push(field);
        match item {
            ParamOverride::Seed(value) => params.seed = *value,
            ParamOverride::Steps(value) => params.steps = *value,
            ParamOverride::Width(value) => params.width = *value,
            ParamOverride::Height(value) => params.height = *value,
            ParamOverride::Cfg(value) => material.cfg = *value,
            ParamOverride::Prompt(value) => material.prompt = value.clone(),
            ParamOverride::NegativePrompt(value) => material.negative_prompt = value.clone(),
            ParamOverride::Model(value) => material.model = value.clone(),
        }
    }
    params.validate().map_err(|error| {
        variation_err(
            format!("variation parameters are invalid: {}", error.message),
            Some("variation.params"),
        )
    })?;
    material.validate()?;
    let bound = material.bind(params)?;
    let mut targets = requested_targets.to_vec();
    targets.sort();
    if targets.windows(2).any(|pair| pair[0] == pair[1]) {
        return Err(variation_err(
            "requested output targets contain a duplicate node id",
            Some("variation.targets"),
        ));
    }
    if !targets.is_empty() {
        let supported = select_output_targets(&bound, snapshot);
        for target in &targets {
            let verdict = supported.iter().find(|entry| &entry.node_id == target);
            match verdict {
                Some(entry) if entry.supported => {}
                Some(entry) => {
                    return Err(job_err(
                        COMFY_OUTPUT_TARGET_UNSUPPORTED,
                        format!(
                            "requested output target \"{target}\" ({}) is not supported: {}",
                            entry.class_type, entry.reason
                        ),
                    ));
                }
                None => {
                    return Err(job_err(
                        COMFY_OUTPUT_TARGET_UNSUPPORTED,
                        format!(
                            "requested output target \"{target}\" is not a node of the bound graph"
                        ),
                    ));
                }
            }
        }
    }
    let canonical = serde_json::json!({
        "workflow_digest": material.workflow_digest(),
        "material_fingerprint": material.fingerprint(),
        "seed": params.seed,
        "steps": params.steps,
        "width": params.width,
        "height": params.height,
        "targets": targets,
    });
    Ok(ComfyVariation {
        variation_id: blake3_hex(canonical_json(&canonical).as_bytes()),
        workflow_digest: material.workflow_digest(),
        material_fingerprint: material.fingerprint(),
        material,
        params,
        overrides: overrides.to_vec(),
        requested_targets: targets,
    })
}

/// Derives a bounded batch of variations from one base.
/// Derivation is pure: nothing is submitted or executed, and
/// the base material/parameters are never mutated.
///
/// # Errors
/// [`COMFY_VARIATION_INVALID`] for an empty or oversized
/// batch or duplicate variation ids within it; otherwise the
/// [`derive_variation`] refusals, per spec.
pub fn derive_variations(
    base_material: &ComfyImageMaterial,
    base_params: ImageParams,
    specs: &[VariationSpec],
    snapshot: Option<&ComfyCatalogSnapshot>,
) -> Result<Vec<ComfyVariation>, JobError> {
    if specs.is_empty() {
        return Err(variation_err(
            "at least one variation spec is required",
            Some("variation.specs"),
        ));
    }
    if specs.len() > MAX_VARIATIONS {
        return Err(variation_err(
            format!(
                "variation batch of {} exceeds the {MAX_VARIATIONS} bound",
                specs.len()
            ),
            Some("variation.specs"),
        ));
    }
    let mut derived: Vec<ComfyVariation> = Vec::new();
    for spec in specs {
        let variation = derive_variation(
            base_material,
            base_params,
            &spec.overrides,
            &spec.targets,
            snapshot,
        )?;
        if derived
            .iter()
            .any(|entry| entry.variation_id == variation.variation_id)
        {
            return Err(variation_err(
                format!(
                    "variation {} is derived twice in one batch; each spec must change the derivation",
                    &variation.variation_id[..16]
                ),
                Some("variation.specs"),
            ));
        }
        derived.push(variation);
    }
    Ok(derived)
}

impl ComfyVariation {
    /// Deterministic idempotency key for this variation:
    /// replaying the same derivation replays the same job.
    pub fn idempotency_key(&self) -> String {
        format!("var-{}", self.variation_id)
    }

    /// The exact job intention binding this variation.
    /// Quota/expiry stay caller-declared; the store enforces
    /// cap unit, grants and idempotency as usual.
    pub fn intention(
        &self,
        project_id: impl Into<String>,
        owner: impl Into<String>,
        quota: crate::budget::Amount,
        expires_on: impl Into<String>,
    ) -> JobIntention {
        self.material.intention(
            project_id,
            owner,
            self.idempotency_key(),
            self.params,
            quota,
            expires_on,
        )
    }
}

/// Built-in node classes this adapter knows without a
/// catalog snapshot (SAI-236 snapshot-less rules; a snapshot
/// always overrides them with observed facts).
const BUILTIN_KNOWN_CLASSES: [&str; 7] = [
    "CheckpointLoaderSimple",
    "EmptyLatentImage",
    "CLIPTextEncode",
    "KSampler",
    "VAEDecode",
    "SaveImage",
    "PreviewImage",
];

/// Built-in image-sink classes (snapshot-less rule).
const BUILTIN_IMAGE_SINKS: [&str; 2] = ["SaveImage", "PreviewImage"];

/// One graph node's output-target verdict (SAI-236 AC1):
/// whether selecting this node as a requested output target
/// is supported by the bound graph and, when a snapshot is
/// given, by the server's observed catalog.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ComfyOutputTarget {
    /// Graph node id, verbatim.
    pub node_id: String,
    /// Node class type, verbatim.
    pub class_type: String,
    /// Whether this node is a supported image-output target.
    pub supported: bool,
    /// `image_sink`, `other` or `unknown`.
    pub kind: String,
    /// Why this verdict was reached (bounded, verbatim facts).
    pub reason: String,
}

/// Selects the supported output targets of a bound graph,
/// one verdict per graph node, sorted by node id. With a
/// snapshot, support is observed: the node must be cataloged
/// as an output node with an `IMAGE` output. Without one,
/// only the builtin sinks (`SaveImage`, `PreviewImage`)
/// qualify; unknown classes stay `unknown`, never supported.
pub fn select_output_targets(
    graph: &Value,
    snapshot: Option<&ComfyCatalogSnapshot>,
) -> Vec<ComfyOutputTarget> {
    let mut targets: Vec<ComfyOutputTarget> = Vec::new();
    let Some(nodes) = graph.as_object() else {
        return targets;
    };
    let mut ids: Vec<&String> = nodes.keys().collect();
    ids.sort();
    for node_id in ids {
        let class_type = nodes
            .get(node_id)
            .and_then(|node| node.get("class_type"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let target = match snapshot {
            Some(snapshot) => match snapshot.nodes.get(&class_type) {
                Some(cataloged) => {
                    let output_node = cataloged
                        .raw
                        .get("output_node")
                        .and_then(Value::as_bool)
                        .unwrap_or(false);
                    let has_image = node_output_types(&cataloged.raw)
                        .iter()
                        .any(|kind| kind.contains("IMAGE"));
                    if output_node && has_image {
                        ComfyOutputTarget {
                            node_id: node_id.clone(),
                            class_type,
                            supported: true,
                            kind: "image_sink".to_string(),
                            reason: "cataloged output node with an IMAGE output".to_string(),
                        }
                    } else if output_node {
                        ComfyOutputTarget {
                            node_id: node_id.clone(),
                            class_type,
                            supported: false,
                            kind: "other".to_string(),
                            reason: "cataloged output node without an IMAGE output".to_string(),
                        }
                    } else {
                        ComfyOutputTarget {
                            node_id: node_id.clone(),
                            class_type,
                            supported: false,
                            kind: "other".to_string(),
                            reason: "not an output node in the observed catalog".to_string(),
                        }
                    }
                }
                None => ComfyOutputTarget {
                    node_id: node_id.clone(),
                    class_type,
                    supported: false,
                    kind: "unknown".to_string(),
                    reason: format!(
                        "node class not observed in catalog revision {}; support unknown",
                        snapshot.revision()
                    ),
                },
            },
            None => {
                if BUILTIN_IMAGE_SINKS.contains(&class_type.as_str()) {
                    ComfyOutputTarget {
                        node_id: node_id.clone(),
                        class_type,
                        supported: true,
                        kind: "image_sink".to_string(),
                        reason: "builtin image sink (snapshot-less rule)".to_string(),
                    }
                } else if BUILTIN_KNOWN_CLASSES.contains(&class_type.as_str()) {
                    ComfyOutputTarget {
                        node_id: node_id.clone(),
                        class_type,
                        supported: false,
                        kind: "other".to_string(),
                        reason: "builtin node that is not an image sink".to_string(),
                    }
                } else {
                    ComfyOutputTarget {
                        node_id: node_id.clone(),
                        class_type,
                        supported: false,
                        kind: "unknown".to_string(),
                        reason: "class not observed and not a builtin sink; support unknown"
                            .to_string(),
                    }
                }
            }
        };
        targets.push(target);
    }
    targets
}

/// Determinism class of one bound graph input (SAI-236 AC3).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum InputClass {
    /// Literal or link to a deterministic node, under the
    /// stated v1 rules; eligible for a reuse claim.
    Deterministic,
    /// The node embeds entropy, time or network access under
    /// the stated v1 rules; never eligible.
    NonIdempotent,
    /// Cannot be established from the graph and snapshot;
    /// never eligible, and never silently treated as either.
    Unknown,
}

/// One classified bound-graph input (SAI-236 AC3).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ClassifiedInput {
    /// Graph node id owning the input.
    pub node_id: String,
    /// Owning node class type, verbatim.
    pub class_type: String,
    /// Input field name, verbatim.
    pub input_name: String,
    /// Determinism class under the v1 rules.
    pub class: InputClass,
    /// Why this class was assigned.
    pub reason: String,
}

/// Classification of every input of one bound graph
/// (SAI-236 AC3): `reuse_eligible` is true only when every
/// classified input is deterministic. Any `unknown` or
/// `non_idempotent` input blocks the claim and is named in
/// `blockers`, even if the server later reports cached
/// nodes: eligibility is Saiakera's gate, cache events are
/// the server's facts, and the two never launder each other.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct InputClassificationReport {
    /// Report schema (`saiakera.comfy-input-classification.v1`).
    pub schema: String,
    /// Every bound input, sorted by node id then input name.
    pub inputs: Vec<ClassifiedInput>,
    /// True only when every input is deterministic.
    pub reuse_eligible: bool,
    /// One `node/input: reason` entry per blocking input.
    pub blockers: Vec<String>,
}

/// Node-level v1 entropy rule: a node embeds entropy, time
/// or network access when its class names random/time/
/// download behavior without a literal seed input, or its
/// seed control spells `randomize`. Returning `Some` names
/// the matched rule; everything else is decided per input.
fn entropy_reason(class_type: &str, inputs: &serde_json::Map<String, Value>) -> Option<String> {
    let lowered = class_type.to_lowercase();
    let has_literal_seed = ["seed", "noise_seed", "control_seed"].iter().any(|name| {
        inputs
            .get(*name)
            .is_some_and(|value| !value.is_array() && !value.is_string())
    });
    if lowered.contains("random") && !has_literal_seed {
        return Some(format!(
            "node class \"{class_type}\" names random behavior without a literal seed input"
        ));
    }
    if lowered.contains("timestamp")
        || lowered.contains("currenttime")
        || lowered.contains("datetime")
    {
        return Some(format!(
            "node class \"{class_type}\" names time-derived values"
        ));
    }
    if lowered.contains("download") {
        return Some(format!(
            "node class \"{class_type}\" names network retrieval"
        ));
    }
    if inputs
        .get("control_after_generate")
        .and_then(Value::as_str)
        .is_some_and(|control| control == "randomize")
    {
        return Some("seed control is `randomize`".to_string());
    }
    None
}

fn snapshot_input_names(cataloged_raw: &Value) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    if let Some(sections) = cataloged_raw.get("input").and_then(Value::as_object) {
        for section in ["required", "optional"] {
            if let Some(fields) = sections.get(section).and_then(Value::as_object) {
                for name in fields.keys() {
                    if !names.contains(name) {
                        names.push(name.clone());
                    }
                }
            }
        }
    }
    names
}

fn class_known(
    class_type: &str,
    graph: &serde_json::Map<String, Value>,
    node_id: &str,
    snapshot: Option<&ComfyCatalogSnapshot>,
) -> bool {
    let _ = graph;
    let _ = node_id;
    match snapshot {
        Some(snapshot) => {
            snapshot.catalogs_node(class_type) || BUILTIN_KNOWN_CLASSES.contains(&class_type)
        }
        None => BUILTIN_KNOWN_CLASSES.contains(&class_type),
    }
}

/// Classifies every input of a bound graph under the v1
/// rules documented on [`InputClass`]. Pure: no server is
/// contacted, and unknown stays unknown rather than being
/// rounded to the nearest comfortable answer.
pub fn classify_graph_inputs(
    graph: &Value,
    snapshot: Option<&ComfyCatalogSnapshot>,
) -> InputClassificationReport {
    let mut classified: Vec<ClassifiedInput> = Vec::new();
    let Some(nodes) = graph.as_object() else {
        return InputClassificationReport {
            schema: COMFY_INPUT_CLASSIFICATION_SCHEMA.to_string(),
            inputs: classified,
            reuse_eligible: false,
            blockers: vec!["graph is not a node object".to_string()],
        };
    };
    // Node-level entropy verdicts first (link propagation
    // reads them).
    let mut entropy: std::collections::BTreeMap<String, String> = std::collections::BTreeMap::new();
    for (node_id, node) in nodes {
        let class_type = node
            .get("class_type")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let empty = serde_json::Map::new();
        let inputs = node
            .get("inputs")
            .and_then(Value::as_object)
            .unwrap_or(&empty);
        if let Some(reason) = entropy_reason(class_type, inputs) {
            entropy.insert(node_id.clone(), reason);
        }
    }
    let mut ids: Vec<&String> = nodes.keys().collect();
    ids.sort();
    for node_id in ids {
        let node = nodes.get(node_id).expect("sorted graph keys");
        let class_type = node
            .get("class_type")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let Some(inputs) = node.get("inputs").and_then(Value::as_object) else {
            continue;
        };
        let mut names: Vec<&String> = inputs.keys().collect();
        names.sort();
        for input_name in names {
            let value = inputs.get(input_name).expect("sorted input keys");
            let verdict = classify_one_input(
                node_id,
                &class_type,
                input_name,
                value,
                nodes,
                snapshot,
                &entropy,
            );
            classified.push(verdict);
        }
    }
    let blockers: Vec<String> = classified
        .iter()
        .filter(|entry| entry.class != InputClass::Deterministic)
        .map(|entry| format!("{}/{}: {}", entry.node_id, entry.input_name, entry.reason))
        .collect();
    let reuse_eligible = !classified.is_empty()
        && classified
            .iter()
            .all(|e| e.class == InputClass::Deterministic);
    InputClassificationReport {
        schema: COMFY_INPUT_CLASSIFICATION_SCHEMA.to_string(),
        inputs: classified,
        reuse_eligible,
        blockers,
    }
}

#[allow(clippy::too_many_arguments)]
fn classify_one_input(
    node_id: &str,
    class_type: &str,
    input_name: &str,
    value: &Value,
    graph: &serde_json::Map<String, Value>,
    snapshot: Option<&ComfyCatalogSnapshot>,
    entropy: &std::collections::BTreeMap<String, String>,
) -> ClassifiedInput {
    let make = |class: InputClass, reason: String| ClassifiedInput {
        node_id: node_id.to_string(),
        class_type: class_type.to_string(),
        input_name: input_name.to_string(),
        class,
        reason,
    };
    if let Some(reason) = entropy.get(node_id) {
        return make(InputClass::NonIdempotent, reason.clone());
    }
    if let Some(snapshot) = snapshot {
        match snapshot.nodes.get(class_type) {
            Some(cataloged) => {
                let spelled = snapshot_input_names(&cataloged.raw);
                if !spelled.iter().any(|name| name == input_name) {
                    return make(
                        InputClass::Unknown,
                        "input is not in the observed catalog schema".to_string(),
                    );
                }
            }
            None if !BUILTIN_KNOWN_CLASSES.contains(&class_type) => {
                return make(
                    InputClass::Unknown,
                    format!(
                        "node class not observed in catalog revision {}",
                        snapshot.revision()
                    ),
                );
            }
            None => {}
        }
    } else if !BUILTIN_KNOWN_CLASSES.contains(&class_type) {
        return make(
            InputClass::Unknown,
            "node class not observed (snapshot-less classification)".to_string(),
        );
    }
    if let Some(link) = value.as_array() {
        let source_id = link.first().and_then(Value::as_str).unwrap_or_default();
        let Some(source) = graph.get(source_id) else {
            return make(
                InputClass::Unknown,
                format!("link names missing source node \"{source_id}\""),
            );
        };
        if let Some(reason) = entropy.get(source_id) {
            return make(
                InputClass::NonIdempotent,
                format!("link to non-idempotent node \"{source_id}\": {reason}"),
            );
        }
        let source_class = source
            .get("class_type")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if !class_known(source_class, graph, source_id, snapshot) {
            return make(
                InputClass::Unknown,
                format!(
                    "link source node \"{source_id}\" class \"{source_class}\" is not observed"
                ),
            );
        }
        return make(
            InputClass::Deterministic,
            format!("link to deterministic node \"{source_id}\""),
        );
    }
    if value
        .as_str()
        .is_some_and(|text| text.contains("{{saiakera."))
    {
        return make(
            InputClass::Unknown,
            "unresolved dynamic value (unbound sentinel)".to_string(),
        );
    }
    make(InputClass::Deterministic, "literal value".to_string())
}

/// Caller-declared affinity context for one managed runtime
/// (SAI-236 AC5): the private instance id (SAI-232 manifest
/// identity) and/or catalog revision the run is measured
/// against. Both stay optional; an absent axis is reported
/// as absent, never invented.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AffinityContext {
    /// Managed runtime instance id, when the run targets a
    /// privately installed instance.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runtime_instance_id: Option<String>,
    /// Catalog revision observed for the target, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub catalog_revision: Option<String>,
}

/// Measured affinity identity of one run (SAI-236 AC2/AC5):
/// endpoint, observed server version, optional catalog
/// revision and runtime instance, and the workflow digest,
/// bound into one key. Affinity is a label on evidence;
/// ComfyUI's own process still owns every cache and VRAM
/// decision, and no mutable state is shared through this key.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ComfyAffinity {
    /// Adopted server origin the run measured against.
    pub endpoint: String,
    /// Server version observed at probe time.
    pub server_version: String,
    /// Catalog revision, when the caller bound one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub catalog_revision: Option<String>,
    /// Managed runtime instance id, when bound.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runtime_instance_id: Option<String>,
    /// Workflow template digest the run executed.
    pub workflow_digest: String,
    /// Blake3 of the canonical affinity fields above.
    pub key: String,
}

/// Builds the measured affinity identity of a run from its
/// endpoint, observed server version and optional revision
/// axes.
pub fn affinity_of(
    endpoint: &str,
    server_version: &str,
    catalog_revision: Option<&str>,
    runtime_instance_id: Option<&str>,
    workflow_digest: &str,
) -> ComfyAffinity {
    let canonical = serde_json::json!({
        "endpoint": endpoint,
        "server_version": server_version,
        "catalog_revision": catalog_revision,
        "runtime_instance_id": runtime_instance_id,
        "workflow_digest": workflow_digest,
    });
    ComfyAffinity {
        endpoint: endpoint.to_string(),
        server_version: server_version.to_string(),
        catalog_revision: catalog_revision.map(str::to_string),
        runtime_instance_id: runtime_instance_id.map(str::to_string),
        workflow_digest: workflow_digest.to_string(),
        key: blake3_hex(canonical_json(&canonical).as_bytes()),
    }
}

/// Relation between two measured affinities: `same_instance`
/// (identical keys), `different_instance` (different
/// endpoint or runtime instance), `different_revision`
/// (same endpoint, different server/catalog/workflow
/// revision) or `unknown` (keys differ on an axis that has
/// no declared incompatibility).
pub fn affinity_relation(a: &ComfyAffinity, b: &ComfyAffinity) -> &'static str {
    if a.key == b.key {
        return "same_instance";
    }
    let runtime_clash = match (&a.runtime_instance_id, &b.runtime_instance_id) {
        (Some(left), Some(right)) => left != right,
        _ => false,
    };
    if a.endpoint != b.endpoint || runtime_clash {
        return "different_instance";
    }
    let catalog_clash = match (&a.catalog_revision, &b.catalog_revision) {
        (Some(left), Some(right)) => left != right,
        _ => false,
    };
    if a.server_version != b.server_version
        || catalog_clash
        || a.workflow_digest != b.workflow_digest
    {
        return "different_revision";
    }
    "unknown"
}

/// One measured variation run (SAI-236 AC3/AC4): timings and
/// poll counts from the actual render, the cache nodes the
/// server itself reported (or `unknown` when it reported
/// none), the reuse-eligibility gate from input
/// classification, and full/partial delivery measured
/// against both the requested targets and every supported
/// sink. `partial_execution` names whether a subset request
/// could have run partially: the legacy API has no such
/// mode, so any strict subset is `unsupported_by_legacy_api`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ComfyRunObservation {
    /// Observation schema (`saiakera.comfy-run-observation.v1`).
    pub schema: String,
    /// Variation this run measured.
    pub variation_id: String,
    /// Measured affinity identity of the run.
    pub affinity: ComfyAffinity,
    /// Server prompt id rendered.
    pub prompt_id: String,
    /// Deterministic client id presented.
    pub client_id: String,
    /// Whether an earlier submission was adopted (SAI-225
    /// reconciliation, not a node-cache claim).
    pub adopted_existing: bool,
    /// Render wall time in milliseconds, measured.
    pub duration_ms: u64,
    /// History polls issued until completion, measured.
    pub poll_count: u64,
    /// Polls that found the prompt still pending, measured.
    pub pending_polls: u64,
    /// Node ids the server reported as cached; empty when
    /// unreported.
    pub server_reported_cached_nodes: Vec<String>,
    /// `reported_by_server` only when the server reported
    /// cached nodes; otherwise `unknown`. Timing never
    /// promotes this to a hit.
    pub cache_claim: String,
    /// Reuse eligibility from input classification (AC3).
    pub reuse_eligible: bool,
    /// Blocking inputs when not eligible.
    pub reuse_blockers: Vec<String>,
    /// Effective requested targets (all supported sinks when
    /// the variation requested none), sorted.
    pub requested_targets: Vec<String>,
    /// Every supported image sink of the bound graph, sorted.
    pub supported_targets: Vec<String>,
    /// Node ids the server history actually delivered, sorted.
    pub delivered_targets: Vec<String>,
    /// Delivery vs the effective request: `full`, `partial`
    /// or `empty`.
    pub completeness: String,
    /// Delivery vs every supported sink: `full`, `partial`
    /// or `empty`.
    pub supported_coverage: String,
    /// `unsupported_by_legacy_api` when the effective request
    /// is a strict subset of the supported sinks, else
    /// `not_applicable`.
    pub partial_execution: String,
}

fn coverage(delivered: &[String], wanted: &[String]) -> String {
    if delivered.is_empty() {
        return "empty".to_string();
    }
    if wanted.iter().all(|id| delivered.contains(id)) {
        "full".to_string()
    } else {
        "partial".to_string()
    }
}

/// Builds the measured observation of one variation run from
/// its render evidence: the bound graph is re-derived from
/// the variation (never from server claims), inputs are
/// classified, targets are selected, and affinity is bound
/// from the evidence endpoint/version plus the caller's
/// revision axes.
///
/// # Errors
/// [`super::COMFY_INVALID_WORKFLOW`] when the variation no longer
/// binds (should be unreachable for a derived variation).
pub fn observe_variation_run(
    variation: &ComfyVariation,
    evidence: &ComfyEvidence,
    context: &AffinityContext,
    snapshot: Option<&ComfyCatalogSnapshot>,
) -> Result<ComfyRunObservation, JobError> {
    let graph = variation.material.bind(variation.params)?;
    let classification = classify_graph_inputs(&graph, snapshot);
    let supported_targets: Vec<String> = select_output_targets(&graph, snapshot)
        .into_iter()
        .filter(|target| target.supported)
        .map(|target| target.node_id)
        .collect();
    let requested_targets = if variation.requested_targets.is_empty() {
        supported_targets.clone()
    } else {
        variation.requested_targets.clone()
    };
    let mut delivered_targets: Vec<String> = Vec::new();
    for output in &evidence.outputs {
        if !delivered_targets.contains(&output.node_id) {
            delivered_targets.push(output.node_id.clone());
        }
    }
    delivered_targets.sort();
    let partial_execution = if requested_targets.len() < supported_targets.len() {
        "unsupported_by_legacy_api".to_string()
    } else {
        "not_applicable".to_string()
    };
    Ok(ComfyRunObservation {
        schema: COMFY_RUN_OBSERVATION_SCHEMA.to_string(),
        variation_id: variation.variation_id.clone(),
        affinity: affinity_of(
            &evidence.endpoint,
            &evidence.server_version,
            context.catalog_revision.as_deref(),
            context.runtime_instance_id.as_deref(),
            &evidence.workflow_digest,
        ),
        prompt_id: evidence.prompt_id.clone(),
        client_id: evidence.client_id.clone(),
        adopted_existing: evidence.adopted_existing,
        duration_ms: evidence.duration_ms,
        poll_count: evidence.poll_count,
        pending_polls: evidence.pending_polls,
        server_reported_cached_nodes: evidence.server_reported_cached_nodes.clone(),
        cache_claim: if evidence.server_reported_cached_nodes.is_empty() {
            "unknown".to_string()
        } else {
            "reported_by_server".to_string()
        },
        reuse_eligible: classification.reuse_eligible,
        reuse_blockers: classification.blockers,
        completeness: coverage(&delivered_targets, &requested_targets),
        supported_coverage: coverage(&delivered_targets, &supported_targets),
        partial_execution,
        requested_targets,
        supported_targets,
        delivered_targets,
    })
}

/// Cold/warm comparison of two measured runs (SAI-236
/// AC4/AC5): durations, poll counts, cache claims and
/// delivery verdicts side by side, the affinity relation
/// between the runs, and a verdict that only ever describes
/// what was measured — a faster warm run with no server
/// cache report stays `cache_unreported`, never a hit.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ComfyColdWarmComparison {
    /// Report schema (`saiakera.comfy-cold-warm.v1`).
    pub schema: String,
    /// `same_instance`, `different_instance`,
    /// `different_revision` or `unknown`.
    pub affinity_relation: String,
    /// Whether both runs measured the same affinity key.
    pub same_affinity: bool,
    /// First (cold) run duration in milliseconds, measured.
    pub cold_duration_ms: u64,
    /// Second (warm) run duration in milliseconds, measured.
    pub warm_duration_ms: u64,
    /// Warm minus cold duration (negative means warm faster).
    pub duration_delta_ms: i64,
    /// History polls of the cold run.
    pub cold_poll_count: u64,
    /// History polls of the warm run.
    pub warm_poll_count: u64,
    /// Pending polls of the cold run.
    pub cold_pending_polls: u64,
    /// Pending polls of the warm run.
    pub warm_pending_polls: u64,
    /// Cache claim of the cold run (`unknown` or
    /// `reported_by_server`).
    pub cold_cache_claim: String,
    /// Cache claim of the warm run.
    pub warm_cache_claim: String,
    /// Cached nodes the cold run's server reported.
    pub cold_server_reported_cached_nodes: Vec<String>,
    /// Cached nodes the warm run's server reported.
    pub warm_server_reported_cached_nodes: Vec<String>,
    /// Reuse eligibility of the cold run's graph.
    pub cold_reuse_eligible: bool,
    /// Reuse eligibility of the warm run's graph.
    pub warm_reuse_eligible: bool,
    /// Delivery completeness of the cold run vs its request.
    pub cold_completeness: String,
    /// Delivery completeness of the warm run vs its request.
    pub warm_completeness: String,
    /// Measured verdict (see module docs): describes timing
    /// and reports, never infers a cache hit.
    pub verdict: String,
}

/// Compares a cold (first) run against a later (warm) run.
/// Pure projection of the two observations.
pub fn compare_runs(
    cold: &ComfyRunObservation,
    warm: &ComfyRunObservation,
) -> ComfyColdWarmComparison {
    let relation = affinity_relation(&cold.affinity, &warm.affinity);
    let verdict = if relation != "same_instance" {
        "incompatible_affinity_measured_without_sharing".to_string()
    } else if warm.cache_claim == "reported_by_server" {
        "same_instance_server_reported_cache".to_string()
    } else {
        "same_instance_timing_measured_cache_unreported".to_string()
    };
    ComfyColdWarmComparison {
        schema: COMFY_COLD_WARM_SCHEMA.to_string(),
        affinity_relation: relation.to_string(),
        same_affinity: cold.affinity.key == warm.affinity.key,
        cold_duration_ms: cold.duration_ms,
        warm_duration_ms: warm.duration_ms,
        duration_delta_ms: i64::try_from(warm.duration_ms).unwrap_or(i64::MAX)
            - i64::try_from(cold.duration_ms).unwrap_or(i64::MAX),
        cold_poll_count: cold.poll_count,
        warm_poll_count: warm.poll_count,
        cold_pending_polls: cold.pending_polls,
        warm_pending_polls: warm.pending_polls,
        cold_cache_claim: cold.cache_claim.clone(),
        warm_cache_claim: warm.cache_claim.clone(),
        cold_server_reported_cached_nodes: cold.server_reported_cached_nodes.clone(),
        warm_server_reported_cached_nodes: warm.server_reported_cached_nodes.clone(),
        cold_reuse_eligible: cold.reuse_eligible,
        warm_reuse_eligible: warm.reuse_eligible,
        cold_completeness: cold.completeness.clone(),
        warm_completeness: warm.completeness.clone(),
        verdict,
    }
}

/// Outcome of [`execute_variation`]: the immutable
/// variation, the SAI-225 execution outcome, and the
/// measured observation when this call actually rendered
/// (`None` on an idempotent replay, which measured nothing
/// new).
#[derive(Clone, Debug)]
pub struct VariationOutcome {
    /// Variation that was executed.
    pub variation: ComfyVariation,
    /// Submission/execution outcome from the job store.
    pub outcome: ComfyOutcome,
    /// Measured run observation, when rendered now.
    pub observation: Option<ComfyRunObservation>,
}

/// Executes one derived variation through the existing job
/// contract (a thin wrapper over [`submit_and_execute`] with
/// the variation's material, parameters and derived
/// idempotency key) and measures its observation when it
/// renders. Sequential caller loops are the scheduling
/// story: no new scheduler, no shared mutable state between
/// profiles, each variation an independent job.
///
/// # Errors
/// The [`submit_and_execute`] refusals, plus
/// [`super::COMFY_INVALID_WORKFLOW`] from observation binding.
#[allow(clippy::too_many_arguments)]
pub fn execute_variation(
    store: &JobStore,
    grant: &JobGrant,
    date: &str,
    variation: &ComfyVariation,
    quota: crate::budget::Amount,
    expires_on: &str,
    config: ComfyConfig,
    ctx: &OperationContext,
    hook: &mut dyn FnMut(ExecPoint) -> Result<(), JobError>,
    affinity_context: &AffinityContext,
    snapshot: Option<&ComfyCatalogSnapshot>,
) -> Result<VariationOutcome, JobError> {
    let outcome = submit_and_execute(
        store,
        grant,
        date,
        &variation.material,
        variation.params,
        quota,
        expires_on,
        &variation.idempotency_key(),
        config,
        ctx,
        hook,
    )?;
    let observation = match &outcome.evidence {
        Some(evidence) => Some(observe_variation_run(
            variation,
            evidence,
            affinity_context,
            snapshot,
        )?),
        None => None,
    };
    Ok(VariationOutcome {
        variation: variation.clone(),
        outcome,
        observation,
    })
}
