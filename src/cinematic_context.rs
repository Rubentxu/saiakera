//! Revision-bound project context and scoped impact queries over
//! explicit references (SAI-061).
//!
//! The reference graph is derived on demand from the two declared
//! documents themselves — the typed [`Catalog`] and [`Composition`]
//! of SAI-060. There is no persistent index, service, vector
//! database or graph server: every query rebuilds the (small,
//! document-bounded) graph from the documents it is handed, and
//! charges the shared [`OperationContext`] (SAI-048) for the work.
//!
//! # Binding to a document revision
//!
//! A [`ProjectContext`] is bound to the exact revisions it was
//! built from: [`ContextBinding`] carries one SAI-047 document
//! revision per input document (Blake3 over a domain separator,
//! [`crate::planner::DOCUMENT_REVISION_VERSION`] and the canonical
//! typed-document bytes — the same recipe `Brief` and `Film` use).
//! [`verify_binding`] refuses a context whose catalog or
//! composition has moved since the binding was taken, with the
//! stable code [`STALE_CONTEXT`]; [`impact`] accepts an optional
//! binding and checks it before traversing. Formatting-only input
//! edits do not rotate a revision; any declared-content edit does.
//!
//! # Declared facts, inference and the unknown
//!
//! Every reported fact carries a [`FactKind`]:
//!
//! - `declared`: written explicitly in one of the documents (a
//!   placement's character reference, a `camera_refs` assignment,
//!   the scene name, a rig's `target_actor` field, ...).
//! - `inferred`: derived by the composition rules from declared
//!   facts (an instance's effective size is its definition's size;
//!   its effective trajectory is its action's template; impact
//!   reachability is computed from declared edges). Inference is
//!   labelled and never presented as declared.
//! - `unknown`: no source document in this pair declares it
//!   (narrative state is the standing example: these documents
//!   carry none, so it is reported `unknown`, never invented).
//!
//! Missing references are never silently dropped: they appear as
//! edges with status `missing`, in the coverage report, and as
//! issues. Ambiguities (a placement declaring both an inline
//! trajectory and an action, duplicate instance ids, an
//! environment contradicting the scene road, an unqualified
//! impact target matching several nodes) are reported or refused
//! with their stable codes, never resolved by guessing.
//!
//! # Deterministic ordering
//!
//! Instances are reported in declaration order (pre-existing
//! rehearsal instances first, then actors, props and vehicles,
//! mirroring composition). Every other collection is sorted by
//! qualified node name (`character:<id>`, `instance:<id>`, ...).
//! Impact layers are ordered by `(depth, qualified node)`. Two
//! runs over the same revisions produce byte-identical reports.
//!
//! # Bounded traversal
//!
//! [`impact`] charges one operation unit per visited node and per
//! examined edge, and honours the caller's depth and node caps
//! ([`ImpactOptions`]). Exceeding the node cap fails with
//! [`TRAVERSAL_BOUND_EXCEEDED`]; cancellation and budget
//! exhaustion propagate the established `operation_cancelled` /
//! `operation_budget_exceeded` codes unchanged. A depth cap is
//! not an error — the report records that deeper dependents are
//! unknown coverage. Nothing here hangs or panics on oversized
//! input: the documents themselves are already bounded by the
//! SAI-060 loaders.
use crate::cinematic_composition::{
    Catalog, Composition, CompositionError, MAX_PLACEMENTS, UNKNOWN_REFERENCE,
};
use crate::operation::{OperationContext, OperationError};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::error::Error;
use std::fmt;

/// Schema identifier of the reports this module emits.
pub const CONTEXT_SCHEMA: &str = "saiakera.cinematic-context.v1";
/// Stable code: the bound catalog or composition revision moved
/// since the context was taken; the context must not be used.
pub const STALE_CONTEXT: &str = "stale_context";
/// Stable code: a target or reference matches several nodes and
/// no declared fact picks one of them.
pub const AMBIGUOUS_REFERENCE: &str = "ambiguous_reference";
/// Stable code: the declared scope or traversal options are not
/// themselves valid (empty scope, unknown scope member cannot
/// happen — that is `unknown_reference` — or a zero node cap).
pub const INVALID_SCOPE: &str = "invalid_scope";
/// Stable code: traversal would visit more nodes than the
/// declared cap allows; the query fails instead of truncating.
pub const TRAVERSAL_BOUND_EXCEEDED: &str = "traversal_bound_exceeded";

/// Default maximum BFS depth of an impact query (edges from the
/// target; direct dependents are depth 1).
pub const DEFAULT_MAX_DEPTH: usize = 8;
/// Default maximum number of visited nodes of an impact query.
pub const DEFAULT_MAX_NODES: usize = 4096;

/// Rejection of a context or impact query, with stable code and
/// the same serialized shape as the other module errors:
/// `{"error": {"code", "message"}}`. Operation codes
/// (`operation_cancelled`, `operation_budget_exceeded`) propagate
/// unchanged from the shared [`OperationContext`].
#[derive(Debug, Clone)]
pub struct ContextError {
    /// Stable code (one of this module's constants, a
    /// `cinematic_composition` code, or an `operation` code).
    pub code: &'static str,
    /// Explanation for the person reading the error.
    pub message: String,
}

impl ContextError {
    fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

impl fmt::Display for ContextError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}
impl Error for ContextError {}
impl Serialize for ContextError {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        #[derive(Serialize)]
        struct Body<'a> {
            error: Detail<'a>,
        }
        #[derive(Serialize)]
        struct Detail<'a> {
            code: &'a str,
            message: &'a str,
        }
        Body {
            error: Detail {
                code: self.code,
                message: &self.message,
            },
        }
        .serialize(serializer)
    }
}

impl From<OperationError> for ContextError {
    fn from(error: OperationError) -> Self {
        Self {
            code: error.code,
            message: error.message,
        }
    }
}

impl From<CompositionError> for ContextError {
    fn from(error: CompositionError) -> Self {
        Self {
            code: error.code,
            message: error.message,
        }
    }
}

/// Whether a reported fact was declared in a document, inferred
/// from declared facts, or has no declaring source (see the
/// module docs). Serialized snake-case: the string `"unknown"` is
/// the only honest value for undeclared facts such as narrative
/// state.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum FactKind {
    /// Written explicitly in the catalog or composition.
    Declared,
    /// Derived from declared facts by the composition rules.
    Inferred,
    /// No document in this pair declares it.
    #[default]
    Unknown,
}

/// Resolution state of one declared reference.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum RefStatus {
    /// The referenced node is declared in the documents.
    Resolved,
    /// The reference names a node nothing declares. Reported,
    /// never dropped.
    Missing,
    /// Several declarations claim the reference at once.
    Ambiguous,
}

/// Kind of a graph node. The qualified node name is
/// `<prefix>:<id>` with the singular prefix of this kind.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum NodeKind {
    /// The catalog document as a container node.
    Catalog,
    /// The composition document as a container node.
    Composition,
    /// The rehearsal scene (`scene:<name>`).
    Scene,
    /// One compiled instance (`instance:<placement id>`).
    Instance,
    /// One rehearsal shot (`shot:<shot id>`).
    Shot,
    /// A character definition.
    Character,
    /// A prop definition.
    Prop,
    /// A vehicle definition.
    Vehicle,
    /// An environment definition.
    Environment,
    /// A camera rig definition.
    CameraRig,
    /// An action (trajectory template) definition.
    Action,
    /// The declared visual intent (`intent:visual`).
    VisualIntent,
}

impl NodeKind {
    /// Singular prefix of the qualified node name.
    pub fn prefix(self) -> &'static str {
        match self {
            NodeKind::Catalog => "catalog",
            NodeKind::Composition => "composition",
            NodeKind::Scene => "scene",
            NodeKind::Instance => "instance",
            NodeKind::Shot => "shot",
            NodeKind::Character => "character",
            NodeKind::Prop => "prop",
            NodeKind::Vehicle => "vehicle",
            NodeKind::Environment => "environment",
            NodeKind::CameraRig => "camera",
            NodeKind::Action => "action",
            NodeKind::VisualIntent => "intent",
        }
    }

    /// The kind a qualified node name prefix denotes, if any.
    pub fn from_prefix(prefix: &str) -> Option<Self> {
        Some(match prefix {
            "catalog" => NodeKind::Catalog,
            "composition" => NodeKind::Composition,
            "scene" => NodeKind::Scene,
            "instance" => NodeKind::Instance,
            "shot" => NodeKind::Shot,
            "character" => NodeKind::Character,
            "prop" => NodeKind::Prop,
            "vehicle" => NodeKind::Vehicle,
            "environment" => NodeKind::Environment,
            "camera" => NodeKind::CameraRig,
            "action" => NodeKind::Action,
            "intent" => NodeKind::VisualIntent,
            _ => return None,
        })
    }
}

/// Builds the qualified node name of `kind` and `id`.
pub fn qualified(kind: NodeKind, id: &str) -> String {
    format!("{}:{id}", kind.prefix())
}

