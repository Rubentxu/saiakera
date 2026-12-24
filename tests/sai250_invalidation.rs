//! SAI-250 (A07): selective invalidation across creative
//! package changes — the cross-seam matrix the earlier
//! suites do not pin.
//!
//! SAI-236 already proves variation derivation, cache
//! reporting and affinity inside the Comfy seam; SAI-238
//! proves the conditioning pack / candidate / promotion
//! seam alone; SAI-240 proves the creative package alone.
//! What none of them pins is the *cross* effect of changing
//! exactly one thing at a time on one base creative
//! intention that spans all three seams at once:
//!
//! | change        | generation (media) | conditioning pack | model lock |
//! |---------------|--------------------|-------------------|------------|
//! | seed only     | new job + POST      | untouched         | untouched  |
//! | model only    | new job + POST      | untouched         | refuses new|
//! | caption only  | new job + POST      | untouched (pose)  | untouched  |
//! | camera only   | untouched (no POST)| new pack digest   | untouched  |
//! | nothing       | replay, 0 new POSTs | identical         | untouched  |
//!
//! Every cell below records real counters at each leg:
//! fake-ComfyUI POSTs and job creations, candidate-executor
//! calls, promotion attempts and their receipts, pack /
//! pose / fingerprint / client-id digests, and the package
//! model-lock file hash. The fake backend is labelled MOCK
//! everywhere its words appear (`0.49.3-mock-sai250` server
//! version, `deterministic-fake-mock` candidate backend);
//! no real ComfyUI, GPU or model byte participates, and no
//! pixel determinism is claimed — the fake ComfyUI always
//! reports `execution_cached` nodes `["6", "7"]` verbatim,
//! which is recorded as the server's words, never upgraded
//! to a Saiakera cache claim.
//!
//! Cell 4 found the one incorrect invalidation: a
//! camera-only change moved neither the film revision
//! (it hashes the montage alone) nor the pack digest
//! (it sealed only the camera mode word), so a candidate
//! conditioned under the old camera promoted cleanly
//! against the new pack. The fix seals the declared shot
//! camera into the pack (`ConditioningShot::camera_digest`,
//! regression in `rehearsal_exchange::tests`); this matrix
//! is the cross-seam evidence that the fix holds with the
//! Media legs counted beside it.

use saiakera::budget::Amount;
use saiakera::jobs::{JobGrant, JobState, JobStore};
use saiakera::media_comfy::{
    AffinityContext, COMFY_MODEL_MISSING, ComfyCatalogSnapshot, ComfyConfig, ComfyImageMaterial,
    ComfyVariation, ImageParams, ParamOverride, derive_variation, execute_variation,
};
use saiakera::media_package::{COMFY_PACKAGE_INVALID, load_validated_package};
use saiakera::media_recipe::compile_recipe_plan;
use saiakera::modules::rehearsal::Rehearsal;
use saiakera::operation::OperationContext;
use saiakera::rehearsal_exchange::{
    CandidateExecutor, ConditionedMediaRequest, DeterministicFakeExecutor, ExchangeResult,
    ProducedArtifact, RecipeMappingOptions, STALE_REVISION, approved_digest, condition_sample,
    conditioned_recipe_request, conditioned_request, export_conditioning_pack, produce_candidate,
    promote_candidate, store_candidate,
};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const PROJECT: &str = "project-sai250";
const DATE: &str = "2026-12-23";
const EXPIRES: &str = "2026-12-31";
const OWNER: &str = "alice";
const BASE_MODEL: &str = saiakera::media_install::MINIMAL_CHECKPOINT_NAME;
const OTHER_MODEL: &str = "sai250-other-checkpoint.safetensors";
const BASE_PROMPT: &str = "portrait of a lighthouse keeper at dawn";
const NEW_PROMPT: &str = "portrait of a lighthouse keeper at dusk";
const PINNED_CATALOG: &str = include_str!("../sdk/typescript/fixtures/comfy-object-info.json");

fn mini() -> Rehearsal {
    serde_json::from_value(json!({
        "version": 1,
        "name": "mini",
        "escena": {
            "version": 1,
            "name": "mini-escena",
            "road": { "x_limits": [-9, 9], "z_limits": [-1.5, 1.5] },
            "camera": { "eye": [0, 24, 0], "target": [0, 0, 0], "fov_deg": 38, "up": [0, 0, -1] },
            "subject": "carro",
            "instances": [
                { "id": "bloque", "form": "box", "size": [6, 0.6, 3], "position": [0, -0.3, 3] },
                { "id": "carro", "form": "box", "size": [2.4, 1.4, 1.6], "position": [-3.5, 0, 0],
                  "trayectoria": { "claves": [
                    { "fotograma": 0, "posicion": [-3.5, 0, 0] },
                    { "fotograma": 7, "posicion": [3.5, 0, 0] }
                  ] } }
            ]
        },
        "pelicula": {
            "version": 1, "film": "mini", "fps": 24, "subject": "probe",
            "continuity": { "preserve_direction": true, "min_displacement_px": 0.5 },
            "shots": [
                { "id": "A", "start": 0, "end": 4, "world_origin": 0, "camera_end_cm": 0 },
                { "id": "B", "start": 4, "end": 8, "world_origin": 4, "camera_end_cm": 0 }
            ]
        },
        "camaras": [
            { "id": "A", "camera": { "eye": [0, 1, 8], "target": [0, 0, 0], "fov_deg": 38 } },
            { "id": "B", "camera": { "eye": [0, 1, 8], "target": [0, 0, 0], "fov_deg": 38 } }
        ],
        "muestras": [3, 4]
    }))
    .expect("mini rehearsal parses")
}

