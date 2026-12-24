//! Typed prompt validation (SAI-228) and blueprint import /
//! composition (SAI-229) over one authoritative catalog
//! snapshot. Pure over the snapshot: no submission, poll or
//! execution happens here. Extracted from `media_comfy.rs`
//! in SAI-261 behind the unchanged `media_comfy` facade.

use super::catalog::{CatalogNode, MODEL_SUFFIXES, node_output_types, raw_string_list};
use super::{
    COMFY_INVALID_WORKFLOW, COMFY_PROMPT_DANGLING, COMFY_PROMPT_MISSING_INPUT, COMFY_PROMPT_STALE,
    COMFY_PROMPT_TYPE_MISMATCH, COMFY_PROMPT_UNKNOWN_INPUT, COMFY_PROMPT_UNKNOWN_NODE,
    COMFY_PROMPT_UNRESOLVED, ComfyCatalogSnapshot, ComfyConfig, blake3_hex, canonical_json,
    fetch_catalog_snapshot, job_err,
};
use crate::jobs::JobError;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

// ---------------------------------------------------------------------------
// SAI-228: typed prompt validation against one authoritative
// catalog revision, plus the graph's declared requirements.
// Pure over the snapshot: no submission, poll or execution
// happens here (authoring stays execution-free, AC3). The
// graph is borrowed, never mutated: unknown custom node
// fields and exact `u64` integer literals survive verbatim
// (AC2); only the jobs submission path keeps its v1 seed cap.

/// Schema of a typed prompt validation report.
pub const COMFY_PROMPT_VALIDATION_SCHEMA: &str = "saiakera.comfy-prompt-validation.v1";
/// Schema of the declared graph requirements a validation
/// report (and every composed graph) carries beside it.
pub const COMFY_GRAPH_REQUIREMENTS_SCHEMA: &str = "saiakera.comfy-graph-requirements.v1";
/// Maximum diagnostics kept in one validation report.
pub const MAX_PROMPT_DIAGNOSTICS: usize = 256;
/// Maximum unresolved-dependency entries kept per report.
pub const MAX_PROMPT_UNRESOLVED: usize = 64;

/// One bounded prompt-validation finding. Severity `error`
/// makes the report invalid; severity `unknown` records a
/// preserved-but-unresolved field or dynamic value and never
/// invalidates the graph by itself.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ComfyPromptDiagnostic {
    /// Stable code (`comfy_prompt_unknown_node` and siblings).
    pub code: String,
    /// `"error"` or `"unknown"`.
    pub severity: String,
    /// Graph node id the finding is about, when located.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node_id: Option<String>,
    /// Input field name the finding is about, when located.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input: Option<String>,
    /// One-line English explanation.
    pub message: String,
}

/// Declared requirement of one graph node: its class type and
/// the node package (`python_module`) the snapshot observes
/// for it, or `unknown` when the class is not cataloged.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ComfyGraphNodeRequirement {
    /// Graph node id.
    pub node_id: String,
    /// Node class type, verbatim.
    pub class_type: String,
    /// Observed `python_module`; absent when unobserved.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub python_module: Option<String>,
    /// `"observed"` or `"unknown"`.
    pub status: String,
}

/// Declared requirement of one model file a graph loads. A
/// literal choice the snapshot catalogs is `declared` with
/// its name; a sentinel, link or otherwise dynamic source
/// stays `unknown` with a detail, never an invented name.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ComfyGraphModelRequirement {
    /// Model filename, when literally declared.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// `"declared"` or `"unknown"`.
    pub status: String,
    /// Why the requirement is unresolved (unknown only).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub detail: String,
}

/// The declared node-package and model requirements emitted
/// beside a graph (AC5). Dynamic dependencies the snapshot
/// cannot resolve remain `unknown` entries in `unresolved`
/// (and `unknown` model requirements), never guesses.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ComfyGraphRequirements {
    /// Requirements schema (`saiakera.comfy-graph-requirements.v1`).
    pub schema: String,
    /// Catalog revision the requirements were derived under.
    pub catalog_revision: String,
    /// One entry per graph node, in node-id order.
    pub nodes: Vec<ComfyGraphNodeRequirement>,
    /// Distinct observed node packages (`python_module`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub node_packages: Vec<String>,
    /// Declared or unresolved model requirements.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub models: Vec<ComfyGraphModelRequirement>,
    /// Bounded unresolved-dependency descriptions.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unresolved: Vec<String>,
}

/// Result of validating one API graph against one catalog
/// snapshot revision: validity, bounded diagnostics and the
/// declared requirements. Validation is not execution:
/// `valid` here never claims the server ran anything.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ComfyPromptValidationReport {
    /// Report schema (`saiakera.comfy-prompt-validation.v1`).
    pub schema: String,
    /// Authoritative catalog revision validated against.
    pub catalog_revision: String,
    /// Blake3 of the canonical graph document.
    pub workflow_digest: String,
    /// True when no error-severity diagnostic was found.
    pub valid: bool,
    /// Bounded findings in deterministic node/input order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub diagnostics: Vec<ComfyPromptDiagnostic>,
    /// Declared requirements derived beside the graph.
    pub requirements: ComfyGraphRequirements,
}

/// Raw port types ComfyUI spells as links between nodes: a
/// literal value for one of these inputs is a type mismatch,
/// while any other (custom) raw type accepts its literal
/// verbatim, preserving unknown custom node fields.
const PROMPT_LINK_TYPES: [&str; 7] = [
    "MODEL",
    "CLIP",
    "VAE",
    "LATENT",
    "IMAGE",
    "CONDITIONING",
    "MASK",
];

fn push_prompt_diag(
    diagnostics: &mut Vec<ComfyPromptDiagnostic>,
    code: &str,
    severity: &str,
    node_id: Option<String>,
    input: Option<String>,
    message: String,
) {
    if diagnostics.len() < MAX_PROMPT_DIAGNOSTICS {
        diagnostics.push(ComfyPromptDiagnostic {
            code: code.to_string(),
            severity: severity.to_string(),
            node_id,
            input,
            message,
        });
    }
}

fn push_unresolved(unresolved: &mut Vec<String>, entry: String) {
    if unresolved.len() < MAX_PROMPT_UNRESOLVED && !unresolved.contains(&entry) {
        unresolved.push(entry);
    }
}

/// Whether a choice list spells model filenames (the same
/// suffix heuristic the catalog snapshot collects models
/// with): only then is the input a model requirement.
fn choice_list_is_models(choices: &[Value]) -> bool {
    choices.iter().filter_map(Value::as_str).any(|text| {
        let lower = text.to_ascii_lowercase();
        MODEL_SUFFIXES.iter().any(|suffix| lower.ends_with(suffix))
    })
}

fn is_saiakera_sentinel(text: &str) -> bool {
    text.starts_with("{{saiakera.") && text.ends_with("}}")
}

fn as_prompt_link(value: &Value) -> Option<(String, usize)> {
    let cells = value.as_array()?;
    if cells.len() != 2 {
        return None;
    }
    let target = cells[0].as_str()?.to_string();
    let index = usize::try_from(cells[1].as_u64()?).ok()?;
    Some((target, index))
}

