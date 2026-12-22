//! Optional OpenSandbox adapter (SAI-157): run one pinned, immutable
//! recipe in a real disposable OpenSandbox session and return only
//! bounded candidate data.
//!
//! The adapter speaks the server lifecycle REST API (`/v1/...`) and
//! the in-sandbox exec daemon (`POST /command`, port 44772) over a
//! minimal HTTP/1.1 client built on [`std::net::TcpStream`] plus the
//! already-vendored `serde_json`: this feature adds no dependency and
//! the default build compiles none of it. It lives in Rust, beside
//! [`crate::operation`]'s admission/budget vocabulary, because the
//! product's single semantics are Rust (`decision-006` in the home
//! board); the TypeScript SDK keeps its offline native recipes and
//! is untouched by this increment.
//!
//! Fail-closed admission, checked *before* any guest code runs:
//!
//! - the image must be pinned by digest (`name@sha256:<64 hex>`);
//!   tags and tag-plus-digest strings that do not verify are refused;
//! - the recipe is immutable: its canonical digest is computed at
//!   selection time ([`PinnedRecipe::selection_digest`]) and refused
//!   if the recipe changed afterwards
//!   ([`SandboxError::RecipeMutated`]);
//! - the guest user must be non-root (`uid`/`gid` != 0);
//! - the transport must be protected: HTTPS, or plain HTTP only to a
//!   loopback endpoint (this adapter implements neither TLS nor a
//!   proxy hop, so a remote `http://` endpoint is refused rather
//!   than silently downgraded);
//! - the server must answer `/health` and `/version`, and its
//!   diagnostics backend must match the expected runtime;
//! - after creation, the egress policy is read back from the
//!   sidecar and must prove an enforced deny stance
//!   ([`validate_policy_readback`]) before the first command runs.
//!   A configuration flag alone never counts as a network control.
//!
//! Missing live infrastructure is a precise diagnosis, not a panic
//! and not a silent pass: [`OpenSandboxConfig::from_env`] returns
//! [`SandboxError::NotRun`] when no endpoint is configured, and the
//! offline native recipes remain available exactly as before.
//!
//! Cleanup is recorded, never assumed: [`SandboxOutcome::cleanup`]
//! is [`CleanupState::Confirmed`] only after the server answers 404
//! for the session id; a lost confirmation stays
//! [`CleanupState::PendingReconciliation`] on the returned record.

use serde::Serialize;
use serde_json::Value;
use std::collections::BTreeMap;
use std::fmt;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::{Duration, Instant};

/// Stable code: no endpoint configured or unreachable — the live run
/// did not happen (`NOT_RUN`, AC4). Offline recipes are unaffected.
pub const SANDBOX_NOT_RUN: &str = "opensandbox_not_run";
/// Stable code: the server runtime/version/backend does not match
/// what this adapter supports; refused before executing (AC3/AC5).
pub const SANDBOX_INCOMPATIBLE_RUNTIME: &str = "opensandbox_incompatible_runtime";
/// Stable code: no effective network control could be proven
/// (read-back missing or not deny); refused before executing (AC3).
pub const SANDBOX_MISSING_NETWORK_CONTROL: &str = "opensandbox_missing_network_control";
/// Stable code: the recipe changed after its digest was selected;
/// the guest never ran (AC5).
pub const SANDBOX_RECIPE_MUTATED: &str = "opensandbox_recipe_mutated";
/// Stable code: the endpoint transport is not protected (remote
/// plain HTTP, or HTTPS this adapter cannot speak) (AC1).
pub const SANDBOX_UNPROTECTED_TRANSPORT: &str = "opensandbox_unprotected_transport";
/// Stable code: the recipe itself is inadmissible (unpinned image,
/// root user, unbounded limits, oversized sandbox timeout).
pub const SANDBOX_INVALID_RECIPE: &str = "opensandbox_invalid_recipe";
/// Stable code: the server rejected a request (status + body kept).
pub const SANDBOX_SERVER_REJECTED: &str = "opensandbox_server_rejected";
/// Stable code: transport/parse failure against the server or execd.
pub const SANDBOX_TRANSPORT: &str = "opensandbox_transport";

/// Default execd port inside every sandbox (OpenSandbox constant).
pub const EXECD_PORT: u16 = 44772;
/// Default bounded candidate data per stream (stdout/stderr), bytes.
pub const DEFAULT_MAX_OUTPUT_BYTES: usize = 256 * 1024;
/// Server-side minimum sandbox timeout enforced by the API (seconds).
pub const MIN_SANDBOX_TIMEOUT_SECS: u32 = 60;
/// How long cleanup confirmation polls the server before the record
/// is left as pending reconciliation.
pub const CLEANUP_CONFIRM_TIMEOUT: Duration = Duration::from_secs(30);

/// Structured failure of the OpenSandbox adapter. `code` is stable;
/// `message` carries the observed server/transport detail.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SandboxError {
    /// Stable machine-readable code (see the `SANDBOX_*` constants).
    pub code: &'static str,
    /// Human-readable detail, including observed server messages.
    pub message: String,
}

impl SandboxError {
    pub(crate) fn new(code: &'static str, message: impl Into<String>) -> Self {
        SandboxError { code, message: message.into() }
    }
    /// The live run did not happen because no endpoint is configured
    /// or reachable (`NOT_RUN`); offline recipes remain available.
    pub fn not_run(message: impl Into<String>) -> Self {
        SandboxError::new(SANDBOX_NOT_RUN, message)
    }
}

impl fmt::Display for SandboxError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for SandboxError {}

/// Operator configuration for one OpenSandbox server. Build it with
/// [`OpenSandboxConfig::from_env`] (reads `SAI157_OPENSANDBOX_ENDPOINT`
/// and optional `SAI157_OPENSANDBOX_API_KEY`) or explicitly.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenSandboxConfig {
    /// Base URL, e.g. `http://127.0.0.1:18099` (no trailing path).
    pub endpoint: String,
    /// Optional API key, sent as `X-API-Key` when present.
    pub api_key: Option<String>,
    /// Diagnostics backend this deployment must report (AC5);
    /// anything else is an incompatible runtime, refused up front.
    pub expected_backend: String,
    /// Per-request socket timeout for lifecycle calls.
    pub request_timeout: Duration,
}

impl OpenSandboxConfig {
    /// Build from the operator environment. An unset endpoint is the
    /// precise [`SandboxError::NotRun`] diagnosis (AC4): the caller
    /// keeps its offline recipes and reports `NOT_RUN`.
    pub fn from_env() -> Result<Self, SandboxError> {
        let endpoint = std::env::var("SAI157_OPENSANDBOX_ENDPOINT")
            .ok()
            .map(|v| v.trim().trim_end_matches('/').to_string())
            .filter(|v| !v.is_empty())
            .ok_or_else(|| {
                SandboxError::not_run(
                    "SAI157_OPENSANDBOX_ENDPOINT is not configured; \
                     no live OpenSandbox server was contacted",
                )
            })?;
        Ok(OpenSandboxConfig {
            endpoint,
            api_key: std::env::var("SAI157_OPENSANDBOX_API_KEY")
                .ok()
                .filter(|v| !v.is_empty()),
            expected_backend: "docker".to_string(),
            request_timeout: Duration::from_secs(30),
        })
    }

    /// Explicit configuration (tests, embeddings). `endpoint` may be
    /// `host:port`, `http://host:port` or `https://host:port`.
    pub fn new(endpoint: impl Into<String>) -> Self {
        OpenSandboxConfig {
            endpoint: endpoint.into().trim_end_matches('/').to_string(),
            api_key: None,
            expected_backend: "docker".to_string(),
            request_timeout: Duration::from_secs(30),
        }
    }