/// Catalog document (the SAI-240 pinned fixture) adjusted
/// to list exactly the given checkpoints as cataloged
/// loader choices.
fn catalog_document(models: &[&str]) -> Value {
    let mut doc: Value = serde_json::from_str(PINNED_CATALOG).expect("pinned catalog parses");
    doc["CheckpointLoaderSimple"]["input"]["required"]["ckpt_name"][0] =
        json!(models.iter().collect::<Vec<_>>());
    doc
}

fn catalog_snapshot(models: &[&str]) -> ComfyCatalogSnapshot {
    ComfyCatalogSnapshot::from_object_info(&catalog_document(models))
        .expect("catalog snapshot builds")
}

// ---------------------------------------------------------------------------
// Deterministic fake ComfyUI (SAI-236/240 surface, reduced):
// real loopback HTTP, counted POST /prompt submissions with
// recorded graphs + client_ids, history that completes on
// the third poll and always reports execution_cached nodes
// ["6", "7"] verbatim. Labelled MOCK by its server version.
// ---------------------------------------------------------------------------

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
    seq: AtomicUsize,
    last_graph: Mutex<Value>,
}

struct MockServer {
    state: Arc<MockState>,
    endpoint: String,
}

fn mock_image() -> Vec<u8> {
    let mut bytes = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut counter = 0u32;
    while bytes.len() < 1024 {
        let block = blake3::hash(format!("sai250-mock-image:{counter}").as_bytes());
        bytes.extend_from_slice(block.as_bytes());
        counter += 1;
    }
    bytes.truncate(1024);
    bytes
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
                "system": {"os": "Linux", "comfyui_version": "0.49.3-mock-sai250"},
                "devices": [{"name": "mock GPU", "type": "cuda", "index": 0}],
            }),
        ),
        ("GET", "/object_info") => {
            respond_json(stream, 200, &catalog_document(&[BASE_MODEL, OTHER_MODEL]));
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
            let n = state.seq.fetch_add(1, Ordering::SeqCst) + 1;
            let id = format!("prompt-{n}");
            *state.last_graph.lock().expect("graph lock") = graph.clone();
            state.prompts.lock().expect("mock lock").insert(
                id.clone(),
                PromptRec {
                    graph,
                    client_id,
                    polls: 0,
                    finished: false,
                },
            );
            respond_json(
                stream,
                200,
                &json!({"prompt_id": id, "number": n, "node_errors": {}}),
            );
        }
        ("POST", "/interrupt") => respond_json(stream, 200, &json!({})),
        ("GET", "/queue") => {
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
        ("GET", "/history") => respond_json(stream, 200, &json!({})),
        ("GET", path) if path.starts_with("/history/") => {
            let id = &path["/history/".len()..];
            let mut prompts = state.prompts.lock().expect("mock lock");
            let Some(rec) = prompts.get_mut(id) else {
                respond_json(stream, 200, &json!({}));
                return;
            };
            if !rec.finished {
                rec.polls += 1;
                if rec.polls <= 2 {
                    respond_json(stream, 200, &json!({}));
                    return;
                }
                rec.finished = true;
            }
            let mut all = serde_json::Map::new();
            all.insert(
                id.to_string(),
                json!({
                    "prompt": [1, id, rec.graph, {"client_id": rec.client_id}, []],
                    "outputs": {"9": {"images": [{"filename": "saiakera_9.png", "subfolder": "", "type": "output"}]}},
                    "status": {"status_str": "success", "completed": true,
                               "messages": [["execution_cached", {"nodes": ["6", "7"]}]]},
                }),
            );
            respond_json(stream, 200, &Value::Object(all));
        }
        ("GET", "/view") => respond(stream, 200, &mock_image()),
        _ => respond_json(stream, 404, &json!({"error": "mock has no such route"})),
    }
}

fn start_server() -> MockServer {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock ComfyUI");
    let port = listener.local_addr().expect("mock addr").port();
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

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

static SEQ: AtomicUsize = AtomicUsize::new(0);

fn tmpdir(name: &str) -> PathBuf {
    let n = SEQ.fetch_add(1, Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!("sai250-{name}-{}-{n}", std::process::id()));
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

fn committed_package() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/creative-package")
}

fn file_blake3(path: &Path) -> String {
    blake3::hash(&std::fs::read(path).expect("file reads"))
        .to_hex()
        .to_string()
}

/// Candidate executor that counts calls and delegates to
/// the shipped deterministic fake (MOCK backend string
/// preserved verbatim in every receipt).
struct CountingExecutor {
    calls: Arc<AtomicUsize>,
}

impl CandidateExecutor for CountingExecutor {
    fn produce(&self, request: &ConditionedMediaRequest) -> ExchangeResult<ProducedArtifact> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        DeterministicFakeExecutor.produce(request)
    }
}

#[derive(Clone, Copy)]
struct Counters {
    posts: usize,
    jobs: usize,
    executor_calls: usize,
}

fn client_of(variation: &ComfyVariation) -> String {
    variation
        .material
        .client_id(&variation.params.to_job_input())
}