impl ComfyCatalogSnapshot {
    /// Validates one ComfyUI API graph (`{id: {class_type,
    /// inputs}}`) against this snapshot, purely and without
    /// executing anything. The graph is never mutated:
    /// unknown input fields and exact `u64` literals (seeds
    /// included) are preserved verbatim. Raw input/output
    /// type strings are compared verbatim, so unknown custom
    /// types validate by equality, never by mapping onto a
    /// closed enum. `{{saiakera.*}}` sentinel values and
    /// links into unobserved nodes are dynamic: they record
    /// `unknown` diagnostics and unresolved requirements
    /// instead of failing. Cycle detection is deliberately
    /// out of scope (the server rejects cycles at execution;
    /// this authoring check stays a bounded local read).
    ///
    /// # Errors
    /// [`COMFY_PROMPT_STALE`] when `expected_revision` names
    /// a different snapshot revision; [`COMFY_INVALID_WORKFLOW`]
    /// when the document is not a bounded node graph at all
    /// (not an object, node count outside `1..=512`, a node
    /// without a string `class_type`, or non-object `inputs`).
    /// Semantic findings are data in the report, not errors.
    pub fn validate_prompt(
        &self,
        graph: &Value,
        expected_revision: Option<&str>,
    ) -> Result<ComfyPromptValidationReport, JobError> {
        if let Some(expected) = expected_revision
            && !expected.is_empty()
            && expected != self.revision
        {
            return Err(job_err(
                COMFY_PROMPT_STALE,
                format!(
                    "prompt was authored against catalog revision \"{expected}\"; the authoritative snapshot is \"{}\"",
                    self.revision
                ),
            ));
        }
        let bad_graph = |message: String| job_err(COMFY_INVALID_WORKFLOW, message);
        let Some(nodes) = graph.as_object() else {
            return Err(bad_graph(
                "prompt graph must be a JSON object of nodes".to_string(),
            ));
        };
        if nodes.is_empty() || nodes.len() > 512 {
            return Err(bad_graph(format!(
                "prompt graph node count {} is outside 1..=512",
                nodes.len()
            )));
        }
        // Graph index first: every node id, class type and
        // inputs object must exist before any link can be
        // resolved against the snapshot.
        let mut class_of: std::collections::BTreeMap<String, String> =
            std::collections::BTreeMap::new();
        let mut inputs_of: std::collections::BTreeMap<String, serde_json::Map<String, Value>> =
            std::collections::BTreeMap::new();
        for (id, node) in nodes {
            let Some(class_type) = node
                .get("class_type")
                .and_then(Value::as_str)
                .filter(|text| !text.is_empty())
            else {
                return Err(bad_graph(format!(
                    "prompt node \"{id}\" has no class_type string"
                )));
            };
            let inputs = match node.get("inputs") {
                None => serde_json::Map::new(),
                Some(Value::Object(map)) => map.clone(),
                Some(_) => {
                    return Err(bad_graph(format!(
                        "prompt node \"{id}\" inputs must be an object"
                    )));
                }
            };
            class_of.insert(id.clone(), class_type.to_string());
            inputs_of.insert(id.clone(), inputs);
        }

        let mut diagnostics: Vec<ComfyPromptDiagnostic> = Vec::new();
        let mut unresolved: Vec<String> = Vec::new();
        let mut requirements: Vec<ComfyGraphNodeRequirement> = Vec::new();
        let mut packages: Vec<String> = Vec::new();
        let mut declared_models: std::collections::BTreeMap<String, ComfyGraphModelRequirement> =
            std::collections::BTreeMap::new();
        let mut unknown_models: Vec<ComfyGraphModelRequirement> = Vec::new();

        for (node_id, class_type) in &class_of {
            let snapshot_node = self.nodes.get(class_type);
            requirements.push(ComfyGraphNodeRequirement {
                node_id: node_id.clone(),
                class_type: class_type.clone(),
                python_module: snapshot_node
                    .map(|node| node.python_module.clone())
                    .filter(|module| !module.is_empty()),
                status: if snapshot_node.is_some() {
                    "observed".to_string()
                } else {
                    "unknown".to_string()
                },
            });
            let Some(snapshot_node) = snapshot_node else {
                push_prompt_diag(
                    &mut diagnostics,
                    COMFY_PROMPT_UNKNOWN_NODE,
                    "error",
                    Some(node_id.clone()),
                    None,
                    format!(
                        "node \"{node_id}\" class \"{class_type}\" is not in catalog revision {}",
                        self.revision
                    ),
                );
                push_unresolved(
                    &mut unresolved,
                    format!(
                        "node \"{node_id}\" class \"{class_type}\" has no observed node package or schema"
                    ),
                );
                continue;
            };
            if !snapshot_node.python_module.is_empty()
                && !packages.contains(&snapshot_node.python_module)
            {
                packages.push(snapshot_node.python_module.clone());
            }
            // Observed input specs by name, required before
            // optional; the raw spec value classifies below.
            let mut specs: std::collections::BTreeMap<String, (String, Value)> =
                std::collections::BTreeMap::new();
            if let Some(sections) = snapshot_node.raw.get("input").and_then(Value::as_object) {
                for section in ["required", "optional"] {
                    if let Some(fields) = sections.get(section).and_then(Value::as_object) {
                        for (name, spec) in fields {
                            specs
                                .entry(name.clone())
                                .or_insert_with(|| (section.to_string(), spec.clone()));
                        }
                    }
                }
            }
            let inputs = &inputs_of[node_id];
            for (name, (section, _)) in &specs {
                if section == "required" && !inputs.contains_key(name) {
                    push_prompt_diag(
                        &mut diagnostics,
                        COMFY_PROMPT_MISSING_INPUT,
                        "error",
                        Some(node_id.clone()),
                        Some(name.clone()),
                        format!(
                            "node \"{node_id}\" ({class_type}) is missing required input \"{name}\""
                        ),
                    );
                }
            }
            for (name, value) in inputs {
                let Some((_, spec)) = specs.get(name) else {
                    push_prompt_diag(
                        &mut diagnostics,
                        COMFY_PROMPT_UNKNOWN_INPUT,
                        "unknown",
                        Some(node_id.clone()),
                        Some(name.clone()),
                        format!(
                            "node \"{node_id}\" ({class_type}) input \"{name}\" is not spelled by catalog revision {}; the field is preserved verbatim",
                            self.revision
                        ),
                    );
                    continue;
                };
                let head = spec.as_array().and_then(|cells| cells.first());
                let (choice_values, named_type): (Option<&Vec<Value>>, Option<&str>) = match head {
                    Some(Value::Array(choices)) => (Some(choices), None),
                    Some(Value::String(text)) => (None, Some(text.as_str())),
                    _ => (None, None),
                };
                let is_model_input =
                    choice_values.is_some_and(|choices| choice_list_is_models(choices));
                if let Some(text) = value.as_str()
                    && is_saiakera_sentinel(text)
                {
                    push_prompt_diag(
                        &mut diagnostics,
                        COMFY_PROMPT_UNRESOLVED,
                        "unknown",
                        Some(node_id.clone()),
                        Some(name.clone()),
                        format!(
                            "node \"{node_id}\" input \"{name}\" binds sentinel \"{text}\" at submission; unresolved during authoring"
                        ),
                    );
                    push_unresolved(
                        &mut unresolved,
                        format!("node \"{node_id}\" input \"{name}\" is dynamic ({text})"),
                    );
                    if is_model_input {
                        unknown_models.push(ComfyGraphModelRequirement {
                            name: None,
                            status: "unknown".to_string(),
                            detail: format!(
                                "model input \"{name}\" of node \"{node_id}\" binds \"{text}\" at submission"
                            ),
                        });
                    }
                    continue;
                }
                if let Some((target_id, output_index)) = as_prompt_link(value) {
                    let mismatch = |diagnostics: &mut Vec<ComfyPromptDiagnostic>,
                                    message: String| {
                        push_prompt_diag(
                            diagnostics,
                            COMFY_PROMPT_TYPE_MISMATCH,
                            "error",
                            Some(node_id.clone()),
                            Some(name.clone()),
                            message,
                        );
                    };
                    match class_of.get(&target_id) {
                        None => push_prompt_diag(
                            &mut diagnostics,
                            COMFY_PROMPT_DANGLING,
                            "error",
                            Some(node_id.clone()),
                            Some(name.clone()),
                            format!(
                                "node \"{node_id}\" input \"{name}\" links from \"{target_id}\", which is not a graph node"
                            ),
                        ),
                        Some(target_class) => match self.nodes.get(target_class) {
                            None => {
                                push_prompt_diag(
                                    &mut diagnostics,
                                    COMFY_PROMPT_UNRESOLVED,
                                    "unknown",
                                    Some(node_id.clone()),
                                    Some(name.clone()),
                                    format!(
                                        "node \"{node_id}\" input \"{name}\" links from unobserved class \"{target_class}\"; port type unresolved"
                                    ),
                                );
                                push_unresolved(
                                    &mut unresolved,
                                    format!(
                                        "link \"{node_id}.{name}\" port type from \"{target_id}\" ({target_class}) is unresolved"
                                    ),
                                );
                            }
                            Some(target_node) => {
                                let outputs =
                                    target_node.raw.get("output").and_then(Value::as_array);
                                let spelled = outputs
                                    .and_then(|list| list.get(output_index))
                                    .and_then(Value::as_str);
                                match spelled {
                                    None => push_prompt_diag(
                                        &mut diagnostics,
                                        COMFY_PROMPT_DANGLING,
                                        "error",
                                        Some(node_id.clone()),
                                        Some(name.clone()),
                                        format!(
                                            "node \"{node_id}\" input \"{name}\" links output {output_index} of \"{target_id}\", which spells no such output"
                                        ),
                                    ),
                                    Some(actual) => match named_type {
                                        Some(expected) if expected == actual => {}
                                        Some(expected) => mismatch(
                                            &mut diagnostics,
                                            format!(
                                                "node \"{node_id}\" input \"{name}\" expects raw type \"{expected}\" but \"{target_id}\" output {output_index} spells \"{actual}\""
                                            ),
                                        ),
                                        None => mismatch(
                                            &mut diagnostics,
                                            format!(
                                                "node \"{node_id}\" input \"{name}\" is a choice input and cannot take a link from \"{target_id}\""
                                            ),
                                        ),
                                    },
                                }
                            }
                        },
                    }
                    if is_model_input {
                        unknown_models.push(ComfyGraphModelRequirement {
                            name: None,
                            status: "unknown".to_string(),
                            detail: format!(
                                "model input \"{name}\" of node \"{node_id}\" is supplied by a link; the model file is dynamic"
                            ),
                        });
                    }
                    continue;
                }
                // Literal value: check it against the raw
                // observed type, verbatim. Custom raw types
                // accept their literal (preserved); only the
                // known link types refuse literals.
                let literal_ok = match (choice_values, named_type) {
                    (Some(choices), _) => choices.iter().any(|choice| choice == value),
                    (None, Some("INT")) => value.as_i64().is_some() || value.as_u64().is_some(),
                    (None, Some("FLOAT")) => value.as_f64().is_some(),
                    (None, Some("STRING")) => value.is_string(),
                    (None, Some("BOOLEAN")) => value.is_boolean(),
                    (None, Some(kind)) if PROMPT_LINK_TYPES.contains(&kind) => false,
                    (None, Some(_)) => true,
                    (None, None) => {
                        push_prompt_diag(
                            &mut diagnostics,
                            COMFY_PROMPT_UNRESOLVED,
                            "unknown",
                            Some(node_id.clone()),
                            Some(name.clone()),
                            format!(
                                "node \"{node_id}\" input \"{name}\" has no typed spec head in catalog revision {}; the value is preserved unverified",
                                self.revision
                            ),
                        );
                        push_unresolved(
                            &mut unresolved,
                            format!(
                                "node \"{node_id}\" input \"{name}\" spec is untyped in catalog revision {}",
                                self.revision
                            ),
                        );
                        true
                    }
                };
                if !literal_ok {
                    let expected = match (choice_values, named_type) {
                        (Some(_), _) => "one of the observed choice values".to_string(),
                        (_, Some(kind)) => format!("raw type \"{kind}\""),
                        _ => "a typed value".to_string(),
                    };
                    push_prompt_diag(
                        &mut diagnostics,
                        COMFY_PROMPT_TYPE_MISMATCH,
                        "error",
                        Some(node_id.clone()),
                        Some(name.clone()),
                        format!(
                            "node \"{node_id}\" input \"{name}\" expects {expected} but the literal does not match catalog revision {}",
                            self.revision
                        ),
                    );
                }
                if is_model_input {
                    match value.as_str() {
                        Some(model) if literal_ok => {
                            declared_models
                                .entry(model.to_string())
                                .or_insert_with(|| ComfyGraphModelRequirement {
                                    name: Some(model.to_string()),
                                    status: "declared".to_string(),
                                    detail: String::new(),
                                });
                        }
                        _ => unknown_models.push(ComfyGraphModelRequirement {
                            name: None,
                            status: "unknown".to_string(),
                            detail: format!(
                                "model input \"{name}\" of node \"{node_id}\" does not literally declare a cataloged model"
                            ),
                        }),
                    }
                }
            }
        }

        packages.sort();
        let mut models: Vec<ComfyGraphModelRequirement> = declared_models.into_values().collect();
        unknown_models.sort_by(|a, b| a.detail.cmp(&b.detail));
        unknown_models.dedup();
        models.extend(unknown_models);
        unresolved.sort();
        unresolved.truncate(MAX_PROMPT_UNRESOLVED);
        let valid = diagnostics.iter().all(|diag| diag.severity != "error");
        Ok(ComfyPromptValidationReport {
            schema: COMFY_PROMPT_VALIDATION_SCHEMA.to_string(),
            catalog_revision: self.revision.clone(),
            workflow_digest: blake3_hex(canonical_json(graph).as_bytes()),
            valid,
            diagnostics,
            requirements: ComfyGraphRequirements {
                schema: COMFY_GRAPH_REQUIREMENTS_SCHEMA.to_string(),
                catalog_revision: self.revision.clone(),
                nodes: requirements,
                node_packages: packages,
                models,
                unresolved,
            },
        })
    }
}

/// Live typed prompt validation over the adopted endpoint:
/// fetch one snapshot, then the same pure validation. GET
/// probes only — nothing is submitted or executed.
///
/// # Errors
/// As [`fetch_catalog_snapshot`] and
/// [`ComfyCatalogSnapshot::validate_prompt`].
pub fn validate_prompt_catalog(
    config: &ComfyConfig,
    graph: &Value,
    expected_revision: Option<&str>,
) -> Result<ComfyPromptValidationReport, JobError> {
    fetch_catalog_snapshot(config)?.validate_prompt(graph, expected_revision)
}

// ---------------------------------------------------------------------------
// SAI-229: blueprint import and composition. API prompts and
// visual (frontend) workflow JSON import separately into one
// blueprint record that preserves the source document verbatim
// beside the compiled API graph (AC1), expands supported
// subgraphs (upstream `definitions.subgraphs` shape), and
// refuses unsupported frontend-only behavior with actionable
// diagnostics instead of dropping fields silently (AC3).
// Dependency extraction reuses the SAI-228 requirements shape:
// with a catalog snapshot the compiled prompt is validated by
// `validate_prompt` and its requirements are carried over;
// without one, nodes/models stay `unknown` and are reported,
// never invented (AC5). Nothing here submits or executes: a
// compiled blueprint prompt submits through the same job
// contract as any composed graph (`media image --workflow=-`).

