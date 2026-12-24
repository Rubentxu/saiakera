//! SAI-247: media provenance inspection through the
//! granted agent surfaces over ONE existing artifact.
//!
//! The artifact is the committed SAI-225 evidence PNG
//! (`evidence/sai225-comfy-real.png`, Blake3
//! `fe45b57c…95881`), copied into a temp dir beside a
//! generation receipt derived from the SAI-225 evidence
//! facts — no generation runs in this suite (CPU only, no
//! ComfyUI server). Legs:
//!
//! - CLI: `provenance --summary` over the copy publishes
//!   the identical bounded summary as the library seam
//!   (`inspect_granted_artifact`), and the full report
//!   projects to the same summary.
//! - Discovery: `media-provenance` is callable only when
//!   the grant fixes an artifact; topic binds its digest
//!   within the byte budget.
//! - Code Mode: the real broker core + grant (SAI-237
//!   harness shape) with a MOCK executor that records
//!   calls and is never invoked by provenance —
//!   `media_provenance` is granted only when the binding
//!   fixes the artifact, returns the identical summary
//!   plus only its budget block, and refuses foreign,
//!   stale and ungranted calls with stable codes. The
//!   live OpenSandbox guest leg stays NOT_RUN here (no
//!   endpoint is configured in this environment); the
//!   degraded MCP leg lives in `src/mcp.rs` unit tests.
//!
//! Evidence lines print as `SAI247_EVIDENCE {json}`.

#![cfg(feature = "opensandbox")]

use saiakera::codemode::{
    BrokerCore, CodeModeGrant, MediaBinding, MediaExecutor, MISSING_GRANT,
};
use saiakera::discovery::{describe_operation, topic_value, DiscoveryGrant};
use saiakera::jobs::JobError;
use saiakera::media_provenance::{fixed_artifact_digest, inspect_granted_artifact};
use saiakera::operation::OperationRegistry;
use saiakera::procedural::{OrreryParams, ParameterValues};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

const ARTIFACT_BYTES: &[u8] = include_bytes!("../evidence/sai225-comfy-real.png");
const ARTIFACT_DIGEST: &str =
    "fe45b57c1c24d2ab5a349f74ee6ff3c488c45e00695b3ae7b5ffd3dd96b95881";
const TOKEN: &str = "test-token-0123456789abcdef";

fn evidence(phase: &str, value: Value) {
    let mut obj = serde_json::Map::new();
    obj.insert("phase".into(), Value::String(phase.into()));
    if let Value::Object(map) = value {
        for (k, v) in map {
            obj.insert(k, v);
        }
    }
    eprintln!("SAI247_EVIDENCE {}", Value::Object(obj));
}

fn tmpdir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "sai247-{name}-{}-{}",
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

/// Copies the committed artifact into `dir` beside the
/// generation receipt derived from the SAI-225 evidence
/// facts, and returns (artifact, receipt, digest).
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
    inspect_granted_artifact(
        Some(digest),
        artifact,
        Some(receipt),
        digest,
        None,
    )
    .expect("library granted inspection")
    .bounded_value()
}

