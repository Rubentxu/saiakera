//! SAI-064 unified surfaces contract, exercised from outside
//! the crate in three layers:
//!
//! 1. An external Rust consumer composes, queries context and
//!    impact, evaluates continuity and previews a proposal
//!    through the public library only — no CLI subprocess (the
//!    SAI-057/SAI-060 consumer pattern, extended to continuity
//!    and proposals, not duplicated).
//! 2. The CLI `schema`/`capabilities`/`doctor` reports agree
//!    with the shared discovery registry (limits, schemas,
//!    cinematic operations, legacy aliases, structured
//!    cinematic error codes), in every build.
//! 3. With `--features mcp`, the advertised MCP tools over a
//!    real stdio handshake agree with those CLI results, codes
//!    and limits on the same inputs, reject invalid input
//!    structurally, and mutate nothing on disk.

use serde_json::{Value, json};
#[cfg(feature = "mcp")]
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn example(relative: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join(relative)
}

#[cfg(feature = "mcp")]
fn target_dir() -> PathBuf {
    std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| example("target"))
}

/// Worktree-local scratch (inside the target dir, never /tmp),
/// removed by the caller.
#[cfg(feature = "mcp")]
fn scratch_dir(name: &str) -> PathBuf {
    let dir = target_dir().join(format!("saiakera-sai064-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create scratch dir");
    dir
}

fn run_cli(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_saiakera"))
        .args(args)
        .output()
        .expect("run saiakera CLI")
}

fn stdout_json(output: &Output) -> Value {
    let text = String::from_utf8_lossy(&output.stdout);
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("stdout is not JSON ({e}): {text}"))
}

fn stderr_error_code(output: &Output) -> Value {
    let text = String::from_utf8_lossy(&output.stderr);
    let value: Value =
        serde_json::from_str(&text).unwrap_or_else(|e| panic!("stderr is not JSON ({e}): {text}"));
    value["error"]["code"].clone()
}

const PROJECT: &str = "docs/examples/action-cinema/project.json";
const COMPOSITION: &str = "docs/examples/action-cinema/04-station-duel/solution.composition.json";
#[cfg(feature = "mcp")]
const TIMELINE: &str = "docs/examples/action-cinema/06-narrative-continuity/solution.json";

