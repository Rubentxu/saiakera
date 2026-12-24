//! SAI-236 (key M07): immutable parameter variations over one
//! approved base, measured cache/affinity observations, and
//! cold/warm comparison — against a deterministic fake
//! ComfyUI derived from the SAI-225 mock.
//!
//! The fake extends the SAI-225 surface with the events this
//! task must *measure* rather than assume: history status
//! messages may report `execution_cached` nodes, history may
//! deliver only part of a multi-sink graph's outputs, and
//! `/system_stats` may flip its version (a new runtime
//! revision on the same endpoint). Saiakera never owns a
//! cache: every cache claim below is either the server's
//! verbatim report or the honest `unknown`, and unknown /
//! non-idempotent inputs block reuse eligibility even when
//! the server reports cached nodes. The real ComfyUI leg is
//! reported separately (NOT_RUN in the SAI-236 evidence) and
//! never simulated here.

use saiakera::budget::Amount;
use saiakera::jobs::{JobGrant, JobState};
use saiakera::media_comfy::{
    AffinityContext, COMFY_INVALID_WORKFLOW, COMFY_OUTPUT_TARGET_UNSUPPORTED,
    COMFY_VARIATION_INVALID, ComfyCatalogSnapshot, ComfyConfig, ComfyImageMaterial, ImageParams,
    InputClass, ParamOverride, VariationSpec, affinity_of, affinity_relation, builtin_workflow,
    classify_graph_inputs, compare_runs, derive_variation, derive_variations, execute_variation,
    select_output_targets,
};
use saiakera::operation::OperationContext;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const PROJECT: &str = "project-variation";
const DATE: &str = "2026-12-23";
const EXPIRES: &str = "2026-12-31";
const OWNER: &str = "alice";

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
    version: Mutex<String>,
    cache_report: AtomicBool,
    partial: AtomicBool,
}

