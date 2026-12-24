//! Bounded ComfyUI catalog discovery (SAI-227): one pure
//! snapshot projected size-first for search/describe, plus
//! the live `/object_info` fetch over the facade transport.
//! Extracted from `media_comfy.rs` in SAI-261 behind the
//! unchanged `media_comfy` facade; the HTTP transport itself
//! lives in `super::transport` since SAI-262.

use super::transport::{ComfyConfig, ErrKind, HttpClient, parse_json_body, probe_system_stats};
use super::{
    COMFY_BACKEND_UNAVAILABLE, COMFY_CATALOG_ENDPOINT_ABSENT, COMFY_CATALOG_OVERSIZED,
    COMFY_CATALOG_STALE, COMFY_DIAGNOSTIC_MODEL_MISSING, COMFY_DIAGNOSTIC_NODE_PACKAGE_MISSING,
    COMFY_DIAGNOSTIC_NODE_UNAVAILABLE, COMFY_INCOMPATIBLE, COMFY_INVALID_CATALOG_REQUEST,
    COMFY_NODE_UNAVAILABLE, MAX_JSON_BYTES, blake3_hex, builtin_workflow, canonical_json,
    job_err,
};
use crate::jobs::JobError;
use schemars::JsonSchema;
use serde::de::{IgnoredAny, MapAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

// ---------------------------------------------------------------------------
// SAI-227: bounded Comfy catalog discovery over one pure snapshot.
// The legacy API offers no paginated catalog endpoint (probed
// surface, SAI-225), so one bounded `/object_info` fetch is
// projected size-first: search returns one page, describe one
// resource. The consumer never receives the whole catalog in
// one answer; the server document itself stays bounded by
// MAX_CATALOG_BYTES / MAX_CATALOG_NODES and is refused whole
// when oversized, never truncated into a partial catalog.

/// Schema of a paginated catalog search report.
pub const COMFY_CATALOG_SEARCH_SCHEMA: &str = "saiakera.comfy-catalog-search.v1";
/// Schema of a one-resource catalog describe report.
pub const COMFY_CATALOG_DESCRIBE_SCHEMA: &str = "saiakera.comfy-catalog-describe.v1";
/// Byte bound of one `/object_info` catalog document.
pub const MAX_CATALOG_BYTES: usize = MAX_JSON_BYTES;
/// Maximum nodes in one accepted catalog snapshot.
pub const MAX_CATALOG_NODES: usize = 8192;
/// Maximum entries in one search page.
pub const MAX_CATALOG_PAGE: usize = 50;
/// Default entries in one search page (`limit: 0` means this).
pub const DEFAULT_CATALOG_PAGE: usize = 20;
/// Maximum query bytes in one catalog search.
pub const MAX_CATALOG_QUERY_BYTES: usize = 256;
/// Maximum caller requirement/authorization entries.
pub const MAX_CATALOG_REQUIREMENTS: usize = 64;
/// Maximum inputs spelled out in one describe card.
pub const MAX_CATALOG_DESCRIBE_INPUTS: usize = 128;
/// Maximum list values spelled out for one input.
pub const MAX_CATALOG_VALUES: usize = 64;
/// Maximum diagnostics in one catalog report.
pub const MAX_CATALOG_DIAGNOSTICS: usize = 64;

/// Caller-declared requirements and authorizations a catalog
/// projection is judged against (SAI-227). `declared` in a
/// report means the approved built-in workflow or one of
/// these lists names the resource; `authorized` means only
/// this list names it. Missing requirements become bounded
/// diagnostics, never silent omissions.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ComfyCatalogOptions {
    /// Revision from an earlier snapshot; a mismatch is
    /// [`COMFY_CATALOG_STALE`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_revision: Option<String>,
    /// Model filenames the caller requires to be installed.
    #[serde(default)]
    pub required_models: Vec<String>,
    /// Node class types the caller requires to be installed.
    #[serde(default)]
    pub required_nodes: Vec<String>,
    /// Node packages (a node's `python_module` prefix) the
    /// caller requires at least one observed node to declare.
    #[serde(default)]
    pub required_node_packages: Vec<String>,
    /// Resource ids (node class or model filename) the caller
    /// authorizes. Presence alone never authorizes.
    #[serde(default)]
    pub authorized: Vec<String>,
}

/// One bounded search request: case-insensitive substring over
/// node id/display/category/module/output types or model
/// filename, one kind filter, offset pagination.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ComfyCatalogSearchRequest {
    /// Substring query (empty matches everything, paginated).
    #[serde(default)]
    pub query: String,
    /// `"node"`, `"model"` or absent for both.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    /// Page size; `0` means [`DEFAULT_CATALOG_PAGE`], values
    /// over [`MAX_CATALOG_PAGE`] clamp to it (echoed back).
    #[serde(default)]
    pub limit: usize,
    /// Offset into the deterministic (id-sorted) match order.
    #[serde(default)]
    pub offset: usize,
}

/// One bounded requirements diagnostic: a declared model,
/// node or node package the observation does not satisfy.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ComfyCatalogDiagnostic {
    /// Stable code (`comfy_model_missing`,
    /// `comfy_node_unavailable` or
    /// `comfy_node_package_missing`).
    pub code: String,
    /// Resource kind (`model`, `node` or `node_package`).
    pub kind: String,
    /// Bounded required name the diagnostic is about.
    pub name: String,
    /// One-line English explanation.
    pub message: String,
}