/// Splits a qualified node name into `(kind, id)`.
pub fn unqualify(node: &str) -> Option<(NodeKind, &str)> {
    let (prefix, id) = node.split_once(':')?;
    Some((NodeKind::from_prefix(prefix)?, id))
}

/// The exact document revisions one context (or impact query) is
/// bound to: one SAI-047 revision per input document. A context
/// whose binding no longer verifies is stale and must not be
/// presented as current (see [`verify_binding`]).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ContextBinding {
    /// Revision of the catalog document the context was built
    /// from (`saiakera:cinematic-catalog-document:v1` domain).
    pub catalog_revision: String,
    /// Revision of the composition document the context was
    /// built from (`saiakera:cinematic-composition-document:v1`
    /// domain, rehearsal skeleton included).
    pub composition_revision: String,
}

fn document_revision(domain: &[u8], json: &[u8]) -> String {
    crate::planner::hash_document_revision(domain, json)
}

/// SAI-047 revision of the catalog document: domain separator,
/// document-revision version and canonical typed bytes, the same
/// recipe `Brief::revision` and `Film::revision` follow. Declared
/// content edits rotate it; formatting never reaches it.
pub fn catalog_revision(catalog: &Catalog) -> String {
    let bytes = serde_json::to_vec(catalog).expect("catalog serializes");
    document_revision(b"saiakera:cinematic-catalog-document:v1", &bytes)
}

/// SAI-047 revision of the composition document, the whole typed
/// document (rehearsal skeleton included), same recipe.
pub fn composition_revision(composition: &Composition) -> String {
    let bytes = serde_json::to_vec(composition).expect("composition serializes");
    document_revision(b"saiakera:cinematic-composition-document:v1", &bytes)
}

/// The binding of the current revisions of both documents.
pub fn binding(catalog: &Catalog, composition: &Composition) -> ContextBinding {
    ContextBinding {
        catalog_revision: catalog_revision(catalog),
        composition_revision: composition_revision(composition),
    }
}

/// Refuses a stale binding: fails with [`STALE_CONTEXT`] naming
/// the document that moved when either current revision differs
/// from `bound`. This is the staleness contract every consumer
/// of a built context must honour before trusting it.
pub fn verify_binding(
    bound: &ContextBinding,
    catalog: &Catalog,
    composition: &Composition,
) -> Result<(), ContextError> {
    let current = binding(catalog, composition);
    if current.catalog_revision != bound.catalog_revision {
        return Err(ContextError::new(
            STALE_CONTEXT,
            format!(
                "catalog revision moved: context is bound to {} but the catalog is now {}",
                bound.catalog_revision, current.catalog_revision
            ),
        ));
    }
    if current.composition_revision != bound.composition_revision {
        return Err(ContextError::new(
            STALE_CONTEXT,
            format!(
                "composition revision moved: context is bound to {} but the composition is now {}",
                bound.composition_revision, current.composition_revision
            ),
        ));
    }
    Ok(())
}

/// One declared reference from a node to a node, with its
/// resolution status. Edges are the graph [`impact`] traverses;
/// `missing` edges are kept so an unresolved reference still
/// reaches the instances that declare it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ReferenceEdge {
    /// Qualified source node.
    pub from: String,
    /// Qualified target node (possibly missing).
    pub to: String,
    /// What the source declares (`character`, `action`,
    /// `camera_rig`, `environment`, `focus`, `subject`,
    /// `target_actor`, `contains_instance`, `contains_shot`,
    /// `catalog_entry`).
    pub edge: String,
    /// Declared facts are written in a document; this module
    /// only ever declares edges it found written there.
    pub fact: FactKind,
    /// Whether the target node is declared.
    pub status: RefStatus,
}

/// One reference as reported inside an instance, shot or scene
/// entry: its target, kind and resolution, never dropped when
/// missing.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ResolvedRef {
    /// Target node kind.
    pub kind: NodeKind,
    /// Target identifier within its kind.
    pub id: String,
    /// Qualified target node name.
    pub node: String,
    /// Declared when the reference itself is written in a
    /// document (the usual case here).
    pub fact: FactKind,
    /// Whether the target is declared.
    pub status: RefStatus,
}

fn make_ref(kind: NodeKind, id: &str, resolved: bool) -> ResolvedRef {
    ResolvedRef {
        kind,
        id: id.to_owned(),
        node: qualified(kind, id),
        fact: FactKind::Declared,
        status: if resolved {
            RefStatus::Resolved
        } else {
            RefStatus::Missing
        },
    }
}

/// Where a placement's movement comes from, as declared.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum MovementSource {
    /// An inline trajectory is declared on the placement.
    InlineTrajectory,
    /// An action reference is declared on the placement; the
    /// effective trajectory is that action's template (inferred).
    ActionReference,
    /// The placement declares neither: it stays where placed.
    NoneDeclared,
    /// Both an inline trajectory and an action are declared:
    /// ambiguous, reported as an issue, never guessed.
    AmbiguousBoth,
}

/// One scene instance as the context sees it: its identity, the
/// catalog resource it instantiates, and the provenance of each
/// fact. Pre-existing rehearsal instances (present in the
/// skeleton before any placement) carry `placement_kind`
/// `"preexisting"`: their presence is declared, their origin is
/// `unknown` — no placement in this composition declares them.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct InstanceContext {
    /// Instance identifier (the placement id, or the skeleton id).
    pub id: String,
    /// Qualified node name (`instance:<id>`).
    pub node: String,
    /// `actor`, `prop`, `vehicle` or `preexisting`.
    pub placement_kind: String,
    /// Presence of this instance in the documents.
    pub fact: FactKind,
    /// The catalog definition this instance instantiates, when
    /// the placement declares one; `missing` when undeclared.
    pub reference: Option<ResolvedRef>,
    /// The declared action reference, when present.
    pub action: Option<ResolvedRef>,
    /// Declared movement source of the placement.
    pub movement_source: MovementSource,
    /// Size the compiled instance inherits from its definition:
    /// inferred by the composition rules when the definition
    /// resolves, absent (unknown) otherwise.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effective_size: Option<[f64; 3]>,
    /// Provenance of `effective_size`.
    pub effective_size_fact: FactKind,
    /// Declared static position, when the placement declares one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub position: Option<[f64; 3]>,
}

/// One rehearsal shot and the camera rig it is assigned, when
/// the composition declares a `camera_refs` assignment for it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ShotContext {
    /// Shot identifier.
    pub id: String,
    /// Qualified node name (`shot:<id>`).
    pub node: String,
    /// Declared rig assignment, when present; `missing` when the
    /// rig is not in the catalog.
    pub rig: Option<ResolvedRef>,
    /// Whether the rehearsal itself declares this shot (in its
    /// `cameras` or `film.shots` lists).
    pub declared_in_rehearsal: bool,
}

/// The rehearsal scene as the context sees it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SceneContext {
    /// Qualified node name (`scene:<name>`, or `scene:unknown`
    /// when the skeleton declares no name).
    pub node: String,
    /// Scene name declared by the rehearsal skeleton.
    pub name: Option<String>,
    /// Provenance of the scene identity.
    pub fact: FactKind,
    /// The skeleton's declared subject instance, when present.
    pub subject: Option<ResolvedRef>,
    /// Instance ids already present in the skeleton, in declared
    /// order.
    pub preexisting_instances: Vec<String>,
}

/// The declared visual intent, when the composition carries one.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct VisualIntentContext {
    /// Qualified node name (`intent:visual`).
    pub node: String,
    /// The author's declared description.
    pub description: String,
    /// Provenance of the description (declared).
    pub fact: FactKind,
    /// Declared focus instance, when present; `missing` when no
    /// instance carries that id.
    pub focus: Option<ResolvedRef>,
}

/// One reported problem: a missing or ambiguous reference, a
/// duplicate identity, a contradiction. Issues are data in the
/// report, not failures of the query, unless the query itself
/// must refuse (stale binding, ambiguous target, bounds).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ContextIssue {
    /// Stable code (`unknown_reference`, `duplicate_id`,
    /// `ambiguous_override`, ... from `cinematic_composition`).
    pub code: String,
    /// Explanation naming the node and reference involved.
    pub message: String,
    /// Qualified node the issue is about, when there is one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub node: Option<String>,
    /// Provenance of the facts behind the issue.
    pub fact: FactKind,
}

