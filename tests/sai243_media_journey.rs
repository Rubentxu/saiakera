//! SAI-243 (M12): certify the media journey and measure
//! agent effort over the three authoring surfaces.
//!
//! One fixed image task (prompt / negative / model / seed /
//! steps / cfg / size) is executed through (1) a hand-written
//! raw ComfyUI API graph, (2) the typed Rust builder
//! (`ComfyImageMaterial::builtin`, SAI-225), and (3) the
//! semantic recipe (`portrait_recipe` + `compile_recipe_plan`
//! + `execute_recipe_plan`, SAI-231) against a deterministic
//! fake ComfyUI on a real loopback socket (the sai240/sai225
//! fake pattern). Every execution leg is **MOCK**: the fake's
//! server version is `0.49.3-mock-fixture`, asserted on every
//! run, and no leg here is counted as real GPU generation.
//! The fake records every HTTP request (route counts, POST
//! body bytes, posted graphs), induces history 500s and a
//! POST failure for the retry legs, and synthesises
//! `execution_cached` events on warm repeat polls so the
//! SAI-236 cache seam is exercised end to end.
//!
//! The conditioned-shot leg runs the existing
//! `examples/el-paso-ensayo.json` rehearsal through the
//! SAI-238 seam (pack -> sample -> conditioned recipe
//! request -> recipe execution on the fake -> candidate
//! receipt -> SAI-239 provenance -> Director-only promotion
//! with a stale-revision refusal first).
//!
//! Measurements written to `$SAI243_OUT` (when set) as one
//! JSON document: per-run wall elapsed (harness-timed),
//! product evidence (duration_ms, polls, cached nodes),
//! HTTP route deltas from the fake's own log, POST payload
//! bytes (never labelled tokens), real `OperationContext`
//! budget usage (calls/samples/result_bytes — there is no
//! token counter anywhere in codemode/budget, so tokens are
//! NOT_RUN in the evidence, not estimated), and an
//! `nvidia-smi` VRAM sampler peak observed during the MOCK
//! legs (expected idle: the fake generates nothing).

use saiakera::budget::Amount;
use saiakera::jobs::{JobGrant, JobState, JobStore, OUTCOME_UNKNOWN, verify_receipt};
use saiakera::media_comfy::{
    ComfyCatalogSnapshot, ComfyConfig, ComfyImageMaterial, ImageParams, submit_and_execute,
};
use saiakera::media_install::MINIMAL_CHECKPOINT_NAME as MODEL;
use saiakera::media_provenance::{GenerationReceipt, InspectionInputs, inspect_artifact_bytes};
use saiakera::media_recipe::{
    ComfyRecipeRequest, compile_recipe_plan, execute_recipe_plan, portrait_recipe,
};
use saiakera::modules::rehearsal::Rehearsal;
use saiakera::operation::OperationContext;
use saiakera::rehearsal_exchange::{
    CandidateExecutor, ConditionedMediaRequest, ProducedArtifact, RecipeMappingOptions,
    approved_candidate, condition_sample,
    conditioned_recipe_request, conditioned_request, export_conditioning_pack,
    produce_candidate, promote_candidate, store_candidate,
};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const PINNED_CATALOG: &str = include_str!("../sdk/typescript/fixtures/comfy-object-info.json");
const DATE: &str = "2026-12-23";
const EXPIRES: &str = "2026-12-31";
const OWNER: &str = "alice";
const PROMPT: &str = "a lighthouse at dawn, calm sea";
const NEGATIVE: &str = "blurry, watermark";
const SEED: u32 = 42;
const STEPS: u32 = 20;
const CFG: f64 = 7.0;
const WIDTH: u16 = 512;
const HEIGHT: u16 = 512;
const MOCK_VERSION: &str = "0.49.3-mock-fixture";
const RUNS_PER_SURFACE: usize = 3;

fn fixed_params() -> ImageParams {
    ImageParams {
        seed: SEED,
        steps: STEPS,
        width: WIDTH,
        height: HEIGHT,
    }
}

fn package_catalog_document() -> Value {
    let mut doc: Value = serde_json::from_str(PINNED_CATALOG).expect("pinned catalog parses");
    doc["CheckpointLoaderSimple"]["input"]["required"]["ckpt_name"][0] = json!([MODEL]);
    doc
}

fn package_snapshot() -> ComfyCatalogSnapshot {
    ComfyCatalogSnapshot::from_object_info(&package_catalog_document())
        .expect("package catalog snapshot")
}

/// The hand-written raw API graph: exactly what the built-in
/// template binds to for the fixed task, written literally.
fn raw_graph() -> Value {
    json!({
        "4": {"class_type": "CheckpointLoaderSimple", "inputs": {"ckpt_name": MODEL}},
        "5": {"class_type": "EmptyLatentImage", "inputs": {"width": WIDTH, "height": HEIGHT, "batch_size": 1}},
        "6": {"class_type": "CLIPTextEncode", "inputs": {"text": PROMPT, "clip": ["4", 1]}},
        "7": {"class_type": "CLIPTextEncode", "inputs": {"text": NEGATIVE, "clip": ["4", 1]}},
        "3": {"class_type": "KSampler", "inputs": {"seed": SEED, "steps": STEPS, "cfg": CFG, "sampler_name": "euler", "scheduler": "normal", "denoise": 1.0, "model": ["4", 0], "positive": ["6", 0], "negative": ["7", 0], "latent_image": ["5", 0]}},
        "8": {"class_type": "VAEDecode", "inputs": {"samples": ["3", 0], "vae": ["4", 2]}},
        "9": {"class_type": "SaveImage", "inputs": {"filename_prefix": "saiakera", "images": ["8", 0]}}
    })
}