/// Schema of one imported blueprint record.
pub const COMFY_BLUEPRINT_SCHEMA: &str = "saiakera.comfy-blueprint.v1";
/// Schema of a composed two-fragment blueprint manifest.
pub const COMFY_BLUEPRINT_COMPOSITION_SCHEMA: &str = "saiakera.comfy-blueprint-composition.v1";
/// Diagnostic code for unsupported frontend-only behavior
/// (muted/bypassed nodes, App Mode bindings, group nodes,
/// unexpandable subgraphs): import refuses the document.
pub const COMFY_BLUEPRINT_FRONTEND_UNSUPPORTED: &str = "comfy_blueprint_frontend_unsupported";
/// Diagnostic code (severity `unknown`) for a classified
/// frontend-only field that does not reach the compiled
/// prompt (canvas groups, the seed control widget): it is
/// named here and preserved verbatim in the retained source,
/// never dropped silently.
pub const COMFY_BLUEPRINT_FRONTEND_FIELD: &str = "comfy_blueprint_frontend_field";
/// Diagnostic code for a source document that is not a
/// bounded API prompt or visual workflow at all.
pub const COMFY_BLUEPRINT_INVALID_SOURCE: &str = "comfy_blueprint_invalid_source";
/// Diagnostic code for `widgets_values` that cannot be mapped
/// onto the observed widget inputs of a node class.
pub const COMFY_BLUEPRINT_WIDGET_MISMATCH: &str = "comfy_blueprint_widget_mismatch";
/// Diagnostic code for a link naming a node the document
/// does not contain (or a boundary that cannot be resolved).
pub const COMFY_BLUEPRINT_DANGLING: &str = "comfy_blueprint_dangling_reference";
/// Diagnostic code for a composition connection naming a port
/// the fragment does not spell.
pub const COMFY_BLUEPRINT_PORT_UNKNOWN: &str = "comfy_blueprint_port_unknown";
/// Diagnostic code for a malformed composition connection
/// (unknown fragment, duplicate target, bad fragment name).
pub const COMFY_BLUEPRINT_CONNECTION_INVALID: &str = "comfy_blueprint_connection_invalid";
/// Diagnostic code (severity `unknown`) for a document field
/// outside the imported shape; the field stays verbatim in
/// the retained source and in the compiled prompt where the
/// API format carries it.
pub const COMFY_BLUEPRINT_UNKNOWN_FIELD: &str = "comfy_blueprint_unknown_field";
/// Maximum diagnostics kept in one blueprint import/compose.
pub const MAX_BLUEPRINT_DIAGNOSTICS: usize = 256;
/// Maximum subgraph expansion depth (nesting levels).
pub const MAX_BLUEPRINT_SUBGRAPH_DEPTH: usize = 8;
/// Source kind of an API-format prompt import.
pub const BLUEPRINT_SOURCE_API: &str = "api_prompt";
/// Source kind of a visual workflow import.
pub const BLUEPRINT_SOURCE_VISUAL: &str = "visual_workflow";

/// One bounded blueprint finding. Severity `error` refuses
/// the import or composition; severity `unknown` records a
/// classified-but-preserved field or unresolved requirement.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ComfyBlueprintDiagnostic {
    /// Stable code (`comfy_blueprint_*` and siblings).
    pub code: String,
    /// `"error"` or `"unknown"`.
    pub severity: String,
    /// Visual or graph node id the finding is about.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node_id: Option<String>,
    /// Input or document field the finding is about.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field: Option<String>,
    /// One-line English explanation.
    pub message: String,
}

/// One explicit output port of an imported or composed
/// blueprint. `name` is `"<node>.<output_name>"` when the
/// catalog snapshot spells the output name, otherwise
/// `"<node>#<index>"`; `port_type` is the raw observed type
/// verbatim, or `"unknown"` when unobserved.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ComfyBlueprintPort {
    /// Port addressable name, unique within the blueprint.
    pub name: String,
    /// Graph node id the port originates from.
    pub node_id: String,
    /// Output index on that node.
    pub output_index: usize,
    /// Raw output type verbatim, or `"unknown"`.
    pub port_type: String,
    /// `"observed"` or `"unknown"`.
    pub status: String,
}

/// One imported blueprint: the verbatim source document, the
/// compiled API graph beside it, explicit ports, declared
/// requirements and classified diagnostics. Serializing and
/// re-reading this record changes nothing (round-trip).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ComfyBlueprint {
    /// Blueprint schema (`saiakera.comfy-blueprint.v1`).
    pub schema: String,
    /// `"api_prompt"` or `"visual_workflow"`.
    pub source_kind: String,
    /// Blake3 of the canonical source document.
    pub source_digest: String,
    /// The original document, verbatim.
    pub source: Value,
    /// Catalog revision requirements were derived under;
    /// empty when no snapshot was supplied.
    pub catalog_revision: String,
    /// Compiled API-format graph (`{id: {class_type, inputs}}`).
    pub prompt: Value,
    /// Blake3 of the canonical compiled prompt.
    pub workflow_digest: String,
    /// Explicit output ports, in node-id order.
    pub ports: Vec<ComfyBlueprintPort>,
    /// Declared requirements (`saiakera.comfy-graph-requirements.v1`).
    pub requirements: ComfyGraphRequirements,
    /// Bounded classified findings, deterministic order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub diagnostics: Vec<ComfyBlueprintDiagnostic>,
    /// Expanded subgraph instance ids, in expansion order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub expanded_subgraphs: Vec<String>,
}

/// One explicit composition connection: rewires one target
/// input of one fragment to one named output port of another
/// (or the same) fragment. The replaced value stays
/// recoverable from the retained fragment sources.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ComfyBlueprintConnection {
    /// Fragment name spelling `from_port`.
    pub from_fragment: String,
    /// Named port in that fragment's port list.
    pub from_port: String,
    /// Fragment name owning the target input.
    pub to_fragment: String,
    /// Original node id of the target input in its fragment.
    pub to_node_id: String,
    /// Input name to rewire.
    pub to_input: String,
}

/// Retained provenance of one composed fragment.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ComfyComposedSource {
    /// Fragment name chosen at composition.
    pub name: String,
    /// `"api_prompt"` or `"visual_workflow"`.
    pub source_kind: String,
    /// Source digest recorded at import.
    pub source_digest: String,
    /// Compiled-prompt digest recorded at import.
    pub prompt_digest: String,
    /// The fragment's original document, verbatim.
    pub source: Value,
}

/// Stable id mapping of one composed node.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ComfyBlueprintIdMap {
    /// Fragment the node came from.
    pub fragment: String,
    /// Node id inside its fragment prompt.
    pub original_id: String,
    /// Node id in the composed prompt (`"<fragment>/<original>"`).
    pub composed_id: String,
}

/// A composed two-fragment blueprint: the executable merged
/// prompt, the applied connections, the stable id map and
/// the retained sources with their dependency manifest.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ComfyComposedBlueprint {
    /// Composition schema (`saiakera.comfy-blueprint-composition.v1`).
    pub schema: String,
    /// Catalog revision requirements were derived under;
    /// empty when no snapshot was supplied.
    pub catalog_revision: String,
    /// Merged API-format graph, ready to submit unchanged.
    pub prompt: Value,
    /// Blake3 of the canonical composed prompt.
    pub workflow_digest: String,
    /// Retained fragment sources, in composition order.
    pub sources: Vec<ComfyComposedSource>,
    /// Stable remapped node ids, fragment then node order.
    pub id_map: Vec<ComfyBlueprintIdMap>,
    /// Connections applied, in caller order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub connections: Vec<ComfyBlueprintConnection>,
    /// Explicit ports of the composed prompt.
    pub ports: Vec<ComfyBlueprintPort>,
    /// Declared requirements of the composed prompt.
    pub requirements: ComfyGraphRequirements,
    /// Bounded classified findings, deterministic order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub diagnostics: Vec<ComfyBlueprintDiagnostic>,
}

/// Blueprint import/composition refusal carrying every
/// bounded diagnostic collected, so a caller sees all
/// actionable findings at once instead of the first only.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ComfyBlueprintError {
    /// Collected diagnostics (at least one, first is headline).
    pub diagnostics: Vec<ComfyBlueprintDiagnostic>,
}

impl ComfyBlueprintError {
    /// Headline stable code: the first error diagnostic's
    /// code (classified `unknown` findings never headline a
    /// refusal), else the first diagnostic's.
    pub fn code(&self) -> &str {
        self.diagnostics
            .iter()
            .find(|diag| diag.severity == "error")
            .or_else(|| self.diagnostics.first())
            .map(|diag| diag.code.as_str())
            .unwrap_or(COMFY_BLUEPRINT_INVALID_SOURCE)
    }

    fn from_job(error: JobError) -> Self {
        Self {
            diagnostics: vec![ComfyBlueprintDiagnostic {
                code: error.code.to_string(),
                severity: "error".to_string(),
                node_id: None,
                field: error.path.clone(),
                message: error.message.clone(),
            }],
        }
    }
}

impl std::fmt::Display for ComfyBlueprintError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let errors: Vec<&str> = self
            .diagnostics
            .iter()
            .filter(|diag| diag.severity == "error")
            .map(|diag| diag.message.as_str())
            .collect();
        let messages: Vec<&str> = if errors.is_empty() {
            self.diagnostics
                .iter()
                .map(|diag| diag.message.as_str())
                .collect()
        } else {
            errors
        };
        write!(formatter, "{}: {}", self.code(), messages.join("; "))
    }
}

impl std::error::Error for ComfyBlueprintError {}

impl Serialize for ComfyBlueprintError {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        #[derive(Serialize)]
        struct Body<'a> {
            error: Detail<'a>,
        }
        #[derive(Serialize)]
        struct Detail<'a> {
            code: &'a str,
            message: String,
            diagnostics: &'a [ComfyBlueprintDiagnostic],
        }
        Body {
            error: Detail {
                code: self.code(),
                message: self.to_string(),
                diagnostics: &self.diagnostics,
            },
        }
        .serialize(serializer)
    }
}

impl From<JobError> for ComfyBlueprintError {
    fn from(error: JobError) -> Self {
        Self::from_job(error)
    }
}

fn push_blueprint_diag(
    diagnostics: &mut Vec<ComfyBlueprintDiagnostic>,
    code: &str,
    severity: &str,
    node_id: Option<String>,
    field: Option<String>,
    message: String,
) {
    if diagnostics.len() < MAX_BLUEPRINT_DIAGNOSTICS {
        diagnostics.push(ComfyBlueprintDiagnostic {
            code: code.to_string(),
            severity: severity.to_string(),
            node_id,
            field,
            message,
        });
    }
}

fn blueprint_diagnostic_from_prompt(diag: &ComfyPromptDiagnostic) -> ComfyBlueprintDiagnostic {
    ComfyBlueprintDiagnostic {
        code: diag.code.clone(),
        severity: diag.severity.clone(),
        node_id: diag.node_id.clone(),
        field: diag.input.clone(),
        message: diag.message.clone(),
    }
}

/// Structural link check shared by snapshot-less imports:
/// every `[target, index]` input must name a graph node.
fn check_prompt_links(prompt: &Value, diagnostics: &mut Vec<ComfyBlueprintDiagnostic>) {
    let Some(nodes) = prompt.as_object() else {
        return;
    };
    for (node_id, node) in nodes {
        let Some(inputs) = node.get("inputs").and_then(Value::as_object) else {
            continue;
        };
        for (name, value) in inputs {
            if let Some((target, _index)) = as_prompt_link(value)
                && !nodes.contains_key(&target)
            {
                push_blueprint_diag(
                    diagnostics,
                    COMFY_BLUEPRINT_DANGLING,
                    "error",
                    Some(node_id.clone()),
                    Some(name.clone()),
                    format!(
                        "node \"{node_id}\" input \"{name}\" links from \"{target}\", which is not a graph node"
                    ),
                );
            }
        }
    }
}

