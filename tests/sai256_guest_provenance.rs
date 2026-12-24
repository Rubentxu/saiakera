//! SAI-256: certify provenance inspection from a REAL
//! OpenSandbox guest.
//!
//! SAI-247/255 verified the real `BrokerCore` dispatch with
//! a MOCK executor and declared the live guest leg NOT_RUN.
//! This suite closes that leg over the same committed
//! artifact (`evidence/sai225-comfy-real.png`, copied into a
//! temp root beside the SAI-225-derived receipt — no
//! generation, no GPU, no ComfyUI server anywhere):
//!
//! - host leg (always runs): the library granted inspection
//!   (`inspect_granted_artifact`, the fixed-digest route
//!   behind the CLI/MCP/SDK surfaces of SAI-247) publishes
//!   the bounded summary; its canonical-JSON Blake3 digest
//!   is the reference the guest must reproduce.
//! - guest leg (live, gated): a real disposable OpenSandbox
//!   Node session runs guest TypeScript through
//!   `run_code_mode` — the host broker over the single
//!   egress rule, exactly as SAI-158 — calling
//!   `media_provenance` from inside the guest with the
//!   fixed artifact bound in the grant. The guest summary
//!   (minus its budget block) must canonicalize to the
//!   host digest. Negatives run inside the guest too:
//!   foreign digest and path-like ref refuse
//!   `provenance_foreign_reference`, a stale
//!   `expected_digest` refuses `provenance_stale_reference`,
//!   and a second guest whose binding fixes no artifact
//!   finds `media_provenance` unadvertised and refused
//!   `missing_grant`.
//!
//! Gating is explicit, mirroring SAI-157/158: without
//! `SAI256_OPENSANDBOX_ENDPOINT` (or the SAI-157 endpoint
//! env) the guest legs print a `NOT_RUN` evidence line and
//! return after the host assertions — never a silent pass,
//! never a mock dressed as a guest. With an endpoint the
//! test creates real sessions, terminates both with
//! confirmed cleanup, and asserts no session survives.
//! Artifact and receipt hashes must be identical before
//! and after the guest legs; the media executor records
//! calls and provenance must never invoke it.
//!
//! Evidence lines print as `SAI256_EVIDENCE {json}`.

#![cfg(feature = "opensandbox")]

use saiakera::codemode::{
    CodeModeGrant, CodeModeSpec, MISSING_GRANT, MediaBinding, MediaExecutor, cleanup_confirmed,
    run_code_mode,
};
use saiakera::jobs::JobError;
use saiakera::media_provenance::{fixed_artifact_digest, inspect_granted_artifact};
use saiakera::procedural::{OrreryParams, ParameterValues};
use saiakera::sandbox::{
    OpenSandboxConfig, SANDBOX_NOT_RUN, SandboxError, confirm_gone, count_sessions,
};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

/// Live tests share one server: session-count assertions are
/// only meaningful when tests run one at a time.
static LIVE_LOCK: Mutex<()> = Mutex::new(());
fn live_guard() -> MutexGuard<'static, ()> {
    LIVE_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

const ARTIFACT_BYTES: &[u8] = include_bytes!("../evidence/sai225-comfy-real.png");
const ARTIFACT_DIGEST: &str = "fe45b57c1c24d2ab5a349f74ee6ff3c488c45e00695b3ae7b5ffd3dd96b95881";

fn evidence(phase: &str, value: Value) {
    let mut obj = serde_json::Map::new();
    obj.insert("phase".into(), Value::String(phase.into()));
    if let Value::Object(map) = value {
        for (k, v) in map {
            obj.insert(k, v);
        }
    }
    eprintln!("SAI256_EVIDENCE {}", Value::Object(obj));
}

fn tmpdir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "sai256-{name}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

