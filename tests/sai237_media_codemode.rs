//! SAI-237: media operations composed inside the existing
//! isolated Code Mode (SAI-158 broker + SAI-157 OpenSandbox
//! guest) — `media_discover` → `media_prepare` →
//! `media_submit` → `inspect` against the mediated media
//! facade (SAI-225/227/231 semantics, a deterministic fake
//! ComfyUI behind the bound host executor).
//!
//! Offline legs drive the real broker core with no sandbox.
//! The live leg (`sai237_ac4_fresh_guest_over_real_sandbox`)
//! runs a fresh guest composition in a REAL OpenSandbox
//! session; run it escalated (host network namespace) with:
//!
//! ```text
//! SAI237_OPENSANDBOX_ENDPOINT=http://127.0.0.1:18099 \
//!   cargo test --features opensandbox --test sai237_media_codemode -- --nocapture
//! ```
//!
//! Without an endpoint the live leg asserts the precise
//! `NOT_RUN` diagnosis. Every session created here is
//! terminated and confirmed gone; evidence lines print as
//! `SAI237_EVIDENCE {json}`.

#![cfg(feature = "opensandbox")]

use saiakera::budget::Amount;
use saiakera::codemode::{
    cleanup_confirmed, run_code_mode, BrokerCore, CodeModeGrant, CodeModeSpec, MediaBinding,
    MediaExecutor, MEDIA_DETAIL_PREFIX, MEDIA_NOT_CONFIGURED, MISSING_GRANT, UNKNOWN_FIELD,
    UNKNOWN_FUNCTION,
};
use saiakera::jobs::{JobGrant, JobStore};
use saiakera::media_comfy::{ComfyCatalogSnapshot, ComfyConfig};
use saiakera::media_recipe::{execute_recipe_plan, portrait_recipe, ComfyRecipePlan};
use saiakera::operation::{OperationContext, OperationRegistry};
use saiakera::procedural::{OrreryParams, ParameterValues};
use saiakera::sandbox::{
    confirm_gone, count_sessions, CleanupState, OpenSandboxConfig, SandboxError, SANDBOX_NOT_RUN,
};
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

const PINNED_CATALOG: &str = include_str!("../sdk/typescript/fixtures/comfy-object-info.json");
const DATE: &str = "2026-12-23";
const EXPIRES: &str = "2026-12-31";
const PROMPT: &str = "portrait of a lighthouse keeper at dawn";
const MODEL: &str = "pinned.safetensors";
const TOKEN: &str = "test-token-0123456789abcdef";

fn evidence(phase: &str, value: Value) {
    let mut obj = serde_json::Map::new();
    obj.insert("phase".into(), Value::String(phase.into()));
    if let Value::Object(map) = value {
        for (k, v) in map {
            obj.insert(k, v);
        }
    }
    eprintln!("SAI237_EVIDENCE {}", Value::Object(obj));
}

fn pinned_document() -> Value {
    serde_json::from_str(PINNED_CATALOG).expect("pinned catalog fixture parses")
}

fn pinned_snapshot() -> ComfyCatalogSnapshot {
    ComfyCatalogSnapshot::from_object_info(&pinned_document()).expect("pinned snapshot")
}

fn frames(value: u64) -> Amount {
    Amount {
        amount_value: value,
        unit: "frames".to_string(),
    }
}

fn mock_image() -> Vec<u8> {
    let mut bytes = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut counter = 0u32;
    while bytes.len() < 1024 {
        let block = blake3::hash(format!("sai237-mock-image:{counter}").as_bytes());
        bytes.extend_from_slice(block.as_bytes());
        counter += 1;
    }
    bytes.truncate(1024);
    bytes
}