/// Presence axes of one catalog resource, kept separate so
/// no axis implies another (SAI-227 AC2/AC5): declared is
/// not observed, installed is not verified, and presence is
/// not authorization.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ComfyCatalogFlags {
    /// Approved built-in workflow or caller requirements
    /// name this resource.
    pub declared: bool,
    /// The observed snapshot catalogs this resource.
    pub observed: bool,
    /// Installed on the server (equals `observed` here: the
    /// catalog is the installation evidence available).
    pub installed: bool,
    /// Obtainable from here: already obtained when installed;
    /// a missing resource reports false because this slice
    /// probes no obtain source.
    pub obtainable: bool,
    /// Observed with a usable shape (node: input object and
    /// output list; model: listed by an observed loader).
    pub compatible: bool,
    /// Execution-verified. Catalog discovery never sets this:
    /// verification is a `media image` job receipt, not
    /// presence in `/object_info`.
    pub verified: bool,
    /// The caller explicitly authorized this exact id.
    pub authorized: bool,
    /// Part of the approved built-in workflow (for nodes).
    pub known: bool,
    /// Outside the approved built-in workflow. Custom types
    /// are preserved verbatim regardless of this flag.
    pub custom: bool,
}

/// One compact search result row: identity, kind and the
/// separated presence axes, with no input detail.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ComfyCatalogEntry {
    /// Node class type or model filename, verbatim.
    pub id: String,
    /// `"node"` or `"model"`.
    pub kind: String,
    /// Server display name (nodes; models repeat the id).
    pub display_name: String,
    /// Server category (nodes; empty for models).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub category: String,
    /// Server `python_module` (nodes; empty for models).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub python_module: String,
    /// Raw output type strings, verbatim (bounded).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub output_types: Vec<String>,
    /// Separated presence axes of this resource.
    pub flags: ComfyCatalogFlags,
}

/// Paginated catalog search result over one snapshot.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ComfyCatalogSearchReport {
    /// Report schema (`saiakera.comfy-catalog-search.v1`).
    pub schema: String,
    /// Observed origin for live reports; absent for a pure
    /// snapshot projection.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub endpoint: Option<String>,
    /// Canonical catalog revision of the snapshot searched.
    pub catalog_revision: String,
    /// Echoed query.
    pub query: String,
    /// Echoed kind filter, when set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    /// Effective page size applied (the caller's is clamped
    /// to [`MAX_CATALOG_PAGE`]).
    pub limit: usize,
    /// Effective offset applied.
    pub offset: usize,
    /// Total matches before pagination.
    pub total_matches: usize,
    /// Nodes in the observed snapshot.
    pub node_count: usize,
    /// Models in the observed snapshot.
    pub model_count: usize,
    /// This page, in deterministic id order.
    pub entries: Vec<ComfyCatalogEntry>,
    /// Offset of the next page, when more matches remain.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_offset: Option<usize>,
    /// Bounded missing-requirement diagnostics.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub diagnostics: Vec<ComfyCatalogDiagnostic>,
}

/// One describe input: name, section, and the raw server
/// type string preserved verbatim (unknown custom types
/// included), plus bounded list values when the server
/// spells a choice list.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ComfyCatalogInput {
    /// Input name, verbatim.
    pub name: String,
    /// `"required"` or `"optional"`.
    pub section: String,
    /// Raw type string, verbatim (`"list"` when the server
    /// spells the type as a value list).
    #[serde(rename = "type")]
    pub input_type: String,
    /// Bounded choice values, when spelled by the server.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub values: Vec<String>,
    /// Total choice values the server spells.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub values_total: usize,
    /// Whether `values` was truncated to its bound.
    #[serde(default, skip_serializing_if = "is_false")]
    pub values_truncated: bool,
}

fn is_zero(value: &usize) -> bool {
    *value == 0
}

fn is_false(value: &bool) -> bool {
    !*value
}

/// One describe output: optional name and raw type string.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ComfyCatalogOutput {
    /// Server output name, when spelled.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Raw output type string, verbatim.
    #[serde(rename = "type")]
    pub output_type: String,
}

/// One-resource catalog describe card.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ComfyCatalogDescribeReport {
    /// Report schema (`saiakera.comfy-catalog-describe.v1`).
    pub schema: String,
    /// Observed origin for live reports; absent for a pure
    /// snapshot projection.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub endpoint: Option<String>,
    /// Canonical catalog revision of the snapshot described.
    pub catalog_revision: String,
    /// Node class type or model filename, verbatim.
    pub id: String,
    /// `"node"` or `"model"`.
    pub kind: String,
    /// Server display name.
    pub display_name: String,
    /// Server description, truncated to 512 characters.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    /// Server category (nodes; empty for models).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub category: String,
    /// Server `python_module` (nodes; empty for models).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub python_module: String,
    /// Whether the node is an output node (models: false).
    pub output_node: bool,
    /// Separated presence axes of this resource.
    pub flags: ComfyCatalogFlags,
    /// Node inputs with raw types preserved (models: empty).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub inputs: Vec<ComfyCatalogInput>,
    /// Node outputs with raw types preserved (models: empty).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub outputs: Vec<ComfyCatalogOutput>,
    /// Loader nodes listing this model (models only).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub loader_nodes: Vec<String>,
    /// Bounded missing-requirement diagnostics.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub diagnostics: Vec<ComfyCatalogDiagnostic>,
}