fn mock_image() -> Vec<u8> {
    let mut bytes = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut counter = 0u32;
    while bytes.len() < 1024 {
        let block = blake3::hash(format!("sai243-mock-image:{counter}").as_bytes());
        bytes.extend_from_slice(block.as_bytes());
        counter += 1;
    }
    bytes.truncate(1024);
    bytes
}

struct PromptRec {
    graph: Value,
    client_id: String,
    polls: usize,
    success_served: usize,
}

#[derive(Default)]
struct MockState {
    prompts: Mutex<BTreeMap<String, PromptRec>>,
    posts: AtomicUsize,
    interrupts: AtomicUsize,
    seq: AtomicUsize,
    fail_history_remaining: AtomicUsize,
    history_failures_served: AtomicUsize,
    fail_next_post: AtomicUsize,
    post_body_bytes: AtomicUsize,
    route_counts: Mutex<BTreeMap<String, usize>>,
    last_graph: Mutex<Value>,
}

struct MockServer {
    state: Arc<MockState>,
    endpoint: String,
}

impl MockServer {
    fn routes_snapshot(&self) -> BTreeMap<String, usize> {
        self.state.route_counts.lock().expect("counts lock").clone()
    }
    fn last_graph(&self) -> Value {
        self.state.last_graph.lock().expect("graph lock").clone()
    }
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

fn entry_for(id: &str, rec: &PromptRec, warm: bool) -> Value {
    let messages: Value = if warm {
        json!([["execution_cached", {"nodes": ["6", "7"]}]])
    } else {
        json!([])
    };
    let mut all = serde_json::Map::new();
    all.insert(
        id.to_string(),
        json!({
            "prompt": [1, id, rec.graph, {"client_id": rec.client_id}, []],
            "outputs": {"9": {"images": [{"filename": "saiakera_00001.png", "subfolder": "", "type": "output"}]}},
            "status": {"status_str": "success", "completed": true, "messages": messages},
        }),
    );
    Value::Object(all)
}

fn handle(stream: &mut TcpStream, state: &MockState) {
    let Some((method, raw_path, body)) = read_request(stream) else {
        return;
    };
    let path = raw_path.split('?').next().unwrap_or("").to_string();
    let route_key = if path.starts_with("/history/") {
        format!("{method} /history/{{id}}")
    } else {
        format!("{method} {path}")
    };
    *state
        .route_counts
        .lock()
        .expect("counts lock")
        .entry(route_key)
        .or_insert(0) += 1;
    match (method.as_str(), path.as_str()) {
        ("GET", "/system_stats") => respond_json(
            stream,
            200,
            &json!({
                "system": {"os": "Linux", "comfyui_version": MOCK_VERSION},
                "devices": [{"name": "mock gpu (sai243 fake; no GPU work runs)"}],
            }),
        ),
        ("GET", "/object_info") => respond_json(stream, 200, &package_catalog_document()),
        ("POST", "/prompt") => {
            state.posts.fetch_add(1, Ordering::SeqCst);
            state.post_body_bytes.store(body.len(), Ordering::SeqCst);
            if state
                .fail_next_post
                .try_update(Ordering::SeqCst, Ordering::SeqCst, |n| {
                    if n > 0 {
                        Some(n - 1)
                    } else {
                        None
                    }
                })
                .is_ok()
            {
                respond_json(stream, 500, &json!({"error": "sai243 induced POST failure"}));
                return;
            }
            let parsed: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
            let graph = parsed.get("prompt").cloned().unwrap_or(Value::Null);
            let client_id = parsed
                .get("client_id")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            *state.last_graph.lock().expect("graph lock") = graph.clone();
            let n = state.seq.fetch_add(1, Ordering::SeqCst) + 1;
            let id = format!("prompt-{n}");
            state
                .prompts
                .lock()
                .expect("prompts lock")
                .insert(
                    id,
                    PromptRec {
                        graph,
                        client_id,
                        polls: 0,
                        success_served: 0,
                    },
                );
            respond_json(
                stream,
                200,
                &json!({"prompt_id": format!("prompt-{n}"), "number": n, "node_errors": {}}),
            );
        }
        ("POST", "/interrupt") => {
            state.interrupts.fetch_add(1, Ordering::SeqCst);
            respond_json(stream, 200, &json!({}));
        }
        ("GET", "/queue") => {
            let prompts = state.prompts.lock().expect("prompts lock");
            let pending: Vec<Value> = prompts
                .iter()
                .filter(|(_, rec)| rec.polls < 2 && rec.success_served == 0)
                .enumerate()
                .map(|(i, (id, rec))| {
                    json!([i + 1, id, rec.graph, {"client_id": rec.client_id}, []])
                })
                .collect();
            respond_json(
                stream,
                200,
                &json!({"queue_running": [], "queue_pending": pending}),
            );
        }
        ("GET", "/history") => {
            let prompts = state.prompts.lock().expect("prompts lock");
            let mut all = json!({});
            for (id, rec) in prompts.iter().filter(|(_, rec)| rec.polls >= 2) {
                let entry = entry_for(id, rec, false);
                all[id] = entry[id].clone();
            }
            respond_json(stream, 200, &all);
        }
        ("GET", path) if path.starts_with("/history/") => {
            if state.fail_history_remaining.load(Ordering::SeqCst) > 0
                && state
                    .fail_history_remaining
                    .try_update(Ordering::SeqCst, Ordering::SeqCst, |n| {
                        if n > 0 {
                            Some(n - 1)
                        } else {
                            None
                        }
                    })
                    .is_ok()
            {
                state.history_failures_served.fetch_add(1, Ordering::SeqCst);
                respond_json(stream, 500, &json!({"error": "sai243 induced history failure"}));
                return;
            }
            let id = &path["/history/".len()..];
            let mut prompts = state.prompts.lock().expect("prompts lock");
            let Some(rec) = prompts.get_mut(id) else {
                respond_json(stream, 200, &json!({}));
                return;
            };
            if rec.polls < 2 {
                rec.polls += 1;
                respond_json(stream, 200, &json!({}));
                return;
            }
            let warm = rec.success_served >= 1;
            rec.success_served += 1;
            respond_json(stream, 200, &entry_for(id, rec, warm));
        }
        ("GET", "/view") => respond(stream, 200, &mock_image()),
        _ => respond_json(stream, 404, &json!({"error": "sai243 fake has no such route"})),
    }
}

fn start_server() -> MockServer {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind sai243 fake");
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
    let dir =
        std::env::temp_dir().join(format!("sai243-{name}-{}-{n}", std::process::id()));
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

fn comfy_config(endpoint: &str) -> ComfyConfig {
    ComfyConfig::with_timeouts(
        endpoint,
        Duration::from_secs(2),
        Duration::from_millis(5),
        Duration::from_secs(10),
    )
    .expect("fake endpoint is loopback")
}

fn fixed_request() -> ComfyRecipeRequest {
    ComfyRecipeRequest {
        prompt: PROMPT.to_string(),
        negative_prompt: NEGATIVE.to_string(),
        model: MODEL.to_string(),
        seed: SEED,
        steps: STEPS,
        cfg: CFG,
        width: WIDTH,
        height: HEIGHT,
        authorized: Vec::new(),
        runtime_lock_digest: None,
    }
}

/// One executed run, measured. `ctx` is kept by the caller so
/// budget usage is read from the same context that charged.
struct RunRecord {
    surface: String,
    run: usize,
    wall_ms: u128,
    job_state: String,
    rendered: bool,
    created: bool,
    receipt_verified: bool,
    server_version: String,
    prompt_id: String,
    adopted_existing: bool,
    duration_ms: u64,
    poll_count: u64,
    pending_polls: u64,
    server_reported_cached_nodes: Vec<String>,
    image_bytes: u64,
    image_blake3: String,
    posts_delta: usize,
    routes_delta: BTreeMap<String, usize>,
    http_total_delta: usize,
    post_body_bytes: usize,
    posted_graph: Value,
    budget_calls_used: u64,
    budget_samples_used: u64,
    budget_variants_used: u64,
    budget_pixels_used: u64,
    budget_result_bytes_used: u64,
    plan_digest: Option<String>,
    recipe_id: Option<String>,
    artifact_bytes: Vec<u8>,
    handle_job_id: String,
    handle_base_id: String,
    handle_path: String,
    client_id: String,
    workflow_digest: String,
}

fn routes_delta(before: &BTreeMap<String, usize>, after: &BTreeMap<String, usize>) -> BTreeMap<String, usize> {
    let mut out = BTreeMap::new();
    for (k, v) in after {
        let d = v.saturating_sub(before.get(k).copied().unwrap_or(0));
        if d > 0 {
            out.insert(k.clone(), d);
        }
    }
    out
}

fn record_from_outcome(
    surface: &str,
    run: usize,
    wall_ms: u128,
    outcome: &saiakera::media_comfy::ComfyOutcome,
    server: &MockServer,
    posts_before: usize,
    routes_before: &BTreeMap<String, usize>,
    ctx: &OperationContext,
    plan_digest: Option<String>,
    recipe_id: Option<String>,
    artifact_bytes: Vec<u8>,
) -> RunRecord {
    let evidence = outcome.evidence.clone().expect("render evidence");
    assert_eq!(
        evidence.server_version, MOCK_VERSION,
        "this leg is MOCK, labelled by the fake server version"
    );
    let usage = ctx.usage();
    let after = server.routes_snapshot();
    let delta = routes_delta(routes_before, &after);
    let total: usize = delta.values().sum();
    RunRecord {
        surface: surface.to_string(),
        run,
        wall_ms,
        job_state: format!("{:?}", outcome.executed.view.state),
        rendered: outcome.executed.rendered,
        created: outcome.created,
        receipt_verified: verify_receipt(&outcome.executed.receipt, &outcome.executed.handle).is_ok(),
        server_version: evidence.server_version.clone(),
        prompt_id: evidence.prompt_id.clone(),
        adopted_existing: evidence.adopted_existing,
        duration_ms: evidence.duration_ms,
        poll_count: evidence.poll_count,
        pending_polls: evidence.pending_polls,
        server_reported_cached_nodes: evidence.server_reported_cached_nodes.clone(),
        image_bytes: evidence.image_bytes,
        image_blake3: evidence.image_blake3.clone(),
        posts_delta: server.state.posts.load(Ordering::SeqCst) - posts_before,
        routes_delta: delta,
        http_total_delta: total,
        post_body_bytes: server.state.post_body_bytes.load(Ordering::SeqCst),
        posted_graph: server.last_graph(),
        budget_calls_used: usage.calls.used,
        budget_samples_used: usage.samples.used,
        budget_variants_used: usage.variants.used,
        budget_pixels_used: usage.pixels.used,
        budget_result_bytes_used: usage.result_bytes.used,
        plan_digest,
        recipe_id,
        artifact_bytes,
        handle_job_id: outcome.executed.handle.job_id.clone(),
        handle_base_id: outcome.executed.handle.base_id.clone(),
        handle_path: outcome.executed.handle.path.clone(),
        client_id: evidence.client_id.clone(),
        workflow_digest: evidence.workflow_digest.clone(),
    }
}

fn run_material(
    surface: &str,
    run: usize,
    server: &MockServer,
    material: &ComfyImageMaterial,
) -> RunRecord {
    let dir = tmpdir(&format!("{surface}-{run}"));
    let store = JobStore::open(dir.join("jobs"), "project-sai243", frames(1000))
        .expect("open job store");
    let ctx = OperationContext::with_default_budget();
    let mut hook = |_: saiakera::jobs::ExecPoint| Ok(());
    let posts_before = server.state.posts.load(Ordering::SeqCst);
    let routes_before = server.routes_snapshot();
    let started = Instant::now();
    let outcome = submit_and_execute(
        &store,
        &JobGrant::owner(OWNER),
        DATE,
        material,
        fixed_params(),
        frames(10),
        EXPIRES,
        &format!("sai243-{surface}-{run}"),
        comfy_config(&server.endpoint),
        &ctx,
        &mut hook,
    )
    .expect("surface executes against the fake (MOCK)");
    let wall_ms = started.elapsed().as_millis();
    let artifact_path = store
        .open_artifact(&outcome.executed.handle, &JobGrant::owner(OWNER), DATE)
        .expect("open artifact");
    let bytes = std::fs::read(&artifact_path).expect("read artifact");
    assert_eq!(bytes, mock_image());
    assert_eq!(outcome.executed.view.state, JobState::Complete);
    assert!(outcome.executed.rendered);
    record_from_outcome(
        surface,
        run,
        wall_ms,
        &outcome,
        server,
        posts_before,
        &routes_before,
        &ctx,
        None,
        None,
        bytes,
    )
}

fn run_recipe_surface(
    surface: &str,
    run: usize,
    server: &MockServer,
    request: ComfyRecipeRequest,
    snapshot: &ComfyCatalogSnapshot,
) -> RunRecord {
    let descriptor = portrait_recipe();
    let plan = compile_recipe_plan(&descriptor, &request, Some(snapshot), None)
        .expect("recipe plan compiles");
    let dir = tmpdir(&format!("{surface}-{run}"));
    let store = JobStore::open(dir.join("jobs"), "project-sai243", frames(1000))
        .expect("open job store");
    let ctx = OperationContext::with_default_budget();
    let mut hook = |_: saiakera::jobs::ExecPoint| Ok(());
    let posts_before = server.state.posts.load(Ordering::SeqCst);
    let routes_before = server.routes_snapshot();
    let started = Instant::now();
    let outcome = execute_recipe_plan(
        &plan,
        &descriptor,
        Some(snapshot),
        &plan.authorized,
        &store,
        &JobGrant::owner(OWNER),
        DATE,
        frames(10),
        EXPIRES,
        &format!("sai243-{surface}-{run}"),
        comfy_config(&server.endpoint),
        &ctx,
        &mut hook,
    )
    .expect("recipe executes against the fake (MOCK)");
    let wall_ms = started.elapsed().as_millis();
    let artifact_path = store
        .open_artifact(
            &outcome.outcome.executed.handle,
            &JobGrant::owner(OWNER),
            DATE,
        )
        .expect("open artifact");
    let bytes = std::fs::read(&artifact_path).expect("read artifact");
    assert_eq!(bytes, mock_image());
    record_from_outcome(
        surface,
        run,
        wall_ms,
        &outcome.outcome,
        server,
        posts_before,
        &routes_before,
        &ctx,
        Some(plan.plan_digest.clone()),
        Some(plan.recipe_id.clone()),
        bytes,
    )
}

fn median_usize(values: &[usize]) -> usize {
    let mut sorted = values.to_vec();
    sorted.sort_unstable();
    sorted[sorted.len() / 2]
}

fn median_u128(values: &[u128]) -> u128 {
    let mut sorted = values.to_vec();
    sorted.sort_unstable();
    sorted[sorted.len() / 2]
}

/// Background `nvidia-smi` sampler: peak process memory used
/// observed while the MOCK legs ran. A missing/failing tool
/// records an explicit error, never a zero masquerading as a
/// measurement.
struct VramSampler {
    stop: Arc<AtomicBool>,
    peak: Arc<Mutex<Option<u64>>>,
    samples: Arc<AtomicUsize>,
    error: Arc<Mutex<Option<String>>>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl VramSampler {
    fn start() -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let peak: Arc<Mutex<Option<u64>>> = Arc::new(Mutex::new(None));
        let samples = Arc::new(AtomicUsize::new(0));
        let error: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
        let handle = {
            let stop = stop.clone();
            let peak = peak.clone();
            let samples = samples.clone();
            let error = error.clone();
            std::thread::spawn(move || {
                while !stop.load(Ordering::Relaxed) {
                    match std::process::Command::new("nvidia-smi")
                        .args([
                            "--query-gpu=memory.used",
                            "--format=csv,noheader,nounits",
                        ])
                        .output()
                    {
                        Ok(out) if out.status.success() => {
                            let text = String::from_utf8_lossy(&out.stdout);
                            if let Some(v) = text
                                .lines()
                                .next()
                                .and_then(|l| l.trim().parse::<u64>().ok())
                            {
                                samples.fetch_add(1, Ordering::Relaxed);
                                let mut guard = peak.lock().expect("peak lock");
                                *guard = Some(guard.map_or(v, |p| p.max(v)));
                            } else if error.lock().expect("err lock").is_none() {
                                *error.lock().expect("err lock") = Some(format!(
                                    "nvidia-smi output unparseable: {}",
                                    text.trim()
                                ));
                            }
                        }
                        Ok(out) => {
                            if error.lock().expect("err lock").is_none() {
                                *error.lock().expect("err lock") = Some(format!(
                                    "nvidia-smi exited {}: {}",
                                    out.status,
                                    String::from_utf8_lossy(&out.stderr).trim()
                                ));
                            }
                        }
                        Err(e) => {
                            if error.lock().expect("err lock").is_none() {
                                *error.lock().expect("err lock") =
                                    Some(format!("nvidia-smi spawn failed: {e}"));
                            }
                        }
                    }
                    std::thread::sleep(Duration::from_millis(20));
                }
            })
        };
        Self {
            stop,
            peak,
            samples,
            error,
            handle: Some(handle),
        }
    }

    fn finish(mut self) -> (Option<u64>, usize, Option<String>) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
        (
            *self.peak.lock().expect("peak lock"),
            self.samples.load(Ordering::Relaxed),
            self.error.lock().expect("err lock").clone(),
        )
    }
}

/// One-line GPU probe used for the before/after values.
fn gpu_used_mib() -> Option<u64> {
    let out = std::process::Command::new("nvidia-smi")
        .args(["--query-gpu=memory.used", "--format=csv,noheader,nounits"])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .next()?
        .trim()
        .parse()
        .ok()
}

/// Executor for the conditioned leg: wraps the real recipe
/// execution handle (over the MOCK fake) as a produced
/// artifact, labelled mock in its backend string.
struct ComfyHandleExecutor {
    produced: ProducedArtifact,
}

impl CandidateExecutor for ComfyHandleExecutor {
    fn produce(&self, _request: &ConditionedMediaRequest) -> Result<ProducedArtifact, saiakera::rehearsal_exchange::ExchangeError> {
        Ok(self.produced.clone())
    }
}

fn run_json(rec: &RunRecord) -> Value {
    json!({
        "surface": rec.surface,
        "run": rec.run,
        "wall_ms": rec.wall_ms,
        "evidence_duration_ms": rec.duration_ms,
        "job_state": rec.job_state,
        "rendered": rec.rendered,
        "created": rec.created,
        "receipt_verified": rec.receipt_verified,
        "server_version": rec.server_version,
        "is_mock": true,
        "prompt_id": rec.prompt_id,
        "adopted_existing": rec.adopted_existing,
        "poll_count": rec.poll_count,
        "pending_polls": rec.pending_polls,
        "server_reported_cached_nodes": rec.server_reported_cached_nodes,
        "image_bytes": rec.image_bytes,
        "image_blake3": rec.image_blake3,
        "http_posts_delta": rec.posts_delta,
        "http_total_delta": rec.http_total_delta,
        "http_routes_delta": rec.routes_delta,
        "post_body_bytes": rec.post_body_bytes,
        "posted_graph_blake3_of_serialization": blake3::hash(&serde_json::to_vec(&rec.posted_graph).unwrap()).to_hex().to_string(),
        "budget_usage": {
            "calls_used": rec.budget_calls_used,
            "samples_used": rec.budget_samples_used,
            "variants_used": rec.budget_variants_used,
            "pixels_used": rec.budget_pixels_used,
            "result_bytes_used": rec.budget_result_bytes_used,
            "note": "real OperationContext counters charged by the renderer; not tokens (no token counter exists in codemode/budget)"
        },
        "plan_digest": rec.plan_digest,
        "recipe_id": rec.recipe_id,
        "client_id": rec.client_id,
        "workflow_digest": rec.workflow_digest,
    })
}

#[test]
fn media_journey_three_surfaces_retry_cache_and_conditioned_shot() {
    let gpu_before = gpu_used_mib();
    let sampler = VramSampler::start();
    let snapshot = package_snapshot();

    // The hand-written graph is exactly the bound built-in.
    let expected_bound = ComfyImageMaterial::builtin(PROMPT, NEGATIVE, MODEL, CFG)
        .bind(fixed_params())
        .expect("builtin binds");
    assert_eq!(raw_graph(), expected_bound, "raw graph literal == bound builtin");

    // ---- AC1: same fixed task, three surfaces, >=3 runs each ----
    let mut all_records: Vec<RunRecord> = Vec::new();
    for run in 1..=RUNS_PER_SURFACE {
        let server = start_server();
        let material = ComfyImageMaterial {
            workflow: raw_graph(),
            prompt: PROMPT.to_string(),
            negative_prompt: NEGATIVE.to_string(),
            model: MODEL.to_string(),
            cfg: CFG,
        };
        all_records.push(run_material("raw_json_api", run, &server, &material));
    }
    for run in 1..=RUNS_PER_SURFACE {
        let server = start_server();
        let material = ComfyImageMaterial::builtin(PROMPT, NEGATIVE, MODEL, CFG);
        all_records.push(run_material("typed_builder_rust", run, &server, &material));
    }
    for run in 1..=RUNS_PER_SURFACE {
        let server = start_server();
        all_records.push(run_recipe_surface(
            "semantic_recipe",
            run,
            &server,
            fixed_request(),
            &snapshot,
        ));
    }
    for rec in &all_records {
        assert_eq!(rec.posted_graph, expected_bound, "{} run {} posted the bound graph", rec.surface, rec.run);
        assert_eq!(rec.posts_delta, 1, "{} run {} submitted exactly once", rec.surface, rec.run);
        assert!(rec.receipt_verified, "{} run {} receipt verifies", rec.surface, rec.run);
        assert_eq!(rec.image_blake3, blake3::hash(&rec.artifact_bytes).to_hex().to_string());
    }

    let surface_summary = |surface: &str| -> Value {
        let recs: Vec<&RunRecord> = all_records.iter().filter(|r| r.surface == surface).collect();
        let walls: Vec<u128> = recs.iter().map(|r| r.wall_ms).collect();
        let durations: Vec<u64> = recs.iter().map(|r| r.duration_ms).collect();
        let totals: Vec<usize> = recs.iter().map(|r| r.http_total_delta).collect();
        let bodies: Vec<usize> = recs.iter().map(|r| r.post_body_bytes).collect();
        let mut sorted_durations = durations.clone();
        sorted_durations.sort_unstable();
        json!({
            "surface": surface,
            "runs": RUNS_PER_SURFACE,
            "is_mock": true,
            "server_version": MOCK_VERSION,
            "wall_ms_values": walls,
            "wall_ms_median": median_u128(&walls),
            "evidence_duration_ms_values": durations,
            "evidence_duration_ms_median": sorted_durations[sorted_durations.len() / 2],
            "http_total_per_run": totals,
            "http_total_median": median_usize(&totals),
            "http_posts_per_run": recs.iter().map(|r| r.posts_delta).collect::<Vec<_>>(),
            "post_body_bytes": bodies,
            "poll_count_per_run": recs.iter().map(|r| r.poll_count).collect::<Vec<_>>(),
            "pending_polls_per_run": recs.iter().map(|r| r.pending_polls).collect::<Vec<_>>(),
            "server_reported_cached_nodes_per_run": recs.iter().map(|r| r.server_reported_cached_nodes.clone()).collect::<Vec<_>>(),
            "budget_samples_used_per_run": recs.iter().map(|r| r.budget_samples_used).collect::<Vec<_>>(),
            "budget_result_bytes_used_per_run": recs.iter().map(|r| r.budget_result_bytes_used).collect::<Vec<_>>(),
            "plan_digest": recs.iter().find_map(|r| r.plan_digest.clone()),
            "recipe_id": recs.iter().find_map(|r| r.recipe_id.clone()),
            "posted_graph_equal_to_bound_builtin": true,
            "receipt_verified_all_runs": recs.iter().all(|r| r.receipt_verified),
            "job_state_all_runs": recs.iter().map(|r| r.job_state.clone()).collect::<Vec<_>>(),
        })
    };
    let summaries = vec![
        surface_summary("raw_json_api"),
        surface_summary("typed_builder_rust"),
        surface_summary("semantic_recipe"),
    ];

    // ---- AC2 retry leg: induced history 500s are retried (GETs) ----
    let retry_server = start_server();
    retry_server.state.fail_history_remaining.store(2, Ordering::SeqCst);
    let retry_rec = run_material(
        "typed_builder_rust_retry_history",
        1,
        &retry_server,
        &ComfyImageMaterial::builtin(PROMPT, NEGATIVE, MODEL, CFG),
    );
    let retry_failures_served = retry_server.state.history_failures_served.load(Ordering::SeqCst);
    assert_eq!(retry_rec.posts_delta, 1, "history retries never resubmit the POST");
    assert_eq!(retry_failures_served, 2, "fake served exactly the 2 induced 500s");

    // ---- AC2 no-retry leg: induced POST 500 is ambiguous, never resent ----
    let post_server = start_server();
    post_server.state.fail_next_post.store(1, Ordering::SeqCst);
    let post_error = {
        let dir = tmpdir("post-failure");
        let store = JobStore::open(dir.join("jobs"), "project-sai243", frames(1000))
            .expect("open job store");
        let ctx = OperationContext::with_default_budget();
        let mut hook = |_: saiakera::jobs::ExecPoint| Ok(());
        submit_and_execute(
            &store,
            &JobGrant::owner(OWNER),
            DATE,
            &ComfyImageMaterial::builtin(PROMPT, NEGATIVE, MODEL, CFG),
            fixed_params(),
            frames(10),
            EXPIRES,
            "sai243-post-failure",
            comfy_config(&post_server.endpoint),
            &ctx,
            &mut hook,
        )
        .expect_err("induced POST 500 must surface as an ambiguous outcome")
    };
    assert_eq!(post_error.code, OUTCOME_UNKNOWN, "{post_error:?}");
    let post_fail_posts = post_server.state.posts.load(Ordering::SeqCst);
    assert_eq!(post_fail_posts, 1, "POST is never blind-retried");
    let post_fail_routes = post_server.routes_snapshot();

    // ---- AC2 cache/adoption leg: second identical run on same server ----
    let cache_server = start_server();
    let cold = run_material(
        "typed_builder_rust_cache_cold",
        1,
        &cache_server,
        &ComfyImageMaterial::builtin(PROMPT, NEGATIVE, MODEL, CFG),
    );
    assert!(cold.server_reported_cached_nodes.is_empty(), "cold run: server reported no cached nodes");
    assert!(!cold.adopted_existing);
    let warm = run_material(
        "typed_builder_rust_cache_warm",
        2,
        &cache_server,
        &ComfyImageMaterial::builtin(PROMPT, NEGATIVE, MODEL, CFG),
    );
    assert!(warm.adopted_existing, "warm identical run adopts the existing prompt by client id");
    assert_eq!(warm.posts_delta, 0, "warm run submits nothing");
    assert_eq!(
        warm.server_reported_cached_nodes,
        vec!["6".to_string(), "7".to_string()],
        "fake synthesised execution_cached on the warm repeat; Saiakera only parses/reports it"
    );
    assert_eq!(cache_server.state.posts.load(Ordering::SeqCst), 1);

    // ---- AC1 conditioned shot via the recipe surface (SAI-238/239) ----
    let rehearsal_path = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/el-paso-ensayo.json");
    let doc: Rehearsal = serde_json::from_slice(
        &std::fs::read(&rehearsal_path).expect("committed rehearsal reads"),
    )
    .expect("committed rehearsal parses");
    let pack = export_conditioning_pack(&doc).expect("conditioning pack exports");
    let sample = condition_sample(&doc, 10).expect("frame 10 conditions");
    let conditioned = conditioned_request(&pack, &sample).expect("conditioned request binds");
    let recipe_request = conditioned_recipe_request(
        &pack,
        &sample,
        &RecipeMappingOptions {
            prompt: PROMPT.to_string(),
            negative_prompt: NEGATIVE.to_string(),
            model: MODEL.to_string(),
            seed: None,
            steps: None,
            cfg: None,
            authorized: Vec::new(),
        },
    )
    .expect("conditioned recipe request maps");
    assert_eq!(
        (recipe_request.width, recipe_request.height),
        (
            u16::try_from(pack.dimensions.width).unwrap(),
            u16::try_from(pack.dimensions.height).unwrap()
        ),
        "pack dimensions are forced, never caller-chosen"
    );
    let cond_server = start_server();
    let cond_rec = run_recipe_surface(
        "conditioned_shot_recipe",
        1,
        &cond_server,
        recipe_request.clone(),
        &snapshot,
    );
    assert_eq!(cond_rec.posts_delta, 1);

    let executor = ComfyHandleExecutor {
        produced: ProducedArtifact::from_comfy_handle(
            cond_rec.handle_path.clone(),
            cond_rec.image_blake3.clone(),
            pack.dimensions.width,
            pack.dimensions.height,
            format!("comfy-mock-fixture:{MOCK_VERSION}"),
        ),
    };
    let candidate = produce_candidate(&pack, &conditioned, &executor)
        .expect("candidate seals over the recipe execution handle");
    let candidate_again = produce_candidate(&pack, &conditioned, &executor)
        .expect("candidate production is deterministic");
    assert_eq!(candidate.candidate_id, candidate_again.candidate_id);
    assert_eq!(candidate.candidate_digest, candidate_again.candidate_digest);
    assert_eq!(candidate.shot, sample.shot);
    assert!(candidate.receipt.evidence_scope.contains("comfy-mock-fixture"));

    let cand_dir = tmpdir("candidates");
    let cand_store = cand_dir.join("store");
    let stored_id = store_candidate(&cand_store, &candidate).expect("candidate stores inertly");
    assert_eq!(stored_id, candidate.candidate_id);
    assert_eq!(
        approved_candidate(&cand_store).expect("approval read"),
        None,
        "production alone approves nothing"
    );

    // Provenance over the delivered bytes, beside an independent
    // receipt built from the real evidence fields of this run.
    let receipt = GenerationReceipt {
        job_id: Some(cond_rec.handle_job_id.clone()),
        base_id: Some(cond_rec.handle_base_id.clone()),
        backend: Some(format!("comfy-mock-fixture:{MOCK_VERSION}")),
        project_id: Some("project-sai243".to_string()),
        workflow_digest: Some(cond_rec.workflow_digest.clone()),
        requested_workflow: Some(cond_rec.posted_graph.clone()),
        prompt_id: Some(cond_rec.prompt_id.clone()),
        client_id: Some(cond_rec.client_id.clone()),
        endpoint: Some(cond_server.endpoint.clone()),
        server_version: Some(MOCK_VERSION.to_string()),
        model: Some(MODEL.to_string()),
        seed: Some(json!(recipe_request.seed)),
        steps: Some(json!(recipe_request.steps)),
        cfg: Some(json!(recipe_request.cfg)),
        width: Some(json!(recipe_request.width)),
        height: Some(json!(recipe_request.height)),
        prompt_text: Some(PROMPT.to_string()),
        negative_text: Some(NEGATIVE.to_string()),
        duration_ms: Some(cond_rec.duration_ms),
        poll_count: Some(cond_rec.poll_count),
        pending_polls: Some(cond_rec.pending_polls),
        adopted_existing: Some(cond_rec.adopted_existing),
        server_reported_cached_nodes: cond_rec.server_reported_cached_nodes.clone(),
        artifact_digest: Some(cond_rec.image_blake3.clone()),
        size_bytes: Some(cond_rec.image_bytes),
        source_revision: Some(pack.source_revision.clone()),
        pack_digest: Some(pack.pack_digest.clone()),
        candidate_id: Some(candidate.candidate_id.clone()),
        candidate_digest: Some(candidate.candidate_digest.clone()),
        shot: Some(sample.shot.clone()),
        ..Default::default()
    };
    let report = inspect_artifact_bytes(
        &cond_rec.handle_path,
        &cond_rec.artifact_bytes,
        &InspectionInputs {
            receipt: Some(receipt),
            ..Default::default()
        },
    )
    .expect("provenance inspection seals");
    assert!(!report.cinematically_approved(), "provenance never approves");
    assert_eq!(
        report.generation.artifact_digest_matches_inspected.status(), "measured"
    );
    assert_eq!(report.generation.artifact_digest_matches_inspected.value().cloned(), Some(true));

    // Director promotion: a stale revision refuses and changes
    // nothing; only the pack's own revision promotes.
    let stale = promote_candidate(&cand_store, &pack, &candidate.candidate_id, "stale-revision");
    assert!(stale.is_err(), "stale promotion must refuse");
    assert_eq!(approved_candidate(&cand_store).expect("approval read"), None);
    let promotion = promote_candidate(
        &cand_store,
        &pack,
        &candidate.candidate_id,
        &pack.source_revision,
    )
    .expect("Director promotion approves the conditioned candidate");
    assert_eq!(promotion.candidate_id, candidate.candidate_id);
    let approved = approved_candidate(&cand_store)
        .expect("approval read")
        .expect("approval present after promotion");
    assert_eq!(approved.candidate_digest, candidate.candidate_digest);

    let (vram_peak, vram_samples, vram_error) = sampler.finish();
    let gpu_after = gpu_used_mib();

    let document = json!({
        "schema": "saiakera.sai243-media-journey-measurements.v1",
        "is_mock": true,
        "mock_label": "all execution legs ran against a deterministic fake ComfyUI (loopback HTTP); server_version 0.49.3-mock-fixture asserted per run; no Python, model or GPU generation ran",
        "fixed_task": {
            "prompt": PROMPT,
            "negative_prompt": NEGATIVE,
            "model": MODEL,
            "seed": SEED,
            "steps": STEPS,
            "cfg": CFG,
            "width": WIDTH,
            "height": HEIGHT,
        },
        "runs_per_surface": RUNS_PER_SURFACE,
        "surface_summaries": summaries,
        "runs": all_records.iter().map(run_json).collect::<Vec<_>>(),
        "posted_graphs_all_equal": all_records.iter().all(|r| r.posted_graph == expected_bound),
        "retry_leg_history_500": {
            "induced_failures": 2,
            "failures_served_by_fake": retry_failures_served,
            "outcome": "success after GET retries",
            "http_posts": retry_rec.posts_delta,
            "http_routes_delta": retry_rec.routes_delta,
            "http_total": retry_rec.http_total_delta,
            "wall_ms": retry_rec.wall_ms,
            "note": "GET /history polls retry in the product (reads are safe); the POST is never resent"
        },
        "post_failure_leg": {
            "induced": "fake answers the first POST /prompt with status 500",
            "error_code": post_error.code,
            "http_posts_observed_by_fake": post_fail_posts,
            "http_routes": post_fail_routes,
            "note": "product declares the submit ambiguous (outcome_unknown) and never blind-retries a POST; reconciliation is search-before-submit on resume"
        },
        "cache_leg": {
            "surface": "typed_builder_rust, same fake server, second identical intention in a fresh job store",
            "cold": run_json(&cold),
            "warm": run_json(&warm),
            "total_posts_on_server": cache_server.state.posts.load(Ordering::SeqCst),
            "note": "warm run adopted the existing prompt by client id (0 new POSTs). The execution_cached nodes are synthesised by the fake on warm repeat polls; Saiakera only parses and reports them (SAI-236 seam), exactly as it would a real server event. No real ComfyUI cache was observed."
        },
        "conditioned_shot": {
            "rehearsal": "examples/el-paso-ensayo.json",
            "pack_digest": pack.pack_digest,
            "source_revision": pack.source_revision,
            "shot": sample.shot,
            "montage_frame": sample.montage_frame,
            "local_frame": sample.local_frame,
            "world_frame": sample.world_frame,
            "pose_digest": sample.pose_digest,
            "pack_dimensions": {"width": pack.dimensions.width, "height": pack.dimensions.height},
            "derived_recipe_request": {
                "seed": recipe_request.seed,
                "steps": recipe_request.steps,
                "cfg": recipe_request.cfg,
                "width": recipe_request.width,
                "height": recipe_request.height,
            },
            "execution": run_json(&cond_rec),
            "candidate_id": candidate.candidate_id,
            "candidate_digest": candidate.candidate_digest,
            "candidate_backend": candidate.backend,
            "candidate_production_deterministic": true,
            "provenance": {
                "report_digest": report.report_digest,
                "cinematically_approved": report.cinematically_approved(),
                "artifact_digest_matches_inspected_status": report.generation.artifact_digest_matches_inspected.status(),
                "artifact_digest_matches_inspected": report.generation.artifact_digest_matches_inspected.value(),
                "server_version_declared": report.generation.server_version.value(),
                "origin_refs": report.generation.origin_refs,
            },
            "promotion": {
                "stale_revision_refused": true,
                "approval_before_promotion_present": false,
                "candidate_id": promotion.candidate_id,
                "candidate_digest": promotion.candidate_digest,
                "previous_approved_digest": promotion.previous_approved_digest,
                "approved_digest": promotion.approved_digest,
                "approved_candidate_digest_matches": approved.candidate_digest == candidate.candidate_digest,
            },
            "is_mock": true,
            "note": "executor wraps the recipe execution handle over the fake; backend string says comfy-mock-fixture. Promotion is the only approval writer; provenance approved nothing."
        },
        "vram_sampler_during_mock_legs": {
            "available": vram_peak.is_some(),
            "peak_memory_used_mib": vram_peak,
            "samples": vram_samples,
            "error": vram_error,
            "memory_used_mib_before": gpu_before,
            "memory_used_mib_after": gpu_after,
            "note": "sampled with nvidia-smi while the fake legs ran; the fake performs no GPU work, so this peak measures the idle host, not generation VRAM (real generation NOT_RUN, see evidence)"
        },
        "tokens": {
            "status": "NOT_RUN",
            "cause": "no token counter exists in src/codemode.rs or src/operation.rs budget telemetry (searched: only the unrelated session generation token); budget calls/samples/result_bytes and HTTP payload bytes are recorded separately and are never relabelled as tokens"
        },
    });

    if let Ok(out) = std::env::var("SAI243_OUT") {
        if let Some(parent) = Path::new(&out).parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        std::fs::write(
            &out,
            format!("{}\n", serde_json::to_string_pretty(&document).expect("measurements serialize")),
        )
        .expect("measurements write to SAI243_OUT");
    }
    println!(
        "SAI243_MEASUREMENTS {}",
        serde_json::to_string(&document).expect("measurements serialize")
    );
}


