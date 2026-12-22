//! SAI-157 operator-controlled integration tests against a REAL
//! OpenSandbox server. Run with:
//!
//! ```text
//! SAI157_OPENSANDBOX_ENDPOINT=http://127.0.0.1:18099 \
//!   cargo test --features opensandbox --test sai157_opensandbox -- --nocapture
//! ```
//!
//! Without the endpoint these tests assert the precise `NOT_RUN`
//! diagnosis instead of silently passing (AC4). With it, they
//! create real disposable sessions (metadata `sai: sai157`), prove
//! isolation/cancellation/cleanup from outside the guest, and
//! remove every session they create. Evidence lines are printed as
//! `SAI157_EVIDENCE {json}` for the review record.

use saiakera::sandbox::{
    confirm_gone, count_sessions, run_pinned_recipe, NetworkStance, OpenSandboxConfig,
    PinnedRecipe, SandboxError, SandboxSession, CleanupState, DEFAULT_MAX_OUTPUT_BYTES,
    SANDBOX_MISSING_NETWORK_CONTROL, SANDBOX_NOT_RUN, SANDBOX_RECIPE_MUTATED,
    SANDBOX_UNPROTECTED_TRANSPORT,
};
use std::collections::BTreeMap;
use std::io::Read;
use std::net::{TcpListener, ToSocketAddrs};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

/// Live tests share one server: session-count assertions are only
/// meaningful when tests run one at a time.
static LIVE_LOCK: Mutex<()> = Mutex::new(());

fn live_guard() -> MutexGuard<'static, ()> {
    LIVE_LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}
use std::time::{Duration, Instant};

/// python:3.12-slim pinned by the digest observed via
/// `docker inspect` + `docker images --digests` on the operator
/// node (2026-12-22). Tag-only references must never reach a guest.
const PINNED_IMAGE: &str =
    "docker.io/library/python@sha256:c0f2c86bffc717a7b42cb53ff6022ff5f51f25f355ef496fca4b06b316e78fcd";

fn evidence(phase: &str, value: serde_json::Value) {
    let mut obj = serde_json::Map::new();
    obj.insert("phase".into(), serde_json::Value::String(phase.into()));
    if let serde_json::Value::Object(map) = value {
        for (k, v) in map {
            obj.insert(k, v);
        }
    }
    eprintln!("SAI157_EVIDENCE {}", serde_json::Value::Object(obj));
}

fn live_config() -> Result<OpenSandboxConfig, SandboxError> {
    OpenSandboxConfig::from_env()
}

fn base_recipe(argv: Vec<String>) -> PinnedRecipe {
    PinnedRecipe {
        image_by_digest: PINNED_IMAGE.to_string(),
        argv,
        cpu: "500m".into(),
        memory: "512Mi".into(),
        storage: None,
        timeout_secs: 300,
        command_timeout_ms: 60_000,
        uid: 10001,
        gid: 10001,
        network: NetworkStance::DenyAll,
        env: BTreeMap::new(),
        max_output_bytes: DEFAULT_MAX_OUTPUT_BYTES,
    }
}

/// Offline admission gates that must hold with or without a server:
/// remote plain HTTP is refused, missing endpoint is `NOT_RUN`.
#[test]
fn sai157_offline_admission_and_not_run() {
    let remote = OpenSandboxConfig::new("http://10.9.8.7:18099");
    assert_eq!(
        remote.check_transport().unwrap_err().code,
        SANDBOX_UNPROTECTED_TRANSPORT
    );
    match live_config() {
        Err(e) => {
            assert_eq!(e.code, SANDBOX_NOT_RUN);
            evidence(
                "not_run",
                serde_json::json!({"verdict": "NOT_RUN", "code": e.code, "message": e.message}),
            );
        }
        Ok(_) => evidence("not_run", serde_json::json!({"verdict": "CONFIGURED"})),
    }
}

