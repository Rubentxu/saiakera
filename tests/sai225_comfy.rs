//! SAI-225: a headless ComfyUI image through the existing job
//! contract, against a deterministic fake ComfyUI server.
//!
//! The mock implements the legacy prompt/history surface the
//! adapter targets (`/system_stats`, `/object_info`, `/prompt`,
//! `/history/{id}`, `/history`, `/queue`, `/view`) on a real
//! loopback socket with real HTTP, and records every request
//! so the tests can prove the negative legs: no submission
//! when the backend is absent, exactly one POST across an
//! ambiguous disconnect and its reconciled resume, and zero
//! global `/interrupt` calls when one job is cancelled while
//! another completes. These are contract legs only — the real
//! ComfyUI leg is reported separately and never simulated here.

use saiakera::budget::Amount;
use saiakera::jobs::{
    IDEMPOTENCY_CONFLICT, INSUFFICIENT_QUOTA, JobGrant, JobState, OUTCOME_UNKNOWN, verify_receipt,
};
use saiakera::media_comfy::{
    COMFY_BACKEND_UNAVAILABLE, COMFY_MODEL_MISSING, COMFY_PROMPT_REJECTED, ComfyConfig,
    ComfyImageMaterial, ImageParams, doctor, resume_execute, submit_and_execute,
};
use saiakera::operation::OperationContext;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const PROJECT: &str = "project-comfy";
const DATE: &str = "2026-12-23";
const EXPIRES: &str = "2026-12-31";
const OWNER: &str = "alice";

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Complete,
    Reject,
    DropAfterAccept,
    SlowUntilReleased,
}

struct PromptRec {
    graph: Value,
    client_id: String,
    polls: usize,
    finished: bool,
}

#[derive(Default)]
struct MockState {
    prompts: Mutex<BTreeMap<String, PromptRec>>,
    posts: AtomicUsize,
    interrupts: AtomicUsize,
    gets: AtomicUsize,
    seq: AtomicUsize,
    released: AtomicBool,
}

fn mock_image() -> Vec<u8> {
    let mut bytes = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut counter = 0u32;
    while bytes.len() < 1024 {
        let block = blake3::hash(format!("sai225-mock-image:{counter}").as_bytes());
        bytes.extend_from_slice(block.as_bytes());
        counter += 1;
    }
    bytes.truncate(1024);
    bytes
}

struct MockServer {
    state: Arc<MockState>,
    endpoint: String,
}

