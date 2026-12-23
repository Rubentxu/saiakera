//! SAI-228: typed Comfy workflow composition end to end —
//! Rust prompt validation against the authoritative catalog
//! revision and submission of a composed graph through the
//! existing job contract, against a deterministic fake
//! ComfyUI server (real loopback HTTP, recorded requests).
//!
//! The catalog document is the SDK's pinned observation
//! (`sdk/typescript/fixtures/comfy-object-info.json`, the
//! single source the generated TS bindings come from): this
//! suite asserts the Rust snapshot revision and the recorded
//! binding revision are the same value, so the two surfaces
//! cannot silently drift apart. Validation legs prove zero
//! `/prompt` posts (authoring executes nothing); the submit
//! leg proves the server received the composed graph exactly
//! and published the mock image through the job store.

use saiakera::media_comfy::{COMFY_PROMPT_STALE, COMFY_PROMPT_TYPE_MISMATCH, ComfyCatalogSnapshot};
use serde_json::{Value, json};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

const PINNED_CATALOG: &str = include_str!("../sdk/typescript/fixtures/comfy-object-info.json");
const PINNED_BINDINGS: &str = include_str!("../sdk/typescript/src/comfy-bindings.ts");

fn pinned_document() -> Value {
    serde_json::from_str(PINNED_CATALOG).expect("pinned catalog fixture parses")
}

fn mock_image() -> Vec<u8> {
    let mut bytes = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut counter = 0u32;
    while bytes.len() < 1024 {
        let block = blake3::hash(format!("sai228-mock-image:{counter}").as_bytes());
        bytes.extend_from_slice(block.as_bytes());
        counter += 1;
    }
    bytes.truncate(1024);
    bytes
}