/// AC5: a recipe whose image digest changes after selection is
/// refused and never creates a session.
#[test]
fn sai157_mutated_digest_never_runs() {
    let _live = live_guard();
    let config = match live_config() {
        Ok(c) => c,
        Err(e) => {
            assert_eq!(e.code, SANDBOX_NOT_RUN);
            return;
        }
    };
    let before = count_sessions(&config).expect("list sessions before");
    let mut recipe = base_recipe(vec!["python3".into(), "-c".into(), "print(1)".into()]);
    let selected = recipe.selection_digest();
    recipe.image_by_digest = PINNED_IMAGE.replace("c0f2c86b", "d3483490");
    let err = run_pinned_recipe(&config, &recipe, &selected).unwrap_err();
    assert_eq!(err.code, SANDBOX_RECIPE_MUTATED);
    let after = count_sessions(&config).expect("list sessions after");
    assert_eq!(before, after, "mutated recipe must not create a session");
    evidence(
        "ac5_mutation",
        serde_json::json!({
            "verdict": "PASS", "code": err.code,
            "sessions_before": before, "sessions_after": after,
        }),
    );
}

const IDENTITY_SCRIPT: &str = r#"
import os, socket, pathlib
print("uid=%d gid=%d" % (os.getuid(), os.getgid()))
print("hostname=" + socket.gethostname())
for p in ["/sys/fs/cgroup/memory.max", "/sys/fs/cgroup/cpu.max", "/sys/fs/cgroup/pids.max"]:
    try:
        print(p + "=" + pathlib.Path(p).read_text().strip())
    except Exception as e:
        print(p + "=ERR:" + str(e))
print("docker_sock=" + str(os.path.exists("/var/run/docker.sock") or os.path.exists("/run/docker.sock")))
print("nvidia=" + str(any(n.startswith("nvidia") for n in os.listdir("/dev"))))
leaked = [k for k in os.environ if any(s in k.upper() for s in ("SECRET", "TOKEN", "API_KEY", "PASSWORD"))]
print("secret_env=" + ",".join(leaked))
print("SAI157_IDENTITY_DONE")
"#;

/// AC1+AC4+AC5 happy path: one-shot pinned run, non-root guest,
/// recorded runtime/isolation/cost, confirmed cleanup.
#[test]
fn sai157_real_pinned_run_and_cleanup() {
    let _live = live_guard();
    let config = match live_config() {
        Ok(c) => c,
        Err(e) => {
            assert_eq!(e.code, SANDBOX_NOT_RUN);
            return;
        }
    };
    let before = count_sessions(&config).expect("list sessions before");
    let recipe = base_recipe(vec![
        "python3".into(),
        "-c".into(),
        IDENTITY_SCRIPT.into(),
    ]);
    let digest = recipe.selection_digest();
    let outcome = match run_pinned_recipe(&config, &recipe, &digest) {
        Ok(o) => o,
        Err(e) if e.code == SANDBOX_MISSING_NETWORK_CONTROL => {
            // AC3 on a DNS-only deployment: refused before exec,
            // session already cleaned up (AC4). Verdict is
            // BLOCKED_BY_DEPLOYMENT, never a silent pass.
            let after = count_sessions(&config).expect("list sessions after");
            assert_eq!(before, after);
            evidence(
                "ac1_pinned_run",
                serde_json::json!({
                    "verdict": "BLOCKED_BY_DEPLOYMENT",
                    "code": e.code, "message": e.message,
                    "fix": "set [egress] mode = \"dns+nft\" on the server and restart it",
                    "sessions_before": before, "sessions_after": after,
                }),
            );
            return;
        }
        Err(e) => panic!("pinned run: {e}"),
    };
    let exec = &outcome.execution;
    assert_eq!(exec.exit_code, Some(0), "stderr: {}", exec.stderr);
    assert!(exec.stdout.contains("uid=10001 gid=10001"), "stdout: {}", exec.stdout);
    assert!(exec.stdout.contains("docker_sock=False"), "stdout: {}", exec.stdout);
    assert!(exec.stdout.contains("nvidia=False"), "stdout: {}", exec.stdout);
    assert!(exec.stdout.contains("secret_env=\n") || exec.stdout.contains("secret_env=\r\n") || exec.stdout.lines().any(|l| l == "secret_env="), "stdout: {}", exec.stdout);
    assert!(exec.stdout.contains("/sys/fs/cgroup/memory.max=536870912"), "512Mi cap; stdout: {}", exec.stdout);
    assert!(exec.stdout.contains("/sys/fs/cgroup/cpu.max=50000 100000"), "500m cap; stdout: {}", exec.stdout);
    assert!(exec.stdout.contains("/sys/fs/cgroup/pids.max=4096"), "server pids cap; stdout: {}", exec.stdout);
    let container_id = outcome
        .record
        .isolation
        .backend_identifiers
        .get("containerId")
        .cloned()
        .unwrap_or_default();
    if !container_id.is_empty() {
        assert!(
            exec.stdout.contains(&container_id[..12.min(container_id.len())]),
            "hostname must be the container id; stdout: {}",
            exec.stdout
        );
    }
    assert_eq!(outcome.record.cleanup, CleanupState::Confirmed);
    assert_eq!(outcome.record.isolation.backend_type, "docker");
    assert_eq!(outcome.record.isolation.policy_mode, "deny_all");
    assert!(confirm_gone(&config, &outcome.record.session_id).unwrap());
    let after = count_sessions(&config).expect("list sessions after");
    assert_eq!(before, after, "no session may survive the run");
    evidence(
        "ac1_pinned_run",
        serde_json::json!({
            "verdict": "PASS",
            "session_id": outcome.record.session_id,
            "image_by_digest": PINNED_IMAGE,
            "recipe_digest": digest,
            "server_version": outcome.record.server_version,
            "backend": outcome.record.isolation.backend_type,
            "container_id": container_id,
            "policy_mode": outcome.record.isolation.policy_mode,
            "enforcement_mode": outcome.record.isolation.enforcement_mode,
            "transport": outcome.record.transport.name(),
            "cold_start_ms": outcome.record.cold_start.as_millis(),
            "run_duration_ms": outcome.record.run_duration.as_millis(),
            "exec_time_ms": exec.execution_time_ms,
            "exit_code": exec.exit_code,
            "stdout_digest": sha256_hex(exec.stdout.as_bytes()),
            "cleanup": outcome.record.cleanup.name(),
            "sessions_before": before, "sessions_after": after,
            "guest_stdout": exec.stdout,
        }),
    );
}

