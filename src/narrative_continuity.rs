//! Declared narrative continuity, independent of rendering and inference.
//!
//! A timeline is a list of scenes in montage (output) order. Each
//! scene is a declared snapshot of its actors during that scene —
//! the exit state of one appearance is the entry state the next
//! appearance is compared against. The actor map key is the stable
//! actor identity; its `character` (a typed
//! [`CharacterRef`](crate::cinematic_composition::CharacterRef))
//! must never change for the same key.
//!
//! Two clocks are never conflated (SAI-001 semantics, reused from
//! [`crate::film`]): a scene may declare its [`FrameInterval`] on
//! the world clock (when the action happens) and on the montage
//! clock (where it sits in the output). Montage order is the list
//! order; world time may move forward, be skipped, or — only when
//! the scene declares an intentional [`CutDeclaration`] — move
//! backward (flashback) or revisit an interval. Undeclared backward
//! or overlapping world time is a contradiction; overlapping
//! montage time always is.
//!
//! Epistemic levels stay separate. Every verdict here is about
//! declared state only: `consistent` (unchanged), `declared_transition`
//! (the author declared the change, with a reason),
//! `intentional_discontinuity` (an intentional cut explains the
//! change) and `conflict` (unexplained contradiction) judge
//! declarations; `unknown` means a state was not declared, and
//! unknown never passes as verified. No outcome of this module
//! proves a render: [`ContinuityReport::render_verified`] is always
//! false and the evidence level is always `declared`.
//!
//! When a [`Catalog`](crate::cinematic_composition::Catalog) is
//! supplied, every typed reference — character, inventory prop and
//! scene environment — must resolve against it; an unknown
//! reference rejects the evaluation instead of being judged.
//!
//! Legacy v1 documents (only `character`, `wardrobe`, `inventory`
//! and `transitions` per actor) still read unchanged: every field
//! added for SAI-062 is optional, and fields a document does not
//! model (location, world and montage intervals) produce no
//! diagnostics rather than invented evidence.
use crate::cinematic_composition::{Catalog, CharacterRef, EnvironmentRef};
use crate::film::FrameInterval;
use crate::operation::{OperationContext, OperationError};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::error::Error;
use std::fmt;

/// Stable code: the timeline version is not the supported one.
pub const UNSUPPORTED_VERSION: &str = "unsupported_version";
/// Stable code: the timeline document does not meet the contract.
pub const INVALID_TIMELINE: &str = "invalid_timeline";
/// Stable code: a declared transition names an unknown field or
/// carries an empty or over-long reason.
pub const INVALID_TRANSITION: &str = "invalid_transition";
/// Stable code: a declared location is not finite geometry.
pub const INVALID_GEOMETRY: &str = "invalid_geometry";
/// Stable code: a typed reference names nothing in the catalog.
pub const UNKNOWN_REFERENCE: &str = "unknown_reference";
/// Cap of scenes in one timeline.
pub const MAX_SCENES: usize = 4096;
/// Cap of actors in one scene.
pub const MAX_ACTORS_PER_SCENE: usize = 4096;
/// Cap of inventory items per actor state.
pub const MAX_INVENTORY_ITEMS: usize = 1024;
/// Cap of one identifier's length, in bytes.
pub const MAX_ID_BYTES: usize = 256;
/// Cap of one transition, cut or wardrobe text, in bytes,
/// mirroring the catalog contract.
pub const MAX_TEXT_BYTES: usize = 4096;

/// Rejection of a timeline, with stable code and the same
/// serialized shape as the other module errors:
/// `{"error": {"code", "message"}}`.
#[derive(Debug, Clone)]
pub struct ContinuityError {
    /// Stable code (one of this module's constants, or an
    /// `crate::operation` code propagated unchanged).
    pub code: &'static str,
    /// Explanation for the person reading the error.
    pub message: String,
}