/// Explicit ports of a compiled prompt: every observed
/// output of a snapshot-seen class (named when spelled,
/// indexed otherwise), plus every referenced output index of
/// an unobserved class at status `unknown`.
fn derive_blueprint_ports(
    prompt: &Value,
    snapshot: Option<&ComfyCatalogSnapshot>,
) -> Vec<ComfyBlueprintPort> {
    let mut ports: Vec<ComfyBlueprintPort> = Vec::new();
    let Some(nodes) = prompt.as_object() else {
        return ports;
    };
    let mut referenced: std::collections::BTreeMap<String, Vec<usize>> =
        std::collections::BTreeMap::new();
    for node in nodes.values() {
        if let Some(inputs) = node.get("inputs").and_then(Value::as_object) {
            for value in inputs.values() {
                if let Some((target, index)) = as_prompt_link(value) {
                    let seen = referenced.entry(target).or_default();
                    if !seen.contains(&index) {
                        seen.push(index);
                    }
                }
            }
        }
    }
    for (node_id, node) in nodes {
        let class_type = node
            .get("class_type")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let observed = snapshot.and_then(|snap| snap.nodes.get(class_type));
        match observed {
            Some(catalog) => {
                let types = node_output_types(&catalog.raw);
                let names = raw_string_list(catalog.raw.get("output_name"), 16);
                for (index, port_type) in types.iter().enumerate() {
                    let spelled = names.get(index).filter(|name| !name.is_empty());
                    let name = match spelled {
                        Some(spelled) => format!("{node_id}.{spelled}"),
                        None => format!("{node_id}#{index}"),
                    };
                    ports.push(ComfyBlueprintPort {
                        name,
                        node_id: node_id.clone(),
                        output_index: index,
                        port_type: port_type.clone(),
                        status: "observed".to_string(),
                    });
                }
            }
            None => {
                if let Some(indices) = referenced.get(node_id) {
                    for index in indices {
                        ports.push(ComfyBlueprintPort {
                            name: format!("{node_id}#{index}"),
                            node_id: node_id.clone(),
                            output_index: *index,
                            port_type: "unknown".to_string(),
                            status: "unknown".to_string(),
                        });
                    }
                }
            }
        }
    }
    ports
}

/// Snapshot-less requirements: every node stays `unknown`
/// with a bounded unresolved entry; literal model filenames
/// are still extracted where a string input plainly names
/// one (the suffix heuristic the catalog collects models
/// with), reported, never upgraded to observed.
fn shallow_blueprint_requirements(prompt: &Value) -> ComfyGraphRequirements {
    let mut nodes: Vec<ComfyGraphNodeRequirement> = Vec::new();
    let mut models: std::collections::BTreeMap<String, ComfyGraphModelRequirement> =
        std::collections::BTreeMap::new();
    let mut unresolved: Vec<String> = Vec::new();
    if let Some(graph) = prompt.as_object() {
        for (node_id, node) in graph {
            let class_type = node
                .get("class_type")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            nodes.push(ComfyGraphNodeRequirement {
                node_id: node_id.clone(),
                class_type: class_type.clone(),
                python_module: None,
                status: "unknown".to_string(),
            });
            push_unresolved(
                &mut unresolved,
                format!(
                    "node \"{node_id}\" class \"{class_type}\" has no observed node package or schema"
                ),
            );
            if let Some(inputs) = node.get("inputs").and_then(Value::as_object) {
                for value in inputs.values() {
                    if let Some(text) = value.as_str() {
                        let lower = text.to_ascii_lowercase();
                        if MODEL_SUFFIXES.iter().any(|suffix| lower.ends_with(suffix)) {
                            models.entry(text.to_string()).or_insert_with(|| {
                                ComfyGraphModelRequirement {
                                    name: Some(text.to_string()),
                                    status: "declared".to_string(),
                                    detail: String::new(),
                                }
                            });
                        }
                    }
                }
            }
        }
    }
    ComfyGraphRequirements {
        schema: COMFY_GRAPH_REQUIREMENTS_SCHEMA.to_string(),
        catalog_revision: String::new(),
        nodes,
        node_packages: Vec::new(),
        models: models.into_values().collect(),
        unresolved,
    }
}

/// Shared import tail: structural link check, then (with a
/// snapshot) authoritative SAI-228 validation whose errors
/// refuse the import and whose requirements are carried
/// over; without one, shallow `unknown` requirements.
#[allow(clippy::too_many_arguments)]
fn finish_blueprint_import(
    source_kind: &str,
    source: Value,
    prompt: Value,
    snapshot: Option<&ComfyCatalogSnapshot>,
    expected_revision: Option<&str>,
    mut diagnostics: Vec<ComfyBlueprintDiagnostic>,
    expanded_subgraphs: Vec<String>,
) -> Result<ComfyBlueprint, ComfyBlueprintError> {
    check_prompt_links(&prompt, &mut diagnostics);
    let source_digest = blake3_hex(canonical_json(&source).as_bytes());
    let workflow_digest = blake3_hex(canonical_json(&prompt).as_bytes());
    let (catalog_revision, requirements) = match snapshot {
        Some(snapshot) => {
            let report = snapshot
                .validate_prompt(&prompt, expected_revision)
                .map_err(ComfyBlueprintError::from_job)?;
            for diag in &report.diagnostics {
                diagnostics.push(blueprint_diagnostic_from_prompt(diag));
            }
            if !report.valid {
                return Err(ComfyBlueprintError { diagnostics });
            }
            (
                report.requirements.catalog_revision.clone(),
                report.requirements,
            )
        }
        None => (String::new(), shallow_blueprint_requirements(&prompt)),
    };
    if diagnostics.iter().any(|diag| diag.severity == "error") {
        return Err(ComfyBlueprintError { diagnostics });
    }
    let ports = derive_blueprint_ports(&prompt, snapshot);
    Ok(ComfyBlueprint {
        schema: COMFY_BLUEPRINT_SCHEMA.to_string(),
        source_kind: source_kind.to_string(),
        source_digest,
        source,
        catalog_revision,
        prompt,
        workflow_digest,
        ports,
        requirements,
        diagnostics,
        expanded_subgraphs,
    })
}

/// Imports one ComfyUI API-format prompt
/// (`{id: {class_type, inputs}}`) as a blueprint, separately
/// from visual workflow import. The source document is
/// preserved verbatim beside the compiled graph (here the
/// same document: API prompts need no conversion), unknown
/// node fields stay in the graph and are named as `unknown`
/// diagnostics, and dangling links refuse the import. With
/// `snapshot`, the graph is additionally validated against
/// that authoritative revision (stale expected revisions and
/// semantic errors refuse, SAI-228 codes carried over).
///
/// # Errors
/// [`ComfyBlueprintError`] with bounded diagnostics:
/// [`COMFY_BLUEPRINT_INVALID_SOURCE`] for a non-graph
/// document, [`COMFY_BLUEPRINT_DANGLING`] for links to absent
/// nodes, [`COMFY_PROMPT_STALE`] for a revision mismatch,
/// and the SAI-228 validation codes for snapshot errors.
pub fn import_api_prompt(
    source: &Value,
    snapshot: Option<&ComfyCatalogSnapshot>,
    expected_revision: Option<&str>,
) -> Result<ComfyBlueprint, ComfyBlueprintError> {
    let mut diagnostics: Vec<ComfyBlueprintDiagnostic> = Vec::new();
    let invalid = |diagnostics: &mut Vec<ComfyBlueprintDiagnostic>, message: String| {
        push_blueprint_diag(
            diagnostics,
            COMFY_BLUEPRINT_INVALID_SOURCE,
            "error",
            None,
            None,
            message,
        );
    };
    let Some(nodes) = source.as_object() else {
        invalid(
            &mut diagnostics,
            "API prompt must be a JSON object of nodes".to_string(),
        );
        return Err(ComfyBlueprintError { diagnostics });
    };
    if nodes.is_empty() || nodes.len() > 512 {
        invalid(
            &mut diagnostics,
            format!("API prompt node count {} is outside 1..=512", nodes.len()),
        );
        return Err(ComfyBlueprintError { diagnostics });
    }
    for (node_id, node) in nodes {
        let class_type = node
            .get("class_type")
            .and_then(Value::as_str)
            .filter(|text| !text.is_empty());
        if class_type.is_none() {
            push_blueprint_diag(
                &mut diagnostics,
                COMFY_BLUEPRINT_INVALID_SOURCE,
                "error",
                Some(node_id.clone()),
                Some("class_type".to_string()),
                format!("prompt node \"{node_id}\" has no class_type string"),
            );
            continue;
        }
        if let Some(inputs) = node.get("inputs")
            && !inputs.is_object()
        {
            push_blueprint_diag(
                &mut diagnostics,
                COMFY_BLUEPRINT_INVALID_SOURCE,
                "error",
                Some(node_id.clone()),
                Some("inputs".to_string()),
                format!("prompt node \"{node_id}\" inputs must be an object"),
            );
        }
        if let Some(fields) = node.as_object() {
            for field in fields.keys() {
                if field != "class_type" && field != "inputs" {
                    push_blueprint_diag(
                        &mut diagnostics,
                        COMFY_BLUEPRINT_UNKNOWN_FIELD,
                        "unknown",
                        Some(node_id.clone()),
                        Some(field.clone()),
                        format!(
                            "prompt node \"{node_id}\" field \"{field}\" is outside the API node shape; preserved verbatim in the graph"
                        ),
                    );
                }
            }
        }
    }
    if diagnostics.iter().any(|diag| diag.severity == "error") {
        return Err(ComfyBlueprintError { diagnostics });
    }
    finish_blueprint_import(
        BLUEPRINT_SOURCE_API,
        source.clone(),
        source.clone(),
        snapshot,
        expected_revision,
        diagnostics,
        Vec::new(),
    )
}

/// Visual node/link ids print as integers in saved workflows
/// and as strings after frontend rewrites; both name the same
/// node. Canonical form here is the plain string form.
fn vis_id_string(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => Some(text.clone()),
        Value::Number(number) => number
            .as_i64()
            .map(|id| id.to_string())
            .or_else(|| number.as_u64().map(|id| id.to_string()))
            .or_else(|| {
                number
                    .as_f64()
                    .filter(|float| float.fract() == 0.0)
                    .map(|float| format!("{}", float as i64))
            }),
        _ => None,
    }
}

fn vis_usize(value: &Value) -> Option<usize> {
    value
        .as_u64()
        .and_then(|n| usize::try_from(n).ok())
        .or_else(|| value.as_i64().and_then(|n| usize::try_from(n).ok()))
}

/// One parsed visual link, either the 0.4 tuple form
/// `[id, origin, origin_slot, target, target_slot, type]` or
/// the v1 object form (subgraph-internal links always use
/// the object form upstream).
#[derive(Clone, Debug)]
struct VisLink {
    id: i64,
    src: String,
    src_slot: usize,
    dst: String,
    dst_slot: usize,
    #[allow(dead_code)]
    typ: String,
}

fn parse_vis_link(value: &Value) -> Option<VisLink> {
    if let Some(cells) = value.as_array() {
        if cells.len() < 5 {
            return None;
        }
        return Some(VisLink {
            id: cells[0].as_i64()?,
            src: vis_id_string(&cells[1])?,
            src_slot: vis_usize(&cells[2])?,
            dst: vis_id_string(&cells[3])?,
            dst_slot: vis_usize(&cells[4])?,
            typ: cells
                .get(5)
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
        });
    }
    let field = |names: &[&str]| -> Option<Value> {
        names.iter().find_map(|name| value.get(*name).cloned())
    };
    Some(VisLink {
        id: field(&["id"])?.as_i64()?,
        src: vis_id_string(&field(&["origin_id", "src", "source_id"])?)?,
        src_slot: vis_usize(&field(&["origin_slot", "src_slot", "source_slot"])?)?,
        dst: vis_id_string(&field(&["target_id", "dst", "target"])?)?,
        dst_slot: vis_usize(&field(&["target_slot", "dst_slot"])?)?,
        typ: field(&["type"])
            .and_then(|v| v.as_str().map(str::to_string))
            .unwrap_or_default(),
    })
}