/// Deterministic fake ComfyUI (the SAI-225/231 shape): real
/// loopback HTTP, the pinned catalog as `/object_info`,
/// recorded `/prompt` posts. The guest never sees it — only
/// the host executor does.
#[derive(Default)]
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
                            "prompt": [1, id, graph, {"client_id": "sai237"}, []],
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
    let dir = std::env::temp_dir().join(format!("sai237-{name}-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

/// The bound host executor: the SAI-231 recipe execution over
/// a fresh job store in `dir`, against the fake endpoint.
/// `exec_calls` counts how often the broker actually ran it,
/// so refusal legs can prove zero executions.
fn make_binding(
    name: &str,
    endpoint: &str,
    exec_calls: Arc<AtomicUsize>,
) -> MediaBinding {
    let dir = tmpdir(name);
    let store = Arc::new(
        JobStore::open(dir.join("jobs"), "project-sai237", frames(1000)).expect("open job store"),
    );
    let snapshot = pinned_snapshot();
    let endpoint = endpoint.to_string();
    let executor: MediaExecutor = Arc::new(
        move |plan: &ComfyRecipePlan,
              key: &str,
              authorized: &[String],
              ctx: &OperationContext|
              -> Result<saiakera::media_recipe::ComfyRecipeOutcome, saiakera::jobs::JobError> {
            exec_calls.fetch_add(1, Ordering::SeqCst);
            let descriptor = portrait_recipe();
            let config = ComfyConfig::with_timeouts(
                &endpoint,
                Duration::from_secs(2),
                Duration::from_millis(5),
                Duration::from_secs(10),
            )
            .expect("mock endpoint is loopback");
            let mut hook = |_: saiakera::jobs::ExecPoint| Ok(());
            execute_recipe_plan(
                plan,
                &descriptor,
                Some(&snapshot),
                authorized,
                &store,
                &JobGrant::owner("alice"),
                DATE,
                frames(10),
                EXPIRES,
                key,
                config,
                ctx,
                &mut hook,
            )
        },
    );
    MediaBinding::new(pinned_snapshot()).with_executor(executor)
}

fn orrery_grant() -> CodeModeGrant {
    let resolved = OrreryParams::resolve(&ParameterValues::new()).unwrap();
    let plan = resolved.expand(7).unwrap();
    CodeModeGrant::new(plan.document, plan.subject, plan.seed)
}

fn media_grant(binding: MediaBinding) -> CodeModeGrant {
    orrery_grant().with_media_binding(binding)
}

fn core_with(grant: CodeModeGrant) -> Arc<BrokerCore> {
    let registry = OperationRegistry::new();
    BrokerCore::new(grant, TOKEN.to_string(), "op-parent-sai237".to_string(), &registry)
        .expect("core")
}

struct Client {
    core: Arc<BrokerCore>,
    seq: u64,
    revision: String,
}

impl Client {
    fn new(core: Arc<BrokerCore>) -> Self {
        Client {
            core,
            seq: 0,
            revision: String::new(),
        }
    }
    fn raw(&mut self, func: &str, args: Value, revision: &str) -> Value {
        self.raw_token(func, args, revision, TOKEN)
    }
    fn raw_token(&mut self, func: &str, args: Value, revision: &str, token: &str) -> Value {
        self.seq += 1;
        let envelope = json!({
            "v": 1, "seq": self.seq, "nonce": format!("nonce-{}", self.seq),
            "fn": func, "revision": revision, "args": args,
        });
        let body = serde_json::to_vec(&envelope).unwrap();
        let (_, value) = self.core.handle(Some(token), &body);
        value
    }
    fn call(&mut self, func: &str, args: Value) -> Value {
        let revision = self.revision.clone();
        self.raw(func, args, &revision)
    }
    fn discover(&mut self) -> Value {
        let value = self.call("discover", json!({}));
        assert_eq!(value["ok"], true, "discover: {value}");
        self.revision = value["result"]["revision"].as_str().unwrap().to_string();
        value
    }
    fn prepare(&mut self, prompt: &str) -> Value {
        self.call(
            "media_prepare",
            json!({"prompt": prompt, "model": MODEL, "seed": 7}),
        )
    }
}

/// AC1+AC2 offline: the bounded composition discovery →
/// prepare → submit → inspect against the mediated media
/// facade. Prepare submits nothing (zero executor runs, zero
/// `/prompt` posts); submit executes exactly once through
/// the job contract; inspect resolves the enriched media
/// fact; the proposal cites the media reference. No workflow,
/// host path or credential crosses any view.
#[test]
fn ac1_ac2_media_composition_discover_prepare_submit_inspect() {
    let server = start_server();
    let exec_calls = Arc::new(AtomicUsize::new(0));
    let binding = make_binding("compose", &server.endpoint, exec_calls.clone());
    let snapshot_revision = pinned_snapshot().revision().to_string();
    let core = core_with(media_grant(binding));
    let mut client = Client::new(core.clone());

    let found = client.discover();
    assert_eq!(found["result"]["media"]["executable"], true, "{found}");
    assert_eq!(found["result"]["media"]["catalog_revision"], snapshot_revision);
    let ops: Vec<&str> = found["result"]["operations"]
        .as_array()
        .expect("operations")
        .iter()
        .filter_map(|op| op["name"].as_str())
        .collect();
    for expected in ["media_discover", "media_prepare", "media_submit"] {
        assert!(ops.contains(&expected), "grant advertises {expected}: {ops:?}");
    }

    // Discovery: bounded page + recipe readiness, axes separate.
    let md = client.call(
        "media_discover",
        json!({"query": "KSampler", "recipe_id": "character-portrait", "model": MODEL, "limit": 5}),
    );
    assert_eq!(md["ok"], true, "{md}");
    let md_result = &md["result"];
    assert_eq!(md_result["schema"], "saiakera.codemode-media-discover.v1");
    assert_eq!(md_result["catalog_revision"], snapshot_revision);
    assert!(!md_result["entries"].as_array().expect("entries").is_empty(), "{md}");
    assert_eq!(md_result["recipe"]["readiness_status"], "ready", "{md}");
    assert_eq!(md_result["recipe"]["capability"], "comfy-image-v1");
    assert_eq!(md_result["recipe"]["recipe_id"], "character-portrait");
    assert!(
        !md_result.to_string().contains("/var/") && !md_result.to_string().contains("/tmp/"),
        "no host paths in discovery: {md}"
    );

    // Prepare: digest-bound plan identity only; nothing runs.
    let prep = client.prepare(PROMPT);
    assert_eq!(prep["ok"], true, "{prep}");
    let prep_result = &prep["result"];
    assert_eq!(prep_result["schema"], "saiakera.codemode-media-prepare.v1");
    let media_ref = prep_result["ref"].as_str().expect("media ref").to_string();
    assert!(media_ref.starts_with(MEDIA_DETAIL_PREFIX), "{media_ref}");
    assert_eq!(prep_result["plan_digest"].as_str().unwrap().len(), 64);
    assert_eq!(prep_result["recipe_id"], "character-portrait");
    assert!(prep_result["requirements"]["nodes"].as_u64().unwrap() > 0, "{prep}");
    assert!(
        prep_result["requirements"]["statuses"]
            .as_array()
            .expect("statuses")
            .iter()
            .any(|s| s == "observed"),
        "requirements judged under the observed snapshot: {prep}"
    );
    assert!(
        prep_result.get("workflow").is_none(),
        "the bound workflow never crosses to the guest: {prep}"
    );
    assert_eq!(exec_calls.load(Ordering::SeqCst), 0, "prepare must not execute");
    assert_eq!(server.state.posts.load(Ordering::SeqCst), 0, "prepare must not submit");

    // Inspect before submit: prepared, no job evidence yet.
    let insp_pre = client.call("inspect", json!({"ref": media_ref}));
    assert_eq!(insp_pre["ok"], true, "{insp_pre}");
    assert_eq!(insp_pre["result"]["candidate"]["kind"], "media");
    assert_eq!(insp_pre["result"]["candidate"]["status"], "prepared");
    assert!(insp_pre["result"]["candidate"].get("prompt_id").is_none(), "{insp_pre}");

    // Submit: exactly one execution through the job contract.
    let sub = client.call(
        "media_submit",
        json!({"ref": media_ref, "idempotency_key": "sai237-k1"}),
    );
    assert_eq!(sub["ok"], true, "{sub}");
    let sub_result = &sub["result"];
    assert_eq!(sub_result["schema"], "saiakera.codemode-media-submit.v1");
    assert_eq!(sub_result["status"], "submitted");
    assert_eq!(sub_result["job_state"], "complete", "{sub}");
    assert_eq!(sub_result["prompt_id"], "prompt-1");
    assert_eq!(sub_result["server_version"], "0.49.3-mock-fixture");
    assert_eq!(sub_result["image_blake3"].as_str().unwrap().len(), 64);
    assert_eq!(exec_calls.load(Ordering::SeqCst), 1, "exactly one execution");
    assert_eq!(server.state.posts.load(Ordering::SeqCst), 1, "exactly one submission");
    let serialized = sub_result.to_string();
    assert!(!serialized.contains("/tmp/"), "no host paths: {serialized}");
    assert!(!serialized.contains("data:image"), "no image bytes: {serialized}");

    // Inspect after submit: the enriched fact resolves.
    let insp = client.call("inspect", json!({"ref": media_ref}));
    assert_eq!(insp["ok"], true, "{insp}");
    let candidate = &insp["result"]["candidate"];
    assert_eq!(candidate["kind"], "media");
    assert_eq!(candidate["status"], "submitted");
    assert_eq!(candidate["prompt_id"], "prompt-1");
    assert_eq!(candidate["job_id"], sub_result["job_id"]);
    assert_eq!(candidate["job_state"], "complete");

    // The proposal cites the media reference under the same parent.
    let proposal = client.call(
        "submit",
        json!({"summary": "media composition executed", "evidence_refs": [media_ref], "chosen": prep_result["plan_digest"]}),
    );
    assert_eq!(proposal["ok"], true, "{proposal}");
    assert_eq!(proposal["result"]["provenance"], "guest_authored_unmeasured");

    let snapshot = core.snapshot();
    assert_eq!(snapshot.media_submissions, 1);
    assert!(snapshot.media_refs.contains(&media_ref), "{snapshot:?}");
    assert_eq!(snapshot.calls_by_fn.get("media_discover"), Some(&1));
    assert_eq!(snapshot.calls_by_fn.get("media_prepare"), Some(&1));
    assert_eq!(snapshot.calls_by_fn.get("media_submit"), Some(&1));
    assert_eq!(snapshot.variants_used, 1, "one submitted variant charged");
    assert_eq!(snapshot.images_returned, 0);
    evidence(
        "ac1_ac2_composition",
        json!({
            "verdict": "PASS",
            "media_ref": media_ref,
            "plan_digest": prep_result["plan_digest"],
            "prompt_id": sub_result["prompt_id"],
            "job_id": sub_result["job_id"],
            "executor_calls": exec_calls.load(Ordering::SeqCst),
            "fake_posts": server.state.posts.load(Ordering::SeqCst),
            "media_submissions": snapshot.media_submissions,
            "variants_used": snapshot.variants_used,
            "calls_used": snapshot.calls_used,
        }),
    );
}

/// AC3 offline: expired grant (deadline + stale generation),
/// budget exhaustion (variants and calls) and cancellation
/// all refuse media dispatches with stable codes, charge
/// nothing further and never reach the executor.
#[test]
fn ac3_media_expired_budget_and_cancelled_grants() {
    let server = start_server();

    // Variant exhaustion: prepare is free, each submit charges
    // one variant; the second distinct plan cannot submit.
    let exec_calls = Arc::new(AtomicUsize::new(0));
    let mut grant = media_grant(make_binding("variants", &server.endpoint, exec_calls.clone()));
    grant.max_variants = 1;
    let core = core_with(grant);
    let mut client = Client::new(core.clone());
    client.discover();
    let first_ref = client.prepare(PROMPT)["result"]["ref"]
        .as_str()
        .unwrap()
        .to_string();
    let sub1 = client.call(
        "media_submit",
        json!({"ref": first_ref, "idempotency_key": "sai237-v1"}),
    );
    assert_eq!(sub1["ok"], true, "{sub1}");
    let second_ref = client.prepare("a lighthouse keeper at dusk")["result"]["ref"]
        .as_str()
        .unwrap()
        .to_string();
    let sub2 = client.call(
        "media_submit",
        json!({"ref": second_ref, "idempotency_key": "sai237-v2"}),
    );
    assert_eq!(sub2["code"], "operation_budget_exceeded", "{sub2}");
    assert_eq!(exec_calls.load(Ordering::SeqCst), 1, "exhausted submit never executes");
    assert_eq!(core.snapshot().variants_used, 1);

    // Call exhaustion: discover + media_discover spend the
    // whole call allowance; media_prepare refuses.
    let exec_calls = Arc::new(AtomicUsize::new(0));
    let mut grant = media_grant(make_binding("calls", &server.endpoint, exec_calls.clone()));
    grant.max_calls = 2;
    let core = core_with(grant);
    let mut client = Client::new(core.clone());
    client.discover();
    let md = client.call("media_discover", json!({"query": "KSampler"}));
    assert_eq!(md["ok"], true, "{md}");
    let late = client.prepare(PROMPT);
    assert_eq!(late["code"], "operation_budget_exceeded", "{late}");
    assert_eq!(exec_calls.load(Ordering::SeqCst), 0);

    // Expired grant: the shared time budget lapses between
    // dispatches; the next media dispatch refuses deadline.
    let exec_calls = Arc::new(AtomicUsize::new(0));
    let mut grant = media_grant(make_binding("expired", &server.endpoint, exec_calls.clone()));
    grant.time_budget = Duration::from_millis(3_000);
    let core = core_with(grant);
    let mut client = Client::new(core.clone());
    client.discover();
    let md = client.call("media_discover", json!({"query": "KSampler"}));
    assert_eq!(md["ok"], true, "{md}");
    std::thread::sleep(Duration::from_millis(3_200));
    let late = client.prepare(PROMPT);
    assert_eq!(late["code"], "operation_deadline_exceeded", "{late}");
    assert_eq!(exec_calls.load(Ordering::SeqCst), 0, "expired grant never executes");

    // Stale generation: a wrong session token refuses before
    // any charge, on a media function too.
    let exec_calls = Arc::new(AtomicUsize::new(0));
    let core = core_with(media_grant(make_binding(
        "stale-gen",
        &server.endpoint,
        exec_calls.clone(),
    )));
    let mut client = Client::new(core.clone());
    client.discover();
    let revision = client.revision.clone();
    let stale = client.raw_token(
        "media_prepare",
        json!({"prompt": PROMPT, "model": MODEL}),
        &revision,
        "not-the-session-token",
    );
    assert_eq!(stale["code"], "stale_generation", "{stale}");
    assert_eq!(exec_calls.load(Ordering::SeqCst), 0);

    // Cancellation: after cancel, submit refuses and the
    // executor never runs.
    let exec_calls = Arc::new(AtomicUsize::new(0));
    let core = core_with(media_grant(make_binding(
        "cancelled",
        &server.endpoint,
        exec_calls.clone(),
    )));
    let mut client = Client::new(core.clone());
    client.discover();
    let media_ref = client.prepare(PROMPT)["result"]["ref"]
        .as_str()
        .unwrap()
        .to_string();
    core.cancel();
    let cancelled = client.call(
        "media_submit",
        json!({"ref": media_ref, "idempotency_key": "sai237-c1"}),
    );
    assert_eq!(cancelled["code"], "operation_cancelled", "{cancelled}");
    assert!(core.snapshot().cancelled);
    assert_eq!(exec_calls.load(Ordering::SeqCst), 0, "cancelled submit never executes");
    assert_eq!(core.snapshot().media_submissions, 0);

    evidence(
        "ac3_expired_budget_cancel",
        json!({
            "verdict": "PASS",
            "variant_exhaustion_code": "operation_budget_exceeded",
            "call_exhaustion_code": "operation_budget_exceeded",
            "expired_code": "operation_deadline_exceeded",
            "stale_generation_code": "stale_generation",
            "cancelled_code": "operation_cancelled",
        }),
    );
}

/// AC5 offline: a Code Mode grant cannot provision or
/// activate environments. Install-shaped functions are
/// `unknown_function` with a permitted alternative, smuggled
/// install flags are `unknown_field`, oversized plan requests
/// refuse `comfy_recipe_invalid_request`, discovery pages are
/// clamped to the guest bound, and unbound/ungranted media
/// surfaces refuse without executing anything.
#[test]
fn ac5_media_install_denied_and_bounded_plan_discovery() {
    let server = start_server();
    let exec_calls = Arc::new(AtomicUsize::new(0));
    let core = core_with(media_grant(make_binding(
        "denied",
        &server.endpoint,
        exec_calls.clone(),
    )));
    let mut client = Client::new(core.clone());
    client.discover();

    for func in ["media_install", "install", "activate", "media_activate", "provision"] {
        let denied = client.call(func, json!({}));
        assert_eq!(denied["code"], UNKNOWN_FUNCTION, "{func}: {denied}");
        assert!(
            denied["alternative"].as_str().expect("alternative").contains("permitted alternative"),
            "{func} carries a permitted alternative: {denied}"
        );
    }
    let smuggled = client.call(
        "media_prepare",
        json!({"prompt": PROMPT, "model": MODEL, "install": true}),
    );
    assert_eq!(smuggled["code"], UNKNOWN_FIELD, "{smuggled}");
    let oversized = client.prepare(&"x".repeat(1025));
    assert_eq!(oversized["code"], "comfy_recipe_invalid_request", "{oversized}");
    let bounded = client.call("media_discover", json!({"query": "", "limit": 9999}));
    assert_eq!(bounded["ok"], true, "{bounded}");
    assert_eq!(bounded["result"]["limit"], 20, "guest page bound clamps: {bounded}");
    assert!(bounded["result"]["entries"].as_array().expect("entries").len() <= 20);
    let wrong_ref = client.call(
        "media_submit",
        json!({"ref": format!("{MEDIA_DETAIL_PREFIX}0000000000000000:deadbeef"), "idempotency_key": "sai237-bogus"}),
    );
    assert_eq!(wrong_ref["code"], "foreign_detail_reference", "{wrong_ref}");
    let wrong_inspect = client.call(
        "inspect",
        json!({"ref": format!("{MEDIA_DETAIL_PREFIX}0000000000000000:deadbeef")}),
    );
    assert_eq!(wrong_inspect["code"], "foreign_detail_reference", "{wrong_inspect}");
    assert_eq!(exec_calls.load(Ordering::SeqCst), 0, "denied legs never execute");
    assert_eq!(server.state.posts.load(Ordering::SeqCst), 0, "denied legs never submit");

    // Ungranted: a plain grant never offered the media functions.
    let plain = core_with(orrery_grant());
    let mut plain_client = Client::new(plain);
    plain_client.discover();
    let ungranted = plain_client.prepare(PROMPT);
    assert_eq!(ungranted["code"], MISSING_GRANT, "{ungranted}");

    // Granted but unbound: operations offered, no binding.
    let mut unbound = orrery_grant();
    unbound.operations.extend([
        "media_discover".to_string(),
        "media_prepare".to_string(),
        "media_submit".to_string(),
    ]);
    let mut unbound_client = Client::new(core_with(unbound));
    unbound_client.discover();
    let not_configured = unbound_client.prepare(PROMPT);
    assert_eq!(not_configured["code"], MEDIA_NOT_CONFIGURED, "{not_configured}");

    // Bound without an executor: prepare works, submit refuses.
    let no_exec = core_with(media_grant(MediaBinding::new(pinned_snapshot())));
    let mut no_exec_client = Client::new(no_exec.clone());
    no_exec_client.discover();
    let prepared = no_exec_client.prepare(PROMPT);
    assert_eq!(prepared["ok"], true, "{prepared}");
    let refused = no_exec_client.call(
        "media_submit",
        json!({"ref": prepared["result"]["ref"], "idempotency_key": "sai237-noexec"}),
    );
    assert_eq!(refused["code"], MEDIA_NOT_CONFIGURED, "{refused}");
    assert_eq!(no_exec.snapshot().media_submissions, 0);

    evidence(
        "ac5_install_denied",
        json!({
            "verdict": "PASS",
            "denied_functions": ["media_install", "install", "activate", "media_activate", "provision"],
            "denied_code": UNKNOWN_FUNCTION,
            "smuggled_code": UNKNOWN_FIELD,
            "unconfigured_code": MEDIA_NOT_CONFIGURED,
            "executor_calls": exec_calls.load(Ordering::SeqCst),
            "fake_posts": server.state.posts.load(Ordering::SeqCst),
        }),
    );
}

// ---------------------------------------------------------------------
// Live leg (AC4): a fresh guest composition in a real
// OpenSandbox session over the SAI-158 broker-only route.
// ---------------------------------------------------------------------

static LIVE_LOCK: Mutex<()> = Mutex::new(());
fn live_guard() -> MutexGuard<'static, ()> {
    LIVE_LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn live_config() -> Result<OpenSandboxConfig, SandboxError> {
    for var in ["SAI237_OPENSANDBOX_ENDPOINT", "SAI158_OPENSANDBOX_ENDPOINT"] {
        if let Ok(endpoint) = std::env::var(var) {
            let endpoint = endpoint.trim().trim_end_matches('/').to_string();
            if !endpoint.is_empty() {
                return Ok(OpenSandboxConfig::new(endpoint));
            }
        }
    }
    OpenSandboxConfig::from_env()
}

/// Returns the config, or asserts NOT_RUN and returns None.
fn require_live() -> Option<OpenSandboxConfig> {
    match live_config() {
        Ok(c) => Some(c),
        Err(e) => {
            assert_eq!(e.code, SANDBOX_NOT_RUN);
            evidence(
                "not_run",
                json!({"verdict": "NOT_RUN", "code": e.code, "message": e.message}),
            );
            None
        }
    }
}

fn assert_clean(config: &OpenSandboxConfig, before: usize, phase: &str) {
    let after = count_sessions(config).expect("list sessions after");
    assert_eq!(before, after, "{phase}: no session may survive");
}

const LIVE_SNIPPET: &str = r#"
import { sai, nextBrokerSeq } from "./sdk.ts";
const disc = await sai.discover();
const md = await sai.mediaDiscover({ query: "KSampler", limit: 5, recipe_id: "character-portrait", model: "pinned.safetensors" });
const prep = await sai.mediaPrepare({ prompt: "portrait of a lighthouse keeper at dawn", model: "pinned.safetensors", seed: 7 });
const sub = await sai.mediaSubmit({ ref: prep.ref, idempotency_key: "sai237-live-k1" });
const insp = await sai.inspect(prep.ref);
const inspKind = "kind" in insp.candidate ? insp.candidate.kind : "none";
const inspStatus = "status" in insp.candidate ? insp.candidate.status : "none";
const inspPrompt = "prompt_id" in insp.candidate ? insp.candidate.prompt_id ?? "" : "";
const url: string = process.env.SAI158_BROKER_URL ?? "";
const token: string = process.env.SAI158_BROKER_TOKEN ?? "";
const installResp = await (await fetch(url + "/invoke", {
  method: "POST",
  headers: { "content-type": "application/json", "x-sai158-token": token },
  body: JSON.stringify({ v: 1, seq: nextBrokerSeq(), nonce: crypto.randomUUID(), fn: "media_install", revision: disc.revision, args: {} }),
})).json();
const receipt = await sai.submit({
  summary: "live media composition submitted",
  evidence_refs: [prep.ref],
  chosen: prep.plan_digest,
});
console.log("SAI158_RESULT:" + JSON.stringify({
  media_executable: disc.media?.executable ?? false,
  md_entries: md.entries.length,
  md_ready: md.recipe?.readiness_status ?? "",
  prep_has_workflow: "workflow" in prep,
  prep_ref_prefix: prep.ref.slice(0, 18),
  sub_status: sub.status,
  job_state: sub.job_state ?? "",
  prompt_id: sub.prompt_id ?? "",
  insp_kind: inspKind,
  insp_status: inspStatus,
  insp_prompt: inspPrompt,
  install_code: String(installResp.code ?? ""),
  accepted: receipt.accepted,
}));
"#;

/// AC4 (+AC1/AC2/AC5 live legs): a fresh agent composition
/// using the installed guest SDK shim inside a REAL sandbox
/// session composes discovery → prepare → submit → inspect
/// against the mediated media facade, proves a
/// `media_install` dispatch is denied, and leaves zero
/// sessions behind. Without a configured endpoint this is
/// the precise NOT_RUN assert, never a simulated pass.
#[test]
fn sai237_ac4_fresh_guest_over_real_sandbox() {
    let _live = live_guard();
    let Some(config) = require_live() else { return };
    let before = count_sessions(&config).expect("sessions before");
    let server = start_server();
    let exec_calls = Arc::new(AtomicUsize::new(0));
    let binding = make_binding("live", &server.endpoint, exec_calls.clone());
    let mut spec = CodeModeSpec::new(media_grant(binding), LIVE_SNIPPET);
    spec.command_timeout_ms = 300_000;
    let outcome = run_code_mode(&config, &spec).expect("live media composition");
    assert_eq!(outcome.record.cleanup, CleanupState::Confirmed);
    assert!(cleanup_confirmed(&outcome));
    assert_eq!(outcome.guest_exit_code, Some(0), "stderr: {}", outcome.guest_stderr);
    let result = outcome.guest_result.clone().expect("guest result line");
    assert_eq!(result["media_executable"], true, "{result}");
    assert!(result["md_entries"].as_u64().unwrap() >= 1, "{result}");
    assert_eq!(result["md_ready"], "ready", "{result}");
    assert_eq!(result["prep_has_workflow"], false, "{result}");
    assert_eq!(result["prep_ref_prefix"], "sai-media-detail/v", "{result}");
    assert_eq!(result["sub_status"], "submitted", "{result}");
    assert_eq!(result["job_state"], "complete", "{result}");
    assert_eq!(result["prompt_id"], "prompt-1", "{result}");
    assert_eq!(result["insp_kind"], "media", "{result}");
    assert_eq!(result["insp_status"], "submitted", "{result}");
    assert_eq!(result["insp_prompt"], "prompt-1", "{result}");
    assert_eq!(result["install_code"], "unknown_function", "{result}");
    assert_eq!(result["accepted"], true, "{result}");
    let broker = &outcome.broker;
    assert_eq!(broker.media_submissions, 1);
    assert_eq!(broker.calls_by_fn.get("media_discover"), Some(&1));
    assert_eq!(broker.calls_by_fn.get("media_prepare"), Some(&1));
    assert_eq!(broker.calls_by_fn.get("media_submit"), Some(&1));
    assert_eq!(broker.calls_by_fn.get("inspect"), Some(&1));
    assert_eq!(broker.images_returned, 0);
    assert_eq!(exec_calls.load(Ordering::SeqCst), 1, "one host execution");
    assert_eq!(server.state.posts.load(Ordering::SeqCst), 1, "one fake submission");
    assert!(!outcome.guest_stdout.contains("/var/mnt"), "no host paths to guest");
    assert!(!outcome.guest_stdout.contains("data:image"), "no image payloads");
    assert!(confirm_gone(&config, &outcome.record.session_id).unwrap());
    assert_clean(&config, before, "ac4-live");
    evidence(
        "ac4_live_composition",
        json!({
            "verdict": "PASS",
            "session_id": outcome.record.session_id,
            "recipe_digest": outcome.record.recipe_digest,
            "parent_operation_id": broker.parent_operation_id,
            "generation": broker.generation,
            "guest_result": result,
            "media_submissions": broker.media_submissions,
            "media_refs_count": broker.media_refs.len(),
            "variants_used": broker.variants_used,
            "calls_by_fn": broker.calls_by_fn,
            "rejections_by_code": broker.rejections_by_code,
            "executor_calls": exec_calls.load(Ordering::SeqCst),
            "fake_posts": server.state.posts.load(Ordering::SeqCst),
            "cleanup": outcome.record.cleanup.name(),
            "sessions_before": before,
            "sessions_after": count_sessions(&config).expect("sessions after"),
        }),
    );
}
