//! Declared narrative continuity, independent of rendering and inference.
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Timeline {
    pub version: u32,
    pub scenes: Vec<SceneState>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SceneState {
    pub id: String,
    pub actors: BTreeMap<String, ActorState>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ActorState {
    pub character: String,
    pub wardrobe: Option<String>,
    pub inventory: Option<BTreeSet<String>>,
    #[serde(default)]
    pub transitions: BTreeMap<String, String>,
}

#[derive(Debug, Serialize)]
pub struct Diagnostic {
    pub scene: String,
    pub previous_scene: String,
    pub actor: String,
    pub field: &'static str,
    pub status: &'static str,
    pub previous: serde_json::Value,
    pub current: serde_json::Value,
    pub reason: Option<String>,
}

pub fn evaluate(timeline: &Timeline) -> Result<Vec<Diagnostic>, String> {
    if timeline.version != 1 { return Err("unsupported timeline version".into()); }
    let mut scene_ids = BTreeSet::new();
    let mut last: BTreeMap<&str, (&str, &ActorState)> = BTreeMap::new();
    let mut diagnostics = Vec::new();
    for scene in &timeline.scenes {
        if scene.id.is_empty() || !scene_ids.insert(scene.id.as_str()) {
            return Err(format!("invalid or duplicate scene: {}", scene.id));
        }
        for (actor, state) in &scene.actors {
            if actor.is_empty() || state.character.is_empty() { return Err("empty actor or character identity".into()); }
            for (field, reason) in &state.transitions {
                if !matches!(field.as_str(), "wardrobe" | "inventory") || reason.trim().is_empty() {
                    return Err(format!("invalid transition: {field}"));
                }
            }
            if let Some((previous_scene, previous)) = last.get(actor.as_str()).copied() {
                let fields = [
                    ("character", serde_json::json!(previous.character), serde_json::json!(state.character)),
                    ("wardrobe", serde_json::json!(previous.wardrobe), serde_json::json!(state.wardrobe)),
                    ("inventory", serde_json::json!(previous.inventory), serde_json::json!(state.inventory)),
                ];
                for (field, before, after) in fields {
                    let reason = state.transitions.get(field).cloned();
                    let status = if before.is_null() || after.is_null() { "unknown" }
                        else if before == after { "consistent" }
                        else if reason.is_some() { "declared_transition" }
                        else { "conflict" };
                    diagnostics.push(Diagnostic { scene: scene.id.clone(), previous_scene: previous_scene.into(),
                        actor: actor.clone(), field, status, previous: before, current: after, reason });
                }
            }
            last.insert(actor, (&scene.id, state));
        }
    }
    Ok(diagnostics)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn report(second: serde_json::Value) -> Vec<Diagnostic> {
        let timeline = serde_json::from_value(serde_json::json!({"version":1,"scenes":[
            {"id":"a","actors":{"hero":{"character":"alex","wardrobe":"black","inventory":["card"]}}},
            {"id":"b","actors":{"hero":second}}
        ]})).unwrap();
        evaluate(&timeline).unwrap()
    }
    #[test]
    fn detects_unexplained_change() {
        let r = report(serde_json::json!({"character":"alex","wardrobe":"grey","inventory":[]}));
        assert_eq!(r[1].status,"conflict");
        assert_eq!(r[2].status,"conflict");
    }
    #[test]
    fn separates_unknown_and_declared_transition() {
        let r = report(serde_json::json!({"character":"alex","inventory":[],"transitions":{"inventory":"lost card"}}));
        assert_eq!(r[1].status,"unknown");
        assert_eq!(r[2].status,"declared_transition");
    }
    #[test]
    fn identity_change_is_conflict() {
        let r = report(serde_json::json!({"character":"other","wardrobe":"black","inventory":["card"]}));
        assert_eq!(r[0].status,"conflict");
    }
}
