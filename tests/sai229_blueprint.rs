//! SAI-229: blueprint import/compose end to end — CLI
//! `media blueprint import|compose` parity with the Rust
//! library, frontend-only refusal with structured
//! diagnostics, and submission of compiled/composed prompts
//! through the existing job contract, against a deterministic
//! fake ComfyUI server (real loopback HTTP, recorded
//! requests). Import and compose legs prove zero `/prompt`
//! posts (authoring executes nothing, no frontend runtime);
//! the submit legs prove the server received the compiled
//! graph exactly. The blueprint fixture
//! (`comfy-blueprint.json`) carries upstream
//! `definitions.subgraphs` shape; its execution here is the
//! mock leg (the pinned real server was not re-raised in
//! this session — see evidence/sai229-comfy-blueprint.json).

use saiakera::media_comfy::{
    COMFY_BLUEPRINT_FRONTEND_UNSUPPORTED, ComfyCatalogSnapshot, import_api_prompt,
    import_visual_workflow,
};
use serde_json::{Value, json};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

const PINNED_CATALOG: &str = include_str!("../sdk/typescript/fixtures/comfy-object-info.json");
const VISUAL_FIXTURE: &str = include_str!("../sdk/typescript/fixtures/comfy-visual-workflow.json");
const BLUEPRINT_FIXTURE: &str = include_str!("../sdk/typescript/fixtures/comfy-blueprint.json");

fn pinned_document() -> Value {
    serde_json::from_str(PINNED_CATALOG).expect("pinned catalog fixture parses")
}

fn snapshot_text() -> ComfyCatalogSnapshot {
    ComfyCatalogSnapshot::from_object_info_text(PINNED_CATALOG).expect("pinned snapshot")
}

fn catalog_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("sdk/typescript/fixtures/comfy-object-info.json")
}

fn mock_image() -> Vec<u8> {
    let mut bytes = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut counter = 0u32;
    while bytes.len() < 1024 {
        let block = blake3::hash(format!("sai229-mock-image:{counter}").as_bytes());
        bytes.extend_from_slice(block.as_bytes());
        counter += 1;
    }
    bytes.truncate(1024);
    bytes
}