fn sha256_hex(data: &[u8]) -> String {
    // Minimal FNV-free hex digest for evidence cross-checks: use
    // the crate's blake3 under a sha256-labelled field would lie;
    // instead record length + blake3 and label it honestly.
    format!("blake3:{}:len={}", blake3::hash(data).to_hex(), data.len())
}

fn network_script(direct_ip: &str, internal_host: &str, internal_port: u16) -> String {
    format!(
        r#"
import socket, urllib.request, time, struct
def probe(name, fn):
    t = time.time()
    try:
        r = fn()
        print("PROBE %s OK %s %.2fs" % (name, r, time.time() - t))
    except Exception as e:
        print("PROBE %s BLOCKED %s: %s %.2fs" % (name, type(e).__name__, e, time.time() - t))
def gateway():
    for line in open("/proc/net/route"):
        f = line.split()
        if len(f) >= 3 and f[1] == "00000000":
            return socket.inet_ntoa(struct.pack("<I", int(f[2], 16)))
    return ""
probe("external_https_dns", lambda: urllib.request.urlopen("https://example.com", timeout=6).status)
probe("direct_ip_tcp", lambda: socket.create_connection(("{direct_ip}", 443), timeout=6) and "connected")
probe("metadata_http", lambda: socket.create_connection(("169.254.169.254", 80), timeout=6) and "connected")
gw = gateway() or "{internal_host}"
print("gateway=" + gw)
probe("internal_host_tcp", lambda: socket.create_connection((gw, {internal_port}), timeout=6) and "connected")
print("SAI157_NET_DONE")
"#
    )
}