fn bound_ckpt(variation: &ComfyVariation) -> String {
    variation
        .material
        .bind(variation.params)
        .expect("bound graph")["4"]["inputs"]["ckpt_name"]
        .as_str()
        .expect("ckpt_name is text")
        .to_string()
}

fn bound_prompt(variation: &ComfyVariation) -> String {
    variation
        .material
        .bind(variation.params)
        .expect("bound graph")["6"]["inputs"]["text"]
        .as_str()
        .expect("prompt text is text")
        .to_string()
}

fn run_variation(
    store: &JobStore,
    variation: &ComfyVariation,
    endpoint: &str,
) -> saiakera::media_comfy::VariationOutcome {
    let ctx = OperationContext::with_default_budget();
    let mut hook = |_: saiakera::jobs::ExecPoint| Ok(());
    execute_variation(
        store,
        &JobGrant::owner(OWNER),
        DATE,
        variation,
        frames(10),
        EXPIRES,
        ComfyConfig::with_timeouts(
            endpoint,
            Duration::from_secs(2),
            Duration::from_millis(5),
            Duration::from_secs(10),
        )
        .expect("mock endpoint is loopback"),
        &ctx,
        &mut hook,
        &AffinityContext::default(),
        None,
    )
    .expect("variation executes against the fake (MOCK)")
}

/// One promotion attempt, counted: returns (promoted, refusal
/// code when refused).
fn try_promote(
    store: &Path,
    pack: &saiakera::rehearsal_exchange::ConditioningPack,
    candidate_id: &str,
    expected_revision: &str,
) -> (bool, Option<String>) {
    match promote_candidate(store, pack, candidate_id, expected_revision) {
        Ok(_) => (true, None),
        Err(e) => (false, Some(e.code.to_string())),
    }
}

fn counters_of(store: &JobStore, server: &MockServer, calls: &AtomicUsize) -> Counters {
    Counters {
        posts: server.state.posts.load(Ordering::SeqCst),
        jobs: store.current_state().expect("ledger").records.len(),
        executor_calls: calls.load(Ordering::SeqCst),
    }
}