    /// Protected-transport gate (AC1/AC3): HTTPS anywhere, or plain
    /// HTTP only to a loopback host. This adapter speaks no TLS, so
    /// an `https://` endpoint is refused honestly here instead of
    /// being downgraded; terminate TLS locally or use loopback.
    pub fn check_transport(&self) -> Result<Transport, SandboxError> {
        let (scheme, host) = split_endpoint(&self.endpoint);
        match scheme.as_str() {
            "https" => Err(SandboxError::new(
                SANDBOX_UNPROTECTED_TRANSPORT,
                format!(
                    "endpoint {} uses HTTPS, which this adapter does not terminate; \
                     refusing to downgrade or pretend",
                    self.endpoint
                ),
            )),
            "http" | "" if is_loopback_host(&host) => Ok(Transport::HttpLoopback),
            _ => Err(SandboxError::new(
                SANDBOX_UNPROTECTED_TRANSPORT,
                format!(
                    "endpoint {} is plain HTTP to non-loopback host {host:?}; \
                     a protected transport is required",
                    self.endpoint
                ),
            )),
        }
    }
}

/// Transport actually used for the run, recorded on the outcome.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Transport {
    /// Plain HTTP to a loopback endpoint (recorded, never hidden).
    HttpLoopback,
}

impl Transport {
    /// Stable lowercase name for records/evidence.
    pub fn name(self) -> &'static str {
        match self {
            Transport::HttpLoopback => "http-loopback",
        }
    }
}

/// Split `scheme://host[:port][/...]` (or bare `host:port`) into
/// (lowercased scheme or "", host without port).
fn split_endpoint(endpoint: &str) -> (String, String) {
    let (scheme, rest) = match endpoint.split_once("://") {
        Some((s, r)) => (s.to_ascii_lowercase(), r),
        None => (String::new(), endpoint),
    };
    let authority = rest.split('/').next().unwrap_or(rest);
    let host = if let Some(stripped) = authority.strip_prefix('[') {
        // IPv6 literal: [::1]:18099
        stripped.split(']').next().unwrap_or(stripped).to_string()
    } else if authority.matches(':').count() == 1 {
        // host:port — strip the port only when it is numeric.
        match authority.split_once(':') {
            Some((h, p)) if !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()) => {
                h.to_string()
            }
            _ => authority.to_string(),
        }
    } else {
        authority.to_string()
    };
    (scheme, host)
}

/// Network stance of a recipe: exactly two stances exist, so no
/// recipe can silently inherit an allow-all default. [`DenyAll`]
/// is the SAI-157 stance (sidecar `defaultAction: deny`, no allow
/// rules, read-back must prove the empty set). [`BrokerOnly`] is
/// the SAI-158 Code Mode stance: `defaultAction: deny` plus the
/// single allow rule that reaches the host broker endpoint — one
/// destination IP and one TCP port, proven by
/// [`validate_broker_policy_readback`] before any guest code runs.
/// No other allow rule can be expressed through this type.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub enum NetworkStance {
    /// Egress sidecar with `defaultAction: deny` and no allow rules.
    DenyAll,
    /// Deny by default; allow exactly `target_ip` at `port` (the
    /// host Code Mode broker). The read-back must prove precisely
    /// this one rule and nothing else.
    BrokerOnly {
        /// Destination IP the single allow rule names (the host
        /// broker's guest-reachable address, e.g. the rootless
        /// `host.containers.internal` address `169.254.1.2`).
        target_ip: String,
        /// The single TCP port the rule admits.
        port: u16,
    },
}

impl NetworkStance {
    /// Stable lowercase name for records/evidence.
    pub fn name(&self) -> &'static str {
        match self {
            NetworkStance::DenyAll => "deny_all",
            NetworkStance::BrokerOnly { .. } => "broker_only",
        }
    }
}

/// One pinned, immutable unit of guest work (AC1/AC5). Construct it,
/// take [`PinnedRecipe::selection_digest`], and pass that digest to
/// the run: any later mutation — above all a changed image digest —
/// is detected and the guest never runs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PinnedRecipe {
    /// Image pinned by digest: `name@sha256:<64 lowercase hex>`.
    /// A bare tag (`python:3.12`) is refused.
    pub image_by_digest: String,
    /// Native argv (no shell): `argv[0]` plus literal arguments.
    pub argv: Vec<String>,
    /// Hard CPU cap in millicores, e.g. `"500m"` (server `cpu` key).
    pub cpu: String,
    /// Hard memory cap, e.g. `"512Mi"` (server `memory` key).
    pub memory: String,
    /// Optional writable-layer storage quota (`disk` key). Nodes
    /// whose storage driver cannot enforce quotas reject creation;
    /// that rejection is surfaced, never claimed as enforced.
    pub storage: Option<String>,
    /// Sandbox wall-time in seconds; the server enforces a 60s
    /// minimum and auto-terminates at expiry. Must be finite.
    pub timeout_secs: u32,
    /// Per-command wall-time cap in milliseconds (execd-enforced).
    pub command_timeout_ms: u32,
    /// Non-root guest user id. `0` is refused.
    pub uid: u32,
    /// Non-root guest group id. `0` is refused.
    pub gid: u32,
    /// Egress stance; see [`NetworkStance`].
    pub network: NetworkStance,
    /// Environment injected at sandbox creation (no secrets by
    /// construction of the caller; the adapter adds none).
    pub env: BTreeMap<String, String>,
    /// Bounded candidate data cap per output stream, in bytes.
    pub max_output_bytes: usize,
}

impl PinnedRecipe {
    /// The recipe digest fixed at selection time: BLAKE3 over the
    /// canonical JSON of every field, hex-encoded. Recomputing it
    /// after any mutation yields a different digest (AC5).
    pub fn selection_digest(&self) -> String {
        let canonical = serde_json::to_string(self)
            .expect("recipe serialization cannot fail for plain data");
        blake3::hash(canonical.as_bytes()).to_hex().to_string()
    }

    /// Refuse admission when the recipe no longer matches the
    /// digest fixed at selection (AC5: digest changed after
    /// selection ⇒ never runs).
    pub fn verify_unchanged(&self, expected_digest: &str) -> Result<(), SandboxError> {
        let actual = self.selection_digest();
        if actual != expected_digest {
            return Err(SandboxError::new(
                SANDBOX_RECIPE_MUTATED,
                format!(
                    "recipe digest changed after selection: expected {expected_digest}, \
                     actual {actual}; refusing to run"
                ),
            ));
        }
        Ok(())
    }

    /// Admission checks that need no server: pinned digest image,
    /// non-root user, finite limits, non-empty argv.
    pub fn validate(&self) -> Result<(), SandboxError> {
        validate_image_by_digest(&self.image_by_digest)?;
        if self.argv.is_empty() || self.argv[0].trim().is_empty() {
            return Err(SandboxError::new(
                SANDBOX_INVALID_RECIPE,
                "recipe argv must be non-empty with a non-empty argv[0]",
            ));
        }
        if self.uid == 0 || self.gid == 0 {
            return Err(SandboxError::new(
                SANDBOX_INVALID_RECIPE,
                format!(
                    "guest user must be non-root (uid={}, gid={})",
                    self.uid, self.gid
                ),
            ));
        }
        if self.cpu.trim().is_empty() || self.memory.trim().is_empty() {
            return Err(SandboxError::new(
                SANDBOX_INVALID_RECIPE,
                "cpu and memory limits must be finite and non-empty",
            ));
        }
        if self.timeout_secs < MIN_SANDBOX_TIMEOUT_SECS {
            return Err(SandboxError::new(
                SANDBOX_INVALID_RECIPE,
                format!(
                    "sandbox timeout {}s is below the server minimum of {}s; \
                     refusing an unbounded or sub-minimum wall-time",
                    self.timeout_secs, MIN_SANDBOX_TIMEOUT_SECS
                ),
            ));
        }
        if self.command_timeout_ms == 0 {
            return Err(SandboxError::new(
                SANDBOX_INVALID_RECIPE,
                "command timeout must be finite and non-zero",
            ));
        }
        if self.max_output_bytes == 0 {
            return Err(SandboxError::new(
                SANDBOX_INVALID_RECIPE,
                "max_output_bytes must be non-zero so candidate data stays bounded",
            ));
        }
        if let NetworkStance::BrokerOnly { target_ip, port } = &self.network {
            if target_ip.trim().is_empty() || *port == 0 {
                return Err(SandboxError::new(
                    SANDBOX_INVALID_RECIPE,
                    "broker-only stance needs a non-empty target IP and a non-zero port",
                ));
            }
        }
        Ok(())
    }