/// One observed node definition, projected from its raw
/// `/object_info` entry. Raw type strings stay on the entry
/// until describe spells them; search only needs identity.
#[derive(Clone, Debug)]
pub(super) struct CatalogNode {
    pub(super) raw: Value,
    pub(super) display_name: String,
    pub(super) category: String,
    pub(super) python_module: String,
    pub(super) output_types: Vec<String>,
    pub(super) compatible: bool,
}

/// A pinned, pure catalog snapshot: the one projection every
/// transport (SDK library, CLI, MCP) searches and describes
/// identically. Built from an `/object_info` document value;
/// the live fetch is [`fetch_catalog_snapshot`].
#[derive(Clone, Debug)]
pub struct ComfyCatalogSnapshot {
    pub(super) revision: String,
    pub(super) endpoint: Option<String>,
    pub(super) nodes: std::collections::BTreeMap<String, CatalogNode>,
    /// Model filename -> sorted loader node ids listing it.
    pub(super) models: std::collections::BTreeMap<String, Vec<String>>,
    /// Input names per class in `/object_info` document order
    /// (required section entries in served order, then optional
    /// ones), when the snapshot was built from the served text
    /// (SAI-229 visual widget mapping). From a parsed `Value`
    /// the order is map order and is marked unordered: the
    /// frontend lays widgets out in served order, so an
    /// unordered snapshot must not guess a mapping.
    pub(super) input_order: std::collections::BTreeMap<String, Vec<String>>,
    /// True when `input_order` follows the served document.
    pub(super) input_order_document_ordered: bool,
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    text.chars().take(max_chars).collect()
}

pub(super) fn raw_string_list(value: Option<&Value>, cap: usize) -> Vec<String> {
    value
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .take(cap)
                .filter_map(|item| {
                    item.as_str()
                        .map(|text| truncate_chars(text, 128))
                        .or_else(|| Some(truncate_chars(&canonical_json(item), 128)))
                })
                .collect()
        })
        .unwrap_or_default()
}

pub(super) fn node_output_types(raw: &Value) -> Vec<String> {
    raw_string_list(raw.get("output"), 16)
}

fn node_shape_compatible(raw: &Value) -> bool {
    raw.get("input").is_some_and(Value::is_object) && raw.get("output").is_some_and(Value::is_array)
}

/// Filename suffixes collected as models from server choice
/// lists. Deliberately a file-shape heuristic, not a loader
/// registry: any node's list-valued input may catalog models.
pub(super) const MODEL_SUFFIXES: [&str; 7] = [
    ".safetensors",
    ".ckpt",
    ".gguf",
    ".pt",
    ".pth",
    ".bin",
    ".onnx",
];

fn list_values_of_input(spec: &Value) -> Vec<String> {
    let Some(items) = spec
        .as_array()
        .and_then(|cells| cells.first())
        .and_then(Value::as_array)
    else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(|item| item.as_str().map(str::to_string))
        .collect()
}

fn collect_models(
    nodes: &std::collections::BTreeMap<String, CatalogNode>,
) -> std::collections::BTreeMap<String, Vec<String>> {
    let mut models: std::collections::BTreeMap<String, Vec<String>> =
        std::collections::BTreeMap::new();
    for (node_id, node) in nodes {
        let Some(input) = node.raw.get("input").and_then(Value::as_object) else {
            continue;
        };
        for section in input.values() {
            let Some(section) = section.as_object() else {
                continue;
            };
            for spec in section.values() {
                for name in list_values_of_input(spec) {
                    let lower = name.to_ascii_lowercase();
                    if MODEL_SUFFIXES.iter().any(|suffix| lower.ends_with(suffix))
                        && name.len() <= 255
                        && !name.chars().any(char::is_control)
                    {
                        let loaders = models.entry(name).or_default();
                        if !loaders.contains(node_id) {
                            loaders.push(node_id.clone());
                        }
                    }
                }
            }
        }
    }
    models
}

/// Node class types the approved built-in workflow declares,
/// derived from its template (the single source, no second list).
fn builtin_workflow_node_types() -> Vec<String> {
    let mut types: Vec<String> = builtin_workflow()
        .as_object()
        .map(|graph| {
            graph
                .values()
                .filter_map(|node| node.get("class_type").and_then(Value::as_str))
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    types.sort();
    types.dedup();
    types
}

fn invalid_catalog_request(message: impl Into<String>) -> JobError {
    job_err(COMFY_INVALID_CATALOG_REQUEST, message)
}

fn validate_catalog_options(options: &ComfyCatalogOptions) -> Result<(), JobError> {
    for (field, list) in [
        ("required_models", &options.required_models),
        ("required_nodes", &options.required_nodes),
        ("required_node_packages", &options.required_node_packages),
        ("authorized", &options.authorized),
    ] {
        if list.len() > MAX_CATALOG_REQUIREMENTS {
            return Err(invalid_catalog_request(format!(
                "{field} has {} entries, over the {MAX_CATALOG_REQUIREMENTS}-entry bound",
                list.len()
            )));
        }
        for entry in list {
            if entry.is_empty() || entry.len() > 255 || entry.chars().any(char::is_control) {
                return Err(invalid_catalog_request(format!(
                    "{field} entry is empty, over 255 bytes, or carries control characters"
                )));
            }
        }
    }
    if let Some(expected) = &options.expected_revision
        && expected.len() > 128
    {
        return Err(invalid_catalog_request(
            "expected_revision exceeds 128 bytes",
        ));
    }
    Ok(())
}

/// Input names per class read from a parsed document value
/// (required entries, then optional), in map order. Marks a
/// snapshot whose order is *not* trusted as served order.
fn value_input_order(document: &Value) -> std::collections::BTreeMap<String, Vec<String>> {
    let mut out: std::collections::BTreeMap<String, Vec<String>> =
        std::collections::BTreeMap::new();
    let Some(classes) = document.as_object() else {
        return out;
    };
    for (class, raw) in classes {
        let mut names: Vec<String> = Vec::new();
        if let Some(sections) = raw.get("input").and_then(Value::as_object) {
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
        out.insert(class.clone(), names);
    }
    out
}

/// Order-collecting parse of an `/object_info` document:
/// class -> input names in served order. `serde_json` hands
/// map keys to the visitor in document order regardless of
/// the `Value` map representation, so this recovers the
/// frontend widget order from the served text alone.
struct OrderedInputNames(std::collections::BTreeMap<String, Vec<String>>);

/// One input-section map (`required`/`optional`): its input
/// names in served order, specs ignored.
struct OrderedNameMap(Vec<String>);

impl<'de> Deserialize<'de> for OrderedNameMap {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = OrderedNameMap;
            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("an input section object")
            }
            fn visit_map<A>(self, mut access: A) -> Result<Self::Value, A::Error>
            where
                A: MapAccess<'de>,
            {
                let mut names = Vec::new();
                while let Some(name) = access.next_key::<String>()? {
                    let _ = access.next_value::<IgnoredAny>()?;
                    names.push(name);
                }
                Ok(OrderedNameMap(names))
            }
        }
        deserializer.deserialize_map(V)
    }
}

