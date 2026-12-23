//! SAI-231: a versioned media recipe from every transport.
//!
//! The library leg compiles `character-portrait` v1 from a
//! short semantic request and executes the plan against a
//! deterministic fake ComfyUI (real loopback HTTP, the pinned
//! catalog document served as `/object_info`, recorded
//! requests): the published artifact is the fake's image and
//! the server received exactly the bound graph. Refusal legs
//! (tampered/stale plan, missing model, unauthorized paid
//! node) prove zero `/prompt` posts. The CLI leg proves the
//! identical describe/plan reports, the gated run, and that a
//! refused run creates no store directory. MCP parity lives
//! in `src/mcp.rs` unit tests (the `mcp` feature); the real
//! ComfyUI leg is reported separately in
//! `evidence/sai231-media-recipe.json` and never simulated
//! here.

use saiakera::budget::Amount;
use saiakera::jobs::{JobGrant, JobState, JobStore, verify_receipt};
use saiakera::media_comfy::{ComfyCatalogSnapshot, ComfyConfig};
use saiakera::media_recipe::{
    COMFY_RECIPE_PAID_UNAUTHORIZED, COMFY_RECIPE_STALE_PLAN, ComfyRecipePlan, ComfyRecipeRequest,
    compile_recipe_plan, execute_recipe_plan, portrait_recipe,
};
use saiakera::operation::OperationContext;
use serde_json::{Value, json};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const PINNED_CATALOG: &str = include_str!("../sdk/typescript/fixtures/comfy-object-info.json");
const DATE: &str = "2026-12-23";
const EXPIRES: &str = "2026-12-31";
const PROMPT: &str = "portrait of a lighthouse keeper at dawn";

fn pinned_document() -> Value {
    serde_json::from_str(PINNED_CATALOG).expect("pinned catalog fixture parses")
}

fn pinned_snapshot() -> ComfyCatalogSnapshot {
    ComfyCatalogSnapshot::from_object_info(&pinned_document()).expect("pinned snapshot")
}

/// Same catalog shape with the pinned checkpoint removed from
/// the loader choices: the portrait model is not cataloged.
fn modelless_snapshot() -> ComfyCatalogSnapshot {
    let mut doc = pinned_document();
    doc["CheckpointLoaderSimple"]["input"]["required"]["ckpt_name"][0] =
        json!(["other.safetensors"]);
    ComfyCatalogSnapshot::from_object_info(&doc).expect("modelless snapshot")
}

/// Same catalog plus one later node: a different revision.
fn moved_snapshot() -> ComfyCatalogSnapshot {
    let mut doc = pinned_document();
    doc.as_object_mut()
        .expect("catalog object")
        .insert(
            "ExtraLaterNode".to_string(),
            json!({"input": {"required": {}}, "output": ["IMAGE"], "python_module": "custom_nodes.extra"}),
        );
    ComfyCatalogSnapshot::from_object_info(&doc).expect("moved snapshot")
}

fn mock_image() -> Vec<u8> {
    let mut bytes = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut counter = 0u32;
    while bytes.len() < 1024 {
        let block = blake3::hash(format!("sai231-mock-image:{counter}").as_bytes());
        bytes.extend_from_slice(block.as_bytes());
        counter += 1;
    }
    bytes.truncate(1024);
    bytes
}

#[derive(Default)]
struct MockState {
    posts: AtomicUsize,
    seq: AtomicUsize,
    graphs: Mutex<std::collections::BTreeMap<String, Value>>,
    last_graph: Mutex<Value>,
}

struct MockServer {
    state: Arc<MockState>,
    endpoint: String,
}

fn respond(stream: &mut TcpStream, status: u16, body: &[u8]) {
    let reason = if status == 200 { "OK" } else { "Error" };
    let head = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(head.as_bytes());
    let _ = stream.write_all(body);
    let _ = stream.flush();
}

fn respond_json(stream: &mut TcpStream, status: u16, value: &Value) {
    respond(
        stream,
        status,
        &serde_json::to_vec(value).expect("mock json"),
    );
}