fn parse_vis_links(raw: Option<&Value>) -> (Vec<VisLink>, usize) {
    let Some(entries) = raw.and_then(Value::as_array) else {
        return (Vec::new(), 0);
    };
    let mut links = Vec::new();
    let mut malformed = 0usize;
    for entry in entries {
        match parse_vis_link(entry) {
            Some(link) => links.push(link),
            None => malformed += 1,
        }
    }
    (links, malformed)
}

/// Raw observed type head of one snapshot input: `"list"`
/// for a choice list, the spelled type string otherwise.
fn snapshot_input_head_type(node: &CatalogNode, name: &str) -> Option<String> {
    let sections = node.raw.get("input")?.as_object()?;
    for section in ["required", "optional"] {
        if let Some(spec) = sections
            .get(section)
            .and_then(Value::as_object)
            .and_then(|fields| fields.get(name))
        {
            return match spec.as_array().and_then(|cells| cells.first()) {
                Some(Value::Array(_)) => Some("list".to_string()),
                Some(Value::String(text)) => Some(text.clone()),
                _ => None,
            };
        }
    }
    None
}

fn is_primitive_widget_head(head: &str) -> bool {
    matches!(head, "INT" | "FLOAT" | "STRING" | "BOOLEAN" | "list")
}

/// A value feeding a subgraph boundary input inside an
/// expansion: a literal (promoted widget) or a compiled
/// link to an already-expanded node.
#[derive(Clone, Debug)]
enum BoundaryValue {
    Literal(Value),
    Link(String, usize),
}

type BoundaryMap = std::collections::BTreeMap<usize, BoundaryValue>;

/// Stateful visual converter (SAI-229 AC1/AC3/AC5). Diagnostics
/// accumulate so one refusal names every unsupported field;
/// the retained source always keeps the original document.
struct BlueprintConverter<'a> {
    snapshot: Option<&'a ComfyCatalogSnapshot>,
    definitions: std::collections::BTreeMap<String, Value>,
    used_definitions: Vec<String>,
    diagnostics: Vec<ComfyBlueprintDiagnostic>,
    expanded: Vec<String>,
}

impl<'a> BlueprintConverter<'a> {
    fn error(
        &mut self,
        code: &str,
        node_id: Option<String>,
        field: Option<String>,
        message: String,
    ) {
        push_blueprint_diag(
            &mut self.diagnostics,
            code,
            "error",
            node_id,
            field,
            message,
        );
    }

    fn unknown(
        &mut self,
        code: &str,
        node_id: Option<String>,
        field: Option<String>,
        message: String,
    ) {
        push_blueprint_diag(
            &mut self.diagnostics,
            code,
            "unknown",
            node_id,
            field,
            message,
        );
    }

    /// Resolves one link source in a scope to a compiled
    /// boundary value: plain nodes link by expanded id,
    /// reroutes pass through (upstream conversion), subgraph
    /// instances resolve through their output boundary to
    /// the inner source, and the `-10` input boundary
    /// resolves to whatever feeds this port. `None` means
    /// unresolvable (missing node, cycle, unbound port).
    #[allow(clippy::too_many_arguments)]
    fn resolve_source(
        &mut self,
        nodes: &std::collections::BTreeMap<String, &Value>,
        links: &[VisLink],
        prefix: &str,
        boundary: &BoundaryMap,
        depth: usize,
        stack: &[String],
        src: &str,
        slot: usize,
        seen: &mut Vec<String>,
    ) -> Option<BoundaryValue> {
        if src == "-10" {
            return boundary.get(&slot).cloned();
        }
        let marker = format!("{prefix}{src}#{slot}");
        if seen.contains(&marker) || depth > MAX_BLUEPRINT_SUBGRAPH_DEPTH {
            return None;
        }
        seen.push(marker);
        let node = nodes.get(src)?;
        let ty = node.get("type").and_then(Value::as_str).unwrap_or_default();
        let resolved = if ty == "Reroute" {
            let link_id = node
                .get("inputs")
                .and_then(Value::as_array)
                .and_then(|entries| entries.first())
                .and_then(|entry| entry.get("link"))
                .and_then(Value::as_i64)?;
            let rec = links.iter().find(|link| link.id == link_id)?;
            self.resolve_source(
                nodes,
                links,
                prefix,
                boundary,
                depth,
                stack,
                &rec.src.clone(),
                rec.src_slot,
                seen,
            )
        } else if let Some(def) = self.definitions.get(ty).cloned() {
            let outputs = def.get("outputs").and_then(Value::as_array)?;
            if slot >= outputs.len() {
                return None;
            }
            let inner_nodes = vis_scope_map(def.get("nodes"));
            let (inner_links, _) = parse_vis_links(def.get("links"));
            let inner_prefix = format!("{prefix}{src}/");
            let inner_boundary =
                self.instance_boundary(nodes, links, prefix, boundary, depth, stack, node, &def);
            let mut inner_stack = stack.to_vec();
            inner_stack.push(ty.to_string());
            let mut found = None;
            for rec in &inner_links {
                if rec.dst == "-20" && rec.dst_slot == slot {
                    found = self.resolve_source(
                        &inner_nodes,
                        &inner_links,
                        &inner_prefix,
                        &inner_boundary,
                        depth + 1,
                        &inner_stack,
                        &rec.src.clone(),
                        rec.src_slot,
                        seen,
                    );
                    break;
                }
            }
            found
        } else {
            Some(BoundaryValue::Link(format!("{prefix}{src}"), slot))
        };
        seen.pop();
        resolved
    }

    /// Boundary values feeding one subgraph instance: linked
    /// ports resolve in the enclosing scope; promoted widget
    /// ports (primitive-typed or carrying a `widget` entry)
    /// take the instance `widgets_values` in definition
    /// order (array) or by port name (record).
    #[allow(clippy::too_many_arguments)]
    fn instance_boundary(
        &mut self,
        nodes: &std::collections::BTreeMap<String, &Value>,
        links: &[VisLink],
        prefix: &str,
        boundary: &BoundaryMap,
        depth: usize,
        stack: &[String],
        instance: &Value,
        def: &Value,
    ) -> BoundaryMap {
        let mut out: BoundaryMap = std::collections::BTreeMap::new();
        let def_inputs: Vec<Value> = def
            .get("inputs")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let inst_inputs: Vec<Value> = instance
            .get("inputs")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let is_widget_port = |entry: &Value| -> bool {
            entry.get("widget").is_some()
                || entry
                    .get("type")
                    .and_then(Value::as_str)
                    .is_some_and(is_primitive_widget_head)
        };
        let widget_ports: Vec<usize> = def_inputs
            .iter()
            .enumerate()
            .filter(|(_, entry)| is_widget_port(entry))
            .map(|(index, _)| index)
            .collect();
        let widget_values: std::collections::BTreeMap<usize, Value> =
            match instance.get("widgets_values") {
                Some(Value::Array(values)) => widget_ports
                    .iter()
                    .copied()
                    .zip(values.iter().cloned())
                    .collect(),
                Some(Value::Object(map)) => widget_ports
                    .iter()
                    .copied()
                    .filter_map(|index| {
                        let name = def_inputs[index].get("name").and_then(Value::as_str)?;
                        map.get(name).map(|value| (index, value.clone()))
                    })
                    .collect(),
                _ => std::collections::BTreeMap::new(),
            };
        for (index, _entry) in def_inputs.iter().enumerate() {
            let link_id = inst_inputs
                .get(index)
                .and_then(|entry| entry.get("link"))
                .and_then(Value::as_i64);
            if let Some(link_id) = link_id {
                if let Some(rec) = links.iter().find(|link| link.id == link_id)
                    && let Some(value) = self.resolve_source(
                        nodes,
                        links,
                        prefix,
                        boundary,
                        depth,
                        stack,
                        &rec.src.clone(),
                        rec.src_slot,
                        &mut Vec::new(),
                    )
                {
                    out.insert(index, value);
                }
            } else if let Some(value) = widget_values.get(&index) {
                out.insert(index, BoundaryValue::Literal(value.clone()));
            }
        }
        out
    }

    /// Compiled JSON value for one resolved link source.
    #[allow(clippy::too_many_arguments)]
    fn resolved_value(
        &mut self,
        nodes: &std::collections::BTreeMap<String, &Value>,
        links: &[VisLink],
        prefix: &str,
        boundary: &BoundaryMap,
        depth: usize,
        stack: &[String],
        rec: &VisLink,
    ) -> Option<Value> {
        match self.resolve_source(
            nodes,
            links,
            prefix,
            boundary,
            depth,
            stack,
            &rec.src,
            rec.src_slot,
            &mut Vec::new(),
        ) {
            Some(BoundaryValue::Link(node_id, slot)) => Some(serde_json::json!([node_id, slot])),
            Some(BoundaryValue::Literal(value)) => Some(value),
            None => None,
        }
    }
}

fn vis_scope_map(raw: Option<&Value>) -> std::collections::BTreeMap<String, &Value> {
    let mut map: std::collections::BTreeMap<String, &Value> = std::collections::BTreeMap::new();
    if let Some(entries) = raw.and_then(Value::as_array) {
        for entry in entries {
            if let Some(id) = entry.get("id").and_then(vis_id_string) {
                map.entry(id).or_insert(entry);
            }
        }
    }
    map
}