/// Exact coverage of one context build: what was declared, what
/// resolved, what is missing, and what remains unknown. Counts
/// here are exact for the two documents handed in — the graph is
/// derived from them completely, so "unknown coverage" names
/// facts no document in the pair can supply, not sampling.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Coverage {
    /// Declared catalog entries per kind prefix (`character`,
    /// `prop`, ...), sorted by prefix.
    pub catalog_entries_by_kind: BTreeMap<String, usize>,
    /// Total declared catalog entries across kinds.
    pub catalog_entries_total: usize,
    /// Qualified catalog nodes at least one declared reference
    /// resolves to, sorted.
    pub referenced_catalog_entries: Vec<String>,
    /// Qualified catalog nodes nothing references, sorted.
    pub unreferenced_catalog_entries: Vec<String>,
    /// Total declared reference edges enumerated.
    pub references_total: usize,
    /// Edges whose target node is declared.
    pub references_resolved: usize,
    /// Qualified target nodes that are referenced but declared
    /// nowhere, sorted, each once.
    pub missing_references: Vec<String>,
    /// Declared placements (actors + props + vehicles).
    pub placements_total: usize,
    /// Instance entries reported (pre-existing + placements).
    pub instances_total: usize,
    /// Things this document pair cannot determine, each a
    /// deterministic sentence. Always includes narrative state.
    pub unknown_coverage: Vec<String>,
}

/// The revision-bound context of one catalog + composition pair:
/// scene, instances with their referenced resources and
/// provenance, shots, environment, visual intent, the full
/// declared reference graph, its issues and its exact coverage.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ProjectContext {
    /// Report schema identifier ([`CONTEXT_SCHEMA`]).
    pub schema: String,
    /// Revisions this context is bound to; verify with
    /// [`verify_binding`] before trusting it after any edit.
    pub binding: ContextBinding,
    /// The rehearsal scene.
    pub scene: SceneContext,
    /// Instances in declaration order (pre-existing first, then
    /// actors, props, vehicles — mirroring composition).
    pub instances: Vec<InstanceContext>,
    /// Shots: rehearsal-declared shots and `camera_refs` keys,
    /// sorted by qualified node.
    pub shots: Vec<ShotContext>,
    /// Declared environment reference, when present.
    pub environment: Option<ResolvedRef>,
    /// Declared visual intent, when present.
    pub visual_intent: Option<VisualIntentContext>,
    /// Every declared reference edge, sorted by
    /// `(from, edge, to)`.
    pub edges: Vec<ReferenceEdge>,
    /// Missing references, duplicates and contradictions found,
    /// sorted by `(code, node, message)`.
    pub issues: Vec<ContextIssue>,
    /// Exact coverage of this build.
    pub coverage: Coverage,
    /// Narrative state: not declared by catalog or composition
    /// documents, therefore `unknown` — reported, never inferred
    /// from geometry or intent text.
    pub narrative_state: FactKind,
}

impl ProjectContext {
    /// Every node name in the derived graph: declared nodes plus
    /// missing reference targets (kept so impact can still find
    /// the instances declaring them). Sorted.
    pub fn graph_nodes(&self) -> BTreeSet<String> {
        let mut nodes: BTreeSet<String> = BTreeSet::new();
        nodes.insert(qualified(NodeKind::Catalog, "project"));
        nodes.insert(qualified(NodeKind::Composition, "project"));
        nodes.insert(self.scene.node.clone());
        for instance in &self.instances {
            nodes.insert(instance.node.clone());
        }
        for shot in &self.shots {
            nodes.insert(shot.node.clone());
        }
        for qualified_node in self
            .coverage
            .referenced_catalog_entries
            .iter()
            .chain(self.coverage.unreferenced_catalog_entries.iter())
        {
            nodes.insert(qualified_node.clone());
        }
        if self.visual_intent.is_some() {
            nodes.insert(qualified(NodeKind::VisualIntent, "visual"));
        }
        for edge in &self.edges {
            nodes.insert(edge.from.clone());
            nodes.insert(edge.to.clone());
        }
        nodes
    }

    /// Reverse adjacency: node -> sorted set of nodes that
    /// declare a reference to it (its dependents). Impact
    /// traverses this map from the target outward.
    pub fn dependents(&self) -> BTreeMap<String, BTreeSet<String>> {
        let mut map: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        for edge in &self.edges {
            map.entry(edge.to.clone())
                .or_default()
                .insert(edge.from.clone());
        }
        map
    }
}

fn rehearsal_ids(value: Option<&serde_json::Value>) -> Vec<String> {
    let mut ids = Vec::new();
    if let Some(items) = value.and_then(serde_json::Value::as_array) {
        for item in items {
            if let Some(id) = item.get("id").and_then(serde_json::Value::as_str) {
                ids.push(id.to_owned());
            }
        }
    }
    ids
}

fn push_edge(
    edges: &mut Vec<ReferenceEdge>,
    from: String,
    to: String,
    edge: &str,
    status: RefStatus,
) {
    edges.push(ReferenceEdge {
        from,
        to,
        edge: edge.to_owned(),
        fact: FactKind::Declared,
        status,
    });
}

fn push_missing_issue(
    issues: &mut Vec<ContextIssue>,
    kind: &str,
    id: &str,
    referencing_node: &str,
) {
    issues.push(ContextIssue {
        code: UNKNOWN_REFERENCE.to_owned(),
        message: format!("unknown {kind}: {id} referenced by {referencing_node}"),
        node: Some(referencing_node.to_owned()),
        fact: FactKind::Declared,
    });
}

fn status_of(resolved: bool) -> RefStatus {
    if resolved {
        RefStatus::Resolved
    } else {
        RefStatus::Missing
    }
}