fn read_request(stream: &mut TcpStream) -> Option<(String, String, Vec<u8>)> {
    let mut buffer: Vec<u8> = Vec::new();
    let mut chunk = [0u8; 4096];
    let head_end = loop {
        if let Some(pos) = buffer.windows(4).position(|w| w == b"\r\n\r\n") {
            break pos;
        }
        match stream.read(&mut chunk) {
            Ok(0) | Err(_) => return None,
            Ok(n) => {
                buffer.extend_from_slice(&chunk[..n]);
                if buffer.len() > 128 * 1024 {
                    return None;
                }
            }
        }
    };
    let head = String::from_utf8_lossy(&buffer[..head_end]).to_string();
    let mut lines = head.lines();
    let first = lines.next().unwrap_or_default().to_string();
    let mut parts = first.split_whitespace();
    let method = parts.next().unwrap_or_default().to_string();
    let path = parts.next().unwrap_or_default().to_string();
    let mut length = 0usize;
    for line in lines {
        if let Some((name, value)) = line.split_once(':')
            && name.trim().eq_ignore_ascii_case("content-length")
        {
            length = value.trim().parse().unwrap_or(0);
        }
    }
    let mut body = buffer[head_end + 4..].to_vec();
    while body.len() < length {
        match stream.read(&mut chunk) {
            Ok(0) | Err(_) => break,
            Ok(n) => body.extend_from_slice(&chunk[..n]),
        }
    }
    body.truncate(length);
    Some((method, path, body))
}

fn handle(stream: &mut TcpStream, state: &MockState) {
    let Some((method, raw_path, body)) = read_request(stream) else {
        return;
    };
    let path = raw_path.split('?').next().unwrap_or("").to_string();
    match (method.as_str(), path.as_str()) {
        ("GET", "/system_stats") => respond_json(
            stream,
            200,
            &json!({
                "system": {"os": "Linux", "comfyui_version": "0.49.3-mock-fixture"},
                "devices": [{"name": "mock gpu"}],
            }),
        ),
        ("GET", "/object_info") => respond_json(stream, 200, &pinned_document()),
        ("POST", "/prompt") => {
            state.posts.fetch_add(1, Ordering::SeqCst);
            let parsed: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
            let graph = parsed.get("prompt").cloned().unwrap_or(Value::Null);
            let n = state.seq.fetch_add(1, Ordering::SeqCst) + 1;
            *state.last_graph.lock().expect("graph lock") = graph.clone();
            state
                .graphs
                .lock()
                .expect("graphs lock")
                .insert(format!("prompt-{n}"), graph);
            respond_json(
                stream,
                200,
                &json!({"prompt_id": format!("prompt-{n}"), "number": n, "node_errors": {}}),
            );
        }
        ("GET", "/queue") => respond_json(
            stream,
            200,
            &json!({"queue_running": [], "queue_pending": []}),
        ),
        ("GET", "/history") => respond_json(stream, 200, &json!({})),
        ("GET", path) if path.starts_with("/history/") => {
            let id = &path["/history/".len()..];
            let graphs = state.graphs.lock().expect("graphs lock");
            match graphs.get(id) {
                Some(graph) => {
                    let mut all = serde_json::Map::new();
                    all.insert(
                        id.to_string(),
                        json!({
                            "prompt": [1, id, graph, {"client_id": "sai231"}, []],
                            "outputs": {"9": {"images": [{"filename": "saiakera_00001.png", "subfolder": "", "type": "output"}]}},
                            "status": {"status_str": "success", "completed": true, "messages": []},
                        }),
                    );
                    respond_json(stream, 200, &Value::Object(all));
                }
                None => respond_json(stream, 200, &json!({})),
            }
        }
        ("GET", "/view") => respond(stream, 200, &mock_image()),
        _ => respond_json(stream, 404, &json!({"error": "mock has no such route"})),
    }
}

fn start_server() -> MockServer {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind fake ComfyUI");
    let port = listener.local_addr().expect("addr").port();
    let state = Arc::new(MockState::default());
    let server_state = state.clone();
    std::thread::spawn(move || {
        for conn in listener.incoming() {
            let Ok(mut stream) = conn else { continue };
            let conn_state = server_state.clone();
            std::thread::spawn(move || handle(&mut stream, &conn_state));
        }
    });
    MockServer {
        state,
        endpoint: format!("http://127.0.0.1:{port}"),
    }
}

