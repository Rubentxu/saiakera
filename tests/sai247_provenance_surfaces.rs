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

use saiakera::codemode::{BrokerCore, CodeModeGrant, MediaBinding, MISSING_GRANT};
use saiakera::discovery::{describe_operation, topic_value, DiscoveryGrant};
use saiakera::media_provenance::fixed_artifact_digest;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

#[allow(dead_code)]
mod common;
use common::{Client, mock_executor, orrery_grant};

const ARTIFACT_BYTES: &[u8] = include_bytes!("../evidence/sai225-comfy-real.png");
const ARTIFACT_DIGEST: &str =
    "fe45b57c1c24d2ab5a349f74ee6ff3c488c45e00695b3ae7b5ffd3dd96b95881";
fn evidence(phase: &str, value: Value) {
    common::evidence("SAI247_EVIDENCE", phase, value);
}

/// Copies the committed artifact into `dir` beside the
/// generation receipt derived from the SAI-225 evidence
/// facts, and returns (artifact, receipt, digest).
fn staged_artifact(dir: &Path) -> (PathBuf, PathBuf, String) {
    common::staged_artifact(dir, ARTIFACT_BYTES, ARTIFACT_DIGEST)
}

fn library_summary(artifact: &Path, receipt: &Path, digest: &str) -> Value {
    common::library_summary(artifact, receipt, digest)
}

#[test]
fn sai247_cli_summary_matches_library_and_full_report() {
    let dir = common::tmpdir("sai247", "cli");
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

fn core_with(grant: CodeModeGrant) -> Arc<BrokerCore> {
    common::core_with(grant, "op-parent-sai247")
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