fn entry_for(id: &str, rec: &PromptRec) -> Value {
    let mut all = serde_json::Map::new();
    all.insert(
        id.to_string(),
        json!({
            "prompt": [1, id, rec.graph, {"client_id": rec.client_id}, []],
            "outputs": {"9": {"images": [{"filename": "saiakera_00001.png", "subfolder": "", "type": "output"}]}},
            "status": {"status_str": "success", "completed": true, "messages": []},
        }),
    );
    Value::Object(all)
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
    let bytes = serde_json::to_vec(value).expect("mock json serializes");
    respond(stream, status, &bytes);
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

fn handle(stream: &mut TcpStream, state: &MockState, mode: Mode) {
    let Some((method, raw_path, body)) = read_request(stream) else {
        return;
    };
    let path = raw_path.split('?').next().unwrap_or("").to_string();
    match (method.as_str(), path.as_str()) {
        ("GET", "/system_stats") => {
            state.gets.fetch_add(1, Ordering::SeqCst);
            respond_json(
                stream,
                200,
                &json!({
                    "system": {"os": "Linux", "comfyui_version": "0.3.0-mock"},
                    "devices": [{"name": "NVIDIA GeForce RTX 4060 Ti (mock)", "type": "cuda", "index": 0}],
                }),
            );
        }
        ("GET", "/object_info") => {
            state.gets.fetch_add(1, Ordering::SeqCst);
            respond_json(
                stream,
                200,
                &json!({
                    "CheckpointLoaderSimple": {"input": {"required": {"ckpt_name": [["mock-model.safetensors", "other.safetensors"], {"tooltip": "mock"}]}}},
                }),
            );
        }
        ("POST", "/prompt") => {
            state.posts.fetch_add(1, Ordering::SeqCst);
            let parsed: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
            let graph = parsed.get("prompt").cloned().unwrap_or(Value::Null);
            let client_id = parsed
                .get("client_id")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            if mode == Mode::Reject {
                respond_json(
                    stream,
                    400,
                    &json!({
                        "error": {"message": "mock rejection"},
                        "node_errors": {"3": {"errors": [{"message": "bad steps"}]}},
                    }),
                );
                return;
            }
            let n = state.seq.fetch_add(1, Ordering::SeqCst) + 1;
            let id = format!("prompt-{n}");
            let finished = mode == Mode::DropAfterAccept;
            state.prompts.lock().expect("mock lock").insert(
                id.clone(),
                PromptRec {
                    graph,
                    client_id,
                    polls: 0,
                    finished,
                },
            );
            if mode == Mode::DropAfterAccept {
                // The server accepted and finished the prompt, but this
                // socket dies without answering: the client cannot know.
                return;
            }
            respond_json(
                stream,
                200,
                &json!({"prompt_id": id, "number": n, "node_errors": {}}),
            );
        }
        ("POST", "/interrupt") => {
            state.interrupts.fetch_add(1, Ordering::SeqCst);
            respond_json(stream, 200, &json!({}));
        }
        ("GET", "/queue") => {
            state.gets.fetch_add(1, Ordering::SeqCst);
            let prompts = state.prompts.lock().expect("mock lock");
            let pending: Vec<Value> = prompts
                .iter()
                .filter(|(_, rec)| !rec.finished)
                .enumerate()
                .map(|(i, (id, rec))| json!([i + 1, id, rec.graph, {"client_id": rec.client_id}, []]))
                .collect();
            respond_json(
                stream,
                200,
                &json!({"queue_running": [], "queue_pending": pending}),
            );
        }
        ("GET", "/history") => {
            state.gets.fetch_add(1, Ordering::SeqCst);
            let prompts = state.prompts.lock().expect("mock lock");
            let mut all = json!({});
            for (id, rec) in prompts.iter().filter(|(_, rec)| rec.finished) {
                all[id] = entry_for(id, rec)[id].clone();
            }
            respond_json(stream, 200, &all);
        }
        ("GET", path) if path.starts_with("/history/") => {
            state.gets.fetch_add(1, Ordering::SeqCst);
            let id = &path["/history/".len()..];
            let mut prompts = state.prompts.lock().expect("mock lock");
            let Some(rec) = prompts.get_mut(id) else {
                respond_json(stream, 200, &json!({}));
                return;
            };
            if !rec.finished {
                rec.polls += 1;
                let done = match mode {
                    Mode::Complete => rec.polls > 2,
                    Mode::SlowUntilReleased => state.released.load(Ordering::SeqCst),
                    _ => false,
                };
                if done {
                    rec.finished = true;
                } else {
                    respond_json(stream, 200, &json!({}));
                    return;
                }
            }
            respond_json(stream, 200, &entry_for(id, rec));
        }
        ("GET", "/view") => {
            state.gets.fetch_add(1, Ordering::SeqCst);
            respond(stream, 200, &mock_image());
        }
        _ => respond_json(stream, 404, &json!({"error": "mock has no such route"})),
    }
}

fn start_server(mode: Mode) -> MockServer {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock ComfyUI");
    let port = listener.local_addr().expect("mock addr").port();
    let state = Arc::new(MockState::default());
    let server_state = state.clone();
    std::thread::spawn(move || {
        for conn in listener.incoming() {
            let Ok(mut stream) = conn else { continue };
            let conn_state = server_state.clone();
            std::thread::spawn(move || handle(&mut stream, &conn_state, mode));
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
    let dir = std::env::temp_dir().join(format!("sai225-{name}-{}-{n}", std::process::id()));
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

fn open(dir: &Path, cap: u64) -> saiakera::jobs::JobStore {
    saiakera::jobs::JobStore::open(dir.join("jobs"), PROJECT, frames(cap)).expect("open job store")
}

fn owner() -> JobGrant {
    JobGrant::owner(OWNER)
}

fn material() -> ComfyImageMaterial {
    ComfyImageMaterial::builtin(
        "a red cube on a table",
        "blurry",
        "mock-model.safetensors",
        7.0,
    )
}

fn params() -> ImageParams {
    ImageParams {
        seed: 42,
        steps: 4,
        width: 64,
        height: 64,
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

/// One full submit+execute through the public helper, with a
/// fresh operation context and a no-op interruption hook.
fn run_image(
    store: &saiakera::jobs::JobStore,
    material: &ComfyImageMaterial,
    params: ImageParams,
    key: &str,
    endpoint: &str,
) -> Result<saiakera::media_comfy::ComfyOutcome, saiakera::jobs::JobError> {
    let ctx = OperationContext::with_default_budget();
    let mut hook = |_: saiakera::jobs::ExecPoint| Ok(());
    submit_and_execute(
        store,
        &owner(),
        DATE,
        material,
        params,
        frames(10),
        EXPIRES,
        key,
        config(endpoint),
        &ctx,
        &mut hook,
    )
}

#[test]
fn happy_path_publishes_verified_artifact_and_receipt() {
    let server = start_server(Mode::Complete);
    let dir = tmpdir("happy");
    let store = open(&dir, 1000);
    let outcome = run_image(&store, &material(), params(), "k1", &server.endpoint).expect("render");
    assert!(outcome.created);
    assert!(outcome.executed.rendered);
    assert_eq!(outcome.executed.view.state, JobState::Complete);
    verify_receipt(&outcome.executed.receipt, &outcome.executed.handle).expect("receipt verifies");
    let artifact_path = store
        .open_artifact(&outcome.executed.handle, &owner(), DATE)
        .expect("open artifact");
    let bytes = std::fs::read(&artifact_path).expect("read artifact");
    assert_eq!(
        bytes,
        mock_image(),
        "published bytes are exactly the server image"
    );
    let evidence = outcome.evidence.expect("render evidence");
    assert!(
        evidence.prompt_id.starts_with("prompt-"),
        "{}",
        evidence.prompt_id
    );
    assert_eq!(evidence.server_version, "0.3.0-mock");
    assert!(!evidence.adopted_existing);
    assert_eq!(evidence.image_bytes as usize, bytes.len());
    assert_eq!(evidence.image_blake3, outcome.executed.handle.blake3_hex);
    assert_eq!(server.state.posts.load(Ordering::SeqCst), 1);
    assert_eq!(
        server.state.interrupts.load(Ordering::SeqCst),
        0,
        "no global interrupt, ever"
    );

    // Replay: same intention returns the same receipt, no second render.
    let replay = run_image(&store, &material(), params(), "k1", &server.endpoint).expect("replay");
    assert!(!replay.created);
    assert!(!replay.executed.rendered);
    assert_eq!(replay.executed.receipt, outcome.executed.receipt);
    assert_eq!(
        server.state.posts.load(Ordering::SeqCst),
        1,
        "replay must not resubmit"
    );
}

#[test]
fn missing_backend_fails_before_any_submission_and_releases_quota() {
    // A port with nothing listening: the classic absent-ComfyUI posture.
    let listener = TcpListener::bind("127.0.0.1:0").expect("reserve a port");
    let port = listener.local_addr().expect("addr").port();
    drop(listener);
    let endpoint = format!("http://127.0.0.1:{port}");

    let report = doctor(&config(&endpoint));
    assert!(!report.available);
    assert_eq!(report.status, "unavailable");
    assert_eq!(report.code.as_deref(), Some(COMFY_BACKEND_UNAVAILABLE));

    let dir = tmpdir("missing");
    let store = open(&dir, 1000);
    let err = run_image(&store, &material(), params(), "k1", &endpoint).expect_err("no backend");
    assert_eq!(err.code, COMFY_BACKEND_UNAVAILABLE, "{err:?}");
    let ledger = store.current_state().expect("ledger");
    assert_eq!(ledger.records.len(), 1);
    assert_eq!(
        ledger.records[0].state,
        JobState::Failed,
        "never submitted, so failed is definitive"
    );
    // Quota was released by the failure: a fresh 600-frame intention fits
    // the 1000 cap only because the failed job no longer counts.
    let ok = store
        .submit(
            &material().intention(PROJECT, OWNER, "k2", params(), frames(600), EXPIRES),
            &owner(),
            DATE,
        )
        .expect("quota released after failure");
    assert!(ok.created);
}

#[test]
fn disconnect_after_submit_reconciles_without_a_second_post() {
    let server = start_server(Mode::DropAfterAccept);
    let dir = tmpdir("ambiguous");
    let store = open(&dir, 1000);
    let err = run_image(&store, &material(), params(), "k1", &server.endpoint)
        .expect_err("ambiguous submit");
    assert_eq!(err.code, OUTCOME_UNKNOWN, "{err:?}");
    assert!(
        err.message.contains("comfy_submit_ambiguous"),
        "{}",
        err.message
    );
    let job_id = store.current_state().expect("ledger").records[0]
        .job_id
        .clone();
    let view = store.status(&job_id, &owner()).expect("status");
    assert_eq!(
        view.state,
        JobState::Unknown,
        "uncertain keeps counting, never silently replaced"
    );
    assert_eq!(server.state.posts.load(Ordering::SeqCst), 1);

    // Resume in a fresh store handle through the sidecar path: the
    // renderer must find the already-submitted prompt by client id.
    let resumed_store = open(&dir, 1000);
    let ctx = OperationContext::with_default_budget();
    let mut hook = |_: saiakera::jobs::ExecPoint| Ok(());
    let outcome = resume_execute(
        &resumed_store,
        &job_id,
        &owner(),
        DATE,
        config(&server.endpoint),
        &ctx,
        &mut hook,
    )
    .expect("reconciled resume completes");
    assert_eq!(outcome.executed.view.state, JobState::Complete);
    let evidence = outcome.evidence.expect("resume evidence");
    assert!(
        evidence.adopted_existing,
        "the existing prompt was adopted, not resent"
    );
    assert_eq!(
        server.state.posts.load(Ordering::SeqCst),
        1,
        "blind resubmission would POST twice"
    );
    assert_eq!(server.state.interrupts.load(Ordering::SeqCst), 0);
}

#[test]
fn prompt_rejection_is_terminal_and_never_retried() {
    let server = start_server(Mode::Reject);
    let dir = tmpdir("rejected");
    let store = open(&dir, 1000);
    let err =
        run_image(&store, &material(), params(), "k1", &server.endpoint).expect_err("rejected");
    assert_eq!(err.code, COMFY_PROMPT_REJECTED, "{err:?}");
    assert!(err.message.contains("bad steps"), "{}", err.message);
    let ledger = store.current_state().expect("ledger");
    assert_eq!(ledger.records[0].state, JobState::Failed);
    assert_eq!(server.state.posts.load(Ordering::SeqCst), 1);
    // No automatic retry happened inside the failed execute. An explicit
    // resubmission is the jobs contract's new generation (g2), which the
    // server rejects again on its own single POST: 2 posts total, both
    // deliberately requested, never a blind resend.
    let retry_err = run_image(&store, &material(), params(), "k1", &server.endpoint)
        .expect_err("the new generation is rejected on its own submission");
    assert_eq!(retry_err.code, COMFY_PROMPT_REJECTED, "{retry_err:?}");
    assert_eq!(server.state.posts.load(Ordering::SeqCst), 2);
    let ledger = store.current_state().expect("ledger");
    assert_eq!(
        ledger.records.len(),
        2,
        "resubmission after terminal failure is generation g2"
    );
    assert!(
        ledger.records[1].job_id.ends_with("-g2"),
        "{}",
        ledger.records[1].job_id
    );
}

#[test]
fn missing_model_is_refused_before_submission() {
    let server = start_server(Mode::Complete);
    let dir = tmpdir("model-missing");
    let store = open(&dir, 1000);
    let absent = ComfyImageMaterial::builtin("a red cube", "", "absent.safetensors", 7.0);
    let err =
        run_image(&store, &absent, params(), "k1", &server.endpoint).expect_err("model missing");
    assert_eq!(err.code, COMFY_MODEL_MISSING, "{err:?}");
    assert_eq!(
        server.state.posts.load(Ordering::SeqCst),
        0,
        "catalog check precedes any POST"
    );
    let ledger = store.current_state().expect("ledger");
    assert_eq!(ledger.records[0].state, JobState::Failed);
}

#[test]
fn cancellation_is_scoped_and_never_interrupts_the_server() {
    let server = start_server(Mode::SlowUntilReleased);
    let dir = tmpdir("cancel");
    let store = open(&dir, 1000);
    let mat_a = material();
    let intention_a = mat_a.intention(PROJECT, OWNER, "ka", params(), frames(10), EXPIRES);
    let job_a = store
        .submit(&intention_a, &owner(), DATE)
        .expect("submit A")
        .view
        .job_id;

    let endpoint_a = server.endpoint.clone();
    let job_a_worker = job_a.clone();
    let outcome = std::thread::scope(|scope| {
        let store_a = store.clone();
        let worker = scope.spawn(move || {
            let ctx = OperationContext::with_default_budget();
            let mut hook = |_: saiakera::jobs::ExecPoint| Ok(());
            let mut renderer =
                saiakera::media_comfy::ComfyRenderer::new(config(&endpoint_a), mat_a);
            store_a.execute(
                &job_a_worker,
                &owner(),
                &mut renderer,
                &ctx,
                DATE,
                &mut hook,
            )
        });
        // Wait until A's prompt exists server-side, then cancel A from a
        // second client while it is still polling.
        let deadline = Instant::now() + Duration::from_secs(10);
        while server.state.posts.load(Ordering::SeqCst) == 0 {
            assert!(
                Instant::now() < deadline,
                "prompt A never reached the server"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
        let canceller = open(&dir, 1000);
        let cancelled = canceller
            .cancel(&job_a, &owner(), DATE, "user-stop")
            .expect("cancel A");
        assert!(cancelled.applied);
        worker.join().expect("worker thread")
    });
    let err = outcome.expect_err("cancelled attempt aborts");
    assert_eq!(
        err.code,
        saiakera::operation::OPERATION_CANCELLED,
        "{err:?}"
    );
    let view = store.status(&job_a, &owner()).expect("status A");
    assert_eq!(view.state, JobState::Cancelled);
    assert!(view.artifact.is_none(), "a cancelled job publishes nothing");
    assert_eq!(
        server.state.interrupts.load(Ordering::SeqCst),
        0,
        "scoped cancel must never /interrupt"
    );
    {
        let prompts = server.state.prompts.lock().expect("mock lock");
        assert_eq!(prompts.len(), 1);
        assert!(
            !prompts.values().next().expect("prompt A").finished,
            "server prompt abandoned untouched"
        );
    }

    // Release the server: job B (new intention) completes normally on the
    // same server, proving A's cancellation touched nothing else.
    server.state.released.store(true, Ordering::SeqCst);
    let params_b = ImageParams {
        seed: 43,
        ..params()
    };
    let outcome_b =
        run_image(&store, &material(), params_b, "kb", &server.endpoint).expect("job B completes");
    assert_eq!(outcome_b.executed.view.state, JobState::Complete);
    assert_eq!(
        server.state.posts.load(Ordering::SeqCst),
        2,
        "one POST per job, no extras"
    );
    assert_eq!(server.state.interrupts.load(Ordering::SeqCst), 0);
}

#[test]
fn jobs_quota_idempotency_and_grants_are_reused_not_reinvented() {
    let dir = tmpdir("reuse");
    let store = open(&dir, 10);
    let intention = material().intention(PROJECT, OWNER, "k1", params(), frames(6), EXPIRES);
    let first = store
        .submit(&intention, &owner(), DATE)
        .expect("first submit");
    assert!(first.created);
    let replay = store
        .submit(&intention, &owner(), DATE)
        .expect("replay submit");
    assert!(!replay.created);
    assert_eq!(replay.view.job_id, first.view.job_id);

    // Same key, changed bound input (seed): idempotency conflict.
    let changed = material().intention(
        PROJECT,
        OWNER,
        "k1",
        ImageParams {
            seed: 7,
            ..params()
        },
        frames(6),
        EXPIRES,
    );
    let conflict = store
        .submit(&changed, &owner(), DATE)
        .expect_err("key reuse conflicts");
    assert_eq!(conflict.code, IDEMPOTENCY_CONFLICT, "{conflict:?}");

    // Status-only grant can neither submit nor cancel.
    let guest = JobGrant::status_only(OWNER);
    let denied = store
        .submit(&intention, &guest, DATE)
        .expect_err("status-only cannot submit");
    assert_eq!(denied.code, saiakera::jobs::PERMISSION_DENIED);
    let denied_cancel = store
        .cancel(&first.view.job_id, &guest, DATE, "nope")
        .expect_err("status-only cannot cancel");
    assert_eq!(denied_cancel.code, saiakera::jobs::PERMISSION_DENIED);

    // A second distinct 6-frame intention exceeds the 10-frame cap.
    let second = material().intention(
        PROJECT,
        OWNER,
        "k2",
        ImageParams {
            seed: 9,
            ..params()
        },
        frames(6),
        EXPIRES,
    );
    let quota = store
        .submit(&second, &owner(), DATE)
        .expect_err("cap refuses");
    assert_eq!(quota.code, INSUFFICIENT_QUOTA, "{quota:?}");
}

#[test]
fn doctor_adopts_an_existing_endpoint_read_only() {
    let server = start_server(Mode::Complete);
    let report = doctor(&config(&server.endpoint));
    assert!(report.available);
    assert_eq!(report.status, "available");
    assert_eq!(report.server_version.as_deref(), Some("0.3.0-mock"));
    assert_eq!(report.server_os.as_deref(), Some("Linux"));
    assert!(
        report.devices.iter().any(|d| d.contains("4060 Ti")),
        "{:?}",
        report.devices
    );
    assert!(
        report
            .checkpoints
            .iter()
            .any(|c| c == "mock-model.safetensors")
    );
    assert_eq!(
        server.state.posts.load(Ordering::SeqCst),
        0,
        "doctor never submits"
    );
    assert_eq!(server.state.interrupts.load(Ordering::SeqCst), 0);
    assert!(
        server.state.gets.load(Ordering::SeqCst) >= 2,
        "probes are GETs: stats + catalog"
    );
}