impl<'a> BlueprintConverter<'a> {
    /// Converts one visual scope (top level or one subgraph
    /// definition) into compiled prompt nodes under `prefix`.
    #[allow(clippy::too_many_arguments)]
    fn convert_scope(
        &mut self,
        nodes: &[Value],
        links: &[VisLink],
        prefix: &str,
        boundary: &BoundaryMap,
        depth: usize,
        stack: &[String],
        prompt: &mut serde_json::Map<String, Value>,
    ) {
        if nodes.len() > 512 {
            self.error(
                COMFY_BLUEPRINT_INVALID_SOURCE,
                None,
                Some("nodes".to_string()),
                format!(
                    "visual scope holds {} nodes, over the 512-node bound",
                    nodes.len()
                ),
            );
            return;
        }
        let nodes_by_id: std::collections::BTreeMap<String, &Value> = nodes
            .iter()
            .filter_map(|node| node.get("id").and_then(vis_id_string).map(|id| (id, node)))
            .collect();
        let links_by_id: std::collections::BTreeMap<i64, &VisLink> =
            links.iter().map(|link| (link.id, link)).collect();
        const PRESENTATION_KEYS: [&str; 13] = [
            "id",
            "type",
            "pos",
            "size",
            "flags",
            "order",
            "mode",
            "inputs",
            "outputs",
            "properties",
            "widgets_values",
            "title",
            "color",
        ];
        for node in nodes {
            let Some(id) = node.get("id").and_then(vis_id_string) else {
                self.error(
                    COMFY_BLUEPRINT_INVALID_SOURCE,
                    None,
                    Some("id".to_string()),
                    "visual node without an id cannot be imported".to_string(),
                );
                continue;
            };
            let expanded_id = format!("{prefix}{id}");
            let ty = node
                .get("type")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            if ty.is_empty() {
                self.error(
                    COMFY_BLUEPRINT_INVALID_SOURCE,
                    Some(expanded_id),
                    Some("type".to_string()),
                    "visual node without a type string cannot be imported".to_string(),
                );
                continue;
            }
            let mode = node.get("mode").and_then(Value::as_i64).unwrap_or(0);
            if mode != 0 {
                self.error(
                    COMFY_BLUEPRINT_FRONTEND_UNSUPPORTED,
                    Some(expanded_id.clone()),
                    Some("mode".to_string()),
                    format!(
                        "node \"{expanded_id}\" ({ty}) has frontend mode {mode} (muted, bypassed or pinned); activate it (mode 0) in the frontend or remove it before import — disabled behavior is never compiled or silently dropped"
                    ),
                );
                continue;
            }
            if let Some(fields) = node.as_object() {
                for field in fields.keys() {
                    // `bgcolor` rides along in presentation only.
                    if !PRESENTATION_KEYS.contains(&field.as_str()) && field != "bgcolor" {
                        self.unknown(
                            COMFY_BLUEPRINT_UNKNOWN_FIELD,
                            Some(expanded_id.clone()),
                            Some(field.clone()),
                            format!(
                                "node \"{expanded_id}\" field \"{field}\" is outside the visual node shape; preserved verbatim in the retained source"
                            ),
                        );
                    }
                }
            }
            // Output link references must exist in this scope.
            if let Some(outputs) = node.get("outputs").and_then(Value::as_array) {
                for output in outputs {
                    if let Some(refs) = output.get("links").and_then(Value::as_array) {
                        for reference in refs {
                            if let Some(link_id) = reference.as_i64()
                                && !links_by_id.contains_key(&link_id)
                            {
                                self.error(
                                    COMFY_BLUEPRINT_DANGLING,
                                    Some(expanded_id.clone()),
                                    Some("outputs".to_string()),
                                    format!(
                                        "node \"{expanded_id}\" output references link {link_id}, which is not in this scope's links"
                                    ),
                                );
                            }
                        }
                    }
                }
            }
            if ty == "Reroute" {
                continue;
            }
            if ty == "GroupNode" || ty.ends_with("GroupNode") {
                self.error(
                    COMFY_BLUEPRINT_FRONTEND_UNSUPPORTED,
                    Some(expanded_id.clone()),
                    Some("type".to_string()),
                    format!(
                        "node \"{expanded_id}\" is a frontend group node (\"{ty}\"); expand the group in the frontend or import its inner nodes directly"
                    ),
                );
                continue;
            }
            if let Some(def) = self.definitions.get(&ty).cloned() {
                if stack.iter().any(|entry| entry == &ty) {
                    self.error(
                        COMFY_BLUEPRINT_FRONTEND_UNSUPPORTED,
                        Some(expanded_id.clone()),
                        Some("type".to_string()),
                        format!(
                            "subgraph \"{ty}\" expands itself (cycle through the current expansion stack); break the cycle in the frontend before import"
                        ),
                    );
                    continue;
                }
                if depth >= MAX_BLUEPRINT_SUBGRAPH_DEPTH {
                    self.error(
                        COMFY_BLUEPRINT_FRONTEND_UNSUPPORTED,
                        Some(expanded_id.clone()),
                        Some("type".to_string()),
                        format!(
                            "subgraph nesting at node \"{expanded_id}\" exceeds the {MAX_BLUEPRINT_SUBGRAPH_DEPTH}-level expansion bound"
                        ),
                    );
                    continue;
                }
                if !self.used_definitions.contains(&ty) {
                    self.used_definitions.push(ty.clone());
                }
                let inner_boundary = self.instance_boundary(
                    &nodes_by_id,
                    links,
                    prefix,
                    boundary,
                    depth,
                    stack,
                    node,
                    &def,
                );
                // Ports actually consumed inside must be bound.
                let def_inputs = def
                    .get("inputs")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                let (inner_links, _) = parse_vis_links(def.get("links"));
                let consumed: Vec<usize> = inner_links
                    .iter()
                    .filter(|rec| rec.src == "-10")
                    .map(|rec| rec.src_slot)
                    .collect();
                for port in consumed {
                    if !inner_boundary.contains_key(&port) {
                        let port_name = def_inputs
                            .get(port)
                            .and_then(|entry| entry.get("name"))
                            .and_then(Value::as_str)
                            .unwrap_or("?");
                        self.error(
                            COMFY_BLUEPRINT_FRONTEND_UNSUPPORTED,
                            Some(expanded_id.clone()),
                            Some(port_name.to_string()),
                            format!(
                                "subgraph instance \"{expanded_id}\" leaves input port {port} (\"{port_name}\") unbound — no parent link and no widget value feeds it; wire it or set its widget in the frontend"
                            ),
                        );
                    }
                }
                self.expanded.push(expanded_id.clone());
                let inner_prefix = format!("{expanded_id}/");
                let mut inner_stack = stack.to_vec();
                inner_stack.push(ty.clone());
                let inner_nodes: Vec<Value> = def
                    .get("nodes")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                self.convert_scope(
                    &inner_nodes,
                    &inner_links,
                    &inner_prefix,
                    &inner_boundary,
                    depth + 1,
                    &inner_stack,
                    prompt,
                );
                continue;
            }
            self.emit_regular_node(
                node,
                &id,
                &expanded_id,
                &ty,
                &nodes_by_id,
                links,
                &links_by_id,
                prefix,
                boundary,
                depth,
                stack,
                prompt,
            );
        }
    }

    /// Compiles one ordinary visual node: widgets mapped by
    /// served input order (seed control widget classified,
    /// never silently dropped), links resolved through
    /// reroutes and subgraph boundaries.
    #[allow(clippy::too_many_arguments)]
    fn emit_regular_node(
        &mut self,
        node: &Value,
        id: &str,
        expanded_id: &str,
        ty: &str,
        nodes_by_id: &std::collections::BTreeMap<String, &Value>,
        links: &[VisLink],
        links_by_id: &std::collections::BTreeMap<i64, &VisLink>,
        prefix: &str,
        boundary: &BoundaryMap,
        depth: usize,
        stack: &[String],
        prompt: &mut serde_json::Map<String, Value>,
    ) {
        let inputs_arr: Vec<Value> = node
            .get("inputs")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let order_all: Vec<String> = self
            .snapshot
            .and_then(|snap| snap.input_order.get(ty).cloned())
            .unwrap_or_default();
        let input_name_at = |slot: usize, inputs_arr: &[Value]| -> Option<String> {
            inputs_arr
                .get(slot)
                .and_then(|entry| entry.get("name"))
                .and_then(Value::as_str)
                .map(str::to_string)
                .or_else(|| order_all.get(slot).cloned())
        };
        // Names currently fed by a link (declared entries or
        // the scope link table) leave the widget list.
        let mut linked_names: Vec<String> = Vec::new();
        for entry in &inputs_arr {
            if entry.get("link").and_then(Value::as_i64).is_some()
                && let Some(name) = entry.get("name").and_then(Value::as_str)
            {
                linked_names.push(name.to_string());
            }
        }
        for rec in links {
            if rec.dst == id
                && let Some(name) = input_name_at(rec.dst_slot, &inputs_arr)
                && !linked_names.contains(&name)
            {
                linked_names.push(name);
            }
        }
        let widgets_present = matches!(
            node.get("widgets_values"),
            Some(Value::Array(values)) if !values.is_empty()
        ) || matches!(
            node.get("widgets_values"),
            Some(Value::Object(map)) if !map.is_empty()
        ) || matches!(node.get("widgets_values"), Some(other) if !other.is_array() && !other.is_object());
        let mut widget_names: Vec<String> = Vec::new();
        match self.snapshot {
            Some(snap) => match snap.nodes.get(ty) {
                Some(catalog) => {
                    if widgets_present && !snap.inputs_document_ordered() {
                        self.error(
                            COMFY_BLUEPRINT_WIDGET_MISMATCH,
                            Some(expanded_id.to_string()),
                            Some("widgets_values".to_string()),
                            format!(
                                "node \"{expanded_id}\" ({ty}) carries widgets_values but this catalog snapshot has no served input order; rebuild it from /object_info text or a live fetch — widget order is never guessed"
                            ),
                        );
                    } else {
                        widget_names = order_all
                            .iter()
                            .filter(|name| {
                                !linked_names.contains(*name)
                                    && snapshot_input_head_type(catalog, name)
                                        .is_some_and(|head| is_primitive_widget_head(&head))
                            })
                            .cloned()
                            .collect();
                    }
                }
                None => {
                    if widgets_present {
                        self.error(
                            COMFY_BLUEPRINT_WIDGET_MISMATCH,
                            Some(expanded_id.to_string()),
                            Some("widgets_values".to_string()),
                            format!(
                                "node \"{expanded_id}\" class \"{ty}\" is not observed in catalog revision {}; its widgets_values cannot be mapped to input names",
                                snap.revision()
                            ),
                        );
                    }
                }
            },
            None => {
                if widgets_present {
                    self.error(
                        COMFY_BLUEPRINT_WIDGET_MISMATCH,
                        Some(expanded_id.to_string()),
                        Some("widgets_values".to_string()),
                        format!(
                            "node \"{expanded_id}\" ({ty}) carries widgets_values; visual import needs a catalog snapshot (served /object_info text or a live endpoint) to map them onto input names"
                        ),
                    );
                }
            }
        }
        let mut compiled: serde_json::Map<String, Value> = serde_json::Map::new();
        match node.get("widgets_values") {
            None => {}
            Some(Value::Array(values)) => {
                let mut values = values.clone();
                if values.len() == widget_names.len() + 1
                    && let Some(seed_at) = widget_names.iter().position(|n| n == "seed")
                    && let Some(control) = values
                        .get(seed_at + 1)
                        .and_then(Value::as_str)
                        .filter(|text| {
                            ["fixed", "increment", "decrement", "randomize"].contains(text)
                        })
                        .map(str::to_string)
                {
                    values.remove(seed_at + 1);
                    self.unknown(
                        COMFY_BLUEPRINT_FRONTEND_FIELD,
                        Some(expanded_id.to_string()),
                        Some("control_after_generate".to_string()),
                        format!(
                            "node \"{expanded_id}\" seed control widget \"{control}\" is frontend-only (regenerate behavior); it does not reach the compiled prompt and stays verbatim in the retained source"
                        ),
                    );
                }
                if values.len() != widget_names.len() {
                    self.error(
                        COMFY_BLUEPRINT_WIDGET_MISMATCH,
                        Some(expanded_id.to_string()),
                        Some("widgets_values".to_string()),
                        format!(
                            "node \"{expanded_id}\" ({ty}) widgets_values has {} values for {} widget inputs ({}); align the frontend widgets with the observed schema or re-save the workflow",
                            values.len(),
                            widget_names.len(),
                            widget_names.join(", ")
                        ),
                    );
                } else {
                    for (name, value) in widget_names.iter().zip(values) {
                        compiled.insert(name.clone(), value);
                    }
                }
            }
            Some(Value::Object(map)) => {
                for (key, value) in map {
                    if widget_names.iter().any(|name| name == key) {
                        compiled.insert(key.clone(), value.clone());
                    } else {
                        self.error(
                            COMFY_BLUEPRINT_WIDGET_MISMATCH,
                            Some(expanded_id.to_string()),
                            Some(key.clone()),
                            format!(
                                "node \"{expanded_id}\" ({ty}) widgets_values names \"{key}\", which is not one of its widget inputs ({}); the value is refused, never dropped",
                                widget_names.join(", ")
                            ),
                        );
                    }
                }
                for name in &widget_names {
                    if !map.contains_key(name) {
                        self.error(
                            COMFY_BLUEPRINT_WIDGET_MISMATCH,
                            Some(expanded_id.to_string()),
                            Some(name.clone()),
                            format!(
                                "node \"{expanded_id}\" ({ty}) widgets_values is missing widget \"{name}\""
                            ),
                        );
                    }
                }
            }
            Some(_) => {
                self.error(
                    COMFY_BLUEPRINT_WIDGET_MISMATCH,
                    Some(expanded_id.to_string()),
                    Some("widgets_values".to_string()),
                    format!(
                        "node \"{expanded_id}\" ({ty}) widgets_values must be an array or a name-keyed object"
                    ),
                );
            }
        }
        // Link-fed inputs, declared entries first.
        let mut processed: Vec<i64> = Vec::new();
        let mut link_jobs: Vec<(String, VisLink)> = Vec::new();
        for (slot, entry) in inputs_arr.iter().enumerate() {
            let Some(link_id) = entry.get("link").and_then(Value::as_i64) else {
                continue;
            };
            processed.push(link_id);
            let Some(rec) = links_by_id.get(&link_id) else {
                self.error(
                    COMFY_BLUEPRINT_DANGLING,
                    Some(expanded_id.to_string()),
                    entry
                        .get("name")
                        .and_then(Value::as_str)
                        .map(str::to_string),
                    format!(
                        "node \"{expanded_id}\" input references link {link_id}, which is not in this scope's links"
                    ),
                );
                continue;
            };
            if rec.dst != id {
                self.error(
                    COMFY_BLUEPRINT_DANGLING,
                    Some(expanded_id.to_string()),
                    None,
                    format!(
                        "link {link_id} targets node \"{}\" but node \"{expanded_id}\" declares it; the saved link tables disagree",
                        rec.dst
                    ),
                );
                continue;
            }
            match input_name_at(slot, &inputs_arr) {
                Some(name) => link_jobs.push((name, (*rec).clone())),
                None => self.error(
                    COMFY_BLUEPRINT_INVALID_SOURCE,
                    Some(expanded_id.to_string()),
                    None,
                    format!(
                        "node \"{expanded_id}\" input slot {slot} has no name in the saved inputs or the observed schema; the link cannot be compiled"
                    ),
                ),
            }
        }
        for rec in links {
            if rec.dst == id && !processed.contains(&rec.id) {
                match input_name_at(rec.dst_slot, &inputs_arr) {
                    Some(name) => link_jobs.push((name, rec.clone())),
                    None => self.error(
                        COMFY_BLUEPRINT_INVALID_SOURCE,
                        Some(expanded_id.to_string()),
                        None,
                        format!(
                            "link {} targets slot {} of node \"{expanded_id}\", which neither the saved inputs nor the observed schema names",
                            rec.id, rec.dst_slot
                        ),
                    ),
                }
            }
        }
        for (name, rec) in link_jobs {
            match self.resolved_value(
                nodes_by_id,
                links,
                prefix,
                boundary,
                depth,
                stack,
                &rec,
            ) {
                Some(value) => {
                    compiled.insert(name, value);
                }
                None => self.error(
                    COMFY_BLUEPRINT_DANGLING,
                    Some(expanded_id.to_string()),
                    Some(name.clone()),
                    format!(
                        "node \"{expanded_id}\" input \"{name}\" link {} source \"{}\" cannot be resolved (missing node, reroute cycle, or unbound subgraph boundary)",
                        rec.id, rec.src
                    ),
                ),
            }
        }
        let node_object = serde_json::json!({
            "class_type": ty,
            "inputs": compiled,
        });
        if prompt.contains_key(expanded_id) {
            self.error(
                COMFY_BLUEPRINT_INVALID_SOURCE,
                Some(expanded_id.to_string()),
                None,
                format!(
                    "expanded node id \"{expanded_id}\" is produced twice; the source reuses a visual id inside one scope"
                ),
            );
        } else {
            prompt.insert(expanded_id.to_string(), node_object);
        }
        if prompt.len() > 512 {
            self.error(
                COMFY_BLUEPRINT_INVALID_SOURCE,
                None,
                Some("nodes".to_string()),
                format!(
                    "expanded prompt exceeds the 512-node bound ({} nodes so far)",
                    prompt.len()
                ),
            );
        }
    }
}

