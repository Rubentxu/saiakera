//! SAI-255: inspect multiple authorized media candidates
//! within one agent session.
//!
//! The candidates are real artifacts already committed in
//! this repo, copied into temp roots — no generation runs
//! anywhere in this suite (CPU only, no ComfyUI server):
//!
//! - candidate A: `evidence/sai225-comfy-real.png`
//!   (job `job-5b6dba5a…`, Blake3 `fe45b57c…95881`) with the
//!   receipt derived from the SAI-225 evidence facts, as
//!   in SAI-247;
//! - candidate B: `evidence/sai232-comfy-real.png`
//!   (job `job-3230c7d7…`, Blake3 `1b8b4c8b…4ea50`) with the
//!   receipt derived from the SAI-232 evidence facts
//!   (`legs.probe_and_generation_real.generation`).
//!
//! Legs: the library multi-candidate seam and the CLI
//! `--summary` mirror attribute each candidate identically;
//! the real Code Mode broker (`BrokerCore`) with a MOCK
//! executor that records calls and is never invoked by
//! provenance inspects both candidates by pinned digest in
//! one session and refuses foreign (unknown, path-like and
//! other-session digests), stale (mismatched expected
//! digest, moved bytes) and unavailable (deleted file)
//! calls with stable codes; discovery names every fixed
//! digest only when candidates are fixed. The live
//! OpenSandbox guest leg stays NOT_RUN here (SAI-256);
//! the MCP stdio leg lives in `src/mcp.rs` unit tests and
//! the evidence harness.
//!
//! Evidence lines print as `SAI255_EVIDENCE {json}`.

#![cfg(feature = "opensandbox")]

use saiakera::codemode::{BrokerCore, CodeModeGrant, MediaBinding, MediaExecutor, MISSING_GRANT};
use saiakera::discovery::{topic_value, DiscoveryGrant};
use saiakera::jobs::JobError;
use saiakera::media_provenance::{
    fixed_artifact_digest, granted_candidate, inspect_granted_artifact, inspect_granted_candidate,
    GrantedProvenanceCandidate,
};
use saiakera::operation::OperationRegistry;
use saiakera::procedural::{OrreryParams, ParameterValues};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

const PNG_A: &[u8] = include_bytes!("../evidence/sai225-comfy-real.png");
const DIGEST_A: &str = "fe45b57c1c24d2ab5a349f74ee6ff3c488c45e00695b3ae7b5ffd3dd96b95881";
const PNG_B: &[u8] = include_bytes!("../evidence/sai232-comfy-real.png");
const DIGEST_B: &str = "1b8b4c8be24adc135c8ef2593af030c3cad8b5fec5fba0754444b547ffd4ea50";
const TOKEN: &str = "test-token-0123456789abcdef";

fn evidence(phase: &str, value: Value) {
    let mut obj = serde_json::Map::new();
    obj.insert("phase".into(), Value::String(phase.into()));
    if let Value::Object(map) = value {
        for (k, v) in map {
            obj.insert(k, v);
        }
    }
    eprintln!("SAI255_EVIDENCE {}", Value::Object(obj));
}

fn tmpdir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "sai255-{name}-{}-{}",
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

fn receipt_a(digest: &str) -> Value {
    json!({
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
        "size_bytes": PNG_A.len(),
        "adopted_existing": false,
    })
}

fn receipt_b(digest: &str) -> Value {
    json!({
        "job_id": "job-3230c7d786395a9e18bd0f7253106b83",
        "backend": "comfy-image-v1+wf-4785120ffdd88b99-mt-fe249735ebef7708",
        "workflow_digest": "4785120ffdd88b99600013e84457b2edf2ed75ef9ae87d988f17411b08e0f548",
        "prompt_id": "f1d89385-5854-4317-88d8-92abdd7e4ab4",
        "client_id": "defceb62d187c6f8f4d9d6b6fefd78edee6a9002480e0677c4b1bddfb437a911",
        "endpoint": "http://127.0.0.1:8199",
        "server_version": "0.49.3",
        "seed": 42,
        "steps": 4,
        "cfg": 7.0,
        "prompt_text": "a red cube on a table, soft studio light",
        "negative_text": "blurry, deformed",
        "model_name": "v1-5-pruned-emaonly.safetensors",
        "duration_ms": 15425,
        "blake3_hex": digest,
        "size_bytes": PNG_B.len(),
        "adopted_existing": false,
    })
}