/// Copies the committed SAI-225 artifact beside the
/// generation receipt derived from the SAI-225 evidence
/// facts (the SAI-247 derivation). Returns (artifact,
/// receipt, digest).
fn staged_artifact(dir: &Path) -> (PathBuf, PathBuf, String) {
    let artifact = dir.join("artifact.png");
    std::fs::write(&artifact, ARTIFACT_BYTES).expect("artifact copy");
    let digest = fixed_artifact_digest(&artifact).expect("fixed digest");
    assert_eq!(digest, ARTIFACT_DIGEST, "committed SAI-225 artifact");
    let receipt = dir.join("receipt.json");
    std::fs::write(
        &receipt,
        serde_json::to_vec(&json!({
            "job_id": "job-5b6dba5a9108c3ec09b62ebf5a350bea",
            "backend": "comfy-image-v1",
            "workflow_digest": "4785120ffdd88b99600013e84457b2edf2ed75ef9ae87d988f17411b08e0f548",
            "prompt_id": "972693fe-9377-4798-8fdc-28fc7cad9346",
            "client_id": "c131452f4514516ed4fb79e56c6a497011e1e30b58d000996317b8e7bcd594c7",
            "endpoint": "http://127.0.0.1:8188",
            "server_version": "0.49.3",
            "seed": 42,
            "steps": 12,
            "cfg": 7.0,
            "prompt_text": "a red cube on a table, soft studio light",
            "negative_text": "blurry, deformed",
            "model_name": "v1-5-pruned-emaonly.safetensors",
            "duration_ms": 7392,
            "blake3_hex": digest,
            "size_bytes": ARTIFACT_BYTES.len(),
            "adopted_existing": false,
        }))
        .expect("receipt json"),
    )
    .expect("receipt copy");
    (artifact, receipt, digest)
}

fn library_summary(artifact: &Path, receipt: &Path, digest: &str) -> Value {
    inspect_granted_artifact(Some(digest), artifact, Some(receipt), digest, None)
        .expect("library granted inspection")
        .bounded_value()
}

/// Canonical JSON for cross-surface digest comparison
/// (the SAI-247 evidence method): object keys sorted,
/// compact separators, integral floats folded to ints so
/// the JS round-trip (`7.0` -> `7`) cannot drift the digest.
fn canonical_json(value: &Value) -> String {
    match value {
        Value::Null => "null".to_string(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                i.to_string()
            } else if let Some(u) = n.as_u64() {
                u.to_string()
            } else if let Some(f) = n.as_f64() {
                if f.is_finite() && f.fract() == 0.0 && f.abs() < 9_007_199_254_740_992.0 {
                    (f as i64).to_string()
                } else {
                    serde_json::to_string(&f).unwrap_or_else(|_| "null".to_string())
                }
            } else {
                n.to_string()
            }
        }
        Value::String(s) => serde_json::to_string(s).expect("string json"),
        Value::Array(items) => {
            let parts: Vec<String> = items.iter().map(canonical_json).collect();
            format!("[{}]", parts.join(","))
        }
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            let parts: Vec<String> = keys
                .iter()
                .map(|k| {
                    format!(
                        "{}:{}",
                        serde_json::to_string(*k).unwrap(),
                        canonical_json(&map[*k])
                    )
                })
                .collect();
            format!("{{{}}}", parts.join(","))
        }
    }
}

fn canonical_digest(value: &Value) -> (String, usize) {
    let canonical = canonical_json(value);
    (
        blake3::hash(canonical.as_bytes()).to_hex().to_string(),
        canonical.len(),
    )
}

fn file_blake3(path: &Path) -> String {
    blake3::hash(&std::fs::read(path).expect("read staged file"))
        .to_hex()
        .to_string()
}