/// Imports one visual (frontend) workflow document as a
/// blueprint, separately from API prompt import: widget
/// values map onto observed input names in served schema
/// order, links compile to API references (reroutes pass
/// through, upstream conversion), and supported subgraphs
/// (`definitions.subgraphs`, object-form internal links,
/// `-10`/`-20` boundaries) expand under stable
/// `"<instance>/<inner>"` ids. Presentation fields (canvas
/// position, groups, `extra.ds`) never reach the prompt and
/// are classified in diagnostics; behavior the frontend
/// owns (muted/bypassed nodes, App Mode bindings, group
/// nodes, cyclic or unbound subgraphs) refuses the import
/// with an actionable diagnostic. The source is preserved
/// verbatim either way. Visual widget mapping needs a
/// snapshot built from served text or a live fetch
/// ([`ComfyCatalogSnapshot::from_object_info_text`]); a
/// snapshot parsed from a `Value` carries no served order
/// and widget-carrying nodes refuse instead of guessing.
///
/// # Errors
/// [`ComfyBlueprintError`] with bounded diagnostics; see
/// [`import_api_prompt`] for the shared codes.
pub fn import_visual_workflow(
    source: &Value,
    snapshot: Option<&ComfyCatalogSnapshot>,
    expected_revision: Option<&str>,
) -> Result<ComfyBlueprint, ComfyBlueprintError> {
    let mut diagnostics: Vec<ComfyBlueprintDiagnostic> = Vec::new();
    let Some(doc) = source.as_object() else {
        push_blueprint_diag(
            &mut diagnostics,
            COMFY_BLUEPRINT_INVALID_SOURCE,
            "error",
            None,
            None,
            "visual workflow must be a JSON object with a nodes array".to_string(),
        );
        return Err(ComfyBlueprintError { diagnostics });
    };
    const KNOWN_TOP: [&str; 11] = [
        "id",
        "revision",
        "last_node_id",
        "last_link_id",
        "nodes",
        "links",
        "groups",
        "config",
        "extra",
        "version",
        "definitions",
    ];
    for key in doc.keys() {
        if !KNOWN_TOP.contains(&key.as_str()) && key != "state" {
            push_blueprint_diag(
                &mut diagnostics,
                COMFY_BLUEPRINT_UNKNOWN_FIELD,
                "unknown",
                None,
                Some(key.clone()),
                format!(
                    "visual workflow field \"{key}\" is outside the imported shape; preserved verbatim in the retained source"
                ),
            );
        }
    }
    if doc
        .get("extra")
        .and_then(|extra| extra.get("linearMode"))
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        push_blueprint_diag(
            &mut diagnostics,
            COMFY_BLUEPRINT_FRONTEND_UNSUPPORTED,
            "error",
            None,
            Some("extra.linearMode".to_string()),
            "workflow carries App Mode bindings (extra.linearMode); import it with App Mode off, or bind the app inputs as regular nodes first".to_string(),
        );
    }
    if let Some(groups) = doc.get("groups").and_then(Value::as_array)
        && !groups.is_empty()
    {
        push_blueprint_diag(
            &mut diagnostics,
            COMFY_BLUEPRINT_FRONTEND_FIELD,
            "unknown",
            None,
            Some("groups".to_string()),
            format!(
                "{} canvas group(s) are presentation-only; they do not reach the compiled prompt and stay verbatim in the retained source",
                groups.len()
            ),
        );
    }
    let mut definitions: std::collections::BTreeMap<String, Value> =
        std::collections::BTreeMap::new();
    if let Some(defs_doc) = doc.get("definitions") {
        if let Some(fields) = defs_doc.as_object() {
            for key in fields.keys() {
                if key != "subgraphs" {
                    push_blueprint_diag(
                        &mut diagnostics,
                        COMFY_BLUEPRINT_UNKNOWN_FIELD,
                        "unknown",
                        None,
                        Some(format!("definitions.{key}")),
                        format!(
                            "definitions field \"{key}\" is outside the imported subgraph shape; preserved verbatim in the retained source"
                        ),
                    );
                }
            }
        }
        if let Some(subgraphs) = defs_doc.get("subgraphs").and_then(Value::as_array) {
            for def in subgraphs {
                match def.get("id").and_then(Value::as_str) {
                    Some(id) if !id.is_empty() => {
                        definitions.insert(id.to_string(), def.clone());
                    }
                    _ => push_blueprint_diag(
                        &mut diagnostics,
                        COMFY_BLUEPRINT_INVALID_SOURCE,
                        "error",
                        None,
                        Some("definitions.subgraphs".to_string()),
                        "subgraph definition without a string id cannot be expanded".to_string(),
                    ),
                }
            }
        }
    }
    let Some(nodes) = doc.get("nodes").and_then(Value::as_array) else {
        push_blueprint_diag(
            &mut diagnostics,
            COMFY_BLUEPRINT_INVALID_SOURCE,
            "error",
            None,
            Some("nodes".to_string()),
            "visual workflow has no nodes array".to_string(),
        );
        return Err(ComfyBlueprintError { diagnostics });
    };
    let (links, malformed) = parse_vis_links(doc.get("links"));
    if malformed > 0 {
        push_blueprint_diag(
            &mut diagnostics,
            COMFY_BLUEPRINT_INVALID_SOURCE,
            "error",
            None,
            Some("links".to_string()),
            format!(
                "{malformed} link entr{} match neither the tuple nor the object link shape",
                if malformed == 1 { "y" } else { "ies" }
            ),
        );
    }
    let mut converter = BlueprintConverter {
        snapshot,
        definitions: definitions.clone(),
        used_definitions: Vec::new(),
        diagnostics: Vec::new(),
        expanded: Vec::new(),
    };
    let mut prompt_map: serde_json::Map<String, Value> = serde_json::Map::new();
    converter.convert_scope(
        nodes,
        &links,
        "",
        &BoundaryMap::new(),
        0,
        &[],
        &mut prompt_map,
    );
    for id in definitions.keys() {
        if !converter.used_definitions.contains(id) {
            converter.unknown(
                COMFY_BLUEPRINT_UNKNOWN_FIELD,
                None,
                Some("definitions.subgraphs".to_string()),
                format!(
                    "subgraph definition \"{id}\" is preserved in the retained source but no instance expands it"
                ),
            );
        }
    }
    diagnostics.extend(converter.diagnostics.iter().cloned());
    if diagnostics.iter().any(|diag| diag.severity == "error") {
        return Err(ComfyBlueprintError { diagnostics });
    }
    finish_blueprint_import(
        BLUEPRINT_SOURCE_VISUAL,
        source.clone(),
        Value::Object(prompt_map),
        snapshot,
        expected_revision,
        diagnostics,
        converter.expanded.clone(),
    )
}

/// Live API prompt import over the adopted endpoint: fetch
/// one snapshot (served order included), then
/// [`import_api_prompt`]. GET probes only.
///
/// # Errors
/// As [`fetch_catalog_snapshot`] and [`import_api_prompt`].
pub fn import_api_prompt_catalog(
    config: &ComfyConfig,
    source: &Value,
    expected_revision: Option<&str>,
) -> Result<ComfyBlueprint, ComfyBlueprintError> {
    let snapshot = fetch_catalog_snapshot(config)?;
    import_api_prompt(source, Some(&snapshot), expected_revision)
}

/// Live visual workflow import over the adopted endpoint:
/// fetch one snapshot (served order included), then
/// [`import_visual_workflow`]. GET probes only.
///
/// # Errors
/// As [`fetch_catalog_snapshot`] and [`import_visual_workflow`].
pub fn import_visual_workflow_catalog(
    config: &ComfyConfig,
    source: &Value,
    expected_revision: Option<&str>,
) -> Result<ComfyBlueprint, ComfyBlueprintError> {
    let snapshot = fetch_catalog_snapshot(config)?;
    import_visual_workflow(source, Some(&snapshot), expected_revision)
}