    /// `resourceLimits` body for the create request. `pids` is not a
    /// per-sandbox API key on this server: the process cap is the
    /// server's `[docker] pids_limit`, recorded from the guest
    /// cgroup (`pids.max`) by the caller when it matters.
    pub fn resource_limits(&self) -> BTreeMap<String, String> {
        let mut limits = BTreeMap::new();
        limits.insert("cpu".to_string(), self.cpu.clone());
        limits.insert("memory".to_string(), self.memory.clone());
        if let Some(storage) = &self.storage {
            limits.insert("disk".to_string(), storage.clone());
        }
        limits
    }
}

/// Validate `name@sha256:<64 lowercase hex>` pinning (AC1/AC5).
pub fn validate_image_by_digest(image: &str) -> Result<(), SandboxError> {
    let invalid = |why: &str| {
        SandboxError::new(
            SANDBOX_INVALID_RECIPE,
            format!("image {image:?} is not pinned by digest: {why}"),
        )
    };
    let (name, digest) = image
        .split_once('@')
        .ok_or_else(|| invalid("missing '@sha256:' digest (a bare tag is not a pin)"))?;
    if name.trim().is_empty() || name.chars().any(|c| c.is_whitespace()) {
        return Err(invalid("image name is empty or contains whitespace"));
    }
    let hex = digest
        .strip_prefix("sha256:")
        .ok_or_else(|| invalid("digest algorithm must be sha256"))?;
    if hex.len() != 64 || !hex.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) {
        return Err(invalid("digest must be 64 lowercase hex characters"));
    }
    Ok(())
}

/// True for `localhost`, `::1` and the whole `127.0.0.0/8` range.
pub fn is_loopback_host(host: &str) -> bool {
    let h = host.trim_matches(|c| c == '[' || c == ']');
    if h.eq_ignore_ascii_case("localhost") || h == "::1" {
        return true;
    }
    if let Some(first) = h.split('.').next() {
        if h.matches('.').count() == 3 && first == "127" {
            return h
                .split('.')
                .all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()));
        }
    }
    false
}

/// Effective isolation evidence read back from the server sidecar —
/// never the request echo (AC3/AC5). Without a sidecar answering,
/// there is no evidence and no run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IsolationEvidence {
    /// Sidecar read-back `mode`, e.g. `deny_all`.
    pub policy_mode: String,
    /// Sidecar `enforcementMode`, recorded verbatim. Admission
    /// requires packet-level enforcement (`nft`, e.g. `dns+nft`);
    /// DNS-only deployments are refused before executing (AC3).
    pub enforcement_mode: String,
    /// Backend type from diagnostics (`docker` on this deployment).
    pub backend_type: String,
    /// Backend identifiers from diagnostics (container id/name).
    pub backend_identifiers: BTreeMap<String, String>,
}

/// Validate a `GET /v1/sandboxes/{id}/networkpolicy` read-back as an
/// effective deny control. Pure, so the admission rule is unit
/// testable offline; anything but `status:"ok"` with
/// `policy.defaultAction:"deny"` fails closed.
pub fn validate_policy_readback(body: &Value) -> Result<IsolationEvidence, SandboxError> {
    let missing = |why: &str| {
        SandboxError::new(
            SANDBOX_MISSING_NETWORK_CONTROL,
            format!(
                "no effective network control proven by policy read-back: {why} \
                 (body: {body:.200})"
            ),
        )
    };
    if body.get("status").and_then(Value::as_str) != Some("ok") {
        return Err(missing("sidecar did not answer status ok"));
    }
    let policy = body.get("policy").ok_or_else(|| missing("missing policy object"))?;
    if policy.get("defaultAction").and_then(Value::as_str) != Some("deny") {
        return Err(missing("read-back defaultAction is not deny"));
    }
    let egress_empty = policy
        .get("egress")
        .and_then(Value::as_array)
        .map(|a| a.is_empty())
        .unwrap_or(false);
    if !egress_empty {
        return Err(missing("read-back egress is not the empty deny-all set"));
    }
    // Effective-control requirement (AC2/AC3): a DNS-only sidecar
    // (`enforcementMode:"dns"`) filters names but lets raw-IP TCP
    // straight through — verified live 2026-12-22 on a dns-mode
    // deployment (direct-IP connect succeeded in 0.01s under
    // deny-all, explicit IP deny rules included). Packet-level
    // enforcement (`nft` in the mode string, e.g. `dns+nft`) is
    // therefore required before any guest code runs.
    let enforcement = body
        .get("enforcementMode")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if !enforcement.contains("nft") {
        return Err(missing(
            "enforcementMode is DNS-only (no nft packet enforcement); \
             direct-IP egress is not controlled",
        ));
    }
    Ok(IsolationEvidence {
        policy_mode: body
            .get("mode")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
        enforcement_mode: body
            .get("enforcementMode")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
        backend_type: String::new(),
        backend_identifiers: BTreeMap::new(),
    })
}

/// Validate a `GET /v1/sandboxes/{id}/networkpolicy` read-back as
/// the SAI-158 broker-only control: `status:"ok"`,
/// `defaultAction:"deny"`, and exactly one egress rule — `allow`
/// to `target_ip` (or its `/32` form) at exactly `port`. Pure, so
/// the admission rule is unit testable offline; any wider or
/// different rule set fails closed. The sidecar's
/// `enforcementMode`/`mode` strings are recorded verbatim on the
/// evidence: on the deployed sidecar they read `dns`/`enforcing`
/// for this stance even though packet-level behaviour (other
/// ports refused, unlisted destinations dropped) is enforced —
/// the structural proof here is the exact rule set, and the live
/// Code Mode tests exercise the packet behaviour directly.
pub fn validate_broker_policy_readback(
    body: &Value,
    target_ip: &str,
    port: u16,
) -> Result<IsolationEvidence, SandboxError> {
    let missing = |why: &str| {
        SandboxError::new(
            SANDBOX_MISSING_NETWORK_CONTROL,
            format!(
                "broker-only network control not proven by policy read-back: {why} \
                 (body: {body:.200})"
            ),
        )
    };
    if body.get("status").and_then(Value::as_str) != Some("ok") {
        return Err(missing("sidecar did not answer status ok"));
    }
    let policy = body.get("policy").ok_or_else(|| missing("missing policy object"))?;
    if policy.get("defaultAction").and_then(Value::as_str) != Some("deny") {
        return Err(missing("read-back defaultAction is not deny"));
    }
    let egress = policy
        .get("egress")
        .and_then(Value::as_array)
        .ok_or_else(|| missing("missing egress array"))?;
    if egress.len() != 1 {
        return Err(missing(
            "read-back egress is not exactly the single broker rule",
        ));
    }
    let rule = &egress[0];
    if rule.get("action").and_then(Value::as_str) != Some("allow") {
        return Err(missing("the single egress rule is not an allow"));
    }
    let target = rule.get("target").and_then(Value::as_str).unwrap_or_default();
    let bare = target.strip_suffix("/32").unwrap_or(target);
    if bare != target_ip {
        return Err(missing("the single egress rule names a different target"));
    }
    let ports: Vec<u64> = rule
        .get("ports")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(Value::as_u64).collect())
        .unwrap_or_default();
    if ports != [u64::from(port)] {
        return Err(missing("the single egress rule admits different ports"));
    }
    Ok(IsolationEvidence {
        policy_mode: body
            .get("mode")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
        enforcement_mode: body
            .get("enforcementMode")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
        backend_type: String::new(),
        backend_identifiers: BTreeMap::new(),
    })
}