/// Stages one candidate (artifact copy + receipt) in `dir`.
fn stage(
    dir: &Path,
    name: &str,
    bytes: &[u8],
    receipt: Value,
    want: &str,
) -> (PathBuf, PathBuf, String) {
    let artifact = dir.join(format!("{name}.png"));
    std::fs::write(&artifact, bytes).expect("artifact copy");
    let digest = fixed_artifact_digest(&artifact).expect("fixed digest");
    assert_eq!(digest, want, "committed artifact digest for {name}");
    let receipt_path = dir.join(format!("{name}.receipt.json"));
    std::fs::write(
        &receipt_path,
        serde_json::to_vec(&receipt).expect("receipt json"),
    )
    .expect("receipt copy");
    (artifact, receipt_path, digest)
}

fn stage_both(dir: &Path) -> Vec<GrantedProvenanceCandidate> {
    let (path_a, receipt_a_path, _) = stage(dir, "cand-a", PNG_A, receipt_a(DIGEST_A), DIGEST_A);
    let (path_b, receipt_b_path, _) = stage(dir, "cand-b", PNG_B, receipt_b(DIGEST_B), DIGEST_B);
    vec![
        granted_candidate(&path_a, Some(&receipt_a_path)).expect("candidate A"),
        granted_candidate(&path_b, Some(&receipt_b_path)).expect("candidate B"),
    ]
}

fn library_summary(candidates: &[GrantedProvenanceCandidate], digest: &str) -> Value {
    inspect_granted_candidate(candidates, digest, None)
        .expect("library multi-candidate inspection")
        .bounded_value()
}