fn valid_fragment_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && !name.contains('/')
        && name
            .chars()
            .all(|char| !char.is_whitespace() && !char.is_control())
}

/// Composes two imported fragments into one executable
/// blueprint (AC2): every node id is remapped to the stable
/// `"<fragment>/<original>"` form (recorded in `id_map`),
/// internal links follow the remap, and each connection
/// rewires one target input to one named port of the other
/// fragment. Both sources are retained verbatim in the
/// manifest beside digests, and the composed prompt carries
/// the merged dependency requirements: revalidated against
/// `snapshot` when one is supplied (SAI-228 codes refuse a
/// composing that does not type-check), otherwise merged
/// from the fragments with composed node ids and `unknown`
/// statuses preserved. A connection whose source port type
/// is `unknown` is reported, never silently accepted as
/// typed.
///
/// # Errors
/// [`ComfyBlueprintError`] with bounded diagnostics:
/// [`COMFY_BLUEPRINT_CONNECTION_INVALID`] for bad fragment
/// names, unknown fragments or duplicate targets,
/// [`COMFY_BLUEPRINT_PORT_UNKNOWN`] for unspelled ports,
/// [`COMFY_BLUEPRINT_DANGLING`] for internal links that do
/// not survive the remap, and the SAI-228 codes when
/// snapshot validation of the composed prompt fails.
pub fn compose_blueprints(
    left_name: &str,
    left: &ComfyBlueprint,
    right_name: &str,
    right: &ComfyBlueprint,
    connections: &[ComfyBlueprintConnection],
    snapshot: Option<&ComfyCatalogSnapshot>,
    expected_revision: Option<&str>,
) -> Result<ComfyComposedBlueprint, ComfyBlueprintError> {
    let mut diagnostics: Vec<ComfyBlueprintDiagnostic> = Vec::new();
    for name in [left_name, right_name] {
        if !valid_fragment_name(name) {
            push_blueprint_diag(
                &mut diagnostics,
                COMFY_BLUEPRINT_CONNECTION_INVALID,
                "error",
                None,
                Some("fragment".to_string()),
                format!("fragment name {name:?} must be 1..64 visible characters without '/'"),
            );
        }
    }
    if left_name == right_name {
        push_blueprint_diag(
            &mut diagnostics,
            COMFY_BLUEPRINT_CONNECTION_INVALID,
            "error",
            None,
            Some("fragment".to_string()),
            "the two fragment names must differ".to_string(),
        );
    }
    if !diagnostics.is_empty() {
        return Err(ComfyBlueprintError { diagnostics });
    }
    let fragments: [(&str, &ComfyBlueprint); 2] = [(left_name, left), (right_name, right)];
    let find_fragment = |name: &str| -> Option<&ComfyBlueprint> {
        fragments
            .iter()
            .find(|(entry_name, _)| *entry_name == name)
            .map(|(_, blueprint)| *blueprint)
    };
    // Stable remap: fragment order, then node-id order.
    let mut id_map: Vec<ComfyBlueprintIdMap> = Vec::new();
    let mut prompt_map: serde_json::Map<String, Value> = serde_json::Map::new();
    for (name, blueprint) in &fragments {
        let Some(nodes) = blueprint.prompt.as_object() else {
            push_blueprint_diag(
                &mut diagnostics,
                COMFY_BLUEPRINT_INVALID_SOURCE,
                "error",
                None,
                Some("prompt".to_string()),
                format!("fragment \"{name}\" prompt is not a node object"),
            );
            continue;
        };
        let mut remap: std::collections::BTreeMap<String, String> =
            std::collections::BTreeMap::new();
        for original_id in nodes.keys() {
            let composed_id = format!("{name}/{original_id}");
            remap.insert(original_id.clone(), composed_id.clone());
            id_map.push(ComfyBlueprintIdMap {
                fragment: (*name).to_string(),
                original_id: original_id.clone(),
                composed_id,
            });
        }
        for (original_id, node) in nodes {
            let mut node = node.clone();
            if let Some(inputs) = node.get_mut("inputs").and_then(Value::as_object_mut) {
                for (input_name, value) in inputs.iter_mut() {
                    if let Some((target, index)) = as_prompt_link(value) {
                        match remap.get(&target) {
                            Some(composed_target) => {
                                *value = serde_json::json!([composed_target, index]);
                            }
                            None => push_blueprint_diag(
                                &mut diagnostics,
                                COMFY_BLUEPRINT_DANGLING,
                                "error",
                                Some(original_id.clone()),
                                Some(input_name.clone()),
                                format!(
                                    "fragment \"{name}\" node \"{original_id}\" input \"{input_name}\" links from \"{target}\", which the remap does not contain"
                                ),
                            ),
                        }
                    }
                }
            }
            prompt_map.insert(remap[original_id].clone(), node);
        }
    }
    if diagnostics.iter().any(|diag| diag.severity == "error") {
        return Err(ComfyBlueprintError { diagnostics });
    }
    // Connections: explicit ports in, explicit targets out.
    let mut targets: Vec<(String, String, String)> = Vec::new();
    for connection in connections {
        let Some(from_blueprint) = find_fragment(&connection.from_fragment) else {
            push_blueprint_diag(
                &mut diagnostics,
                COMFY_BLUEPRINT_CONNECTION_INVALID,
                "error",
                None,
                Some("from_fragment".to_string()),
                format!(
                    "connection from_fragment {:?} names neither \"{left_name}\" nor \"{right_name}\"",
                    connection.from_fragment
                ),
            );
            continue;
        };
        let Some(to_blueprint) = find_fragment(&connection.to_fragment) else {
            push_blueprint_diag(
                &mut diagnostics,
                COMFY_BLUEPRINT_CONNECTION_INVALID,
                "error",
                None,
                Some("to_fragment".to_string()),
                format!(
                    "connection to_fragment {:?} names neither \"{left_name}\" nor \"{right_name}\"",
                    connection.to_fragment
                ),
            );
            continue;
        };
        let Some(port) = from_blueprint
            .ports
            .iter()
            .find(|port| port.name == connection.from_port)
        else {
            push_blueprint_diag(
                &mut diagnostics,
                COMFY_BLUEPRINT_PORT_UNKNOWN,
                "error",
                Some(connection.to_node_id.clone()),
                Some(connection.to_input.clone()),
                format!(
                    "fragment \"{}\" spells no port {:?}; available ports: {}",
                    connection.from_fragment,
                    connection.from_port,
                    from_blueprint
                        .ports
                        .iter()
                        .map(|port| port.name.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
            );
            continue;
        };
        let port = port.clone();
        let to_nodes = to_blueprint.prompt.as_object();
        if !to_nodes.is_some_and(|nodes| nodes.contains_key(&connection.to_node_id)) {
            push_blueprint_diag(
                &mut diagnostics,
                COMFY_BLUEPRINT_CONNECTION_INVALID,
                "error",
                Some(connection.to_node_id.clone()),
                Some(connection.to_input.clone()),
                format!(
                    "fragment \"{}\" has no node {:?} to rewire",
                    connection.to_fragment, connection.to_node_id
                ),
            );
            continue;
        }
        let target_key = (
            connection.to_fragment.clone(),
            connection.to_node_id.clone(),
            connection.to_input.clone(),
        );
        if targets.contains(&target_key) {
            push_blueprint_diag(
                &mut diagnostics,
                COMFY_BLUEPRINT_CONNECTION_INVALID,
                "error",
                Some(connection.to_node_id.clone()),
                Some(connection.to_input.clone()),
                format!(
                    "two connections rewire \"{}.{}\" of fragment \"{}\"; the second would silently overwrite the first",
                    connection.to_node_id, connection.to_input, connection.to_fragment
                ),
            );
            continue;
        }
        targets.push(target_key);
        if port.port_type == "unknown" && snapshot.is_none() {
            push_blueprint_diag(
                &mut diagnostics,
                COMFY_BLUEPRINT_UNKNOWN_FIELD,
                "unknown",
                Some(connection.to_node_id.clone()),
                Some(connection.to_input.clone()),
                format!(
                    "connection from port \"{}\" of fragment \"{}\" has unknown type; it is wired by name and stays unresolved until a catalog snapshot types it",
                    connection.from_port, connection.from_fragment
                ),
            );
        }
        let composed_from = format!("{}/{}", connection.from_fragment, port.node_id);
        let composed_to = format!("{}/{}", connection.to_fragment, connection.to_node_id);
        if let Some(inputs) = prompt_map
            .get_mut(&composed_to)
            .and_then(|node| node.get_mut("inputs"))
            .and_then(Value::as_object_mut)
        {
            inputs.insert(
                connection.to_input.clone(),
                serde_json::json!([composed_from, port.output_index]),
            );
        }
    }
    if diagnostics.iter().any(|diag| diag.severity == "error") {
        return Err(ComfyBlueprintError { diagnostics });
    }
    let prompt = Value::Object(prompt_map);
    let workflow_digest = blake3_hex(canonical_json(&prompt).as_bytes());
    let (catalog_revision, requirements) = match snapshot {
        Some(snapshot) => {
            let report = snapshot
                .validate_prompt(&prompt, expected_revision)
                .map_err(ComfyBlueprintError::from_job)?;
            for diag in &report.diagnostics {
                diagnostics.push(blueprint_diagnostic_from_prompt(diag));
            }
            if !report.valid {
                return Err(ComfyBlueprintError { diagnostics });
            }
            (
                report.requirements.catalog_revision.clone(),
                report.requirements,
            )
        }
        None => {
            // Merge fragment manifests under composed ids;
            // unresolved entries keep their fragment prefix.
            let mut nodes: Vec<ComfyGraphNodeRequirement> = Vec::new();
            let mut packages: Vec<String> = Vec::new();
            let mut models: Vec<ComfyGraphModelRequirement> = Vec::new();
            let mut unresolved: Vec<String> = Vec::new();
            for (name, blueprint) in &fragments {
                for node in &blueprint.requirements.nodes {
                    nodes.push(ComfyGraphNodeRequirement {
                        node_id: format!("{name}/{}", node.node_id),
                        class_type: node.class_type.clone(),
                        python_module: node.python_module.clone(),
                        status: node.status.clone(),
                    });
                }
                for package in &blueprint.requirements.node_packages {
                    if !packages.contains(package) {
                        packages.push(package.clone());
                    }
                }
                for model in &blueprint.requirements.models {
                    if !models.contains(model) {
                        models.push(model.clone());
                    }
                }
                for entry in &blueprint.requirements.unresolved {
                    push_unresolved(&mut unresolved, format!("fragment \"{name}\": {entry}"));
                }
            }
            packages.sort();
            (
                String::new(),
                ComfyGraphRequirements {
                    schema: COMFY_GRAPH_REQUIREMENTS_SCHEMA.to_string(),
                    catalog_revision: String::new(),
                    nodes,
                    node_packages: packages,
                    models,
                    unresolved,
                },
            )
        }
    };
    let ports = derive_blueprint_ports(&prompt, snapshot);
    Ok(ComfyComposedBlueprint {
        schema: COMFY_BLUEPRINT_COMPOSITION_SCHEMA.to_string(),
        catalog_revision,
        prompt,
        workflow_digest,
        sources: fragments
            .iter()
            .map(|(name, blueprint)| ComfyComposedSource {
                name: (*name).to_string(),
                source_kind: blueprint.source_kind.clone(),
                source_digest: blueprint.source_digest.clone(),
                prompt_digest: blueprint.workflow_digest.clone(),
                source: blueprint.source.clone(),
            })
            .collect(),
        id_map,
        connections: connections.to_vec(),
        ports,
        requirements,
        diagnostics,
    })
}