/// Cleanup confirmation state (AC4). `PendingReconciliation` is a
/// first-class recorded outcome, never silently upgraded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CleanupState {
    /// Server confirmed the session is gone (GET → 404).
    Confirmed,
    /// Deletion was requested but confirmation was lost or timed
    /// out; the session stays pending reconciliation.
    PendingReconciliation,
}

impl CleanupState {
    /// Stable lowercase name for records/evidence.
    pub fn name(self) -> &'static str {
        match self {
            CleanupState::Confirmed => "confirmed",
            CleanupState::PendingReconciliation => "pending_reconciliation",
        }
    }
}

/// Bounded candidate data returned from the guest (AC1): each
/// stream is capped at the recipe's `max_output_bytes`; overflow is
/// counted and flagged, never silently swallowed into the result.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BoundedExecution {
    /// Execd execution id (init event text), when reported.
    pub execution_id: Option<String>,
    /// Guest exit code, when the command terminated normally.
    pub exit_code: Option<i64>,
    /// Execd-reported execution time, milliseconds.
    pub execution_time_ms: Option<u64>,
    /// Captured stdout (bounded).
    pub stdout: String,
    /// Captured stderr (bounded).
    pub stderr: String,
    /// Total stdout bytes observed before bounding.
    pub stdout_bytes_total: u64,
    /// Total stderr bytes observed before bounding.
    pub stderr_bytes_total: u64,
    /// True when either stream exceeded its cap.
    pub truncated: bool,
}

/// The recorded identity/cost/cleanup of one live session (AC4/AC5).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionRecord {
    /// Real server session id.
    pub session_id: String,
    /// Image actually requested, by digest.
    pub image_by_digest: String,
    /// Recipe selection digest that was verified before the run.
    pub recipe_digest: String,
    /// Server version from `/version`.
    pub server_version: String,
    /// Transport used (`http-loopback` on this deployment).
    pub transport: Transport,
    /// Effective isolation evidence (read-back + diagnostics).
    pub isolation: IsolationEvidence,
    /// Cold-create latency measured around `POST /v1/sandboxes`.
    pub cold_start: Duration,
    /// Foreground command wall time (client-observed).
    pub run_duration: Duration,
    /// Resource limits sent at creation.
    pub resource_limits: BTreeMap<String, String>,
    /// Sandbox wall-time limit sent at creation, seconds.
    pub timeout_secs: u32,
    /// Cleanup confirmation state.
    pub cleanup: CleanupState,
}

/// Result of one `run_pinned_recipe`: the record plus bounded data.
/// Cleanup-pending is data on the record, not a hidden error.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SandboxOutcome {
    /// Identity, cost and cleanup record.
    pub record: SessionRecord,
    /// Bounded candidate data from the guest command.
    pub execution: BoundedExecution,
}

// ---------------------------------------------------------------------
// Minimal HTTP/1.1 client (std only). Loopback endpoints answer with
// `Connection: close` semantics in practice; both Content-Length and
// chunked transfer coding are decoded, and 307/308 redirects (the
// server proxy may use them) are re-issued once per hop, bounded.
// ---------------------------------------------------------------------

struct HttpResponse {
    status: u16,
    body: Vec<u8>,
}

struct HttpClient {
    api_key: Option<String>,
    timeout: Duration,
}

impl HttpClient {
    fn request(
        &self,
        method: &str,
        authority: &str,
        path: &str,
        body: Option<&[u8]>,
        extra_headers: &[(&str, &str)],
        redirects_left: u8,
    ) -> Result<HttpResponse, SandboxError> {
        let addr = authority;
        let mut stream = TcpStream::connect(addr).map_err(|e| {
            SandboxError::new(
                SANDBOX_TRANSPORT,
                format!("connect {addr} failed: {e}"),
            )
        })?;
        stream.set_read_timeout(Some(self.timeout)).ok();
        stream.set_write_timeout(Some(self.timeout)).ok();
        let mut head = format!("{method} {path} HTTP/1.1\r\nHost: {authority}\r\nAccept: application/json\r\nConnection: close\r\n");
        if let Some(key) = &self.api_key {
            head.push_str(&format!("X-API-Key: {key}\r\n"));
        }
        for (name, value) in extra_headers {
            head.push_str(&format!("{name}: {value}\r\n"));
        }
        if let Some(bytes) = body {
            head.push_str(&format!(
                "Content-Type: application/json\r\nContent-Length: {}\r\n",
                bytes.len()
            ));
        }
        head.push_str("\r\n");
        stream
            .write_all(head.as_bytes())
            .and_then(|()| {
                if let Some(bytes) = body {
                    stream.write_all(bytes)
                } else {
                    Ok(())
                }
            })
            .map_err(|e| {
                SandboxError::new(SANDBOX_TRANSPORT, format!("write to {addr} failed: {e}"))
            })?;
        let mut raw = Vec::new();
        stream.read_to_end(&mut raw).map_err(|e| {
            SandboxError::new(SANDBOX_TRANSPORT, format!("read from {addr} failed: {e}"))
        })?;
        let (status, headers, rest) = parse_head(&raw, addr)?;
        if [301, 302, 307, 308].contains(&status) && redirects_left > 0 {
            if let Some(location) = headers.get("location") {
                if method == "GET" || method == "POST" {
                    return self.follow_redirect(
                        method,
                        location,
                        body,
                        extra_headers,
                        redirects_left - 1,
                    );
                }
            }
        }
        let decoded = decode_body(&headers, rest);
        Ok(HttpResponse { status, body: decoded })
    }

    fn follow_redirect(
        &self,
        method: &str,
        location: &str,
        body: Option<&[u8]>,
        extra_headers: &[(&str, &str)],
        redirects_left: u8,
    ) -> Result<HttpResponse, SandboxError> {
        // Location may be absolute (http://host/path) or a path.
        let (authority, path) = match location.split_once("://") {
            Some((_scheme, rest)) => match rest.split_once('/') {
                Some((auth, p)) => (auth.to_string(), format!("/{p}")),
                None => (rest.to_string(), "/".to_string()),
            },
            None => {
                // Path-only redirect: same authority is unknown here;
                // the caller path-based proxy never needs this, so
                // treat it as a transport refusal rather than guessing.
                return Err(SandboxError::new(
                    SANDBOX_TRANSPORT,
                    format!("path-only redirect {location:?} needs an authority"),
                ));
            }
        };
        self.request(method, &authority, &path, body, extra_headers, redirects_left)
    }

    fn json(
        &self,
        method: &str,
        authority: &str,
        path: &str,
        body: Option<&Value>,
    ) -> Result<(u16, Value), SandboxError> {
        let bytes = body.map(|v| serde_json::to_vec(v).expect("json body serializes"));
        let resp = self.request(method, authority, path, bytes.as_deref(), &[], 5)?;
        let text = String::from_utf8_lossy(&resp.body).to_string();
        let value = if text.trim().is_empty() {
            Value::Object(Default::default())
        } else {
            serde_json::from_str(&text).map_err(|e| {
                SandboxError::new(
                    SANDBOX_TRANSPORT,
                    format!("invalid JSON from {method} {path}: {e}"),
                )
            })?
        };
        Ok((resp.status, value))
    }
}