/// Layer 1 (AC1): the public API alone — loaders, pure compose,
/// revision-bound context/impact, declared continuity and
/// proposal preview. This test never spawns a subprocess.
#[test]
fn external_consumer_composes_context_impact_continuity_and_preview() {
    use saiakera::cinematic_composition::{compose_with_context, load_catalog, load_composition};
    use saiakera::cinematic_context::{
        ImpactOptions, ImpactScope, build_context, catalog_revision, composition_revision,
        impact_for_documents,
    };
    use saiakera::creative_proposal::{candidate, preview, propose};
    use saiakera::modules::rehearsal::Rehearsal;
    use saiakera::narrative_continuity::{Timeline, evaluate_with_context};
    use saiakera::operation::OperationContext;

    let ctx = OperationContext::with_default_budget();
    let catalog = load_catalog(&example(PROJECT), &ctx).expect("catalog loads");
    let composition = load_composition(&example(COMPOSITION), &ctx).expect("composition loads");

    // Composition through the pure core.
    let compiled = compose_with_context(&catalog, &composition, &ctx).expect("compose");
    let typed: Rehearsal = serde_json::from_value(compiled).expect("rehearsal types");
    typed.validate().expect("rehearsal validates");
    let ids: Vec<&str> = typed
        .scene
        .instances
        .iter()
        .map(|instance| instance.id.as_str())
        .collect();
    assert_eq!(ids, ["traveller", "rival", "column"]);

    // Revision-bound context and scoped impact over the pair.
    let context = build_context(&catalog, &composition, &ctx).expect("context builds");
    assert_eq!(context.binding.catalog_revision, catalog_revision(&catalog));
    assert_eq!(
        context.binding.composition_revision,
        composition_revision(&composition)
    );
    let impact = impact_for_documents(
        &catalog,
        &composition,
        "character:traveller",
        &ImpactScope::Project,
        &ImpactOptions::default(),
        None,
        &ctx,
    )
    .expect("impact answers");
    assert_eq!(impact.target, "character:traveller");
    assert!(
        impact
            .affected_instances
            .iter()
            .any(|node| node == "instance:traveller"),
        "traveller placement reaches its instance: {:?}",
        impact.affected_instances
    );

    // Declared continuity evaluated natively: an intentional
    // flashback is not a conflict; an unexplained teleport is.
    let flashback: Timeline = serde_json::from_value(json!({"version": 1, "scenes": [
        {"id": "now", "world": {"start": 100, "end": 200},
         "actors": {"hero": {"character": "traveller", "wardrobe": "black", "inventory": ["column"], "location": [0, 0, 0]}}},
        {"id": "then", "world": {"start": 0, "end": 100},
         "cut": {"kind": "flashback", "reason": "remembered arrival"},
         "actors": {"hero": {"character": "traveller", "wardrobe": "grey", "inventory": ["column"], "location": [5, 0, 0]}}}
    ]}))
    .expect("timeline types");
    let flashback_report =
        evaluate_with_context(&ctx, &flashback, Some(&catalog)).expect("flashback evaluates");
    assert!(flashback_report.catalog_validated);
    assert!(flashback_report.declared_checks_pass());
    assert!(
        flashback_report
            .diagnostics
            .iter()
            .any(|d| d.field == "world" && d.status == "intentional_discontinuity")
    );
    let teleport: Timeline = serde_json::from_value(json!({"version": 1, "scenes": [
        {"id": "a", "actors": {"hero": {"character": "traveller", "inventory": [], "location": [0, 0, 0]}}},
        {"id": "b", "actors": {"hero": {"character": "traveller", "inventory": [], "location": [40, 0, 0]}}}
    ]}))
    .expect("timeline types");
    let teleport_report = evaluate_with_context(&ctx, &teleport, None).expect("teleport judges");
    assert!(teleport_report.has_conflict());
    assert!(
        teleport_report
            .diagnostics
            .iter()
            .any(|d| d.code == "teleportation" && d.status == "conflict")
    );

    // Proposal preview is pure and freshness-bound.
    let before = json!({"shot": "A", "camera_end_cm": 200});
    let after = json!({"shot": "A", "camera_end_cm": 500});
    let proposal = propose(
        before.clone(),
        after.clone(),
        "reveal the probe".to_string(),
    )
    .expect("proposal builds");
    let report = preview(&before, &proposal, None, &ctx).expect("preview runs");
    assert_eq!(report.candidate, after);
    assert_eq!(report.diff.len(), 1);
    assert_eq!(report.diff[0].path, "/camera_end_cm");
    assert_eq!(candidate(&before, &proposal, None, &ctx).unwrap(), after);
    let stale = preview(
        &json!({"shot": "A", "camera_end_cm": 201}),
        &proposal,
        None,
        &ctx,
    )
    .expect_err("moved base must be refused");
    assert_eq!(stale.code, saiakera::creative_proposal::STALE_PROPOSAL);
}

