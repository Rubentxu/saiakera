//! Command adapter shared by the CLI and the example binary.
//!
//! All cinematic decision logic lives in the library modules
//! [`crate::cinematic_composition`] (typed domain, pure compose)
//! and [`crate::cinematic_catalog`] (folder layout and resolver);
//! this file only wires arguments to them, plus the pre-existing
//! proposal and continuity delegations, unchanged.
use serde_json::Value;
use std::collections::BTreeSet;
use std::error::Error;
use std::path::{Path, PathBuf};

type Result<T> = std::result::Result<T, Box<dyn Error>>;

fn read<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T> {
    let bytes = crate::cinematic_composition::read_document_bytes(path)?;
    Ok(crate::cinematic_composition::parse_document(&bytes)?)
}

fn impact_flags(
    args: &[std::ffi::OsString],
) -> Result<(
    crate::cinematic_context::ImpactScope,
    crate::cinematic_context::ImpactOptions,
)> {
    use crate::cinematic_context::{ImpactOptions, ImpactScope};
    let mut scope = ImpactScope::Project;
    let mut options = ImpactOptions::default();
    // SAI-064 minimal adapter edit: scope/option rejections carry
    // the core's stable `invalid_scope` code (the same code the
    // MCP impact mirror returns), instead of a bare string.
    let invalid_scope = |message: String| -> Box<dyn Error> {
        Box::new(crate::cinematic_context::ContextError {
            code: crate::cinematic_context::INVALID_SCOPE,
            message,
        })
    };
    let ids = |text: &str| -> Result<BTreeSet<String>> {
        let mut set = BTreeSet::new();
        for id in text.split(',') {
            if id.is_empty() {
                return Err(invalid_scope("scope ids must be non-empty".to_string()));
            }
            set.insert(id.to_owned());
        }
        Ok(set)
    };
    for arg in args {
        let text = arg.to_str().ok_or("impact flags must be UTF-8")?;
        if let Some(value) = text.strip_prefix("--scope=") {
            scope = if value == "project" {
                ImpactScope::Project
            } else if let Some(list) = value.strip_prefix("instances:") {
                ImpactScope::Instances(ids(list)?)
            } else if let Some(list) = value.strip_prefix("shots:") {
                ImpactScope::Shots(ids(list)?)
            } else {
                return Err(invalid_scope(format!("unknown impact scope: {value}")));
            };
        } else if let Some(value) = text.strip_prefix("--max-depth=") {
            options.max_depth = value
                .parse()
                .map_err(|_| invalid_scope(format!("invalid --max-depth value: {value}")))?;
        } else if let Some(value) = text.strip_prefix("--max-nodes=") {
            options.max_nodes = value
                .parse()
                .map_err(|_| invalid_scope(format!("invalid --max-nodes value: {value}")))?;
        } else {
            return Err(invalid_scope(format!("unknown impact flag: {text}")));
        }
    }
    Ok((scope, options))
}

/// Help for `cinematic --help` (SAI-096 P3): every dispatchable form.
pub const CINEMATIC_HELP: &str = "\
saiakera cinematic --help
usage:
  cinematic PROJECT.json COMPOSITION.json OUTPUT.json
  cinematic --context PROJECT.json COMPOSITION.json
  cinematic --impact PROJECT.json COMPOSITION.json TARGET [--scope=project|instances:ID,...|shots:ID,...] [--max-depth=N] [--max-nodes=N]
  cinematic --catalog-folder DIR COMPOSITION.json OUTPUT.json
  cinematic --continuity TIMELINE.json
  cinematic --propose BEFORE.json AFTER.json INTENT
  cinematic --preview-proposal CURRENT.json PROPOSAL.json
  cinematic --reverse-proposal PROPOSAL.json
  cinematic --academy DIR
";