impl ContinuityError {
    fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

impl fmt::Display for ContinuityError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

impl Error for ContinuityError {}

impl Serialize for ContinuityError {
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

impl From<OperationError> for ContinuityError {
    fn from(error: OperationError) -> Self {
        Self {
            code: error.code,
            message: error.message,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Timeline {
    pub version: u32,
    pub scenes: Vec<SceneState>,
}

/// How a scene intentionally breaks with the previous one. The
/// declaration is what distinguishes an intentional cut from a
/// contradiction: without it, backward world time and unexplained
/// state changes are conflicts; with it they are reported as
/// `intentional_discontinuity`, never as verified.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum CutKind {
    /// World time moves backward: the scene shows an earlier instant.
    Flashback,
    /// World time jumps forward: an interval of action is skipped.
    TimeSkip,
    /// Any other intentional break (place, state or both).
    Discontinuity,
}

impl CutKind {
    /// Stable lowercase name of the cut kind.
    pub fn name(self) -> &'static str {
        match self {
            CutKind::Flashback => "flashback",
            CutKind::TimeSkip => "time_skip",
            CutKind::Discontinuity => "discontinuity",
        }
    }
}

/// An intentional cut into a scene, declared by the author with a
/// reason. A cut never explains an identity change and never
/// excuses overlapping montage time.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CutDeclaration {
    /// What kind of break the author intends.
    pub kind: CutKind,
    /// Why the break is intentional; non-empty and bounded.
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SceneState {
    pub id: String,
    /// Declared snapshot of every actor present in the scene, by
    /// stable actor identity. An actor absent from the map is not
    /// in the scene; absence alone is no contradiction.
    pub actors: BTreeMap<String, ActorState>,
    /// World-clock interval `[start, end)` this scene occupies,
    /// when declared. Absent means the scene's world position is
    /// unknown, not that it is unconstrained.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub world: Option<FrameInterval>,
    /// Montage-clock interval `[start, end)` this scene occupies,
    /// when declared. List order already is the montage order;
    /// a declared interval must still not overlap its predecessor.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub montage: Option<FrameInterval>,
    /// Environment the scene declares, resolved against the
    /// catalog when one is supplied.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub environment: Option<EnvironmentRef>,
    /// Intentional break from the previous scene, when declared.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cut: Option<CutDeclaration>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ActorState {
    /// Character this actor identity performs; stable for the
    /// actor across the whole timeline.
    pub character: CharacterRef,
    /// Declared wardrobe in this scene; `None` is unknown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wardrobe: Option<String>,
    /// Declared inventory in this scene; `None` is unknown and an
    /// empty set is a known empty inventory.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inventory: Option<BTreeSet<String>>,
    /// Declared location in meters, in [x, y, z], when modeled;
    /// `None` is unknown. A document that never declares a
    /// location draws no location diagnostics.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub location: Option<[f32; 3]>,
    /// Author-declared changes entering this scene, by field
    /// (`wardrobe`, `inventory`, `location`) with their reason.
    /// A declaration explains the change; it never proves a render.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub transitions: BTreeMap<String, String>,
}

/// One judgement over declared state. `status` is one of
/// `consistent`, `declared_transition`, `intentional_discontinuity`,
/// `unknown`, `conflict` or `reentered` (presence only); `code`
/// refines conflicts and unknowns for machine readers. Scene-level
/// findings (world, montage) carry an empty `actor`.
#[derive(Debug, Clone, Serialize)]
pub struct Diagnostic {
    pub scene: String,
    pub previous_scene: String,
    pub actor: String,
    pub field: &'static str,
    pub status: &'static str,
    pub code: &'static str,
    pub previous: serde_json::Value,
    pub current: serde_json::Value,
    pub reason: Option<String>,
}

/// The outcome of an evaluation: diagnostics over declared state,
/// plus the epistemic facts about the evaluation itself. Declared
/// consistency is not verification — `render_verified` stays
/// false because this module never observes a render, and
/// `catalog_validated` stays false when no catalog was supplied.
#[derive(Debug, Clone, Serialize)]
pub struct ContinuityReport {
    pub diagnostics: Vec<Diagnostic>,
    /// Whether typed references were checked against a catalog.
    pub catalog_validated: bool,
    /// Evidence level of every verdict: always `declared`.
    pub evidence_level: &'static str,
    /// Always false: no declared transition proves a render.
    pub render_verified: bool,
}

impl ContinuityReport {
    /// Whether any diagnostic is a contradiction.
    pub fn has_conflict(&self) -> bool {
        self.diagnostics.iter().any(|d| d.status == "conflict")
    }
    /// Whether any diagnostic rests on undeclared state. Unknown
    /// is never treated as verified, so this blocks
    /// [`Self::declared_checks_pass`].
    pub fn has_unknown(&self) -> bool {
        self.diagnostics.iter().any(|d| d.status == "unknown")
    }
    /// Whether the declared state is free of contradictions and
    /// unknowns. Passing says nothing about any render.
    pub fn declared_checks_pass(&self) -> bool {
        !self.has_conflict() && !self.has_unknown()
    }
}

/// Evaluates a timeline with no catalog and an unlimited operation
/// context, returning only the diagnostics. This is the legacy
/// surface the CLI continuity arm consumes; references are not
/// catalog-validated on this path.
pub fn evaluate(timeline: &Timeline) -> Result<Vec<Diagnostic>, ContinuityError> {
    Ok(evaluate_with_context(&OperationContext::unlimited(), timeline, None)?.diagnostics)
}

/// Evaluates `timeline` honouring `ctx` (one unit charged per
/// scene and per actor occurrence, cancellation consulted first)
/// and, when `catalog` is supplied, validating its typed
/// references against it. An unknown reference, an invalid
/// document shape or an aborted operation rejects the whole
/// evaluation; contradictions are reported, never rejected.
pub fn evaluate_with_context(
    ctx: &OperationContext,
    timeline: &Timeline,
    catalog: Option<&Catalog>,
) -> Result<ContinuityReport, ContinuityError> {
    ctx.check()?;
    if timeline.version != 1 {
        return Err(ContinuityError::new(
            UNSUPPORTED_VERSION,
            "unsupported timeline version",
        ));
    }
    if timeline.scenes.len() > MAX_SCENES {
        return Err(ContinuityError::new(
            INVALID_TIMELINE,
            format!(
                "the timeline declares {} scenes; the maximum is {MAX_SCENES}",
                timeline.scenes.len()
            ),
        ));
    }
    if let Some(catalog) = catalog {
        catalog
            .validate()
            .map_err(|error| ContinuityError::new(error.code, error.message))?;
    }
    let mut diagnostics = Vec::new();
    let mut scene_ids = BTreeSet::new();
    let mut last: BTreeMap<&str, LastSeen<'_>> = BTreeMap::new();
    let mut previous_scene: Option<&SceneState> = None;
    for (index, scene) in timeline.scenes.iter().enumerate() {
        ctx.charge(1)?;
        validate_scene(scene, index, &mut scene_ids)?;
        if let Some(catalog) = catalog {
            check_environment(catalog, scene)?;
        }
        let cut_reason = scene.cut.as_ref().map(|cut| cut.reason.as_str());
        if let Some(previous) = previous_scene {
            push_temporal_diagnostics(&mut diagnostics, previous, scene, cut_reason);
        }
        if scene.actors.len() > MAX_ACTORS_PER_SCENE {
            return Err(ContinuityError::new(
                INVALID_TIMELINE,
                format!(
                    "scene {} declares {} actors; the maximum is {MAX_ACTORS_PER_SCENE}",
                    scene.id,
                    scene.actors.len()
                ),
            ));
        }
        for (actor, state) in &scene.actors {
            ctx.charge(1)?;
            validate_actor(actor, state)?;
            if let Some(catalog) = catalog {
                check_actor_references(catalog, actor, state)?;
            }
            if let Some(previous) = last.get(actor.as_str()) {
                if previous.scene_index + 1 < index {
                    diagnostics.push(Diagnostic {
                        scene: scene.id.clone(),
                        previous_scene: previous.scene_id.to_owned(),
                        actor: actor.clone(),
                        field: "presence",
                        status: "reentered",
                        code: "absence_gap",
                        previous: serde_json::json!("present"),
                        current: serde_json::json!("reentered_after_absence"),
                        reason: None,
                    });
                }
                push_actor_diagnostics(
                    &mut diagnostics,
                    previous.scene_id,
                    scene,
                    actor,
                    previous.state,
                    state,
                    cut_reason,
                );
            }
            last.insert(
                actor.as_str(),
                LastSeen {
                    scene_id: &scene.id,
                    scene_index: index,
                    state,
                },
            );
        }
        previous_scene = Some(scene);
    }
    Ok(ContinuityReport {
        diagnostics,
        catalog_validated: catalog.is_some(),
        evidence_level: "declared",
        render_verified: false,
    })
}

/// Last declared snapshot of one actor: where it was seen and what
/// it declared there. Entry state of the next appearance.
struct LastSeen<'a> {
    scene_id: &'a str,
    scene_index: usize,
    state: &'a ActorState,
}

fn invalid(message: impl Into<String>) -> ContinuityError {
    ContinuityError::new(INVALID_TIMELINE, message)
}

fn check_interval(
    scene_id: &str,
    clock: &str,
    interval: FrameInterval,
) -> Result<(), ContinuityError> {
    if interval.start >= interval.end {
        return Err(invalid(format!(
            "scene {scene_id} declares an empty {clock} interval [{}, {})",
            interval.start, interval.end
        )));
    }
    Ok(())
}

fn validate_scene(
    scene: &SceneState,
    index: usize,
    scene_ids: &mut BTreeSet<String>,
) -> Result<(), ContinuityError> {
    if scene.id.is_empty() || scene.id.len() > MAX_ID_BYTES || !scene_ids.insert(scene.id.clone()) {
        return Err(invalid(format!("invalid or duplicate scene: {}", scene.id)));
    }
    if let Some(cut) = &scene.cut {
        if index == 0 {
            return Err(invalid(format!(
                "the first scene {} cannot declare a cut from a previous scene",
                scene.id
            )));
        }
        if cut.reason.trim().is_empty() || cut.reason.len() > MAX_TEXT_BYTES {
            return Err(invalid(format!(
                "scene {} declares a cut without a bounded reason",
                scene.id
            )));
        }
    }
    if let Some(world) = scene.world {
        check_interval(&scene.id, "world", world)?;
    }
    if let Some(montage) = scene.montage {
        check_interval(&scene.id, "montage", montage)?;
    }
    Ok(())
}

fn validate_actor(actor: &str, state: &ActorState) -> Result<(), ContinuityError> {
    if actor.is_empty()
        || actor.len() > MAX_ID_BYTES
        || state.character.as_str().is_empty()
        || state.character.as_str().len() > MAX_ID_BYTES
    {
        return Err(invalid("empty actor or character identity"));
    }
    if state
        .wardrobe
        .as_ref()
        .is_some_and(|wardrobe| wardrobe.len() > MAX_TEXT_BYTES)
    {
        return Err(invalid(format!(
            "wardrobe of actor {actor} exceeds {MAX_TEXT_BYTES} bytes"
        )));
    }
    match &state.inventory {
        Some(items) if items.len() > MAX_INVENTORY_ITEMS => {
            return Err(invalid(format!(
                "actor {actor} declares {} inventory items; the maximum is {MAX_INVENTORY_ITEMS}",
                items.len()
            )));
        }
        Some(items) => {
            for item in items {
                if item.is_empty() || item.len() > MAX_ID_BYTES {
                    return Err(invalid(format!(
                        "actor {actor} declares an invalid inventory item"
                    )));
                }
            }
        }
        None => {}
    }
    if let Some(location) = &state.location
        && !location.iter().all(|value| value.is_finite())
    {
        return Err(ContinuityError::new(
            INVALID_GEOMETRY,
            format!("actor {actor} declares a non-finite location"),
        ));
    }
    for (field, reason) in &state.transitions {
        if !matches!(field.as_str(), "wardrobe" | "inventory" | "location")
            || reason.trim().is_empty()
            || reason.len() > MAX_TEXT_BYTES
        {
            return Err(ContinuityError::new(
                INVALID_TRANSITION,
                format!("invalid transition for actor {actor}: {field}"),
            ));
        }
    }
    Ok(())
}

fn unknown_reference(message: String) -> ContinuityError {
    ContinuityError::new(UNKNOWN_REFERENCE, message)
}

fn check_environment(catalog: &Catalog, scene: &SceneState) -> Result<(), ContinuityError> {
    if let Some(environment) = &scene.environment
        && !catalog.environments.contains_key(environment.as_str())
    {
        return Err(unknown_reference(format!(
            "unknown environment: {}",
            environment.as_str()
        )));
    }
    Ok(())
}

fn check_actor_references(
    catalog: &Catalog,
    actor: &str,
    state: &ActorState,
) -> Result<(), ContinuityError> {
    if !catalog.characters.contains_key(state.character.as_str()) {
        return Err(unknown_reference(format!(
            "unknown character: {}",
            state.character.as_str()
        )));
    }
    if let Some(items) = &state.inventory {
        for item in items {
            if !catalog.props.contains_key(item.as_str()) {
                return Err(unknown_reference(format!(
                    "actor {actor} declares unknown prop: {item}"
                )));
            }
        }
    }
    Ok(())
}

fn interval_value(interval: FrameInterval) -> serde_json::Value {
    serde_json::json!({"start": interval.start, "end": interval.end})
}

/// Judges the two clocks between consecutive scenes, only when
/// both declare the interval in question. World time may advance
/// or be skipped freely; moving backward or revisiting an interval
/// needs the intentional cut the current scene may declare.
/// Montage intervals overlap at their author's peril: no cut
/// excuses them, because the montage is the output order itself.
fn push_temporal_diagnostics(
    diagnostics: &mut Vec<Diagnostic>,
    previous: &SceneState,
    scene: &SceneState,
    cut_reason: Option<&str>,
) {
    if let (Some(before), Some(after)) = (previous.world, scene.world) {
        let (status, code, reason) = if after.start < before.end {
            match cut_reason {
                Some(reason) => (
                    "intentional_discontinuity",
                    "intentional_discontinuity",
                    Some(reason.to_owned()),
                ),
                None => ("conflict", "invalid_temporal_order", None),
            }
        } else {
            ("consistent", "consistent", None)
        };
        diagnostics.push(Diagnostic {
            scene: scene.id.clone(),
            previous_scene: previous.id.clone(),
            actor: String::new(),
            field: "world",
            status,
            code,
            previous: interval_value(before),
            current: interval_value(after),
            reason,
        });
    }
    if let (Some(before), Some(after)) = (previous.montage, scene.montage) {
        let (status, code) = if after.start < before.end {
            ("conflict", "invalid_temporal_order")
        } else {
            ("consistent", "consistent")
        };
        diagnostics.push(Diagnostic {
            scene: scene.id.clone(),
            previous_scene: previous.id.clone(),
            actor: String::new(),
            field: "montage",
            status,
            code,
            previous: interval_value(before),
            current: interval_value(after),
            reason: None,
        });
    }
}

/// Compares one repeated actor occurrence against its previous
/// snapshot. Identity is judged first and can never be explained
/// away; the remaining fields follow the precedence unknown,
/// unchanged, declared transition, intentional cut, conflict.
fn push_actor_diagnostics(
    diagnostics: &mut Vec<Diagnostic>,
    previous_scene: &str,
    scene: &SceneState,
    actor: &str,
    previous: &ActorState,
    current: &ActorState,
    cut_reason: Option<&str>,
) {
    let base = |field, status, code, before, after, reason| Diagnostic {
        scene: scene.id.clone(),
        previous_scene: previous_scene.to_owned(),
        actor: actor.to_owned(),
        field,
        status,
        code,
        previous: before,
        current: after,
        reason,
    };
    let identity = if previous.character == current.character {
        ("consistent", "consistent")
    } else {
        ("conflict", "identity_change")
    };
    diagnostics.push(base(
        "character",
        identity.0,
        identity.1,
        serde_json::json!(previous.character),
        serde_json::json!(current.character),
        None,
    ));
    diagnostics.push(compare_field(
        &base,
        "wardrobe",
        serde_json::json!(previous.wardrobe),
        serde_json::json!(current.wardrobe),
        current.transitions.get("wardrobe").cloned(),
        cut_reason,
        "unexplained_change",
    ));
    let inventory_code = match (&previous.inventory, &current.inventory) {
        (Some(before), Some(after)) if before.is_subset(after) && before != after => {
            "unexplained_gain"
        }
        (Some(before), Some(after)) if after.is_subset(before) && before != after => "lost_object",
        _ => "unexplained_change",
    };
    diagnostics.push(compare_field(
        &base,
        "inventory",
        serde_json::json!(previous.inventory),
        serde_json::json!(current.inventory),
        current.transitions.get("inventory").cloned(),
        cut_reason,
        inventory_code,
    ));
    if previous.location.is_some() || current.location.is_some() {
        diagnostics.push(compare_field(
            &base,
            "location",
            serde_json::json!(previous.location),
            serde_json::json!(current.location),
            current.transitions.get("location").cloned(),
            cut_reason,
            "teleportation",
        ));
    }
}

/// Judges one field change. `None` on either side is missing
/// state (`unknown`), never a pass; a declared transition or an
/// intentional cut explains the change as declared evidence only;
/// anything else is a contradiction with `conflict_code`.
fn compare_field(
    base: &impl Fn(
        &'static str,
        &'static str,
        &'static str,
        serde_json::Value,
        serde_json::Value,
        Option<String>,
    ) -> Diagnostic,
    field: &'static str,
    before: serde_json::Value,
    after: serde_json::Value,
    transition: Option<String>,
    cut_reason: Option<&str>,
    conflict_code: &'static str,
) -> Diagnostic {
    if before.is_null() || after.is_null() {
        return base(field, "unknown", "missing_state", before, after, transition);
    }
    if before == after {
        return base(field, "consistent", "consistent", before, after, transition);
    }
    if transition.is_some() {
        return base(
            field,
            "declared_transition",
            "declared_transition",
            before,
            after,
            transition,
        );
    }
    match cut_reason {
        Some(reason) => base(
            field,
            "intentional_discontinuity",
            "intentional_discontinuity",
            before,
            after,
            Some(reason.to_owned()),
        ),
        None => base(field, "conflict", conflict_code, before, after, None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::operation::{CancellationToken, OPERATION_CANCELLED};
    use serde_json::{Value, json};

    fn timeline(value: Value) -> Timeline {
        serde_json::from_value(value).unwrap()
    }

    fn run(value: Value) -> ContinuityReport {
        evaluate_with_context(&OperationContext::unlimited(), &timeline(value), None).unwrap()
    }

    fn find<'a>(
        report: &'a ContinuityReport,
        scene: &str,
        actor: &str,
        field: &str,
    ) -> &'a Diagnostic {
        report
            .diagnostics
            .iter()
            .find(|d| d.scene == scene && d.actor == actor && d.field == field)
            .unwrap_or_else(|| panic!("no {field} diagnostic for {actor} in {scene}"))
    }

    fn hero(wardrobe: &str) -> Value {
        json!({"character": "alex", "wardrobe": wardrobe, "inventory": ["card"], "location": [0, 0, 0]})
    }

    fn catalog() -> Catalog {
        serde_json::from_value(json!({
            "version": 1,
            "characters": {
                "alex": {"size": [1.0, 2.0, 1.0], "description": "Alex"},
                "other": {"size": [1.0, 2.0, 1.0], "description": "Other"}
            },
            "props": {
                "card": {"size": [0.1, 0.1, 0.1], "description": "Card"},
                "key": {"size": [0.1, 0.1, 0.1], "description": "Key"}
            },
            "environments": {
                "station": {"road": {"x_limits": [0.0, 10.0], "z_limits": [0.0, 10.0]}, "description": "Station"}
            }
        }))
        .unwrap()
    }

    fn report(second: Value) -> Vec<Diagnostic> {
        let timeline = timeline(json!({"version": 1, "scenes": [
            {"id": "a", "actors": {"hero": {"character": "alex", "wardrobe": "black", "inventory": ["card"]}}},
            {"id": "b", "actors": {"hero": second}}
        ]}));
        evaluate(&timeline).unwrap()
    }

    #[test]
    fn detects_unexplained_change() {
        let r = report(json!({"character": "alex", "wardrobe": "grey", "inventory": []}));
        assert_eq!(r[1].status, "conflict");
        assert_eq!(r[2].status, "conflict");
    }

    #[test]
    fn separates_unknown_and_declared_transition() {
        let r = report(
            json!({"character": "alex", "inventory": [], "transitions": {"inventory": "lost card"}}),
        );
        assert_eq!(r[1].status, "unknown");
        assert_eq!(r[2].status, "declared_transition");
    }

    #[test]
    fn identity_change_is_conflict() {
        let r = report(json!({"character": "other", "wardrobe": "black", "inventory": ["card"]}));
        assert_eq!(r[0].status, "conflict");
        assert_eq!(r[0].code, "identity_change");
    }

    #[test]
    fn legacy_timeline_draws_no_invented_evidence() {
        let r = report(json!({"character": "alex", "wardrobe": "black", "inventory": ["card"]}));
        assert!(
            r.iter()
                .all(|d| !matches!(d.field, "location" | "world" | "montage"))
        );
        assert!(r.iter().all(|d| d.status == "consistent"));
    }

    #[test]
    fn absence_and_reentry_without_change_is_clean() {
        let report = run(json!({"version": 1, "scenes": [
            {"id": "a", "actors": {"hero": hero("black")}},
            {"id": "b", "actors": {}},
            {"id": "c", "actors": {"hero": hero("black")}}
        ]}));
        let presence = find(&report, "c", "hero", "presence");
        assert_eq!(presence.status, "reentered");
        assert_eq!(presence.previous_scene, "a");
        assert_eq!(find(&report, "c", "hero", "wardrobe").status, "consistent");
        assert!(!report.has_conflict());
        assert!(report.declared_checks_pass());
    }

    #[test]
    fn reentry_after_absence_with_lost_object_is_conflict() {
        let mut reentered = hero("black");
        reentered["inventory"] = json!([]);
        let report = run(json!({"version": 1, "scenes": [
            {"id": "a", "actors": {"hero": hero("black")}},
            {"id": "b", "actors": {}},
            {"id": "c", "actors": {"hero": reentered}}
        ]}));
        let inventory = find(&report, "c", "hero", "inventory");
        assert_eq!(inventory.status, "conflict");
        assert_eq!(inventory.code, "lost_object");
        assert!(report.has_conflict());
    }

    #[test]
    fn absent_actor_stays_absent_without_diagnostics() {
        let report = run(json!({"version": 1, "scenes": [
            {"id": "a", "actors": {"hero": hero("black")}},
            {"id": "b", "actors": {}}
        ]}));
        assert!(report.diagnostics.is_empty());
        assert!(report.declared_checks_pass());
    }

    #[test]
    fn identity_is_stable_across_scenes() {
        let report = run(json!({"version": 1, "scenes": [
            {"id": "a", "actors": {"hero": hero("black"), "sidekick": {"character": "other", "wardrobe": "red", "inventory": []}}},
            {"id": "b", "actors": {"hero": hero("black"), "sidekick": {"character": "other", "wardrobe": "red", "inventory": []}}}
        ]}));
        assert_eq!(find(&report, "b", "hero", "character").status, "consistent");
        assert_eq!(
            find(&report, "b", "sidekick", "character").status,
            "consistent"
        );
        assert!(report.declared_checks_pass());
    }

    #[test]
    fn identity_change_is_conflict_even_with_intentional_cut() {
        let mut recast = hero("black");
        recast["character"] = json!("other");
        let report = run(json!({"version": 1, "scenes": [
            {"id": "a", "actors": {"hero": hero("black")}},
            {"id": "b", "cut": {"kind": "flashback", "reason": "younger years"}, "actors": {"hero": recast}}
        ]}));
        let character = find(&report, "b", "hero", "character");
        assert_eq!(character.status, "conflict");
        assert_eq!(character.code, "identity_change");
    }

    #[test]
    fn lost_object_without_transition_is_conflict() {
        let before =
            json!({"character": "alex", "wardrobe": "black", "inventory": ["card", "key"]});
        let after = json!({"character": "alex", "wardrobe": "black", "inventory": ["key"]});
        let report = run(json!({"version": 1, "scenes": [
            {"id": "a", "actors": {"hero": before}},
            {"id": "b", "actors": {"hero": after}}
        ]}));
        let inventory = find(&report, "b", "hero", "inventory");
        assert_eq!(inventory.status, "conflict");
        assert_eq!(inventory.code, "lost_object");
    }

    #[test]
    fn declared_loss_is_a_declared_transition_never_a_verified_render() {
        let report = run(json!({"version": 1, "scenes": [
            {"id": "a", "actors": {"hero": {"character": "alex", "wardrobe": "black", "inventory": ["card"]}}},
            {"id": "b", "actors": {"hero": {"character": "alex", "wardrobe": "black", "inventory": [], "transitions": {"inventory": "lost the card in the crowd"}}}}
        ]}));
        assert_eq!(
            find(&report, "b", "hero", "inventory").status,
            "declared_transition"
        );
        assert!(report.declared_checks_pass());
        assert!(!report.render_verified);
        assert_eq!(report.evidence_level, "declared");
    }

    #[test]
    fn gained_object_without_transition_is_conflict() {
        let report = run(json!({"version": 1, "scenes": [
            {"id": "a", "actors": {"hero": {"character": "alex", "wardrobe": "black", "inventory": []}}},
            {"id": "b", "actors": {"hero": {"character": "alex", "wardrobe": "black", "inventory": ["key"]}}}
        ]}));
        let inventory = find(&report, "b", "hero", "inventory");
        assert_eq!(inventory.status, "conflict");
        assert_eq!(inventory.code, "unexplained_gain");
    }

    #[test]
    fn declared_flashback_is_intentional_not_conflict() {
        let mut past = hero("grey");
        past["location"] = json!([5, 0, 0]);
        let report = run(json!({"version": 1, "scenes": [
            {"id": "a", "world": {"start": 0, "end": 100}, "actors": {"hero": hero("black")}},
            {"id": "b", "world": {"start": 100, "end": 200}, "actors": {"hero": hero("black")}},
            {"id": "c", "world": {"start": 20, "end": 80}, "cut": {"kind": "flashback", "reason": "remembered station"}, "actors": {"hero": past}}
        ]}));
        let world = find(&report, "c", "", "world");
        assert_eq!(world.status, "intentional_discontinuity");
        assert_eq!(
            find(&report, "c", "hero", "wardrobe").status,
            "intentional_discontinuity"
        );
        assert_eq!(
            find(&report, "c", "hero", "location").status,
            "intentional_discontinuity"
        );
        assert!(!report.has_conflict());
        assert!(report.declared_checks_pass());
        assert!(!report.render_verified);
    }

    #[test]
    fn undeclared_backward_world_time_is_invalid_temporal_order() {
        let report = run(json!({"version": 1, "scenes": [
            {"id": "a", "world": {"start": 100, "end": 200}, "actors": {"hero": hero("black")}},
            {"id": "b", "world": {"start": 20, "end": 80}, "actors": {"hero": hero("grey")}}
        ]}));
        let world = find(&report, "b", "", "world");
        assert_eq!(world.status, "conflict");
        assert_eq!(world.code, "invalid_temporal_order");
        assert_eq!(find(&report, "b", "hero", "wardrobe").status, "conflict");
    }

    #[test]
    fn overlapping_world_time_is_conflict() {
        let report = run(json!({"version": 1, "scenes": [
            {"id": "a", "world": {"start": 0, "end": 100}, "actors": {"hero": hero("black")}},
            {"id": "b", "world": {"start": 50, "end": 150}, "actors": {"hero": hero("black")}}
        ]}));
        let world = find(&report, "b", "", "world");
        assert_eq!(world.status, "conflict");
        assert_eq!(world.code, "invalid_temporal_order");
    }

    #[test]
    fn montage_overlap_is_conflict_even_with_intentional_cut() {
        let report = run(json!({"version": 1, "scenes": [
            {"id": "a", "montage": {"start": 0, "end": 100}, "actors": {"hero": hero("black")}},
            {"id": "b", "montage": {"start": 50, "end": 150}, "cut": {"kind": "time_skip", "reason": "later"}, "actors": {"hero": hero("black")}}
        ]}));
        let montage = find(&report, "b", "", "montage");
        assert_eq!(montage.status, "conflict");
        assert_eq!(montage.code, "invalid_temporal_order");
    }

    #[test]
    fn forward_world_time_is_consistent() {
        let report = run(json!({"version": 1, "scenes": [
            {"id": "a", "world": {"start": 0, "end": 100}, "montage": {"start": 0, "end": 100}, "actors": {"hero": hero("black")}},
            {"id": "b", "world": {"start": 250, "end": 350}, "montage": {"start": 100, "end": 200}, "actors": {"hero": hero("black")}}
        ]}));
        assert_eq!(find(&report, "b", "", "world").status, "consistent");
        assert_eq!(find(&report, "b", "", "montage").status, "consistent");
        assert!(report.declared_checks_pass());
    }

    #[test]
    fn teleportation_without_transition_is_conflict() {
        let mut moved = hero("black");
        moved["location"] = json!([50, 0, 0]);
        let report = run(json!({"version": 1, "scenes": [
            {"id": "a", "world": {"start": 0, "end": 100}, "actors": {"hero": hero("black")}},
            {"id": "b", "world": {"start": 100, "end": 200}, "actors": {"hero": moved}}
        ]}));
        let location = find(&report, "b", "hero", "location");
        assert_eq!(location.status, "conflict");
        assert_eq!(location.code, "teleportation");
    }

    #[test]
    fn teleportation_with_declared_transition_is_declared() {
        let mut moved = hero("black");
        moved["location"] = json!([50, 0, 0]);
        moved["transitions"] = json!({"location": "walked across the station"});
        let report = run(json!({"version": 1, "scenes": [
            {"id": "a", "actors": {"hero": hero("black")}},
            {"id": "b", "actors": {"hero": moved}}
        ]}));
        assert_eq!(
            find(&report, "b", "hero", "location").status,
            "declared_transition"
        );
        assert!(report.declared_checks_pass());
        assert!(!report.render_verified);
    }

    #[test]
    fn intentional_discontinuity_explains_state_change() {
        let mut changed = hero("white");
        changed["location"] = json!([30, 0, 0]);
        let report = run(json!({"version": 1, "scenes": [
            {"id": "a", "actors": {"hero": hero("black")}},
            {"id": "b", "cut": {"kind": "discontinuity", "reason": "a new day"}, "actors": {"hero": changed}}
        ]}));
        assert_eq!(
            find(&report, "b", "hero", "wardrobe").status,
            "intentional_discontinuity"
        );
        assert_eq!(
            find(&report, "b", "hero", "location").status,
            "intentional_discontinuity"
        );
        assert!(!report.has_conflict());
    }

    #[test]
    fn missing_state_is_unknown_and_never_verified() {
        let report = run(json!({"version": 1, "scenes": [
            {"id": "a", "actors": {"hero": hero("black")}},
            {"id": "b", "actors": {"hero": {"character": "alex", "inventory": ["card"], "location": [0, 0, 0]}}}
        ]}));
        let wardrobe = find(&report, "b", "hero", "wardrobe");
        assert_eq!(wardrobe.status, "unknown");
        assert_eq!(wardrobe.code, "missing_state");
        assert!(report.has_unknown());
        assert!(!report.declared_checks_pass());
        assert!(!report.render_verified);
    }

    #[test]
    fn catalog_references_are_validated() {
        let catalog = catalog();
        let accepted = timeline(json!({"version": 1, "scenes": [
            {"id": "a", "environment": "station", "actors": {"hero": hero("black")}}
        ]}));
        let report =
            evaluate_with_context(&OperationContext::unlimited(), &accepted, Some(&catalog))
                .unwrap();
        assert!(report.catalog_validated);
        assert!(report.declared_checks_pass());
        for (label, value) in [
            (
                "character",
                json!({"version": 1, "scenes": [{"id": "a", "actors": {"hero": {"character": "ghost", "inventory": []}}}]}),
            ),
            (
                "prop",
                json!({"version": 1, "scenes": [{"id": "a", "actors": {"hero": {"character": "alex", "inventory": ["ghost"]}}}]}),
            ),
            (
                "environment",
                json!({"version": 1, "scenes": [{"id": "a", "environment": "moon", "actors": {"hero": {"character": "alex", "inventory": []}}}]}),
            ),
        ] {
            let error = evaluate_with_context(
                &OperationContext::unlimited(),
                &timeline(value),
                Some(&catalog),
            )
            .unwrap_err();
            assert_eq!(error.code, UNKNOWN_REFERENCE, "{label}: {error}");
        }
    }

    #[test]
    fn references_without_catalog_are_never_catalog_validated() {
        let report = run(json!({"version": 1, "scenes": [
            {"id": "a", "actors": {"hero": hero("black")}}
        ]}));
        assert!(!report.catalog_validated);
        assert!(!report.render_verified);
    }

    #[test]
    fn cancelled_operation_aborts_without_diagnostics() {
        let token = CancellationToken::new();
        token.cancel();
        let ctx = OperationContext::with_token(token, 100);
        let error = evaluate_with_context(
            &ctx,
            &timeline(
                json!({"version": 1, "scenes": [{"id": "a", "actors": {"hero": hero("black")}}]}),
            ),
            None,
        )
        .unwrap_err();
        assert_eq!(error.code, OPERATION_CANCELLED);
    }

    #[test]
    fn invalid_transition_and_interval_are_rejected() {
        let recast = timeline(json!({"version": 1, "scenes": [
            {"id": "a", "actors": {"hero": {"character": "alex", "inventory": [], "transitions": {"character": "recast"}}}}
        ]}));
        let error = evaluate(&recast).unwrap_err();
        assert_eq!(error.code, INVALID_TRANSITION);
        let empty = timeline(json!({"version": 1, "scenes": [
            {"id": "a", "world": {"start": 10, "end": 10}, "actors": {}}
        ]}));
        let error = evaluate(&empty).unwrap_err();
        assert_eq!(error.code, INVALID_TIMELINE);
        let first_cut = timeline(json!({"version": 1, "scenes": [
            {"id": "a", "cut": {"kind": "flashback", "reason": "opening"}, "actors": {}}
        ]}));
        let error = evaluate(&first_cut).unwrap_err();
        assert_eq!(error.code, INVALID_TIMELINE);
    }
}