fn parse_head<'a>(
    raw: &'a [u8],
    authority: &str,
) -> Result<(u16, BTreeMap<String, String>, &'a [u8]), SandboxError> {
    let split = raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .ok_or_else(|| {
            SandboxError::new(
                SANDBOX_TRANSPORT,
                format!("malformed HTTP response from {authority} (no header terminator)"),
            )
        })?;
    let head = String::from_utf8_lossy(&raw[..split]).to_string();
    let mut lines = head.lines();
    let status_line = lines.next().unwrap_or_default();
    let status: u16 = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| {
            SandboxError::new(
                SANDBOX_TRANSPORT,
                format!("malformed HTTP status line from {authority}: {status_line:.80}"),
            )
        })?;
    let mut headers = BTreeMap::new();
    for line in lines {
        if let Some((name, value)) = line.split_once(':') {
            headers.insert(name.trim().to_ascii_lowercase(), value.trim().to_string());
        }
    }
    Ok((status, headers, &raw[split + 4..]))
}

fn decode_body(headers: &BTreeMap<String, String>, rest: &[u8]) -> Vec<u8> {
    if headers
        .get("transfer-encoding")
        .map(|v| v.to_ascii_lowercase().contains("chunked"))
        .unwrap_or(false)
    {
        return decode_chunked(rest);
    }
    if let Some(len) = headers
        .get("content-length")
        .and_then(|v| v.parse::<usize>().ok())
    {
        return rest[..len.min(rest.len())].to_vec();
    }
    rest.to_vec()
}

fn decode_chunked(mut data: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    loop {
        let Some(nl) = data.windows(2).position(|w| w == b"\r\n") else {
            break;
        };
        let size_str = String::from_utf8_lossy(&data[..nl]).to_string();
        let size = usize::from_str_radix(size_str.trim().split(';').next().unwrap_or(""), 16)
            .unwrap_or(0);
        data = &data[nl + 2..];
        if size == 0 || data.len() < size {
            if size > 0 && data.len() >= size {
                out.extend_from_slice(&data[..size]);
            }
            break;
        }
        out.extend_from_slice(&data[..size]);
        data = &data[size..];
        if data.starts_with(b"\r\n") {
            data = &data[2..];
        }
    }
    out
}

/// Parse one execd execution stream (JSON-lines events, optionally
/// `data:`-prefixed SSE) into bounded candidate data. Pure, so the
/// bounding rule is unit testable offline.
pub fn parse_execution_stream(body: &[u8], max_output_bytes: usize) -> BoundedExecution {
    let text = String::from_utf8_lossy(body);
    let mut exec = BoundedExecution::default();
    for line in text.lines() {
        let line = line.trim();
        let line = line.strip_prefix("data:").map(|s| s.trim()).unwrap_or(line);
        if line.is_empty() {
            continue;
        }
        let Ok(event) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        match event.get("type").and_then(Value::as_str) {
            Some("init") => {
                if let Some(id) = event.get("text").and_then(Value::as_str) {
                    if !id.is_empty() {
                        exec.execution_id = Some(id.to_string());
                    }
                }
            }
            Some("stdout") => {
                let chunk = event.get("text").and_then(Value::as_str).unwrap_or_default();
                exec.stdout_bytes_total += chunk.len() as u64;
                append_bounded(&mut exec.stdout, chunk, max_output_bytes, &mut exec.truncated);
            }
            Some("stderr") => {
                let chunk = event.get("text").and_then(Value::as_str).unwrap_or_default();
                exec.stderr_bytes_total += chunk.len() as u64;
                append_bounded(&mut exec.stderr, chunk, max_output_bytes, &mut exec.truncated);
            }
            Some("execution_complete") => {
                exec.exit_code = event.get("exit_code").and_then(Value::as_i64);
                exec.execution_time_ms = event.get("execution_time").and_then(Value::as_u64);
            }
            _ => {}
        }
    }
    exec
}

fn append_bounded(dst: &mut String, chunk: &str, cap: usize, truncated: &mut bool) {
    if dst.len() >= cap {
        *truncated = true;
        return;
    }
    let room = cap - dst.len();
    if chunk.len() > room {
        // Respect char boundaries: take whole chars up to the cap.
        let mut taken = String::new();
        for ch in chunk.chars() {
            if taken.len() + ch.len_utf8() > room {
                break;
            }
            taken.push(ch);
        }
        dst.push_str(&taken);
        *truncated = true;
    } else {
        dst.push_str(chunk);
    }
}

/// A live session between create and confirmed cleanup. Steps are
/// exposed so operators can run several commands, cancel background
/// work, and terminate explicitly; [`run_pinned_recipe`] is the
/// one-shot composition with identical admission gates.
pub struct SandboxSession {
    config: OpenSandboxConfig,
    client: HttpClient,
    server_authority: String,
    pub record: SessionRecord,
    execd_authority: String,
    execd_base_path: String,
    execd_headers: Vec<(String, String)>,
    recipe: PinnedRecipe,
}

impl SandboxSession {
    /// Create a session after full admission (AC3): transport gate,
    /// health/version probe, pinned create, policy read-back and
    /// diagnostics backend check — all *before* any guest command.
    /// On refusal after creation, the session is deleted first.
    pub fn create(
        config: &OpenSandboxConfig,
        recipe: &PinnedRecipe,
        expected_recipe_digest: &str,
    ) -> Result<SandboxSession, SandboxError> {
        // AC5 first: a mutated recipe never reaches the server.
        recipe.verify_unchanged(expected_recipe_digest)?;
        recipe.validate()?;
        let transport = config.check_transport()?;
        let client = HttpClient {
            api_key: config.api_key.clone(),
            timeout: config.request_timeout,
        };
        let authority = server_authority(&config.endpoint)?;
        // Probe: reachable + healthy + versioned (AC3 runtime gate).
        let (status, _) = client.json("GET", &authority, "/health", None)?;
        if status != 200 {
            return Err(SandboxError::not_run(format!(
                "GET /health returned {status}; treating the endpoint as not runnable"
            )));
        }
        let (status, version_body) = client.json("GET", &authority, "/version", None)?;
        if status != 200 {
            return Err(SandboxError::new(
                SANDBOX_INCOMPATIBLE_RUNTIME,
                format!("GET /version returned {status}"),
            ));
        }
        let server_version = version_body
            .get("version")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        if server_version.is_empty() {
            return Err(SandboxError::new(
                SANDBOX_INCOMPATIBLE_RUNTIME,
                "GET /version returned no version string",
            ));
        }

        let mut metadata = BTreeMap::new();
        metadata.insert("sai".to_string(), "sai157".to_string());
        // Server metadata values are capped at 63 chars; carry a
        // 40-hex prefix (the full digest lives on the record).
        metadata.insert(
            "sai157-recipe-digest".to_string(),
            format!("blake3-{}", &expected_recipe_digest[..40.min(expected_recipe_digest.len())]),
        );
        let create_body = serde_json::json!({
            "image": { "uri": recipe.image_by_digest },
            "entrypoint": ["tail", "-f", "/dev/null"],
            "timeout": recipe.timeout_secs,
            "resourceLimits": recipe.resource_limits(),
            "networkPolicy": match &recipe.network {
                NetworkStance::DenyAll => serde_json::json!({
                    "defaultAction": "deny",
                    "egress": []
                }),
                NetworkStance::BrokerOnly { target_ip, port } => serde_json::json!({
                    "defaultAction": "deny",
                    "egress": [{
                        "action": "allow",
                        "target": target_ip,
                        "ports": [port]
                    }]
                }),
            },
            "env": recipe.env,
            "metadata": metadata,
        });
        let cold = Instant::now();
        let (status, created) = client.json("POST", &authority, "/v1/sandboxes", Some(&create_body))?;
        let cold_start = cold.elapsed();
        if status != 202 && status != 201 {
            return Err(SandboxError::new(
                SANDBOX_SERVER_REJECTED,
                format!("POST /v1/sandboxes returned {status}: {created:.300}"),
            ));
        }
        let session_id = created
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        if session_id.is_empty() {
            return Err(SandboxError::new(
                SANDBOX_SERVER_REJECTED,
                format!("create response carried no id: {created:.200}"),
            ));
        }
        // From here on, refusal must still clean up (AC4).
        let admitted = admit_allocated(
            &client,
            &authority,
            &session_id,
            config,
            recipe,
        );
        let (mut isolation, execd_authority, execd_base_path, execd_headers) = match admitted {
            Ok(parts) => parts,
            Err(e) => {
                let _ = client.json(
                    "DELETE",
                    &authority,
                    &format!("/v1/sandboxes/{session_id}"),
                    None,
                );
                return Err(e);
            }
        };
        // Diagnostics backend identifiers enrich the evidence (AC5).
        let (_, diag) = client
            .json(
                "GET",
                &authority,
                &format!("/v1/sandboxes/{session_id}/diagnostics/context"),
                None,
            )
            .unwrap_or((0, Value::Null));
        if let Some(map) = diag.get("backendIdentifiers").and_then(Value::as_object) {
            for (k, v) in map {
                if let Some(s) = v.as_str() {
                    isolation.backend_identifiers.insert(k.clone(), s.to_string());
                }
            }
        }
        let record = SessionRecord {
            session_id: session_id.clone(),
            image_by_digest: recipe.image_by_digest.clone(),
            recipe_digest: expected_recipe_digest.to_string(),
            server_version,
            transport,
            isolation,
            cold_start,
            run_duration: Duration::ZERO,
            resource_limits: recipe.resource_limits(),
            timeout_secs: recipe.timeout_secs,
            cleanup: CleanupState::PendingReconciliation,
        };
        Ok(SandboxSession {
            config: config.clone(),
            client,
            server_authority: authority,
            record,
            execd_authority,
            execd_base_path,
            execd_headers,
            recipe: recipe.clone(),
        })
    }