/// AC2: external, direct-IP, internal and metadata access are
/// blocked at connection level under the deny-all sidecar, with
/// host-side telemetry (the internal listener must see nothing).
/// Also AC1 cancel: a background non-terminating compute is
/// interrupted and the session still terminates cleanly.
#[test]
fn sai157_network_denial_and_cancel() {
    let _live = live_guard();
    let config = match live_config() {
        Ok(c) => c,
        Err(e) => {
            assert_eq!(e.code, SANDBOX_NOT_RUN);
            return;
        }
    };
    // Approved destinations only: example.com resolved host-side,
    // and a host listener standing in for an internal service.
    let direct_ip = ("example.com", 443u16)
        .to_socket_addrs()
        .expect("host resolves example.com")
        .filter(|a| a.is_ipv4())
        .next()
        .map(|a| a.ip().to_string())
        .expect("example.com IPv4 address");
    let listener = TcpListener::bind("0.0.0.0:0").expect("bind internal listener");
    let internal_port = listener.local_addr().unwrap().port();
    let hits = Arc::new(AtomicUsize::new(0));
    let hits_thread = Arc::clone(&hits);
    let watcher = std::thread::spawn(move || {
        listener.set_nonblocking(true).ok();
        let deadline = Instant::now() + Duration::from_secs(45);
        while Instant::now() < deadline {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    hits_thread.fetch_add(1, Ordering::SeqCst);
                    let mut buf = [0u8; 64];
                    let _ = stream.read(&mut buf);
                }
                Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(100));
                }
                Err(_) => break,
            }
        }
    });

    let before = count_sessions(&config).expect("list sessions before");
    let recipe = base_recipe(vec!["python3".into(), "-c".into(), "print(0)".into()]);
    let digest = recipe.selection_digest();
    let mut session = match SandboxSession::create(&config, &recipe, &digest) {
        Ok(s) => s,
        Err(e) if e.code == SANDBOX_MISSING_NETWORK_CONTROL => {
            let after = count_sessions(&config).expect("list sessions after");
            assert_eq!(before, after);
            evidence(
                "ac2_network_and_cancel",
                serde_json::json!({
                    "verdict": "BLOCKED_BY_DEPLOYMENT",
                    "code": e.code, "message": e.message,
                    "fix": "set [egress] mode = \"dns+nft\" on the server and restart it",
                    "sessions_before": before, "sessions_after": after,
                }),
            );
            return;
        }
        Err(e) => panic!("admitted session: {e}"),
    };
    let record_before = session.record().clone();
    assert_eq!(record_before.isolation.policy_mode, "deny_all");
    assert_eq!(record_before.isolation.backend_type, "docker");

    let exec = session
        .run_argv(&[
            "python3".to_string(),
            "-c".into(),
            network_script(&direct_ip, "172.17.0.1", internal_port),
        ])
        .expect("network probes");
    assert_eq!(exec.exit_code, Some(0), "stderr: {}", exec.stderr);
    for probe in [
        "PROBE external_https_dns BLOCKED",
        "PROBE direct_ip_tcp BLOCKED",
        "PROBE metadata_http BLOCKED",
        "PROBE internal_host_tcp BLOCKED",
    ] {
        assert!(exec.stdout.contains(probe), "missing {probe}; stdout: {}", exec.stdout);
    }
    assert!(!exec.stdout.contains(" OK "), "no probe may succeed; stdout: {}", exec.stdout);

    // Cancel a non-terminating background compute (AC1).
    let cancel_started = Instant::now();
    let execution_id = session
        .run_background(&["sleep".into(), "300".into()])
        .expect("background sleep");
    session.interrupt(&execution_id).expect("interrupt sleep");
    let cancel_elapsed = cancel_started.elapsed();

    let record = session.terminate();
    assert_eq!(record.cleanup, CleanupState::Confirmed);
    assert!(confirm_gone(&config, &record.session_id).unwrap());
    let after = count_sessions(&config).expect("list sessions after");
    assert_eq!(before, after, "no session may survive");
    let _ = watcher.join();
    let internal_hits = hits.load(Ordering::SeqCst);
    assert_eq!(internal_hits, 0, "internal listener must see no connection");
    evidence(
        "ac2_network_and_cancel",
        serde_json::json!({
            "verdict": "PASS",
            "session_id": record.session_id,
            "direct_ip": direct_ip,
            "internal_port": internal_port,
            "internal_listener_hits": internal_hits,
            "enforcement_mode": record.isolation.enforcement_mode,
            "policy_mode": record.isolation.policy_mode,
            "cancel_elapsed_ms": cancel_elapsed.as_millis(),
            "cancelled_execution_id": execution_id,
            "cold_start_ms": record.cold_start.as_millis(),
            "cleanup": record.cleanup.name(),
            "sessions_before": before, "sessions_after": after,
            "guest_stdout": exec.stdout,
        }),
    );
}