fn mock_image() -> Vec<u8> {
    let mut bytes = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut counter = 0u32;
    while bytes.len() < 1024 {
        let block = blake3::hash(format!("sai236-mock-image:{counter}").as_bytes());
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

fn sink_ids(graph: &Value) -> Vec<String> {
    let mut ids: Vec<String> = graph
        .as_object()
        .map(|nodes| {
            nodes
                .iter()
                .filter(|(_, node)| {
                    node.get("class_type")
                        .and_then(Value::as_str)
                        .is_some_and(|class| class == "SaveImage" || class == "PreviewImage")
                })
                .map(|(id, _)| id.clone())
                .collect()
        })
        .unwrap_or_default();
    ids.sort();
    ids
}

fn entry_for(id: &str, rec: &PromptRec, state: &MockState) -> Value {
    let mut sinks = sink_ids(&rec.graph);
    if sinks.is_empty() {
        sinks.push("9".to_string());
    }
    if state.partial.load(Ordering::SeqCst) && sinks.len() > 1 {
        // Partial-delivery mode: only the primary (builtin
        // "9") sink is delivered, the rest are missing.
        if sinks.iter().any(|id| id == "9") {
            sinks.retain(|id| id == "9");
        } else {
            sinks.truncate(1);
        }
    }
    let mut outputs = serde_json::Map::new();
    for node_id in &sinks {
        outputs.insert(
            node_id.clone(),
            json!({"images": [{"filename": format!("saiakera_{node_id}.png"), "subfolder": "", "type": "output"}]}),
        );
    }
    let messages = if state.cache_report.load(Ordering::SeqCst) {
        json!([["execution_cached", {"nodes": ["6", "7"]}]])
    } else {
        json!([])
    };
    let mut all = serde_json::Map::new();
    all.insert(
        id.to_string(),
        json!({
            "prompt": [1, id, rec.graph, {"client_id": rec.client_id}, []],
            "outputs": outputs,
            "status": {"status_str": "success", "completed": true, "messages": messages},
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

fn handle(stream: &mut TcpStream, state: &MockState) {
    let Some((method, raw_path, body)) = read_request(stream) else {
        return;
    };
    let path = raw_path.split('?').next().unwrap_or("").to_string();
    match (method.as_str(), path.as_str()) {
        ("GET", "/system_stats") => {
            let version = state.version.lock().expect("mock version").clone();
            respond_json(
                stream,
                200,
                &json!({
                    "system": {"os": "Linux", "comfyui_version": version},
                    "devices": [{"name": "mock GPU", "type": "cuda", "index": 0}],
                }),
            );
        }
        ("GET", "/object_info") => {
            respond_json(
                stream,
                200,
                &json!({
                    "CheckpointLoaderSimple": {"input": {"required": {"ckpt_name": [["mock-model.safetensors"], {"tooltip": "mock"}]}}, "output": ["MODEL", "CLIP", "VAE"]},
                    "SaveImage": {"input": {"required": {"images": ["IMAGE", {}], "filename_prefix": ["STRING", {}]}}, "output": ["IMAGE"], "output_node": true},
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
            let n = state.seq.fetch_add(1, Ordering::SeqCst) + 1;
            let id = format!("prompt-{n}");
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
        ("GET", "/history") => {
            let prompts = state.prompts.lock().expect("mock lock");
            let mut all = json!({});
            for (id, rec) in prompts.iter().filter(|(_, rec)| rec.finished) {
                all[id] = entry_for(id, rec, state)[id].clone();
            }
            respond_json(stream, 200, &all);
        }
        ("GET", path) if path.starts_with("/history/") => {
            let id = &path["/history/".len()..];
            let mut prompts = state.prompts.lock().expect("mock lock");
            let Some(rec) = prompts.get_mut(id) else {
                respond_json(stream, 200, &json!({}));
                return;
            };
            if !rec.finished {
                rec.polls += 1;
                if rec.polls > 2 {
                    rec.finished = true;
                } else {
                    respond_json(stream, 200, &json!({}));
                    return;
                }
            }
            respond_json(stream, 200, &entry_for(id, rec, state));
        }
        ("GET", "/view") => respond(stream, 200, &mock_image()),
        _ => respond_json(stream, 404, &json!({"error": "mock has no such route"})),
    }
}

fn start_server() -> MockServer {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock ComfyUI");
    let port = listener.local_addr().expect("mock addr").port();
    let state = Arc::new(MockState {
        version: Mutex::new("0.3.0-mock".to_string()),
        ..MockState::default()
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
    let dir = std::env::temp_dir().join(format!("sai236-{name}-{}-{n}", std::process::id()));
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

fn base_material() -> ComfyImageMaterial {
    ComfyImageMaterial::builtin(
        "a red cube on a table",
        "blurry",
        "mock-model.safetensors",
        7.0,
    )
}

fn base_params() -> ImageParams {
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

fn run_variation(
    store: &saiakera::jobs::JobStore,
    variation: &saiakera::media_comfy::ComfyVariation,
    endpoint: &str,
    affinity: &AffinityContext,
) -> saiakera::media_comfy::VariationOutcome {
    let ctx = OperationContext::with_default_budget();
    let mut hook = |_: saiakera::jobs::ExecPoint| Ok(());
    execute_variation(
        store,
        &owner(),
        DATE,
        variation,
        frames(10),
        EXPIRES,
        config(endpoint),
        &ctx,
        &mut hook,
        affinity,
        None,
    )
    .expect("variation executes")
}

fn no_affinity() -> AffinityContext {
    AffinityContext::default()
}

/// One material whose workflow is the built-in graph plus
/// the given extra nodes (exact JSON), for classification
/// and selection legs the built-in graph cannot spell.
fn material_with(extra: Value) -> ComfyImageMaterial {
    let mut workflow = builtin_workflow();
    let object = workflow.as_object_mut().expect("workflow object");
    for (id, node) in extra.as_object().expect("extra nodes object") {
        object.insert(id.clone(), node.clone());
    }
    ComfyImageMaterial {
        workflow,
        prompt: "a red cube on a table".to_string(),
        negative_prompt: "blurry".to_string(),
        model: "mock-model.safetensors".to_string(),
        cfg: 7.0,
    }
}

fn bound_graph(material: &ComfyImageMaterial, params: ImageParams) -> Value {
    material.bind(params).expect("base binds")
}

#[test]
fn derivation_is_immutable_deterministic_and_bounded() {
    let base = base_material();
    let base_before = base.clone();
    let params = base_params();

    let seed_var = derive_variation(&base, params, &[ParamOverride::Seed(43)], &[], None)
        .expect("seed variation derives");
    assert_eq!(seed_var.params.seed, 43);
    assert_eq!(base, base_before, "derivation never mutates the base");
    assert_eq!(
        seed_var.material_fingerprint,
        base.fingerprint(),
        "seed binds through job input, not material fingerprint"
    );
    assert_eq!(seed_var.material.workflow_digest(), base.workflow_digest());

    // Deterministic: the same derivation mints the same id.
    let again = derive_variation(&base, params, &[ParamOverride::Seed(43)], &[], None)
        .expect("re-derivation");
    assert_eq!(seed_var.variation_id, again.variation_id);
    let no_override = derive_variation(&base, params, &[], &[], None).expect("identity derives");
    assert_ne!(seed_var.variation_id, no_override.variation_id);

    // Prompt override changes material identity and variation id.
    let prompt_var = derive_variation(
        &base,
        params,
        &[ParamOverride::Prompt("a blue cube".to_string())],
        &[],
        None,
    )
    .expect("prompt variation derives");
    assert_ne!(prompt_var.material_fingerprint, base.fingerprint());
    assert_ne!(prompt_var.variation_id, seed_var.variation_id);
    assert_eq!(prompt_var.params, params);

    // Intention binds the derived key and the shared input.
    let intention = seed_var.intention(PROJECT, OWNER, frames(10), EXPIRES);
    assert_eq!(intention.idempotency_key, seed_var.idempotency_key());
    assert_eq!(intention.backend, base.backend_name());
    assert_eq!(
        intention.input_digest,
        saiakera::jobs::job_input_digest(&seed_var.params.to_job_input())
    );

    // Batch bounds and duplicates.
    let empty = derive_variations(&base, params, &[], None).expect_err("empty batch refused");
    assert_eq!(empty.code, COMFY_VARIATION_INVALID);
    let dup_specs = vec![
        VariationSpec {
            overrides: vec![ParamOverride::Seed(43)],
            targets: vec![],
        },
        VariationSpec {
            overrides: vec![ParamOverride::Seed(43)],
            targets: vec![],
        },
    ];
    let dup = derive_variations(&base, params, &dup_specs, None).expect_err("duplicate refused");
    assert_eq!(dup.code, COMFY_VARIATION_INVALID);
    let oversized: Vec<VariationSpec> = (0..33)
        .map(|seed| VariationSpec {
            overrides: vec![ParamOverride::Seed(seed)],
            targets: vec![],
        })
        .collect();
    let over = derive_variations(&base, params, &oversized, None).expect_err("oversized refused");
    assert_eq!(over.code, COMFY_VARIATION_INVALID);

    // Invalid derivations refuse before anything can submit.
    let twice = derive_variation(
        &base,
        params,
        &[ParamOverride::Seed(1), ParamOverride::Seed(2)],
        &[],
        None,
    )
    .expect_err("field overridden twice refused");
    assert_eq!(twice.code, COMFY_VARIATION_INVALID);
    let zero_steps = derive_variation(&base, params, &[ParamOverride::Steps(0)], &[], None)
        .expect_err("zero steps refused");
    assert_eq!(zero_steps.code, COMFY_VARIATION_INVALID);
    let tiny = derive_variation(&base, params, &[ParamOverride::Width(8)], &[], None)
        .expect_err("width below bound refused");
    assert_eq!(tiny.code, COMFY_VARIATION_INVALID);
    let nan_cfg = derive_variation(&base, params, &[ParamOverride::Cfg(f64::NAN)], &[], None)
        .expect_err("NaN cfg refused by material validation");
    assert_eq!(nan_cfg.code, COMFY_INVALID_WORKFLOW);

    // Supported targets: the built-in sink derives; a
    // non-sink node and an absent node refuse.
    let sink_ok = derive_variation(&base, params, &[], &["9".to_string()], None)
        .expect("builtin sink target derives");
    assert_eq!(sink_ok.requested_targets, vec!["9".to_string()]);
    let non_sink = derive_variation(&base, params, &[], &["3".to_string()], None)
        .expect_err("KSampler is not an output target");
    assert_eq!(
        non_sink.code, COMFY_OUTPUT_TARGET_UNSUPPORTED,
        "{non_sink:?}"
    );
    let absent = derive_variation(&base, params, &[], &["99".to_string()], None)
        .expect_err("absent node refused as target");
    assert_eq!(absent.code, COMFY_OUTPUT_TARGET_UNSUPPORTED, "{absent:?}");
    let dup_targets = derive_variation(
        &base,
        params,
        &[],
        &["9".to_string(), "9".to_string()],
        None,
    )
    .expect_err("duplicate targets refused");
    assert_eq!(dup_targets.code, COMFY_VARIATION_INVALID);
}

#[test]
fn classification_gates_reuse_claims_and_snapshot_selects_targets() {
    let params = base_params();
    let builtin = bound_graph(&base_material(), params);
    let report = classify_graph_inputs(&builtin, None);
    assert!(report.reuse_eligible, "builtin graph is deterministic");
    assert!(report.blockers.is_empty());

    // Unknown class: every input of the node is unknown and
    // blocks eligibility (AC3 negative leg).
    let mystery = material_with(json!({
        "20": {"class_type": "MysteryNode", "inputs": {"seed": 1, "data": ["6", 0]}}
    }));
    let mystery_report = classify_graph_inputs(&bound_graph(&mystery, params), None);
    assert!(!mystery_report.reuse_eligible);
    assert!(
        mystery_report
            .blockers
            .iter()
            .any(|blocker| blocker.starts_with("20/seed:")),
        "{:?}",
        mystery_report.blockers
    );
    assert!(
        mystery_report
            .inputs
            .iter()
            .any(|entry| entry.node_id == "20" && entry.class == InputClass::Unknown)
    );

    // Non-idempotent class without a literal seed, plus
    // propagation through a downstream link.
    let random = material_with(json!({
        "20": {"class_type": "RandomJitter", "inputs": {"amount": 0.5}},
        "21": {"class_type": "CLIPTextEncode", "inputs": {"text": ["20", 0], "clip": ["4", 1]}}
    }));
    let random_report = classify_graph_inputs(&bound_graph(&random, params), None);
    assert!(!random_report.reuse_eligible);
    assert!(
        random_report
            .blockers
            .iter()
            .any(|blocker| blocker.contains("random")),
        "{:?}",
        random_report.blockers
    );
    assert!(
        random_report
            .blockers
            .iter()
            .any(|blocker| blocker.starts_with("21/text:")),
        "non-idempotence propagates through the link: {:?}",
        random_report.blockers
    );

    // Seeded random snapshot-less is still unknown: a literal
    // seed on an unobserved class cannot claim reuse.
    let seeded = material_with(json!({
        "20": {"class_type": "RandomJitter", "inputs": {"seed": 7, "amount": 0.5}}
    }));
    let seeded_report = classify_graph_inputs(&bound_graph(&seeded, params), None);
    assert!(!seeded_report.reuse_eligible);
    assert!(
        seeded_report
            .inputs
            .iter()
            .any(|entry| entry.node_id == "20" && entry.class == InputClass::Unknown),
        "{:?}",
        seeded_report.inputs
    );

    // With an observed catalog spelling the seeded node, the
    // same graph classifies deterministic, and snapshot
    // selection honors observed output nodes.
    let snapshot_doc = json!({
        "CheckpointLoaderSimple": {
            "input": {"required": {"ckpt_name": [["mock-model.safetensors"], {}]}},
            "output": ["MODEL", "CLIP", "VAE"]
        },
        "KSampler": {
            "input": {"required": {
                "seed": ["INT", {}], "steps": ["INT", {}], "cfg": ["FLOAT", {}],
                "sampler_name": [["euler"], {}], "scheduler": [["normal"], {}],
                "denoise": ["FLOAT", {}], "model": ["MODEL", {}],
                "positive": ["CONDITIONING", {}], "negative": ["CONDITIONING", {}],
                "latent_image": ["LATENT", {}]
            }},
            "output": ["LATENT"]
        },
        "RandomJitter": {
            "input": {"required": {"seed": ["INT", {}], "amount": ["FLOAT", {}]}},
            "output": ["FLOAT"]
        },
        "SaveImage": {
            "input": {"required": {"images": ["IMAGE", {}], "filename_prefix": ["STRING", {}]}},
            "output": ["IMAGE"], "output_node": true
        }
    });
    let snapshot = ComfyCatalogSnapshot::from_object_info(&snapshot_doc).expect("snapshot builds");
    let seeded_snapshot_report =
        classify_graph_inputs(&bound_graph(&seeded, params), Some(&snapshot));
    assert!(
        seeded_snapshot_report.reuse_eligible,
        "observed seeded node classifies deterministic: {:?}",
        seeded_snapshot_report.blockers
    );
    let targets = select_output_targets(&bound_graph(&seeded, params), Some(&snapshot));
    let sink = targets
        .iter()
        .find(|target| target.node_id == "9")
        .expect("sink verdict present");
    assert!(sink.supported, "cataloged IMAGE output node is supported");
    let sampler = targets
        .iter()
        .find(|target| target.node_id == "3")
        .expect("sampler verdict present");
    assert!(
        !sampler.supported,
        "cataloged non-output node is not a target"
    );
}

#[test]
fn cold_warm_same_instance_is_measured_without_assuming_a_cache_hit() {
    let server = start_server();
    let dir = tmpdir("cold-warm");
    let store = open(&dir, 1000);
    let base = base_material();
    let params = base_params();

    let cold_var =
        derive_variation(&base, params, &[ParamOverride::Seed(42)], &[], None).expect("cold var");
    let cold = run_variation(&store, &cold_var, &server.endpoint, &no_affinity());
    assert!(cold.outcome.created);
    assert!(cold.outcome.executed.rendered);
    assert_eq!(cold.outcome.executed.view.state, JobState::Complete);
    let cold_obs = cold.observation.expect("rendered run is observed");
    assert_eq!(cold_obs.cache_claim, "unknown");
    assert!(cold_obs.server_reported_cached_nodes.is_empty());
    assert!(cold_obs.reuse_eligible);
    assert_eq!(cold_obs.poll_count, 3);
    assert_eq!(cold_obs.pending_polls, 2);
    assert_eq!(cold_obs.completeness, "full");
    assert_eq!(cold_obs.supported_coverage, "full");
    assert_eq!(cold_obs.partial_execution, "not_applicable");
    assert_eq!(cold_obs.requested_targets, vec!["9".to_string()]);
    assert_eq!(cold_obs.delivered_targets, vec!["9".to_string()]);
    let evidence = cold.outcome.evidence.expect("render evidence");
    assert_eq!(evidence.outputs.len(), 1);
    assert_eq!(evidence.outputs[0].node_id, "9");
    assert_eq!(evidence.poll_count, 3);

    // Warm leg: a different seed on the same instance. The
    // timing is measured; the cache claim stays unknown
    // because the server reported nothing (AC3/AC5).
    let warm_var =
        derive_variation(&base, params, &[ParamOverride::Seed(43)], &[], None).expect("warm var");
    let warm = run_variation(&store, &warm_var, &server.endpoint, &no_affinity());
    let warm_obs = warm.observation.expect("warm observation");
    assert_eq!(warm_obs.cache_claim, "unknown");
    assert_eq!(warm_obs.affinity.key, cold_obs.affinity.key);
    assert_eq!(server.state.posts.load(Ordering::SeqCst), 2);

    let comparison = compare_runs(&cold_obs, &warm_obs);
    assert_eq!(comparison.affinity_relation, "same_instance");
    assert!(comparison.same_affinity);
    assert_eq!(comparison.cold_duration_ms, cold_obs.duration_ms);
    assert_eq!(comparison.warm_duration_ms, warm_obs.duration_ms);
    assert_eq!(
        comparison.duration_delta_ms,
        i64::try_from(warm_obs.duration_ms).expect("fits")
            - i64::try_from(cold_obs.duration_ms).expect("fits")
    );
    assert_eq!(comparison.warm_cache_claim, "unknown");
    assert_eq!(
        comparison.verdict,
        "same_instance_timing_measured_cache_unreported"
    );

    // Replay: same variation replays the job and measures
    // nothing new (no second submission, no observation).
    let replay = run_variation(&store, &warm_var, &server.endpoint, &no_affinity());
    assert!(!replay.outcome.created);
    assert!(!replay.outcome.executed.rendered);
    assert!(replay.observation.is_none());
    assert_eq!(server.state.posts.load(Ordering::SeqCst), 2);
}

#[test]
fn server_reported_cache_is_measured_but_unknown_inputs_still_block_reuse() {
    let server = start_server();
    let dir = tmpdir("cache-report");
    let store = open(&dir, 1000);
    let params = base_params();

    // Cold leg with no cache report, then the server starts
    // reporting cached nodes: the warm claim tracks the
    // server's words exactly.
    let cold_var = derive_variation(
        &base_material(),
        params,
        &[ParamOverride::Seed(44)],
        &[],
        None,
    )
    .expect("cold var");
    let cold = run_variation(&store, &cold_var, &server.endpoint, &no_affinity());
    let cold_obs = cold.observation.expect("cold observation");
    assert_eq!(cold_obs.cache_claim, "unknown");

    server.state.cache_report.store(true, Ordering::SeqCst);
    let warm_var = derive_variation(
        &base_material(),
        params,
        &[ParamOverride::Seed(45)],
        &[],
        None,
    )
    .expect("warm var");
    let warm = run_variation(&store, &warm_var, &server.endpoint, &no_affinity());
    let warm_obs = warm.observation.expect("warm observation");
    assert_eq!(warm_obs.cache_claim, "reported_by_server");
    assert_eq!(
        warm_obs.server_reported_cached_nodes,
        vec!["6".to_string(), "7".to_string()]
    );
    assert!(warm_obs.reuse_eligible, "builtin graph stays eligible");
    let comparison = compare_runs(&cold_obs, &warm_obs);
    assert_eq!(comparison.verdict, "same_instance_server_reported_cache");
    assert_eq!(
        comparison.warm_server_reported_cached_nodes,
        vec!["6".to_string(), "7".to_string()]
    );

    // Negative leg (AC3): the same server reports cached
    // nodes, but this graph contains an unobserved node —
    // eligibility stays blocked and the blocker is named.
    let mystery = material_with(json!({
        "20": {"class_type": "MysteryNode", "inputs": {"seed": 1, "data": ["6", 0]}}
    }));
    let mystery_var = derive_variation(&mystery, params, &[ParamOverride::Seed(46)], &[], None)
        .expect("mystery variation derives (execution is not gated on classification)");
    let mystery_run = run_variation(&store, &mystery_var, &server.endpoint, &no_affinity());
    let mystery_obs = mystery_run.observation.expect("mystery observation");
    assert_eq!(mystery_obs.cache_claim, "reported_by_server");
    assert!(!mystery_obs.reuse_eligible);
    assert!(
        mystery_obs
            .reuse_blockers
            .iter()
            .any(|blocker| blocker.starts_with("20/")),
        "{:?}",
        mystery_obs.reuse_blockers
    );

    // Non-idempotent leg (AC3): entropy node plus a
    // downstream link — neither leg may claim reuse.
    let random = material_with(json!({
        "20": {"class_type": "RandomJitter", "inputs": {"amount": 0.5}},
        "21": {"class_type": "CLIPTextEncode", "inputs": {"text": ["20", 0], "clip": ["4", 1]}}
    }));
    let random_var = derive_variation(&random, params, &[ParamOverride::Seed(47)], &[], None)
        .expect("random variation derives");
    let random_run = run_variation(&store, &random_var, &server.endpoint, &no_affinity());
    let random_obs = random_run.observation.expect("random observation");
    assert!(!random_obs.reuse_eligible);
    assert!(
        random_obs
            .reuse_blockers
            .iter()
            .any(|blocker| blocker.starts_with("20/amount:")),
        "{:?}",
        random_obs.reuse_blockers
    );
    assert!(
        random_obs
            .reuse_blockers
            .iter()
            .any(|blocker| blocker.starts_with("21/text:")),
        "{:?}",
        random_obs.reuse_blockers
    );
}

#[test]
fn affinity_is_measured_per_runtime_revision_and_never_shares_state() {
    // Pure affinity algebra (AC5).
    let base = affinity_of("http://127.0.0.1:8188", "0.3.0", None, None, "wf-a");
    let same = affinity_of("http://127.0.0.1:8188", "0.3.0", None, None, "wf-a");
    assert_eq!(base.key, same.key);
    assert_eq!(affinity_relation(&base, &same), "same_instance");
    let other_endpoint = affinity_of("http://127.0.0.1:9999", "0.3.0", None, None, "wf-a");
    assert_eq!(
        affinity_relation(&base, &other_endpoint),
        "different_instance"
    );
    let other_version = affinity_of("http://127.0.0.1:8188", "0.4.0", None, None, "wf-a");
    assert_eq!(
        affinity_relation(&base, &other_version),
        "different_revision"
    );
    let catalog_a = affinity_of(
        "http://127.0.0.1:8188",
        "0.3.0",
        Some("cat-a"),
        None,
        "wf-a",
    );
    let catalog_b = affinity_of(
        "http://127.0.0.1:8188",
        "0.3.0",
        Some("cat-b"),
        None,
        "wf-a",
    );
    assert_eq!(
        affinity_relation(&catalog_a, &catalog_b),
        "different_revision"
    );
    let one_sided = affinity_of(
        "http://127.0.0.1:8188",
        "0.3.0",
        Some("cat-a"),
        None,
        "wf-a",
    );
    assert_eq!(affinity_relation(&base, &one_sided), "unknown");
    let inst_a = affinity_of(
        "http://127.0.0.1:8188",
        "0.3.0",
        None,
        Some("inst-a"),
        "wf-a",
    );
    let inst_b = affinity_of(
        "http://127.0.0.1:8188",
        "0.3.0",
        None,
        Some("inst-b"),
        "wf-a",
    );
    assert_eq!(affinity_relation(&inst_a, &inst_b), "different_instance");

    // Measured legs: same endpoint after a version flip is a
    // different revision; a second endpoint is a different
    // instance. Each run is an independent job in an
    // independent store — no shared mutable state (AC5).
    let server = start_server();
    let dir_a = tmpdir("affinity-a");
    let store_a = open(&dir_a, 1000);
    let params = base_params();
    let var50 = derive_variation(
        &base_material(),
        params,
        &[ParamOverride::Seed(50)],
        &[],
        None,
    )
    .expect("var50");
    let run_a = run_variation(&store_a, &var50, &server.endpoint, &no_affinity());
    let obs_a = run_a.observation.expect("obs a");
    assert_eq!(obs_a.affinity.server_version, "0.3.0-mock");

    *server.state.version.lock().expect("version lock") = "0.4.0-mock".to_string();
    let var51 = derive_variation(
        &base_material(),
        params,
        &[ParamOverride::Seed(51)],
        &[],
        None,
    )
    .expect("var51");
    let run_b = run_variation(&store_a, &var51, &server.endpoint, &no_affinity());
    let obs_b = run_b.observation.expect("obs b");
    assert_eq!(obs_b.affinity.server_version, "0.4.0-mock");
    assert_eq!(obs_b.affinity.endpoint, obs_a.affinity.endpoint);
    let revision_cmp = compare_runs(&obs_a, &obs_b);
    assert_eq!(revision_cmp.affinity_relation, "different_revision");
    assert!(!revision_cmp.same_affinity);
    assert_eq!(
        revision_cmp.verdict,
        "incompatible_affinity_measured_without_sharing"
    );

    let other_server = start_server();
    let dir_b = tmpdir("affinity-b");
    let store_b = open(&dir_b, 1000);
    let run_c = run_variation(&store_b, &var51, &other_server.endpoint, &no_affinity());
    let obs_c = run_c.observation.expect("obs c");
    let instance_cmp = compare_runs(&obs_a, &obs_c);
    assert_eq!(instance_cmp.affinity_relation, "different_instance");
    assert_eq!(
        store_a.current_state().expect("ledger a").records.len(),
        2,
        "first store holds exactly its two jobs"
    );
    assert_eq!(
        store_b.current_state().expect("ledger b").records.len(),
        1,
        "second store holds exactly its one job; nothing leaked across"
    );
}

#[test]
fn partial_targets_are_reported_unsupported_and_delivery_is_measured() {
    let server = start_server();
    let dir = tmpdir("partial");
    let store = open(&dir, 1000);
    let params = base_params();
    let dual_sink = material_with(json!({
        "10": {"class_type": "SaveImage", "inputs": {"filename_prefix": "alt", "images": ["8", 0]}}
    }));

    // Selection: both sinks supported snapshot-less; the
    // subset request derives but is reported as unsupported
    // partial execution (AC4) — the legacy API runs the
    // whole graph regardless.
    let targets = select_output_targets(&bound_graph(&dual_sink, params), None);
    let supported: Vec<String> = targets
        .iter()
        .filter(|target| target.supported)
        .map(|target| target.node_id.clone())
        .collect();
    assert_eq!(supported, vec!["10".to_string(), "9".to_string()]);

    let subset = derive_variation(
        &dual_sink,
        params,
        &[ParamOverride::Seed(60)],
        &["9".to_string()],
        None,
    )
    .expect("subset request derives");
    server.state.partial.store(true, Ordering::SeqCst);
    let partial_run = run_variation(&store, &subset, &server.endpoint, &no_affinity());
    let partial_obs = partial_run.observation.expect("partial observation");
    assert_eq!(partial_obs.requested_targets, vec!["9".to_string()]);
    assert_eq!(
        partial_obs.supported_targets,
        vec!["10".to_string(), "9".to_string()]
    );
    assert_eq!(partial_obs.delivered_targets, vec!["9".to_string()]);
    assert_eq!(partial_obs.completeness, "full", "vs the effective request");
    assert_eq!(partial_obs.supported_coverage, "partial");
    assert_eq!(partial_obs.partial_execution, "unsupported_by_legacy_api");
    let evidence = partial_run.outcome.evidence.expect("evidence");
    assert_eq!(evidence.outputs.len(), 1);
    assert_eq!(evidence.outputs[0].node_id, "9");

    // Full delivery of the same request: coverage flips to
    // full; the partial-execution report stays, because the
    // server still ran the whole graph to deliver it.
    server.state.partial.store(false, Ordering::SeqCst);
    let subset2 = derive_variation(
        &dual_sink,
        params,
        &[ParamOverride::Seed(61)],
        &["9".to_string()],
        None,
    )
    .expect("subset2 derives");
    let full_run = run_variation(&store, &subset2, &server.endpoint, &no_affinity());
    let full_obs = full_run.observation.expect("full observation");
    assert_eq!(
        full_obs.delivered_targets,
        vec!["10".to_string(), "9".to_string()]
    );
    assert_eq!(full_obs.supported_coverage, "full");
    assert_eq!(full_obs.partial_execution, "unsupported_by_legacy_api");

    // Requesting every supported sink: no partial claim.
    let all = derive_variation(
        &dual_sink,
        params,
        &[ParamOverride::Seed(62)],
        &["9".to_string(), "10".to_string()],
        None,
    )
    .expect("all-sinks request derives");
    let all_run = run_variation(&store, &all, &server.endpoint, &no_affinity());
    let all_obs = all_run.observation.expect("all observation");
    assert_eq!(all_obs.partial_execution, "not_applicable");
    assert_eq!(all_obs.completeness, "full");
    assert_eq!(all_obs.supported_coverage, "full");
    assert_eq!(
        all_run.outcome.evidence.expect("evidence").outputs.len(),
        2,
        "both delivered outputs are measured in evidence"
    );
}