    /// Run the pinned argv in the foreground as the non-root guest
    /// user, with the execd-enforced command timeout. Output is
    /// bounded per stream (AC1).
    pub fn run(&mut self) -> Result<BoundedExecution, SandboxError> {
        let started = Instant::now();
        let body = serde_json::json!({
            "argv": self.recipe.argv,
            "uid": self.recipe.uid,
            "gid": self.recipe.gid,
            "timeout": self.recipe.command_timeout_ms,
            "background": false,
        });
        let exec = self.exec_command(&body, false)?;
        self.record.run_duration = started.elapsed();
        Ok(exec)
    }

    /// Run an operator-supplied argv (same non-root user and
    /// bounding) in the foreground. Used by the integration probes;
    /// the pinned recipe itself stays the admission unit.
    pub fn run_argv(&mut self, argv: &[String]) -> Result<BoundedExecution, SandboxError> {
        if argv.is_empty() {
            return Err(SandboxError::new(
                SANDBOX_INVALID_RECIPE,
                "argv must be non-empty",
            ));
        }
        let started = Instant::now();
        let body = serde_json::json!({
            "argv": argv,
            "uid": self.recipe.uid,
            "gid": self.recipe.gid,
            "timeout": self.recipe.command_timeout_ms,
            "background": false,
        });
        let exec = self.exec_command(&body, false)?;
        self.record.run_duration = started.elapsed();
        Ok(exec)
    }

    /// Start argv in the background; returns the execd execution id
    /// for [`SandboxSession::interrupt`].
    pub fn run_background(&mut self, argv: &[String]) -> Result<String, SandboxError> {
        let body = serde_json::json!({
            "argv": argv,
            "uid": self.recipe.uid,
            "gid": self.recipe.gid,
            "timeout": self.recipe.command_timeout_ms,
            "background": true,
        });
        let exec = self.exec_command(&body, true)?;
        exec.execution_id.ok_or_else(|| {
            SandboxError::new(
                SANDBOX_TRANSPORT,
                "background run returned no execution id",
            )
        })
    }

    /// Interrupt a background execution (`DELETE /command?id=…`).
    pub fn interrupt(&self, execution_id: &str) -> Result<(), SandboxError> {
        let path = format!(
            "{}/command?id={}",
            self.execd_base_path,
            url_query_escape(execution_id)
        );
        let headers: Vec<(&str, &str)> = self
            .execd_headers
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_str()))
            .collect();
        let resp = self.client.request(
            "DELETE",
            &self.execd_authority,
            &path,
            None,
            &headers,
            5,
        )?;
        if resp.status == 200 || resp.status == 204 {
            Ok(())
        } else {
            Err(SandboxError::new(
                SANDBOX_SERVER_REJECTED,
                format!(
                    "interrupt {execution_id} returned {}: {}",
                    resp.status,
                    String::from_utf8_lossy(&resp.body)
                ),
            ))
        }
    }

    fn exec_command(
        &self,
        body: &Value,
        _background: bool,
    ) -> Result<BoundedExecution, SandboxError> {
        let path = format!("{}/command", self.execd_base_path);
        let bytes = serde_json::to_vec(body).expect("exec body serializes");
        let headers: Vec<(&str, &str)> = self
            .execd_headers
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_str()))
            .collect();
        // The read timeout must cover the execd-enforced command
        // timeout plus margin, whatever the lifecycle timeout is.
        let saved = self.client.timeout;
        let client = HttpClient {
            api_key: self.client.api_key.clone(),
            timeout: Duration::from_millis(self.recipe.command_timeout_ms as u64 + 30_000)
                .max(saved),
        };
        let resp = client.request(
            "POST",
            &self.execd_authority,
            &path,
            Some(&bytes),
            &headers_with_accept(&headers),
            5,
        )?;
        if resp.status != 200 {
            return Err(SandboxError::new(
                SANDBOX_SERVER_REJECTED,
                format!(
                    "POST {path} returned {}: {}",
                    resp.status,
                    String::from_utf8_lossy(&resp.body)
                ),
            ));
        }
        Ok(parse_execution_stream(&resp.body, self.recipe.max_output_bytes))
    }

    /// Terminate the session and confirm cleanup (AC4): DELETE,
    /// then poll GET until 404 or the confirm window expires. A
    /// lost confirmation leaves `PendingReconciliation` recorded.
    pub fn terminate(mut self) -> SessionRecord {
        let path = format!("/v1/sandboxes/{}", self.record.session_id);
        let _ = self.client.json("DELETE", &self.server_authority, &path, None);
        let deadline = Instant::now() + CLEANUP_CONFIRM_TIMEOUT;
        loop {
            match self.client.json("GET", &self.server_authority, &path, None) {
                Ok((404, _)) => {
                    self.record.cleanup = CleanupState::Confirmed;
                    break;
                }
                Ok(_) => {
                    if Instant::now() >= deadline {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(500));
                }
                Err(_) => {
                    if Instant::now() >= deadline {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(500));
                }
            }
        }
        self.record
    }

    /// The live record (identity/cost so far; cleanup still pending
    /// until [`SandboxSession::terminate`] confirms it).
    pub fn record(&self) -> &SessionRecord {
        &self.record
    }

    /// Operator config this session was admitted under.
    pub fn config(&self) -> &OpenSandboxConfig {
        &self.config
    }
}

fn headers_with_accept<'a>(headers: &[(&'a str, &'a str)]) -> Vec<(&'a str, &'a str)> {
    let mut out: Vec<(&str, &str)> = headers.to_vec();
    out.push(("Accept", "text/event-stream"));
    out
}

