//! Narrow CLI adapter for the `media` ComfyUI family (SAI-263).
//!
//! This module owns only the command surface: argument parsing for
//! the `media` subcommands (doctor, image, catalog, prompt,
//! blueprint, deps, recipe, install, update, models, profiles and
//! package), the bounded readers they need, and dispatch. All
//! domain logic stays in the library (`saiakera::media_comfy`,
//! `saiakera::media_recipe`, `saiakera::media_deps`,
//! `saiakera::media_install`, `saiakera::media_update`,
//! `saiakera::media_models` and `saiakera::media_package`);
//! nothing here reimplements it. The single entry point for the
//! binary is [`run_media`]; the shared cross-family helpers
//! (`emit`, `usage_error`, `today_utc_yyyy_mm_dd`, `job_amount`)
//! remain at the binary root. `media_config_from` is also
//! `pub(crate)` because `job submit`/`job run` resume the comfy
//! backend through the same door.

use super::{emit, job_amount, today_utc_yyyy_mm_dd, usage_error};
use saiakera::budget;
use saiakera::operation::OperationContext;
use serde_json::json;
use std::error::Error;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// SAI-225: headless ComfyUI images over `saiakera::media_comfy`
/// and the existing job store. `doctor` probes the adopted
/// loopback endpoint read-only (findings are data, exit 0);
/// `image` submits and executes one image intention with the
/// store's quota, idempotency and grants, publishing the
/// verified artifact, its jobs receipt and comfy evidence.
/// SAI-227 adds `catalog search|describe`: the same adopted
/// endpoint's node/model catalog as one bounded page or one
/// card under its catalog revision, read-only. SAI-228 adds
/// `prompt validate`: one composed graph validated against
/// that authoritative revision without executing anything,
/// and `--workflow=-` stdin graphs for `image`. SAI-229 adds
/// `blueprint import|compose`: API/visual documents imported
/// separately with sources preserved and supported subgraphs
/// expanded, and two fragments composed through explicit
/// named ports under stable remapped ids. SAI-230 adds
/// `deps plan|lock`: node mapping delegated to comfy-cli
/// `deps-in-workflow` (compared with the catalog) and
/// Python resolution delegated to `uv`, captured as an
/// aggregate runtime lock referencing the native lock by
/// digest; incompatible pins refuse as attributed
/// conflicts and no active environment is mutated.
/// SAI-231 adds `recipe describe|plan|run`: a versioned
/// media recipe over the same capability — typed descriptor
/// with readiness, a declarative digest-bound plan compiled
/// from typed inputs, and gated execution through the same
/// job store (stale, model-missing and paid-unauthorized
/// plans refuse before the store is touched).
/// The store project identity derives from the canonical
/// directory exactly as in `run_job`, so `job status` and
/// `job cancel` see media jobs too. Reports go to stdout
/// (0 success; 1 usage or rejected operation with the stable
/// error code; never 2, except doctor findings which are 0).
pub(crate) fn media_config_from(
    endpoint: Option<String>,
    timeout_ms: Option<u64>,
    poll_ms: Option<u64>,
    poll_timeout_ms: Option<u64>,
) -> Result<saiakera::media_comfy::ComfyConfig, Box<dyn Error>> {
    let endpoint = match endpoint {
        Some(text) => text,
        None => match std::env::var(saiakera::media_comfy::ENDPOINT_ENV) {
            Ok(text) if !text.trim().is_empty() => text.trim().to_string(),
            _ => saiakera::media_comfy::DEFAULT_ENDPOINT.to_string(),
        },
    };
    Ok(saiakera::media_comfy::ComfyConfig::with_timeouts(
        &endpoint,
        Duration::from_millis(timeout_ms.unwrap_or(10_000)),
        Duration::from_millis(poll_ms.unwrap_or(250)),
        Duration::from_millis(poll_timeout_ms.unwrap_or(900_000)),
    )?)
}

/// SAI-229 blueprint snapshot resolution: `--catalog=FILE`
/// builds one from the served `/object_info` text in that
/// file (document order included), `--catalog=none` imports
/// snapshot-less (requirements stay `unknown`), and no flag
/// fetches one live from the adopted endpoint (GET probes
/// only, exactly like `media prompt validate`).
fn media_blueprint_snapshot(
    catalog: Option<String>,
    config: &saiakera::media_comfy::ComfyConfig,
) -> Result<Option<saiakera::media_comfy::ComfyCatalogSnapshot>, Box<dyn Error>> {
    match catalog {
        Some(text) if text == "none" => Ok(None),
        Some(path) => {
            let text = fs::read_to_string(&path).map_err(|e| {
                usage_error(
                    format!("media blueprint --catalog {path} cannot be read: {e}"),
                    "media",
                )
            })?;
            Ok(Some(
                saiakera::media_comfy::ComfyCatalogSnapshot::from_object_info_text(&text)?,
            ))
        }
        None => Ok(Some(saiakera::media_comfy::fetch_catalog_snapshot(config)?)),
    }
}

/// SAI-231 recipe snapshot resolution: `--catalog=FILE`
/// builds one from the served `/object_info` text in that
/// file, `--catalog=none` stays snapshot-less (readiness and
/// requirements stay `unknown`), and no flag fetches one live
/// from the adopted endpoint (GET probes only, exactly like
/// `media blueprint`).
fn media_recipe_snapshot(
    catalog: Option<String>,
    config: &saiakera::media_comfy::ComfyConfig,
) -> Result<Option<saiakera::media_comfy::ComfyCatalogSnapshot>, Box<dyn Error>> {
    match catalog {
        Some(text) if text == "none" => Ok(None),
        Some(path) => {
            let text = fs::read_to_string(&path).map_err(|e| {
                usage_error(
                    format!("media recipe --catalog {path} cannot be read: {e}"),
                    "media",
                )
            })?;
            Ok(Some(
                saiakera::media_comfy::ComfyCatalogSnapshot::from_object_info_text(&text)?,
            ))
        }
        None => Ok(Some(saiakera::media_comfy::fetch_catalog_snapshot(config)?)),
    }
}

