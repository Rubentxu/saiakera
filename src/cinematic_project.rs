//! Command adapter shared by the CLI and the example binary.
//!
//! All cinematic decision logic lives in the library modules
//! [`crate::cinematic_composition`] (typed domain, pure compose)
//! and [`crate::cinematic_catalog`] (folder layout and resolver);
//! this file only wires arguments to them, plus the pre-existing
//! proposal and continuity delegations, unchanged.
use serde_json::Value;
use std::collections::BTreeMap;
use std::error::Error;
use std::path::{Path, PathBuf};

type Result<T> = std::result::Result<T, Box<dyn Error>>;

fn read<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T> {
    let bytes = crate::cinematic_composition::read_document_bytes(path)?;
    Ok(crate::cinematic_composition::parse_document(&bytes)?)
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
        let ctx = crate::operation::OperationContext::with_default_budget();
        let project = crate::cinematic_composition::load_catalog(&PathBuf::from(&args[1]), &ctx)?;
        let composition =
            crate::cinematic_composition::load_composition(&PathBuf::from(&args[2]), &ctx)?;
        let characters: BTreeMap<_, _> = composition
            .actors
            .iter()
            .map(|a| {
                (
                    a.character.as_str().to_owned(),
                    project.characters.get(a.character.as_str()),
                )
            })
            .collect();
        let props: BTreeMap<_, _> = composition
            .props
            .iter()
            .map(|a| {
                (
                    a.prop.as_str().to_owned(),
                    project.props.get(a.prop.as_str()),
                )
            })
            .collect();
        let vehicles: BTreeMap<_, _> = composition
            .vehicles
            .iter()
            .map(|a| {
                (
                    a.vehicle.as_str().to_owned(),
                    project.vehicles.get(a.vehicle.as_str()),
                )
            })
            .collect();
        let mut actions: BTreeMap<String, Option<&crate::cinematic_composition::ActionDef>> =
            BTreeMap::new();
        for reference in composition
            .actors
            .iter()
            .filter_map(|a| a.action.as_ref())
            .chain(composition.props.iter().filter_map(|a| a.action.as_ref()))
            .chain(
                composition
                    .vehicles
                    .iter()
                    .filter_map(|a| a.action.as_ref()),
            )
        {
            actions
                .entry(reference.as_str().to_owned())
                .or_insert_with(|| project.actions.get(reference.as_str()));
        }
        let cameras: BTreeMap<_, _> = composition
            .camera_refs
            .iter()
            .map(|(shot, id)| {
                (
                    shot.clone(),
                    serde_json::json!({
                        "reference": id.as_str(),
                        "definition": project.cameras.get(id.as_str())
                    }),
                )
            })
            .collect();
        let environment = composition.environment.as_ref().map(|reference| {
            serde_json::json!({
                "reference": reference.as_str(),
                "definition": project.environments.get(reference.as_str())
            })
        });
        let report = serde_json::json!({
            "status": "declared",
            "characters": characters,
            "props": props,
            "vehicles": vehicles,
            "actions": actions,
            "cameras": cameras,
            "environment": environment,
            "visual_intent": composition.visual_intent,
            "narrative_state": "unknown",
            "validation": "not_run"
        });
        println!("{}", serde_json::to_string_pretty(&report)?);
        return Ok(true);
    }
    if args.len() == 4 && args[0] == "--catalog-folder" {
        let ctx = crate::operation::OperationContext::with_default_budget();
        let catalog = crate::cinematic_catalog::FolderCatalogResolver::new(PathBuf::from(&args[1]))
            .load(&ctx)?;
        let composition =
            crate::cinematic_composition::load_composition(&PathBuf::from(&args[2]), &ctx)?;
        let result =
            crate::cinematic_composition::compose_with_context(&catalog, &composition, &ctx)?;
        let bytes = crate::cinematic_composition::compiled_bytes(&result)?;
        crate::publish::publish_bytes(&PathBuf::from(&args[3]), &bytes)?;
        return Ok(true);
    }
    if args.len() != 3 || args[0].to_string_lossy().starts_with("--") {
        return Err("usage: cinematic PROJECT.json COMPOSITION.json OUTPUT.json, cinematic --catalog-folder DIR COMPOSITION.json OUTPUT.json or a documented option".into());
    }
    let ctx = crate::operation::OperationContext::with_default_budget();
    let project = crate::cinematic_composition::load_catalog(&PathBuf::from(&args[0]), &ctx)?;
    let composition =
        crate::cinematic_composition::load_composition(&PathBuf::from(&args[1]), &ctx)?;
    let result = crate::cinematic_composition::compose_with_context(&project, &composition, &ctx)?;
    let bytes = crate::cinematic_composition::compiled_bytes(&result)?;
    crate::publish::publish_bytes(&PathBuf::from(&args[2]), &bytes)?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsString;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn temp_dir(name: &str) -> PathBuf {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let base = std::env::var_os("CARGO_TARGET_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("target"));
        let dir = base.join(format!(
            "test-sai060-{name}-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::SeqCst)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    struct Cleanup(PathBuf);

    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn example(relative: &str) -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(relative)
    }

    fn instance_id_order(path: &Path) -> String {
        let value: serde_json::Value =
            serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
        let typed: crate::modules::rehearsal::Rehearsal = serde_json::from_value(value).unwrap();
        typed.validate().unwrap();
        typed
            .scene
            .instances
            .iter()
            .map(|instance| instance.id.as_str())
            .collect::<Vec<_>>()
            .join(",")
    }

    #[test]
    fn cli_compiles_legacy_station_in_declaration_order() {
        let dir = temp_dir("cli-compile");
        let _cleanup = Cleanup(dir.clone());
        let output = dir.join("station.json");
        let args: Vec<OsString> = vec![
            example("docs/examples/action-cinema/project.json").into_os_string(),
            example("docs/examples/action-cinema/04-station-duel/solution.composition.json")
                .into_os_string(),
            output.clone().into_os_string(),
        ];
        assert!(run(&args).unwrap());
        assert_eq!(instance_id_order(&output), "traveller,rival,column");
    }

    #[test]
    fn cli_compiles_from_folder_catalog() {
        let dir = temp_dir("cli-folder");
        let _cleanup = Cleanup(dir.clone());
        let root = dir.join("catalog");
        let project: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(example("docs/examples/action-cinema/project.json")).unwrap(),
        )
        .unwrap();
        for (subdir, key) in [
            ("characters", "characters"),
            ("props", "props"),
            ("cameras", "cameras"),
        ] {
            for (id, definition) in project[key].as_object().unwrap() {
                let file = root.join(subdir).join(format!("{id}.json"));
                std::fs::create_dir_all(file.parent().unwrap()).unwrap();
                std::fs::write(&file, serde_json::to_string_pretty(definition).unwrap()).unwrap();
            }
        }
        let output = dir.join("station.json");
        let args: Vec<OsString> = vec![
            OsString::from("--catalog-folder"),
            root.into_os_string(),
            example("docs/examples/action-cinema/04-station-duel/solution.composition.json")
                .into_os_string(),
            output.clone().into_os_string(),
        ];
        assert!(run(&args).unwrap());
        assert_eq!(instance_id_order(&output), "traveller,rival,column");
    }
}
