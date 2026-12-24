//! SAI-268: minimal shared fixtures for the media /
//! provenance suites (sai237, sai243, sai247, sai255,
//! sai256).
//!
//! Only preparation that was duplicated verbatim (or up
//! to the suite's own literal: temp-dir prefix, evidence
//! prefix, mock-image label, broker parent id) lives
//! here. Suite-specific staging, fake-server state and
//! assertions stay in their suites. Each includer
//! declares `#[allow(dead_code)] mod common;` because a
//! given binary uses only the subset its legs need.

use saiakera::budget::Amount;
use saiakera::media_provenance::{fixed_artifact_digest, inspect_granted_artifact};
use serde_json::{Value, json};
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

#[cfg(feature = "opensandbox")]
use saiakera::codemode::{BrokerCore, CodeModeGrant, MediaExecutor};
#[cfg(feature = "opensandbox")]
use saiakera::jobs::JobError;
#[cfg(feature = "opensandbox")]
use saiakera::operation::OperationRegistry;
#[cfg(feature = "opensandbox")]
use saiakera::procedural::{OrreryParams, ParameterValues};
#[cfg(feature = "opensandbox")]
use std::sync::Arc;

/// Unique empty temp dir `{prefix}-{name}-{pid}-{nanos}-{n}`.
/// The counter guarantees uniqueness within a process even
/// when the clock does not advance between calls.
pub fn tmpdir(prefix: &str, name: &str) -> PathBuf {
    static SEQ: AtomicUsize = AtomicUsize::new(0);
    let n = SEQ.fetch_add(1, Ordering::SeqCst);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let dir = std::env::temp_dir().join(format!(
        "{prefix}-{name}-{}-{nanos}-{n}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

pub fn frames(value: u64) -> Amount {
    Amount {
        amount_value: value,
        unit: "frames".to_string(),
    }
}

/// Evidence line printer: `"{prefix} {json}"` with the
/// phase merged into the object, as each suite printed it.
pub fn evidence(prefix: &str, phase: &str, value: Value) {
    let mut obj = serde_json::Map::new();
    obj.insert("phase".into(), Value::String(phase.into()));
    if let Value::Object(map) = value {
        for (k, v) in map {
            obj.insert(k, v);
        }
    }
    eprintln!("{prefix} {}", Value::Object(obj));
}

/// Deterministic fake-ComfyUI HTTP plumbing shared by the
/// loopback fakes: response writer, JSON responder and
/// request reader. The fakes' state and routing stay in
/// their suites.
pub fn respond(stream: &mut TcpStream, status: u16, body: &[u8]) {
    let reason = if status == 200 { "OK" } else { "Error" };
    let head = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(head.as_bytes());
    let _ = stream.write_all(body);
    let _ = stream.flush();
}

pub fn respond_json(stream: &mut TcpStream, status: u16, value: &Value) {
    respond(stream, status, &serde_json::to_vec(value).expect("mock json"));
}

pub fn read_request(stream: &mut TcpStream) -> Option<(String, String, Vec<u8>)> {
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

/// The fake's deterministic 1024-byte PNG payload; the
/// label keeps each suite's bytes distinct exactly as the
/// per-suite literals did (`"{label}-mock-image:{counter}"`).
pub fn mock_image(label: &str) -> Vec<u8> {
    let mut bytes = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut counter = 0u32;
    while bytes.len() < 1024 {
        let block = blake3::hash(format!("{label}-mock-image:{counter}").as_bytes());
        bytes.extend_from_slice(block.as_bytes());
        counter += 1;
    }
    bytes.truncate(1024);
    bytes
}

/// Copies the committed SAI-225 artifact into `dir` beside
/// the generation receipt derived from the SAI-225
/// evidence facts (the SAI-247/SAI-256 derivation), and
/// returns (artifact, receipt, digest).
pub fn staged_artifact(
    dir: &Path,
    artifact_bytes: &[u8],
    expected_digest: &str,
) -> (PathBuf, PathBuf, String) {
    let artifact = dir.join("artifact.png");
    std::fs::write(&artifact, artifact_bytes).expect("artifact copy");
    let digest = fixed_artifact_digest(&artifact).expect("fixed digest");
    assert_eq!(digest, expected_digest, "committed SAI-225 artifact");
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
            "size_bytes": artifact_bytes.len(),
            "adopted_existing": false,
        }))
        .expect("receipt json"),
    )
    .expect("receipt copy");
    (artifact, receipt, digest)
}

pub fn library_summary(artifact: &Path, receipt: &Path, digest: &str) -> Value {
    inspect_granted_artifact(Some(digest), artifact, Some(receipt), digest, None)
        .expect("library granted inspection")
        .bounded_value()
}

/// Shared broker token of the provenance/codemode harness
/// suites (the identical literal each suite carried).
#[cfg(feature = "opensandbox")]
pub const TOKEN: &str = "test-token-0123456789abcdef";

/// Minimal real-broker client of the provenance suites:
/// sequenced envelopes over `BrokerCore::handle` plus the
/// `discover` revision latch. sai237 keeps its own
/// superset (raw-token and prepare legs), so it does not
/// use this type.
#[cfg(feature = "opensandbox")]
pub struct Client {
    core: Arc<BrokerCore>,
    seq: u64,
    revision: String,
}

#[cfg(feature = "opensandbox")]
impl Client {
    pub fn new(core: Arc<BrokerCore>) -> Self {
        Client {
            core,
            seq: 0,
            revision: String::new(),
        }
    }
    pub fn call(&mut self, func: &str, args: Value) -> Value {
        self.seq += 1;
        let envelope = json!({
            "v": 1, "seq": self.seq, "nonce": format!("nonce-{}", self.seq),
            "fn": func, "revision": self.revision.clone(), "args": args,
        });
        let body = serde_json::to_vec(&envelope).unwrap();
        let (_, value) = self.core.handle(Some(TOKEN), &body);
        value
    }
    pub fn discover(&mut self) -> Value {
        let value = self.call("discover", json!({}));
        assert_eq!(value["ok"], true, "discover: {value}");
        self.revision = value["result"]["revision"].as_str().unwrap().to_string();
        value
    }
}

#[cfg(feature = "opensandbox")]
pub fn orrery_grant() -> CodeModeGrant {
    let resolved = OrreryParams::resolve(&ParameterValues::new()).unwrap();
    let plan = resolved.expand(7).unwrap();
    CodeModeGrant::new(plan.document, plan.subject, plan.seed)
}

/// The MOCK executor of the provenance harness: it
/// records every call and always refuses. Provenance
/// dispatch must never invoke it; the broker and grant
/// under test are the real ones.
#[cfg(feature = "opensandbox")]
pub fn mock_executor(calls: Arc<AtomicUsize>) -> MediaExecutor {
    Arc::new(move |_plan, _key, _authorized, _ctx| {
        calls.fetch_add(1, Ordering::SeqCst);
        Err(JobError {
            code: "mock_executor_not_invoked_expected",
            message: "MOCK executor: provenance must never execute plans".to_string(),
            path: None,
        })
    })
}

#[cfg(feature = "opensandbox")]
pub fn core_with(grant: CodeModeGrant, parent: &str) -> Arc<BrokerCore> {
    let registry = OperationRegistry::new();
    BrokerCore::new(grant, TOKEN.to_string(), parent.to_string(), &registry).expect("core")
}