/// SAI-231: the descriptor one `--recipe=ID` names (default
/// the shipped portrait recipe); an unknown id is the stable
/// `comfy_recipe_unknown` refusal, never a silent substitution.
fn media_recipe_by_id(
    id: Option<String>,
) -> Result<saiakera::media_recipe::MediaRecipeDescriptor, Box<dyn Error>> {
    let id = id.unwrap_or_else(|| saiakera::media_recipe::PORTRAIT_RECIPE_ID.to_string());
    saiakera::media_recipe::recipe_by_id(&id).ok_or_else(|| {
        Box::new(saiakera::jobs::JobError {
            code: saiakera::media_recipe::COMFY_RECIPE_UNKNOWN,
            message: format!(
                "recipe \"{id}\" is not shipped by this build; shipped recipes: {}",
                saiakera::media_recipe::media_recipes()
                    .iter()
                    .map(|recipe| recipe.recipe_id.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            path: Some("recipe".to_string()),
        }) as Box<dyn Error>
    })
}

/// SAI-230: declared requirements for one `media deps`
/// workflow file. The SAI-229 blueprint import derives
/// them (with the snapshot when `--catalog` was given);
/// when import refuses the document (for example
/// frontend-only behavior deps mapping does not need),
/// the raw node types are carried as `unknown`
/// requirements and the refusal is named — never
/// upgraded to observed.
fn media_deps_requirements(
    path: &Path,
    snapshot: Option<&saiakera::media_comfy::ComfyCatalogSnapshot>,
) -> Result<saiakera::media_comfy::ComfyGraphRequirements, Box<dyn Error>> {
    let bytes = fs::read(path).map_err(|e| {
        usage_error(
            format!("media deps workflow {} cannot be read: {e}", path.display()),
            "media",
        )
    })?;
    if bytes.len() > 4 * 1024 * 1024 {
        return Err(usage_error(
            format!(
                "media deps workflow {} is {} bytes, over the 4 MiB bound",
                path.display(),
                bytes.len()
            ),
            "media",
        ));
    }
    let doc: serde_json::Value = serde_json::from_slice(&bytes).map_err(|e| {
        usage_error(
            format!("media deps workflow {} is not JSON: {e}", path.display()),
            "media",
        )
    })?;
    let imported = if doc.get("nodes").is_some() {
        saiakera::media_comfy::import_visual_workflow(&doc, snapshot, None)
    } else {
        saiakera::media_comfy::import_api_prompt(&doc, snapshot, None)
    };
    match imported {
        Ok(blueprint) => Ok(blueprint.requirements),
        Err(error) => {
            let code = error.code().to_string();
            let mut nodes = Vec::new();
            if let Some(list) = doc.get("nodes").and_then(serde_json::Value::as_array) {
                for (index, node) in list.iter().enumerate() {
                    if let Some(class_type) = node.get("type").and_then(serde_json::Value::as_str)
                        && !class_type.is_empty()
                    {
                        let node_id = match node.get("id") {
                            Some(serde_json::Value::String(text)) => text.clone(),
                            Some(serde_json::Value::Number(number)) => number.to_string(),
                            _ => index.to_string(),
                        };
                        nodes.push(saiakera::media_comfy::ComfyGraphNodeRequirement {
                            node_id,
                            class_type: class_type.to_string(),
                            python_module: None,
                            status: "unknown".to_string(),
                        });
                    }
                }
            } else if let Some(map) = doc.as_object() {
                for (node_id, node) in map {
                    if let Some(class_type) =
                        node.get("class_type").and_then(serde_json::Value::as_str)
                        && !class_type.is_empty()
                    {
                        nodes.push(saiakera::media_comfy::ComfyGraphNodeRequirement {
                            node_id: node_id.clone(),
                            class_type: class_type.to_string(),
                            python_module: None,
                            status: "unknown".to_string(),
                        });
                    }
                }
            }
            Ok(saiakera::media_comfy::ComfyGraphRequirements {
                schema: saiakera::media_comfy::COMFY_GRAPH_REQUIREMENTS_SCHEMA.to_string(),
                catalog_revision: snapshot
                    .map(|s| s.revision().to_string())
                    .unwrap_or_default(),
                nodes,
                node_packages: Vec::new(),
                models: vec![saiakera::media_comfy::ComfyGraphModelRequirement {
                    name: None,
                    status: "unknown".to_string(),
                    detail: format!(
                        "model requirements unresolved: blueprint import refused ({code})"
                    ),
                }],
                unresolved: vec![format!(
                    "blueprint import refused ({code}); raw node types only, statuses unknown"
                )],
            })
        }
    }
}

pub(crate) fn run_media(args: &[String]) -> Result<bool, Box<dyn Error>> {
    use saiakera::media_comfy::{ComfyImageMaterial, ImageParams};
    const USAGE: &str = "Usage: media doctor [--endpoint=URL] [--timeout-ms=N] | media image STORE --prompt=TEXT [--negative=TEXT] [--model=NAME] [--seed=N] [--steps=N] [--cfg=N] [--width=N] [--height=N] [--workflow=FILE|-] --idempotency-key=K --expires=YYYY-MM-DD [--endpoint=URL] [--quota=AMOUNT:UNIT] [--date=YYYY-MM-DD] [--client=ID] [--cap=AMOUNT:UNIT] [--timeout-ms=N] [--poll-ms=N] [--poll-timeout-ms=N] | media catalog search [--query=TEXT] [--kind=node|model] [--limit=N] [--offset=N] [--expected-revision=HEX] [--required-models=A,B] [--required-nodes=A,B] [--required-node-packages=A,B] [--authorized=A,B] [--endpoint=URL] [--timeout-ms=N] | media catalog describe ID [--expected-revision=HEX] [--required-models=A,B] [--required-nodes=A,B] [--required-node-packages=A,B] [--authorized=A,B] [--endpoint=URL] [--timeout-ms=N] | media prompt validate FILE|- [--expected-revision=HEX] [--endpoint=URL] [--timeout-ms=N] | media blueprint import FILE|- [--kind=api|visual] [--catalog=FILE|none] [--expected-revision=HEX] [--endpoint=URL] [--timeout-ms=N] | media blueprint compose LEFT.json RIGHT.json --names=left,right [--connect=FROMFRAG:FROMPORT>TOFRAG:TONODE.TOINPUT,...] [--catalog=FILE|none] [--expected-revision=HEX] [--endpoint=URL] [--timeout-ms=N] | media deps plan WORKFLOW.json... [--pins=PACK@VERSION,...] [--requirements=REQ,...] [--catalog=FILE|none] [--comfy-cli=PATH] [--uv=PATH] [--workspace=PATH] [--mode=remote|local|cache] [--active-env=DIR] [--model-dir=DIR] [--platform=TEXT] [--python=VER] [--torch=VER] [--timeout-ms=N] | media deps lock WORKFLOW.json... --plan-digest=HEX [--pins=PACK@VERSION,...] [--requirements=REQ,...] [--catalog=FILE|none] [--comfy-cli=PATH] [--uv=PATH] [--workspace=PATH] [--mode=remote|local|cache] [--active-env=DIR] [--model-dir=DIR] [--platform=TEXT] [--python=VER] [--torch=VER] [--timeout-ms=N] | media recipe describe [--recipe=ID] [--catalog=FILE|none] [--model=NAME] [--authorized=A,B] [--endpoint=URL] [--timeout-ms=N] | media recipe plan --prompt=TEXT --model=NAME [--recipe=ID] [--negative=TEXT] [--seed=N] [--steps=N] [--cfg=N] [--width=N] [--height=N] [--catalog=FILE|none] [--expected-revision=HEX] [--authorized=A,B] [--runtime-lock-digest=HEX] [--endpoint=URL] [--timeout-ms=N] | media recipe run PLAN.json STORE --idempotency-key=K --expires=YYYY-MM-DD [--catalog=FILE|none] [--authorized=A,B] [--endpoint=URL] [--quota=AMOUNT:UNIT] [--date=YYYY-MM-DD] [--client=ID] [--cap=AMOUNT:UNIT] [--timeout-ms=N] [--poll-ms=N] [--poll-timeout-ms=N] | media install plan [--cache=DIR] [--comfy-cli=PATH] [--uv=PATH] [--download-budget=N] [--disk-budget=N] [--timeout-ms=N] | media install apply --plan-digest=HEX --maintenance-grant [--cache=DIR] [--comfy-cli=PATH] [--uv=PATH] [--download-budget=N] [--disk-budget=N] [--timeout-ms=N] [--date=YYYY-MM-DD] | media install status [--cache=DIR] | media install rollback [--to=HEX] --maintenance-grant [--cache=DIR] [--date=YYYY-MM-DD] | media update plan [--cache=DIR] [--comfy-cli=PATH] [--uv=PATH] [--download-budget=N] [--disk-budget=N] | media update apply --plan-digest=HEX --maintenance-grant [--cache=DIR] [--comfy-cli=PATH] [--uv=PATH] [--download-budget=N] [--disk-budget=N] [--model-profile=ID --model-workspace=DIR] [--timeout-ms=N] [--date=YYYY-MM-DD] | media update rollback [--to=HEX] --maintenance-grant [--cache=DIR] [--model-profile=ID --model-workspace=DIR] [--date=YYYY-MM-DD] | media update reconcile --maintenance-grant [--cache=DIR] [--date=YYYY-MM-DD] | media models plan --cache=DIR --file=NAME --role=ROLE --blake3=HEX [--size=N] --license=TEXT [--license-accepted] --source-file=PATH|--source=URL --download-budget=N | media models download --plan-digest=HEX --maintenance-grant --cache=DIR --file=NAME --role=ROLE --blake3=HEX [--size=N] --license=TEXT --license-accepted --source-file=PATH|--source=URL --download-budget=N [--date=YYYY-MM-DD] | media models register-external --path=FILE --role=ROLE --license=TEXT --license-accepted [--blake3=HEX] --maintenance-grant [--cache=DIR] [--date=YYYY-MM-DD] | media models bind --profile=ID --blake3=HEX [--role=ROLE] --maintenance-grant [--cache=DIR] | media models unbind --profile=ID --blake3=HEX --maintenance-grant [--cache=DIR] | media models map --profile=ID --workspace=DIR --maintenance-grant [--cache=DIR] | media models status [--cache=DIR] | media models gc --dry-run [--cache=DIR] [--projects=DIR,...] [--job-stores=DIR,...] [--date=YYYY-MM-DD] | media models gc --apply --plan-digest=HEX --maintenance-grant [--cache=DIR] [--projects=DIR,...] [--job-stores=DIR,...] [--date=YYYY-MM-DD] | media profiles resolve --profile-file=FILE [--cache=DIR] [--runtime-lock=FILE] [--catalog=FILE|none] | media profiles save --profile-file=FILE --maintenance-grant [--cache=DIR] [--date=YYYY-MM-DD] | media profiles rollback --profile=ID --to=VERSION --maintenance-grant [--cache=DIR] [--date=YYYY-MM-DD] | media profiles active --profile=ID [--cache=DIR] | media package validate DIR | media package preview DIR [--catalog=FILE|none]. Try saiakera help";
    let first = args.first().map(String::as_str).unwrap_or_default();
    let (sub, rest): (String, &[String]) = if first == "catalog"
        || first == "prompt"
        || first == "blueprint"
        || first == "deps"
        || first == "install"
        || first == "models"
        || first == "profiles"
        || first == "recipe"
        || first == "package"
        || first == "update"
    {
        let nested = args.get(1).map(String::as_str).unwrap_or_default();
        (format!("{first} {nested}"), &args[args.len().min(2)..])
    } else {
        (first.to_string(), &args[args.len().min(1)..])
    };
    let sub = sub.as_str();
    let mut positional: Vec<String> = Vec::new();
    let mut flags: std::collections::HashMap<String, String> = std::collections::HashMap::new();
    let mut i = 0;
    while i < rest.len() {
        let arg = &rest[i];
        let (name, inline) = match arg.split_once('=') {
            Some((n, v)) if n.starts_with("--") => (n.to_string(), Some(v.to_string())),
            _ => (arg.clone(), None),
        };
        let known = matches!(
            name.as_str(),
            "--prompt"
                | "--negative"
                | "--model"
                | "--seed"
                | "--steps"
                | "--cfg"
                | "--width"
                | "--height"
                | "--workflow"
                | "--endpoint"
                | "--idempotency-key"
                | "--expires"
                | "--quota"
                | "--cap"
                | "--fecha"
                | "--date"
                | "--cliente"
                | "--client"
                | "--timeout-ms"
                | "--poll-ms"
                | "--poll-timeout-ms"
                | "--query"
                | "--kind"
                | "--limit"
                | "--tope"
                | "--offset"
                | "--expected-revision"
                | "--required-models"
                | "--required-nodes"
                | "--required-node-packages"
                | "--authorized"
                | "--catalog"
                | "--names"
                | "--connect"
                | "--pins"
                | "--requirements"
                | "--comfy-cli"
                | "--uv"
                | "--workspace"
                | "--mode"
                | "--active-env"
                | "--model-dir"
                | "--platform"
                | "--python"
                | "--torch"
                | "--plan-digest"
                | "--recipe"
                | "--runtime-lock-digest"
                | "--maintenance-grant"
                | "--cache"
                | "--download-budget"
                | "--disk-budget"
                | "--to"
                | "--file"
                | "--role"
                | "--blake3"
                | "--size"
                | "--license"
                | "--license-accepted"
                | "--source"
                | "--source-file"
                | "--profile"
                | "--path"
                | "--projects"
                | "--job-stores"
                | "--dry-run"
                | "--apply"
                | "--profile-file"
                | "--runtime-lock"
        );
        if name.starts_with("--") {
            if !known {
                return Err(usage_error(
                    format!("media {sub} does not admit {name}; try saiakera help"),
                    "media",
                ));
            }
            let value = if matches!(
                name.as_str(),
                "--maintenance-grant" | "--license-accepted" | "--dry-run" | "--apply"
            ) && inline.is_none()
            {
                "true".to_string()
            } else {
                match inline {
                    Some(v) => v,
                    None => {
                        i += 1;
                        rest.get(i).cloned().unwrap_or_default()
                    }
                }
            };
            if value.is_empty() || flags.insert(name.clone(), value).is_some() {
                return Err(usage_error(USAGE.to_string(), "media"));
            }
        } else {
            positional.push(arg.clone());
        }
        i += 1;
    }
    let get =
        |names: &[&str]| -> Option<String> { names.iter().find_map(|n| flags.get(*n).cloned()) };
    let usage = || usage_error(USAGE.to_string(), "media");
    let parse_u64 = |flag: &str| -> Result<Option<u64>, Box<dyn Error>> {
        match get(&[flag]) {
            None => Ok(None),
            Some(text) => text
                .trim()
                .parse()
                .map(Some)
                .map_err(|_| usage_error(format!("media {sub} {flag} is invalid"), "media")),
        }
    };
    let config = media_config_from(
        get(&["--endpoint"]),
        parse_u64("--timeout-ms")?,
        parse_u64("--poll-ms")?,
        parse_u64("--poll-timeout-ms")?,
    )?;
    match sub {
        "doctor" => {
            if !positional.is_empty() {
                return Err(usage());
            }
            emit(saiakera::media_comfy::doctor(&config))?;
            Ok(true)
        }
        "image" => {
            if positional.len() != 1 {
                return Err(usage());
            }
            let prompt = get(&["--prompt"]).ok_or_else(|| {
                usage_error("media image requires --prompt=TEXT".to_string(), "media")
            })?;
            let key = get(&["--idempotency-key"]).ok_or_else(|| {
                usage_error(
                    "media image requires --idempotency-key=K".to_string(),
                    "media",
                )
            })?;
            let expires = get(&["--expires"]).ok_or_else(|| {
                usage_error(
                    "media image requires --expires=YYYY-MM-DD".to_string(),
                    "media",
                )
            })?;
            let parse_or = |flag: &str, default: u64| -> Result<u64, Box<dyn Error>> {
                Ok(parse_u64(flag)?.unwrap_or(default))
            };
            // SAI-245: refuse the exact bound, not the u32 edge —
            // 65536 must meet the same seed diagnostic as 2^53+1
            // and u64::MAX, before the workflow is even read.
            let seed_value = parse_or("--seed", 42)?;
            if seed_value > u64::from(u16::MAX) {
                return Err(usage_error(
                    "media image --seed must fit 0..=65535 (v1 generative seed field)".to_string(),
                    "media",
                ));
            }
            let seed = u32::try_from(seed_value).expect("seed bounded to 0..=65535 above");
            let to_u16 = |value: u64, flag: &str| -> Result<u16, Box<dyn Error>> {
                u16::try_from(value)
                    .map_err(|_| usage_error(format!("media {flag} is out of range"), "media"))
            };
            let params = ImageParams {
                seed,
                steps: u32::try_from(parse_or("--steps", 20)?).map_err(|_| {
                    usage_error("media image --steps is out of range".to_string(), "media")
                })?,
                width: to_u16(parse_or("--width", 512)?, "--width")?,
                height: to_u16(parse_or("--height", 512)?, "--height")?,
            };
            let cfg: f64 = match get(&["--cfg"]) {
                None => 7.0,
                Some(text) => text.trim().parse().map_err(|_| {
                    usage_error("media image --cfg is invalid".to_string(), "media")
                })?,
            };
            let workflow = match get(&["--workflow"]) {
                None => saiakera::media_comfy::builtin_workflow(),
                // SAI-228: `--workflow=-` reads the bounded
                // graph document from stdin (the `compare -`
                // pattern), so a composed graph submits
                // without a scratch file.
                Some(path) if path == "-" => {
                    saiakera::media_comfy::load_workflow_reader(std::io::stdin())?
                }
                Some(path) => saiakera::media_comfy::load_workflow_file(Path::new(&path))?,
            };
            let material = ComfyImageMaterial {
                workflow,
                prompt,
                negative_prompt: get(&["--negative"]).unwrap_or_default(),
                model: get(&["--model"]).unwrap_or_default(),
                cfg,
            };
            let cap = match get(&["--cap"]) {
                Some(text) => job_amount(&text, "--cap")?,
                None => saiakera::jobs::default_cap(),
            };
            let quota = match get(&["--quota"]) {
                Some(text) => job_amount(&text, "--quota")?,
                None => budget::Amount {
                    amount_value: 1,
                    unit: cap.unit.clone(),
                },
            };
            let path = Path::new(&positional[0]);
            fs::create_dir_all(path)?;
            let canonical = fs::canonicalize(path)?;
            let project = format!(
                "project-{}",
                &blake3::hash(canonical.to_string_lossy().as_bytes())
                    .to_hex()
                    .as_str()[..32]
            );
            let store = saiakera::jobs::JobStore::open(path, project, cap)?;
            let client_id =
                get(&["--cliente", "--client"]).unwrap_or_else(|| "local-owner".to_string());
            let date = get(&["--fecha", "--date"]).unwrap_or_else(today_utc_yyyy_mm_dd);
            let grant = saiakera::jobs::JobGrant::owner(client_id);
            let ctx = OperationContext::with_default_budget();
            let mut hook = |_: saiakera::jobs::ExecPoint| Ok(());
            let outcome = saiakera::media_comfy::submit_and_execute(
                &store, &grant, &date, &material, params, quota, &expires, &key, config, &ctx,
                &mut hook,
            )?;
            emit(json!({
                "job": outcome.executed.view,
                "receipt": outcome.executed.receipt,
                "handle": outcome.executed.handle,
                "rendered": outcome.executed.rendered,
                "created": outcome.created,
                "comfy": outcome.evidence,
            }))?;
            Ok(true)
        }
        "prompt validate" => {
            // SAI-228: one bounded graph document (file or
            // stdin `-`) validated against the adopted
            // endpoint's authoritative catalog revision. The
            // report is data (exit 0, `valid` flag inside,
            // like the doctor); a stale revision, an absent
            // or oversized catalog and a malformed document
            // are structured errors. Nothing is submitted.
            let forbidden = [
                "--prompt",
                "--negative",
                "--model",
                "--seed",
                "--steps",
                "--cfg",
                "--width",
                "--height",
                "--workflow",
                "--idempotency-key",
                "--expires",
                "--quota",
                "--cap",
                "--poll-ms",
                "--poll-timeout-ms",
                "--query",
                "--kind",
                "--limit",
                "--tope",
                "--offset",
                "--required-models",
                "--required-nodes",
                "--required-node-packages",
                "--authorized",
            ];
            if positional.len() != 1 || forbidden.iter().any(|flag| flags.contains_key(*flag)) {
                return Err(usage());
            }
            let graph = if positional[0] == "-" {
                saiakera::media_comfy::load_workflow_reader(std::io::stdin())?
            } else {
                saiakera::media_comfy::load_workflow_file(Path::new(&positional[0]))?
            };
            let expected = flags.get("--expected-revision").cloned();
            emit(saiakera::media_comfy::validate_prompt_catalog(
                &config,
                &graph,
                expected.as_deref(),
            )?)?;
            Ok(true)
        }
        "blueprint import" | "blueprint compose" => {
            // SAI-229: import one API/visual document (file or
            // stdin `-`) into a preserved-source blueprint, or
            // compose two imported blueprint files through
            // explicit named ports. Refusals are structured
            // blueprint diagnostics on stderr (exit 1); success
            // is the record as data on stdout. Nothing submits.
            let forbidden = [
                "--prompt",
                "--negative",
                "--model",
                "--seed",
                "--steps",
                "--cfg",
                "--width",
                "--height",
                "--workflow",
                "--idempotency-key",
                "--expires",
                "--quota",
                "--cap",
                "--poll-ms",
                "--poll-timeout-ms",
                "--query",
                "--limit",
                "--tope",
                "--offset",
                "--required-models",
                "--required-nodes",
                "--required-node-packages",
                "--authorized",
                "--fecha",
                "--date",
                "--cliente",
                "--client",
            ];
            if forbidden.iter().any(|flag| flags.contains_key(*flag)) {
                return Err(usage());
            }
            let expected = flags.get("--expected-revision").cloned();
            let snapshot = media_blueprint_snapshot(flags.get("--catalog").cloned(), &config)?;
            let load_doc = |path: &str| -> Result<serde_json::Value, Box<dyn Error>> {
                if path == "-" {
                    Ok(saiakera::media_comfy::load_workflow_reader(
                        std::io::stdin(),
                    )?)
                } else {
                    Ok(saiakera::media_comfy::load_workflow_file(Path::new(path))?)
                }
            };
            if sub == "blueprint import" {
                if positional.len() != 1
                    || flags.contains_key("--names")
                    || flags.contains_key("--connect")
                {
                    return Err(usage());
                }
                let doc = load_doc(&positional[0])?;
                let visual = match flags.get("--kind").map(String::as_str) {
                    Some("api") => false,
                    Some("visual") => true,
                    Some(other) => {
                        return Err(usage_error(
                            format!(
                                "media blueprint import --kind={other} is invalid (expected api or visual)"
                            ),
                            "media",
                        ));
                    }
                    None => doc
                        .get("nodes")
                        .and_then(serde_json::Value::as_array)
                        .is_some(),
                };
                let blueprint = if visual {
                    saiakera::media_comfy::import_visual_workflow(
                        &doc,
                        snapshot.as_ref(),
                        expected.as_deref(),
                    )?
                } else {
                    saiakera::media_comfy::import_api_prompt(
                        &doc,
                        snapshot.as_ref(),
                        expected.as_deref(),
                    )?
                };
                emit(blueprint)?;
            } else {
                if positional.len() != 2 || flags.contains_key("--kind") {
                    return Err(usage());
                }
                let names_text = flags.get("--names").ok_or_else(|| {
                    usage_error(
                        "media blueprint compose requires --names=left,right".to_string(),
                        "media",
                    )
                })?;
                let names: Vec<&str> = names_text.split(',').collect();
                if names.len() != 2 || names.iter().any(|name| name.is_empty()) {
                    return Err(usage_error(
                        "media blueprint compose --names must spell exactly two fragment names"
                            .to_string(),
                        "media",
                    ));
                }
                let mut connections: Vec<saiakera::media_comfy::ComfyBlueprintConnection> =
                    Vec::new();
                if let Some(list) = flags.get("--connect") {
                    for entry in list.split(',').filter(|entry| !entry.is_empty()) {
                        let parse_fail = || {
                            usage_error(
                                format!(
                                    "media blueprint compose --connect entry {entry:?} is not FROMFRAG:FROMPORT>TOFRAG:TONODE.TOINPUT"
                                ),
                                "media",
                            )
                        };
                        let (from, to) = entry.split_once('>').ok_or_else(parse_fail)?;
                        let (from_fragment, from_port) =
                            from.split_once(':').ok_or_else(parse_fail)?;
                        let (to_fragment, target) = to.split_once(':').ok_or_else(parse_fail)?;
                        let (to_node_id, to_input) =
                            target.rsplit_once('.').ok_or_else(parse_fail)?;
                        connections.push(saiakera::media_comfy::ComfyBlueprintConnection {
                            from_fragment: from_fragment.to_string(),
                            from_port: from_port.to_string(),
                            to_fragment: to_fragment.to_string(),
                            to_node_id: to_node_id.to_string(),
                            to_input: to_input.to_string(),
                        });
                    }
                }
                let mut blueprints: Vec<saiakera::media_comfy::ComfyBlueprint> = Vec::new();
                for path in &positional {
                    let doc = load_doc(path)?;
                    if doc.get("schema").and_then(serde_json::Value::as_str)
                        != Some(saiakera::media_comfy::COMFY_BLUEPRINT_SCHEMA)
                    {
                        return Err(Box::new(saiakera::media_comfy::ComfyBlueprintError {
                            diagnostics: vec![saiakera::media_comfy::ComfyBlueprintDiagnostic {
                                code: saiakera::media_comfy::COMFY_BLUEPRINT_INVALID_SOURCE
                                    .to_string(),
                                severity: "error".to_string(),
                                node_id: None,
                                field: Some("schema".to_string()),
                                message: format!(
                                    "{path} is not a saiakera.comfy-blueprint.v1 record; import it first with media blueprint import"
                                ),
                            }],
                        }));
                    }
                    blueprints.push(serde_json::from_value(doc).map_err(|e| {
                        usage_error(
                            format!("media blueprint compose {path} does not decode: {e}"),
                            "media",
                        )
                    })?);
                }
                let composed = saiakera::media_comfy::compose_blueprints(
                    names[0],
                    &blueprints[0],
                    names[1],
                    &blueprints[1],
                    &connections,
                    snapshot.as_ref(),
                    expected.as_deref(),
                )?;
                emit(composed)?;
            }
            Ok(true)
        }
        "deps plan" | "deps lock" => {
            // SAI-230: delegate node mapping to comfy-cli
            // `deps-in-workflow` and Python resolution to
            // `uv`. `plan` is data (ready/conflict/
            // degraded, exit 0); `lock` discharges a
            // reviewed plan digest or refuses with its
            // stable code (exit 1). No catalog flag means
            // no catalog comparison (unlike blueprint's
            // live fetch): dependency planning is a local
            // tooling surface and must not need a server.
            let forbidden = [
                "--prompt",
                "--negative",
                "--model",
                "--seed",
                "--steps",
                "--cfg",
                "--width",
                "--height",
                "--workflow",
                "--idempotency-key",
                "--expires",
                "--quota",
                "--cap",
                "--poll-ms",
                "--poll-timeout-ms",
                "--query",
                "--limit",
                "--tope",
                "--offset",
                "--required-models",
                "--required-nodes",
                "--required-node-packages",
                "--authorized",
                "--expected-revision",
                "--kind",
                "--names",
                "--connect",
                "--endpoint",
                "--fecha",
                "--date",
                "--cliente",
                "--client",
            ];
            if forbidden.iter().any(|flag| flags.contains_key(*flag)) {
                return Err(usage());
            }
            if positional.is_empty() {
                return Err(usage());
            }
            if sub == "deps plan" && flags.contains_key("--plan-digest") {
                return Err(usage());
            }
            let snapshot = match flags.get("--catalog") {
                None => None,
                Some(text) if text == "none" => None,
                Some(path) => {
                    let text = fs::read_to_string(path).map_err(|e| {
                        usage_error(
                            format!("media deps --catalog {path} cannot be read: {e}"),
                            "media",
                        )
                    })?;
                    Some(saiakera::media_comfy::ComfyCatalogSnapshot::from_object_info_text(&text)?)
                }
            };
            let csv_list = |flag: &str| -> Vec<String> {
                match flags.get(flag) {
                    None => Vec::new(),
                    Some(text) => text
                        .split(',')
                        .map(str::trim)
                        .filter(|entry| !entry.is_empty())
                        .map(str::to_string)
                        .collect(),
                }
            };
            let mut pins: Vec<saiakera::media_deps::NodePackPin> = Vec::new();
            for entry in csv_list("--pins") {
                let Some((pack, version)) = entry.rsplit_once('@') else {
                    return Err(usage_error(
                        format!("media deps --pins entry {entry:?} is not PACK@VERSION"),
                        "media",
                    ));
                };
                if pack.trim().is_empty() || version.trim().is_empty() {
                    return Err(usage_error(
                        format!("media deps --pins entry {entry:?} is not PACK@VERSION"),
                        "media",
                    ));
                }
                pins.push(saiakera::media_deps::NodePackPin {
                    pack: pack.trim().to_string(),
                    version: version.trim().to_string(),
                });
            }
            let mut sources: Vec<saiakera::media_deps::WorkflowDepSource> = Vec::new();
            let mut seen_profiles: std::collections::BTreeSet<String> =
                std::collections::BTreeSet::new();
            for path_text in &positional {
                let path = Path::new(path_text);
                let profile_id = path
                    .file_stem()
                    .map(|stem| stem.to_string_lossy().into_owned())
                    .unwrap_or_default();
                if profile_id.is_empty() || !seen_profiles.insert(profile_id.clone()) {
                    return Err(usage_error(
                        format!(
                            "media deps workflow {path_text:?} does not name a unique profile id (file stem)"
                        ),
                        "media",
                    ));
                }
                let requirements = media_deps_requirements(path, snapshot.as_ref())?;
                sources.push(saiakera::media_deps::WorkflowDepSource {
                    profile_id,
                    workflow_path: path.to_path_buf(),
                    requirements: Some(requirements),
                    node_pins: pins.clone(),
                    python_requirements: Vec::new(),
                });
            }
            let mut toolchain = saiakera::media_deps::DepsToolchain::from_path_dirs(&[]);
            if let Some(path) = flags.get("--comfy-cli") {
                toolchain.comfy_cli = Some(PathBuf::from(path));
            }
            if let Some(path) = flags.get("--uv") {
                toolchain.uv = Some(PathBuf::from(path));
            }
            if let Some(path) = flags.get("--workspace") {
                toolchain.workspace = Some(PathBuf::from(path));
            }
            if let Some(mode) = flags.get("--mode") {
                toolchain.mode = mode.clone();
            }
            if let Some(ms) = parse_u64("--timeout-ms")? {
                if ms == 0 {
                    return Err(usage_error(
                        "media deps --timeout-ms must be positive".to_string(),
                        "media",
                    ));
                }
                toolchain.timeout = Duration::from_millis(ms.min(600_000));
            }
            let request = saiakera::media_deps::ComfyDepsRequest {
                sources,
                python_requirements: csv_list("--requirements"),
                active_env_dir: flags.get("--active-env").map(PathBuf::from),
                model_dir: flags.get("--model-dir").map(PathBuf::from),
                platform: flags.get("--platform").cloned().unwrap_or_default(),
                python_version: flags.get("--python").cloned(),
                torch_version: flags.get("--torch").cloned(),
            };
            let plan =
                saiakera::media_deps::plan_comfy_deps(&request, &toolchain, snapshot.as_ref())?;
            if sub == "deps plan" {
                emit(plan)?;
            } else {
                let expected = flags.get("--plan-digest").ok_or_else(|| {
                    usage_error(
                        "media deps lock requires --plan-digest=HEX".to_string(),
                        "media",
                    )
                })?;
                if plan.plan_digest != *expected {
                    return Err(Box::new(saiakera::jobs::JobError {
                        code: saiakera::media_deps::COMFY_DEPS_STALE_PLAN,
                        message: format!(
                            "plan digest {expected} does not match the current plan {}; re-run media deps plan and review the new digest before capturing",
                            plan.plan_digest
                        ),
                        path: None,
                    }));
                }
                let lock = saiakera::media_deps::capture_runtime_lock(
                    &request,
                    &toolchain,
                    snapshot.as_ref(),
                    &plan,
                )?;
                emit(lock)?;
            }
            Ok(true)
        }
        "package validate" | "package preview" => {
            // SAI-240: one reusable creative package for a
            // clean agent consumer. `validate` runs the
            // offline digest/license/binding checks over one
            // package directory (bounded walk, script keys
            // refused, no embedded assets, runtime honestly
            // not_observed); `preview` additionally compiles
            // the package's typed preview request through
            // SAI-231 (execution not_run). Neither probes a
            // server, installs anything or runs a script:
            // provisioning stays the typed `media install`
            // (SAI-232) / `media deps lock` (SAI-230) routes.
            if positional.len() != 1 {
                return Err(usage());
            }
            let dir = Path::new(&positional[0]);
            if sub == "package validate" {
                if !flags.is_empty() {
                    return Err(usage());
                }
                emit(saiakera::media_package::validate_package_dir(dir)?)?;
            } else {
                if flags.keys().any(|flag| flag.as_str() != "--catalog") {
                    return Err(usage());
                }
                let snapshot = match flags.get("--catalog").map(String::as_str) {
                    None | Some("none") => None,
                    Some(path) => {
                        let text = fs::read_to_string(path).map_err(|e| {
                            usage_error(
                                format!("media package preview --catalog {path} cannot be read: {e}"),
                                "media",
                            )
                        })?;
                        Some(
                            saiakera::media_comfy::ComfyCatalogSnapshot::from_object_info_text(
                                &text,
                            )?,
                        )
                    }
                };
                emit(saiakera::media_package::compile_package_preview(
                    dir,
                    snapshot.as_ref(),
                )?)?;
            }
            Ok(true)
        }
        "recipe describe" | "recipe plan" | "recipe run" => {
            // SAI-231: versioned media recipes over the
            // comfy-image capability. `describe` publishes the
            // typed descriptor with readiness (data, exit 0);
            // `plan` compiles one typed request into the
            // declarative digest-bound plan (data, exit 0;
            // refusals are structured errors, exit 1); `run`
            // re-validates the plan file before opening the
            // job store, so a stale, unauthorized or
            // model-missing refusal writes nothing and submits
            // nothing. The MCP surface publishes describe/plan
            // read-only; this CLI branch is the execution leg.
            let job_flags = [
                "--idempotency-key",
                "--expires",
                "--quota",
                "--cap",
                "--fecha",
                "--date",
                "--cliente",
                "--client",
                "--poll-ms",
                "--poll-timeout-ms",
            ];
            let authoring_flags = [
                "--seed",
                "--steps",
                "--cfg",
                "--width",
                "--height",
                "--workflow",
                "--query",
                "--kind",
                "--limit",
                "--tope",
                "--offset",
                "--required-models",
                "--required-nodes",
                "--required-node-packages",
                "--names",
                "--connect",
                "--pins",
                "--requirements",
                "--comfy-cli",
                "--uv",
                "--workspace",
                "--mode",
                "--active-env",
                "--model-dir",
                "--platform",
                "--python",
                "--torch",
                "--plan-digest",
            ];
            let csv_list = |flag: &str| -> Vec<String> {
                match flags.get(flag) {
                    None => Vec::new(),
                    Some(text) => text
                        .split(',')
                        .map(str::trim)
                        .filter(|entry| !entry.is_empty())
                        .map(str::to_string)
                        .collect(),
                }
            };
            if sub == "recipe describe" {
                let forbidden: Vec<&str> = job_flags
                    .iter()
                    .copied()
                    .chain(authoring_flags)
                    .chain([
                        "--prompt",
                        "--negative",
                        "--expected-revision",
                        "--runtime-lock-digest",
                    ])
                    .collect();
                if !positional.is_empty() || forbidden.iter().any(|flag| flags.contains_key(*flag))
                {
                    return Err(usage());
                }
                let descriptor = media_recipe_by_id(get(&["--recipe"]))?;
                let snapshot = media_recipe_snapshot(flags.get("--catalog").cloned(), &config)?;
                let authorized = csv_list("--authorized");
                emit(saiakera::media_recipe::describe_recipe(
                    &descriptor,
                    snapshot.as_ref(),
                    flags.get("--model").map(String::as_str),
                    &authorized,
                ))?;
            } else if sub == "recipe plan" {
                let forbidden: Vec<&str> = job_flags
                    .iter()
                    .copied()
                    .chain(authoring_flags.iter().copied().filter(|flag| {
                        !matches!(
                            *flag,
                            "--seed" | "--steps" | "--cfg" | "--width" | "--height"
                        )
                    }))
                    .collect();
                if !positional.is_empty() || forbidden.iter().any(|flag| flags.contains_key(*flag))
                {
                    return Err(usage());
                }
                let prompt = get(&["--prompt"]).ok_or_else(|| {
                    usage_error(
                        "media recipe plan requires --prompt=TEXT".to_string(),
                        "media",
                    )
                })?;
                let model = get(&["--model"]).ok_or_else(|| {
                    usage_error(
                        "media recipe plan requires --model=NAME".to_string(),
                        "media",
                    )
                })?;
                let parse_or = |flag: &str, default: u64| -> Result<u64, Box<dyn Error>> {
                    Ok(parse_u64(flag)?.unwrap_or(default))
                };
                let to_u16 = |value: u64, flag: &str| -> Result<u16, Box<dyn Error>> {
                    u16::try_from(value).map_err(|_| {
                        usage_error(format!("media recipe plan {flag} is out of range"), "media")
                    })
                };
                let cfg: f64 = match get(&["--cfg"]) {
                    None => 7.0,
                    Some(text) => text.trim().parse().map_err(|_| {
                        usage_error("media recipe plan --cfg is invalid".to_string(), "media")
                    })?,
                };
                // SAI-245: same exact bound as `media image` —
                // refused at parse, before any compilation.
                let recipe_seed_value = parse_or("--seed", 42)?;
                if recipe_seed_value > u64::from(u16::MAX) {
                    return Err(usage_error(
                        "media recipe plan --seed must fit 0..=65535 (v1 generative seed field)"
                            .to_string(),
                        "media",
                    ));
                }
                let request = saiakera::media_recipe::ComfyRecipeRequest {
                    prompt,
                    negative_prompt: get(&["--negative"]).unwrap_or_default(),
                    model,
                    seed: u32::try_from(recipe_seed_value).expect("seed bounded to 0..=65535 above"),
                    steps: u32::try_from(parse_or("--steps", 20)?).map_err(|_| {
                        usage_error(
                            "media recipe plan --steps is out of range".to_string(),
                            "media",
                        )
                    })?,
                    cfg,
                    width: to_u16(parse_or("--width", 512)?, "--width")?,
                    height: to_u16(parse_or("--height", 512)?, "--height")?,
                    authorized: csv_list("--authorized"),
                    runtime_lock_digest: flags.get("--runtime-lock-digest").cloned(),
                };
                let descriptor = media_recipe_by_id(get(&["--recipe"]))?;
                let snapshot = media_recipe_snapshot(flags.get("--catalog").cloned(), &config)?;
                let expected = flags.get("--expected-revision").cloned();
                emit(saiakera::media_recipe::compile_recipe_plan(
                    &descriptor,
                    &request,
                    snapshot.as_ref(),
                    expected.as_deref(),
                )?)?;
            } else {
                let forbidden: Vec<&str> = authoring_flags
                    .iter()
                    .copied()
                    .chain([
                        "--prompt",
                        "--negative",
                        "--model",
                        "--expected-revision",
                        "--required-models",
                        "--required-nodes",
                        "--required-node-packages",
                        "--runtime-lock-digest",
                        "--recipe",
                    ])
                    .collect();
                if positional.len() != 2 || forbidden.iter().any(|flag| flags.contains_key(*flag)) {
                    return Err(usage());
                }
                let key = get(&["--idempotency-key"]).ok_or_else(|| {
                    usage_error(
                        "media recipe run requires --idempotency-key=K".to_string(),
                        "media",
                    )
                })?;
                let expires = get(&["--expires"]).ok_or_else(|| {
                    usage_error(
                        "media recipe run requires --expires=YYYY-MM-DD".to_string(),
                        "media",
                    )
                })?;
                let plan_bytes = fs::read(&positional[0]).map_err(|e| {
                    usage_error(
                        format!(
                            "media recipe run plan {} cannot be read: {e}",
                            positional[0]
                        ),
                        "media",
                    )
                })?;
                if plan_bytes.len() > 4 * 1024 * 1024 {
                    return Err(usage_error(
                        format!(
                            "media recipe run plan {} is {} bytes, over the 4 MiB bound",
                            positional[0],
                            plan_bytes.len()
                        ),
                        "media",
                    ));
                }
                let plan: saiakera::media_recipe::ComfyRecipePlan =
                    serde_json::from_slice(&plan_bytes).map_err(|e| {
                        usage_error(
                            format!(
                                "media recipe run plan {} does not decode as saiakera.comfy-recipe-plan.v1: {e}",
                                positional[0]
                            ),
                            "media",
                        )
                    })?;
                let descriptor = saiakera::media_recipe::recipe_by_id(&plan.recipe_id)
                    .ok_or_else(|| {
                        Box::new(saiakera::jobs::JobError {
                            code: saiakera::media_recipe::COMFY_RECIPE_UNKNOWN,
                            message: format!(
                                "plan recipe \"{}\" is not shipped by this build; shipped recipes: {}",
                                plan.recipe_id,
                                saiakera::media_recipe::media_recipes()
                                    .iter()
                                    .map(|recipe| recipe.recipe_id.as_str())
                                    .collect::<Vec<_>>()
                                    .join(", ")
                            ),
                            path: Some("recipe_id".to_string()),
                        }) as Box<dyn Error>
                    })?;
                let snapshot = media_recipe_snapshot(flags.get("--catalog").cloned(), &config)?;
                let authorized = csv_list("--authorized");
                // Pre-effect gate: stale, paid-unauthorized,
                // model-missing and invalid plans refuse here,
                // before the store directory is even created.
                saiakera::media_recipe::validate_recipe_plan(
                    &plan,
                    &descriptor,
                    snapshot.as_ref(),
                    &authorized,
                )?;
                let cap = match get(&["--cap"]) {
                    Some(text) => job_amount(&text, "--cap")?,
                    None => saiakera::jobs::default_cap(),
                };
                let quota = match get(&["--quota"]) {
                    Some(text) => job_amount(&text, "--quota")?,
                    None => budget::Amount {
                        amount_value: 1,
                        unit: cap.unit.clone(),
                    },
                };
                let path = Path::new(&positional[1]);
                fs::create_dir_all(path)?;
                let canonical = fs::canonicalize(path)?;
                let project = format!(
                    "project-{}",
                    &blake3::hash(canonical.to_string_lossy().as_bytes())
                        .to_hex()
                        .as_str()[..32]
                );
                let store = saiakera::jobs::JobStore::open(path, project, cap)?;
                let client_id =
                    get(&["--cliente", "--client"]).unwrap_or_else(|| "local-owner".to_string());
                let date = get(&["--fecha", "--date"]).unwrap_or_else(today_utc_yyyy_mm_dd);
                let grant = saiakera::jobs::JobGrant::owner(client_id);
                let ctx = OperationContext::with_default_budget();
                let mut hook = |_: saiakera::jobs::ExecPoint| Ok(());
                let outcome = saiakera::media_recipe::execute_recipe_plan(
                    &plan,
                    &descriptor,
                    snapshot.as_ref(),
                    &authorized,
                    &store,
                    &grant,
                    &date,
                    quota,
                    &expires,
                    &key,
                    config,
                    &ctx,
                    &mut hook,
                )?;
                emit(json!({
                    "recipe": {
                        "schema": saiakera::media_recipe::COMFY_RECIPE_PLAN_SCHEMA,
                        "recipe_id": outcome.recipe_id,
                        "recipe_version": outcome.recipe_version,
                        "capability": outcome.capability,
                        "plan_digest": outcome.plan_digest,
                    },
                    "job": outcome.outcome.executed.view,
                    "receipt": outcome.outcome.executed.receipt,
                    "handle": outcome.outcome.executed.handle,
                    "rendered": outcome.outcome.executed.rendered,
                    "created": outcome.outcome.created,
                    "comfy": outcome.outcome.evidence,
                }))?;
            }
            Ok(true)
        }
        "install plan" | "install apply" | "install status" | "install rollback"
        | "update plan" | "update apply" | "update rollback" | "update reconcile" => {
            // SAI-232: private headless ComfyUI from a
            // pinned plan. plan/status are read-only; apply
            // and rollback are maintenance (explicit grant,
            // reviewed digest) over the store only.
            // SAI-234: managed update over the same store —
            // plan/reconcile gates, staged smoke + capability
            // diff before atomic activation, exact-reference
            // rollback; apply/rollback/reconcile stay on this
            // grant-bound maintenance surface.
            if !positional.is_empty() {
                return Err(usage());
            }
            let mut toolchain = saiakera::media_install::ComfyInstallToolchain::from_path_dirs(&[]);
            if let Some(path) = get(&["--comfy-cli"]) {
                toolchain.comfy_cli = Some(PathBuf::from(path));
            }
            if let Some(path) = get(&["--uv"]) {
                toolchain.uv = Some(PathBuf::from(path));
            }
            let cache_dir =
                saiakera::media_install::comfy_cache_root(flags.get("--cache").map(Path::new));
            let mut request = saiakera::media_install::minimal_install_request(cache_dir.clone());
            if let Some(value) = parse_u64("--download-budget")? {
                request.download_budget_bytes = value;
            }
            if let Some(value) = parse_u64("--disk-budget")? {
                request.disk_budget_bytes = value;
            }
            let grant = if flags
                .get("--maintenance-grant")
                .is_some_and(|value| value == "true" || value == "yes")
            {
                saiakera::jobs::MaintenanceGrant::owner("local-owner")
            } else {
                saiakera::jobs::MaintenanceGrant::read_only("guest")
            };
            let date = get(&["--fecha", "--date"]).unwrap_or_else(today_utc_yyyy_mm_dd);
            let mapping_owned: Option<(String, PathBuf)> =
                match (get(&["--model-profile"]), get(&["--model-workspace"])) {
                    (Some(profile), Some(workspace)) => Some((
                        profile,
                        PathBuf::from(workspace).join("extra_model_paths.yaml"),
                    )),
                    (None, None) => None,
                    _ => {
                        return Err(usage_error(
                            "--model-profile and --model-workspace must be given together".to_string(),
                            "media",
                        ));
                    }
                };
            let mapping_ref = mapping_owned
                .as_ref()
                .map(|(profile, output)| (profile.as_str(), output.as_path()));
            match sub {
                "install plan" => {
                    emit(saiakera::media_install::plan_comfy_install(
                        &request, &toolchain,
                    )?)?;
                }
                "install status" => {
                    emit(saiakera::media_install::comfy_install_status(&cache_dir)?)?;
                }
                "install apply" => {
                    let digest = get(&["--plan-digest"]).ok_or_else(|| {
                        usage_error(
                            "media install apply requires --plan-digest=HEX".to_string(),
                            "media",
                        )
                    })?;
                    let plan = saiakera::media_install::plan_comfy_install(&request, &toolchain)?;
                    let provisioner = match parse_u64("--timeout-ms")? {
                        Some(ms) => saiakera::media_install::ComfyCliProvisioner::with_timeouts(
                            toolchain.comfy_cli.clone().unwrap_or_default(),
                            toolchain.uv.clone().unwrap_or_default(),
                            Duration::from_millis(ms.max(1_000)),
                            saiakera::media_install::DEFAULT_PROBE_TIMEOUT,
                        ),
                        None => saiakera::media_install::ComfyCliProvisioner::new(
                            toolchain.comfy_cli.clone().unwrap_or_default(),
                            toolchain.uv.clone().unwrap_or_default(),
                        ),
                    };
                    emit(saiakera::media_install::install_comfy_runtime(
                        &request,
                        &toolchain,
                        &plan,
                        &digest,
                        &grant,
                        &date,
                        &provisioner,
                    )?)?;
                }
                "update plan" => {
                    emit(saiakera::media_update::plan_comfy_update(
                        &request, &toolchain,
                    )?)?;
                }
                "update reconcile" => {
                    emit(saiakera::media_install::reconcile_comfy_store(
                        &cache_dir, &grant, &date,
                    )?)?;
                }
                "update apply" => {
                    let digest = get(&["--plan-digest"]).ok_or_else(|| {
                        usage_error(
                            "media update apply requires --plan-digest=HEX".to_string(),
                            "media",
                        )
                    })?;
                    let provisioner = match parse_u64("--timeout-ms")? {
                        Some(ms) => saiakera::media_install::ComfyCliProvisioner::with_timeouts(
                            toolchain.comfy_cli.clone().unwrap_or_default(),
                            toolchain.uv.clone().unwrap_or_default(),
                            Duration::from_millis(ms.max(1_000)),
                            saiakera::media_install::DEFAULT_PROBE_TIMEOUT,
                        ),
                        None => saiakera::media_install::ComfyCliProvisioner::new(
                            toolchain.comfy_cli.clone().unwrap_or_default(),
                            toolchain.uv.clone().unwrap_or_default(),
                        ),
                    };
                    let smoke = saiakera::media_update::CatalogRecipeSmoke::portrait();
                    emit(saiakera::media_update::apply_comfy_update(
                        &request,
                        &toolchain,
                        &digest,
                        &grant,
                        &date,
                        &provisioner,
                        &smoke,
                        mapping_ref,
                    )?)?;
                }
                "update rollback" => {
                    emit(saiakera::media_update::rollback_comfy_update(
                        &cache_dir,
                        flags.get("--to").map(String::as_str),
                        &grant,
                        &date,
                        mapping_ref,
                    )?)?;
                }
                _ => {
                    emit(saiakera::media_install::rollback_comfy_install(
                        &cache_dir,
                        flags.get("--to").map(String::as_str),
                        &grant,
                        &date,
                    )?)?;
                }
            }
            Ok(true)
        }
        "profiles resolve" | "profiles save" | "profiles rollback"
        | "profiles active" => {
            // SAI-235: pinned creative model profiles.
            // resolve is read-only and offline (manifest
            // file + private store + optional captured
            // runtime lock file + optional catalog file;
            // no live fetch, no installs, no weight
            // loading); save/rollback are maintenance
            // operations over immutable retained revisions.
            if !positional.is_empty() {
                return Err(usage());
            }
            let cache_dir =
                saiakera::media_install::comfy_cache_root(flags.get("--cache").map(Path::new));
            let grant = if flags
                .get("--maintenance-grant")
                .is_some_and(|value| value == "true" || value == "yes")
            {
                saiakera::jobs::MaintenanceGrant::owner("local-owner")
            } else {
                saiakera::jobs::MaintenanceGrant::read_only("guest")
            };
            let date = get(&["--fecha", "--date"]).unwrap_or_else(today_utc_yyyy_mm_dd);
            let required = |flag: &str| -> Result<String, Box<dyn Error>> {
                get(&[flag]).ok_or_else(|| {
                    usage_error(
                        format!("media {sub} requires {flag}; try saiakera help"),
                        "media",
                    )
                })
            };
            let read_profile_file = |flag: &str| -> Result<saiakera::media_models::CreativeModelProfile, Box<dyn Error>> {
                let path = required(flag)?;
                let bytes = fs::read(&path).map_err(|e| {
                    usage_error(
                        format!("media {sub} cannot read {flag}={path}: {e}"),
                        "media",
                    )
                })?;
                Ok(saiakera::media_models::parse_creative_profile(&bytes)?)
            };
            match sub {
                "profiles resolve" => {
                    let profile = read_profile_file("--profile-file")?;
                    let platform_lock = match get(&["--runtime-lock"]) {
                        Some(path) => {
                            let text = fs::read_to_string(&path).map_err(|e| {
                                usage_error(
                                    format!("media profiles resolve cannot read --runtime-lock={path}: {e}"),
                                    "media",
                                )
                            })?;
                            Some(serde_json::from_str::<saiakera::media_deps::ComfyRuntimeLock>(&text)?)
                        }
                        None => None,
                    };
                    let catalog = match get(&["--catalog"]) {
                        Some(text) if text == "none" => None,
                        Some(path) => {
                            let text = fs::read_to_string(&path).map_err(|e| {
                                usage_error(
                                    format!("media profiles resolve cannot read --catalog={path}: {e}"),
                                    "media",
                                )
                            })?;
                            Some(saiakera::media_comfy::ComfyCatalogSnapshot::from_object_info_text(&text)?)
                        }
                        // Offline by contract: no flag means
                        // snapshot-less, never a live fetch.
                        None => None,
                    };
                    emit(saiakera::media_models::resolve_creative_profile(
                        &saiakera::media_models::CreativeProfileResolveRequest {
                            profile,
                            cache_dir: cache_dir.clone(),
                            platform_lock,
                            catalog,
                        },
                    )?)?;
                }
                "profiles save" => {
                    let profile = read_profile_file("--profile-file")?;
                    emit(saiakera::media_models::save_creative_profile(
                        &cache_dir,
                        &profile,
                        &grant,
                        &date,
                    )?)?;
                }
                "profiles rollback" => {
                    emit(saiakera::media_models::rollback_creative_profile(
                        &cache_dir,
                        &required("--profile")?,
                        &required("--to")?,
                        &grant,
                        &date,
                    )?)?;
                }
                _ => {
                    match saiakera::media_models::active_creative_profile(
                        &cache_dir,
                        &required("--profile")?,
                    )? {
                        Some(profile) => emit(profile)?,
                        None => emit(serde_json::json!({
                            "schema": saiakera::media_models::MODEL_CREATIVE_PROFILE_SCHEMA,
                            "profile": null,
                            "detail": "no active creative profile revision is retained for this id",
                        }))?,
                    }
                }
            }
            Ok(true)
        }
        "models plan" | "models download" | "models register-external"
        | "models bind" | "models unbind" | "models map" | "models status"
        | "models gc" => {
            // SAI-233: shared verified model store. plan/status/gc
            // --dry-run are read-only; download, register-external,
            // bind/unbind, map and gc --apply are maintenance
            // operations over the private store only (explicit
            // grant; reviewed plan digest where a plan exists).
            if !positional.is_empty() {
                return Err(usage());
            }
            let cache_dir =
                saiakera::media_install::comfy_cache_root(flags.get("--cache").map(Path::new));
            let grant = if flags
                .get("--maintenance-grant")
                .is_some_and(|value| value == "true" || value == "yes")
            {
                saiakera::jobs::MaintenanceGrant::owner("local-owner")
            } else {
                saiakera::jobs::MaintenanceGrant::read_only("guest")
            };
            let date = get(&["--fecha", "--date"]).unwrap_or_else(today_utc_yyyy_mm_dd);
            let required = |flag: &str| -> Result<String, Box<dyn Error>> {
                get(&[flag]).ok_or_else(|| {
                    usage_error(
                        format!("media {sub} requires {flag}; try saiakera help"),
                        "media",
                    )
                })
            };
            let csv_paths = |flag: &str| -> Vec<PathBuf> {
                flags
                    .get(flag)
                    .map(|value| {
                        value
                            .split(',')
                            .filter(|part| !part.is_empty())
                            .map(PathBuf::from)
                            .collect()
                    })
                    .unwrap_or_default()
            };
            let accepted = flags
                .get("--license-accepted")
                .is_some_and(|value| value == "true" || value == "yes");
            match sub {
                "models status" => {
                    emit(saiakera::media_models::model_store_status(&cache_dir)?)?;
                }
                "models plan" | "models download" => {
                    let (source_kind, source_location) =
                        match (get(&["--source-file"]), get(&["--source"])) {
                            (Some(path), None) => {
                                (saiakera::media_models::MODEL_SOURCE_LOCAL_FILE.to_string(), path)
                            }
                            (None, Some(url)) => (
                                saiakera::media_models::MODEL_SOURCE_LOOPBACK_HTTP.to_string(),
                                url,
                            ),
                            _ => {
                                return Err(usage_error(
                                    format!(
                                        "media {sub} requires exactly one of --source-file=PATH or --source=URL"
                                    ),
                                    "media",
                                ))
                            }
                        };
                    let size = parse_u64("--size")?;
                    let budget = match parse_u64("--download-budget")? {
                        Some(value) => value,
                        None => size.ok_or_else(|| {
                            usage_error(
                                format!(
                                    "media {sub} requires --download-budget=N or a pinned --size=N to derive it"
                                ),
                                "media",
                            )
                        })?,
                    };
                    let model = saiakera::media_models::ModelDescriptor {
                        filename: required("--file")?,
                        role: required("--role")?,
                        expected_blake3: required("--blake3")?,
                        expected_size_bytes: size,
                        license: required("--license")?,
                        license_accepted: accepted,
                        source: saiakera::media_models::ModelSource {
                            kind: source_kind,
                            location: source_location,
                        },
                    };
                    let request = saiakera::media_models::ModelDownloadRequest {
                        cache_dir: cache_dir.clone(),
                        model,
                        download_budget_bytes: budget,
                        interrupt_after_bytes: None,
                    };
                    if sub == "models plan" {
                        emit(saiakera::media_models::plan_model_download(&request)?)?;
                    } else {
                        let digest = get(&["--plan-digest"]).ok_or_else(|| {
                            usage_error(
                                "media models download requires --plan-digest=HEX".to_string(),
                                "media",
                            )
                        })?;
                        emit(saiakera::media_models::download_model(
                            &request,
                            &digest,
                            &grant,
                            &date,
                        )?)?;
                    }
                }
                "models register-external" => {
                    let request = saiakera::media_models::ExternalModelRequest {
                        cache_dir: cache_dir.clone(),
                        path: PathBuf::from(required("--path")?),
                        role: required("--role")?,
                        license: required("--license")?,
                        license_accepted: accepted,
                        expected_blake3: get(&["--blake3"]),
                    };
                    emit(saiakera::media_models::register_external_model(
                        &request,
                        &grant,
                        &date,
                    )?)?;
                }
                "models bind" => {
                    emit(saiakera::media_models::bind_model_to_profile(
                        &cache_dir,
                        &required("--profile")?,
                        &required("--blake3")?,
                        get(&["--role"]).as_deref(),
                        &grant,
                    )?)?;
                }
                "models unbind" => {
                    emit(saiakera::media_models::unbind_model_from_profile(
                        &cache_dir,
                        &required("--profile")?,
                        &required("--blake3")?,
                        &grant,
                    )?)?;
                }
                "models map" => {
                    let workspace = PathBuf::from(required("--workspace")?);
                    let output = workspace.join("extra_model_paths.yaml");
                    emit(saiakera::media_models::write_extra_model_paths(
                        &cache_dir,
                        &required("--profile")?,
                        &output,
                        &grant,
                    )?)?;
                }
                "models gc" => {
                    let request = saiakera::media_models::ModelGcRequest {
                        cache_dir: cache_dir.clone(),
                        projects: csv_paths("--projects"),
                        job_stores: csv_paths("--job-stores"),
                        today: date.clone(),
                    };
                    let dry_run = flags
                        .get("--dry-run")
                        .is_some_and(|value| value == "true" || value == "yes");
                    let apply = flags
                        .get("--apply")
                        .is_some_and(|value| value == "true" || value == "yes");
                    match (dry_run, apply) {
                        (true, false) => {
                            emit(saiakera::media_models::plan_model_gc(&request)?)?;
                        }
                        (false, true) => {
                            let digest = get(&["--plan-digest"]).ok_or_else(|| {
                                usage_error(
                                    "media models gc --apply requires --plan-digest=HEX"
                                        .to_string(),
                                    "media",
                                )
                            })?;
                            emit(saiakera::media_models::apply_model_gc(
                                &request,
                                &digest,
                                &grant,
                            )?)?;
                        }
                        _ => {
                            return Err(usage_error(
                                "media models gc requires exactly one of --dry-run or --apply --plan-digest=HEX --maintenance-grant"
                                    .to_string(),
                                "media",
                            ))
                        }
                    }
                }
                _ => return Err(usage()),
            }
            Ok(true)
        }
        "catalog search" | "catalog describe" => {
            // SAI-227: one bounded page or one card over the
            // adopted endpoint, through the same pure snapshot
            // projection the SDK and MCP surfaces share.
            let image_only = [
                "--prompt",
                "--negative",
                "--model",
                "--seed",
                "--steps",
                "--cfg",
                "--width",
                "--height",
                "--workflow",
                "--idempotency-key",
                "--expires",
                "--quota",
                "--cap",
                "--poll-ms",
                "--poll-timeout-ms",
            ];
            if image_only.iter().any(|flag| flags.contains_key(*flag)) {
                return Err(usage());
            }
            let csv_list = |flag: &str| -> Vec<String> {
                match flags.get(flag) {
                    None => Vec::new(),
                    Some(text) => text
                        .split(',')
                        .map(str::trim)
                        .filter(|entry| !entry.is_empty())
                        .map(str::to_string)
                        .collect(),
                }
            };
            let options = saiakera::media_comfy::ComfyCatalogOptions {
                expected_revision: flags.get("--expected-revision").cloned(),
                required_models: csv_list("--required-models"),
                required_nodes: csv_list("--required-nodes"),
                required_node_packages: csv_list("--required-node-packages"),
                authorized: csv_list("--authorized"),
            };
            if sub == "catalog search" {
                if !positional.is_empty() {
                    return Err(usage());
                }
                let to_usize = |flag: &str| -> Result<usize, Box<dyn Error>> {
                    match parse_u64(flag)? {
                        None => Ok(0),
                        Some(value) => usize::try_from(value).map_err(|_| {
                            usage_error(
                                format!("media catalog search {flag} is out of range"),
                                "media",
                            )
                        }),
                    }
                };
                // `--limit` is normalized to its internal legacy
                // spelling `--tope` before dispatch (SAI-045
                // selector); accept the normalized form here.
                let limit = match flags.get("--limit").or_else(|| flags.get("--tope")) {
                    None => 0,
                    Some(text) => text.trim().parse::<usize>().map_err(|_| {
                        usage_error(
                            "media catalog search --limit is invalid".to_string(),
                            "media",
                        )
                    })?,
                };
                let request = saiakera::media_comfy::ComfyCatalogSearchRequest {
                    query: flags.get("--query").cloned().unwrap_or_default(),
                    kind: flags.get("--kind").cloned(),
                    limit,
                    offset: to_usize("--offset")?,
                };
                emit(saiakera::media_comfy::search_catalog(
                    &config, &request, &options,
                )?)?;
            } else {
                if positional.len() != 1
                    || flags.contains_key("--query")
                    || flags.contains_key("--kind")
                    || flags.contains_key("--limit")
                    || flags.contains_key("--offset")
                {
                    return Err(usage());
                }
                emit(saiakera::media_comfy::describe_catalog(
                    &config,
                    &positional[0],
                    &options,
                )?)?;
            }
            Ok(true)
        }
        _ => Err(usage()),
    }
}