pub fn run(args: &[std::ffi::OsString]) -> Result<bool> {
    if args.len() == 1 && matches!(args[0].to_str(), Some("--help" | "-h" | "help")) {
        print!("{CINEMATIC_HELP}");
        return Ok(true);
    }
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
        // Read-only preview (SAI-063); never writes or approves a document.
        let ctx = crate::operation::OperationContext::with_default_budget();
        let candidate = crate::creative_proposal::candidate(&current, &proposal, None, &ctx)?;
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
        // Revision-bound project context (SAI-061): scene,
        // instances, referenced resources, provenance and exact
        // coverage, derived on demand from the two documents.
        // Missing references are reported inside the report,
        // never silently dropped.
        let ctx = crate::operation::OperationContext::with_default_budget();
        let project = crate::cinematic_composition::load_catalog(&PathBuf::from(&args[1]), &ctx)?;
        let composition =
            crate::cinematic_composition::load_composition(&PathBuf::from(&args[2]), &ctx)?;
        let report = crate::cinematic_context::build_context(&project, &composition, &ctx)?;
        println!("{}", serde_json::to_string_pretty(&report)?);
        return Ok(true);
    }
    if args.len() >= 4 && args[0] == "--impact" {
        // Scoped impact query (SAI-061) over the same derived
        // graph: TARGET is a qualified `kind:id` (or a bare id
        // carried by exactly one node); optional flags are
        // --scope=project|instances:ID,...|shots:ID,...,
        // --max-depth=N and --max-nodes=N.
        let ctx = crate::operation::OperationContext::with_default_budget();
        let project = crate::cinematic_composition::load_catalog(&PathBuf::from(&args[1]), &ctx)?;
        let composition =
            crate::cinematic_composition::load_composition(&PathBuf::from(&args[2]), &ctx)?;
        let target = args[3]
            .to_str()
            .ok_or("impact target must be UTF-8")?
            .to_owned();
        let (scope, options) = impact_flags(&args[4..])?;
        let report = crate::cinematic_context::impact_for_documents(
            &project,
            &composition,
            &target,
            &scope,
            &options,
            None,
            &ctx,
        )?;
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
        return Err("usage: cinematic PROJECT.json COMPOSITION.json OUTPUT.json, cinematic --context PROJECT.json COMPOSITION.json, cinematic --impact PROJECT.json COMPOSITION.json TARGET [--scope=project|instances:ID,...|shots:ID,...] [--max-depth=N] [--max-nodes=N], cinematic --catalog-folder DIR COMPOSITION.json OUTPUT.json or a documented option".into());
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

    /// SAI-096 P3 (pilot SAI-067): `cinematic --help` printed nothing and
    /// failed usage (exit 1). It now prints the dispatchable forms and
    /// succeeds; the text names every operation the adapter accepts.
    #[test]
    fn sai096_cinematic_help_succeeds_and_lists_every_form() {
        for flag in ["--help", "-h", "help"] {
            let args: Vec<OsString> = vec![flag.into()];
            assert!(run(&args).unwrap(), "{flag} is help, not an error");
        }
        for fragment in [
            "--academy DIR",
            "--context PROJECT.json COMPOSITION.json",
            "--impact PROJECT.json COMPOSITION.json TARGET",
            "[--scope=project|instances:ID,...|shots:ID,...]",
            "[--max-depth=N]",
            "--catalog-folder DIR COMPOSITION.json OUTPUT.json",
            "--continuity TIMELINE.json",
            "--propose BEFORE.json AFTER.json INTENT",
            "--preview-proposal CURRENT.json PROPOSAL.json",
            "--reverse-proposal PROPOSAL.json",
            "PROJECT.json COMPOSITION.json OUTPUT.json",
        ] {
            assert!(
                CINEMATIC_HELP.contains(fragment),
                "cinematic help is missing {fragment}"
            );
        }
        // Help with extra arguments is still a usage error, never a
        // silent success.
        let args: Vec<OsString> = vec!["--help".into(), "extra".into()];
        assert!(run(&args).is_err());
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

    /// SAI-061 wiring: `--context` prints the revision-bound
    /// report and `--impact` answers a qualified query; a bare
    /// ambiguous target and an exceeded node cap are refused
    /// with errors instead of partial results.
    #[test]
    fn cli_context_and_impact_arms() {
        let project = example("docs/examples/action-cinema/project.json").into_os_string();
        let composition =
            example("docs/examples/action-cinema/04-station-duel/solution.composition.json")
                .into_os_string();
        let context_args: Vec<OsString> = vec![
            OsString::from("--context"),
            project.clone(),
            composition.clone(),
        ];
        assert!(run(&context_args).unwrap());

        let impact_args: Vec<OsString> = vec![
            OsString::from("--impact"),
            project.clone(),
            composition.clone(),
            OsString::from("character:traveller"),
        ];
        assert!(run(&impact_args).unwrap());

        let ambiguous_args: Vec<OsString> = vec![
            OsString::from("--impact"),
            project.clone(),
            composition.clone(),
            OsString::from("traveller"),
        ];
        let error = run(&ambiguous_args).unwrap_err().to_string();
        assert!(error.contains("ambiguous_reference"), "{error}");

        let capped_args: Vec<OsString> = vec![
            OsString::from("--impact"),
            project,
            composition,
            OsString::from("character:traveller"),
            OsString::from("--max-nodes=2"),
        ];
        let error = run(&capped_args).unwrap_err().to_string();
        assert!(error.contains("traversal_bound_exceeded"), "{error}");
    }
}