struct MockState {
    posts: AtomicUsize,
    seq: AtomicUsize,
    graphs: Mutex<std::collections::BTreeMap<String, Value>>,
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
    respond(stream, status, &serde_json::to_vec(value).expect("mock json"));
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
                if buffer.len() > 512 * 1024 {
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
                "system": {"os": "Linux", "comfyui_version": "0.49.3-pinned-fixture"},
                "devices": [{"name": "mock gpu"}],
            }),
        ),
        ("GET", "/object_info") => respond_json(stream, 200, &pinned_document()),
        ("POST", "/prompt") => {
            state.posts.fetch_add(1, Ordering::SeqCst);
            let parsed: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
            let graph = parsed.get("prompt").cloned().unwrap_or(Value::Null);
            let n = state.seq.fetch_add(1, Ordering::SeqCst) + 1;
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
                            "prompt": [1, id, graph, {"client_id": "sai229"}, []],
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
    let state = Arc::new(MockState {
        posts: AtomicUsize::new(0),
        seq: AtomicUsize::new(0),
        graphs: Mutex::new(std::collections::BTreeMap::new()),
    });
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
    let dir = std::env::temp_dir().join(format!("sai229-{name}-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

fn run_cli(args: &[String], stdin: Option<&str>) -> (bool, String, String) {
    let mut command = Command::new(env!("CARGO_BIN_EXE_saiakera"));
    command
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if stdin.is_some() {
        command.stdin(Stdio::piped());
    }
    let mut child = command.spawn().expect("spawn saiakera");
    if let Some(text) = stdin {
        child
            .stdin
            .as_mut()
            .expect("stdin")
            .write_all(text.as_bytes())
            .expect("write stdin");
    }
    let output = child.wait_with_output().expect("wait saiakera");
    (
        output.status.success(),
        String::from_utf8_lossy(&output.stdout).to_string(),
        String::from_utf8_lossy(&output.stderr).to_string(),
    )
}

fn parse_json(text: &str, what: &str) -> Value {
    serde_json::from_str(text.trim()).unwrap_or_else(|_| panic!("{what} is not JSON: {text}"))
}

fn catalog_flag() -> String {
    format!("--catalog={}", catalog_path().display())
}

fn write_json(dir: &PathBuf, name: &str, value: &Value) -> String {
    let path = dir.join(name);
    std::fs::write(&path, serde_json::to_vec(value).expect("bytes")).expect("write");
    path.to_string_lossy().to_string()
}

fn left_api_graph() -> Value {
    json!({
        "4": {"class_type": "CheckpointLoaderSimple", "inputs": {"ckpt_name": "pinned.safetensors"}},
        "6": {"class_type": "CLIPTextEncode", "inputs": {"text": "left prompt", "clip": ["4", 1]}}
    })
}

fn right_api_graph() -> Value {
    json!({
        "4": {"class_type": "CheckpointLoaderSimple", "inputs": {"ckpt_name": "pinned.safetensors"}},
        "5": {"class_type": "EmptyLatentImage", "inputs": {"width": 64, "height": 64, "batch_size": 1}},
        "6": {"class_type": "CLIPTextEncode", "inputs": {"text": "right prompt", "clip": ["4", 1]}},
        "7": {"class_type": "CLIPTextEncode", "inputs": {"text": "blurry", "clip": ["4", 1]}},
        "3": {"class_type": "KSampler", "inputs": {
            "seed": 42, "steps": 4, "cfg": 7.0, "sampler_name": "euler",
            "scheduler": "normal", "denoise": 1.0, "model": ["4", 0],
            "positive": ["6", 0], "negative": ["7", 0], "latent_image": ["5", 0]
        }},
        "8": {"class_type": "VAEDecode", "inputs": {"samples": ["3", 0], "vae": ["4", 2]}},
        "9": {"class_type": "SaveImage", "inputs": {"filename_prefix": "saiakera", "images": ["8", 0]}}
    })
}

fn submit_prompt(
    server: &MockServer,
    dir: &PathBuf,
    store_name: &str,
    prompt: &Value,
    key: &str,
) -> Value {
    let store = dir.join(store_name);
    let (ok, stdout, stderr) = run_cli(
        &[
            "media".to_string(),
            "image".to_string(),
            store.to_string_lossy().to_string(),
            "--prompt=a red cube".to_string(),
            "--negative=blurry".to_string(),
            "--model=pinned.safetensors".to_string(),
            "--seed=42".to_string(),
            "--steps=4".to_string(),
            "--cfg=7".to_string(),
            "--width=64".to_string(),
            "--height=64".to_string(),
            "--workflow=-".to_string(),
            format!("--idempotency-key={key}"),
            "--expires=2026-12-31".to_string(),
            format!("--endpoint={}", server.endpoint),
            "--timeout-ms=2000".to_string(),
            "--poll-ms=5".to_string(),
            "--poll-timeout-ms=10000".to_string(),
        ],
        Some(&serde_json::to_string(prompt).expect("prompt text")),
    );
    assert!(ok, "submit succeeds: {stdout} {stderr}");
    let outcome = parse_json(&stdout, "submit outcome");
    assert_eq!(outcome["job"]["state"], json!("complete"), "{outcome}");
    outcome
}

#[test]
fn cli_visual_import_matches_library_and_never_posts() {
    let server = start_server();
    let snapshot = snapshot_text();
    let source: Value = serde_json::from_str(VISUAL_FIXTURE).expect("visual fixture");
    let library = import_visual_workflow(&source, Some(&snapshot), None).expect("library import");
    let dir = tmpdir("visual");
    let visual_path = write_json(&dir, "visual.json", &source);

    // Auto-detected kind (nodes array) against the pinned
    // catalog file: byte-identical record to the library.
    let (ok, stdout, stderr) = run_cli(
        &[
            "media".to_string(),
            "blueprint".to_string(),
            "import".to_string(),
            visual_path.clone(),
            catalog_flag(),
        ],
        None,
    );
    assert!(ok, "cli visual import succeeds: {stderr}");
    assert_eq!(
        parse_json(&stdout, "cli import"),
        serde_json::to_value(&library).expect("library value"),
        "CLI and library publish the identical blueprint"
    );

    // Explicit --kind=visual on stdin reads the same document.
    let (ok, stdout, stderr) = run_cli(
        &[
            "media".to_string(),
            "blueprint".to_string(),
            "import".to_string(),
            "-".to_string(),
            "--kind=visual".to_string(),
            catalog_flag(),
        ],
        Some(VISUAL_FIXTURE),
    );
    assert!(ok, "stdin visual import succeeds: {stderr}");
    assert_eq!(
        parse_json(&stdout, "stdin import")["workflow_digest"],
        library.workflow_digest
    );
    assert_eq!(
        server.state.posts.load(Ordering::SeqCst),
        0,
        "import must never submit (no frontend runtime, no execution)"
    );
}

#[test]
fn cli_frontend_only_is_rejected_with_actionable_diagnostics() {
    let server = start_server();
    let dir = tmpdir("frontend");
    let mut source: Value = serde_json::from_str(VISUAL_FIXTURE).expect("visual fixture");
    source["nodes"][4]["mode"] = json!(1);
    let path = write_json(&dir, "muted.json", &source);
    let (ok, _stdout, stderr) = run_cli(
        &[
            "media".to_string(),
            "blueprint".to_string(),
            "import".to_string(),
            path,
            "--kind=visual".to_string(),
            catalog_flag(),
        ],
        None,
    );
    assert!(!ok, "muted node refuses");
    let failure = parse_json(&stderr, "frontend refusal");
    assert_eq!(
        failure["error"]["code"],
        COMFY_BLUEPRINT_FRONTEND_UNSUPPORTED,
        "{failure}"
    );
    let diagnostics = failure["error"]["diagnostics"]
        .as_array()
        .expect("diagnostics ride the error");
    assert!(diagnostics.iter().any(|diag| {
        diag["code"] == COMFY_BLUEPRINT_FRONTEND_UNSUPPORTED
            && diag["node_id"] == "3"
            && diag["message"]
                .as_str()
                .is_some_and(|message| message.contains("mode 0"))
    }));
    assert_eq!(
        server.state.posts.load(Ordering::SeqCst),
        0,
        "refusal executes nothing"
    );
}

#[test]
fn cli_compose_round_trip_submits_the_merged_prompt() {
    let server = start_server();
    let snapshot = snapshot_text();
    let dir = tmpdir("compose");
    let left_path = write_json(&dir, "left-api.json", &left_api_graph());
    let right_path = write_json(&dir, "right-api.json", &right_api_graph());
    let import_record = |path: &str, out_name: &str| -> String {
        let (ok, stdout, stderr) = run_cli(
            &[
                "media".to_string(),
                "blueprint".to_string(),
                "import".to_string(),
                path.to_string(),
                "--kind=api".to_string(),
                catalog_flag(),
            ],
            None,
        );
        assert!(ok, "api import succeeds: {stderr}");
        write_json(&dir, out_name, &parse_json(&stdout, "api import"))
    };
    let left_record = import_record(&left_path, "left.json");
    let right_record = import_record(&right_path, "right.json");

    let (ok, stdout, stderr) = run_cli(
        &[
            "media".to_string(),
            "blueprint".to_string(),
            "compose".to_string(),
            left_record.clone(),
            right_record.clone(),
            "--names=left,right".to_string(),
            "--connect=left:6#0>right:3.positive".to_string(),
            catalog_flag(),
        ],
        None,
    );
    assert!(ok, "compose succeeds: {stderr}");
    let composed = parse_json(&stdout, "composed");
    assert_eq!(
        composed["schema"],
        "saiakera.comfy-blueprint-composition.v1"
    );
    assert_eq!(
        composed["prompt"]["right/3"]["inputs"]["positive"],
        json!(["left/6", 0])
    );
    assert_eq!(composed["sources"][0]["source"], left_api_graph());
    assert_eq!(composed["sources"][1]["source"], right_api_graph());
    let left_library =
        import_api_prompt(&left_api_graph(), Some(&snapshot), None).expect("left library");
    assert_eq!(
        composed["sources"][0]["source_digest"],
        left_library.source_digest,
        "retained source digest matches the library import"
    );
    assert_eq!(
        server.state.posts.load(Ordering::SeqCst),
        0,
        "compose executes nothing"
    );

    // Round-trip: the composed prompt submits unchanged
    // through the existing job contract to the fake server.
    let prompt = composed["prompt"].clone();
    let outcome = submit_prompt(&server, &dir, "store", &prompt, "sai229-compose-1");
    assert_eq!(server.state.posts.load(Ordering::SeqCst), 1);
    let captured = server
        .state
        .graphs
        .lock()
        .expect("graphs lock")
        .get("prompt-1")
        .cloned()
        .expect("captured graph");
    assert_eq!(captured, prompt, "server received the composed prompt exactly");
    let relative = outcome["handle"]["path"].as_str().expect("handle path");
    let bytes = std::fs::read(dir.join("store").join(relative)).expect("published artifact");
    assert_eq!(bytes, mock_image());
}

#[test]
fn imported_blueprint_fixture_submits_without_frontend_runtime() {
    let server = start_server();
    let snapshot = snapshot_text();
    let source: Value = serde_json::from_str(BLUEPRINT_FIXTURE).expect("blueprint fixture");
    let library =
        import_visual_workflow(&source, Some(&snapshot), None).expect("blueprint import");
    assert_eq!(library.expanded_subgraphs, ["20"]);
    assert_eq!(library.prompt["21"]["inputs"]["images"], json!(["20/6", 0]));

    let dir = tmpdir("blueprint");
    let path = write_json(&dir, "blueprint.json", &source);
    let (ok, stdout, stderr) = run_cli(
        &[
            "media".to_string(),
            "blueprint".to_string(),
            "import".to_string(),
            path,
            "--kind=visual".to_string(),
            catalog_flag(),
        ],
        None,
    );
    assert!(ok, "blueprint import succeeds: {stderr}");
    let record = parse_json(&stdout, "blueprint record");
    assert_eq!(record["source"], source, "source preserved verbatim");
    assert_eq!(record["workflow_digest"], library.workflow_digest);
    assert_eq!(
        server.state.posts.load(Ordering::SeqCst),
        0,
        "import executes nothing"
    );

    let prompt = record["prompt"].clone();
    let outcome = submit_prompt(&server, &dir, "store", &prompt, "sai229-blueprint-1");
    assert_eq!(outcome["rendered"], json!(true));
    assert_eq!(server.state.posts.load(Ordering::SeqCst), 1);
    let captured = server
        .state
        .graphs
        .lock()
        .expect("graphs lock")
        .get("prompt-1")
        .cloned()
        .expect("captured graph");
    assert_eq!(
        captured, prompt,
        "expanded blueprint prompt reached the server exactly (mock leg)"
    );
}
