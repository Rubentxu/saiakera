//! Local cinematic composition and command adapter shared by CLI and example.
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{collections::{BTreeMap, BTreeSet}, error::Error, fs::File, io::Read, path::{Path, PathBuf}};

type Result<T> = std::result::Result<T, Box<dyn Error>>;
const MAX_BYTES: u64 = 1024 * 1024;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Project {
    version: u32,
    characters: BTreeMap<String, Character>,
    #[serde(default)]
    props: BTreeMap<String, Character>,
    #[serde(default)]
    cameras: BTreeMap<String, crate::modules::Camera>,
}
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Character { size: [f64; 3], description: String }
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Composition {
    rehearsal: Value,
    actors: Vec<Actor>,
    #[serde(default)]
    props: Vec<Actor>,
    #[serde(default)]
    camera_refs: BTreeMap<String, String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Actor { id: String, #[serde(alias = "prop")] character: String, position: [f64; 3], trajectory: Option<Value> }

fn read<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T> {
    let mut bytes = Vec::new();
    File::open(path)?.take(MAX_BYTES + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_BYTES { return Err("document exceeds byte limit".into()); }
    Ok(serde_json::from_slice(&bytes)?)
}

fn compose(project: &Project, composition: Composition) -> Result<Value> {
    if project.version != 1 { return Err("unsupported project version".into()); }
    let mut rehearsal = composition.rehearsal;
    let instances = rehearsal.pointer_mut("/scene/instances")
        .and_then(Value::as_array_mut).ok_or("missing scene instances")?;
    let mut ids = BTreeSet::new();
    for instance in instances.iter() {
        let id = instance.get("id").and_then(Value::as_str).ok_or("missing instance id")?;
        if !ids.insert(id.to_owned()) { return Err(format!("duplicate instance: {id}").into()); }
    }
    for (actor, catalog) in composition.actors.into_iter().map(|a| (a, &project.characters))
        .chain(composition.props.into_iter().map(|a| (a, &project.props))) {
        if actor.id.is_empty() || !ids.insert(actor.id.clone()) { return Err(format!("invalid or duplicate actor: {}", actor.id).into()); }
        let character = catalog.get(&actor.character)
            .ok_or_else(|| format!("unknown character: {}", actor.character))?;
        if character.size.iter().any(|v| !v.is_finite() || *v <= 0.0) ||
            actor.position.iter().any(|v| !v.is_finite()) { return Err("invalid actor geometry".into()); }
        let mut instance = serde_json::json!({"id": actor.id, "form":"box", "size":character.size, "position":actor.position});
        if let Some(trajectory) = actor.trajectory { instance["trajectory"] = trajectory; }
        instances.push(instance);
    }
    if !composition.camera_refs.is_empty() {
        let cameras = rehearsal.get_mut("cameras").and_then(Value::as_array_mut)
            .ok_or("missing rehearsal cameras")?;
        for (shot, reference) in composition.camera_refs {
            let camera = project.cameras.get(&reference)
                .ok_or_else(|| format!("unknown camera: {reference}"))?;
            let entry = cameras.iter_mut().find(|entry| entry.get("id").and_then(Value::as_str) == Some(shot.as_str()))
                .ok_or_else(|| format!("unknown camera shot: {shot}"))?;
            if entry.get("camera").is_some() { return Err(format!("camera override is ambiguous: {shot}").into()); }
            entry["camera"] = serde_json::to_value(camera)?;
        }
    }
    // Existing engine remains the authority for rehearsal semantics.
    let typed: crate::modules::rehearsal::Rehearsal = serde_json::from_value(rehearsal.clone())?;
    typed.validate()?;
    Ok(rehearsal)
}

pub fn run(args: &[std::ffi::OsString]) -> Result<bool> {
    if args.len() == 2 && args[0] == "--academy" {
        let count = crate::academy::export(&PathBuf::from(&args[1]))?;
        println!("{}", serde_json::json!({"files":count,"validation":"not_run"}));
        return Ok(true);
    }
    if args.len() == 4 && args[0] == "--propose" {
        let before = read::<Value>(&PathBuf::from(&args[1]))?;
        let after = read::<Value>(&PathBuf::from(&args[2]))?;
        let intent = args[3].to_str().ok_or("intent must be UTF-8")?.to_owned();
        let proposal = crate::creative_proposal::propose(before, after, intent)?;
        println!("{}", serde_json::to_string_pretty(&proposal)?);
        return Ok(true);
    }
    if args.len() == 3 && args[0] == "--preview-proposal" {
        let current = read::<Value>(&PathBuf::from(&args[1]))?;
        let proposal = read::<crate::creative_proposal::Proposal>(&PathBuf::from(&args[2]))?;
        // Read-only preview; never writes or approves a document.
        let candidate = crate::creative_proposal::candidate(&current, &proposal, false)?;
        println!("{}", serde_json::to_string_pretty(&candidate)?);
        return Ok(true);
    }
    if args.len() == 2 && args[0] == "--reverse-proposal" {
        let proposal = read::<crate::creative_proposal::Proposal>(&PathBuf::from(&args[1]))?;
        println!("{}", serde_json::to_string_pretty(&crate::creative_proposal::reverse(&proposal)?)?);
        return Ok(true);
    }
    if args.len() == 2 && args[0] == "--continuity" {
        let timeline = read::<crate::narrative_continuity::Timeline>(&PathBuf::from(&args[1]))?;
        let diagnostics = crate::narrative_continuity::evaluate(&timeline)?;
        let conflict = diagnostics.iter().any(|d| d.status == "conflict");
        println!("{}", serde_json::to_string_pretty(&serde_json::json!({
            "scope":"declared_narrative_state", "diagnostics":diagnostics,
            "conflict":conflict, "visual_validation":"not_run"
        }))?);
        return Ok(!conflict);
    }
    if args.len() == 3 && args[0] == "--context" {
        let project = read::<Project>(&PathBuf::from(&args[1]))?;
        let composition = read::<Composition>(&PathBuf::from(&args[2]))?;
        let characters: BTreeMap<_, _> = composition.actors.iter().map(|a| {
            (a.character.clone(), project.characters.get(&a.character))
        }).collect();
        let props: BTreeMap<_, _> = composition.props.iter().map(|a| {
            (a.character.clone(), project.props.get(&a.character))
        }).collect();
        let cameras: BTreeMap<_, _> = composition.camera_refs.iter().map(|(shot, id)| {
            (shot.clone(), serde_json::json!({"reference":id,"definition":project.cameras.get(id)}))
        }).collect();
        let report = serde_json::json!({"status":"declared","characters":characters,"props":props,"cameras":cameras,
            "narrative_state":"unknown","validation":"not_run"});
        println!("{}", serde_json::to_string_pretty(&report)?);
        return Ok(true);
    }
    if args.len() != 3 || args[0].to_string_lossy().starts_with("--") { return Err("usage: cinematic PROJECT.json COMPOSITION.json OUTPUT.json or a documented option".into()); }
    let project = read::<Project>(&PathBuf::from(&args[0]))?;
    let composition = read::<Composition>(&PathBuf::from(&args[1]))?;
    let result = compose(&project, composition)?;
    let bytes = serde_json::to_vec_pretty(&result)?;
    if bytes.len() as u64 > MAX_BYTES { return Err("compiled document exceeds byte limit".into()); }
    crate::publish::publish_bytes(&PathBuf::from(&args[2]), &bytes)?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn academy_compositions_match_originals() {
        let project: Project = serde_json::from_str(include_str!("../docs/examples/action-cinema/project.json")).unwrap();
        let cases = [
            (include_str!("../docs/examples/action-cinema/02-time-study/starter.composition.json"), include_str!("../docs/examples/action-cinema/02-time-study/starter.json")),
            (include_str!("../docs/examples/action-cinema/02-time-study/solution.composition.json"), include_str!("../docs/examples/action-cinema/02-time-study/solution.json")),
            (include_str!("../docs/examples/action-cinema/03-dojo-continuity/starter.composition.json"), include_str!("../docs/examples/action-cinema/03-dojo-continuity/starter.json")),
            (include_str!("../docs/examples/action-cinema/03-dojo-continuity/solution.composition.json"), include_str!("../docs/examples/action-cinema/03-dojo-continuity/solution.json")),
            (include_str!("../docs/examples/action-cinema/04-station-duel/starter.composition.json"), include_str!("../docs/examples/action-cinema/04-station-duel/starter.json")),
            (include_str!("../docs/examples/action-cinema/04-station-duel/solution.composition.json"), include_str!("../docs/examples/action-cinema/04-station-duel/solution.json")),
            (include_str!("../docs/examples/action-cinema/05-road-chase/starter.composition.json"), include_str!("../docs/examples/action-cinema/05-road-chase/starter.json")),
            (include_str!("../docs/examples/action-cinema/05-road-chase/solution.composition.json"), include_str!("../docs/examples/action-cinema/05-road-chase/solution.json")),
        ];
        for (input, original) in cases {
            let compiled = compose(&project, serde_json::from_str(input).unwrap()).unwrap();
            let canonical = |value: Value| {
                let mut typed: crate::modules::rehearsal::Rehearsal = serde_json::from_value(value).unwrap();
                typed.validate().unwrap();
                typed.scene.instances.sort_by(|a, b| a.id.cmp(&b.id));
                serde_json::to_value(typed).unwrap()
            };
            assert_eq!(canonical(compiled), canonical(serde_json::from_str(original).unwrap()));
        }
    }
    #[test]
    fn rejects_unknown_character() {
        let project = Project { version: 1, characters: BTreeMap::new(), props: BTreeMap::new(), cameras: BTreeMap::new() };
        let composition = Composition { rehearsal: serde_json::json!({"scene":{"instances":[]}}),
            actors: vec![Actor { id:"actor".into(), character:"missing".into(), position:[0.0;3], trajectory:None }], props:vec![], camera_refs:BTreeMap::new() };
        assert!(compose(&project, composition).unwrap_err().to_string().contains("unknown character"));
    }
    #[test]
    fn rejects_duplicate_actor() {
        let project = Project { version: 1, characters: BTreeMap::new(), props: BTreeMap::new(), cameras: BTreeMap::new() };
        let composition = Composition { rehearsal: serde_json::json!({"scene":{"instances":[{"id":"actor"}]}}),
            actors: vec![Actor { id:"actor".into(), character:"missing".into(), position:[0.0;3], trajectory:None }], props:vec![], camera_refs:BTreeMap::new() };
        assert!(compose(&project, composition).unwrap_err().to_string().contains("duplicate actor"));
    }
}