#[test]
fn sai255_library_and_cli_inspect_both_candidates() {
    let dir = tmpdir("library");
    let candidates = stage_both(&dir);
    assert_eq!(candidates[0].digest, DIGEST_A);
    assert_eq!(candidates[1].digest, DIGEST_B);

    let summary_a = library_summary(&candidates, DIGEST_A);
    let summary_b = library_summary(&candidates, DIGEST_B);
    assert_eq!(
        summary_a["job_id"]["value"],
        json!("job-5b6dba5a9108c3ec09b62ebf5a350bea")
    );
    assert_eq!(
        summary_b["job_id"]["value"],
        json!("job-3230c7d786395a9e18bd0f7253106b83")
    );
    assert_eq!(summary_a["steps"]["value"], json!(12));
    assert_eq!(summary_b["steps"]["value"], json!(4));
    assert_eq!(summary_a["cinematic_approval"], false);
    assert_eq!(summary_b["cinematic_approval"], false);
    // The multi-candidate seam delegates per candidate: the
    // SAI-247 single-artifact path publishes the same summary.
    let single_b = inspect_granted_artifact(
        Some(DIGEST_B),
        &candidates[1].artifact_path,
        candidates[1].receipt_path.as_deref(),
        DIGEST_B,
        None,
    )
    .expect("single inspection B")
    .bounded_value();
    assert_eq!(summary_b, single_b);

    // CLI mirror over the same staged copies.
    let binary = env!("CARGO_BIN_EXE_saiakera");
    for (candidate, library) in [(&candidates[0], &summary_a), (&candidates[1], &summary_b)] {
        let out = Command::new(binary)
            .arg("provenance")
            .arg(&candidate.artifact_path)
            .arg(format!(
                "--receipt={}",
                candidate
                    .receipt_path
                    .as_deref()
                    .expect("receipt")
                    .display()
            ))
            .arg("--summary")
            .output()
            .expect("run provenance CLI");
        assert!(
            out.status.success(),
            "CLI failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let cli: Value = serde_json::from_slice(&out.stdout).expect("CLI JSON");
        assert_eq!(
            &cli, library,
            "CLI summary matches library for {}",
            candidate.digest
        );
    }

    // Discovery names both digests only in a fixed session.
    let mut grant = DiscoveryGrant::cli();
    grant.provenance_fixed = true;
    grant.provenance_digest = Some(DIGEST_A.to_string());
    grant.provenance_digests = vec![DIGEST_A.to_string(), DIGEST_B.to_string()];
    let topic = topic_value("media provenance artifact digest", &grant);
    let entry = topic["results"]
        .as_array()
        .expect("results")
        .iter()
        .find(|entry| entry["name"] == "media-provenance")
        .expect("provenance entry");
    assert_eq!(entry["available"], true);
    assert_eq!(entry["provenance_digests"], json!([DIGEST_A, DIGEST_B]));

    evidence(
        "library_cli_two_candidates",
        json!({
            "verdict": "PASS",
            "candidate_a": summary_a,
            "candidate_b": summary_b,
        }),
    );
    let _ = std::fs::remove_dir_all(&dir);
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
    BrokerCore::new(
        grant,
        TOKEN.to_string(),
        "op-parent-sai255".to_string(),
        &registry,
    )
    .expect("core")
}

/// Deterministic staging path for the Code Mode leg:
/// the report seal binds the inspected reference string,
/// so cross-surface equivalence evidence stages every
/// surface over this one absolute path (the evidence
/// generator points the CLI/MCP/SDK legs at it too).
fn shared_staged_candidates() -> (PathBuf, Vec<GrantedProvenanceCandidate>) {
    let dir = std::env::temp_dir().join("sai255-codemode-shared");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create shared staging dir");
    let candidates = stage_both(&dir);
    (dir, candidates)
}

#[test]
fn sai255_codemode_inspects_two_candidates_one_session() {
    let (dir, candidates) = shared_staged_candidates();
    let exec_calls = Arc::new(AtomicUsize::new(0));
    let hashes_before: Vec<String> = candidates
        .iter()
        .map(|c| {
            blake3::hash(&std::fs::read(&c.artifact_path).unwrap())
                .to_hex()
                .to_string()
        })
        .collect();
    let binding = MediaBinding::snapshot_less(mock_executor(exec_calls.clone()))
        .with_provenance_artifact(
            &candidates[0].artifact_path,
            candidates[0].receipt_path.as_deref(),
        )
        .with_provenance_candidate(
            &candidates[1].artifact_path,
            candidates[1].receipt_path.as_deref(),
        );
    assert_eq!(binding.provenance_digest.as_deref(), Some(DIGEST_A));
    assert_eq!(binding.provenance_digests(), vec![DIGEST_A, DIGEST_B]);
    assert_eq!(binding.provenance_candidates.len(), 2);

    let core = core_with(orrery_grant().with_media_binding(binding));
    let mut client = Client::new(core.clone());

    let found = client.discover();
    let ops: Vec<&str> = found["result"]["operations"]
        .as_array()
        .expect("operations")
        .iter()
        .filter_map(|op| op["name"].as_str())
        .collect();
    assert!(
        ops.contains(&"media_provenance"),
        "grant advertises it: {ops:?}"
    );
    assert_eq!(
        found["result"]["media"]["provenance_digest"],
        json!(DIGEST_A)
    );
    assert_eq!(
        found["result"]["media"]["provenance_digests"],
        json!([DIGEST_A, DIGEST_B]),
        "{found}"
    );
    assert!(
        found["result"]["typescript"]
            .as_str()
            .is_some_and(|ts| ts.contains("provenance_digests: string[]")),
        "typescript projection names the digest list: {found}"
    );

    // Both candidates inspect in this one session.
    let mut summaries = Vec::new();
    for digest in [DIGEST_A, DIGEST_B] {
        let ok = client.call("media_provenance", json!({"ref": digest}));
        assert_eq!(ok["ok"], true, "{ok}");
        let result = ok["result"].clone();
        assert!(result.get("budget").is_some(), "budget block present");
        let mut summary = result.clone();
        summary.as_object_mut().expect("object").remove("budget");
        assert_eq!(
            summary,
            library_summary(&candidates, digest),
            "Code Mode == library for {digest}"
        );
        assert_eq!(summary["cinematic_approval"], false);
        let wire = result.to_string();
        assert!(
            !wire.contains(&dir.display().to_string()),
            "no host paths: {wire}"
        );
        assert!(!wire.contains("class_type"), "no embedded graph: {wire}");
        assert!(
            serde_json::to_string(&summary).unwrap().len()
                <= saiakera::media_provenance::PROVENANCE_SURFACE_MAX_BYTES,
            "summary within the surface budget"
        );
        summaries.push(summary);
    }

    // Negatives: unknown and other-session digests and a
    // path-like ref are foreign; a mismatched expected
    // digest is stale — all with stable codes, no content.
    let foreign = client.call("media_provenance", json!({"ref": "2".repeat(64)}));
    assert_eq!(foreign["code"], "provenance_foreign_reference", "{foreign}");
    let other_session = client.call("media_provenance", json!({"ref": "3".repeat(64)}));
    assert_eq!(
        other_session["code"], "provenance_foreign_reference",
        "{other_session}"
    );
    let pathlike = client.call("media_provenance", json!({"ref": "cand-b.png"}));
    assert_eq!(
        pathlike["code"], "provenance_foreign_reference",
        "{pathlike}"
    );
    let stale_expected = client.call(
        "media_provenance",
        json!({"ref": DIGEST_B, "expected_digest": DIGEST_A}),
    );
    assert_eq!(
        stale_expected["code"], "provenance_stale_reference",
        "{stale_expected}"
    );

    // Stale: candidate B bytes move after pinning.
    let path_b = candidates[1].artifact_path.clone();
    std::fs::write(&path_b, PNG_A).expect("tamper candidate B");
    let stale_moved = client.call("media_provenance", json!({"ref": DIGEST_B}));
    assert_eq!(
        stale_moved["code"], "provenance_stale_reference",
        "{stale_moved}"
    );
    std::fs::write(&path_b, PNG_B).expect("restore candidate B");

    // Unavailable: candidate B deleted mid-session.
    std::fs::remove_file(&path_b).expect("delete candidate B");
    let unavailable = client.call("media_provenance", json!({"ref": DIGEST_B}));
    assert_eq!(
        unavailable["code"], "provenance_unavailable",
        "{unavailable}"
    );
    std::fs::write(&path_b, PNG_B).expect("restore candidate B file");

    // Nothing executed and nothing mutated end to end.
    assert_eq!(
        exec_calls.load(Ordering::SeqCst),
        0,
        "provenance never executes"
    );
    let hashes_after: Vec<String> = candidates
        .iter()
        .map(|c| {
            blake3::hash(&std::fs::read(&c.artifact_path).unwrap())
                .to_hex()
                .to_string()
        })
        .collect();
    assert_eq!(hashes_before, hashes_after, "candidates unmutated");
    let snapshot = core.snapshot();
    assert_eq!(snapshot.calls_by_fn.get("media_provenance"), Some(&8));
    assert_eq!(snapshot.media_submissions, 0);

    evidence(
        "codemode_two_candidates",
        json!({
            "verdict": "PASS",
            "executor": "MOCK (records calls, never invoked by provenance)",
            "executor_calls": exec_calls.load(Ordering::SeqCst),
            "candidate_a": summaries[0],
            "candidate_b": summaries[1],
            "negatives": {
                "foreign_digest": foreign["code"],
                "other_session_digest": other_session["code"],
                "path_like_ref": pathlike["code"],
                "stale_expected_digest": stale_expected["code"],
                "stale_moved_bytes": stale_moved["code"],
                "deleted_candidate": unavailable["code"],
            },
        }),
    );

    // Without fixed candidates the function is not granted
    // at all: discovery advertises no digest and the call
    // refuses missing_grant.
    let bare_binding = MediaBinding::snapshot_less(mock_executor(exec_calls.clone()));
    let bare_core = core_with(orrery_grant().with_media_binding(bare_binding));
    let mut bare = Client::new(bare_core);
    let found = bare.discover();
    let ops: Vec<&str> = found["result"]["operations"]
        .as_array()
        .expect("operations")
        .iter()
        .filter_map(|op| op["name"].as_str())
        .collect();
    assert!(
        !ops.contains(&"media_provenance"),
        "unfixed binding advertises nothing: {ops:?}"
    );
    assert_eq!(found["result"]["media"]["provenance_digest"], Value::Null);
    assert_eq!(found["result"]["media"]["provenance_digests"], json!([]));
    let denied = bare.call("media_provenance", json!({"ref": DIGEST_A}));
    assert_eq!(denied["code"], MISSING_GRANT, "{denied}");
    assert_eq!(exec_calls.load(Ordering::SeqCst), 0);
    evidence(
        "codemode_without_fixed_candidates",
        json!({"verdict": "PASS", "denied_code": denied["code"]}),
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// Bytes executor for the mid-session candidate leg: a
/// labelled test double that returns pre-existing bytes
/// (the committed SAI-232 PNG) under a store-relative
/// reference, so the bytes land in the candidate store
/// the host fixed — the shape a comfy handle candidate
/// takes (`ProducedArtifact::from_comfy_handle`).
struct BytesExecutor;

impl saiakera::rehearsal_exchange::CandidateExecutor for BytesExecutor {
    fn produce(
        &self,
        request: &saiakera::rehearsal_exchange::ConditionedMediaRequest,
    ) -> saiakera::rehearsal_exchange::ExchangeResult<saiakera::rehearsal_exchange::ProducedArtifact>
    {
        Ok(saiakera::rehearsal_exchange::ProducedArtifact::from_bytes(
            "cand-b.bin",
            PNG_B,
            request.width,
            request.height,
            "sai255-test-bytes",
        ))
    }
}

/// SAI-255 review (Code Mode surface): with the job store
/// and candidate store fixed in the binding, artifacts
/// produced *during* the guest session — a fake-render
/// job executed by the host store owner after `discover`,
/// and a rehearsal candidate stored after `discover` —
/// inspect by their emitted `job:`/`candidate:`
/// references in the same session, beside the fixed
/// candidates. The MOCK media executor is never invoked
/// by provenance (0 calls throughout).
#[test]
fn sai255_codemode_mid_session_produced_job_and_candidate() {
    use saiakera::budget::Amount;
    use saiakera::jobs::{
        CinematicInput, FakeRenderer, JobGrant, JobInput, JobIntention, JobStore, default_cap,
    };
    use saiakera::media_provenance::inspect_job_reference;
    use saiakera::operation::OperationContext;
    use saiakera::rehearsal_exchange as exchange;

    let dir = tmpdir("mid");
    let fixed = stage_both(&dir);
    let jobs_dir = tmpdir("midjobs");
    let store = JobStore::open(&jobs_dir, "project-sai255", default_cap()).expect("job store");
    let grant = JobGrant::owner("host-a");
    let today = "2026-12-24";
    let cand_store = tmpdir("midcand");
    let exec_calls = Arc::new(AtomicUsize::new(0));
    let binding = MediaBinding::snapshot_less(mock_executor(exec_calls.clone()))
        .with_provenance_artifact(&fixed[0].artifact_path, fixed[0].receipt_path.as_deref())
        .with_provenance_candidate(&fixed[1].artifact_path, fixed[1].receipt_path.as_deref())
        .with_provenance_job_store(store.clone(), grant.clone(), today)
        .with_provenance_candidate_store(&cand_store);
    let core = core_with(orrery_grant().with_media_binding(binding));
    let mut client = Client::new(core.clone());

    let found = client.discover();
    assert_eq!(
        found["result"]["media"]["provenance_job_store"], true,
        "{found}"
    );
    assert_eq!(
        found["result"]["media"]["provenance_candidate_store"], true,
        "{found}"
    );
    assert_eq!(
        found["result"]["media"]["provenance_digests"],
        json!([DIGEST_A, DIGEST_B])
    );

    // The host produces a job DURING the guest session.
    let produce_job = |frame: u32, key: &str| {
        let input = JobInput::Cinematic(CinematicInput {
            frame,
            count: 960,
            fps: 24,
            end_cm: 550,
        });
        let intention = JobIntention {
            project_id: "project-sai255".to_string(),
            owner: "host-a".to_string(),
            idempotency_key: key.to_string(),
            base_revision: "revision-sai255".to_string(),
            backend: saiakera::jobs::FAKE_BACKEND.to_string(),
            input,
            input_digest: saiakera::jobs::job_input_digest(&input),
            quota: Amount {
                amount_value: 1,
                unit: "frames".to_string(),
            },
            expires_on: "2999-12-31".to_string(),
        };
        let submitted = store.submit(&intention, &grant, today).expect("submit");
        let mut backend = FakeRenderer;
        let mut hook = |_: saiakera::jobs::ExecPoint| Ok(());
        let ctx = OperationContext::with_default_budget();
        store
            .execute(
                &submitted.view.job_id,
                &grant,
                &mut backend,
                &ctx,
                today,
                &mut hook,
            )
            .expect("execute")
    };
    let done1 = produce_job(72, "sai255-cm-mid-1");
    let job_ref = format!("job:{}:{}", done1.handle.job_id, done1.handle.blake3_hex);
    let ok = client.call("media_provenance", json!({"ref": job_ref}));
    assert_eq!(ok["ok"], true, "{ok}");
    let mut job_summary = ok["result"].clone();
    job_summary
        .as_object_mut()
        .expect("object")
        .remove("budget");
    let library_job = inspect_job_reference(
        &store,
        &grant,
        today,
        &done1.handle.job_id,
        &done1.handle.blake3_hex,
        None,
    )
    .expect("library job inspection")
    .bounded_value();
    assert_eq!(job_summary, library_job, "Code Mode job summary == library");
    assert_eq!(
        job_summary["backend"]["value"],
        json!(saiakera::jobs::FAKE_BACKEND)
    );
    assert_eq!(job_summary["prompt_text"]["status"], "unknown");

    // The host stores a rehearsal candidate DURING the
    // session; its bytes sit in the candidate store.
    let doc = orrery_grant().document;
    let pack = exchange::export_conditioning_pack(&doc).expect("pack");
    let sample = exchange::condition_sample(&doc, 0).expect("sample at frame 0");
    let request = exchange::conditioned_request(&pack, &sample).expect("conditioned request");
    let candidate =
        exchange::produce_candidate(&pack, &request, &BytesExecutor).expect("candidate produced");
    assert_eq!(candidate.artifact_digest, DIGEST_B);
    std::fs::write(cand_store.join("cand-b.bin"), PNG_B).expect("candidate bytes");
    exchange::store_candidate(&cand_store, &candidate).expect("candidate stored");
    let cand_ref = format!("candidate:{}", candidate.candidate_id);
    let ok = client.call("media_provenance", json!({"ref": cand_ref}));
    assert_eq!(ok["ok"], true, "{ok}");
    let mut cand_summary = ok["result"].clone();
    cand_summary
        .as_object_mut()
        .expect("object")
        .remove("budget");
    assert_eq!(cand_summary["artifact_digest"]["value"], json!(DIGEST_B));
    assert_eq!(cand_summary["backend"]["value"], json!("sai255-test-bytes"));
    assert_eq!(
        cand_summary["artifact_digest_matches_inspected"]["value"],
        true
    );

    // Fixed candidates still inspect in the same session.
    let ok = client.call("media_provenance", json!({"ref": DIGEST_A}));
    assert_eq!(ok["ok"], true, "{ok}");

    // Negatives: wrong digest in job ref is stale; unknown
    // job and candidate references are foreign.
    let stale = client.call(
        "media_provenance",
        json!({"ref": format!("job:{}:{}", done1.handle.job_id, DIGEST_A)}),
    );
    assert_eq!(stale["code"], "provenance_stale_reference", "{stale}");
    let foreign_job = client.call(
        "media_provenance",
        json!({"ref": format!("job:job-unknown:{}", done1.handle.blake3_hex)}),
    );
    assert_eq!(
        foreign_job["code"], "provenance_foreign_reference",
        "{foreign_job}"
    );
    let foreign_cand = client.call(
        "media_provenance",
        json!({"ref": format!("candidate:{}", "3".repeat(64))}),
    );
    assert_eq!(
        foreign_cand["code"], "provenance_foreign_reference",
        "{foreign_cand}"
    );

    // A second job produced later in the same session too,
    // then its artifact deleted: unavailable.
    let done2 = produce_job(73, "sai255-cm-mid-2");
    let ok = client.call(
        "media_provenance",
        json!({"ref": format!("job:{}:{}", done2.handle.job_id, done2.handle.blake3_hex)}),
    );
    assert_eq!(ok["ok"], true, "{ok}");
    let artifact2 = jobs_dir.join(format!("artifacts/{}.bin", done2.handle.job_id));
    std::fs::remove_file(&artifact2).expect("delete job2 artifact");
    let unavailable = client.call(
        "media_provenance",
        json!({"ref": format!("job:{}:{}", done2.handle.job_id, done2.handle.blake3_hex)}),
    );
    assert_eq!(
        unavailable["code"], "provenance_unavailable",
        "{unavailable}"
    );

    assert_eq!(
        exec_calls.load(Ordering::SeqCst),
        0,
        "provenance never executes"
    );
    let snapshot = core.snapshot();
    assert_eq!(snapshot.calls_by_fn.get("media_provenance"), Some(&8));
    assert_eq!(snapshot.media_submissions, 0);
    evidence(
        "codemode_mid_session",
        json!({
            "verdict": "PASS",
            "executor": "MOCK (records calls, never invoked by provenance)",
            "executor_calls": exec_calls.load(Ordering::SeqCst),
            "job_summary": job_summary,
            "candidate_summary": cand_summary,
            "negatives": {
                "stale_wrong_digest_in_job_ref": stale["code"],
                "foreign_unknown_job": foreign_job["code"],
                "foreign_unknown_candidate": foreign_cand["code"],
                "unavailable_deleted_job_artifact": unavailable["code"],
            },
        }),
    );
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&jobs_dir);
    let _ = std::fs::remove_dir_all(&cand_store);
}