/// The `input` object of one class: section names in served
/// order, flattened to input names in served order.
struct OrderedSections(Vec<String>);

impl<'de> Deserialize<'de> for OrderedSections {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = OrderedSections;
            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("an input sections object")
            }
            fn visit_map<A>(self, mut access: A) -> Result<Self::Value, A::Error>
            where
                A: MapAccess<'de>,
            {
                let mut names: Vec<String> = Vec::new();
                while let Some(_section) = access.next_key::<String>()? {
                    for name in access.next_value::<OrderedNameMap>()?.0 {
                        if !names.contains(&name) {
                            names.push(name);
                        }
                    }
                }
                Ok(OrderedSections(names))
            }
        }
        deserializer.deserialize_map(V)
    }
}

impl<'de> Deserialize<'de> for OrderedInputNames {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        struct ClassInputs(Vec<String>);
        impl<'de> Deserialize<'de> for ClassInputs {
            fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
            where
                D: Deserializer<'de>,
            {
                struct V;
                impl<'de> Visitor<'de> for V {
                    type Value = ClassInputs;
                    fn expecting(
                        &self,
                        formatter: &mut std::fmt::Formatter<'_>,
                    ) -> std::fmt::Result {
                        formatter.write_str("one node class entry")
                    }
                    fn visit_map<A>(self, mut access: A) -> Result<Self::Value, A::Error>
                    where
                        A: MapAccess<'de>,
                    {
                        let mut names: Vec<String> = Vec::new();
                        while let Some(key) = access.next_key::<String>()? {
                            if key == "input" {
                                let sections = access.next_value::<OrderedSections>()?.0;
                                for name in sections {
                                    if !names.contains(&name) {
                                        names.push(name);
                                    }
                                }
                            } else {
                                let _ = access.next_value::<IgnoredAny>()?;
                            }
                        }
                        Ok(ClassInputs(names))
                    }
                }
                deserializer.deserialize_map(V)
            }
        }
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = OrderedInputNames;
            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("an /object_info catalog object")
            }
            fn visit_map<A>(self, mut access: A) -> Result<Self::Value, A::Error>
            where
                A: MapAccess<'de>,
            {
                let mut out: std::collections::BTreeMap<String, Vec<String>> =
                    std::collections::BTreeMap::new();
                while let Some(class) = access.next_key::<String>()? {
                    // Class entry: only its `input` order
                    // matters; every other field is ignored.
                    let inputs = access.next_value::<ClassInputs>()?;
                    out.insert(class, inputs.0);
                }
                Ok(OrderedInputNames(out))
            }
        }
        deserializer.deserialize_map(V)
    }
}

impl ComfyCatalogSnapshot {
    /// Builds a pinned snapshot from one `/object_info`
    /// document value (the exact JSON object the server
    /// answered). The revision is the blake3 of its canonical
    /// (key-sorted) encoding, so key order never matters.
    ///
    /// # Errors
    /// [`COMFY_INCOMPATIBLE`] when the document is not a JSON
    /// object; [`COMFY_CATALOG_OVERSIZED`] when it catalogs
    /// more than [`MAX_CATALOG_NODES`] nodes.
    pub fn from_object_info(document: &Value) -> Result<Self, JobError> {
        let Some(entries) = document.as_object() else {
            return Err(job_err(
                COMFY_INCOMPATIBLE,
                "/object_info did not return a node catalog object",
            ));
        };
        if entries.len() > MAX_CATALOG_NODES {
            return Err(job_err(
                COMFY_CATALOG_OVERSIZED,
                format!(
                    "/object_info catalogs {} nodes, over the {MAX_CATALOG_NODES}-node bound",
                    entries.len()
                ),
            ));
        }
        let mut nodes: std::collections::BTreeMap<String, CatalogNode> =
            std::collections::BTreeMap::new();
        for (id, raw) in entries {
            nodes.insert(
                id.clone(),
                CatalogNode {
                    display_name: raw
                        .get("display_name")
                        .and_then(Value::as_str)
                        .map(|text| truncate_chars(text, 255))
                        .unwrap_or_else(|| truncate_chars(id, 255)),
                    category: raw
                        .get("category")
                        .and_then(Value::as_str)
                        .map(|text| truncate_chars(text, 255))
                        .unwrap_or_default(),
                    python_module: raw
                        .get("python_module")
                        .and_then(Value::as_str)
                        .map(|text| truncate_chars(text, 255))
                        .unwrap_or_default(),
                    output_types: node_output_types(raw),
                    compatible: node_shape_compatible(raw),
                    raw: raw.clone(),
                },
            );
        }
        let models = collect_models(&nodes);
        Ok(Self {
            revision: blake3_hex(canonical_json(document).as_bytes()),
            endpoint: None,
            nodes,
            models,
            input_order: value_input_order(document),
            input_order_document_ordered: false,
        })
    }