/// Builds the revision-bound context of `catalog` + `composition`
/// on demand, charging `ctx` for the catalog entries, placements
/// and camera assignments examined and consulting cancellation at
/// each placement. The catalog is validated (SAI-060 loaders
/// already did; in-memory callers get the same guarantee);
/// composition references are *reported*, not refused: unknown
/// references, duplicates and ambiguities come back as issues
/// and `missing` edges so coverage stays exact. Only an invalid
/// catalog, an over-cap placement count, cancellation or budget
/// exhaustion fails the build.
pub fn build_context(
    catalog: &Catalog,
    composition: &Composition,
    ctx: &OperationContext,
) -> Result<ProjectContext, ContextError> {
    use crate::cinematic_composition::{AMBIGUOUS_OVERRIDE, DUPLICATE_ID, INVALID_COMPOSITION};
    ctx.check()?;
    catalog.validate()?;
    let placements_total =
        composition.actors.len() + composition.props.len() + composition.vehicles.len();
    if placements_total > MAX_PLACEMENTS {
        return Err(ContextError::new(
            INVALID_COMPOSITION,
            format!(
                "the composition declares {placements_total} placements; the maximum is {MAX_PLACEMENTS}"
            ),
        ));
    }
    ctx.charge(
        catalog.entry_count() as u64
            + placements_total as u64
            + composition.camera_refs.len() as u64,
    )?;

    let rehearsal = &composition.rehearsal;
    let scene_name = rehearsal
        .pointer("/scene/name")
        .and_then(serde_json::Value::as_str)
        .map(str::to_owned);
    let (scene_node, scene_fact) = match &scene_name {
        Some(name) => (qualified(NodeKind::Scene, name), FactKind::Declared),
        None => (qualified(NodeKind::Scene, "unknown"), FactKind::Unknown),
    };
    let preexisting: Vec<String> = rehearsal_ids(rehearsal.pointer("/scene/instances"));
    let declared_shot_ids: BTreeSet<String> = rehearsal_ids(rehearsal.pointer("/cameras"))
        .into_iter()
        .chain(rehearsal_ids(rehearsal.pointer("/film/shots")))
        .collect();

    let mut edges: Vec<ReferenceEdge> = Vec::new();
    let mut issues: Vec<ContextIssue> = Vec::new();
    let mut instances: Vec<InstanceContext> = Vec::new();
    let mut seen_instances: BTreeSet<String> = BTreeSet::new();

    for id in &preexisting {
        let node = qualified(NodeKind::Instance, id);
        if !seen_instances.insert(id.clone()) {
            issues.push(ContextIssue {
                code: DUPLICATE_ID.to_owned(),
                message: format!("duplicate instance: {id} in the rehearsal skeleton"),
                node: Some(node.clone()),
                fact: FactKind::Declared,
            });
        }
        instances.push(InstanceContext {
            id: id.clone(),
            node: node.clone(),
            placement_kind: "preexisting".to_owned(),
            fact: FactKind::Declared,
            reference: None,
            action: None,
            movement_source: MovementSource::NoneDeclared,
            effective_size: None,
            effective_size_fact: FactKind::Unknown,
            position: None,
        });
        push_edge(
            &mut edges,
            scene_node.clone(),
            node,
            "contains_instance",
            RefStatus::Resolved,
        );
    }

    struct PlacementFacts {
        placement_kind: &'static str,
        id: String,
        ref_kind: NodeKind,
        ref_edge: &'static str,
        ref_id: String,
        size: Option<[f64; 3]>,
        inline: bool,
        action: Option<String>,
        position: [f64; 3],
    }
    let mut gathered: Vec<PlacementFacts> = Vec::new();
    for placement in &composition.actors {
        gathered.push(PlacementFacts {
            placement_kind: "actor",
            id: placement.id.as_str().to_owned(),
            ref_kind: NodeKind::Character,
            ref_edge: "character",
            ref_id: placement.character.as_str().to_owned(),
            size: catalog
                .characters
                .get(placement.character.as_str())
                .map(|def| def.size),
            inline: placement.trajectory.is_some(),
            action: placement.action.as_ref().map(|a| a.as_str().to_owned()),
            position: placement.position,
        });
    }
    for placement in &composition.props {
        gathered.push(PlacementFacts {
            placement_kind: "prop",
            id: placement.id.as_str().to_owned(),
            ref_kind: NodeKind::Prop,
            ref_edge: "prop",
            ref_id: placement.prop.as_str().to_owned(),
            size: catalog
                .props
                .get(placement.prop.as_str())
                .map(|def| def.size),
            inline: placement.trajectory.is_some(),
            action: placement.action.as_ref().map(|a| a.as_str().to_owned()),
            position: placement.position,
        });
    }
    for placement in &composition.vehicles {
        gathered.push(PlacementFacts {
            placement_kind: "vehicle",
            id: placement.id.as_str().to_owned(),
            ref_kind: NodeKind::Vehicle,
            ref_edge: "vehicle",
            ref_id: placement.vehicle.as_str().to_owned(),
            size: catalog
                .vehicles
                .get(placement.vehicle.as_str())
                .map(|def| def.size),
            inline: placement.trajectory.is_some(),
            action: placement.action.as_ref().map(|a| a.as_str().to_owned()),
            position: placement.position,
        });
    }

    for placement in gathered {
        ctx.check()?;
        let node = qualified(NodeKind::Instance, &placement.id);
        if !seen_instances.insert(placement.id.clone()) {
            issues.push(ContextIssue {
                code: DUPLICATE_ID.to_owned(),
                message: format!(
                    "duplicate instance: {} declared by a {} placement",
                    placement.id, placement.placement_kind
                ),
                node: Some(node.clone()),
                fact: FactKind::Declared,
            });
        }
        let resolved = placement.size.is_some();
        let reference = make_ref(placement.ref_kind, &placement.ref_id, resolved);
        if !resolved {
            push_missing_issue(
                &mut issues,
                placement.ref_kind.prefix(),
                &placement.ref_id,
                &node,
            );
        }
        push_edge(
            &mut edges,
            node.clone(),
            reference.node.clone(),
            placement.ref_edge,
            reference.status,
        );
        let action_ref = placement.action.as_ref().map(|action_id| {
            let action_resolved = catalog.actions.contains_key(action_id);
            if !action_resolved {
                push_missing_issue(&mut issues, "action", action_id, &node);
            }
            let reference = make_ref(NodeKind::Action, action_id, action_resolved);
            push_edge(
                &mut edges,
                node.clone(),
                reference.node.clone(),
                "action",
                reference.status,
            );
            reference
        });
        let movement_source = match (placement.inline, placement.action.is_some()) {
            (true, true) => {
                issues.push(ContextIssue {
                    code: AMBIGUOUS_OVERRIDE.to_owned(),
                    message: format!(
                        "placement {} declares both an inline trajectory and an action",
                        placement.id
                    ),
                    node: Some(node.clone()),
                    fact: FactKind::Declared,
                });
                MovementSource::AmbiguousBoth
            }
            (true, false) => MovementSource::InlineTrajectory,
            (false, true) => MovementSource::ActionReference,
            (false, false) => MovementSource::NoneDeclared,
        };
        instances.push(InstanceContext {
            id: placement.id.clone(),
            node: node.clone(),
            placement_kind: placement.placement_kind.to_owned(),
            fact: FactKind::Declared,
            reference: Some(reference),
            action: action_ref,
            movement_source,
            effective_size: placement.size,
            effective_size_fact: if placement.size.is_some() {
                FactKind::Inferred
            } else {
                FactKind::Unknown
            },
            position: Some(placement.position),
        });
        push_edge(
            &mut edges,
            scene_node.clone(),
            node,
            "contains_instance",
            RefStatus::Resolved,
        );
    }

    let subject = rehearsal
        .pointer("/scene/subject")
        .and_then(serde_json::Value::as_str)
        .map(|id| {
            let resolved = seen_instances.contains(id);
            if !resolved {
                push_missing_issue(&mut issues, "subject instance", id, &scene_node);
            }
            let reference = make_ref(NodeKind::Instance, id, resolved);
            push_edge(
                &mut edges,
                scene_node.clone(),
                reference.node.clone(),
                "subject",
                reference.status,
            );
            reference
        });
    let scene = SceneContext {
        node: scene_node.clone(),
        name: scene_name,
        fact: scene_fact,
        subject,
        preexisting_instances: preexisting,
    };

    let environment = composition.environment.as_ref().map(|reference_id| {
        let id = reference_id.as_str();
        let resolved = catalog.environments.contains_key(id);
        if !resolved {
            push_missing_issue(
                &mut issues,
                "environment",
                id,
                &qualified(NodeKind::Composition, "project"),
            );
        }
        let reference = make_ref(NodeKind::Environment, id, resolved);
        push_edge(
            &mut edges,
            qualified(NodeKind::Composition, "project"),
            reference.node.clone(),
            "environment",
            reference.status,
        );
        if resolved
            && let Ok(road) = serde_json::from_value::<crate::modules::Road>(
                rehearsal
                    .pointer("/scene/road")
                    .cloned()
                    .unwrap_or(serde_json::Value::Null),
            )
            && let Some(def) = catalog.environments.get(id)
            && (road.x_limits != def.road.x_limits || road.z_limits != def.road.z_limits)
        {
            issues.push(ContextIssue {
                code: AMBIGUOUS_OVERRIDE.to_owned(),
                message: format!("environment {id} conflicts with the scene road"),
                node: Some(reference.node.clone()),
                fact: FactKind::Declared,
            });
        }
        reference
    });

    let visual_intent = composition.visual_intent.as_ref().map(|intent| {
        let intent_node = qualified(NodeKind::VisualIntent, "visual");
        let focus = intent.focus.as_ref().map(|focus_id| {
            let id = focus_id.as_str();
            let resolved = seen_instances.contains(id);
            if !resolved {
                push_missing_issue(&mut issues, "visual intent focus", id, &intent_node);
            }
            let reference = make_ref(NodeKind::Instance, id, resolved);
            push_edge(
                &mut edges,
                intent_node.clone(),
                reference.node.clone(),
                "focus",
                reference.status,
            );
            reference
        });
        VisualIntentContext {
            node: intent_node,
            description: intent.description.clone(),
            fact: FactKind::Declared,
            focus,
        }
    });

    let mut shot_ids: BTreeSet<String> = declared_shot_ids.clone();
    shot_ids.extend(composition.camera_refs.keys().cloned());
    let mut shots: Vec<ShotContext> = Vec::new();
    for shot_id in &shot_ids {
        let node = qualified(NodeKind::Shot, shot_id);
        let declared_in_rehearsal = declared_shot_ids.contains(shot_id);
        let rig = composition.camera_refs.get(shot_id).map(|rig_id| {
            let id = rig_id.as_str();
            let resolved = catalog.cameras.contains_key(id);
            if !resolved {
                push_missing_issue(&mut issues, "camera", id, &node);
            }
            let reference = make_ref(NodeKind::CameraRig, id, resolved);
            push_edge(
                &mut edges,
                node.clone(),
                reference.node.clone(),
                "camera_rig",
                reference.status,
            );
            reference
        });
        if rig.is_some() && !declared_in_rehearsal {
            issues.push(ContextIssue {
                code: UNKNOWN_REFERENCE.to_owned(),
                message: format!("unknown camera shot: {shot_id}"),
                node: Some(node.clone()),
                fact: FactKind::Declared,
            });
        }
        if declared_in_rehearsal {
            push_edge(
                &mut edges,
                scene_node.clone(),
                node.clone(),
                "contains_shot",
                RefStatus::Resolved,
            );
        }
        shots.push(ShotContext {
            id: shot_id.clone(),
            node,
            rig,
            declared_in_rehearsal,
        });
    }

    for (rig_id, rig) in &catalog.cameras {
        if let Some(target) = &rig.0.target_actor {
            let rig_node = qualified(NodeKind::CameraRig, rig_id);
            let resolved = seen_instances.contains(target);
            if !resolved {
                push_missing_issue(&mut issues, "target actor", target, &rig_node);
            }
            push_edge(
                &mut edges,
                rig_node,
                qualified(NodeKind::Instance, target),
                "target_actor",
                status_of(resolved),
            );
        }
    }

    edges.sort_by(|a, b| (&a.from, &a.edge, &a.to).cmp(&(&b.from, &b.edge, &b.to)));
    edges.dedup();
    issues.sort_by(|a, b| (&a.code, &a.node, &a.message).cmp(&(&b.code, &b.node, &b.message)));
    issues.dedup();

    let mut catalog_entries_by_kind: BTreeMap<String, usize> = BTreeMap::new();
    let mut declared_entries: BTreeSet<String> = BTreeSet::new();
    let mut declare = |kind: NodeKind, ids: &BTreeSet<String>| {
        catalog_entries_by_kind.insert(kind.prefix().to_owned(), ids.len());
        for id in ids {
            declared_entries.insert(qualified(kind, id));
        }
    };
    let character_ids: BTreeSet<String> = catalog.characters.keys().cloned().collect();
    let prop_ids: BTreeSet<String> = catalog.props.keys().cloned().collect();
    let vehicle_ids: BTreeSet<String> = catalog.vehicles.keys().cloned().collect();
    let environment_ids: BTreeSet<String> = catalog.environments.keys().cloned().collect();
    let camera_ids: BTreeSet<String> = catalog.cameras.keys().cloned().collect();
    let action_ids: BTreeSet<String> = catalog.actions.keys().cloned().collect();
    declare(NodeKind::Character, &character_ids);
    declare(NodeKind::Prop, &prop_ids);
    declare(NodeKind::Vehicle, &vehicle_ids);
    declare(NodeKind::Environment, &environment_ids);
    declare(NodeKind::CameraRig, &camera_ids);
    declare(NodeKind::Action, &action_ids);

    let referenced: BTreeSet<String> = edges
        .iter()
        .filter(|edge| edge.status == RefStatus::Resolved)
        .map(|edge| edge.to.clone())
        .filter(|node| declared_entries.contains(node))
        .collect();
    let unreferenced: Vec<String> = declared_entries.difference(&referenced).cloned().collect();
    let missing: BTreeSet<String> = edges
        .iter()
        .filter(|edge| edge.status == RefStatus::Missing)
        .map(|edge| edge.to.clone())
        .collect();
    let mut unknown_coverage =
        vec!["narrative_state: not declared in catalog or composition documents".to_owned()];
    if !missing.is_empty() {
        unknown_coverage.push(format!(
            "{} unresolved reference(s) have no declaring document; their meaning is unknown",
            missing.len()
        ));
    }
    let coverage = Coverage {
        catalog_entries_by_kind,
        catalog_entries_total: declared_entries.len(),
        referenced_catalog_entries: referenced.iter().cloned().collect(),
        unreferenced_catalog_entries: unreferenced,
        references_total: edges.len(),
        references_resolved: edges
            .iter()
            .filter(|edge| edge.status == RefStatus::Resolved)
            .count(),
        missing_references: missing.into_iter().collect(),
        placements_total,
        instances_total: instances.len(),
        unknown_coverage,
    };

    Ok(ProjectContext {
        schema: CONTEXT_SCHEMA.to_owned(),
        binding: binding(catalog, composition),
        scene,
        instances,
        shots,
        environment,
        visual_intent,
        edges,
        issues,
        coverage,
        narrative_state: FactKind::Unknown,
    })
}

