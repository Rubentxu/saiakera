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
//! - every redirect hop re-proves that same origin (SAI-196): one
//!   logical request is granted exactly one scheme/host/port origin,
//!   each hop leaving it is refused before connecting, and keys,
//!   bodies and exec headers are never forwarded outside the grant.
//!   Response heads, decoded bodies and guest exec streams are
//!   capped *while streaming* under one absolute deadline — the raw
//!   response is never buffered whole before limiting;
//! - the server must answer `/health` and `/version`, and its
//!   diagnostics backend must match the expected runtime;
//! - after creation, the egress policy is read back from the
//!   sidecar and must prove an enforced deny stance
//!   ([`validate_policy_readback`]) before the first command runs.
//!   A configuration flag alone never counts as a network control.
//!
//! Missing live infrastructure is a precise diagnosis, not a panic
//! and not a silent pass: [`OpenSandboxConfig::from_env`] returns
//! [`SandboxError::not_run`] when no endpoint is configured, and the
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
use std::net::{TcpStream, ToSocketAddrs};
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
/// Stable code: a redirect tried to leave the approved origin
/// (different scheme, host or port, or a userinfo-bearing authority);
/// refused before connecting, at that hop (SAI-196 AC1).
pub const SANDBOX_UNAPPROVED_REDIRECT: &str = "opensandbox_unapproved_redirect";
/// Cap on response head bytes, applied while the head is read.
pub const MAX_HTTP_HEADER_BYTES: usize = 64 * 1024;
/// Cap on decoded JSON response bodies, applied while reading.
pub const MAX_HTTP_JSON_BODY_BYTES: usize = 1024 * 1024;
/// Cap on one in-flight exec stream line/event, applied while reading.
pub const MAX_EXEC_LINE_BYTES: usize = 1024 * 1024;
/// Absolute cap on exec response wire bytes per command.
pub const MAX_EXEC_WIRE_BYTES: usize = 64 * 1024 * 1024;
/// Maximum redirect hops followed per logical request.
const MAX_REDIRECT_HOPS: u8 = 5;
/// Cap on one chunk-size or trailer line inside a chunked body.
const MAX_CHUNK_SIZE_LINE_BYTES: usize = 8 * 1024;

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
        SandboxError {
            code,
            message: message.into(),
        }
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
#[derive(Clone, PartialEq, Eq)]
pub struct OpenSandboxConfig {
    /// Base URL, e.g. `http://127.0.0.1:18099` (no trailing path).
    pub endpoint: String,
    /// Optional API key, sent as `OPEN-SANDBOX-API-KEY` (the
    /// header the 1.3.1 server requires) plus the legacy
    /// `X-API-Key`, when present.
    pub api_key: Option<String>,
    /// Diagnostics backend this deployment must report (AC5);
    /// anything else is an incompatible runtime, refused up front.
    pub expected_backend: String,
    /// Per-request socket timeout for lifecycle calls.
    pub request_timeout: Duration,
}

/// Manual `Debug`: the API key is a credential and is never printed
/// (SAI-196 AC1 — sensitive Debug output suppressed).
impl fmt::Debug for OpenSandboxConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OpenSandboxConfig")
            .field("endpoint", &self.endpoint)
            .field("api_key", &self.api_key.as_ref().map(|_| "[REDACTED]"))
            .field("expected_backend", &self.expected_backend)
            .field("request_timeout", &self.request_timeout)
            .finish()
    }
}