    /// Like [`Self::from_object_info`] from the served
    /// `/object_info` text: the same snapshot and revision,
    /// plus each class's input names in served document order
    /// (the order the frontend lays out widgets, SAI-229).
    /// Parsing the text with an order-collecting visitor
    /// recovers that order without changing `Value` semantics
    /// anywhere else.
    ///
    /// # Errors
    /// As [`Self::from_object_info`], plus
    /// [`COMFY_INCOMPATIBLE`] when the text is not JSON.
    pub fn from_object_info_text(text: &str) -> Result<Self, JobError> {
        let document: Value = serde_json::from_str(text)
            .map_err(|_| job_err(COMFY_INCOMPATIBLE, "/object_info did not return JSON"))?;
        let mut snapshot = Self::from_object_info(&document)?;
        if let Ok(ordered) = serde_json::from_str::<OrderedInputNames>(text) {
            snapshot.input_order = ordered.0;
            snapshot.input_order_document_ordered = true;
        }
        Ok(snapshot)
    }

    /// Input names of one observed class in served document
    /// order, when this snapshot carries it.
    pub fn input_order(&self, class_type: &str) -> Option<&[String]> {
        self.input_order.get(class_type).map(Vec::as_slice)
    }

    /// Whether [`Self::input_order`] follows served document
    /// order (built from text or a live fetch) rather than
    /// parsed-map order.
    pub fn inputs_document_ordered(&self) -> bool {
        self.input_order_document_ordered
    }

    /// Canonical catalog revision of this snapshot.
    pub fn revision(&self) -> &str {
        &self.revision
    }

    /// Observed origin, for live snapshots only.
    pub fn endpoint(&self) -> Option<&str> {
        self.endpoint.as_deref()
    }

    /// Nodes cataloged in this snapshot.
    pub fn node_count(&self) -> usize {
        self.nodes.len()
    }

    /// Models cataloged in this snapshot.
    pub fn model_count(&self) -> usize {
        self.models.len()
    }

    /// Whether this snapshot catalogs node class
    /// `class_type` at all (SAI-230 catalog comparison).
    pub fn catalogs_node(&self, class_type: &str) -> bool {
        self.nodes.contains_key(class_type)
    }

    /// Observed `python_module` of one cataloged class
    /// (SAI-230 catalog comparison); `None` when the
    /// class is not cataloged, `Some("")` when the
    /// server spelled no module for it.
    pub fn node_python_module(&self, class_type: &str) -> Option<&str> {
        self.nodes
            .get(class_type)
            .map(|node| node.python_module.as_str())
    }

    /// Whether this snapshot catalogs model file `name`
    /// (SAI-230 catalog comparison).
    pub fn catalogs_model(&self, name: &str) -> bool {
        self.models.contains_key(name)
    }

    /// Node class types cataloged in this snapshot, in
    /// sorted order (SAI-234 staged-runtime smoke: the
    /// exact cataloged set a recipe smoke verifies
    /// against, without re-fetching the catalog).
    pub fn node_class_types(&self) -> Vec<String> {
        self.nodes.keys().cloned().collect()
    }

    /// Model filenames cataloged in this snapshot, in
    /// sorted order (SAI-234 staged-runtime smoke).
    pub fn model_names(&self) -> Vec<String> {
        self.models.keys().cloned().collect()
    }

    fn check_revision(&self, options: &ComfyCatalogOptions) -> Result<(), JobError> {
        if let Some(expected) = &options.expected_revision
            && !expected.is_empty()
            && expected != &self.revision
        {
            return Err(job_err(
                COMFY_CATALOG_STALE,
                format!(
                    "catalog revision \"{expected}\" is stale; the observed snapshot is \"{}\"",
                    self.revision
                ),
            ));
        }
        Ok(())
    }

    fn node_flags(
        &self,
        id: &str,
        node: Option<&CatalogNode>,
        options: &ComfyCatalogOptions,
    ) -> ComfyCatalogFlags {
        let known = builtin_workflow_node_types().contains(&id.to_string());
        let observed = node.is_some();
        ComfyCatalogFlags {
            declared: known || options.required_nodes.iter().any(|required| required == id),
            observed,
            installed: observed,
            obtainable: observed,
            compatible: node.is_some_and(|node| node.compatible),
            verified: false,
            authorized: options.authorized.iter().any(|entry| entry == id),
            known,
            custom: !known,
        }
    }