/// Layer 2: CLI reports derive from the shared registry, and
/// legacy spellings keep working (AC2 limits/schemas, AC3
/// aliases) in every build.
#[test]
fn cli_reports_agree_with_the_shared_registry() {
    // schema: every shared key identical, only the binary-local
    // note types added.
    let schema_out = run_cli(&["schema"]);
    assert!(schema_out.status.success(), "exit {:?}", schema_out.status);
    let schema = stdout_json(&schema_out);
    let shared = saiakera::discovery::schema_values();
    for (key, expected) in &shared {
        assert_eq!(
            schema.get(key),
            Some(expected),
            "CLI schema {key} differs from the registry"
        );
    }
    for key in ["director_note", "recorded_proposals", "note_report"] {
        assert!(schema.get(key).is_some(), "CLI schema publishes {key}");
    }
    assert_eq!(
        schema.as_object().expect("schema object").len(),
        shared.len() + 3
    );

    // capabilities: limits, cinematic operations and (when the
    // feature is on) MCP tools are the registry values.
    let caps_out = run_cli(&["capabilities", "--json"]);
    assert!(caps_out.status.success(), "exit {:?}", caps_out.status);
    let caps = stdout_json(&caps_out);
    assert_eq!(caps["limits"], saiakera::discovery::limits_value());
    let reported_ops: Vec<&str> = caps["cinematic"]["operations"]
        .as_array()
        .expect("operations")
        .iter()
        .filter_map(|o| o["name"].as_str())
        .collect();
    let expected_ops: Vec<&str> = saiakera::discovery::CINEMATIC_OPERATIONS
        .iter()
        .map(|op| op.name)
        .collect();
    assert_eq!(reported_ops, expected_ops);
    for (entry, spec) in caps["cinematic"]["operations"]
        .as_array()
        .unwrap()
        .iter()
        .zip(saiakera::discovery::CINEMATIC_OPERATIONS.iter())
    {
        assert_eq!(entry["read_only"], spec.read_only, "{}", spec.name);
        assert_eq!(entry["mcp_tool"].as_str(), spec.mcp_tool, "{}", spec.name);
    }

    // Legacy aliases retained: canonical resolution and the
    // plain capabilities listing both keep them (SAI-045).
    let plain_out = run_cli(&["capabilities"]);
    assert!(plain_out.status.success());
    let plain = String::from_utf8(plain_out.stdout).expect("plain utf8");
    for alias in [
        "sonido",
        "ciego",
        "modulos",
        "estilo",
        "peticion",
        "presupuesto",
        "autorizacion",
        "tramite",
        "recibida",
        "montaje",
        "entorno",
    ] {
        assert!(
            saiakera::discovery::canonical_command(alias).is_some(),
            "{alias} still canonicalizes"
        );
        assert!(plain.contains(alias), "plain capabilities lists {alias}");
    }
    assert!(plain.contains("cinematic operations:"));

    // doctor's MCP check derives from the same registry.
    let doctor_out = run_cli(&["doctor", "--json"]);
    assert_eq!(doctor_out.status.code(), Some(0));
    let doctor = stdout_json(&doctor_out);
    let check = doctor["checks"]
        .as_array()
        .expect("checks")
        .iter()
        .find(|c| c["code"] == "mcp_configuration")
        .expect("mcp check");
    assert_eq!(check["limits"], saiakera::discovery::limits_value());
    let advertised = saiakera::discovery::mcp_tool_names();
    let enabled = cfg!(feature = "mcp");
    assert_eq!(check["feature_enabled"], enabled);
    if enabled {
        assert_eq!(check["read_only_tools"], advertised.len());
        let tools: Vec<&str> = check["tools"]
            .as_array()
            .expect("doctor tools")
            .iter()
            .filter_map(|t| t.as_str())
            .collect();
        assert_eq!(tools, advertised);
    } else {
        assert_eq!(check["read_only_tools"], 0);
    }

    // Structured cinematic errors on the CLI carry core codes.
    let project = example(PROJECT);
    let composition = example(COMPOSITION);
    let ambiguous = run_cli(&[
        "cinematic",
        "--impact",
        project.to_str().unwrap(),
        composition.to_str().unwrap(),
        "traveller",
    ]);
    assert_eq!(ambiguous.status.code(), Some(1));
    assert_eq!(
        stderr_error_code(&ambiguous),
        saiakera::cinematic_context::AMBIGUOUS_REFERENCE
    );
    let bad_scope = run_cli(&[
        "cinematic",
        "--impact",
        project.to_str().unwrap(),
        composition.to_str().unwrap(),
        "character:traveller",
        "--scope=bogus",
    ]);
    assert_eq!(bad_scope.status.code(), Some(1));
    assert_eq!(
        stderr_error_code(&bad_scope),
        saiakera::cinematic_context::INVALID_SCOPE
    );
}