/// Declared scope of an impact query: the part of the graph the
/// caller asserts the answer must cover. Anything outside it is
/// reported as outside-scope coverage, never silently treated
/// as unaffected.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ImpactScope {
    /// The whole declared graph of the document pair.
    Project,
    /// Only these instance ids (their dependents through other
    /// node kinds still traverse); other instances are outside.
    Instances(BTreeSet<String>),
    /// Only these shot ids; other shots are outside.
    Shots(BTreeSet<String>),
}

impl ImpactScope {
    /// Deterministic one-line description of the scope.
    pub fn description(&self) -> String {
        match self {
            ImpactScope::Project => "project".to_owned(),
            ImpactScope::Instances(ids) => {
                format!(
                    "instances:{}",
                    ids.iter().cloned().collect::<Vec<_>>().join(",")
                )
            }
            ImpactScope::Shots(ids) => {
                format!(
                    "shots:{}",
                    ids.iter().cloned().collect::<Vec<_>>().join(",")
                )
            }
        }
    }
}

/// Traversal bounds of an impact query. `max_depth` counts edges
/// from the target (direct dependents are depth 1); `max_nodes`
/// counts visited nodes including the target.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ImpactOptions {
    /// Maximum BFS depth explored.
    pub max_depth: usize,
    /// Maximum number of visited nodes; exceeding it fails with
    /// [`TRAVERSAL_BOUND_EXCEEDED`].
    pub max_nodes: usize,
}

impl Default for ImpactOptions {
    fn default() -> Self {
        Self {
            max_depth: DEFAULT_MAX_DEPTH,
            max_nodes: DEFAULT_MAX_NODES,
        }
    }
}

/// One node reached by an impact traversal. Reachability is
/// inferred from declared edges, so `fact` is always
/// [`FactKind::Inferred`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AffectedNode {
    /// Qualified node name.
    pub node: String,
    /// Node kind parsed from the qualified name.
    pub kind: NodeKind,
    /// Edges from the target (1 = direct dependent).
    pub depth: usize,
    /// Whether this is a direct dependent of the target.
    pub direct: bool,
    /// Provenance of the reachability claim: inferred.
    pub fact: FactKind,
}

/// Coverage statement of one impact report: what the declared
/// scope covered, what lies outside it, and what stays unknown.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ImpactCoverage {
    /// Deterministic scope description.
    pub scope: String,
    /// Whether the traversal covered every in-scope dependent
    /// up to the declared depth cap.
    pub complete_within_scope: bool,
    /// Qualified instance/shot nodes outside the declared scope,
    /// sorted; empty for a project scope.
    pub outside_scope: Vec<String>,
    /// Whether the depth cap cut the traversal short.
    pub depth_truncated: bool,
    /// Declared depth cap used.
    pub max_depth: usize,
    /// Declared node cap used.
    pub max_nodes: usize,
    /// Nodes visited, target included.
    pub nodes_visited: usize,
    /// Unknown coverage carried from the context plus scope and
    /// depth-cap notes, deterministic.
    pub unknown_coverage: Vec<String>,
}

/// Result of a scoped impact query over a built context.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ImpactReport {
    /// Report schema identifier ([`CONTEXT_SCHEMA`]).
    pub schema: String,
    /// Revisions the queried context is bound to.
    pub binding: ContextBinding,
    /// Qualified target node (`<kind>:<id>`).
    pub target: String,
    /// Declared scope the query ran within.
    pub scope: ImpactScope,
    /// Direct dependents (depth 1), sorted by node.
    pub direct: Vec<AffectedNode>,
    /// Transitive dependents (depth >= 2), sorted by node.
    pub transitive: Vec<AffectedNode>,
    /// Every affected node, ordered by `(depth, node)`.
    pub affected: Vec<AffectedNode>,
    /// Scene names reached (the scene contains its instances
    /// and shots, so any affected instance or shot reaches it).
    pub affected_scenes: Vec<String>,
    /// Qualified affected instance nodes, sorted.
    pub affected_instances: Vec<String>,
    /// Qualified affected shot nodes, sorted.
    pub affected_shots: Vec<String>,
    /// Coverage of this query.
    pub coverage: ImpactCoverage,
    /// Context issues touching visited nodes.
    pub issues: Vec<ContextIssue>,
}

/// Resolves a query target to a qualified node name. Accepts a
/// qualified `kind:id` (its kind prefix must be known) or a bare
/// id, which resolves only when exactly one graph node carries
/// it — several matches fail with [`AMBIGUOUS_REFERENCE`] listing
/// the candidates, none with `unknown_reference`.
pub fn resolve_target(context: &ProjectContext, target: &str) -> Result<String, ContextError> {
    let nodes = context.graph_nodes();
    if target.contains(':') {
        if unqualify(target).is_none() {
            return Err(ContextError::new(
                INVALID_SCOPE,
                format!("unknown node kind in target: {target}"),
            ));
        }
        if nodes.contains(target) {
            return Ok(target.to_owned());
        }
        return Err(ContextError::new(
            UNKNOWN_REFERENCE,
            format!("unknown node: {target}"),
        ));
    }
    let candidates: Vec<String> = nodes
        .iter()
        .filter(|node| unqualify(node).is_some_and(|(_, id)| id == target))
        .cloned()
        .collect();
    match candidates.len() {
        1 => Ok(candidates.into_iter().next().unwrap()),
        0 => Err(ContextError::new(
            UNKNOWN_REFERENCE,
            format!("unknown node: {target}"),
        )),
        _ => Err(ContextError::new(
            AMBIGUOUS_REFERENCE,
            format!(
                "ambiguous target {target}: matches {}",
                candidates.join(", ")
            ),
        )),
    }
}

fn scope_allows(scope: &ImpactScope, node: &str) -> bool {
    let Some((kind, id)) = unqualify(node) else {
        return false;
    };
    match scope {
        ImpactScope::Project => true,
        ImpactScope::Instances(ids) => kind != NodeKind::Instance || ids.contains(id),
        ImpactScope::Shots(ids) => kind != NodeKind::Shot || ids.contains(id),
    }
}

fn is_container(node: &str) -> bool {
    matches!(
        unqualify(node).map(|(kind, _)| kind),
        Some(NodeKind::Catalog | NodeKind::Composition)
    )
}