    fn model_flags(
        &self,
        id: &str,
        observed: bool,
        options: &ComfyCatalogOptions,
    ) -> ComfyCatalogFlags {
        ComfyCatalogFlags {
            declared: options
                .required_models
                .iter()
                .any(|required| required == id),
            observed,
            installed: observed,
            obtainable: observed,
            compatible: observed,
            verified: false,
            authorized: options.authorized.iter().any(|entry| entry == id),
            known: false,
            custom: false,
        }
    }

    fn diagnostics(&self, options: &ComfyCatalogOptions) -> Vec<ComfyCatalogDiagnostic> {
        let mut diagnostics = Vec::new();
        let mut push = |code: &str, kind: &str, name: &str, message: String| {
            if diagnostics.len() < MAX_CATALOG_DIAGNOSTICS {
                diagnostics.push(ComfyCatalogDiagnostic {
                    code: code.to_string(),
                    kind: kind.to_string(),
                    name: truncate_chars(name, 255),
                    message,
                });
            }
        };
        for model in &options.required_models {
            if !self.models.contains_key(model) {
                push(
                    COMFY_DIAGNOSTIC_MODEL_MISSING,
                    "model",
                    model,
                    format!(
                        "required model \"{model}\" is not cataloged by any observed loader node; no obtain source is probed in this slice"
                    ),
                );
            }
        }
        for node_id in &options.required_nodes {
            if !self.nodes.contains_key(node_id) {
                push(
                    COMFY_DIAGNOSTIC_NODE_UNAVAILABLE,
                    "node",
                    node_id,
                    format!(
                        "required node \"{node_id}\" is not in the observed catalog; workflows naming it cannot run on this server"
                    ),
                );
            }
        }
        for package in &options.required_node_packages {
            let satisfied = self.nodes.values().any(|node| {
                node.python_module == *package
                    || node
                        .python_module
                        .strip_prefix(package.as_str())
                        .is_some_and(|rest| rest.starts_with('.'))
            });
            if !satisfied {
                push(
                    COMFY_DIAGNOSTIC_NODE_PACKAGE_MISSING,
                    "node_package",
                    package,
                    format!(
                        "no observed node declares python_module \"{package}\"; the node package is missing from this server"
                    ),
                );
            }
        }
        diagnostics
    }

    fn node_entry(
        &self,
        id: &str,
        node: Option<&CatalogNode>,
        options: &ComfyCatalogOptions,
    ) -> ComfyCatalogEntry {
        ComfyCatalogEntry {
            id: id.to_string(),
            kind: "node".to_string(),
            display_name: node
                .map(|node| node.display_name.clone())
                .unwrap_or_else(|| id.to_string()),
            category: node.map(|node| node.category.clone()).unwrap_or_default(),
            python_module: node
                .map(|node| node.python_module.clone())
                .unwrap_or_default(),
            output_types: node
                .map(|node| node.output_types.clone())
                .unwrap_or_default(),
            flags: self.node_flags(id, node, options),
        }
    }

    fn model_entry(
        &self,
        id: &str,
        observed: bool,
        options: &ComfyCatalogOptions,
    ) -> ComfyCatalogEntry {
        ComfyCatalogEntry {
            id: id.to_string(),
            kind: "model".to_string(),
            display_name: id.to_string(),
            category: String::new(),
            python_module: String::new(),
            output_types: Vec::new(),
            flags: self.model_flags(id, observed, options),
        }
    }

    /// Searches this snapshot: observed resources plus
    /// declared-but-missing requirements (approved workflow
    /// nodes and caller requirements), in node-then-model id
    /// order, one bounded page at a time.
    ///
    /// # Errors
    /// [`COMFY_CATALOG_STALE`] for a mismatched expected
    /// revision; [`COMFY_INVALID_CATALOG_REQUEST`] for an
    /// out-of-bound kind, query or option list.
    pub fn search(
        &self,
        request: &ComfyCatalogSearchRequest,
        options: &ComfyCatalogOptions,
    ) -> Result<ComfyCatalogSearchReport, JobError> {
        validate_catalog_options(options)?;
        if request.query.len() > MAX_CATALOG_QUERY_BYTES {
            return Err(invalid_catalog_request(format!(
                "query exceeds {MAX_CATALOG_QUERY_BYTES} bytes"
            )));
        }
        let kind = request.kind.as_deref();
        if !matches!(kind, None | Some("node") | Some("model")) {
            return Err(invalid_catalog_request(format!(
                "kind \"{}\" is not node or model",
                kind.unwrap_or_default()
            )));
        }
        self.check_revision(options)?;
        let query = request.query.trim().to_ascii_lowercase();
        let matches_query = |haystacks: &[String]| -> bool {
            query.is_empty()
                || haystacks
                    .iter()
                    .any(|text| text.to_ascii_lowercase().contains(&query))
        };
        let mut entries: Vec<ComfyCatalogEntry> = Vec::new();
        if kind != Some("model") {
            for (id, node) in &self.nodes {
                let mut haystacks = vec![
                    id.clone(),
                    node.display_name.clone(),
                    node.category.clone(),
                    node.python_module.clone(),
                ];
                haystacks.extend(node.output_types.iter().cloned());
                if matches_query(&haystacks) {
                    entries.push(self.node_entry(id, Some(node), options));
                }
            }
            let mut missing: Vec<String> = builtin_workflow_node_types()
                .into_iter()
                .filter(|id| !self.nodes.contains_key(id))
                .collect();
            for required in &options.required_nodes {
                if !self.nodes.contains_key(required) && !missing.contains(required) {
                    missing.push(required.clone());
                }
            }
            missing.sort();
            for id in &missing {
                if matches_query(std::slice::from_ref(id)) {
                    entries.push(self.node_entry(id, None, options));
                }
            }
        }
        if kind != Some("node") {
            for id in self.models.keys() {
                if matches_query(std::slice::from_ref(id)) {
                    entries.push(self.model_entry(id, true, options));
                }
            }
            let mut missing_models: Vec<String> = options
                .required_models
                .iter()
                .filter(|model| !self.models.contains_key(*model))
                .cloned()
                .collect();
            missing_models.sort();
            missing_models.dedup();
            for id in &missing_models {
                if matches_query(std::slice::from_ref(id)) {
                    entries.push(self.model_entry(id, false, options));
                }
            }
        }
        let limit = if request.limit == 0 {
            DEFAULT_CATALOG_PAGE
        } else {
            request.limit.min(MAX_CATALOG_PAGE)
        };
        let total_matches = entries.len();
        let page: Vec<ComfyCatalogEntry> = entries
            .into_iter()
            .skip(request.offset)
            .take(limit)
            .collect();
        let returned = page.len();
        let next_offset =
            (request.offset + returned < total_matches).then_some(request.offset + returned);
        Ok(ComfyCatalogSearchReport {
            schema: COMFY_CATALOG_SEARCH_SCHEMA.to_string(),
            endpoint: self.endpoint.clone(),
            catalog_revision: self.revision.clone(),
            query: request.query.clone(),
            kind: request.kind.clone(),
            limit,
            offset: request.offset,
            total_matches,
            node_count: self.nodes.len(),
            model_count: self.models.len(),
            entries: page,
            next_offset,
            diagnostics: self.diagnostics(options),
        })
    }