/// Layer 3 (AC2/AC3, `--features mcp` only): a real stdio
/// handshake against a root-confined cinematic project. The
/// advertised tools agree with the CLI on the same inputs, in
/// results, limits and error codes; invalid input is
/// structured; and the filesystem snapshot is unchanged.
#[cfg(feature = "mcp")]
mod mcp_agreement {
    use super::*;
    use std::io::Write;
    use std::process::Stdio;

    fn snapshot(root: &Path) -> Vec<(String, Vec<u8>)> {
        fn walk(dir: &Path, base: &Path, out: &mut Vec<(String, Vec<u8>)>) {
            let mut entries: Vec<PathBuf> = fs::read_dir(dir)
                .expect("read snapshot dir")
                .map(|e| e.expect("dir entry").path())
                .collect();
            entries.sort();
            for path in entries {
                if path.is_dir() {
                    walk(&path, base, out);
                } else {
                    let rel = path
                        .strip_prefix(base)
                        .expect("inside root")
                        .to_string_lossy()
                        .into_owned();
                    out.push((rel, fs::read(&path).expect("read file bytes")));
                }
            }
        }
        let mut out = Vec::new();
        walk(root, root, &mut out);
        out
    }

    fn mcp_session(root: &Path, input: &str) -> Vec<Value> {
        let mut child = Command::new(env!("CARGO_BIN_EXE_saiakera"))
            .args([
                "mcp",
                "--root",
                root.to_str().expect("root utf8"),
                "--catalog",
                "catalog.json",
                "--composition",
                "composition.json",
                "--timeline",
                "timeline.json",
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("start MCP server");
        child
            .stdin
            .take()
            .expect("server stdin")
            .write_all(input.as_bytes())
            .expect("write session");
        let output = child.wait_with_output().expect("wait for server");
        assert!(
            output.status.success(),
            "server exits cleanly at EOF: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(
            String::from_utf8_lossy(&output.stderr).contains("saiakera-mcp:"),
            "logs go to stderr"
        );
        String::from_utf8(output.stdout)
            .expect("stdout utf8")
            .lines()
            .map(|line| {
                serde_json::from_str(line)
                    .unwrap_or_else(|_| panic!("stdout is not JSON-RPC: {line}"))
            })
            .collect()
    }

    fn by_id(responses: &[Value], id: i64) -> &Value {
        responses
            .iter()
            .find(|r| r["id"] == id)
            .unwrap_or_else(|| panic!("no response for id {id}: {responses:?}"))
    }

    fn call(id: i64, tool: &str, arguments: Value) -> String {
        json!({"jsonrpc": "2.0", "id": id, "method": "tools/call",
               "params": {"name": tool, "arguments": arguments}})
        .to_string()
    }

    fn error_code(responses: &[Value], id: i64) -> Value {
        by_id(responses, id)["error"]["data"]["code"].clone()
    }

    #[test]
    fn mcp_cinematic_tools_agree_with_cli_and_mutate_nothing() {
        // Root-confined fixture: copies of the academy station
        // project, its composition and the continuity solution.
        let root = scratch_dir("mcp-root");
        fs::copy(example(PROJECT), root.join("catalog.json")).expect("copy catalog");
        fs::copy(example(COMPOSITION), root.join("composition.json")).expect("copy composition");
        fs::copy(example(TIMELINE), root.join("timeline.json")).expect("copy timeline");
        let cli_scratch = scratch_dir("mcp-cli");
        let before = snapshot(&root);

        let current = json!({"a": 1});
        let proposal = saiakera::creative_proposal::propose(
            current.clone(),
            json!({"a": 2}),
            "reveal the probe".to_string(),
        )
        .expect("proposal builds");
        let proposal_value = serde_json::to_value(&proposal).expect("proposal serializes for MCP");
        fs::write(
            cli_scratch.join("current.json"),
            serde_json::to_string_pretty(&current).unwrap(),
        )
        .unwrap();
        fs::write(
            cli_scratch.join("proposal.json"),
            serde_json::to_string_pretty(&proposal).unwrap(),
        )
        .unwrap();
        fs::write(
            cli_scratch.join("current-stale.json"),
            serde_json::to_string_pretty(&json!({"a": 99})).unwrap(),
        )
        .unwrap();

        let messages = [
            // Handshake: an unsupported version negotiates to
            // the server default instead of failing opaquely.
            json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "1999-01-01", "capabilities": {}, "clientInfo": {"name": "sai064", "version": "0"}}})
                .to_string(),
            json!({"jsonrpc": "2.0", "method": "notifications/initialized"}).to_string(),
            json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {}}).to_string(),
            "{this is not json".to_string(),
            call(3, "saiakera_cinematic_context", json!({})),
            call(
                4,
                "saiakera_cinematic_impact",
                json!({"target": "character:traveller"}),
            ),
            call(
                5,
                "saiakera_cinematic_impact",
                json!({"target": "traveller"}),
            ),
            call(
                6,
                "saiakera_cinematic_impact",
                json!({"target": "character:traveller", "scope": "bogus"}),
            ),
            call(7, "saiakera_cinematic_continuity", json!({})),
            call(8, "saiakera_cinematic_compose_preview", json!({})),
            call(
                9,
                "saiakera_cinematic_preview_proposal",
                json!({"current": current, "proposal": proposal_value.clone()}),
            ),
            call(
                10,
                "saiakera_cinematic_preview_proposal",
                json!({"current": {"a": 99}, "proposal": proposal_value.clone()}),
            ),
            call(
                11,
                "saiakera_cinematic_preview_proposal",
                json!({"current": current, "proposal": {"bogus": 1}}),
            ),
            call(12, "saiakera_discover", json!({})),
            call(13, "saiakera_hack", json!({})),
            call(14, "saiakera_accept_take", json!({})),
            call(15, "saiakera_cinematic_impact", json!({})),
            call(
                16,
                "saiakera_cinematic_impact",
                json!({"target": "character:traveller", "bogus": 1}),
            ),
        ];
        let input = messages.join("\n") + "\n";
        let responses = mcp_session(&root, &input);

        // No implicit mutation through any tool (AC3): the
        // root-confined tree is byte-identical afterwards.
        assert_eq!(snapshot(&root), before, "MCP session mutated the root");

        // Handshake and advertisement (AC2/AC3).
        assert_eq!(
            by_id(&responses, 1)["result"]["protocolVersion"],
            saiakera::mcp::PROTOCOL_VERSION
        );
        let listed = by_id(&responses, 2)["result"]["tools"]
            .as_array()
            .expect("tools list");
        let names: Vec<&str> = listed.iter().filter_map(|t| t["name"].as_str()).collect();
        assert_eq!(names, saiakera::discovery::mcp_tool_names());
        for (entry, spec) in listed.iter().zip(saiakera::discovery::MCP_TOOLS.iter()) {
            assert_eq!(entry["name"], spec.name);
            assert_eq!(entry["description"], spec.description);
            assert_eq!(entry["annotations"]["readOnlyHint"], spec.read_only);
            assert_eq!(entry["annotations"]["destructiveHint"], false);
        }
        let parse_error = responses
            .iter()
            .find(|r| r["error"]["data"]["code"] == "parse_error")
            .expect("malformed line answered as parse_error");
        assert_eq!(parse_error["id"], Value::Null);

        // CLI counterparts on the same documents.
        let catalog = root.join("catalog.json");
        let composition = root.join("composition.json");
        let timeline = root.join("timeline.json");
        let cli_context = run_cli(&[
            "cinematic",
            "--context",
            catalog.to_str().unwrap(),
            composition.to_str().unwrap(),
        ]);
        assert!(cli_context.status.success(), "CLI context runs");
        assert_eq!(
            stdout_json(&cli_context),
            by_id(&responses, 3)["result"]["structuredContent"],
            "context: MCP structured content equals CLI stdout"
        );
        let cli_impact = run_cli(&[
            "cinematic",
            "--impact",
            catalog.to_str().unwrap(),
            composition.to_str().unwrap(),
            "character:traveller",
        ]);
        assert!(cli_impact.status.success(), "CLI impact runs");
        assert_eq!(
            stdout_json(&cli_impact),
            by_id(&responses, 4)["result"]["structuredContent"],
            "impact: MCP structured content equals CLI stdout"
        );
        assert_eq!(
            error_code(&responses, 5),
            saiakera::cinematic_context::AMBIGUOUS_REFERENCE
        );
        assert_eq!(
            error_code(&responses, 6),
            saiakera::cinematic_context::INVALID_SCOPE
        );
        let cli_continuity = run_cli(&["cinematic", "--continuity", timeline.to_str().unwrap()]);
        assert!(
            cli_continuity.status.success() || cli_continuity.status.code() == Some(2),
            "continuity verdict is data (exit 0/2): {:?}",
            cli_continuity.status
        );
        assert_eq!(
            stdout_json(&cli_continuity),
            by_id(&responses, 7)["result"]["structuredContent"],
            "continuity: MCP structured content equals CLI stdout"
        );
        let composed_path = cli_scratch.join("composed.json");
        let cli_compose = run_cli(&[
            "cinematic",
            catalog.to_str().unwrap(),
            composition.to_str().unwrap(),
            composed_path.to_str().unwrap(),
        ]);
        assert!(cli_compose.status.success(), "CLI compose runs");
        let composed_file: Value =
            serde_json::from_slice(&fs::read(&composed_path).expect("composed file"))
                .expect("composed file is JSON");
        assert_eq!(
            composed_file,
            by_id(&responses, 8)["result"]["structuredContent"],
            "compose preview equals the file the CLI writes"
        );
        let cli_preview = run_cli(&[
            "cinematic",
            "--preview-proposal",
            cli_scratch.join("current.json").to_str().unwrap(),
            cli_scratch.join("proposal.json").to_str().unwrap(),
        ]);
        assert!(cli_preview.status.success(), "CLI preview runs");
        assert_eq!(
            stdout_json(&cli_preview),
            by_id(&responses, 9)["result"]["structuredContent"],
            "preview: MCP candidate equals CLI stdout"
        );
        let cli_stale = run_cli(&[
            "cinematic",
            "--preview-proposal",
            cli_scratch.join("current-stale.json").to_str().unwrap(),
            cli_scratch.join("proposal.json").to_str().unwrap(),
        ]);
        assert_eq!(cli_stale.status.code(), Some(1));
        assert_eq!(
            stderr_error_code(&cli_stale),
            saiakera::creative_proposal::STALE_PROPOSAL
        );
        assert_eq!(
            error_code(&responses, 10),
            saiakera::creative_proposal::STALE_PROPOSAL
        );
        assert_eq!(
            error_code(&responses, 11),
            saiakera::creative_proposal::INVALID_PROPOSAL
        );

        // Limits and schemas agree everywhere (AC2).
        let caps = stdout_json(&run_cli(&["capabilities", "--json"]));
        let discover = &by_id(&responses, 12)["result"]["structuredContent"];
        assert_eq!(discover["limits"], caps["limits"]);
        assert_eq!(discover["limits"], saiakera::discovery::limits_value());
        let cli_schema = stdout_json(&run_cli(&["schema"]));
        for (key, expected) in saiakera::discovery::schema_values() {
            assert_eq!(
                discover["schemas"][&key], expected,
                "MCP schema {key} differs from the registry"
            );
            assert_eq!(
                cli_schema[&key], expected,
                "CLI schema {key} differs from the registry"
            );
        }

        // Invalid input and forbidden operations stay structured
        // and side-effect free (AC2/AC3).
        assert_eq!(error_code(&responses, 13), "unknown_tool");
        assert_eq!(error_code(&responses, 14), "operation_not_allowed");
        assert_eq!(error_code(&responses, 15), "invalid_arguments");
        assert_eq!(error_code(&responses, 16), "invalid_arguments");

        let _ = fs::remove_dir_all(&root);
        let _ = fs::remove_dir_all(&cli_scratch);
    }
}