fn live_config() -> Result<OpenSandboxConfig, SandboxError> {
    if let Ok(endpoint) = std::env::var("SAI256_OPENSANDBOX_ENDPOINT") {
        let endpoint = endpoint.trim().trim_end_matches('/').to_string();
        if !endpoint.is_empty() {
            let mut cfg = OpenSandboxConfig::new(endpoint);
            cfg.api_key = std::env::var("SAI256_OPENSANDBOX_API_KEY")
                .ok()
                .filter(|v| !v.is_empty())
                .or_else(|| {
                    std::env::var("SAI157_OPENSANDBOX_API_KEY")
                        .ok()
                        .filter(|v| !v.is_empty())
                });
            return Ok(cfg);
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

fn orrery_grant() -> CodeModeGrant {
    let resolved = OrreryParams::resolve(&ParameterValues::new()).unwrap();
    let plan = resolved.expand(7).unwrap();
    CodeModeGrant::new(plan.document, plan.subject, plan.seed)
}

/// The executor of this harness: records every call and
/// always refuses. Provenance dispatch must never invoke
/// it (asserted below); the broker and guest under test
/// are the real ones.
fn mock_executor(calls: Arc<AtomicUsize>) -> MediaExecutor {
    Arc::new(move |_plan, _key, _authorized, _ctx| {
        calls.fetch_add(1, Ordering::SeqCst);
        Err(JobError {
            code: "mock_executor_not_invoked_expected",
            message: "MOCK executor: provenance must never execute plans".to_string(),
            path: None,
        })
    })
}

const GRANTED_SNIPPET: &str = r#"
import { sai, BrokerError } from "./sdk.ts";
const disc = await sai.discover();
const ops: string = disc.operations.map((o) => o.name).join(",");
let summary: unknown = null;
try {
  const view = await sai.mediaProvenance({ ref: "__DIGEST__" });
  const { budget, ...rest } = view;
  summary = rest;
} catch (e) {
  summary = "ERR:" + (e as BrokerError).code;
}
async function code(args: { ref: string; expected_digest?: string; fields?: string[] }): Promise<string> {
  try {
    await sai.mediaProvenance(args);
    return "ACCEPTED";
  } catch (e) {
    return (e as BrokerError).code;
  }
}
const foreign = await code({ ref: "0".repeat(64) });
const pathlike = await code({ ref: "artifact.png" });
const stale = await code({ ref: "__DIGEST__", expected_digest: "1".repeat(64) });
// SAI-264 pilot argument through the canonical declaration:
// a fields subset publishes only schema + requested fields.
let subset: unknown = null;
try {
  const view = await sai.mediaProvenance({ ref: "__DIGEST__", fields: ["artifact_digest", "seed"] });
  const { budget, ...rest } = view;
  subset = rest;
} catch (e) {
  subset = "ERR:" + (e as BrokerError).code;
}
const unknownField = await code({ ref: "__DIGEST__", fields: ["nope"] });
console.log("SAI158_RESULT:" + JSON.stringify({
  ops,
  prov_digest: disc.media?.provenance_digest ?? null,
  prov_digests: disc.media?.provenance_digests ?? [],
  summary,
  foreign,
  pathlike,
  stale,
  subset,
  unknown_field: unknownField,
}));
"#;

const UNGRANTED_SNIPPET: &str = r#"
import { sai, BrokerError } from "./sdk.ts";
const disc = await sai.discover();
const ops: string = disc.operations.map((o) => o.name).join(",");
let callCode = "not_tried";
try {
  await sai.mediaProvenance({ ref: "__DIGEST__" });
  callCode = "ACCEPTED";
} catch (e) {
  callCode = (e as BrokerError).code;
}
console.log("SAI158_RESULT:" + JSON.stringify({
  ops,
  prov_digest: disc.media?.provenance_digest ?? null,
  call_code: callCode,
}));
"#;

/// AC1+AC2+AC3: the host leg always runs; with a live
/// endpoint the guest legs certify the same canonical
/// summary digest from inside a real OpenSandbox guest,
/// the negatives refuse inside the guest, and nothing
/// mutates. Without an endpoint the guest legs record
/// NOT_RUN explicitly (the F07 pre-state, by design).
#[test]
fn sai256_guest_provenance_certification() {
    let _live = live_guard();
    let dir = tmpdir("guest");
    let (artifact, receipt, digest) = staged_artifact(&dir);
    let artifact_hash_before = file_blake3(&artifact);
    let receipt_hash_before = file_blake3(&receipt);

    // Host leg: the fixed-digest granted inspection behind
    // the SAI-247 CLI/MCP/SDK surfaces.
    let host_summary = library_summary(&artifact, &receipt, &digest);
    let (host_digest, host_bytes) = canonical_digest(&host_summary);
    assert_eq!(
        host_summary["schema"],
        "saiakera.media-provenance-summary.v1"
    );
    assert_eq!(host_summary["artifact_digest"]["value"], json!(digest));
    assert_eq!(host_summary["cinematic_approval"], false);
    evidence(
        "host_summary",
        json!({
            "verdict": "PASS",
            "artifact_digest": digest,
            "canonical_blake3": host_digest,
            "canonical_bytes": host_bytes,
            "report_digest": host_summary["report_digest"],
        }),
    );

    let Some(config) = require_live() else {
        // Explicit gate: recorded, never a silent pass.
        let _ = std::fs::remove_dir_all(&dir);
        return;
    };

    let before = count_sessions(&config).expect("list sessions before");
    let exec_calls = Arc::new(AtomicUsize::new(0));

    // Guest leg 1: the fixed artifact is granted; the
    // guest calls media_provenance from inside the session.
    let binding = MediaBinding::snapshot_less(mock_executor(exec_calls.clone()))
        .with_provenance_artifact(&artifact, Some(&receipt));
    assert_eq!(binding.provenance_digest.as_deref(), Some(digest.as_str()));
    let grant = orrery_grant().with_media_binding(binding);
    let spec = CodeModeSpec::new(grant, GRANTED_SNIPPET.replace("__DIGEST__", &digest));
    let outcome = run_code_mode(&config, &spec).expect("granted guest composition");
    assert!(
        cleanup_confirmed(&outcome),
        "granted guest cleanup must confirm"
    );
    assert_eq!(
        outcome.guest_exit_code,
        Some(0),
        "stderr: {}",
        outcome.guest_stderr
    );
    let result = outcome.guest_result.clone().expect("guest result line");
    let guest_summary = result["summary"].clone();
    assert!(
        guest_summary.is_object(),
        "guest summary must be the bounded view, got: {guest_summary}"
    );
    let (guest_digest, guest_bytes) = canonical_digest(&guest_summary);
    assert_eq!(
        guest_digest, host_digest,
        "guest summary canonical digest must equal the host digest"
    );
    assert_eq!(guest_bytes, host_bytes, "canonical bytes must match");
    assert!(
        result["ops"]
            .as_str()
            .unwrap_or_default()
            .split(',')
            .any(|op| op == "media_provenance"),
        "granted guest discovery must advertise media_provenance: {result}"
    );
    assert_eq!(result["prov_digest"], json!(digest));
    assert_eq!(result["prov_digests"], json!([digest]));
    assert_eq!(
        result["foreign"], "provenance_foreign_reference",
        "{result}"
    );
    assert_eq!(
        result["pathlike"], "provenance_foreign_reference",
        "{result}"
    );
    assert_eq!(result["stale"], "provenance_stale_reference", "{result}");
    // SAI-264: the guest subset carries schema + requested
    // fields only (budget stripped by the snippet), and an
    // unknown field name refuses unknown_field in-guest.
    let subset_keys: Vec<&str> = result["subset"]
        .as_object()
        .expect("guest subset object")
        .keys()
        .map(String::as_str)
        .collect();
    let mut subset_sorted = subset_keys.clone();
    subset_sorted.sort_unstable();
    assert_eq!(
        subset_sorted,
        ["artifact_digest", "schema", "seed"],
        "{result}"
    );
    assert_eq!(result["subset"]["artifact_digest"]["value"], json!(digest));
    assert_eq!(result["unknown_field"], "unknown_field", "{result}");
    assert!(
        !outcome.guest_stdout.contains(&dir.display().to_string()),
        "no host paths to guest"
    );
    assert!(
        !outcome.guest_stdout.contains("class_type"),
        "no embedded graph to guest"
    );
    let broker = &outcome.broker;
    assert_eq!(
        broker.calls_by_fn.get("media_provenance"),
        Some(&5),
        "ok+foreign+pathlike+stale+subset (unknown_field refuses pre-charge)"
    );
    assert_eq!(broker.media_submissions, 0, "provenance submits nothing");
    assert_eq!(
        exec_calls.load(Ordering::SeqCst),
        0,
        "provenance never executes plans"
    );
    assert!(outcome.record.session_id.len() > 8);
    assert!(confirm_gone(&config, &outcome.record.session_id).unwrap());
    let after_granted = count_sessions(&config).expect("list sessions after granted guest");
    assert_eq!(
        before, after_granted,
        "no session may survive the granted guest"
    );
    evidence(
        "guest_granted",
        json!({
            "verdict": "PASS",
            "guest": "REAL OpenSandbox guest (run_code_mode, broker-only egress)",
            "session_id": outcome.record.session_id,
            "parent_operation_id": broker.parent_operation_id,
            "generation": broker.generation,
            "canonical_blake3": guest_digest,
            "canonical_bytes": guest_bytes,
            "host_canonical_blake3": host_digest,
            "negatives_in_guest": {
                "foreign_digest": result["foreign"],
                "path_like_ref": result["pathlike"],
                "stale_expected_digest": result["stale"],
                "unknown_fields_selection": result["unknown_field"],
            },
            "calls_by_fn": broker.calls_by_fn,
            "media_submissions": broker.media_submissions,
            "executor_calls": exec_calls.load(Ordering::SeqCst),
            "cleanup": outcome.record.cleanup.name(),
            "sessions_before": before,
            "sessions_after": after_granted,
        }),
    );

    // Guest leg 2: a binding that fixes no artifact grants
    // no media_provenance — unadvertised, refused missing_grant.
    let bare_binding = MediaBinding::snapshot_less(mock_executor(exec_calls.clone()));
    let bare_grant = orrery_grant().with_media_binding(bare_binding);
    let bare_spec = CodeModeSpec::new(bare_grant, UNGRANTED_SNIPPET.replace("__DIGEST__", &digest));
    let bare = run_code_mode(&config, &bare_spec).expect("ungranted guest composition");
    assert!(
        cleanup_confirmed(&bare),
        "ungranted guest cleanup must confirm"
    );
    assert_eq!(
        bare.guest_exit_code,
        Some(0),
        "stderr: {}",
        bare.guest_stderr
    );
    let bare_result = bare.guest_result.clone().expect("bare guest result line");
    assert!(
        !bare_result["ops"]
            .as_str()
            .unwrap_or_default()
            .split(',')
            .any(|op| op == "media_provenance"),
        "unfixed binding must not advertise media_provenance: {bare_result}"
    );
    assert_eq!(bare_result["prov_digest"], Value::Null);
    assert_eq!(bare_result["call_code"], MISSING_GRANT, "{bare_result}");
    assert_eq!(
        exec_calls.load(Ordering::SeqCst),
        0,
        "still nothing executed"
    );
    assert!(confirm_gone(&config, &bare.record.session_id).unwrap());
    let after = count_sessions(&config).expect("list sessions after ungranted guest");
    assert_eq!(before, after, "no session may survive the ungranted guest");
    evidence(
        "guest_ungranted",
        json!({
            "verdict": "PASS",
            "guest": "REAL OpenSandbox guest (run_code_mode, broker-only egress)",
            "session_id": bare.record.session_id,
            "parent_operation_id": bare.broker.parent_operation_id,
            "generation": bare.broker.generation,
            "denied_code": bare_result["call_code"],
            "advertised": false,
            "cleanup": bare.record.cleanup.name(),
            "sessions_before": before,
            "sessions_after": after,
        }),
    );

    // AC2 mutation bound: nothing the guest asked for
    // touched the host artifact or receipt.
    assert_eq!(
        file_blake3(&artifact),
        artifact_hash_before,
        "artifact unmutated"
    );
    assert_eq!(
        file_blake3(&receipt),
        receipt_hash_before,
        "receipt unmutated"
    );
    evidence(
        "mutation",
        json!({
            "verdict": "PASS",
            "artifact_blake3_before": artifact_hash_before,
            "artifact_blake3_after": file_blake3(&artifact),
            "receipt_blake3_before": receipt_hash_before,
            "receipt_blake3_after": file_blake3(&receipt),
            "unchanged": true,
        }),
    );
    let _ = std::fs::remove_dir_all(&dir);
}