static SEQ: AtomicUsize = AtomicUsize::new(0);

fn tmpdir(name: &str) -> PathBuf {
    let n = SEQ.fetch_add(1, Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!("sai231-{name}-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

fn frames(value: u64) -> Amount {
    Amount {
        amount_value: value,
        unit: "frames".to_string(),
    }
}

fn request() -> ComfyRecipeRequest {
    ComfyRecipeRequest {
        prompt: PROMPT.to_string(),
        model: "pinned.safetensors".to_string(),
        seed: 7,
        ..Default::default()
    }
}

fn config(endpoint: &str) -> ComfyConfig {
    ComfyConfig::with_timeouts(
        endpoint,
        Duration::from_secs(2),
        Duration::from_millis(5),
        Duration::from_secs(10),
    )
    .expect("mock endpoint is loopback")
}

fn execute(
    store: &JobStore,
    plan: &ComfyRecipePlan,
    descriptor: &saiakera::media_recipe::MediaRecipeDescriptor,
    snapshot: Option<&ComfyCatalogSnapshot>,
    authorized: &[String],
    key: &str,
    endpoint: &str,
) -> Result<saiakera::media_recipe::ComfyRecipeOutcome, saiakera::jobs::JobError> {
    let ctx = OperationContext::with_default_budget();
    let mut hook = |_: saiakera::jobs::ExecPoint| Ok(());
    execute_recipe_plan(
        plan,
        descriptor,
        snapshot,
        authorized,
        store,
        &JobGrant::owner("alice"),
        DATE,
        frames(10),
        EXPIRES,
        key,
        config(endpoint),
        &ctx,
        &mut hook,
    )
}

#[test]
fn library_execute_publishes_portrait_from_short_semantic_request() {
    let server = start_server();
    let dir = tmpdir("happy");
    let store =
        JobStore::open(dir.join("jobs"), "project-recipe", frames(1000)).expect("open job store");
    let descriptor = portrait_recipe();
    let snapshot = pinned_snapshot();
    let plan = compile_recipe_plan(&descriptor, &request(), Some(&snapshot), None)
        .expect("compile against the pinned catalog");
    assert_eq!(plan.capability, "comfy-image-v1");
    assert_eq!(plan.recipe_id, "character-portrait");

    let outcome = execute(
        &store,
        &plan,
        &descriptor,
        Some(&snapshot),
        &[],
        "portrait-k1",
        &server.endpoint,
    )
    .expect("recipe executes against the fake ComfyUI");
    assert!(outcome.outcome.created);
    assert!(outcome.outcome.executed.rendered);
    assert_eq!(outcome.outcome.executed.view.state, JobState::Complete);
    verify_receipt(
        &outcome.outcome.executed.receipt,
        &outcome.outcome.executed.handle,
    )
    .expect("receipt verifies");
    let artifact = store
        .open_artifact(
            &outcome.outcome.executed.handle,
            &JobGrant::owner("alice"),
            DATE,
        )
        .expect("open artifact");
    let bytes = std::fs::read(&artifact).expect("read artifact");
    assert_eq!(bytes, mock_image(), "published bytes are the server image");
    let evidence = outcome.outcome.evidence.expect("render evidence");
    assert_eq!(evidence.prompt_id, "prompt-1");
    assert_eq!(evidence.server_version, "0.49.3-mock-fixture");
    assert_eq!(evidence.workflow_digest, plan.template_digest);
    assert_eq!(
        evidence.image_blake3,
        outcome.outcome.executed.handle.blake3_hex
    );
    assert_eq!(
        server.state.posts.load(Ordering::SeqCst),
        1,
        "exactly one submission"
    );
    let posted = server
        .state
        .last_graph
        .lock()
        .expect("posted graph")
        .clone();
    assert_eq!(
        posted["4"]["inputs"]["ckpt_name"],
        json!("pinned.safetensors")
    );
    assert_eq!(posted["6"]["inputs"]["text"], json!(PROMPT));
    assert_eq!(posted["3"]["inputs"]["seed"], json!(7));
    assert_eq!(
        posted, plan.workflow,
        "the server received the bound plan graph"
    );
}

#[test]
fn execution_refusals_happen_before_any_submission() {
    let server = start_server();
    let dir = tmpdir("refusals");
    let store =
        JobStore::open(dir.join("jobs"), "project-recipe", frames(1000)).expect("open job store");
    let descriptor = portrait_recipe();
    let snapshot = pinned_snapshot();

    // Tampered plan: the digest no longer matches its contents.
    let mut plan =
        compile_recipe_plan(&descriptor, &request(), Some(&snapshot), None).expect("compile");
    plan.prompt = "a completely different portrait".to_string();
    let err = execute(
        &store,
        &plan,
        &descriptor,
        Some(&snapshot),
        &[],
        "k-tamper",
        &server.endpoint,
    )
    .expect_err("tampered plan refused");
    assert_eq!(err.code, COMFY_RECIPE_STALE_PLAN);

    // Stale catalog: compiled under the pinned revision, the
    // observed snapshot has since moved.
    let plan =
        compile_recipe_plan(&descriptor, &request(), Some(&snapshot), None).expect("compile");
    let moved = moved_snapshot();
    let err = execute(
        &store,
        &plan,
        &descriptor,
        Some(&moved),
        &[],
        "k-stale",
        &server.endpoint,
    )
    .expect_err("stale catalog refused");
    assert_eq!(err.code, COMFY_RECIPE_STALE_PLAN);

    // Missing model at run: snapshot-less plan, observed
    // catalog without the named checkpoint.
    let plan = compile_recipe_plan(&descriptor, &request(), None, None).expect("compile offline");
    let modelless = modelless_snapshot();
    let err = execute(
        &store,
        &plan,
        &descriptor,
        Some(&modelless),
        &[],
        "k-model",
        &server.endpoint,
    )
    .expect_err("missing model refused");
    assert_eq!(err.code, saiakera::media_comfy::COMFY_MODEL_MISSING);

    // Paid node without run-time authorization.
    let mut paid_descriptor = portrait_recipe();
    paid_descriptor.paid_node_classes = vec!["KSampler".to_string()];
    let mut paid_request = request();
    paid_request.authorized = vec!["KSampler".to_string()];
    let paid_plan = compile_recipe_plan(&paid_descriptor, &paid_request, None, None)
        .expect("compile with compile-time authorization");
    let err = execute(
        &store,
        &paid_plan,
        &descriptor,
        None,
        &[],
        "k-paid",
        &server.endpoint,
    )
    .expect_err("unauthorized paid node refused at run");
    assert_eq!(err.code, COMFY_RECIPE_PAID_UNAUTHORIZED);

    assert_eq!(
        server.state.posts.load(Ordering::SeqCst),
        0,
        "no refusal leg submitted anything"
    );
}

fn run_cli(args: &[String]) -> (bool, String, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_saiakera"))
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .expect("spawn saiakera");
    (
        output.status.success(),
        String::from_utf8_lossy(&output.stdout).to_string(),
        String::from_utf8_lossy(&output.stderr).to_string(),
    )
}

fn parse_json(text: &str, what: &str) -> Value {
    serde_json::from_str(text.trim()).unwrap_or_else(|_| panic!("{what} is not JSON: {text}"))
}

fn error_code(stderr: &str) -> String {
    let value = parse_json(stderr, "stderr error");
    value["error"]["code"]
        .as_str()
        .unwrap_or_else(|| panic!("no error code in: {stderr}"))
        .to_string()
}

#[test]
fn cli_describe_plan_run_parity_and_pre_effect_refusals() {
    let server = start_server();
    let dir = tmpdir("cli");
    let catalog_path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("sdk/typescript/fixtures/comfy-object-info.json");
    let catalog = format!("--catalog={}", catalog_path.display());
    let snapshot = pinned_snapshot();
    let cli = |args: &[&str]| -> (bool, String, String) {
        run_cli(&args.iter().map(|arg| arg.to_string()).collect::<Vec<_>>())
    };

    // Describe snapshot-less: descriptor plus unknown readiness,
    // capability named apart from the recipe, no server needed.
    let (ok, stdout, stderr) = cli(&["media", "recipe", "describe", "--catalog=none"]);
    assert!(ok, "snapshot-less describe succeeds: {stderr}");
    let report = parse_json(&stdout, "describe report");
    assert_eq!(report["schema"], "saiakera.comfy-media-recipe-describe.v1");
    assert_eq!(report["recipe"]["recipe_id"], "character-portrait");
    assert_eq!(report["recipe"]["capability"], "comfy-image-v1");
    assert_eq!(
        report["recipe"]["requirements"]["schema"],
        "saiakera.comfy-graph-requirements.v1"
    );
    assert_eq!(report["readiness"]["status"], "unknown");
    assert_eq!(report["catalog_revision"], "");

    // Describe against the pinned catalog file: ready with the
    // model named, blocked without it.
    let (ok, stdout, stderr) = cli(&[
        "media",
        "recipe",
        "describe",
        &catalog,
        "--model=pinned.safetensors",
    ]);
    assert!(ok, "catalog describe succeeds: {stderr}");
    let report = parse_json(&stdout, "catalog describe report");
    assert_eq!(report["readiness"]["status"], "ready", "{report}");
    assert_eq!(report["catalog_revision"], snapshot.revision());
    let (ok, stdout, stderr) = cli(&["media", "recipe", "describe", &catalog]);
    assert!(ok, "unnamed-model describe is data: {stderr}");
    assert_eq!(
        parse_json(&stdout, "unnamed describe")["readiness"]["status"],
        "blocked"
    );

    // Unknown recipe id refuses with its stable code.
    let (ok, stdout, stderr) = cli(&[
        "media",
        "recipe",
        "describe",
        "--catalog=none",
        "--recipe=no-such-recipe",
    ]);
    assert!(!ok);
    assert!(stdout.trim().is_empty());
    assert_eq!(error_code(&stderr), "comfy_recipe_unknown");

    // Plan snapshot-less through the CLI equals the library plan.
    let (ok, stdout, stderr) = cli(&[
        "media",
        "recipe",
        "plan",
        &format!("--prompt={PROMPT}"),
        "--model=pinned.safetensors",
        "--seed=7",
        "--catalog=none",
    ]);
    assert!(ok, "snapshot-less plan succeeds: {stderr}");
    let cli_plan = parse_json(&stdout, "cli plan");
    let descriptor = portrait_recipe();
    let library_plan =
        compile_recipe_plan(&descriptor, &request(), None, None).expect("library plan");
    assert_eq!(
        cli_plan,
        serde_json::to_value(&library_plan).expect("library plan value"),
        "CLI and library compile the identical plan"
    );
    let plan_path = dir.join("portrait-plan.json");
    std::fs::write(
        &plan_path,
        serde_json::to_vec_pretty(&library_plan).expect("plan bytes"),
    )
    .expect("write plan");
    let plan_arg = plan_path.to_string_lossy().to_string();

    // Plan refusals: missing model against the catalog file and
    // a stale expected revision.
    let (ok, stdout, stderr) = cli(&[
        "media",
        "recipe",
        "plan",
        &format!("--prompt={PROMPT}"),
        "--model=absent.safetensors",
        &catalog,
    ]);
    assert!(!ok);
    assert!(stdout.trim().is_empty());
    assert_eq!(error_code(&stderr), "comfy_model_missing");
    let (ok, _, stderr) = cli(&[
        "media",
        "recipe",
        "plan",
        &format!("--prompt={PROMPT}"),
        "--model=pinned.safetensors",
        &catalog,
        &format!("--expected-revision={}", "0".repeat(64)),
    ]);
    assert!(!ok);
    assert_eq!(error_code(&stderr), "comfy_prompt_stale", "{stderr}");

    // Run the plan against the fake endpoint (live catalog):
    // portrait published through the job store.
    let store_dir = dir.join("store");
    let store_arg = store_dir.to_string_lossy().to_string();
    let endpoint = format!("--endpoint={}", server.endpoint);
    let (ok, stdout, stderr) = cli(&[
        "media",
        "recipe",
        "run",
        &plan_arg,
        &store_arg,
        "--idempotency-key=cli-portrait-1",
        "--expires=2026-12-31",
        &endpoint,
    ]);
    assert!(ok, "recipe run succeeds: {stderr}");
    let run = parse_json(&stdout, "run report");
    assert_eq!(run["recipe"]["recipe_id"], "character-portrait");
    assert_eq!(run["recipe"]["capability"], "comfy-image-v1");
    assert_eq!(run["recipe"]["plan_digest"], library_plan.plan_digest);
    assert_eq!(run["job"]["state"], "complete");
    assert_eq!(run["rendered"], true);
    assert_eq!(run["comfy"]["prompt_id"], "prompt-1");
    let expected_image = blake3::hash(&mock_image()).to_hex().to_string();
    assert_eq!(run["handle"]["blake3_hex"], expected_image);
    assert_eq!(server.state.posts.load(Ordering::SeqCst), 1);

    // Tampered plan file: refused before the store exists.
    let mut tampered: Value = serde_json::to_value(&library_plan).expect("plan value");
    tampered["prompt"] = json!("a tampered portrait request");
    let tampered_path = dir.join("tampered-plan.json");
    std::fs::write(
        &tampered_path,
        serde_json::to_vec_pretty(&tampered).expect("tampered bytes"),
    )
    .expect("write tampered plan");
    let refused_store = dir.join("store-tampered");
    let (ok, stdout, stderr) = cli(&[
        "media",
        "recipe",
        "run",
        &tampered_path.to_string_lossy(),
        &refused_store.to_string_lossy(),
        "--idempotency-key=cli-portrait-2",
        "--expires=2026-12-31",
        &endpoint,
    ]);
    assert!(!ok);
    assert!(stdout.trim().is_empty());
    assert_eq!(error_code(&stderr), COMFY_RECIPE_STALE_PLAN, "{stderr}");
    assert!(
        !refused_store.exists(),
        "a refused run creates no store directory"
    );

    // Paid plan (minted by the library against a descriptor
    // variant declaring KSampler paid): refused at run without
    // --authorized, again with no store created.
    let mut paid_descriptor = portrait_recipe();
    paid_descriptor.paid_node_classes = vec!["KSampler".to_string()];
    let mut paid_request = request();
    paid_request.authorized = vec!["KSampler".to_string()];
    let paid_plan = compile_recipe_plan(&paid_descriptor, &paid_request, None, None)
        .expect("paid plan compiles with authorization");
    let paid_path = dir.join("paid-plan.json");
    std::fs::write(
        &paid_path,
        serde_json::to_vec_pretty(&paid_plan).expect("paid plan bytes"),
    )
    .expect("write paid plan");
    let paid_store = dir.join("store-paid");
    let (ok, stdout, stderr) = cli(&[
        "media",
        "recipe",
        "run",
        &paid_path.to_string_lossy(),
        &paid_store.to_string_lossy(),
        "--idempotency-key=cli-portrait-3",
        "--expires=2026-12-31",
        "--catalog=none",
        &endpoint,
    ]);
    assert!(!ok);
    assert!(stdout.trim().is_empty());
    assert_eq!(
        error_code(&stderr),
        COMFY_RECIPE_PAID_UNAUTHORIZED,
        "{stderr}"
    );
    assert!(!paid_store.exists(), "a paid-refused run creates no store");
    assert_eq!(
        server.state.posts.load(Ordering::SeqCst),
        1,
        "refusals submitted nothing beyond the one happy run"
    );

    // Discovery: the run operation describes with its gates.
    let (ok, stdout, stderr) = cli(&["capabilities", "--describe", "media-recipe-run"]);
    assert!(ok, "describe media-recipe-run: {stderr}");
    let card = parse_json(&stdout, "operation card");
    assert_eq!(card["name"], "media-recipe-run");
    assert!(
        card["errors"]
            .as_array()
            .expect("errors array")
            .iter()
            .any(|code| code == COMFY_RECIPE_STALE_PLAN)
    );
    assert!(
        card["inputs"]
            .as_array()
            .expect("inputs array")
            .iter()
            .any(|input| input["name"] == "plan")
    );
}

#[test]
fn descriptor_and_plan_wire_round_trip_through_json() {
    let descriptor = portrait_recipe();
    let plan = compile_recipe_plan(&descriptor, &request(), None, None).expect("compile");
    let value = serde_json::to_value(&plan).expect("plan value");
    let back: ComfyRecipePlan = serde_json::from_value(value).expect("plan decodes");
    assert_eq!(back, plan);
    assert_eq!(back.compute_digest(), plan.plan_digest);
}