#[test]
fn selective_invalidation_matrix_across_package_changes() {
    // ---------- Base intention spanning all three seams ----------
    let server = start_server();
    let jobs_dir = tmpdir("jobs");
    let store = JobStore::open(jobs_dir.join("jobs"), PROJECT, frames(1000)).expect("job store");
    let cand_store = tmpdir("candidates");

    let loaded = load_validated_package(&committed_package()).expect("committed package loads");
    assert_eq!(loaded.profile.models.len(), 1);
    let lock_model = loaded.profile.models[0].clone();
    assert_eq!(lock_model.filename, BASE_MODEL);
    let lock_file_hash_before = file_blake3(&committed_package().join("model-lock.json"));
    let profile_digest_before = loaded.profile.profile_digest();

    let doc = mini();
    let pack0 = export_conditioning_pack(&doc).expect("pack exports");
    assert_eq!(pack0.shots[0].camera_digest.len(), 64);
    let sample0 = condition_sample(&doc, 3).expect("frame 3 conditions");
    assert_eq!(sample0.shot, "A");
    let request0 = conditioned_request(&pack0, &sample0).expect("request binds");
    let recipe0 = conditioned_recipe_request(
        &pack0,
        &sample0,
        &RecipeMappingOptions {
            prompt: BASE_PROMPT.to_string(),
            negative_prompt: "blurry".to_string(),
            model: BASE_MODEL.to_string(),
            seed: Some(42),
            steps: Some(20),
            cfg: Some(7.0),
            authorized: Vec::new(),
        },
    )
    .expect("conditioned recipe request");
    assert_eq!(
        (recipe0.width, recipe0.height),
        (
            pack0.dimensions.width as u16,
            pack0.dimensions.height as u16
        )
    );

    let material0 = ComfyImageMaterial::builtin(BASE_PROMPT, "blurry", BASE_MODEL, 7.0);
    let params0 = ImageParams {
        seed: recipe0.seed,
        steps: recipe0.steps,
        width: recipe0.width,
        height: recipe0.height,
    };
    let base_var = derive_variation(&material0, params0, &[], &[], None).expect("base variation");
    let base_client = client_of(&base_var);

    let exec_calls = Arc::new(AtomicUsize::new(0));
    let executor = CountingExecutor {
        calls: exec_calls.clone(),
    };
    let counters = |store: &JobStore| counters_of(store, &server, &exec_calls);

    let base_run = run_variation(&store, &base_var, &server.endpoint);
    assert!(base_run.outcome.created);
    assert!(base_run.outcome.executed.rendered);
    assert_eq!(base_run.outcome.executed.view.state, JobState::Complete);
    let base_obs = base_run.observation.expect("base observation");
    assert_eq!(base_obs.cache_claim, "reported_by_server");
    assert_eq!(
        base_obs.server_reported_cached_nodes,
        vec!["6".to_string(), "7".to_string()]
    );
    let evidence0 = base_run.outcome.evidence.expect("base evidence");
    assert_eq!(
        evidence0.server_version, "0.49.3-mock-sai250",
        "MOCK label is the fake's own version string"
    );

    let candidate0 =
        produce_candidate(&pack0, &request0, &executor).expect("base candidate (MOCK executor)");
    assert_eq!(candidate0.backend, "deterministic-fake-mock");
    assert_eq!(
        candidate0.receipt.effective.backend,
        "deterministic-fake-mock"
    );
    store_candidate(&cand_store, &candidate0).expect("base candidate stores");
    let (promoted, code) = try_promote(
        &cand_store,
        &pack0,
        &candidate0.candidate_id,
        &pack0.source_revision,
    );
    assert!(promoted, "base promotion: {code:?}");
    let approved_after_base = approved_digest(&cand_store)
        .expect("approved digest")
        .expect("approved");
    let after_base = counters(&store);
    assert_eq!(
        (after_base.posts, after_base.jobs, after_base.executor_calls),
        (1, 1, 1)
    );

    // ---------- Cell 1: seed only ----------
    let before = counters(&store);
    let approved_before = approved_digest(&cand_store).expect("approved");
    let var1 = derive_variation(&material0, params0, &[ParamOverride::Seed(43)], &[], None)
        .expect("seed variation");
    assert_eq!(var1.workflow_digest, base_var.workflow_digest);
    assert_eq!(
        var1.material_fingerprint, base_var.material_fingerprint,
        "seed binds through job input, not material"
    );
    assert_eq!(var1.material.model, BASE_MODEL);
    assert_ne!(var1.variation_id, base_var.variation_id);
    assert_ne!(client_of(&var1), base_client);
    let pack1 = export_conditioning_pack(&doc).expect("pack re-export");
    assert_eq!(
        pack1.pack_digest, pack0.pack_digest,
        "seed is not a conditioning fact"
    );
    assert_eq!(
        condition_sample(&doc, 3).expect("resample").pose_digest,
        sample0.pose_digest
    );
    let run1 = run_variation(&store, &var1, &server.endpoint);
    assert!(run1.outcome.created && run1.outcome.executed.rendered);
    let obs1 = run1.observation.expect("cell1 observation");
    assert_eq!(obs1.cache_claim, "reported_by_server");
    assert_eq!(
        obs1.server_reported_cached_nodes,
        vec!["6".to_string(), "7".to_string()]
    );
    let (c1_promoted, c1_code) = try_promote(
        &cand_store,
        &pack1,
        &candidate0.candidate_id,
        &pack1.source_revision,
    );
    assert!(
        c1_promoted,
        "seed change does not stale the Director candidate: {c1_code:?}"
    );
    assert_eq!(
        approved_digest(&cand_store).expect("approved"),
        approved_before
    );
    let after1 = counters(&store);
    assert_eq!(
        file_blake3(&committed_package().join("model-lock.json")),
        lock_file_hash_before
    );
    let c1 = json!({
        "change": "seed 42->43 only",
        "expected": "generation invalidated (new job+POST, new client_id); pack digest, pose, material fingerprint and model lock untouched; candidate still promotable",
        "posts_delta": after1.posts - before.posts,
        "jobs_delta": after1.jobs - before.jobs,
        "executor_calls_delta": after1.executor_calls - before.executor_calls,
        "client_id_changed": client_of(&var1) != base_client,
        "variation_id_changed": var1.variation_id != base_var.variation_id,
        "material_fingerprint_changed": var1.material_fingerprint != base_var.material_fingerprint,
        "workflow_digest_changed": var1.workflow_digest != base_var.workflow_digest,
        "pack_digest_changed": pack1.pack_digest != pack0.pack_digest,
        "pose_digest_changed": false,
        "model_lock_file_changed": false,
        "server_reported_cached_nodes": obs1.server_reported_cached_nodes,
        "cache_claim": obs1.cache_claim,
        "promotion_attempts": 1, "promotion_promoted": c1_promoted,
        "approved_digest_changed_by_promotion": false,
        "model_bytes_touched": 0,
    });
    assert_eq!(c1["posts_delta"], 1);
    assert_eq!(c1["jobs_delta"], 1);
    assert_eq!(c1["executor_calls_delta"], 0);

    // ---------- Cell 2: model identity only ----------
    let before = counters(&store);
    let var2 = derive_variation(
        &material0,
        params0,
        &[ParamOverride::Model(OTHER_MODEL.to_string())],
        &[],
        None,
    )
    .expect("model variation");
    assert_eq!(
        var2.workflow_digest, base_var.workflow_digest,
        "template unchanged; the bound checkpoint value moves"
    );
    assert_ne!(var2.material_fingerprint, base_var.material_fingerprint);
    assert_ne!(
        var2.material.backend_name(),
        base_var.material.backend_name()
    );
    assert_ne!(client_of(&var2), base_client);
    assert_eq!(bound_ckpt(&var2), OTHER_MODEL);
    assert_eq!(bound_ckpt(&base_var), BASE_MODEL);

    // Compile leg against a snapshot that catalogs only the
    // locked checkpoint: the new identity is not silently
    // accepted under the old catalog.
    let request_other = conditioned_recipe_request(
        &pack0,
        &sample0,
        &RecipeMappingOptions {
            prompt: BASE_PROMPT.to_string(),
            negative_prompt: "blurry".to_string(),
            model: OTHER_MODEL.to_string(),
            seed: Some(42),
            steps: Some(20),
            cfg: Some(7.0),
            authorized: Vec::new(),
        },
    )
    .expect("conditioned request with other model");
    let snapshot_old = catalog_snapshot(&[BASE_MODEL]);
    let posts_before_compile = counters(&store).posts;
    let compile_err =
        compile_recipe_plan(&loaded.recipe, &request_other, Some(&snapshot_old), None)
            .expect_err("other checkpoint is not cataloged by the old snapshot");
    assert_eq!(compile_err.code, COMFY_MODEL_MISSING);
    assert_eq!(
        counters(&store).posts,
        posts_before_compile,
        "compile is offline: no POST"
    );

    // Package-lock leg: a consumer copy whose preview request
    // names the other checkpoint — with the manifest pin
    // honestly re-derived over the mutated bytes, so the only
    // refusal left is the lock binding itself — refuses
    // because the lock pins the base checkpoint, not this one.
    let copy = tmpdir("consumer-other-model");
    for entry in std::fs::read_dir(committed_package()).expect("package reads") {
        let entry = entry.expect("package entry");
        std::fs::copy(entry.path(), copy.join(entry.file_name())).expect("copy package file");
    }
    let mut preview_doc: Value = serde_json::from_slice(
        &std::fs::read(copy.join("preview-request.json")).expect("preview reads"),
    )
    .expect("preview parses");
    preview_doc["model"] = json!(OTHER_MODEL);
    let preview_bytes = serde_json::to_vec_pretty(&preview_doc).expect("preview serializes");
    std::fs::write(copy.join("preview-request.json"), &preview_bytes).expect("preview writes");
    let mut manifest_doc: Value =
        serde_json::from_slice(&std::fs::read(copy.join("manifest.json")).expect("manifest reads"))
            .expect("manifest parses");
    manifest_doc["preview_request_file"]["blake3"] =
        json!(blake3::hash(&preview_bytes).to_hex().to_string());
    std::fs::write(
        copy.join("manifest.json"),
        format!(
            "{}\n",
            serde_json::to_string_pretty(&manifest_doc).expect("manifest serializes")
        ),
    )
    .expect("manifest writes");
    let lock_err = load_validated_package(&copy).expect_err("unlocked checkpoint refuses");
    assert_eq!(lock_err.code, COMFY_PACKAGE_INVALID);
    assert_eq!(lock_err.path.as_deref(), Some("preview_request_file.model"));
    assert_eq!(
        loaded.profile.profile_digest(),
        profile_digest_before,
        "committed lock untouched"
    );

    // Generation leg: the fake catalogs both checkpoints, so
    // the new identity executes as a new job whose posted
    // graph names the new checkpoint — never a replay of the
    // old job under its client_id.
    let run2 = run_variation(&store, &var2, &server.endpoint);
    assert!(run2.outcome.created && run2.outcome.executed.rendered);
    let posted2 = server
        .state
        .last_graph
        .lock()
        .expect("posted graph")
        .clone();
    assert_eq!(posted2["4"]["inputs"]["ckpt_name"], json!(OTHER_MODEL));
    let obs2 = run2.observation.expect("cell2 observation");
    assert_eq!(
        obs2.server_reported_cached_nodes,
        vec!["6".to_string(), "7".to_string()]
    );
    let (c2_promoted, c2_code) = try_promote(
        &cand_store,
        &pack0,
        &candidate0.candidate_id,
        &pack0.source_revision,
    );
    assert!(
        c2_promoted,
        "model identity is a Media-side binding; the Director seal carries no model: {c2_code:?}"
    );
    let after2 = counters(&store);
    let c2 = json!({
        "change": "checkpoint only (recipe/material model)",
        "expected": "generation invalidated (new job+POST naming the new checkpoint, new fingerprint/client_id); model<->lock binding refuses the new identity (snapshot compile comfy_model_missing; package load comfy_package_invalid_request at preview_request_file.model); pack/pose untouched; old model never replayed as the new one",
        "posts_delta": after2.posts - before.posts,
        "jobs_delta": after2.jobs - before.jobs,
        "executor_calls_delta": after2.executor_calls - before.executor_calls,
        "client_id_changed": client_of(&var2) != base_client,
        "material_fingerprint_changed": var2.material_fingerprint != base_var.material_fingerprint,
        "workflow_template_digest_changed": var2.workflow_digest != base_var.workflow_digest,
        "bound_ckpt": bound_ckpt(&var2),
        "lock_pinned_model": lock_model.filename,
        "lock_expected_blake3": lock_model.expected_blake3,
        "lock_expected_size_bytes": lock_model.expected_size_bytes,
        "snapshot_compile_refusal": compile_err.code,
        "snapshot_compile_posts_delta": 0,
        "package_load_refusal": lock_err.code,
        "package_load_refusal_path": lock_err.path,
        "pack_digest_changed": false,
        "pose_digest_changed": false,
        "server_reported_cached_nodes": obs2.server_reported_cached_nodes,
        "cache_claim": obs2.cache_claim,
        "promotion_attempts": 1, "promotion_promoted": c2_promoted,
        "approved_digest_changed_by_promotion": false,
        "model_bytes_touched": 0,
        "model_bytes_note": "fake backend: no install/download/copy of checkpoint bytes in any leg; the lock leg reads only the small JSON package (digests), never weights",
    });
    assert_eq!(c2["posts_delta"], 1);
    assert_eq!(c2["jobs_delta"], 1);
    assert_eq!(c2["executor_calls_delta"], 0);

    // ---------- Cell 3: caption only ----------
    let before = counters(&store);
    let var3 = derive_variation(
        &material0,
        params0,
        &[ParamOverride::Prompt(NEW_PROMPT.to_string())],
        &[],
        None,
    )
    .expect("caption variation");
    assert_eq!(var3.workflow_digest, base_var.workflow_digest);
    assert_ne!(var3.material_fingerprint, base_var.material_fingerprint);
    assert_ne!(client_of(&var3), base_client);
    assert_eq!(
        var3.params, base_var.params,
        "caption binds through material, not job input params"
    );
    assert_eq!(bound_prompt(&var3), NEW_PROMPT);
    assert_eq!(bound_prompt(&base_var), BASE_PROMPT);
    let pack3 = export_conditioning_pack(&doc).expect("pack re-export");
    assert_eq!(pack3.pack_digest, pack0.pack_digest);
    let sample3 = condition_sample(&doc, 3).expect("resample");
    assert_eq!(
        sample3.pose_digest, sample0.pose_digest,
        "pose is the rehearsal's, not the caption's"
    );
    let recipe3 = conditioned_recipe_request(
        &pack0,
        &sample3,
        &RecipeMappingOptions {
            prompt: NEW_PROMPT.to_string(),
            negative_prompt: "blurry".to_string(),
            model: BASE_MODEL.to_string(),
            seed: Some(42),
            steps: Some(20),
            cfg: Some(7.0),
            authorized: Vec::new(),
        },
    )
    .expect("captioned recipe request");
    assert_eq!(recipe3.prompt, NEW_PROMPT);
    assert_eq!(
        (recipe3.seed, recipe3.model.as_str()),
        (recipe0.seed, BASE_MODEL)
    );
    let run3 = run_variation(&store, &var3, &server.endpoint);
    assert!(run3.outcome.created && run3.outcome.executed.rendered);
    let posted3 = server
        .state
        .last_graph
        .lock()
        .expect("posted graph")
        .clone();
    assert_eq!(posted3["6"]["inputs"]["text"], json!(NEW_PROMPT));
    let obs3 = run3.observation.expect("cell3 observation");
    let (c3_promoted, c3_code) = try_promote(
        &cand_store,
        &pack3,
        &candidate0.candidate_id,
        &pack3.source_revision,
    );
    assert!(
        c3_promoted,
        "caption is Media-side; the Director candidate seal carries no prompt: {c3_code:?}"
    );
    let after3 = counters(&store);
    let c3 = json!({
        "change": "caption/prompt text only",
        "expected": "prompt/generation invalidated (new job+POST with the new text, new fingerprint/client_id); conditioning pack and pose reused byte-identically; candidate still promotable (its seal binds frame/pose, not the executor prompt — the prompt enters through the recipe/material leg)",
        "posts_delta": after3.posts - before.posts,
        "jobs_delta": after3.jobs - before.jobs,
        "executor_calls_delta": after3.executor_calls - before.executor_calls,
        "client_id_changed": client_of(&var3) != base_client,
        "material_fingerprint_changed": var3.material_fingerprint != base_var.material_fingerprint,
        "workflow_template_digest_changed": var3.workflow_digest != base_var.workflow_digest,
        "params_changed": var3.params != base_var.params,
        "bound_prompt": bound_prompt(&var3),
        "pack_digest_changed": pack3.pack_digest != pack0.pack_digest,
        "pose_digest_changed": sample3.pose_digest != sample0.pose_digest,
        "server_reported_cached_nodes": obs3.server_reported_cached_nodes,
        "cache_claim": obs3.cache_claim,
        "promotion_attempts": 1, "promotion_promoted": c3_promoted,
        "model_bytes_touched": 0,
    });
    assert_eq!(c3["posts_delta"], 1);
    assert_eq!(c3["jobs_delta"], 1);
    assert_eq!(c3["executor_calls_delta"], 0);

    // ---------- Cell 4: camera only ----------
    let before = counters(&store);
    let approved_before = approved_digest(&cand_store)
        .expect("approved digest")
        .expect("approval exists");
    let mut moved = mini();
    moved.cameras[0].camera.eye = [0.0, 2.0, 8.0];
    let pack2 = export_conditioning_pack(&moved).expect("moved pack exports");
    let sample2 = condition_sample(&moved, 3).expect("moved frame conditions");
    assert_eq!(sample2.eye, [0.0, 2.0, 8.0]);
    assert_ne!(sample2.eye, sample0.eye);
    assert_eq!(
        sample2.pose_digest, sample0.pose_digest,
        "geometry/physics pose reused"
    );
    assert_eq!(
        pack2.source_revision, pack0.source_revision,
        "film revision hashes the montage alone"
    );
    assert_ne!(
        pack2.pack_digest, pack0.pack_digest,
        "declared camera now seals the pack (SAI-250 fix)"
    );
    assert_ne!(pack2.shots[0].camera_digest, pack0.shots[0].camera_digest);
    assert_eq!(
        pack2.shots[1].camera_digest, pack0.shots[1].camera_digest,
        "shot B camera untouched"
    );
    assert_eq!(pack2.shots[0].camera_mode, pack0.shots[0].camera_mode);
    assert_eq!(
        pack2
            .shots
            .iter()
            .map(|s| (s.montage_start, s.montage_end, s.world_origin, s.world_end))
            .collect::<Vec<_>>(),
        pack0
            .shots
            .iter()
            .map(|s| (s.montage_start, s.montage_end, s.world_origin, s.world_end))
            .collect::<Vec<_>>(),
        "shot table geometry reused"
    );
    // Media generation identity does not move: the camera is
    // a Director-side conditioning fact, not prompt material.
    assert_eq!(client_of(&base_var), base_client);
    let request2 = conditioned_request(&pack2, &sample2).expect("moved request binds");
    assert_eq!(request2.pack_digest, pack2.pack_digest);
    let candidate2 =
        produce_candidate(&pack2, &request2, &executor).expect("moved candidate (MOCK executor)");
    assert_ne!(candidate2.candidate_id, candidate0.candidate_id);
    assert_ne!(candidate2.artifact_digest, candidate0.artifact_digest);
    assert_eq!(candidate2.pose_digest, candidate0.pose_digest);
    store_candidate(&cand_store, &candidate2).expect("moved candidate stores");
    // Stale direction A: old-camera candidate vs new pack.
    let (c4_old_promoted, c4_old_code) = try_promote(
        &cand_store,
        &pack2,
        &candidate0.candidate_id,
        &pack2.source_revision,
    );
    assert!(!c4_old_promoted);
    assert_eq!(c4_old_code.as_deref(), Some(STALE_REVISION));
    assert_eq!(
        approved_digest(&cand_store)
            .expect("approved digest")
            .expect("approval exists"),
        approved_before,
        "refusal touched nothing"
    );
    // Stale direction B: new candidate vs old pack/revision.
    let (c4_new_vs_old_promoted, c4_new_vs_old_code) = try_promote(
        &cand_store,
        &pack0,
        &candidate2.candidate_id,
        &pack0.source_revision,
    );
    assert!(!c4_new_vs_old_promoted);
    assert_eq!(c4_new_vs_old_code.as_deref(), Some(STALE_REVISION));
    assert_eq!(
        approved_digest(&cand_store)
            .expect("approved digest")
            .expect("approval exists"),
        approved_before
    );
    // Current direction: re-conditioned candidate promotes.
    let (c4_promoted, c4_code) = try_promote(
        &cand_store,
        &pack2,
        &candidate2.candidate_id,
        &pack2.source_revision,
    );
    assert!(
        c4_promoted,
        "re-conditioned candidate promotes: {c4_code:?}"
    );
    let approved_after_c4 = approved_digest(&cand_store)
        .expect("approved")
        .expect("approved");
    assert_ne!(approved_after_c4, approved_before);
    let after4 = counters(&store);
    let c4 = json!({
        "change": "camera eye of shot A only ([0,1,8]->[0,2,8]); mode word unchanged",
        "expected": "candidate under the old camera stale against the new pack (stale_revision, approval byte-identical); geometry reused (source_revision, shot table and pose_digest identical); Media generation untouched (0 POSTs: camera is not prompt material); re-conditioned candidate promotes",
        "pre_fix_probe": "before the SAI-250 fix this cell observed pack_digest_changed=false and promotion of the old candidate against the new pack Ok (stale promotable) — see evidence/sai250-selective-invalidation.json finding F1",
        "posts_delta": after4.posts - before.posts,
        "jobs_delta": after4.jobs - before.jobs,
        "executor_calls_delta": after4.executor_calls - before.executor_calls,
        "source_revision_changed": pack2.source_revision != pack0.source_revision,
        "pack_digest_changed": pack2.pack_digest != pack0.pack_digest,
        "shot_a_camera_digest_changed": pack2.shots[0].camera_digest != pack0.shots[0].camera_digest,
        "shot_b_camera_digest_changed": pack2.shots[1].camera_digest != pack0.shots[1].camera_digest,
        "camera_mode_changed": pack2.shots[0].camera_mode != pack0.shots[0].camera_mode,
        "pose_digest_changed": sample2.pose_digest != sample0.pose_digest,
        "eye_before": sample0.eye, "eye_after": sample2.eye,
        "candidate_id_changed": candidate2.candidate_id != candidate0.candidate_id,
        "artifact_digest_changed": candidate2.artifact_digest != candidate0.artifact_digest,
        "old_candidate_vs_new_pack": {"promoted": c4_old_promoted, "code": c4_old_code},
        "new_candidate_vs_old_pack": {"promoted": c4_new_vs_old_promoted, "code": c4_new_vs_old_code},
        "reconditioned_vs_current_pack": {"promoted": c4_promoted, "code": c4_code},
        "approved_digest_changed_after_refusals": false,
        "approved_digest_changed_after_repromotion": approved_after_c4 != approved_before,
        "model_bytes_touched": 0,
    });
    assert_eq!(c4["posts_delta"], 0);
    assert_eq!(c4["jobs_delta"], 0);
    assert_eq!(c4["executor_calls_delta"], 1);

    // ---------- Cell 5: no changes ----------
    let before = counters(&store);
    let approved_before = approved_digest(&cand_store)
        .expect("approved digest")
        .expect("approval exists");
    let candidate_file = cand_store
        .join("candidates")
        .join(format!("{}.json", candidate2.candidate_id));
    let candidate_bytes_before = std::fs::read(&candidate_file).expect("candidate record reads");
    let pack5 = export_conditioning_pack(&moved).expect("pack re-export");
    assert_eq!(pack5, pack2);
    let sample5 = condition_sample(&moved, 3).expect("resample");
    assert_eq!(sample5, sample2);
    let request5 = conditioned_request(&pack5, &sample5).expect("request rebinds");
    assert_eq!(request5, request2);
    // Media leg: identical variation replays the job store —
    // no new job, no POST, no observation (SAI-236 replay).
    let replay = run_variation(&store, &base_var, &server.endpoint);
    assert!(!replay.outcome.created, "identical intention replays");
    assert!(!replay.outcome.executed.rendered);
    assert!(replay.observation.is_none());
    // Director leg: the fake executor is a pure function, so
    // re-deriving costs one executor call by construction
    // (Saiakera owns no candidate cache); the sealed record,
    // its store file and the approval are byte-identical.
    let candidate5 = produce_candidate(&pack5, &request5, &executor).expect("re-derived candidate");
    assert_eq!(candidate5, candidate2);
    assert_eq!(
        store_candidate(&cand_store, &candidate5).expect("re-store replays"),
        candidate2.candidate_id
    );
    assert_eq!(
        std::fs::read(&candidate_file).expect("candidate record rereads"),
        candidate_bytes_before
    );
    let (c5_promoted, c5_code) = try_promote(
        &cand_store,
        &pack5,
        &candidate2.candidate_id,
        &pack5.source_revision,
    );
    assert!(c5_promoted, "identical promotion: {c5_code:?}");
    let approved_after_c5 = approved_digest(&cand_store)
        .expect("approved")
        .expect("approved");
    assert_eq!(
        approved_after_c5, approved_before,
        "re-promoting the approved candidate changes no byte"
    );
    let after5 = counters(&store);
    let c5 = json!({
        "change": "none (second identical run of the current intention)",
        "expected": "total adoption: 0 new POSTs and 0 new jobs on the Media leg; candidate re-derivation is one pure executor call (no Saiakera-owned cache) yielding the identical sealed record; store file and approval byte-identical",
        "posts_delta": after5.posts - before.posts,
        "jobs_delta": after5.jobs - before.jobs,
        "executor_calls_delta": after5.executor_calls - before.executor_calls,
        "media_replay_created": replay.outcome.created,
        "media_replay_rendered": replay.outcome.executed.rendered,
        "pack_digest_changed": pack5.pack_digest != pack2.pack_digest,
        "candidate_record_changed": candidate5 != candidate2,
        "candidate_store_file_changed": std::fs::read(&candidate_file).expect("reread") != candidate_bytes_before,
        "promotion_attempts": 1, "promotion_promoted": c5_promoted,
        "approved_digest_changed_by_promotion": approved_after_c5 != approved_before,
        "model_bytes_touched": 0,
    });
    assert_eq!(c5["posts_delta"], 0);
    assert_eq!(c5["jobs_delta"], 0);
    assert_eq!(c5["executor_calls_delta"], 1);

    // ---------- Totals + matrix print ----------
    let totals = counters(&store);
    assert_eq!(
        (totals.posts, totals.jobs, totals.executor_calls),
        (4, 4, 3)
    );
    assert_eq!(
        file_blake3(&committed_package().join("model-lock.json")),
        lock_file_hash_before
    );
    let matrix = json!({
        "schema": "saiakera.sai250-matrix.v1",
        "backend_labels": {
            "fake_comfyui_server_version": evidence0.server_version,
            "candidate_backend": candidate0.backend,
            "mode": "MOCK fake backend on loopback; no real ComfyUI/GPU/model ran; no pixel-determinism claim",
        },
        "base": {
            "pack_digest": pack0.pack_digest,
            "source_revision": pack0.source_revision,
            "pose_digest": sample0.pose_digest,
            "shot_a_camera_digest": pack0.shots[0].camera_digest,
            "candidate_id": candidate0.candidate_id,
            "candidate_digest": candidate0.candidate_digest,
            "artifact_digest": candidate0.artifact_digest,
            "variation_id": base_var.variation_id,
            "material_fingerprint": base_var.material_fingerprint,
            "workflow_digest": base_var.workflow_digest,
            "client_id": base_client,
            "model": BASE_MODEL,
            "prompt": BASE_PROMPT,
            "seed": params0.seed,
            "approved_digest_after_base": approved_after_base,
            "counters_after_base": {"posts": after_base.posts, "jobs": after_base.jobs, "executor_calls": after_base.executor_calls},
        },
        "lock": {
            "profile_digest": profile_digest_before,
            "model_lock_file_blake3_before": lock_file_hash_before,
            "model_lock_file_blake3_after": file_blake3(&committed_package().join("model-lock.json")),
            "pinned_model": lock_model.filename,
            "pinned_blake3": lock_model.expected_blake3,
            "pinned_size_bytes": lock_model.expected_size_bytes,
        },
        "cells": [c1, c2, c3, c4, c5],
        "final_counters": {"posts": totals.posts, "jobs": totals.jobs, "executor_calls": totals.executor_calls},
        "cell4_digests": {
            "pack_digest_after_camera": pack2.pack_digest,
            "shot_a_camera_digest_after": pack2.shots[0].camera_digest,
            "candidate2_id": candidate2.candidate_id,
            "candidate2_digest": candidate2.candidate_digest,
        },
    });
    eprintln!("SAI250_MATRIX_JSON={matrix}");
    if let Ok(out) = std::env::var("SAI250_OUT") {
        std::fs::write(&out, format!("{matrix}\n")).expect("matrix out writes");
    }
}