    /// Describes one observed resource by exact node class
    /// type or model filename (a node wins a name collision).
    /// Raw input/output type strings are preserved verbatim.
    ///
    /// # Errors
    /// [`COMFY_CATALOG_STALE`] for a mismatched expected
    /// revision; [`COMFY_INVALID_CATALOG_REQUEST`] for an
    /// out-of-bound option list; [`COMFY_NODE_UNAVAILABLE`]
    /// when the id is not observed (declared-but-missing
    /// requirements name that distinction in the message).
    pub fn describe(
        &self,
        id: &str,
        options: &ComfyCatalogOptions,
    ) -> Result<ComfyCatalogDescribeReport, JobError> {
        validate_catalog_options(options)?;
        self.check_revision(options)?;
        let diagnostics = self.diagnostics(options);
        if let Some(node) = self.nodes.get(id) {
            return Ok(ComfyCatalogDescribeReport {
                schema: COMFY_CATALOG_DESCRIBE_SCHEMA.to_string(),
                endpoint: self.endpoint.clone(),
                catalog_revision: self.revision.clone(),
                id: id.to_string(),
                kind: "node".to_string(),
                display_name: node.display_name.clone(),
                description: truncate_chars(
                    node.raw
                        .get("description")
                        .and_then(Value::as_str)
                        .unwrap_or_default(),
                    512,
                ),
                category: node.category.clone(),
                python_module: node.python_module.clone(),
                output_node: node
                    .raw
                    .get("output_node")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                flags: self.node_flags(id, Some(node), options),
                inputs: describe_inputs(&node.raw),
                outputs: describe_outputs(&node.raw),
                loader_nodes: Vec::new(),
                diagnostics,
            });
        }
        if let Some(loaders) = self.models.get(id) {
            return Ok(ComfyCatalogDescribeReport {
                schema: COMFY_CATALOG_DESCRIBE_SCHEMA.to_string(),
                endpoint: self.endpoint.clone(),
                catalog_revision: self.revision.clone(),
                id: id.to_string(),
                kind: "model".to_string(),
                display_name: id.to_string(),
                description: String::new(),
                category: String::new(),
                python_module: String::new(),
                output_node: false,
                flags: self.model_flags(id, true, options),
                inputs: Vec::new(),
                outputs: Vec::new(),
                loader_nodes: loaders.clone(),
                diagnostics,
            });
        }
        let declared = builtin_workflow_node_types().contains(&id.to_string())
            || options.required_nodes.iter().any(|required| required == id)
            || options
                .required_models
                .iter()
                .any(|required| required == id);
        Err(job_err(
            COMFY_NODE_UNAVAILABLE,
            if declared {
                format!(
                    "\"{id}\" is declared but not observed in catalog revision {}; it is not installed on this server",
                    self.revision
                )
            } else {
                format!(
                    "\"{id}\" is not in catalog revision {} and was not declared",
                    self.revision
                )
            },
        ))
    }
}

fn describe_inputs(raw: &Value) -> Vec<ComfyCatalogInput> {
    let mut inputs = Vec::new();
    let Some(sections) = raw.get("input").and_then(Value::as_object) else {
        return inputs;
    };
    for section in ["required", "optional"] {
        let Some(fields) = sections.get(section).and_then(Value::as_object) else {
            continue;
        };
        for (name, spec) in fields {
            if inputs.len() >= MAX_CATALOG_DESCRIBE_INPUTS {
                return inputs;
            }
            inputs.push(describe_input(name, section, spec));
        }
    }
    inputs
}

fn bounded_values(items: &[Value]) -> (Vec<String>, usize, bool) {
    let values: Vec<String> = items
        .iter()
        .take(MAX_CATALOG_VALUES)
        .map(|item| match item.as_str() {
            Some(text) => truncate_chars(text, 255),
            None => truncate_chars(&canonical_json(item), 255),
        })
        .collect();
    (values, items.len(), items.len() > MAX_CATALOG_VALUES)
}