/// Post-create admission: policy read-back must prove the deny
/// sidecar, diagnostics must report the expected backend, and the
/// execd endpoint must resolve. Returns evidence + execd routing.
fn admit_allocated(
    client: &HttpClient,
    authority: &str,
    session_id: &str,
    config: &OpenSandboxConfig,
    recipe: &PinnedRecipe,
) -> Result<(IsolationEvidence, String, String, Vec<(String, String)>), SandboxError> {
    let (status, policy) = client.json(
        "GET",
        authority,
        &format!("/v1/sandboxes/{session_id}/networkpolicy"),
        None,
    )?;
    if status != 200 {
        return Err(SandboxError::new(
            SANDBOX_MISSING_NETWORK_CONTROL,
            format!("policy read-back returned {status}: {policy:.200}"),
        ));
    }
    // The read-back must prove the exact stance the recipe asked
    // for: the empty deny-all set (SAI-157), or the single broker
    // rule (SAI-158). Anything else — a wider allow, a different
    // port, an allow default — fails closed before execution.
    let mut evidence = match &recipe.network {
        NetworkStance::DenyAll => validate_policy_readback(&policy)?,
        NetworkStance::BrokerOnly { target_ip, port } => {
            validate_broker_policy_readback(&policy, target_ip, *port)?
        }
    };
    let (status, diag) = client.json(
        "GET",
        authority,
        &format!("/v1/sandboxes/{session_id}/diagnostics/context"),
        None,
    )?;
    if status != 200 {
        return Err(SandboxError::new(
            SANDBOX_INCOMPATIBLE_RUNTIME,
            format!("diagnostics/context returned {status}: {diag:.200}"),
        ));
    }
    let backend = diag
        .get("backendType")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    if backend != config.expected_backend {
        return Err(SandboxError::new(
            SANDBOX_INCOMPATIBLE_RUNTIME,
            format!(
                "backend {backend:?} does not match expected {:?}; refusing unsupported runtime combination",
                config.expected_backend
            ),
        ));
    }
    evidence.backend_type = backend;
    let (status, endpoint_body) = client.json(
        "GET",
        authority,
        &format!("/v1/sandboxes/{session_id}/endpoints/{EXECD_PORT}"),
        None,
    )?;
    let endpoint = endpoint_body
        .get("endpoint")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    if status != 200 || endpoint.is_empty() {
        return Err(SandboxError::new(
            SANDBOX_SERVER_REJECTED,
            format!("execd endpoint lookup returned {status}: {endpoint_body:.200}"),
        ));
    }
    // Endpoint looks like `127.0.0.1:49667/proxy/44772`; execd calls
    // append `/command` to that base path on that authority.
    let (execd_authority, execd_base_path) = match endpoint.split_once('/') {
        Some((auth, rest)) => (auth.to_string(), format!("/{rest}")),
        None => (endpoint.clone(), String::new()),
    };
    let mut headers = Vec::new();
    if let Some(hmap) = endpoint_body.get("headers").and_then(Value::as_object) {
        for (k, v) in hmap {
            if let Some(s) = v.as_str() {
                headers.push((k.clone(), s.to_string()));
            }
        }
    }
    Ok((evidence, execd_authority, execd_base_path, headers))
}

/// Server authority (`host:port`) from a validated endpoint.
/// Unreachable/invalid authority is the `NOT_RUN` diagnosis path:
/// callers surface it distinctly from a server rejection.
pub fn server_authority(endpoint: &str) -> Result<String, SandboxError> {
    let (_scheme, rest) = match endpoint.split_once("://") {
        Some((s, r)) => (s.to_ascii_lowercase(), r),
        None => (String::new(), endpoint),
    };
    let authority = rest.split('/').next().unwrap_or(rest);
    if authority.is_empty() {
        return Err(SandboxError::not_run(format!(
            "endpoint {endpoint:?} carries no host:port authority"
        )));
    }
    Ok(authority.to_string())
}