/// Answers, within the declared `scope`, which nodes depend —
/// directly or transitively — on `target`, by BFS over the
/// reverse declared graph of `context`. Charges `ctx` one unit
/// per visited node and per examined edge and consults
/// cancellation at every node, so a cancelled or over-budget
/// query fails with the established operation codes and returns
/// nothing. Exceeding `options.max_nodes` fails with
/// [`TRAVERSAL_BOUND_EXCEEDED`]; stopping at `options.max_depth`
/// is reported as depth-truncated unknown coverage instead.
/// Container nodes (`catalog:project`, `composition:project`)
/// are graph roots, never reported as affected.
pub fn impact(
    context: &ProjectContext,
    target: &str,
    scope: &ImpactScope,
    options: &ImpactOptions,
    ctx: &OperationContext,
) -> Result<ImpactReport, ContextError> {
    ctx.check()?;
    if options.max_nodes == 0 {
        return Err(ContextError::new(
            INVALID_SCOPE,
            "max_nodes must be at least 1",
        ));
    }
    let mut outside_scope: Vec<String> = Vec::new();
    match scope {
        ImpactScope::Project => {}
        ImpactScope::Instances(ids) => {
            if ids.is_empty() {
                return Err(ContextError::new(
                    INVALID_SCOPE,
                    "instance scope must declare at least one instance id",
                ));
            }
            let known: BTreeSet<&str> = context.instances.iter().map(|i| i.id.as_str()).collect();
            for id in ids {
                if !known.contains(id.as_str()) {
                    return Err(ContextError::new(
                        UNKNOWN_REFERENCE,
                        format!("unknown instance in scope: {id}"),
                    ));
                }
            }
            let mut outside: BTreeSet<String> = BTreeSet::new();
            for instance in &context.instances {
                if !ids.contains(&instance.id) {
                    outside.insert(instance.node.clone());
                }
            }
            outside_scope = outside.into_iter().collect();
        }
        ImpactScope::Shots(ids) => {
            if ids.is_empty() {
                return Err(ContextError::new(
                    INVALID_SCOPE,
                    "shot scope must declare at least one shot id",
                ));
            }
            let known: BTreeSet<&str> = context.shots.iter().map(|s| s.id.as_str()).collect();
            for id in ids {
                if !known.contains(id.as_str()) {
                    return Err(ContextError::new(
                        UNKNOWN_REFERENCE,
                        format!("unknown shot in scope: {id}"),
                    ));
                }
            }
            let mut outside: BTreeSet<String> = BTreeSet::new();
            for shot in &context.shots {
                if !ids.contains(&shot.id) {
                    outside.insert(shot.node.clone());
                }
            }
            outside_scope = outside.into_iter().collect();
        }
    }

    let target_node = resolve_target(context, target)?;
    if !scope_allows(scope, &target_node) {
        return Err(ContextError::new(
            INVALID_SCOPE,
            format!("target {target_node} is outside the declared scope"),
        ));
    }

    let dependents = context.dependents();
    let mut depths: BTreeMap<String, usize> = BTreeMap::new();
    depths.insert(target_node.clone(), 0);
    let mut queue: VecDeque<String> = VecDeque::new();
    queue.push_back(target_node.clone());
    let mut depth_truncated = false;
    while let Some(node) = queue.pop_front() {
        ctx.charge(1)?;
        let depth = depths[&node];
        let Some(next) = dependents.get(&node) else {
            continue;
        };
        if depth >= options.max_depth {
            if next.iter().any(|dep| {
                !is_container(dep) && scope_allows(scope, dep) && !depths.contains_key(dep)
            }) {
                depth_truncated = true;
            }
            continue;
        }
        for dependent in next {
            ctx.charge(1)?;
            if is_container(dependent) || !scope_allows(scope, dependent) {
                continue;
            }
            if depths.contains_key(dependent) {
                continue;
            }
            if depths.len() >= options.max_nodes {
                return Err(ContextError::new(
                    TRAVERSAL_BOUND_EXCEEDED,
                    format!(
                        "impact traversal exceeds the declared bound of {} nodes \
                         (target {}, next {})",
                        options.max_nodes, target_node, dependent
                    ),
                ));
            }
            depths.insert(dependent.clone(), depth + 1);
            queue.push_back(dependent.clone());
        }
    }

    let mut affected: Vec<AffectedNode> = depths
        .iter()
        .filter(|(node, _)| node.as_str() != target_node.as_str())
        .map(|(node, depth)| AffectedNode {
            node: node.clone(),
            kind: unqualify(node)
                .map(|(kind, _)| kind)
                .unwrap_or(NodeKind::Scene),
            depth: *depth,
            direct: *depth == 1,
            fact: FactKind::Inferred,
        })
        .collect();
    affected.sort_by(|a, b| (a.depth, &a.node).cmp(&(b.depth, &b.node)));
    let direct: Vec<AffectedNode> = affected
        .iter()
        .filter(|entry| entry.direct)
        .cloned()
        .collect();
    let transitive: Vec<AffectedNode> = affected
        .iter()
        .filter(|entry| !entry.direct)
        .cloned()
        .collect();
    let mut by_node: Vec<&AffectedNode> = affected.iter().collect();
    by_node.sort_by(|a, b| a.node.cmp(&b.node));
    let pick = |kind: NodeKind, id_only: bool| -> Vec<String> {
        let mut picked: Vec<String> = by_node
            .iter()
            .filter(|entry| entry.kind == kind)
            .map(|entry| {
                if id_only {
                    unqualify(&entry.node).map(|(_, id)| id.to_owned()).unwrap()
                } else {
                    entry.node.clone()
                }
            })
            .collect();
        picked.sort();
        picked.dedup();
        picked
    };

    let mut unknown_coverage = context.coverage.unknown_coverage.clone();
    if !outside_scope.is_empty() {
        unknown_coverage.push(format!(
            "{} declared node(s) lie outside the declared scope and were not traversed",
            outside_scope.len()
        ));
    }
    if depth_truncated {
        unknown_coverage.push(format!(
            "traversal stopped at declared max_depth {}; deeper dependents are unknown",
            options.max_depth
        ));
    }
    let issues: Vec<ContextIssue> = context
        .issues
        .iter()
        .filter(|issue| {
            issue
                .node
                .as_ref()
                .is_some_and(|node| depths.contains_key(node))
        })
        .cloned()
        .collect();

    Ok(ImpactReport {
        schema: CONTEXT_SCHEMA.to_owned(),
        binding: context.binding.clone(),
        target: target_node,
        scope: scope.clone(),
        direct,
        transitive,
        affected_scenes: pick(NodeKind::Scene, true),
        affected_instances: pick(NodeKind::Instance, false),
        affected_shots: pick(NodeKind::Shot, false),
        coverage: ImpactCoverage {
            scope: scope.description(),
            complete_within_scope: outside_scope.is_empty() && !depth_truncated,
            outside_scope,
            depth_truncated,
            max_depth: options.max_depth,
            max_nodes: options.max_nodes,
            nodes_visited: depths.len(),
            unknown_coverage,
        },
        issues,
        affected,
    })
}