struct MockState {
    posts: AtomicUsize,
    seq: AtomicUsize,
    last_graph: Mutex<Value>,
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
                "system": {"os": "Linux", "comfyui_version": "0.49.3-pinned-fixture"},
                "devices": [{"name": "mock gpu"}],
            }),
        ),
        ("GET", "/object_info") => respond_json(stream, 200, &pinned_document()),
        ("POST", "/prompt") => {
            state.posts.fetch_add(1, Ordering::SeqCst);
            let parsed: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
            let graph = parsed.get("prompt").cloned().unwrap_or(Value::Null);
            *state.last_graph.lock().expect("graph lock") = graph.clone();
            let n = state.seq.fetch_add(1, Ordering::SeqCst) + 1;
            state
                .last_graphs()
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
            let graphs = state.last_graphs().lock().expect("graphs lock");
            match graphs.get(id) {
                Some(graph) => {
                    let mut all = serde_json::Map::new();
                    all.insert(
                        id.to_string(),
                        json!({
                            "prompt": [1, id, graph, {"client_id": "sai228"}, []],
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

impl MockState {
    fn last_graphs(&self) -> &Mutex<std::collections::BTreeMap<String, Value>> {
        &self.graphs
    }
}

fn start_server() -> MockServer {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind fake ComfyUI");
    let port = listener.local_addr().expect("addr").port();
    let state = Arc::new(MockState {
        posts: AtomicUsize::new(0),
        seq: AtomicUsize::new(0),
        last_graph: Mutex::new(Value::Null),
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
    let dir = std::env::temp_dir().join(format!("sai228-{name}-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

/// The composed concrete graph the TS builder emits for the
/// approved shape (seed parameterized for the u64 leg).
fn concrete_graph(seed: Value) -> Value {
    json!({
        "4": {"class_type": "CheckpointLoaderSimple", "inputs": {"ckpt_name": "pinned.safetensors"}},
        "5": {"class_type": "EmptyLatentImage", "inputs": {"width": 64, "height": 64, "batch_size": 1}},
        "6": {"class_type": "CLIPTextEncode", "inputs": {"text": "a red cube", "clip": ["4", 1]}},
        "7": {"class_type": "CLIPTextEncode", "inputs": {"text": "blurry", "clip": ["4", 1]}},
        "3": {"class_type": "KSampler", "inputs": {
            "seed": seed, "steps": 4, "cfg": 7.0, "sampler_name": "euler",
            "scheduler": "normal", "denoise": 1.0, "model": ["4", 0],
            "positive": ["6", 0], "negative": ["7", 0], "latent_image": ["5", 0]
        }},
        "8": {"class_type": "VAEDecode", "inputs": {"samples": ["3", 0], "vae": ["4", 2]}},
        "9": {"class_type": "SaveImage", "inputs": {"filename_prefix": "saiakera", "images": ["8", 0]}}
    })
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

fn snapshot() -> ComfyCatalogSnapshot {
    ComfyCatalogSnapshot::from_object_info(&pinned_document()).expect("pinned snapshot")
}

#[test]
fn pinned_revision_matches_generated_bindings() {
    let snap = snapshot();
    let needle = format!("COMFY_CATALOG_REVISION = \"{}\"", snap.revision());
    assert!(
        PINNED_BINDINGS.contains(&needle),
        "generated TS bindings must record the Rust snapshot revision {needle}"
    );
    assert_eq!(snap.node_count(), 8);
    assert_eq!(snap.model_count(), 3);
}

#[test]
fn cli_validate_matches_library_and_never_posts() {
    let server = start_server();
    let snap = snapshot();
    let graph = concrete_graph(json!(42));
    let library = snap
        .validate_prompt(&graph, Some(snap.revision()))
        .expect("library report");
    assert!(library.valid, "{:?}", library.diagnostics);
    assert_eq!(server.state.posts.load(Ordering::SeqCst), 0);

    let dir = tmpdir("validate");
    let graph_path = dir.join("graph.json");
    std::fs::write(
        &graph_path,
        serde_json::to_vec(&graph).expect("graph bytes"),
    )
    .expect("write graph");
    let endpoint = format!("--endpoint={}", server.endpoint);
    let revision = format!("--expected-revision={}", snap.revision());

    let (ok, stdout, stderr) = run_cli(
        &[
            "media".to_string(),
            "prompt".to_string(),
            "validate".to_string(),
            graph_path.to_string_lossy().to_string(),
            revision.clone(),
            endpoint.clone(),
        ],
        None,
    );
    assert!(ok, "file validate succeeds: {stderr}");
    assert_eq!(
        parse_json(&stdout, "cli validate report"),
        serde_json::to_value(&library).expect("library value"),
        "CLI and library publish the identical report"
    );

    // Stdin spelling (`-`) reads the same bounded document.
    let (ok, stdout, stderr) = run_cli(
        &[
            "media".to_string(),
            "prompt".to_string(),
            "validate".to_string(),
            "-".to_string(),
            endpoint.clone(),
        ],
        Some(&serde_json::to_string(&graph).expect("graph text")),
    );
    assert!(ok, "stdin validate succeeds: {stderr}");
    let stdin_report = parse_json(&stdout, "stdin validate report");
    assert_eq!(stdin_report["valid"], json!(true));
    assert_eq!(stdin_report["workflow_digest"], library.workflow_digest);

    // Stale revision is a structured refusal, still no post.
    let (ok, _stdout, stderr) = run_cli(
        &[
            "media".to_string(),
            "prompt".to_string(),
            "validate".to_string(),
            graph_path.to_string_lossy().to_string(),
            "--expected-revision=0000000000000000000000000000000000000000000000000000000000000000"
                .to_string(),
            endpoint.clone(),
        ],
        None,
    );
    assert!(!ok);
    let stale: Value = parse_json(&stderr, "stale error");
    assert_eq!(stale["error"]["code"], COMFY_PROMPT_STALE, "{stale}");

    // Semantically invalid graph: report-as-data with the
    // mismatch diagnostic (CLIP output into the MODEL input).
    let mut invalid = concrete_graph(json!(42));
    invalid["3"]["inputs"]["model"] = json!(["4", 1]);
    let invalid_path = dir.join("invalid.json");
    std::fs::write(&invalid_path, serde_json::to_vec(&invalid).expect("bytes"))
        .expect("write invalid");
    let (ok, stdout, stderr) = run_cli(
        &[
            "media".to_string(),
            "prompt".to_string(),
            "validate".to_string(),
            invalid_path.to_string_lossy().to_string(),
            endpoint.clone(),
        ],
        None,
    );
    assert!(ok, "invalid report is data: {stderr}");
    let report = parse_json(&stdout, "invalid report");
    assert_eq!(report["valid"], json!(false));
    let codes: Vec<&str> = report["diagnostics"]
        .as_array()
        .expect("diagnostics")
        .iter()
        .filter_map(|diag| diag["code"].as_str())
        .collect();
    assert!(codes.contains(&COMFY_PROMPT_TYPE_MISMATCH), "{codes:?}");
    assert_eq!(
        server.state.posts.load(Ordering::SeqCst),
        0,
        "validation must never submit (authoring executes nothing)"
    );
}

#[test]
fn cli_submit_composed_graph_via_stdin_publishes_artifact() {
    let server = start_server();
    let dir = tmpdir("submit");
    let store = dir.join("store");
    let graph = concrete_graph(json!(42));
    let graph_text = serde_json::to_string(&graph).expect("graph text");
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
            "--idempotency-key=k1".to_string(),
            "--expires=2026-12-31".to_string(),
            format!("--endpoint={}", server.endpoint),
            "--timeout-ms=2000".to_string(),
            "--poll-ms=5".to_string(),
            "--poll-timeout-ms=10000".to_string(),
        ],
        Some(&graph_text),
    );
    assert!(ok, "submit succeeds: {stdout} {stderr}");
    let outcome = parse_json(&stdout, "submit outcome");
    assert_eq!(outcome["job"]["state"], json!("complete"), "{outcome}");
    assert_eq!(outcome["rendered"], json!(true));
    assert_eq!(
        server.state.posts.load(Ordering::SeqCst),
        1,
        "exactly one submission"
    );
    let captured = server
        .state
        .last_graph
        .lock()
        .expect("captured lock")
        .clone();
    assert_eq!(
        captured, graph,
        "the server received the composed graph exactly"
    );
    let relative = outcome["handle"]["path"].as_str().expect("handle path");
    let bytes = std::fs::read(store.join(relative)).expect("read published artifact");
    assert_eq!(bytes, mock_image(), "published bytes are the server image");
    assert_eq!(
        outcome["handle"]["blake3_hex"], outcome["comfy"]["image_blake3"],
        "job receipt and comfy evidence bind the same image"
    );
}

#[test]
fn big_seed_validates_but_v1_job_submission_refuses_without_posting() {
    let server = start_server();
    let snap = snapshot();
    // Graph level: the exact u64 seed validates digit for digit.
    let big_graph = concrete_graph(Value::Number(u64::MAX.into()));
    let report = snap.validate_prompt(&big_graph, None).expect("report");
    assert!(report.valid, "{:?}", report.diagnostics);
    let canonical = serde_json::to_string(&big_graph).expect("graph text");
    assert!(canonical.contains("18446744073709551615"), "{canonical}");

    // Job level (declared v1 tension): submission refuses the
    // same seed through the shared input and posts nothing.
    let dir = tmpdir("bigseed");
    let store = dir.join("store");
    let (ok, _stdout, stderr) = run_cli(
        &[
            "media".to_string(),
            "image".to_string(),
            store.to_string_lossy().to_string(),
            "--prompt=a red cube".to_string(),
            "--model=pinned.safetensors".to_string(),
            "--seed=18446744073709551615".to_string(),
            "--workflow=-".to_string(),
            "--idempotency-key=kbig".to_string(),
            "--expires=2026-12-31".to_string(),
            format!("--endpoint={}", server.endpoint),
        ],
        Some(&serde_json::to_string(&big_graph).expect("graph text")),
    );
    assert!(!ok, "oversized v1 seed refuses: {stderr}");
    assert!(stderr.contains("65535"), "{stderr}");
    assert_eq!(
        server.state.posts.load(Ordering::SeqCst),
        0,
        "refused before any submission"
    );
}