#[test]
fn sai247_cli_summary_matches_library_and_full_report() {
    let dir = tmpdir("cli");
    let (artifact, receipt, digest) = staged_artifact(&dir);
    let binary = env!("CARGO_BIN_EXE_saiakera");
    let run = |extra: &[&str]| {
        let out = Command::new(binary)
            .arg("provenance")
            .arg(&artifact)
            .arg(format!("--receipt={}", receipt.display()))
            .args(extra)
            .output()
            .expect("run provenance CLI");
        assert!(out.status.success(), "CLI failed: {}", String::from_utf8_lossy(&out.stderr));
        serde_json::from_slice::<Value>(&out.stdout).expect("CLI JSON")
    };
    let summary = run(&["--summary"]);
    let library = library_summary(&artifact, &receipt, &digest);
    assert_eq!(summary, library, "CLI --summary == library bounded summary");
    // The full report (default) projects to the same summary.
    let full = run(&[]);
    let report: saiakera::media_provenance::ProvenanceReport =
        serde_json::from_value(full).expect("full report parses");
    report.validate().expect("full report seals");
    assert_eq!(report.surface_summary().bounded_value(), library);
    assert_eq!(summary["artifact_digest"]["value"], json!(digest));
    assert_eq!(summary["cinematic_approval"], false);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn sai247_discovery_announces_only_when_fixed() {
    let digest = ARTIFACT_DIGEST.to_string();
    let mut grant = DiscoveryGrant::cli();
    grant.provenance_fixed = false;
    grant.provenance_digest = None;
    let card = describe_operation("media-provenance", &grant).expect("describes");
    assert_eq!(card["callable"], false);
    grant.provenance_fixed = true;
    grant.provenance_digest = Some(digest.clone());
    let topic = topic_value("media provenance artifact digest", &grant);
    let entry = topic["results"]
        .as_array()
        .expect("results")
        .iter()
        .find(|entry| entry["name"] == "media-provenance")
        .expect("entry");
    assert_eq!(entry["available"], true);
    assert_eq!(entry["provenance_digest"], json!(digest));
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
    fn call(&mut self, func: &str, args: Value) -> Value {
        self.seq += 1;
        let envelope = json!({
            "v": 1, "seq": self.seq, "nonce": format!("nonce-{}", self.seq),
            "fn": func, "revision": self.revision.clone(), "args": args,
        });
        let body = serde_json::to_vec(&envelope).unwrap();
        let (_, value) = self.core.handle(Some(TOKEN), &body);
        value
    }
    fn discover(&mut self) -> Value {
        let value = self.call("discover", json!({}));
        assert_eq!(value["ok"], true, "discover: {value}");
        self.revision = value["result"]["revision"].as_str().unwrap().to_string();
        value
    }
}

fn orrery_grant() -> CodeModeGrant {
    let resolved = OrreryParams::resolve(&ParameterValues::new()).unwrap();
    let plan = resolved.expand(7).unwrap();
    CodeModeGrant::new(plan.document, plan.subject, plan.seed)
}

/// The MOCK executor of this harness: it records every
/// call and always refuses. Provenance dispatch must
/// never invoke it (asserted below); the operation and
/// the grant under test are the real broker ones.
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

fn core_with(grant: CodeModeGrant) -> Arc<BrokerCore> {
    let registry = OperationRegistry::new();
    BrokerCore::new(grant, TOKEN.to_string(), "op-parent-sai247".to_string(), &registry)
        .expect("core")
}

/// Deterministic staging path for the Code Mode leg:
/// the report seal binds the inspected reference string,
/// so cross-surface equivalence evidence stages every
/// surface over this one absolute path (the evidence
/// generator points the CLI/MCP/SDK legs at it too).
fn shared_staged_artifact() -> (PathBuf, PathBuf, String) {
    let dir = std::env::temp_dir().join("sai247-codemode-shared");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create shared staging dir");
    staged_artifact(&dir)
}

#[test]
fn sai247_codemode_media_provenance_matches_and_refuses() {
    let (artifact, receipt, digest) = shared_staged_artifact();
    let dir = artifact.parent().expect("staging dir").to_path_buf();
    let exec_calls = Arc::new(AtomicUsize::new(0));
    let receipt_hash_before =
        blake3::hash(&std::fs::read(&receipt).unwrap()).to_hex().to_string();
    let binding = MediaBinding::snapshot_less(mock_executor(exec_calls.clone()))
        .with_provenance_artifact(&artifact, Some(&receipt));
    assert_eq!(binding.provenance_digest.as_deref(), Some(digest.as_str()));
    let core = core_with(orrery_grant().with_media_binding(binding));
    let mut client = Client::new(core.clone());

    let found = client.discover();
    let ops: Vec<&str> = found["result"]["operations"]
        .as_array()
        .expect("operations")
        .iter()
        .filter_map(|op| op["name"].as_str())
        .collect();
    assert!(ops.contains(&"media_provenance"), "grant advertises it: {ops:?}");
    assert_eq!(found["result"]["media"]["provenance_digest"], json!(digest));
    assert!(
        found["result"]["typescript"]
            .as_str()
            .is_some_and(|ts| ts.contains("mediaProvenance(args: MediaProvenanceArgs)")),
        "typescript projection names the function: {found}"
    );

    let ok = client.call("media_provenance", json!({"ref": digest}));
    assert_eq!(ok["ok"], true, "{ok}");
    let result = ok["result"].clone();
    let budget = result.get("budget").cloned().expect("budget block");
    let mut summary = result.clone();
    summary.as_object_mut().expect("object").remove("budget");
    let library = library_summary(&artifact, &receipt, &digest);
    assert_eq!(summary, library, "Code Mode summary == library summary");
    assert_eq!(summary["schema"], "saiakera.media-provenance-summary.v1");
    assert_eq!(summary["cinematic_approval"], false);
    let wire = result.to_string();
    assert!(!wire.contains(&dir.display().to_string()), "no host paths: {wire}");
    assert!(!wire.contains("class_type"), "no embedded graph: {wire}");
    assert!(
        serde_json::to_string(&summary).unwrap().len()
            <= saiakera::media_provenance::PROVENANCE_SURFACE_MAX_BYTES,
        "summary within the surface budget"
    );

    let foreign = client.call("media_provenance", json!({"ref": "0".repeat(64)}));
    assert_eq!(foreign["code"], "provenance_foreign_reference", "{foreign}");
    let pathlike = client.call(
        "media_provenance",
        json!({"ref": "artifact.png"}),
    );
    assert_eq!(pathlike["code"], "provenance_foreign_reference", "{pathlike}");
    let stale = client.call(
        "media_provenance",
        json!({"ref": digest, "expected_digest": "1".repeat(64)}),
    );
    assert_eq!(stale["code"], "provenance_stale_reference", "{stale}");

    // SAI-264 pilot argument through the canonical
    // declaration: a fields subset publishes schema +
    // requested fields (budget block still appended), and
    // an unknown field name refuses unknown_field.
    let subset = client.call(
        "media_provenance",
        json!({"ref": digest, "fields": ["artifact_digest", "seed"]}),
    );
    assert_eq!(subset["ok"], true, "{subset}");
    let subset_result = subset["result"].clone();
    assert!(
        subset_result.get("budget").is_some(),
        "budget kept: {subset}"
    );
    let mut subset_keys: Vec<&str> = subset_result
        .as_object()
        .expect("subset object")
        .keys()
        .map(String::as_str)
        .filter(|key| *key != "budget")
        .collect();
    subset_keys.sort_unstable();
    assert_eq!(subset_keys, ["artifact_digest", "schema", "seed"]);
    assert_eq!(subset_result["artifact_digest"], summary["artifact_digest"]);
    let unknown = client.call(
        "media_provenance",
        json!({"ref": digest, "fields": ["nope"]}),
    );
    assert_eq!(unknown["code"], "unknown_field", "{unknown}");

    // Nothing executed, nothing mutated: the MOCK executor
    // saw zero calls and both files hash as staged.
    assert_eq!(exec_calls.load(Ordering::SeqCst), 0, "provenance never executes");
    assert_eq!(fixed_artifact_digest(&artifact).unwrap(), digest);
    let receipt_now = blake3::hash(&std::fs::read(&receipt).unwrap()).to_hex().to_string();
    assert_eq!(receipt_now, receipt_hash_before, "receipt unmutated");
    let snapshot = core.snapshot();
    // The unknown-field call refuses on shape before the
    // call charge, so it is not counted (ok+foreign+pathlike
    // +stale+subset).
    assert_eq!(snapshot.calls_by_fn.get("media_provenance"), Some(&5));
    assert_eq!(snapshot.media_submissions, 0);

    evidence(
        "codemode_media_provenance",
        json!({
            "verdict": "PASS",
            "executor": "MOCK (records calls, never invoked by provenance)",
            "executor_calls": exec_calls.load(Ordering::SeqCst),
            "summary": summary,
            "budget_keys": budget.as_object().map(|m| m.keys().collect::<Vec<_>>()),
            "negatives": {
                "foreign_digest": foreign["code"],
                "path_like_ref": pathlike["code"],
                "stale_expected_digest": stale["code"],
                "unknown_fields_selection": unknown["code"],
            },
            "fields_subset_keys_excluding_budget": subset_keys,
        }),
    );

    // Without a fixed artifact the function is not
    // granted at all: discovery does not advertise it
    // and the call refuses missing_grant.
    let bare_binding =
        MediaBinding::snapshot_less(mock_executor(exec_calls.clone()));
    let bare_core = core_with(orrery_grant().with_media_binding(bare_binding));
    let mut bare = Client::new(bare_core);
    let found = bare.discover();
    let ops: Vec<&str> = found["result"]["operations"]
        .as_array()
        .expect("operations")
        .iter()
        .filter_map(|op| op["name"].as_str())
        .collect();
    assert!(!ops.contains(&"media_provenance"), "unfixed binding advertises nothing: {ops:?}");
    assert_eq!(found["result"]["media"]["provenance_digest"], Value::Null);
    let denied = bare.call("media_provenance", json!({"ref": digest}));
    assert_eq!(denied["code"], MISSING_GRANT, "{denied}");
    assert_eq!(exec_calls.load(Ordering::SeqCst), 0);
    evidence(
        "codemode_without_fixed_artifact",
        json!({"verdict": "PASS", "denied_code": denied["code"]}),
    );
    let _ = std::fs::remove_dir_all(&dir);
}