fn url_query_escape(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for b in value.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// One-shot: admit, run the pinned argv once as the non-root guest,
/// terminate, and return the record with bounded candidate data.
/// On success/error/cancel paths the record's cleanup state tells
/// the truth (AC4); expiry is the server's wall-time enforcement
/// (`timeout_secs`), after which the same GET-404 confirmation
/// applies — see [`confirm_gone`] for reconciliation sweeps.
pub fn run_pinned_recipe(
    config: &OpenSandboxConfig,
    recipe: &PinnedRecipe,
    expected_recipe_digest: &str,
) -> Result<SandboxOutcome, SandboxError> {
    let mut session = SandboxSession::create(config, recipe, expected_recipe_digest)?;
    let execution = session.run()?;
    let record = session.terminate();
    Ok(SandboxOutcome { record, execution })
}

/// Count live sessions on the server (`GET /v1/sandboxes`).
/// Reconciliation/telemetry helper: after a refused or finished
/// run the count must return to its previous value (AC4).
pub fn count_sessions(config: &OpenSandboxConfig) -> Result<usize, SandboxError> {
    let authority = server_authority(&config.endpoint)?;
    let client = HttpClient {
        api_key: config.api_key.clone(),
        timeout: config.request_timeout,
    };
    let (status, body) = client.json("GET", &authority, "/v1/sandboxes?pageSize=200", None)?;
    if status != 200 {
        return Err(SandboxError::new(
            SANDBOX_SERVER_REJECTED,
            format!("GET /v1/sandboxes returned {status}: {body:.200}"),
        ));
    }
    let items = body
        .get("items")
        .and_then(Value::as_array)
        .map(|a| a.len())
        .unwrap_or(0);
    let total = body
        .get("pagination")
        .and_then(|p| p.get("totalItems"))
        .and_then(Value::as_u64)
        .map(|n| n as usize)
        .unwrap_or(items);
    Ok(total)
}

/// Reconciliation sweep helper: confirm a session id is gone
/// (404) or still present. Used after expiry/crash paths where the
/// owning handle is gone; `true` means cleanup is confirmed.
pub fn confirm_gone(
    config: &OpenSandboxConfig,
    session_id: &str,
) -> Result<bool, SandboxError> {
    let authority = server_authority(&config.endpoint)?;
    let client = HttpClient {
        api_key: config.api_key.clone(),
        timeout: config.request_timeout,
    };
    let (status, _) = client.json(
        "GET",
        &authority,
        &format!("/v1/sandboxes/{session_id}"),
        None,
    )?;
    Ok(status == 404)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pinned() -> PinnedRecipe {
        PinnedRecipe {
            image_by_digest: format!(
                "docker.io/library/python@sha256:{}",
                "a".repeat(64)
            ),
            argv: vec!["python3".into(), "-c".into(), "print(1+1)".into()],
            cpu: "500m".into(),
            memory: "512Mi".into(),
            storage: None,
            timeout_secs: 300,
            command_timeout_ms: 30_000,
            uid: 10001,
            gid: 10001,
            network: NetworkStance::DenyAll,
            env: BTreeMap::new(),
            max_output_bytes: DEFAULT_MAX_OUTPUT_BYTES,
        }
    }

    #[test]
    fn digest_pinning_rejects_tags_and_bad_digests() {
        assert!(validate_image_by_digest(&pinned().image_by_digest).is_ok());
        for bad in [
            "python:3.12-slim",
            "python@sha256:xyz",
            "python@sha256:ABCDEF",
            "@sha256:",
            "python@md5:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        ] {
            let err = validate_image_by_digest(bad).unwrap_err();
            assert_eq!(err.code, SANDBOX_INVALID_RECIPE, "{bad}");
        }
    }

    #[test]
    fn mutated_recipe_is_refused_before_any_run() {
        let mut recipe = pinned();
        let selected = recipe.selection_digest();
        assert!(recipe.verify_unchanged(&selected).is_ok());
        // AC5 exercise: image digest changes after selection.
        recipe.image_by_digest = format!(
            "docker.io/library/python@sha256:{}",
            "b".repeat(64)
        );
        let err = recipe.verify_unchanged(&selected).unwrap_err();
        assert_eq!(err.code, SANDBOX_RECIPE_MUTATED);
        // Any other field mutation is equally detected.
        let mut recipe2 = pinned();
        recipe2.uid = 0;
        assert_eq!(
            recipe2.verify_unchanged(&selected).unwrap_err().code,
            SANDBOX_RECIPE_MUTATED
        );
    }

    #[test]
    fn root_guest_and_unbounded_limits_are_refused() {
        let mut recipe = pinned();
        recipe.uid = 0;
        assert_eq!(recipe.validate().unwrap_err().code, SANDBOX_INVALID_RECIPE);
        let mut recipe = pinned();
        recipe.timeout_secs = 30;
        assert_eq!(recipe.validate().unwrap_err().code, SANDBOX_INVALID_RECIPE);
        let mut recipe = pinned();
        recipe.argv.clear();
        assert_eq!(recipe.validate().unwrap_err().code, SANDBOX_INVALID_RECIPE);
    }

    #[test]
    fn transport_gate_accepts_loopback_http_only() {
        for good in ["http://127.0.0.1:18099", "http://localhost:18099", "127.0.0.1:18099"] {
            assert_eq!(
                OpenSandboxConfig::new(good).check_transport().unwrap(),
                Transport::HttpLoopback,
                "{good}"
            );
        }
        for bad in ["http://10.0.0.5:18099", "http://192.168.1.9:18099", "https://127.0.0.1:18099"] {
            assert_eq!(
                OpenSandboxConfig::new(bad).check_transport().unwrap_err().code,
                SANDBOX_UNPROTECTED_TRANSPORT,
                "{bad}"
            );
        }
        assert!(is_loopback_host("127.5.0.9"));
        assert!(!is_loopback_host("128.0.0.1"));
        assert!(!is_loopback_host("127.example.com"));
    }

    #[test]
    fn policy_readback_must_prove_enforced_deny() {
        let ok = serde_json::json!({
            "status": "ok", "mode": "deny_all", "enforcementMode": "dns+nft",
            "policy": {"egress": [], "defaultAction": "deny"}
        });
        let evidence = validate_policy_readback(&ok).unwrap();
        assert_eq!(evidence.policy_mode, "deny_all");
        assert_eq!(evidence.enforcement_mode, "dns+nft");
        // DNS-only enforcement is NOT an effective control (AC3):
        // raw-IP egress bypasses it, proven live on a dns deployment.
        let dns_only = serde_json::json!({
            "status": "ok", "mode": "deny_all", "enforcementMode": "dns",
            "policy": {"egress": [], "defaultAction": "deny"}
        });
        assert_eq!(
            validate_policy_readback(&dns_only).unwrap_err().code,
            SANDBOX_MISSING_NETWORK_CONTROL
        );
        for bad in [
            serde_json::json!({"status":"ok","policy":{"egress":[],"defaultAction":"allow"}}),
            serde_json::json!({"code":"BACKEND_CONNECTION_FAILED","message":"no sidecar"}),
            serde_json::json!({"status":"ok","policy":{"egress":[{"action":"allow","target":"example.com"}],"defaultAction":"deny"}}),
            serde_json::json!(null),
        ] {
            assert_eq!(
                validate_policy_readback(&bad).unwrap_err().code,
                SANDBOX_MISSING_NETWORK_CONTROL,
                "{bad}"
            );
        }
    }

    #[test]
    fn broker_policy_readback_must_prove_exactly_one_rule() {
        let ok = serde_json::json!({
            "status": "ok", "mode": "enforcing", "enforcementMode": "dns",
            "policy": {"egress": [{"action":"allow","target":"169.254.1.2","ports":[38117]}], "defaultAction": "deny"}
        });
        let evidence = validate_broker_policy_readback(&ok, "169.254.1.2", 38117).unwrap();
        assert_eq!(evidence.policy_mode, "enforcing");
        // The /32 spelling of the same target is the same rule.
        let cidr = serde_json::json!({
            "status": "ok", "mode": "enforcing", "enforcementMode": "dns",
            "policy": {"egress": [{"action":"allow","target":"169.254.1.2/32","ports":[38117]}], "defaultAction": "deny"}
        });
        assert!(validate_broker_policy_readback(&cidr, "169.254.1.2", 38117).is_ok());
        for bad in [
            // wider port set
            serde_json::json!({"status":"ok","policy":{"egress":[{"action":"allow","target":"169.254.1.2","ports":[38117,443]}],"defaultAction":"deny"}}),
            // second rule
            serde_json::json!({"status":"ok","policy":{"egress":[{"action":"allow","target":"169.254.1.2","ports":[38117]},{"action":"allow","target":"example.com"}],"defaultAction":"deny"}}),
            // different target
            serde_json::json!({"status":"ok","policy":{"egress":[{"action":"allow","target":"10.0.0.9","ports":[38117]}],"defaultAction":"deny"}}),
            // port-only rule (any destination)
            serde_json::json!({"status":"ok","policy":{"egress":[{"action":"allow","target":"","ports":[38117]}],"defaultAction":"deny"}}),
            // allow default
            serde_json::json!({"status":"ok","policy":{"egress":[{"action":"allow","target":"169.254.1.2","ports":[38117]}],"defaultAction":"allow"}}),
            // empty egress is the deny-all stance, not broker-only
            serde_json::json!({"status":"ok","policy":{"egress":[],"defaultAction":"deny"}}),
        ] {
            assert_eq!(
                validate_broker_policy_readback(&bad, "169.254.1.2", 38117)
                    .unwrap_err()
                    .code,
                SANDBOX_MISSING_NETWORK_CONTROL,
                "{bad}"
            );
        }
        // And the empty deny-all read-back must not pass as broker,
        // nor the broker read-back as deny-all (disjoint stances).
        assert!(validate_policy_readback(&ok).is_err());
    }

    #[test]
    fn execution_stream_is_bounded_and_counted() {
        let mut body = String::new();
        body.push_str("{\"type\":\"init\",\"text\":\"exec-1\"}\n");
        body.push_str(&format!(
            "{{\"type\":\"stdout\",\"text\":\"{}\"}}\n",
            "x".repeat(100)
        ));
        body.push_str("data: {\"type\":\"stderr\",\"text\":\"boom\"}\n");
        body.push_str("{\"type\":\"execution_complete\",\"exit_code\":7,\"execution_time\":42}\n");
        let exec = parse_execution_stream(body.as_bytes(), 16);
        assert_eq!(exec.execution_id.as_deref(), Some("exec-1"));
        assert_eq!(exec.exit_code, Some(7));
        assert_eq!(exec.execution_time_ms, Some(42));
        assert_eq!(exec.stdout.len(), 16);
        assert_eq!(exec.stdout_bytes_total, 100);
        assert_eq!(exec.stderr, "boom");
        assert!(exec.truncated);
    }

    #[test]
    fn chunked_decoding_handles_split_chunks() {
        let raw = b"4\r\nWiki\r\n5\r\npedia\r\n0\r\n\r\n";
        assert_eq!(decode_chunked(raw), b"Wikipedia");
    }

    #[test]
    fn server_authority_parses_endpoint_forms() {
        assert_eq!(server_authority("http://127.0.0.1:18099").unwrap(), "127.0.0.1:18099");
        assert_eq!(server_authority("127.0.0.1:18099/").unwrap(), "127.0.0.1:18099");
        assert!(server_authority("http://").is_err());
    }
}