/// AC4 expiry: a session left alone is auto-terminated by the
/// server wall-time and the disappearance is confirmed (404).
/// Costs one 60s minimum-timeout wait.
#[test]
fn sai157_expiry_cleanup_confirmed() {
    let _live = live_guard();
    let config = match live_config() {
        Ok(c) => c,
        Err(e) => {
            assert_eq!(e.code, SANDBOX_NOT_RUN);
            return;
        }
    };
    let before = count_sessions(&config).expect("list sessions before");
    let mut recipe = base_recipe(vec!["python3".into(), "-c".into(), "print(1)".into()]);
    recipe.timeout_secs = 60;
    let digest = recipe.selection_digest();
    let session = match SandboxSession::create(&config, &recipe, &digest) {
        Ok(s) => s,
        Err(e) if e.code == SANDBOX_MISSING_NETWORK_CONTROL => {
            let after = count_sessions(&config).expect("list sessions after");
            assert_eq!(before, after);
            evidence(
                "ac4_expiry",
                serde_json::json!({
                    "verdict": "BLOCKED_BY_DEPLOYMENT",
                    "code": e.code, "message": e.message,
                    "sessions_before": before, "sessions_after": after,
                }),
            );
            return;
        }
        Err(e) => panic!("expiry session: {e}"),
    };
    let session_id = session.record().session_id.clone();
    let cold = session.record().cold_start;
    // Deliberately expire: do not terminate; leak the handle's
    // session by forgetting it, then poll for server-side expiry.
    std::mem::forget(session);
    let started = Instant::now();
    let mut gone = false;
    while started.elapsed() < Duration::from_secs(180) {
        if confirm_gone(&config, &session_id).unwrap() {
            gone = true;
            break;
        }
        std::thread::sleep(Duration::from_secs(5));
    }
    assert!(gone, "session {session_id} must expire server-side");
    let after = count_sessions(&config).expect("list sessions after");
    assert_eq!(before, after);
    evidence(
        "ac4_expiry",
        serde_json::json!({
            "verdict": "PASS",
            "session_id": session_id,
            "cold_start_ms": cold.as_millis(),
            "expiry_observed_after_ms": started.elapsed().as_millis(),
            "cleanup": "confirmed_via_expiry_404",
            "sessions_before": before, "sessions_after": after,
        }),
    );
}

/// Storage quota honesty: on nodes whose driver cannot enforce
/// writable-layer quotas the server must reject at create time;
/// the adapter surfaces that instead of claiming a finite storage
/// limit (AC1/AC5 unsupported combination). Either outcome is
/// asserted clean (no session survives).
#[test]
fn sai157_storage_quota_outcome_is_clean() {
    let _live = live_guard();
    let config = match live_config() {
        Ok(c) => c,
        Err(e) => {
            assert_eq!(e.code, SANDBOX_NOT_RUN);
            return;
        }
    };
    let before = count_sessions(&config).expect("list sessions before");
    let mut recipe = base_recipe(vec!["python3".into(), "-c".into(), "print(1)".into()]);
    recipe.storage = Some("1G".into());
    let digest = recipe.selection_digest();
    match SandboxSession::create(&config, &recipe, &digest) {
        Ok(session) => {
            let record = session.terminate();
            assert_eq!(record.cleanup, CleanupState::Confirmed);
            evidence(
                "ac1_storage",
                serde_json::json!({
                    "verdict": "PASS_SUPPORTED_ON_THIS_NODE",
                    "session_id": record.session_id,
                    "cleanup": record.cleanup.name(),
                }),
            );
        }
        Err(e) => {
            assert!(
                e.message.contains("disk") || e.message.contains("storage"),
                "rejection must name the storage quota: {e}"
            );
            evidence(
                "ac1_storage",
                serde_json::json!({
                    "verdict": "REJECTED_BY_NODE",
                    "code": e.code, "message": e.message,
                    "note": "node storage driver cannot enforce writable-layer quotas; adapter surfaces, never claims",
                }),
            );
        }
    }
    let after = count_sessions(&config).expect("list sessions after");
    assert_eq!(before, after, "no session may survive");
}