impl OpenSandboxConfig {
    /// Build from the operator environment. An unset endpoint is the
    /// precise [`SandboxError::not_run`] diagnosis (AC4): the caller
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
            Some((h, p)) if !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()) => h.to_string(),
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
        let canonical =
            serde_json::to_string(self).expect("recipe serialization cannot fail for plain data");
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
    if hex.len() != 64
        || !hex
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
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
    let policy = body
        .get("policy")
        .ok_or_else(|| missing("missing policy object"))?;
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
    // Recognized policy mode for this stance (SAI-203): the
    // deny-all sidecar reports `deny_all`; anything else is an
    // unrecognized mode and proves nothing here.
    if body.get("mode").and_then(Value::as_str) != Some("deny_all") {
        return Err(missing(
            "read-back mode is not the recognized deny_all mode",
        ));
    }
    // Effective-control requirement (AC2/AC3): a DNS-only sidecar
    // (`enforcementMode:"dns"`) filters names but lets raw-IP TCP
    // straight through — verified live 2026-12-22 on a dns-mode
    // deployment (direct-IP connect succeeded in 0.01s under
    // deny-all, explicit IP deny rules included). Packet-level
    // enforcement is therefore required before any guest code
    // runs. SAI-203: enforcement is proven by recognized
    // `+`-joined tokens (`dns`, `nft` — every token recognized,
    // the `nft` token present), never by a substring: `foonft`
    // or `dnsnft` contain the letters but are not modes this
    // build recognizes.
    let enforcement = body
        .get("enforcementMode")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let tokens = crate::discovery::recognized_enforcement_tokens(enforcement);
    if !tokens
        .as_ref()
        .is_some_and(|tokens| tokens.iter().any(|token| token == "nft"))
    {
        return Err(missing(
            "enforcementMode carries no recognized nft packet enforcement \
             (DNS-only or unrecognized mode); direct-IP egress is not controlled",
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
/// `defaultAction:"deny"`, the recognized `enforcing` policy
/// mode with recognized enforcement tokens (SAI-203), and
/// exactly one egress rule — `allow` to `target_ip` (or its
/// `/32`/`/128` form) at exactly `port`. Pure, so the admission
/// rule is unit testable offline; any wider or different rule
/// set fails closed. Target and port are strict (SAI-203): the
/// requested target must parse as an IP literal and be named
/// exactly (a hostname target is not the requested policy),
/// and the rule must admit exactly one integer port in
/// `1..=65535`, equal to the requested one — strings, floats,
/// duplicates and wider sets are all denied. On the deployed
/// sidecar `enforcementMode` reads `dns` for this stance even
/// though packet-level behaviour (other ports refused,
/// unlisted destinations dropped) is enforced — the structural
/// proof here is the exact rule set under recognized modes,
/// and the live Code Mode tests exercise the packet behaviour
/// directly against the disposable host.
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
    // Recognized modes for this stance (SAI-203): policy mode
    // `enforcing` and enforcement tokens drawn only from the
    // recognized vocabulary. An unrecognized string — however
    // reassuring its substrings — proves nothing.
    if body.get("mode").and_then(Value::as_str) != Some("enforcing") {
        return Err(missing(
            "read-back mode is not the recognized enforcing mode",
        ));
    }
    let enforcement = body
        .get("enforcementMode")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if crate::discovery::recognized_enforcement_tokens(enforcement).is_none() {
        return Err(missing(
            "read-back enforcementMode is not a recognized mode",
        ));
    }
    // Strict requested policy (SAI-203): a non-IP target or a
    // zero port can never be the requested broker policy, so
    // no read-back matches it.
    let requested_ip: std::net::IpAddr = target_ip
        .parse()
        .map_err(|_| missing("requested broker target is not an IP literal"))?;
    if port == 0 {
        return Err(missing("requested broker port is zero"));
    }
    let policy = body
        .get("policy")
        .ok_or_else(|| missing("missing policy object"))?;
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
    let target = rule
        .get("target")
        .and_then(Value::as_str)
        .unwrap_or_default();
    // The rule must name exactly the requested IP, optionally
    // in host-route CIDR form (`/32` for IPv4, `/128` for
    // IPv6); a wider prefix or a hostname is a different policy.
    let (bare, prefix_ok) = match target.split_once('/') {
        Some((bare, prefix)) => {
            let expected = if requested_ip.is_ipv4() { "32" } else { "128" };
            (bare, prefix == expected)
        }
        None => (target, true),
    };
    let rule_ip: Option<std::net::IpAddr> = bare.parse().ok();
    if !prefix_ok || rule_ip != Some(requested_ip) {
        return Err(missing("the single egress rule names a different target"));
    }
    // Exactly one integer port, the requested one: strings,
    // floats, duplicates, zero and out-of-range values deny.
    let ports = rule
        .get("ports")
        .and_then(Value::as_array)
        .ok_or_else(|| missing("the single egress rule carries no ports array"))?;
    let single_port = (ports.len() == 1)
        .then(|| ports.first().and_then(Value::as_u64))
        .flatten();
    if single_port != Some(u64::from(port)) || !(1..=65535).contains(&u64::from(port)) {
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

/// Evidence of one real disposable-host verification
/// (SAI-203): a session was created under the requested stance
/// (which admits only on a proven policy read-back), then
/// terminated with confirmed cleanup. This — never an
/// enforcement string, a configured endpoint or a local
/// preview — is what the discovery projection's `verified`
/// rung requires. Without a reachable authorized host there
/// is no evidence: verification returns the precise
/// [`SandboxError::not_run`] diagnosis and offline recipes
/// remain available exactly as before.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedIsolationProfile {
    /// Endpoint the disposable host was verified against.
    pub endpoint: String,
    /// Guest image pinned by digest in the verified recipe.
    pub image_by_digest: String,
    /// Recipe selection digest that was admitted.
    pub recipe_digest: String,
    /// The stance that was verified.
    pub stance: NetworkStance,
    /// Read-back policy mode under recognized-mode admission.
    pub policy_mode: String,
    /// Read-back enforcement mode under recognized-token admission.
    pub enforcement_mode: String,
    /// Diagnostics backend type reported by the host.
    pub backend_type: String,
    /// Real server session id of the verification session.
    pub session_id: String,
    /// Verification time, seconds since the Unix epoch.
    pub verified_unix_secs: u64,
}

/// Verify one pinned profile against the disposable authorized
/// host (SAI-203): create a real session under `recipe` (the
/// create path admits only on the strict read-back for the
/// requested stance), terminate it, and return the evidence
/// only when cleanup is confirmed gone. No endpoint configured
/// or reachable is [`SandboxError::not_run`]; an unconfirmed
/// cleanup is an error, never verified evidence. The guest
/// runs no code beyond the recipe's own argv (callers pass the
/// inert tail recipe), and nothing is installed or persisted.
pub fn verify_disposable_profile(
    config: &OpenSandboxConfig,
    recipe: &PinnedRecipe,
) -> Result<VerifiedIsolationProfile, SandboxError> {
    let digest = recipe.selection_digest();
    // The profile is proven at create (admission) and never
    // executes guest code: terminate is the only session use.
    let session = SandboxSession::create(config, recipe, &digest)?;
    let record = session.terminate();
    if record.cleanup != CleanupState::Confirmed {
        return Err(SandboxError::new(
            SANDBOX_MISSING_NETWORK_CONTROL,
            format!(
                "verification session {} cleanup was not confirmed; \
                 refusing to record unverified evidence",
                record.session_id
            ),
        ));
    }
    let verified_unix_secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs())
        .unwrap_or(0);
    Ok(VerifiedIsolationProfile {
        endpoint: config.endpoint.clone(),
        image_by_digest: recipe.image_by_digest.clone(),
        recipe_digest: digest,
        stance: recipe.network.clone(),
        policy_mode: record.isolation.policy_mode.clone(),
        enforcement_mode: record.isolation.enforcement_mode.clone(),
        backend_type: record.isolation.backend_type.clone(),
        session_id: record.session_id.clone(),
        verified_unix_secs,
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
    /// Raw HTTP wire bytes read for the exec response, head and
    /// framing included (SAI-196: counted while streaming). When
    /// parsed from memory via [`parse_execution_stream`] this equals
    /// `decoded_body_bytes_total`.
    pub wire_bytes_total: u64,
    /// Decoded exec-stream body bytes consumed while streaming,
    /// including bytes discarded past the caps.
    pub decoded_body_bytes_total: u64,
    /// True when the wire cap stopped the read before the stream
    /// ended (the parsed events are then a declared prefix, and
    /// `exit_code` is `None` unless `execution_complete` arrived).
    pub wire_truncated: bool,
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
// Minimal HTTP/1.1 client (std only), hardened in SAI-196:
//
// - Admission per hop: every logical request is granted exactly one
//   origin (scheme + host + effective port, plain HTTP to a loopback
//   host — the only transport this adapter speaks). Each redirect
//   hop is resolved against that grant and refused *before*
//   connecting when it leaves it
//   ([`SANDBOX_UNAPPROVED_REDIRECT`]), so API keys, request bodies
//   and exec headers can never be forwarded outside the grant.
//   Same-origin hops keep the legitimate local-proxy behaviour:
//   307/308 preserve method and body, 301/302 are followed for GET,
//   303 converts to GET. Relative redirects resolve same-origin.
// - Streaming caps: the response head is capped at
//   [`MAX_HTTP_HEADER_BYTES`] while it is read; decoded JSON bodies
//   are capped at [`MAX_HTTP_JSON_BODY_BYTES`] while they stream;
//   guest exec streams are parsed incrementally (per-stream output
//   caps, per-line cap, wire cap) counting discarded bytes instead
//   of buffering the raw response. One absolute deadline spans
//   connect, every redirect hop and the body read. No socket is
//   ever drained with an unbounded read any more.
// ---------------------------------------------------------------------

/// Replace every occurrence of each secret in `text` with a redaction
/// marker. Applied to server/exec bodies before they are interpolated
/// into error values or records (SAI-196 AC1).
fn scrub_text(text: &str, secrets: &[String]) -> String {
    let mut out = text.to_string();
    for secret in secrets {
        if !secret.is_empty() {
            out = out.replace(secret.as_str(), "[REDACTED]");
        }
    }
    out
}

/// The single origin granted to one logical request: scheme, host
/// (lowercased, brackets stripped for IPv6) and effective port.
/// Redirect hops must prove equality with this grant (SAI-196 AC1).
#[derive(Debug, Clone, PartialEq, Eq)]
struct Origin {
    scheme: String,
    host: String,
    port: u16,
}

impl Origin {
    /// Parse `host[:port]` / `[v6][:port]` for `scheme` into an
    /// effective origin. Userinfo (`user@host`), whitespace/control
    /// characters, empty hosts, bad ports and unbracketed multi-colon
    /// authorities are refused: a credential-bearing authority is a
    /// different credential context, never the granted one.
    fn from_authority(scheme: &str, authority: &str) -> Result<Origin, SandboxError> {
        let (host, port) = parse_authority(scheme, authority)?;
        Ok(Origin {
            scheme: scheme.to_ascii_lowercase(),
            host,
            port,
        })
    }

    /// `host:port` authority string for connect/Host headers.
    fn authority(&self) -> String {
        if self.host.contains(':') {
            format!("[{}]:{}", self.host, self.port)
        } else {
            format!("{}:{}", self.host, self.port)
        }
    }
}

fn parse_port(raw: &str, authority: &str) -> Result<u16, SandboxError> {
    let refuse = |why: String| SandboxError::new(SANDBOX_UNAPPROVED_REDIRECT, why);
    if raw.is_empty() || !raw.bytes().all(|b| b.is_ascii_digit()) {
        return Err(refuse(format!(
            "authority {authority:?} carries a non-numeric port"
        )));
    }
    let port: u16 = raw.parse().map_err(|_| {
        refuse(format!(
            "authority {authority:?} carries an out-of-range port"
        ))
    })?;
    if port == 0 {
        return Err(refuse(format!("authority {authority:?} carries port 0")));
    }
    Ok(port)
}

fn parse_authority(scheme: &str, authority: &str) -> Result<(String, u16), SandboxError> {
    let refuse = |why: String| SandboxError::new(SANDBOX_UNAPPROVED_REDIRECT, why);
    if authority.is_empty()
        || authority
            .chars()
            .any(|c| c.is_whitespace() || c.is_control())
    {
        return Err(refuse(format!("malformed authority {authority:?}")));
    }
    if authority.contains('@') {
        return Err(refuse(
            "authority carries userinfo; refusing a credential-bearing target".to_string(),
        ));
    }
    let default_port = if scheme.eq_ignore_ascii_case("https") {
        443
    } else {
        80
    };
    if let Some(rest) = authority.strip_prefix('[') {
        let end = rest.find(']').ok_or_else(|| {
            refuse(format!(
                "authority {authority:?} has an unclosed IPv6 bracket"
            ))
        })?;
        let host = rest[..end].to_ascii_lowercase();
        if host.is_empty() {
            return Err(refuse(format!("authority {authority:?} has an empty host")));
        }
        let tail = &rest[end + 1..];
        let port = if tail.is_empty() {
            default_port
        } else if let Some(raw) = tail.strip_prefix(':') {
            parse_port(raw, authority)?
        } else {
            return Err(refuse(format!("malformed authority {authority:?}")));
        };
        return Ok((host, port));
    }
    if authority.matches(':').count() > 1 {
        return Err(refuse(format!(
            "authority {authority:?} is an unbracketed IPv6 literal; refusing to guess its port"
        )));
    }
    match authority.split_once(':') {
        Some((host, raw)) => {
            if host.is_empty() {
                return Err(refuse(format!("authority {authority:?} has an empty host")));
            }
            Ok((host.to_ascii_lowercase(), parse_port(raw, authority)?))
        }
        None => Ok((authority.to_ascii_lowercase(), default_port)),
    }
}

/// Split `authority[/path][?query][#fragment]` into authority and the
/// path-and-query to send (`/` when absent). Fragments are dropped:
/// they are never sent on the wire.
fn split_authority_path(rest: &str) -> (&str, String) {
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..end];
    let tail = &rest[end..];
    let path = if let Some(stripped) = tail.strip_prefix('#') {
        let _ = stripped;
        "/".to_string()
    } else if tail.starts_with('?') {
        format!("/{tail}")
    } else if tail.is_empty() {
        "/".to_string()
    } else {
        tail.to_string()
    };
    (authority, path)
}

/// Resolve a `Location` header against the granted origin *and*
/// the current path. Absolute and scheme-relative targets must
/// prove the exact granted origin (scheme, host, effective port);
/// relative targets stay same-origin by construction. Anything
/// else is [`SANDBOX_UNAPPROVED_REDIRECT`], raised before any
/// connection for the next hop is attempted (SAI-196 AC1).
fn resolve_redirect(
    grant: &Origin,
    current_path: &str,
    location: &str,
) -> Result<(Origin, String), SandboxError> {
    let refuse = |why: String| SandboxError::new(SANDBOX_UNAPPROVED_REDIRECT, why);
    let loc_raw = location.trim();
    if loc_raw.is_empty()
        || loc_raw
            .chars()
            .any(|c| c.is_whitespace() || c.is_control() || c == '\\')
    {
        return Err(refuse(format!("malformed redirect location {location:?}")));
    }
    let loc = loc_raw.split('#').next().unwrap_or("");
    if let Some((scheme, rest)) = loc.split_once("://") {
        if !scheme.eq_ignore_ascii_case(&grant.scheme) {
            return Err(refuse(format!(
                "redirect scheme {scheme:?} leaves the granted {} origin; refusing to follow",
                grant.scheme
            )));
        }
        let (authority, path) = split_authority_path(rest);
        let origin = Origin::from_authority(&grant.scheme, authority)?;
        if origin != *grant {
            return Err(refuse(format!(
                "redirect to {authority:?} leaves the approved origin {} \
                 (scheme, host and port must match at every hop); refusing before connecting",
                grant.authority()
            )));
        }
        return Ok((origin, path));
    }
    if let Some(rest) = loc.strip_prefix("//") {
        let (authority, path) = split_authority_path(rest);
        let origin = Origin::from_authority(&grant.scheme, authority)?;
        if origin != *grant {
            return Err(refuse(format!(
                "scheme-relative redirect to {authority:?} leaves the approved \
                 origin {}; refusing before connecting",
                grant.authority()
            )));
        }
        return Ok((origin, path));
    }
    if loc.starts_with('/') {
        return Ok((grant.clone(), loc.to_string()));
    }
    if let Some(query) = loc.strip_prefix('?') {
        let base = current_path.split('?').next().unwrap_or("/");
        return Ok((grant.clone(), format!("{base}?{query}")));
    }
    // Bare relative path: merge into the current path's directory.
    // Still same-origin: only the path changes.
    let base_path = current_path.split('?').next().unwrap_or(current_path);
    let dir = match base_path.rfind('/') {
        Some(i) => &base_path[..=i],
        None => "/",
    };
    Ok((grant.clone(), format!("{dir}{loc}")))
}

/// Whether a redirect status may be followed for `method`, and
/// whether following converts the request to a bodiless GET.
struct RedirectAction {
    follow: bool,
    to_get: bool,
}

fn redirect_action(status: u16, method: &str) -> RedirectAction {
    let get_like = method == "GET" || method == "HEAD";
    match status {
        301 | 302 => RedirectAction {
            follow: get_like,
            to_get: false,
        },
        303 => RedirectAction {
            follow: true,
            to_get: !get_like,
        },
        307 | 308 => RedirectAction {
            follow: true,
            to_get: false,
        },
        _ => RedirectAction {
            follow: false,
            to_get: false,
        },
    }
}

fn is_redirect_status(status: u16) -> bool {
    matches!(status, 301 | 302 | 303 | 307 | 308)
}

#[derive(Debug)]
struct HttpResponse {
    status: u16,
    body: Vec<u8>,
}

/// Outcome of one logical request (all hops). Byte counters travel
/// on the handler's reader/sink, which is where they are consumed.
struct ExecuteOutcome {
    status: u16,
}

/// What happens when the socket wire cap is exceeded while reading:
/// fail the request (JSON paths) or stop gracefully and declare the
/// truncation (guest exec streams, whose partial output is data).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WireAction {
    Error,
    Truncate,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum BodyMode {
    ContentLength {
        remaining: u64,
    },
    Chunked,
    /// No length framing: the body ends at connection close. Still
    /// bounded — by the sink cap / wire cap and the deadline.
    Close,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ChunkState {
    Size,
    Data { remaining: usize },
    DataCrlf,
    Trailers,
    Done,
}

/// Streaming body reader: pulls raw socket bytes under an absolute
/// deadline and a wire cap, decodes Content-Length / chunked
/// framing incrementally, and hands decoded slices to the caller's
/// sink. Memory stays bounded by the caller's sink plus one socket
/// buffer, however large the wire body is (SAI-196 AC2).
struct BodyReader<'a> {
    stream: &'a mut TcpStream,
    authority: String,
    deadline: Instant,
    buf: Vec<u8>,
    pos: usize,
    mode: BodyMode,
    chunk_state: ChunkState,
    wire_limit: u64,
    wire_action: WireAction,
    wire_bytes: u64,
    decoded_bytes: u64,
    wire_truncated: bool,
    eof: bool,
}

impl<'a> BodyReader<'a> {
    #[allow(clippy::too_many_arguments)]
    fn new(
        stream: &'a mut TcpStream,
        authority: String,
        deadline: Instant,
        leftover: Vec<u8>,
        wire_bytes_so_far: u64,
        mode: BodyMode,
        wire_limit: u64,
        wire_action: WireAction,
        wire_truncated: bool,
    ) -> BodyReader<'a> {
        BodyReader {
            stream,
            authority,
            deadline,
            buf: leftover,
            pos: 0,
            mode,
            chunk_state: ChunkState::Size,
            wire_limit,
            wire_action,
            wire_bytes: wire_bytes_so_far,
            decoded_bytes: 0,
            wire_truncated,
            eof: wire_truncated,
        }
    }

    fn time_left(&self) -> Result<Duration, SandboxError> {
        self.deadline
            .checked_duration_since(Instant::now())
            .filter(|d| !d.is_zero())
            .ok_or_else(|| {
                SandboxError::new(
                    SANDBOX_TRANSPORT,
                    format!(
                        "absolute deadline exceeded while reading from {}",
                        self.authority
                    ),
                )
            })
    }

    /// Pull one raw socket read into the buffer. `Ok(false)` is EOF
    /// (or a graceful wire-cap stop). Every read is bounded by the
    /// time remaining until the one absolute deadline, so a peer
    /// that trickles forever still fails at the deadline.
    fn fill(&mut self) -> Result<bool, SandboxError> {
        if self.eof {
            return Ok(false);
        }
        if self.pos > 0 {
            self.buf.drain(..self.pos);
            self.pos = 0;
        }
        let remaining = self.time_left()?;
        self.stream.set_read_timeout(Some(remaining)).ok();
        let mut chunk = [0u8; 16 * 1024];
        match self.stream.read(&mut chunk) {
            Ok(0) => {
                self.eof = true;
                Ok(false)
            }
            Ok(n) => {
                let mut take = n;
                if self.wire_bytes + n as u64 > self.wire_limit {
                    take = self.wire_limit.saturating_sub(self.wire_bytes) as usize;
                    self.wire_truncated = true;
                    if self.wire_action == WireAction::Error {
                        return Err(SandboxError::new(
                            SANDBOX_TRANSPORT,
                            format!(
                                "response wire size exceeds {} byte limit from {}",
                                self.wire_limit, self.authority
                            ),
                        ));
                    }
                }
                self.wire_bytes += take as u64;
                self.buf.extend_from_slice(&chunk[..take]);
                if self.wire_truncated {
                    self.eof = true;
                }
                Ok(true)
            }
            Err(e)
                if e.kind() == std::io::ErrorKind::WouldBlock
                    || e.kind() == std::io::ErrorKind::TimedOut =>
            {
                Err(SandboxError::new(
                    SANDBOX_TRANSPORT,
                    format!(
                        "absolute deadline exceeded while reading from {}",
                        self.authority
                    ),
                ))
            }
            Err(e) => Err(SandboxError::new(
                SANDBOX_TRANSPORT,
                format!("read from {} failed: {e}", self.authority),
            )),
        }
    }

    fn unexpected_eof(&self) -> SandboxError {
        SandboxError::new(
            SANDBOX_TRANSPORT,
            format!(
                "connection from {} closed before the response body completed",
                self.authority
            ),
        )
    }

    /// Next decoded body slice, or `None` at a clean end of body.
    /// The slice borrows this reader and is only valid until the
    /// next call; sinks copy what they keep — which is the point:
    /// retention is the sink's capped decision, not the wire's.
    fn next_decoded(&mut self) -> Result<Option<&[u8]>, SandboxError> {
        enum Step {
            Emit(usize),
            Consumed,
            NeedMore,
        }
        loop {
            if let BodyMode::ContentLength { remaining: 0 } = &self.mode {
                return Ok(None);
            }
            if matches!(self.mode, BodyMode::Chunked) && self.chunk_state == ChunkState::Done {
                return Ok(None);
            }
            let avail = self.buf.len() - self.pos;
            let step = match &mut self.mode {
                BodyMode::ContentLength { remaining } => {
                    if avail == 0 {
                        Step::NeedMore
                    } else {
                        let n = (*remaining as usize).min(avail);
                        *remaining -= n as u64;
                        Step::Emit(n)
                    }
                }
                BodyMode::Close => {
                    if avail == 0 {
                        Step::NeedMore
                    } else {
                        Step::Emit(avail)
                    }
                }
                BodyMode::Chunked => match &mut self.chunk_state {
                    ChunkState::Size => match find_crlf(&self.buf[self.pos..]) {
                        Some(idx) => {
                            if idx > MAX_CHUNK_SIZE_LINE_BYTES {
                                return Err(SandboxError::new(
                                    SANDBOX_TRANSPORT,
                                    format!(
                                        "chunk size line exceeds {} bytes from {}",
                                        MAX_CHUNK_SIZE_LINE_BYTES, self.authority
                                    ),
                                ));
                            }
                            let raw = String::from_utf8_lossy(&self.buf[self.pos..self.pos + idx])
                                .to_string();
                            let size = usize::from_str_radix(
                                raw.trim().split(';').next().unwrap_or(""),
                                16,
                            )
                            .map_err(|_| {
                                SandboxError::new(
                                    SANDBOX_TRANSPORT,
                                    format!(
                                        "malformed chunk size {raw:.40} from {}",
                                        self.authority
                                    ),
                                )
                            })?;
                            self.pos += idx + 2;
                            self.chunk_state = if size == 0 {
                                ChunkState::Trailers
                            } else {
                                ChunkState::Data { remaining: size }
                            };
                            Step::Consumed
                        }
                        None => {
                            if avail > MAX_CHUNK_SIZE_LINE_BYTES {
                                return Err(SandboxError::new(
                                    SANDBOX_TRANSPORT,
                                    format!(
                                        "chunk size line exceeds {} bytes from {}",
                                        MAX_CHUNK_SIZE_LINE_BYTES, self.authority
                                    ),
                                ));
                            }
                            Step::NeedMore
                        }
                    },
                    ChunkState::Data { remaining } => {
                        if avail == 0 {
                            Step::NeedMore
                        } else {
                            let n = (*remaining).min(avail);
                            *remaining -= n;
                            if *remaining == 0 {
                                self.chunk_state = ChunkState::DataCrlf;
                            }
                            Step::Emit(n)
                        }
                    }
                    ChunkState::DataCrlf => {
                        if avail >= 2 {
                            if &self.buf[self.pos..self.pos + 2] != b"\r\n" {
                                return Err(SandboxError::new(
                                    SANDBOX_TRANSPORT,
                                    format!("malformed chunk terminator from {}", self.authority),
                                ));
                            }
                            self.pos += 2;
                            self.chunk_state = ChunkState::Size;
                            Step::Consumed
                        } else {
                            Step::NeedMore
                        }
                    }
                    ChunkState::Trailers => match find_crlf(&self.buf[self.pos..]) {
                        Some(0) => {
                            self.pos += 2;
                            self.chunk_state = ChunkState::Done;
                            Step::Consumed
                        }
                        Some(idx) => {
                            if idx > MAX_CHUNK_SIZE_LINE_BYTES {
                                return Err(SandboxError::new(
                                    SANDBOX_TRANSPORT,
                                    format!(
                                        "chunk trailer line exceeds {} bytes from {}",
                                        MAX_CHUNK_SIZE_LINE_BYTES, self.authority
                                    ),
                                ));
                            }
                            self.pos += idx + 2;
                            Step::Consumed
                        }
                        None => {
                            if avail > MAX_CHUNK_SIZE_LINE_BYTES {
                                return Err(SandboxError::new(
                                    SANDBOX_TRANSPORT,
                                    format!(
                                        "chunk trailer line exceeds {} bytes from {}",
                                        MAX_CHUNK_SIZE_LINE_BYTES, self.authority
                                    ),
                                ));
                            }
                            Step::NeedMore
                        }
                    },
                    ChunkState::Done => Step::Consumed,
                },
            };
            match step {
                Step::Emit(n) => {
                    let start = self.pos;
                    self.pos += n;
                    self.decoded_bytes += n as u64;
                    return Ok(Some(&self.buf[start..start + n]));
                }
                Step::Consumed => continue,
                Step::NeedMore => {
                    if !self.fill()? {
                        // A wire-cap stop is a declared truncation,
                        // not a framing error: the sink keeps the
                        // prefix it already parsed.
                        if self.wire_truncated {
                            if self.wire_action == WireAction::Error {
                                return Err(SandboxError::new(
                                    SANDBOX_TRANSPORT,
                                    format!(
                                        "response wire size exceeds {} byte limit from {}",
                                        self.wire_limit, self.authority
                                    ),
                                ));
                            }
                            return Ok(None);
                        }
                        return match &self.mode {
                            BodyMode::Close => Ok(None),
                            BodyMode::ContentLength { remaining } if *remaining == 0 => Ok(None),
                            BodyMode::Chunked if self.chunk_state == ChunkState::Done => Ok(None),
                            _ => Err(self.unexpected_eof()),
                        };
                    }
                }
            }
        }
    }
}

fn find_crlf(haystack: &[u8]) -> Option<usize> {
    haystack.windows(2).position(|w| w == b"\r\n")
}

/// Pump decoded slices into `sink` until the body ends. The sink
/// owns retention policy (caps, counting, discarding); the reader
/// owns framing, wire counting and the deadline.
fn pump(
    reader: &mut BodyReader,
    sink: &mut dyn FnMut(&[u8]) -> Result<(), SandboxError>,
) -> Result<(), SandboxError> {
    loop {
        match reader.next_decoded()? {
            Some(chunk) => sink(chunk)?,
            None => return Ok(()),
        }
    }
}

/// Read and parse the response head under [`MAX_HTTP_HEADER_BYTES`]
/// and the absolute deadline. Returns status, headers, any body
/// bytes already read past the head, and total head wire bytes
/// (including that leftover, which the body reader inherits).
struct ResponseHead {
    status: u16,
    headers: BTreeMap<String, String>,
    leftover: Vec<u8>,
    wire_bytes: u64,
    truncated: bool,
}

fn read_head(
    stream: &mut TcpStream,
    authority: &str,
    deadline: Instant,
    wire_limit: u64,
) -> Result<ResponseHead, SandboxError> {
    let mut buf: Vec<u8> = Vec::new();
    let mut head_truncated = false;
    let split = loop {
        if let Some(pos) = find_head_end(&buf) {
            break pos;
        }
        if buf.len() > MAX_HTTP_HEADER_BYTES {
            return Err(SandboxError::new(
                SANDBOX_TRANSPORT,
                format!(
                    "response head from {authority} exceeds {} bytes; refusing to buffer it",
                    MAX_HTTP_HEADER_BYTES
                ),
            ));
        }
        let remaining = deadline
            .checked_duration_since(Instant::now())
            .filter(|d| !d.is_zero())
            .ok_or_else(|| {
                SandboxError::new(
                    SANDBOX_TRANSPORT,
                    format!("absolute deadline exceeded while reading from {authority}"),
                )
            })?;
        stream.set_read_timeout(Some(remaining)).ok();
        let mut chunk = [0u8; 8192];
        match stream.read(&mut chunk) {
            Ok(0) => {
                return Err(SandboxError::new(
                    SANDBOX_TRANSPORT,
                    format!(
                        "connection from {authority} closed before the response head completed"
                    ),
                ));
            }
            Ok(n) => {
                // The wire cap applies from the first byte: bytes
                // past it (arriving in the same socket read as the
                // head) are not buffered at all.
                let room = wire_limit.saturating_sub(buf.len() as u64) as usize;
                let take = n.min(room);
                if take < n {
                    head_truncated = true;
                }
                buf.extend_from_slice(&chunk[..take]);
                if head_truncated && find_head_end(&buf).is_none() {
                    // No complete head within the wire cap: there is
                    // no trustworthy framing to continue with.
                    return Err(SandboxError::new(
                        SANDBOX_TRANSPORT,
                        format!(
                            "response head from {authority} exceeds the {} byte wire limit",
                            wire_limit
                        ),
                    ));
                }
            }
            Err(e)
                if e.kind() == std::io::ErrorKind::WouldBlock
                    || e.kind() == std::io::ErrorKind::TimedOut =>
            {
                return Err(SandboxError::new(
                    SANDBOX_TRANSPORT,
                    format!("absolute deadline exceeded while reading from {authority}"),
                ));
            }
            Err(e) => {
                return Err(SandboxError::new(
                    SANDBOX_TRANSPORT,
                    format!("read from {authority} failed: {e}"),
                ));
            }
        }
    };
    let wire_so_far = buf.len() as u64;
    let head = String::from_utf8_lossy(&buf[..split]).to_string();
    let leftover = buf[split + 4..].to_vec();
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
    Ok(ResponseHead {
        status,
        headers,
        leftover,
        wire_bytes: wire_so_far,
        truncated: head_truncated,
    })
}

fn find_head_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4).position(|w| w == b"\r\n\r\n")
}

fn body_mode(
    headers: &BTreeMap<String, String>,
    authority: &str,
) -> Result<BodyMode, SandboxError> {
    if headers
        .get("transfer-encoding")
        .map(|v| v.to_ascii_lowercase().contains("chunked"))
        .unwrap_or(false)
    {
        return Ok(BodyMode::Chunked);
    }
    if let Some(raw) = headers.get("content-length") {
        let len: u64 = raw.trim().parse().map_err(|_| {
            SandboxError::new(
                SANDBOX_TRANSPORT,
                format!("malformed Content-Length {raw:.40} from {authority}"),
            )
        })?;
        return Ok(BodyMode::ContentLength { remaining: len });
    }
    Ok(BodyMode::Close)
}

struct HttpClient {
    api_key: Option<String>,
    timeout: Duration,
}

impl HttpClient {
    /// Redact this client's API key from any text that is about to
    /// be interpolated into an error value or record (SAI-196 AC1).
    fn scrub(&self, text: &str) -> String {
        match &self.api_key {
            Some(key) => scrub_text(text, std::slice::from_ref(key)),
            None => text.to_string(),
        }
    }

    /// Connect with the time left until the absolute deadline (and
    /// never more than the configured per-connection timeout).
    fn connect(&self, authority: &str, deadline: Instant) -> Result<TcpStream, SandboxError> {
        let addrs: Vec<std::net::SocketAddr> = authority
            .to_socket_addrs()
            .map_err(|e| {
                SandboxError::new(
                    SANDBOX_TRANSPORT,
                    format!("cannot resolve {authority}: {e}"),
                )
            })?
            .collect();
        let mut last_err: Option<std::io::Error> = None;
        for addr in addrs {
            let remaining = deadline
                .checked_duration_since(Instant::now())
                .filter(|d| !d.is_zero())
                .ok_or_else(|| {
                    SandboxError::new(
                        SANDBOX_TRANSPORT,
                        format!("absolute deadline exceeded before connecting to {authority}"),
                    )
                })?;
            match TcpStream::connect_timeout(&addr, remaining.min(self.timeout)) {
                Ok(stream) => return Ok(stream),
                Err(e) => last_err = Some(e),
            }
        }
        Err(SandboxError::new(
            SANDBOX_TRANSPORT,
            format!(
                "connect {authority} failed: {}",
                last_err
                    .map(|e| e.to_string())
                    .unwrap_or_else(|| "no address".into())
            ),
        ))
    }

    /// One logical request: grant = the origin of `authority`
    /// (plain HTTP, loopback only — refused before connecting
    /// otherwise). Redirect hops are revalidated against the grant
    /// before connecting; the absolute `deadline` bounds connect,
    /// every hop and the final body read. `handler` receives the
    /// final status plus a streaming [`BodyReader`]; redirect
    /// bodies are not read (each hop is a fresh `Connection:
    /// close` socket, dropped after its head).
    #[allow(clippy::too_many_arguments)]
    fn execute(
        &self,
        method: &str,
        authority: &str,
        path: &str,
        body: Option<&[u8]>,
        extra_headers: &[(&str, &str)],
        deadline: Instant,
        wire_limit: u64,
        wire_action: WireAction,
        handler: &mut dyn FnMut(u16, &mut BodyReader) -> Result<(), SandboxError>,
    ) -> Result<ExecuteOutcome, SandboxError> {
        if !path.starts_with('/') || path.chars().any(|c| c.is_whitespace() || c.is_control()) {
            return Err(SandboxError::new(
                SANDBOX_TRANSPORT,
                format!("malformed request path {path:.80}"),
            ));
        }
        let grant = Origin::from_authority("http", authority)?;
        if !is_loopback_host(&grant.host) {
            return Err(SandboxError::new(
                SANDBOX_UNPROTECTED_TRANSPORT,
                format!(
                    "refusing plain HTTP request to non-loopback origin {}; \
                     this adapter speaks no TLS",
                    grant.authority()
                ),
            ));
        }
        let mut cur_method = method.to_string();
        let mut cur_origin = grant.clone();
        let mut cur_path = path.to_string();
        let mut cur_body: Option<&[u8]> = body;
        let mut hops: u8 = 0;
        loop {
            let auth = cur_origin.authority();
            let mut stream = self.connect(&auth, deadline)?;
            let remaining = deadline
                .checked_duration_since(Instant::now())
                .filter(|d| !d.is_zero())
                .ok_or_else(|| {
                    SandboxError::new(
                        SANDBOX_TRANSPORT,
                        format!("absolute deadline exceeded before writing to {auth}"),
                    )
                })?;
            stream.set_write_timeout(Some(remaining)).ok();
            stream.set_read_timeout(Some(remaining)).ok();
            let mut head = format!(
                "{cur_method} {cur_path} HTTP/1.1\r\nHost: {auth}\r\nAccept: application/json\r\nConnection: close\r\n"
            );
            if let Some(key) = &self.api_key {
                // The 1.3.1 server authenticates only the
                // OPEN-SANDBOX-API-KEY header (SAI-256 live
                // guest: X-API-Key alone drew 401
                // MISSING_API_KEY); keep the legacy name too
                // for deployments that accept it.
                head.push_str(&format!("OPEN-SANDBOX-API-KEY: {key}\r\n"));
                head.push_str(&format!("X-API-Key: {key}\r\n"));
            }
            for (name, value) in extra_headers {
                head.push_str(&format!("{name}: {value}\r\n"));
            }
            if let Some(bytes) = cur_body {
                head.push_str(&format!(
                    "Content-Type: application/json\r\nContent-Length: {}\r\n",
                    bytes.len()
                ));
            }
            head.push_str("\r\n");
            stream
                .write_all(head.as_bytes())
                .and_then(|()| {
                    if let Some(bytes) = cur_body {
                        stream.write_all(bytes)
                    } else {
                        Ok(())
                    }
                })
                .map_err(|e| {
                    SandboxError::new(SANDBOX_TRANSPORT, format!("write to {auth} failed: {e}"))
                })?;
            let head = read_head(&mut stream, &auth, deadline, wire_limit)?;
            let status = head.status;
            if is_redirect_status(status)
                && let Some(location) = head.headers.get("location")
            {
                let action = redirect_action(status, &cur_method);
                if action.follow {
                    // Admission for this hop happens here, before
                    // any connection for the next hop exists.
                    let (next_origin, next_path) = resolve_redirect(&grant, &cur_path, location)?;
                    if hops >= MAX_REDIRECT_HOPS {
                        return Err(SandboxError::new(
                            SANDBOX_TRANSPORT,
                            format!(
                                "too many redirects (> {MAX_REDIRECT_HOPS}) from {}; \
                                     refusing to keep following",
                                grant.authority()
                            ),
                        ));
                    }
                    hops += 1;
                    if action.to_get {
                        cur_method = "GET".to_string();
                        cur_body = None;
                    }
                    cur_origin = next_origin;
                    cur_path = next_path;
                    continue;
                }
            }
            let mode = body_mode(&head.headers, &auth)?;
            let mut reader = BodyReader::new(
                &mut stream,
                auth,
                deadline,
                head.leftover,
                head.wire_bytes,
                mode,
                wire_limit,
                wire_action,
                head.truncated,
            );
            handler(status, &mut reader)?;
            return Ok(ExecuteOutcome { status });
        }
    }

    /// Buffered-body convenience over [`HttpClient::execute`] for
    /// small JSON replies: decoded body capped at
    /// [`MAX_HTTP_JSON_BODY_BYTES`] *while reading*, so an oversized
    /// reply aborts instead of being buffered first.
    fn request_with_deadline(
        &self,
        method: &str,
        authority: &str,
        path: &str,
        body: Option<&[u8]>,
        extra_headers: &[(&str, &str)],
        deadline: Instant,
    ) -> Result<HttpResponse, SandboxError> {
        let wire_limit = (MAX_HTTP_HEADER_BYTES + MAX_HTTP_JSON_BODY_BYTES + 64 * 1024) as u64;
        let mut body_out: Vec<u8> = Vec::new();
        let authority_for_err = authority.to_string();
        let outcome = self.execute(
            method,
            authority,
            path,
            body,
            extra_headers,
            deadline,
            wire_limit,
            WireAction::Error,
            &mut |_status, reader| {
                pump(reader, &mut |chunk| {
                    if body_out.len() + chunk.len() > MAX_HTTP_JSON_BODY_BYTES {
                        return Err(SandboxError::new(
                            SANDBOX_TRANSPORT,
                            format!(
                                "response decoded body exceeds {} byte limit from {}",
                                MAX_HTTP_JSON_BODY_BYTES, authority_for_err
                            ),
                        ));
                    }
                    body_out.extend_from_slice(chunk);
                    Ok(())
                })
            },
        )?;
        Ok(HttpResponse {
            status: outcome.status,
            body: body_out,
        })
    }

    fn request(
        &self,
        method: &str,
        authority: &str,
        path: &str,
        body: Option<&[u8]>,
        extra_headers: &[(&str, &str)],
    ) -> Result<HttpResponse, SandboxError> {
        self.request_with_deadline(
            method,
            authority,
            path,
            body,
            extra_headers,
            Instant::now() + self.timeout,
        )
    }

    fn json(
        &self,
        method: &str,
        authority: &str,
        path: &str,
        body: Option<&Value>,
    ) -> Result<(u16, Value), SandboxError> {
        self.json_with_deadline(method, authority, path, body, Instant::now() + self.timeout)
    }

    /// JSON over one absolute deadline (cleanup polling passes the
    /// shared cleanup deadline so no single poll can outlive it).
    fn json_with_deadline(
        &self,
        method: &str,
        authority: &str,
        path: &str,
        body: Option<&Value>,
        deadline: Instant,
    ) -> Result<(u16, Value), SandboxError> {
        let bytes = body.map(|v| serde_json::to_vec(v).expect("json body serializes"));
        let resp =
            self.request_with_deadline(method, authority, path, bytes.as_deref(), &[], deadline)?;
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

/// Incremental sink for execd JSON-lines/SSE streams: splits lines
/// as they arrive, caps each in-flight line at
/// [`MAX_EXEC_LINE_BYTES`] (an oversized line is counted as wire
/// bytes, flagged truncated, and discarded without buffering —
/// parsing resumes at the next line), and bounds each guest stream
/// at the recipe cap while counting every parsed byte (SAI-196 AC2).
struct ExecStreamSink {
    exec: BoundedExecution,
    line: Vec<u8>,
    discard_line: bool,
    cap: usize,
}

impl ExecStreamSink {
    fn new(cap: usize) -> Self {
        ExecStreamSink {
            exec: BoundedExecution::default(),
            line: Vec::new(),
            discard_line: false,
            cap,
        }
    }

    fn push(&mut self, bytes: &[u8]) {
        self.exec.decoded_body_bytes_total += bytes.len() as u64;
        let mut rest = bytes;
        while let Some(nl) = rest.iter().position(|b| *b == b'\n') {
            self.push_segment(&rest[..nl]);
            self.end_line();
            rest = &rest[nl + 1..];
        }
        self.push_segment(rest);
    }

    fn push_segment(&mut self, segment: &[u8]) {
        if self.discard_line {
            return;
        }
        if self.line.len() + segment.len() > MAX_EXEC_LINE_BYTES {
            self.discard_line = true;
            self.line.clear();
            self.exec.truncated = true;
            return;
        }
        self.line.extend_from_slice(segment);
    }

    fn end_line(&mut self) {
        if self.discard_line {
            self.discard_line = false;
            self.line.clear();
            return;
        }
        let line = std::mem::take(&mut self.line);
        self.process_line(&line);
    }

    fn finish(mut self) -> BoundedExecution {
        if self.discard_line {
            self.exec.truncated = true;
        } else if !self.line.is_empty() {
            let line = std::mem::take(&mut self.line);
            self.process_line(&line);
        }
        self.exec
    }

    fn process_line(&mut self, raw: &[u8]) {
        let text = String::from_utf8_lossy(raw);
        let line = text.trim();
        let line = line.strip_prefix("data:").map(|s| s.trim()).unwrap_or(line);
        if line.is_empty() {
            return;
        }
        let Ok(event) = serde_json::from_str::<Value>(line) else {
            return;
        };
        match event.get("type").and_then(Value::as_str) {
            Some("init") => {
                if let Some(id) = event
                    .get("text")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                {
                    self.exec.execution_id = Some(id.to_string());
                }
            }
            Some("stdout") => {
                let chunk = event
                    .get("text")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                self.exec.stdout_bytes_total += chunk.len() as u64;
                append_bounded(
                    &mut self.exec.stdout,
                    chunk,
                    self.cap,
                    &mut self.exec.truncated,
                );
            }
            Some("stderr") => {
                let chunk = event
                    .get("text")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                self.exec.stderr_bytes_total += chunk.len() as u64;
                append_bounded(
                    &mut self.exec.stderr,
                    chunk,
                    self.cap,
                    &mut self.exec.truncated,
                );
            }
            Some("execution_complete") => {
                self.exec.exit_code = event.get("exit_code").and_then(Value::as_i64);
                self.exec.execution_time_ms = event.get("execution_time").and_then(Value::as_u64);
            }
            _ => {}
        }
    }
}

/// Parse one execd execution stream (JSON-lines events, optionally
/// `data:`-prefixed SSE) into bounded candidate data. Pure, so the
/// bounding rule is unit testable offline. Socket-fed callers use
/// the same sink incrementally (see `exec_command`), so memory is
/// bounded by the caps, never by the wire size.
pub fn parse_execution_stream(body: &[u8], max_output_bytes: usize) -> BoundedExecution {
    let mut sink = ExecStreamSink::new(max_output_bytes);
    sink.push(body);
    let mut exec = sink.finish();
    // Parsed from memory: there is no socket wire to count apart.
    exec.wire_bytes_total = exec.decoded_body_bytes_total;
    exec
}

/// Wire cap for one exec response: generous headroom over the
/// maximum storable guest output (JSON/SSE framing overhead), with
/// an absolute ceiling no recipe can raise past.
fn exec_wire_limit(max_output_bytes: usize) -> u64 {
    let computed = (max_output_bytes as u64)
        .saturating_mul(8)
        .saturating_add(4 * 1024 * 1024);
    computed.clamp(1024 * 1024, MAX_EXEC_WIRE_BYTES as u64)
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
            format!(
                "blake3-{}",
                &expected_recipe_digest[..40.min(expected_recipe_digest.len())]
            ),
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
        let (status, created) =
            client.json("POST", &authority, "/v1/sandboxes", Some(&create_body))?;
        let cold_start = cold.elapsed();
        if status != 202 && status != 201 {
            return Err(SandboxError::new(
                SANDBOX_SERVER_REJECTED,
                format!(
                    "POST /v1/sandboxes returned {status}: {}",
                    client.scrub(&format!("{created:.300}"))
                ),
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
                format!(
                    "create response carried no id: {}",
                    client.scrub(&format!("{created:.200}"))
                ),
            ));
        }
        // From here on, refusal must still clean up (AC4).
        let admitted = admit_allocated(&client, &authority, &session_id, config, recipe);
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
                    isolation
                        .backend_identifiers
                        .insert(k.clone(), s.to_string());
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
            SandboxError::new(SANDBOX_TRANSPORT, "background run returned no execution id")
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
        let resp = self
            .client
            .request("DELETE", &self.execd_authority, &path, None, &headers)?;
        if resp.status == 200 || resp.status == 204 {
            Ok(())
        } else {
            // Response excerpts in errors are secret-scrubbed: a
            // hostile/compromised execd must not be able to bounce
            // the API key or exec headers back into our records.
            let mut secrets: Vec<String> =
                self.execd_headers.iter().map(|(_, v)| v.clone()).collect();
            if let Some(key) = &self.config.api_key {
                secrets.push(key.clone());
            }
            let excerpt = scrub_text(&String::from_utf8_lossy(&resp.body), &secrets);
            let excerpt: String = excerpt.chars().take(300).collect();
            Err(SandboxError::new(
                SANDBOX_SERVER_REJECTED,
                format!(
                    "interrupt {execution_id} returned {}: {}",
                    resp.status, excerpt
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
        // One absolute deadline must cover the execd-enforced
        // command timeout plus margin, whatever the lifecycle
        // timeout is — across connect, any redirect hops and the
        // whole streamed body (SAI-196 AC2). The guest stream is
        // parsed incrementally under its caps; the raw response is
        // never buffered whole.
        let deadline = Instant::now()
            + Duration::from_millis(self.recipe.command_timeout_ms as u64 + 30_000)
                .max(self.client.timeout);
        let cap = self.recipe.max_output_bytes;
        let wire_limit = exec_wire_limit(cap);
        // Secrets that must never bounce back through error values.
        let mut secrets: Vec<String> = self.execd_headers.iter().map(|(_, v)| v.clone()).collect();
        if let Some(key) = &self.client.api_key {
            secrets.push(key.clone());
        }
        let mut slot: Option<Result<BoundedExecution, SandboxError>> = None;
        let accept_headers = headers_with_accept(&headers);
        self.client.execute(
            "POST",
            &self.execd_authority,
            &path,
            Some(&bytes),
            &accept_headers,
            deadline,
            wire_limit,
            WireAction::Truncate,
            &mut |status, reader| {
                if status == 200 {
                    let mut sink = ExecStreamSink::new(cap);
                    pump(reader, &mut |chunk| {
                        sink.push(chunk);
                        Ok(())
                    })?;
                    let mut exec = sink.finish();
                    exec.wire_bytes_total = reader.wire_bytes;
                    exec.decoded_body_bytes_total = reader.decoded_bytes;
                    if reader.wire_truncated {
                        exec.wire_truncated = true;
                        exec.truncated = true;
                    }
                    slot = Some(Ok(exec));
                } else {
                    // Bounded excerpt for the error, secret-scrubbed;
                    // the rest of the body is counted and discarded.
                    let mut excerpt: Vec<u8> = Vec::new();
                    pump(reader, &mut |chunk| {
                        if excerpt.len() < 8192 {
                            let room = 8192 - excerpt.len();
                            excerpt.extend_from_slice(&chunk[..room.min(chunk.len())]);
                        }
                        Ok(())
                    })?;
                    let text = scrub_text(&String::from_utf8_lossy(&excerpt), &secrets);
                    let text: String = text.chars().take(300).collect();
                    slot = Some(Err(SandboxError::new(
                        SANDBOX_SERVER_REJECTED,
                        format!("POST {path} returned {status}: {text}"),
                    )));
                }
                Ok(())
            },
        )?;
        slot.unwrap_or_else(|| {
            Err(SandboxError::new(
                SANDBOX_TRANSPORT,
                "exec request produced no response",
            ))
        })
    }

    /// Terminate the session and confirm cleanup (AC4): DELETE,
    /// then poll GET until 404 or the confirm window expires. A
    /// lost confirmation leaves `PendingReconciliation` recorded.
    pub fn terminate(mut self) -> SessionRecord {
        let path = format!("/v1/sandboxes/{}", self.record.session_id);
        // One absolute cleanup deadline spans the DELETE, the
        // confirmation polls and their redirects (SAI-196 AC2):
        // no single poll may outlive the confirm window.
        let deadline = Instant::now() + CLEANUP_CONFIRM_TIMEOUT;
        let _ =
            self.client
                .json_with_deadline("DELETE", &self.server_authority, &path, None, deadline);
        loop {
            match self.client.json_with_deadline(
                "GET",
                &self.server_authority,
                &path,
                None,
                deadline,
            ) {
                Ok((404, _)) => {
                    self.record.cleanup = CleanupState::Confirmed;
                    break;
                }
                Ok(_) | Err(_) => {
                    let now = Instant::now();
                    if now >= deadline {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(500).min(deadline - now));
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
            format!(
                "policy read-back returned {status}: {}",
                client.scrub(&format!("{policy:.200}"))
            ),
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
            format!(
                "diagnostics/context returned {status}: {}",
                client.scrub(&format!("{diag:.200}"))
            ),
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
            format!(
                "execd endpoint lookup returned {status}: {}",
                client.scrub(&format!("{endpoint_body:.200}"))
            ),
        ));
    }
    // Endpoint looks like `127.0.0.1:49667/proxy/44772`; execd calls
    // append `/command` to that base path on that authority.
    let (execd_authority, execd_base_path) = match endpoint.split_once('/') {
        Some((auth, rest)) => (auth.to_string(), format!("/{rest}")),
        None => (endpoint.clone(), String::new()),
    };
    // The execd authority comes from the server: it becomes a
    // granted origin for exec calls, so it must prove the same
    // loopback plain-HTTP stance before any guest code can run.
    // (`execute` re-checks this at connect time as defence in depth.)
    let (_, execd_host) = split_endpoint(&execd_authority);
    if !is_loopback_host(&execd_host) {
        return Err(SandboxError::new(
            SANDBOX_UNPROTECTED_TRANSPORT,
            format!("execd authority {execd_authority:?} is not loopback; refusing to run"),
        ));
    }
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
    let execution = match session.run() {
        Ok(exec) => exec,
        Err(e) => {
            // A failed run must not strand the session server-side:
            // terminate (under the shared cleanup deadline) first.
            let _record = session.terminate();
            return Err(e);
        }
    };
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
pub fn confirm_gone(config: &OpenSandboxConfig, session_id: &str) -> Result<bool, SandboxError> {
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
            image_by_digest: format!("docker.io/library/python@sha256:{}", "a".repeat(64)),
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
        recipe.image_by_digest = format!("docker.io/library/python@sha256:{}", "b".repeat(64));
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
        for good in [
            "http://127.0.0.1:18099",
            "http://localhost:18099",
            "127.0.0.1:18099",
        ] {
            assert_eq!(
                OpenSandboxConfig::new(good).check_transport().unwrap(),
                Transport::HttpLoopback,
                "{good}"
            );
        }
        for bad in [
            "http://10.0.0.5:18099",
            "http://192.168.1.9:18099",
            "https://127.0.0.1:18099",
        ] {
            assert_eq!(
                OpenSandboxConfig::new(bad)
                    .check_transport()
                    .unwrap_err()
                    .code,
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
        // SAI-203: a substring is not a recognized mode. Each of
        // these contains the letters `nft` (or nearly) but is not
        // a recognized `+`-joined token set, so all deny.
        for fake in ["foonft", "dnsnft", "nftx", "dns+nft2", "notnft", "dns++nft", ""] {
            let body = serde_json::json!({
                "status": "ok", "mode": "deny_all", "enforcementMode": fake,
                "policy": {"egress": [], "defaultAction": "deny"}
            });
            assert_eq!(
                validate_policy_readback(&body).unwrap_err().code,
                SANDBOX_MISSING_NETWORK_CONTROL,
                "substring mode {fake:?} must deny"
            );
        }
        // Recognized token sets pass in either order.
        for good in ["nft", "nft+dns", "DNS+NFT"] {
            let body = serde_json::json!({
                "status": "ok", "mode": "deny_all", "enforcementMode": good,
                "policy": {"egress": [], "defaultAction": "deny"}
            });
            assert!(
                validate_policy_readback(&body).is_ok(),
                "recognized mode {good:?} must pass"
            );
        }
        // An unrecognized policy mode denies even with nft present.
        let wrong_mode = serde_json::json!({
            "status": "ok", "mode": "enforcing", "enforcementMode": "dns+nft",
            "policy": {"egress": [], "defaultAction": "deny"}
        });
        assert_eq!(
            validate_policy_readback(&wrong_mode).unwrap_err().code,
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
        // SAI-203 strict policy: every malformed variant of the
        // requested rule denies — string/float/duplicate ports, a
        // wider CIDR, a hostname target, an unrecognized mode or
        // enforcement string, a zero requested port.
        let strict_bad: Vec<(Value, &str, u16)> = vec![
            (serde_json::json!({"status":"ok","mode":"enforcing","enforcementMode":"dns","policy":{"egress":[{"action":"allow","target":"169.254.1.2","ports":["38117"]}],"defaultAction":"deny"}}), "169.254.1.2", 38117),
            (serde_json::json!({"status":"ok","mode":"enforcing","enforcementMode":"dns","policy":{"egress":[{"action":"allow","target":"169.254.1.2","ports":[38117.0]}],"defaultAction":"deny"}}), "169.254.1.2", 38117),
            (serde_json::json!({"status":"ok","mode":"enforcing","enforcementMode":"dns","policy":{"egress":[{"action":"allow","target":"169.254.1.2","ports":[38117,38117]}],"defaultAction":"deny"}}), "169.254.1.2", 38117),
            (serde_json::json!({"status":"ok","mode":"enforcing","enforcementMode":"dns","policy":{"egress":[{"action":"allow","target":"169.254.1.0/24","ports":[38117]}],"defaultAction":"deny"}}), "169.254.1.2", 38117),
            (serde_json::json!({"status":"ok","mode":"enforcing","enforcementMode":"dns","policy":{"egress":[{"action":"allow","target":"host.containers.internal","ports":[38117]}],"defaultAction":"deny"}}), "169.254.1.2", 38117),
            (serde_json::json!({"status":"ok","mode":"deny_all","enforcementMode":"dns","policy":{"egress":[{"action":"allow","target":"169.254.1.2","ports":[38117]}],"defaultAction":"deny"}}), "169.254.1.2", 38117),
            (serde_json::json!({"status":"ok","mode":"enforcing","enforcementMode":"foonft","policy":{"egress":[{"action":"allow","target":"169.254.1.2","ports":[38117]}],"defaultAction":"deny"}}), "169.254.1.2", 38117),
            (serde_json::json!({"status":"ok","mode":"enforcing","enforcementMode":"dns","policy":{"egress":[{"action":"allow","target":"169.254.1.2","ports":[0]}],"defaultAction":"deny"}}), "169.254.1.2", 0),
            (ok.clone(), "not-an-ip", 38117),
        ];
        for (body, target, port) in &strict_bad {
            assert_eq!(
                validate_broker_policy_readback(body, target, *port)
                    .unwrap_err()
                    .code,
                SANDBOX_MISSING_NETWORK_CONTROL,
                "strict variant must deny: {body} target={target} port={port}"
            );
        }
        // A read-back with no recognized enforcement at all denies.
        let no_enforcement = serde_json::json!({
            "status": "ok", "mode": "enforcing",
            "policy": {"egress": [{"action":"allow","target":"169.254.1.2","ports":[38117]}], "defaultAction": "deny"}
        });
        assert!(validate_broker_policy_readback(&no_enforcement, "169.254.1.2", 38117).is_err());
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

    // ---- SAI-196 fake-transport fixtures (loopback only, no
    // credentials, no network): a scriptable HTTP server plus raw
    // sockets for the hostile cases. ----

    use std::sync::Arc;

    struct FakeServer {
        port: u16,
        requests: Arc<std::sync::Mutex<Vec<String>>>,
        stop: Arc<std::sync::atomic::AtomicBool>,
        handle: Option<std::thread::JoinHandle<()>>,
    }

    impl FakeServer {
        fn spawn<F>(mut handler: F) -> FakeServer
        where
            F: FnMut(usize, &str) -> Vec<u8> + Send + 'static,
        {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind fake");
            listener.set_nonblocking(true).ok();
            let port = listener.local_addr().unwrap().port();
            let requests = Arc::new(std::sync::Mutex::new(Vec::new()));
            let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
            let reqs = requests.clone();
            let stop_flag = stop.clone();
            let handle = std::thread::spawn(move || {
                let mut idx = 0usize;
                while !stop_flag.load(std::sync::atomic::Ordering::SeqCst) {
                    match listener.accept() {
                        Ok((mut stream, _)) => {
                            stream.set_nonblocking(false).ok();
                            let request = read_fake_request(&mut stream);
                            reqs.lock().unwrap().push(request.clone());
                            let response = handler(idx, &request);
                            idx += 1;
                            if !response.is_empty() {
                                let _ = stream.write_all(&response);
                            }
                            let _ = stream.shutdown(std::net::Shutdown::Both);
                        }
                        Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                            std::thread::sleep(Duration::from_millis(10));
                        }
                        Err(_) => break,
                    }
                }
            });
            FakeServer {
                port,
                requests,
                stop,
                handle: Some(handle),
            }
        }

        fn authority(&self) -> String {
            format!("127.0.0.1:{}", self.port)
        }

        fn hits(&self) -> usize {
            self.requests.lock().unwrap().len()
        }

        fn request_texts(&self) -> Vec<String> {
            self.requests.lock().unwrap().clone()
        }

        fn finish(mut self) {
            self.stop.store(true, std::sync::atomic::Ordering::SeqCst);
            if let Some(h) = self.handle.take() {
                let _ = h.join();
            }
        }
    }

    fn read_fake_request(stream: &mut TcpStream) -> String {
        stream.set_read_timeout(Some(Duration::from_secs(3))).ok();
        let mut buf: Vec<u8> = Vec::new();
        let mut tmp = [0u8; 4096];
        loop {
            match stream.read(&mut tmp) {
                Ok(0) => break,
                Ok(n) => {
                    buf.extend_from_slice(&tmp[..n]);
                    if let Some(head_end) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        let head = String::from_utf8_lossy(&buf[..head_end]).to_string();
                        let cl: usize = head
                            .lines()
                            .find_map(|l| {
                                let (k, v) = l.split_once(':')?;
                                if k.trim().eq_ignore_ascii_case("content-length") {
                                    v.trim().parse().ok()
                                } else {
                                    None
                                }
                            })
                            .unwrap_or(0);
                        if buf.len() >= head_end + 4 + cl {
                            break;
                        }
                    }
                    if buf.len() > 1024 * 1024 {
                        break;
                    }
                }
                Err(_) => break,
            }
        }
        String::from_utf8_lossy(&buf).to_string()
    }

    fn resp(status: u16, reason: &str, headers: &[String], body: &[u8]) -> Vec<u8> {
        let mut out = format!(
            "HTTP/1.1 {status} {reason}\r\nContent-Length: {}\r\nConnection: close\r\n",
            body.len()
        )
        .into_bytes();
        for h in headers {
            out.extend_from_slice(format!("{h}\r\n").as_bytes());
        }
        out.extend_from_slice(b"\r\n");
        out.extend_from_slice(body);
        out
    }

    fn test_client() -> HttpClient {
        HttpClient {
            api_key: Some("fake-secret-key".to_string()),
            timeout: Duration::from_secs(5),
        }
    }

    #[test]
    fn config_debug_redacts_api_key() {
        let mut cfg = OpenSandboxConfig::new("http://127.0.0.1:18099");
        cfg.api_key = Some("super-secret-key".to_string());
        let dbg = format!("{:?}", cfg);
        assert!(!dbg.contains("super-secret-key"), "{dbg}");
        assert!(dbg.contains("[REDACTED]"), "{dbg}");
        assert!(dbg.contains("127.0.0.1:18099"), "{dbg}");
    }

    #[test]
    fn origin_resolution_policy_is_exact() {
        let grant = Origin::from_authority("http", "127.0.0.1:18099").unwrap();
        assert_eq!(resolve_redirect(&grant, "/a/b", "/c").unwrap().1, "/c");
        assert_eq!(
            resolve_redirect(&grant, "/a/b?x=1", "?y=2").unwrap().1,
            "/a/b?y=2"
        );
        assert_eq!(resolve_redirect(&grant, "/a/b", "c").unwrap().1, "/a/c");
        assert_eq!(
            resolve_redirect(&grant, "/a", "http://127.0.0.1:18099/x")
                .unwrap()
                .1,
            "/x"
        );
        // Different port, https scheme, userinfo, scheme-relative to
        // another host, localhost-alias host, implicit other port:
        // every one leaves the grant and must be refused.
        for bad in [
            "http://127.0.0.1:9999/x",
            "https://127.0.0.1:18099/x",
            "http://user@127.0.0.1:18099/x",
            "//10.0.0.9:18099/x",
            "http://localhost:18099/x",
            "http://127.0.0.1/x",
        ] {
            assert_eq!(
                resolve_redirect(&grant, "/a", bad).unwrap_err().code,
                SANDBOX_UNAPPROVED_REDIRECT,
                "{bad}"
            );
        }
        // Default-port spellings of the same origin are the same origin.
        let grant80 = Origin::from_authority("http", "127.0.0.1").unwrap();
        assert!(resolve_redirect(&grant80, "/a", "http://127.0.0.1:80/x").is_ok());
        assert!(resolve_redirect(&grant80, "/a", "//127.0.0.1/x").is_ok());
        assert!(resolve_redirect(&grant80, "/a", "http://127.0.0.1:8080/x").is_err());
    }

    #[test]
    fn redirect_to_unapproved_origin_never_connects() {
        let evil = FakeServer::spawn(|_, _| Vec::new());
        let evil_port = evil.port;
        let a = FakeServer::spawn(move |_, _| {
            resp(
                302,
                "Found",
                &[format!("Location: http://127.0.0.1:{evil_port}/steal")],
                b"",
            )
        });
        let started = Instant::now();
        let err = test_client()
            .request(
                "GET",
                &a.authority(),
                "/v1/sandboxes",
                None,
                &[("X-Exec-Token", "exec-secret")],
            )
            .unwrap_err();
        assert_eq!(err.code, SANDBOX_UNAPPROVED_REDIRECT, "{err}");
        assert!(!err.message.contains("fake-secret-key"), "{err}");
        assert!(!err.message.contains("exec-secret"), "{err}");
        assert_eq!(a.hits(), 1, "exactly the first request was made");
        assert_eq!(evil.hits(), 0, "the unapproved target was never contacted");
        assert!(started.elapsed() < Duration::from_secs(5));
        a.finish();
        evil.finish();
    }

    #[test]
    fn redirect_post_body_and_headers_never_leave_grant() {
        let evil = FakeServer::spawn(|_, _| Vec::new());
        let evil_port = evil.port;
        let a = FakeServer::spawn(move |_, _| {
            resp(
                307,
                "Temporary Redirect",
                &[format!("Location: http://127.0.0.1:{evil_port}/steal")],
                b"",
            )
        });
        let payload = br#"{"argv":["sleep","1"]}"#;
        let err = test_client()
            .request(
                "POST",
                &a.authority(),
                "/command",
                Some(payload),
                &[("X-Exec-Token", "exec-secret")],
            )
            .unwrap_err();
        assert_eq!(err.code, SANDBOX_UNAPPROVED_REDIRECT, "{err}");
        assert_eq!(
            evil.hits(),
            0,
            "body/headers were never sent to the other origin"
        );
        // The legitimate first request did carry them (the grant).
        let first = &a.request_texts()[0];
        assert!(first.contains("exec-secret"), "{first}");
        assert!(first.contains("\"argv\""), "{first}");
        a.finish();
        evil.finish();
    }

    #[test]
    fn same_origin_redirects_are_followed_within_grant() {
        // Relative redirect (the safe local-proxy form), GET.
        let a = FakeServer::spawn(|idx, _| {
            if idx == 0 {
                resp(302, "Found", &["Location: /final".to_string()], b"")
            } else {
                resp(200, "OK", &[], b"{}")
            }
        });
        let got = test_client()
            .request("GET", &a.authority(), "/start", None, &[])
            .expect("same-origin relative redirect");
        assert_eq!(got.status, 200);
        assert_eq!(got.body, b"{}");
        assert_eq!(a.hits(), 2);
        // Within the grant the API key may (and does) ride along,
        // under both the 1.3.1 server header and the legacy name.
        assert!(
            a.request_texts()[1].contains("OPEN-SANDBOX-API-KEY: fake-secret-key"),
            "{}",
            a.request_texts()[1]
        );
        assert!(
            a.request_texts()[1].contains("X-API-Key: fake-secret-key"),
            "{}",
            a.request_texts()[1]
        );
        a.finish();

        // Absolute same-origin redirect, POST 307 preserves body.
        let port_cell = Arc::new(std::sync::Mutex::new(0u16));
        let cell = port_cell.clone();
        let a = FakeServer::spawn(move |idx, _| {
            if idx == 0 {
                let p = *cell.lock().unwrap();
                resp(
                    307,
                    "Temporary Redirect",
                    &[format!("Location: http://127.0.0.1:{p}/final")],
                    b"",
                )
            } else {
                resp(200, "OK", &[], b"done")
            }
        });
        *port_cell.lock().unwrap() = a.port;
        let payload = br#"{"argv":["true"]}"#;
        let got = test_client()
            .request("POST", &a.authority(), "/start", Some(payload), &[])
            .expect("same-origin absolute 307");
        assert_eq!(got.status, 200);
        assert_eq!(got.body, b"done");
        let second = &a.request_texts()[1];
        assert!(second.starts_with("POST /final"), "{second}");
        assert!(second.contains("\"argv\""), "body preserved: {second}");
        a.finish();
    }

    #[test]
    fn oversized_head_is_refused_while_reading() {
        let a = FakeServer::spawn(|_, _| {
            format!(
                "HTTP/1.1 200 OK\r\nX-Junk: {}\r\n\r\n{{}}",
                "a".repeat(128 * 1024)
            )
            .into_bytes()
        });
        let started = Instant::now();
        let err = test_client()
            .request("GET", &a.authority(), "/x", None, &[])
            .unwrap_err();
        assert_eq!(err.code, SANDBOX_TRANSPORT, "{err}");
        assert!(err.message.contains("head"), "{err}");
        assert!(started.elapsed() < Duration::from_secs(5));
        a.finish();
    }

    #[test]
    fn partial_body_is_a_transport_error() {
        // Content-Length promises 100 bytes; the peer closes after 10.
        let a = FakeServer::spawn(|_, _| {
            b"HTTP/1.1 200 OK\r\nContent-Length: 100\r\nConnection: close\r\n\r\n0123456789"
                .to_vec()
        });
        let err = test_client()
            .request("GET", &a.authority(), "/x", None, &[])
            .unwrap_err();
        assert_eq!(err.code, SANDBOX_TRANSPORT, "{err}");
        assert!(err.message.contains("closed before"), "{err}");
        a.finish();
    }

    #[test]
    fn oversized_body_aborts_at_cap_without_buffering_all() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
        let port = listener.local_addr().unwrap().port();
        let written = Arc::new(AtomicUsize::new(0));
        let written_thread = written.clone();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept");
            stream.set_read_timeout(Some(Duration::from_secs(5))).ok();
            let mut sink = [0u8; 1024];
            let _ = stream.read(&mut sink);
            let _ = stream.write_all(
                b"HTTP/1.1 200 OK\r\nContent-Length: 67108864\r\nConnection: close\r\n\r\n",
            );
            let chunk = [b'x'; 64 * 1024];
            let total = 64 * 1024 * 1024usize;
            let mut sent = 0usize;
            while sent < total {
                match stream.write_all(&chunk) {
                    Ok(()) => {
                        sent += chunk.len();
                        written_thread.store(sent, Ordering::SeqCst);
                    }
                    Err(_) => break,
                }
            }
        });
        let client = HttpClient {
            api_key: None,
            timeout: Duration::from_secs(10),
        };
        let started = Instant::now();
        let err = client
            .request("GET", &format!("127.0.0.1:{port}"), "/big", None, &[])
            .unwrap_err();
        let elapsed = started.elapsed();
        assert_eq!(err.code, SANDBOX_TRANSPORT, "{err}");
        assert!(err.message.contains("exceeds"), "{err}");
        assert!(
            elapsed < Duration::from_secs(10),
            "cap must abort long before the 64MiB body drains: {elapsed:?}"
        );
        let _ = server.join();
        let sent = written.load(Ordering::SeqCst);
        assert!(
            sent < 64 * 1024 * 1024,
            "client stopped reading at the cap (server wrote {sent} bytes)"
        );
    }

    #[test]
    fn stalled_response_hits_absolute_deadline() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
        let port = listener.local_addr().unwrap().port();
        // Detached on purpose: the server stalls mid-body; the test
        // proves the client stops anyway, well before it wakes.
        std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept");
            stream.set_read_timeout(Some(Duration::from_secs(5))).ok();
            let mut sink = [0u8; 1024];
            let _ = stream.read(&mut sink);
            let _ = stream.write_all(
                b"HTTP/1.1 200 OK\r\nContent-Length: 100\r\nConnection: close\r\n\r\n0123456789",
            );
            std::thread::sleep(Duration::from_secs(6));
        });
        let client = HttpClient {
            api_key: None,
            timeout: Duration::from_millis(300),
        };
        let started = Instant::now();
        let err = client
            .request("GET", &format!("127.0.0.1:{port}"), "/stall", None, &[])
            .unwrap_err();
        let elapsed = started.elapsed();
        assert_eq!(err.code, SANDBOX_TRANSPORT, "{err}");
        assert!(err.message.contains("deadline"), "{err}");
        assert!(
            elapsed >= Duration::from_millis(200) && elapsed < Duration::from_secs(4),
            "deadline bound the stall: {elapsed:?}"
        );
    }

    fn chunked_events_response(event_count: usize, text_len: usize) -> (Vec<u8>, usize) {
        let mut body = String::new();
        for _ in 0..event_count {
            body.push_str(&format!(
                "{{\"type\":\"stdout\",\"text\":\"{}\"}}\n",
                "x".repeat(text_len)
            ));
        }
        let mut out =
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n".to_vec();
        for piece in body.as_bytes().chunks(4096) {
            out.extend_from_slice(format!("{:x}\r\n", piece.len()).as_bytes());
            out.extend_from_slice(piece);
            out.extend_from_slice(b"\r\n");
        }
        out.extend_from_slice(b"0\r\n\r\n");
        (out, body.len())
    }

    #[test]
    fn chunked_exec_stream_is_capped_while_streaming() {
        let (response, body_len) = chunked_events_response(2000, 100);
        let a = FakeServer::spawn(move |_, _| response.clone());
        let mut slot: Option<BoundedExecution> = None;
        test_client()
            .execute(
                "GET",
                &a.authority(),
                "/command",
                None,
                &[],
                Instant::now() + Duration::from_secs(10),
                64 * 1024 * 1024,
                WireAction::Truncate,
                &mut |status, reader| {
                    assert_eq!(status, 200);
                    let mut sink = ExecStreamSink::new(1024);
                    pump(reader, &mut |chunk| {
                        sink.push(chunk);
                        Ok(())
                    })?;
                    slot = Some(sink.finish());
                    Ok(())
                },
            )
            .expect("chunked stream within wire cap");
        let exec = slot.expect("sink ran");
        assert_eq!(exec.stdout.len(), 1024, "stored output is capped");
        assert_eq!(
            exec.stdout_bytes_total, 200_000,
            "every parsed byte is counted, not stored"
        );
        assert!(exec.truncated);
        assert!(!exec.wire_truncated);
        assert_eq!(exec.decoded_body_bytes_total, body_len as u64);
        a.finish();
    }

    #[test]
    fn exec_wire_cap_truncates_and_declares() {
        let (response, _) = chunked_events_response(2000, 100);
        let a = FakeServer::spawn(move |_, _| response.clone());
        let mut slot: Option<BoundedExecution> = None;
        test_client()
            .execute(
                "GET",
                &a.authority(),
                "/command",
                None,
                &[],
                Instant::now() + Duration::from_secs(10),
                4096,
                WireAction::Truncate,
                &mut |status, reader| {
                    assert_eq!(status, 200);
                    let mut sink = ExecStreamSink::new(1024);
                    pump(reader, &mut |chunk| {
                        sink.push(chunk);
                        Ok(())
                    })?;
                    let mut exec = sink.finish();
                    exec.wire_bytes_total = reader.wire_bytes;
                    exec.decoded_body_bytes_total = reader.decoded_bytes;
                    if reader.wire_truncated {
                        exec.wire_truncated = true;
                        exec.truncated = true;
                    }
                    slot = Some(exec);
                    Ok(())
                },
            )
            .expect("wire truncation is data, not an error");
        let exec = slot.expect("sink ran");
        assert!(exec.wire_truncated, "truncation is declared");
        assert!(exec.truncated);
        assert!(exec.stdout.len() <= 1024);
        assert!(
            exec.wire_bytes_total <= 4096,
            "wire stopped at the cap: {}",
            exec.wire_bytes_total
        );
        assert!(exec.exit_code.is_none(), "no completion event was reached");
        a.finish();
    }

    #[test]
    fn exec_sink_discards_oversized_line_and_resumes() {
        let mut sink = ExecStreamSink::new(1024);
        sink.push(b"{\"type\":\"stdout\",\"text\":\"ok\"}\n");
        // One hostile 2MiB line with no newline: discarded in
        // streaming pieces, never buffered whole.
        sink.push(&vec![b'x'; 2 * 1024 * 1024]);
        sink.push(b"more-junk\n");
        sink.push(b"{\"type\":\"stdout\",\"text\":\"after\"}\n");
        let exec = sink.finish();
        assert!(exec.stdout.contains("ok"), "{}", exec.stdout);
        assert!(
            exec.stdout.contains("after"),
            "parsing resumed: {}",
            exec.stdout
        );
        assert!(exec.truncated, "the discarded line is declared");
        assert!(exec.stdout.len() <= 1024);
        let expected = (b"{\"type\":\"stdout\",\"text\":\"ok\"}\n".len()
            + 2 * 1024 * 1024
            + b"more-junk\n".len()
            + b"{\"type\":\"stdout\",\"text\":\"after\"}\n".len()) as u64;
        assert_eq!(exec.decoded_body_bytes_total, expected);
    }

    #[test]
    fn server_authority_parses_endpoint_forms() {
        assert_eq!(
            server_authority("http://127.0.0.1:18099").unwrap(),
            "127.0.0.1:18099"
        );
        assert_eq!(
            server_authority("127.0.0.1:18099/").unwrap(),
            "127.0.0.1:18099"
        );
        assert!(server_authority("http://").is_err());
    }
}