/// Builds the context of `catalog` + `composition` and answers
/// the impact query over it in one operation. When `expected`
/// binding is supplied it is verified first: a stale binding
/// fails with [`STALE_CONTEXT`] before any traversal, so a query
/// can never silently answer against moved documents.
pub fn impact_for_documents(
    catalog: &Catalog,
    composition: &Composition,
    target: &str,
    scope: &ImpactScope,
    options: &ImpactOptions,
    expected: Option<&ContextBinding>,
    ctx: &OperationContext,
) -> Result<ImpactReport, ContextError> {
    if let Some(binding) = expected {
        verify_binding(binding, catalog, composition)?;
    }
    let context = build_context(catalog, composition, ctx)?;
    impact(&context, target, scope, options, ctx)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cinematic_composition::{
        ActorPlacement, CharacterRef, PlacementId, PropRef, parse_document,
    };
    use crate::operation::{OPERATION_BUDGET_EXCEEDED, OPERATION_CANCELLED};

    fn docs() -> (Catalog, Composition) {
        let catalog: Catalog = parse_document(
            br#"{
              "version": 1,
              "characters": {
                "traveller": {"size": [0.6, 1.7, 0.5], "description": "Traveller"},
                "rival": {"size": [0.6, 1.7, 0.5], "description": "Rival"}
              },
              "props": {"column": {"size": [0.8, 4.0, 0.8], "description": "Column"}},
              "environments": {
                "street": {"road": {"x_limits": [-9, 9], "z_limits": [-1.5, 1.5]}, "description": "Street"}
              },
              "cameras": {
                "rig-a": {"eye": [0, 3, 10], "target": [0, 1, 0], "fov_deg": 42},
                "rig-track": {"eye": [0, 3, 10], "eye_end": [2, 3, 10], "target": [0, 1, 0], "target_actor": "traveller", "fov_deg": 42, "mode": "tracking"}
              },
              "actions": {
                "walk": {"description": "Walk", "trajectory": {"keys": [{"frame": 0, "position": [0, 0, 0]}]}}
              }
            }"#,
        )
        .unwrap();
        let composition: Composition = parse_document(
            br#"{
              "rehearsal": {
                "version": 1,
                "name": "station",
                "scene": {
                  "version": 1, "name": "station",
                  "road": {"x_limits": [-9, 9], "z_limits": [-1.5, 1.5]},
                  "camera": {"eye": [0, 3, 10], "target": [0, 1, 0], "fov_deg": 42},
                  "subject": "traveller",
                  "instances": [{"id": "guard", "form": "box", "size": [1, 1, 1], "position": [3, 0.5, 0]}]
                },
                "film": {"version": 1, "film": "station", "fps": 24, "shots": [
                  {"id": "A", "start": 0, "end": 24, "world_origin": 0, "camera_end_cm": 0},
                  {"id": "B", "start": 24, "end": 72, "world_origin": 24, "camera_end_cm": 0}
                ]},
                "cameras": [{"id": "A"}, {"id": "B"}],
                "samples": [0]
              },
              "actors": [
                {"id": "traveller", "character": "traveller", "position": [-2, 0.85, 0]},
                {"id": "rival", "character": "rival", "position": [2, 0.85, 0]}
              ],
              "props": [
                {"id": "column", "prop": "column", "position": [0, 2, 2]}
              ],
              "camera_refs": {"A": "rig-a", "B": "rig-track"},
              "environment": "street",
              "visual_intent": {"description": "Follow the traveller", "focus": "traveller"}
            }"#,
        )
        .unwrap();
        (catalog, composition)
    }

    fn context(docs: &(Catalog, Composition)) -> ProjectContext {
        build_context(&docs.0, &docs.1, &OperationContext::unlimited()).unwrap()
    }

    fn nodes(entries: &[AffectedNode]) -> Vec<&str> {
        entries.iter().map(|e| e.node.as_str()).collect()
    }

    /// AC1: scene, instance identity, referenced resources and
    /// provenance are all reported; declared vs inferred vs
    /// unknown labelling is exact, and a pre-existing skeleton
    /// instance is reported with unknown origin instead of being
    /// dropped or invented.
    #[test]
    fn context_reports_scene_instances_resources_and_provenance() {
        let ctx = context(&docs());
        assert_eq!(ctx.schema, CONTEXT_SCHEMA);
        assert_eq!(ctx.scene.name.as_deref(), Some("station"));
        assert_eq!(ctx.scene.fact, FactKind::Declared);
        assert_eq!(
            ctx.scene.subject.as_ref().unwrap().node,
            "instance:traveller"
        );
        let ids: Vec<&str> = ctx.instances.iter().map(|i| i.id.as_str()).collect();
        assert_eq!(ids, ["guard", "traveller", "rival", "column"]);

        let guard = &ctx.instances[0];
        assert_eq!(guard.placement_kind, "preexisting");
        assert!(guard.reference.is_none());
        assert_eq!(guard.effective_size, None);
        assert_eq!(guard.effective_size_fact, FactKind::Unknown);

        let traveller = &ctx.instances[1];
        let reference = traveller.reference.as_ref().unwrap();
        assert_eq!(reference.node, "character:traveller");
        assert_eq!(reference.fact, FactKind::Declared);
        assert_eq!(reference.status, RefStatus::Resolved);
        assert_eq!(traveller.effective_size, Some([0.6, 1.7, 0.5]));
        assert_eq!(traveller.effective_size_fact, FactKind::Inferred);
        assert_eq!(traveller.movement_source, MovementSource::NoneDeclared);

        let shot_b = ctx.shots.iter().find(|s| s.id == "B").unwrap();
        assert_eq!(shot_b.rig.as_ref().unwrap().node, "camera:rig-track");
        assert_eq!(ctx.environment.as_ref().unwrap().node, "environment:street");
        let intent = ctx.visual_intent.as_ref().unwrap();
        assert_eq!(intent.focus.as_ref().unwrap().node, "instance:traveller");
        assert_eq!(intent.fact, FactKind::Declared);

        assert_eq!(ctx.narrative_state, FactKind::Unknown);
        assert!(
            ctx.coverage
                .unknown_coverage
                .iter()
                .any(|line| line.contains("narrative_state")),
            "{:?}",
            ctx.coverage.unknown_coverage
        );
        assert_eq!(ctx.coverage.catalog_entries_total, 7);
        assert!(ctx.coverage.missing_references.is_empty());
        assert_eq!(ctx.coverage.placements_total, 3);
        assert!(ctx.binding.catalog_revision.len() == 64);
    }

    /// AC1: missing references are explicit — in coverage, in
    /// issues, and on the instance entry itself — never silently
    /// dropped, and building the context still succeeds so the
    /// caller sees the exact hole.
    #[test]
    fn context_reports_missing_references_explicitly() {
        let (catalog, mut composition) = docs();
        composition.actors.push(ActorPlacement {
            id: PlacementId::new("ghost"),
            character: CharacterRef::new("phantom"),
            position: [0.0, 0.0, 0.0],
            trajectory: None,
            action: None,
        });
        composition.props[0].prop = PropRef::new("missing-column");
        let ctx = build_context(&catalog, &composition, &OperationContext::unlimited()).unwrap();

        assert_eq!(
            ctx.coverage.missing_references,
            ["character:phantom", "prop:missing-column"]
        );
        assert!(ctx.coverage.references_resolved < ctx.coverage.references_total);
        let unknown_issues: Vec<&str> = ctx
            .issues
            .iter()
            .filter(|issue| issue.code == UNKNOWN_REFERENCE)
            .map(|issue| issue.message.as_str())
            .collect();
        assert_eq!(unknown_issues.len(), 2, "{unknown_issues:?}");

        let ghost = ctx.instances.iter().find(|i| i.id == "ghost").unwrap();
        let reference = ghost.reference.as_ref().unwrap();
        assert_eq!(reference.node, "character:phantom");
        assert_eq!(reference.status, RefStatus::Missing);
        assert_eq!(ghost.effective_size, None);
        assert_eq!(ghost.effective_size_fact, FactKind::Unknown);
        assert!(
            ctx.coverage
                .unknown_coverage
                .iter()
                .any(|line| line.contains("no declaring document")),
            "{:?}",
            ctx.coverage.unknown_coverage
        );
        // A missing target still reaches its declarer in impact.
        let report = impact(
            &ctx,
            "character:phantom",
            &ImpactScope::Project,
            &ImpactOptions::default(),
            &OperationContext::unlimited(),
        )
        .unwrap();
        assert_eq!(report.affected_instances, ["instance:ghost"]);
    }

    /// AC2/AC3: direct and transitive dependents within the
    /// project scope, with reachability labelled inferred; a
    /// local change (the traveller character) does not reach
    /// unrelated instances or the fixed-rig shot.
    #[test]
    fn impact_reports_direct_and_transitive_and_isolates_unrelated() {
        let ctx = context(&docs());
        let report = impact(
            &ctx,
            "character:traveller",
            &ImpactScope::Project,
            &ImpactOptions::default(),
            &OperationContext::unlimited(),
        )
        .unwrap();
        assert_eq!(report.target, "character:traveller");
        assert_eq!(nodes(&report.direct), ["instance:traveller"]);
        assert!(nodes(&report.transitive).contains(&"camera:rig-track"));
        assert!(nodes(&report.transitive).contains(&"shot:B"));
        assert!(nodes(&report.transitive).contains(&"intent:visual"));
        assert_eq!(report.affected_scenes, ["station"]);
        assert_eq!(report.affected_instances, ["instance:traveller"]);
        assert_eq!(report.affected_shots, ["shot:B"]);
        assert!(
            report.affected.iter().all(|e| e.fact == FactKind::Inferred),
            "reachability is inferred, never declared"
        );
        for unrelated in [
            "instance:rival",
            "instance:column",
            "instance:guard",
            "shot:A",
        ] {
            assert!(
                !nodes(&report.affected).contains(&unrelated),
                "{unrelated} must not be affected by character:traveller"
            );
        }
        let depth_of = |node: &str| {
            report
                .affected
                .iter()
                .find(|e| e.node == node)
                .map(|e| e.depth)
        };
        assert_eq!(depth_of("instance:traveller"), Some(1));
        assert_eq!(depth_of("camera:rig-track"), Some(2));
        assert_eq!(depth_of("shot:B"), Some(3));
        assert!(report.coverage.complete_within_scope);
        assert!(report.coverage.outside_scope.is_empty());
    }

    /// AC3 determinism: two builds and two impact queries over
    /// the same revisions serialize byte-identically.
    #[test]
    fn context_and_impact_output_is_byte_identical_on_repeat() {
        let pair = docs();
        let first = context(&pair);
        let second = context(&pair);
        assert_eq!(
            serde_json::to_string_pretty(&first).unwrap(),
            serde_json::to_string_pretty(&second).unwrap()
        );
        let run = |ctx: &ProjectContext| {
            serde_json::to_string_pretty(
                &impact(
                    ctx,
                    "character:traveller",
                    &ImpactScope::Project,
                    &ImpactOptions::default(),
                    &OperationContext::unlimited(),
                )
                .unwrap(),
            )
            .unwrap()
        };
        assert_eq!(run(&first), run(&second));
        assert_eq!(first.binding, second.binding);
    }

    /// AC3 ambiguity: a placement declaring both an inline
    /// trajectory and an action is reported, never guessed; a
    /// duplicate placement id is reported; a bare impact target
    /// matching several nodes is refused with the candidates
    /// listed, while a qualified target resolves.
    #[test]
    fn ambiguity_is_reported_and_ambiguous_target_refused() {
        use crate::cinematic_composition::{AMBIGUOUS_OVERRIDE, ActionRef, DUPLICATE_ID};
        use crate::modules::{Interp, Key, Trajectory};
        let (catalog, mut composition) = docs();
        composition.actors[0].trajectory = Some(Trajectory {
            keys: vec![Key {
                frame: 0,
                position: [0.0, 0.0, 0.0],
                interpolation: Interp::Linear,
            }],
        });
        composition.actors[0].action = Some(ActionRef::new("walk"));
        composition.actors.push(composition.actors[1].clone());
        let ctx = build_context(&catalog, &composition, &OperationContext::unlimited()).unwrap();

        let traveller = ctx.instances.iter().find(|i| i.id == "traveller").unwrap();
        assert_eq!(traveller.movement_source, MovementSource::AmbiguousBoth);
        assert_eq!(traveller.action.as_ref().unwrap().node, "action:walk");
        assert!(
            ctx.issues
                .iter()
                .any(|i| i.code == AMBIGUOUS_OVERRIDE
                    && i.node.as_deref() == Some("instance:traveller")),
            "{:?}",
            ctx.issues
        );
        assert!(
            ctx.issues.iter().any(|i| i.code == DUPLICATE_ID),
            "{:?}",
            ctx.issues
        );

        let base = context(&docs());
        let error = resolve_target(&base, "traveller").unwrap_err();
        assert_eq!(error.code, AMBIGUOUS_REFERENCE, "{error}");
        assert!(error.message.contains("character:traveller"), "{error}");
        assert!(error.message.contains("instance:traveller"), "{error}");
        assert_eq!(
            resolve_target(&base, "rig-a").unwrap(),
            "camera:rig-a",
            "a bare id carried by exactly one node resolves"
        );
        assert_eq!(
            resolve_target(&base, "character:traveller").unwrap(),
            "character:traveller"
        );
        let error = resolve_target(&base, "character:nobody").unwrap_err();
        assert_eq!(error.code, UNKNOWN_REFERENCE, "{error}");
    }

    /// AC3 stale context: the binding contract — a context built
    /// from revisions that have since moved is refused, naming
    /// the document that moved, both directly and through
    /// `impact_for_documents`.
    #[test]
    fn stale_binding_is_refused_when_either_document_moves() {
        let (mut catalog, composition) = docs();
        let bound = binding(&catalog, &composition);
        verify_binding(&bound, &catalog, &composition).unwrap();

        catalog.characters.get_mut("traveller").unwrap().size = [9.0, 9.0, 9.0];
        let error = verify_binding(&bound, &catalog, &composition).unwrap_err();
        assert_eq!(error.code, STALE_CONTEXT, "{error}");
        assert!(error.message.contains("catalog revision moved"), "{error}");
        let error = impact_for_documents(
            &catalog,
            &composition,
            "character:traveller",
            &ImpactScope::Project,
            &ImpactOptions::default(),
            Some(&bound),
            &OperationContext::unlimited(),
        )
        .unwrap_err();
        assert_eq!(error.code, STALE_CONTEXT, "{error}");

        let (catalog, composition) = docs();
        let mut moved = composition.clone();
        moved.actors[0].position = [5.0, 0.85, 0.0];
        let error = verify_binding(&bound, &catalog, &moved).unwrap_err();
        assert_eq!(error.code, STALE_CONTEXT, "{error}");
        assert!(
            error.message.contains("composition revision moved"),
            "{error}"
        );
        // A fresh binding of the moved documents verifies again.
        verify_binding(&binding(&catalog, &moved), &catalog, &moved).unwrap();
    }

    /// AC3 bounded traversal: the node cap fails with its stable
    /// code, the depth cap truncates honestly into unknown
    /// coverage, and cancellation / budget exhaustion propagate
    /// the established operation codes from both entry points.
    #[test]
    fn bounded_traversal_caps_cancel_and_budget() {
        let pair = docs();
        let ctx = context(&pair);

        let capped = ImpactOptions {
            max_depth: DEFAULT_MAX_DEPTH,
            max_nodes: 2,
        };
        let error = impact(
            &ctx,
            "character:traveller",
            &ImpactScope::Project,
            &capped,
            &OperationContext::unlimited(),
        )
        .unwrap_err();
        assert_eq!(error.code, TRAVERSAL_BOUND_EXCEEDED, "{error}");

        let shallow = ImpactOptions {
            max_depth: 1,
            max_nodes: DEFAULT_MAX_NODES,
        };
        let report = impact(
            &ctx,
            "character:traveller",
            &ImpactScope::Project,
            &shallow,
            &OperationContext::unlimited(),
        )
        .unwrap();
        assert_eq!(nodes(&report.affected), ["instance:traveller"]);
        assert!(report.coverage.depth_truncated);
        assert!(!report.coverage.complete_within_scope);
        assert!(
            report
                .coverage
                .unknown_coverage
                .iter()
                .any(|line| line.contains("max_depth 1")),
            "{:?}",
            report.coverage.unknown_coverage
        );

        let cancelled = OperationContext::new(100);
        cancelled.token().cancel();
        let error = build_context(&pair.0, &pair.1, &cancelled).unwrap_err();
        assert_eq!(error.code, OPERATION_CANCELLED, "{error}");
        let error = impact(
            &ctx,
            "character:traveller",
            &ImpactScope::Project,
            &ImpactOptions::default(),
            &cancelled,
        )
        .unwrap_err();
        assert_eq!(error.code, OPERATION_CANCELLED, "{error}");

        let tiny = OperationContext::new(1);
        let error = build_context(&pair.0, &pair.1, &tiny).unwrap_err();
        assert_eq!(error.code, OPERATION_BUDGET_EXCEEDED, "{error}");
        let error = impact(
            &ctx,
            "character:traveller",
            &ImpactScope::Project,
            &ImpactOptions::default(),
            &OperationContext::new(1),
        )
        .unwrap_err();
        assert_eq!(error.code, OPERATION_BUDGET_EXCEEDED, "{error}");
    }

    /// AC2 scope: a query restricted to one declared instance
    /// reports the other declared instances as outside-scope
    /// coverage instead of pretending they are unaffected; an
    /// empty or unknown scope member is refused.
    #[test]
    fn scoped_impact_states_outside_scope_coverage() {
        let ctx = context(&docs());
        let scope = ImpactScope::Instances(["traveller".to_owned()].into_iter().collect());
        let report = impact(
            &ctx,
            "character:traveller",
            &scope,
            &ImpactOptions::default(),
            &OperationContext::unlimited(),
        )
        .unwrap();
        assert_eq!(report.affected_instances, ["instance:traveller"]);
        assert_eq!(report.coverage.scope, "instances:traveller");
        assert!(!report.coverage.complete_within_scope);
        for outside in ["instance:guard", "instance:rival", "instance:column"] {
            assert!(
                report.coverage.outside_scope.iter().any(|n| n == outside),
                "{outside} missing from outside_scope {:?}",
                report.coverage.outside_scope
            );
        }
        assert!(
            report
                .coverage
                .unknown_coverage
                .iter()
                .any(|line| line.contains("outside the declared scope")),
            "{:?}",
            report.coverage.unknown_coverage
        );

        let error = impact(
            &ctx,
            "character:traveller",
            &ImpactScope::Instances(BTreeSet::new()),
            &ImpactOptions::default(),
            &OperationContext::unlimited(),
        )
        .unwrap_err();
        assert_eq!(error.code, INVALID_SCOPE, "{error}");
        let error = impact(
            &ctx,
            "character:traveller",
            &ImpactScope::Instances(["nobody".to_owned()].into_iter().collect()),
            &ImpactOptions::default(),
            &OperationContext::unlimited(),
        )
        .unwrap_err();
        assert_eq!(error.code, UNKNOWN_REFERENCE, "{error}");
        let error = impact(
            &ctx,
            "instance:rival",
            &scope,
            &ImpactOptions::default(),
            &OperationContext::unlimited(),
        )
        .unwrap_err();
        assert_eq!(error.code, INVALID_SCOPE, "{error}");
    }
}