fn describe_input(name: &str, section: &str, spec: &Value) -> ComfyCatalogInput {
    let cells = spec.as_array();
    let head = cells.and_then(|cells| cells.first());
    let (input_type, values, values_total, values_truncated) = match head {
        Some(Value::String(text)) => {
            let options = cells
                .and_then(|cells| cells.get(1))
                .and_then(|opts| opts.get("options"))
                .and_then(Value::as_array);
            let (values, total, truncated) = match options {
                Some(items) => bounded_values(items),
                None => (Vec::new(), 0, false),
            };
            (truncate_chars(text, 255), values, total, truncated)
        }
        Some(Value::Array(items)) => {
            let (values, total, truncated) = bounded_values(items);
            ("list".to_string(), values, total, truncated)
        }
        Some(other) => (
            truncate_chars(&canonical_json(other), 255),
            Vec::new(),
            0,
            false,
        ),
        None => (
            truncate_chars(&canonical_json(spec), 255),
            Vec::new(),
            0,
            false,
        ),
    };
    ComfyCatalogInput {
        name: truncate_chars(name, 255),
        section: section.to_string(),
        input_type,
        values,
        values_total,
        values_truncated,
    }
}

fn describe_outputs(raw: &Value) -> Vec<ComfyCatalogOutput> {
    let names = raw.get("output_name").and_then(Value::as_array);
    raw_string_list(raw.get("output"), 64)
        .into_iter()
        .enumerate()
        .map(|(index, output_type)| ComfyCatalogOutput {
            name: names
                .and_then(|items| items.get(index))
                .and_then(Value::as_str)
                .map(|text| truncate_chars(text, 255)),
            output_type,
        })
        .collect()
}

/// Fetches one bounded catalog snapshot over the adopted
/// endpoint (SAI-227): `/system_stats` shape-probes ComfyUI
/// first (as the doctor does), then one `/object_info` GET
/// bounded by [`MAX_CATALOG_BYTES`] is projected pure.
///
/// # Errors
/// [`COMFY_BACKEND_UNAVAILABLE`] when nothing answers;
/// [`COMFY_CATALOG_ENDPOINT_ABSENT`] on a 404 catalog route;
/// [`COMFY_CATALOG_OVERSIZED`] over the byte/node bounds;
/// [`COMFY_INCOMPATIBLE`] for a non-Comfy or malformed answer.
pub fn fetch_catalog_snapshot(config: &ComfyConfig) -> Result<ComfyCatalogSnapshot, JobError> {
    let client = HttpClient {
        authority: config.authority.clone(),
        timeout: config.request_timeout,
    };
    probe_system_stats(&client)?;
    let response = client
        .request("GET", "/object_info", None, MAX_CATALOG_BYTES)
        .map_err(|e| {
            if e.kind == ErrKind::Oversized || e.message.contains("exceeds") {
                job_err(
                    COMFY_CATALOG_OVERSIZED,
                    format!(
                        "/object_info from {} exceeds the {MAX_CATALOG_BYTES}-byte bound: {}",
                        client.authority, e.message
                    ),
                )
            } else {
                job_err(
                    COMFY_BACKEND_UNAVAILABLE,
                    format!(
                        "no ComfyUI answered /object_info ({}): {}",
                        client.authority, e.message
                    ),
                )
            }
        })?;
    if response.status == 404 {
        return Err(job_err(
            COMFY_CATALOG_ENDPOINT_ABSENT,
            format!(
                "{} answered /object_info with 404; no node catalog endpoint is exposed",
                client.authority
            ),
        ));
    }
    if response.status != 200 {
        return Err(job_err(
            COMFY_INCOMPATIBLE,
            format!(
                "/object_info answered status {} instead of the node catalog",
                response.status
            ),
        ));
    }
    let value = parse_json_body(&response.body)
        .ok_or_else(|| job_err(COMFY_INCOMPATIBLE, "/object_info did not return JSON"))?;
    let mut snapshot = ComfyCatalogSnapshot::from_object_info(&value)?;
    snapshot.endpoint = Some(config.endpoint.clone());
    // SAI-229: keep the served input order for visual widget
    // mapping; the parsed value alone has already lost it.
    if let Ok(text) = std::str::from_utf8(&response.body)
        && let Ok(ordered) = serde_json::from_str::<OrderedInputNames>(text)
    {
        snapshot.input_order = ordered.0;
        snapshot.input_order_document_ordered = true;
    }
    Ok(snapshot)
}

/// Live bounded search over the adopted endpoint: fetch one
/// snapshot, then the same pure projection every transport
/// shares.
///
/// # Errors
/// As [`fetch_catalog_snapshot`] and [`ComfyCatalogSnapshot::search`].
pub fn search_catalog(
    config: &ComfyConfig,
    request: &ComfyCatalogSearchRequest,
    options: &ComfyCatalogOptions,
) -> Result<ComfyCatalogSearchReport, JobError> {
    fetch_catalog_snapshot(config)?.search(request, options)
}

/// Live one-resource describe over the adopted endpoint.
///
/// # Errors
/// As [`fetch_catalog_snapshot`] and [`ComfyCatalogSnapshot::describe`].
pub fn describe_catalog(
    config: &ComfyConfig,
    id: &str,
    options: &ComfyCatalogOptions,
) -> Result<ComfyCatalogDescribeReport, JobError> {
    fetch_catalog_snapshot(config)?.describe(id, options)
}
