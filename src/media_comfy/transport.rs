//! Bounded loopback HTTP transport (SAI-225) and endpoint
//! probing: `ComfyConfig` adoption, the std-socket HTTP/1.1
//! client, `/system_stats` and checkpoint probes, and the
//! read-only doctor. Extracted from `media_comfy.rs` in
//! SAI-262 behind the unchanged `media_comfy` facade.

use super::{
    COMFY_BACKEND_UNAVAILABLE, COMFY_DOCTOR_SCHEMA, COMFY_INCOMPATIBLE,
    COMFY_UNPROTECTED_TRANSPORT, DEFAULT_ENDPOINT, ENDPOINT_ENV, MAX_JSON_BYTES, job_err,
};
use crate::jobs::JobError;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::{Duration, Instant};

/// Cap on HTTP response head bytes.
const MAX_HEAD_BYTES: usize = 64 * 1024;

/// Loopback HTTP endpoint of an existing ComfyUI, normalized
/// to `http://host:port`. Remote hosts, HTTPS (no TLS here),
/// userinfo and non-root paths are refused: adoption is a
/// local, read-only posture, never a credentialled hop.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ComfyConfig {
    /// Normalized origin, e.g. `http://127.0.0.1:8188`.
    pub endpoint: String,
    /// Authority (`host:port`) the socket connects to.
    pub authority: String,
    /// Per-request timeout (connect, write and read bounded).
    pub request_timeout: Duration,
    /// Delay between history polls while a prompt runs.
    pub poll_interval: Duration,
    /// Overall bound of one render's polling phase; expiry is
    /// ambiguous (`unknown`), never a server-side cancel.
    pub max_poll_elapsed: Duration,
}

impl ComfyConfig {
    /// Parses and validates a loopback HTTP endpoint with the
    /// default timeouts (10 s per request, 250 ms polls, 900 s
    /// polling bound).
    ///
    /// # Errors
    /// [`COMFY_UNPROTECTED_TRANSPORT`] for anything the local
    /// adoption posture refuses.
    pub fn new(endpoint: &str) -> Result<Self, JobError> {
        Self::with_timeouts(
            endpoint,
            Duration::from_secs(10),
            Duration::from_millis(250),
            Duration::from_secs(900),
        )
    }

    /// Like [`Self::new`] with explicit bounds (tests, CLI flags).
    ///
    /// # Errors
    /// [`COMFY_UNPROTECTED_TRANSPORT`] as [`Self::new`].
    pub fn with_timeouts(
        endpoint: &str,
        request_timeout: Duration,
        poll_interval: Duration,
        max_poll_elapsed: Duration,
    ) -> Result<Self, JobError> {
        let (authority, normalized) = parse_loopback_endpoint(endpoint)?;
        Ok(Self {
            endpoint: normalized,
            authority,
            request_timeout,
            poll_interval,
            max_poll_elapsed,
        })
    }

    /// The adopted endpoint: `SAIAKERA_COMFY_ENDPOINT` when set
    /// and valid, otherwise [`DEFAULT_ENDPOINT`]. An invalid
    /// env value is refused, never silently widened.
    ///
    /// # Errors
    /// [`COMFY_UNPROTECTED_TRANSPORT`] for an invalid env endpoint.
    pub fn adopted() -> Result<Self, JobError> {
        match std::env::var(ENDPOINT_ENV) {
            Ok(text) if !text.trim().is_empty() => Self::new(text.trim()),
            _ => Self::new(DEFAULT_ENDPOINT),
        }
    }
}

fn refuse_transport(detail: String) -> JobError {
    JobError {
        code: COMFY_UNPROTECTED_TRANSPORT,
        message: detail,
        path: Some("endpoint".to_string()),
    }
}

fn parse_loopback_endpoint(endpoint: &str) -> Result<(String, String), JobError> {
    let rest = endpoint
        .strip_prefix("http://")
        .ok_or_else(|| {
            refuse_transport(format!(
                "endpoint \"{endpoint}\" is not plain loopback HTTP (HTTPS and remote endpoints are unsupported by this adapter)"
            ))
        })?;
    if rest.contains('@') {
        return Err(refuse_transport(format!(
            "endpoint \"{endpoint}\" carries userinfo; adoption is credential-free"
        )));
    }
    let authority = rest.trim_end_matches('/');
    if authority.is_empty()
        || authority.contains('/')
        || authority.contains('?')
        || authority.contains('#')
    {
        return Err(refuse_transport(format!(
            "endpoint \"{endpoint}\" must be an origin (http://host:port) with no path"
        )));
    }
    let (host, port) = split_authority(authority).ok_or_else(|| {
        refuse_transport(format!(
            "endpoint \"{endpoint}\" has no usable host:port authority"
        ))
    })?;
    if !is_loopback_host(host) {
        return Err(refuse_transport(format!(
            "endpoint host \"{host}\" is not loopback; only an existing local ComfyUI is adopted"
        )));
    }
    let authority = if host.contains(':') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    };
    Ok((authority.clone(), format!("http://{authority}")))
}

fn split_authority(authority: &str) -> Option<(&str, u16)> {
    if let Some(inner) = authority.strip_prefix('[') {
        let (host, rest) = inner.split_once(']')?;
        let port = rest.strip_prefix(':')?.parse().ok()?;
        return Some((host, port));
    }
    match authority.rsplit_once(':') {
        Some((host, port)) if !host.is_empty() => Some((host, port.parse().ok()?)),
        _ => Some((authority, 8188)),
    }
}

fn is_loopback_host(host: &str) -> bool {
    matches!(host, "127.0.0.1" | "localhost" | "::1")
        || host
            .strip_prefix("127.")
            .is_some_and(|tail| tail.split('.').all(|part| part.parse::<u8>().is_ok()))
}

// ---------------------------------------------------------------------------
// Minimal bounded HTTP/1.1 client over std sockets (no new dependency,
// mirroring the sandbox adapter's posture): loopback only via
// [`ComfyConfig`], `Connection: close`, one absolute deadline per
// request, response head and body capped while reading. Transport
// errors are classified by *when* they happened: [`ErrKind::NotSent`]
// (connect failed, nothing was written — definitively no submission)
// versus [`ErrKind::Ambiguous`] (bytes may have reached the server —
// the outcome is unknown and must reconcile, never blind-retry).

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ErrKind {
    NotSent,
    Ambiguous,
    /// SAI-227: the response exceeded its declared byte bound
    /// before any body was trusted (bounded refusal, distinct
    /// from a transport failure for catalog diagnostics).
    Oversized,
}

#[derive(Debug)]
pub(super) struct HttpError {
    pub(super) kind: ErrKind,
    pub(super) message: String,
}

impl HttpError {
    fn not_sent(message: impl Into<String>) -> Self {
        Self {
            kind: ErrKind::NotSent,
            message: message.into(),
        }
    }
    fn ambiguous(message: impl Into<String>) -> Self {
        Self {
            kind: ErrKind::Ambiguous,
            message: message.into(),
        }
    }

    fn oversized(message: impl Into<String>) -> Self {
        Self {
            kind: ErrKind::Oversized,
            message: message.into(),
        }
    }
}

#[derive(Debug)]
pub(super) struct HttpResponse {
    pub(super) status: u16,
    pub(super) body: Vec<u8>,
}

pub(super) struct HttpClient {
    pub(super) authority: String,
    pub(super) timeout: Duration,
}

impl HttpClient {
    pub(super) fn request(
        &self,
        method: &str,
        path: &str,
        body: Option<&[u8]>,
        max_body: usize,
    ) -> Result<HttpResponse, HttpError> {
        let addr = self
            .authority
            .to_socket_addrs()
            .map_err(|e| HttpError::not_sent(format!("cannot resolve {}: {e}", self.authority)))?
            .next()
            .ok_or_else(|| {
                HttpError::not_sent(format!("{} resolves to no address", self.authority))
            })?;
        let mut stream = TcpStream::connect_timeout(&addr, self.timeout).map_err(|e| {
            HttpError::not_sent(format!("cannot connect to {}: {e}", self.authority))
        })?;
        let _ = stream.set_nodelay(true);
        let mut head = format!(
            "{method} {path} HTTP/1.1\r\nHost: {}\r\nConnection: close\r\nAccept: application/json, image/*\r\n",
            self.authority
        );
        if let Some(bytes) = body {
            head.push_str(&format!(
                "Content-Type: application/json\r\nContent-Length: {}\r\n",
                bytes.len()
            ));
        }
        head.push_str("\r\n");
        stream.write_all(head.as_bytes()).map_err(|e| {
            HttpError::ambiguous(format!(
                "writing the request head to {} failed ({e}); the server may have received it",
                self.authority
            ))
        })?;
        if let Some(bytes) = body {
            stream.write_all(bytes).map_err(|e| {
                HttpError::ambiguous(format!(
                    "writing the request body to {} failed ({e}); the server may have received it",
                    self.authority
                ))
            })?;
        }
        let _ = stream.flush();
        self.read_response(&mut stream, max_body)
    }

    fn read_response(
        &self,
        stream: &mut TcpStream,
        max_body: usize,
    ) -> Result<HttpResponse, HttpError> {
        let _ = stream.set_read_timeout(Some(self.timeout.min(Duration::from_millis(250))));
        let deadline = Instant::now() + self.timeout;
        let hard_cap = MAX_HEAD_BYTES + max_body + 64 * 1024;
        let mut buffer: Vec<u8> = Vec::new();
        let mut chunk = [0u8; 8192];
        loop {
            if let Some(done) = try_parse(&buffer, max_body, false) {
                return done;
            }
            if buffer.len() > hard_cap {
                return Err(HttpError::oversized(format!(
                    "response from {} exceeds the {max_body}-byte bound",
                    self.authority
                )));
            }
            match stream.read(&mut chunk) {
                Ok(0) => {
                    return try_parse(&buffer, max_body, true).unwrap_or_else(|| {
                        Err(HttpError::ambiguous(format!(
                            "connection to {} closed before a complete response arrived",
                            self.authority
                        )))
                    });
                }
                Ok(n) => buffer.extend_from_slice(&chunk[..n]),
                Err(e)
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                    ) =>
                {
                    if let Some(done) = try_parse(&buffer, max_body, false) {
                        return done;
                    }
                    if Instant::now() >= deadline {
                        return Err(HttpError::ambiguous(format!(
                            "request to {} exceeded its {} ms bound before a complete response arrived",
                            self.authority,
                            self.timeout.as_millis()
                        )));
                    }
                }
                Err(e) => {
                    if let Some(done) = try_parse(&buffer, max_body, false) {
                        return done;
                    }
                    return Err(HttpError::ambiguous(format!(
                        "reading from {} failed ({e})",
                        self.authority
                    )));
                }
            }
        }
    }
}

/// Incremental response completeness: `Some` once the head is
/// parsed and the framed body is whole (or, at EOF, the close-
/// delimited body ended). `None` means "keep reading".
pub(super) fn try_parse(
    buffer: &[u8],
    max_body: usize,
    eof: bool,
) -> Option<Result<HttpResponse, HttpError>> {
    let head_end = find_head_end(buffer)?;
    if head_end > MAX_HEAD_BYTES {
        return Some(Err(HttpError::oversized("response head exceeds its bound")));
    }
    let head = String::from_utf8_lossy(&buffer[..head_end]);
    let mut lines = head.lines();
    let status: u16 = lines.next()?.split_whitespace().nth(1)?.parse().ok()?;
    let mut length: Option<usize> = None;
    let mut chunked = false;
    for line in lines {
        let Some((name, value)) = line.split_once(':') else {
            continue;
        };
        let value = value.trim();
        if name.eq_ignore_ascii_case("content-length") {
            length = value.parse().ok();
        } else if name.eq_ignore_ascii_case("transfer-encoding")
            && value.to_ascii_lowercase().contains("chunked")
        {
            chunked = true;
        }
    }
    let rest = &buffer[head_end + 4..];
    if chunked {
        return match decode_chunked(rest, max_body) {
            ChunkOutcome::Complete(body) => Some(Ok(HttpResponse { status, body })),
            ChunkOutcome::Malformed(msg) => {
                if msg.contains("exceeds") {
                    return Some(Err(HttpError::oversized(msg)));
                }
                Some(Err(HttpError::ambiguous(msg)))
            }
            ChunkOutcome::Incomplete if eof => Some(Err(HttpError::ambiguous(
                "chunked response ended before its terminal chunk",
            ))),
            ChunkOutcome::Incomplete => None,
        };
    }
    match length {
        Some(len) => {
            if len > max_body {
                return Some(Err(HttpError::oversized(format!(
                    "response body of {len} bytes exceeds the {max_body}-byte bound"
                ))));
            }
            (rest.len() >= len).then(|| {
                Ok(HttpResponse {
                    status,
                    body: rest[..len].to_vec(),
                })
            })
        }
        None => eof.then(|| {
            if rest.len() > max_body {
                Err(HttpError::oversized(format!(
                    "response body exceeds the {max_body}-byte bound"
                )))
            } else {
                Ok(HttpResponse {
                    status,
                    body: rest.to_vec(),
                })
            }
        }),
    }
}

fn find_head_end(buffer: &[u8]) -> Option<usize> {
    buffer.windows(4).position(|w| w == b"\r\n\r\n")
}

enum ChunkOutcome {
    Complete(Vec<u8>),
    Incomplete,
    Malformed(String),
}

fn decode_chunked(rest: &[u8], max_body: usize) -> ChunkOutcome {
    let mut body: Vec<u8> = Vec::new();
    let mut pos = 0usize;
    loop {
        let Some(line_end) = rest[pos..].windows(2).position(|w| w == b"\r\n") else {
            return ChunkOutcome::Incomplete;
        };
        let size_text = String::from_utf8_lossy(&rest[pos..pos + line_end]);
        let size_hex = size_text.split(';').next().unwrap_or("").trim();
        let Ok(size) = usize::from_str_radix(size_hex, 16) else {
            return ChunkOutcome::Malformed(format!("malformed chunk size \"{size_hex}\""));
        };
        pos += line_end + 2;
        if size == 0 {
            // Optional trailers end with an empty line.
            if rest[pos..].windows(2).any(|w| w == b"\r\n") || rest.len() == pos {
                return ChunkOutcome::Complete(body);
            }
            return ChunkOutcome::Incomplete;
        }
        if body.len() + size > max_body {
            return ChunkOutcome::Malformed(format!(
                "response body exceeds the {max_body}-byte bound"
            ));
        }
        if rest.len() < pos + size + 2 {
            return ChunkOutcome::Incomplete;
        }
        body.extend_from_slice(&rest[pos..pos + size]);
        pos += size + 2; // payload + trailing CRLF
    }
}

pub(super) fn percent_encode(text: &str) -> String {
    let mut out = String::new();
    for byte in text.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' | b'/' => {
                out.push(byte as char)
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

pub(super) fn parse_json_body(body: &[u8]) -> Option<Value> {
    serde_json::from_slice(body).ok()
}

/// Observed server facts from `GET /system_stats` (version evidence).
#[derive(Debug)]
pub(super) struct ServerProbe {
    pub(super) version: String,
    pub(super) os: String,
    pub(super) devices: Vec<String>,
}

pub(super) fn probe_system_stats(client: &HttpClient) -> Result<ServerProbe, JobError> {
    let response = client
        .request("GET", "/system_stats", None, MAX_JSON_BYTES)
        .map_err(|e| {
            job_err(
                COMFY_BACKEND_UNAVAILABLE,
                format!(
                    "no ComfyUI answered /system_stats ({}): {}",
                    client.authority, e.message
                ),
            )
        })?;
    if response.status == 404 {
        return Err(job_err(
            COMFY_INCOMPATIBLE,
            format!(
                "{} answered /system_stats with 404; this is not a ComfyUI server",
                client.authority
            ),
        ));
    }
    if response.status != 200 {
        return Err(job_err(
            COMFY_BACKEND_UNAVAILABLE,
            format!(
                "/system_stats answered status {} instead of a probe document",
                response.status
            ),
        ));
    }
    let value = parse_json_body(&response.body)
        .ok_or_else(|| job_err(COMFY_INCOMPATIBLE, "/system_stats did not return JSON"))?;
    let system = value.get("system");
    let devices_raw = value.get("devices").and_then(Value::as_array);
    if system.is_none() && devices_raw.is_none() {
        return Err(job_err(
            COMFY_INCOMPATIBLE,
            "/system_stats JSON carries neither system nor devices; refusing to treat it as ComfyUI",
        ));
    }
    let pick = |key: &str| -> String {
        system
            .and_then(|s| s.get(key))
            .and_then(Value::as_str)
            .map(str::to_string)
            .unwrap_or_else(|| "unknown".to_string())
    };
    let version = {
        let v = pick("comfyui_version");
        if v == "unknown" { pick("version") } else { v }
    };
    let devices = devices_raw
        .map(|items| {
            items
                .iter()
                .filter_map(|d| d.get("name").and_then(Value::as_str).map(str::to_string))
                .take(16)
                .collect()
        })
        .unwrap_or_default();
    Ok(ServerProbe {
        version,
        os: pick("os"),
        devices,
    })
}

pub(super) fn fetch_checkpoint_names(client: &HttpClient) -> Result<Vec<String>, JobError> {
    let response = client
        .request("GET", "/object_info", None, MAX_JSON_BYTES)
        .map_err(|e| {
            job_err(
                COMFY_BACKEND_UNAVAILABLE,
                format!(
                    "no ComfyUI answered /object_info ({}): {}",
                    client.authority, e.message
                ),
            )
        })?;
    if response.status != 200 {
        return Err(job_err(
            COMFY_INCOMPATIBLE,
            format!(
                "/object_info answered status {} instead of the node catalog",
                response.status
            ),
        ));
    }
    let value = parse_json_body(&response.body)
        .ok_or_else(|| job_err(COMFY_INCOMPATIBLE, "/object_info did not return JSON"))?;
    let mut names: Vec<String> = Vec::new();
    let required = value
        .get("CheckpointLoaderSimple")
        .and_then(|n| n.get("input"))
        .and_then(|i| i.get("required"));
    if let Some(list) = required
        .and_then(|r| r.get("ckpt_name"))
        .and_then(Value::as_array)
        .and_then(|a| a.first())
        .and_then(Value::as_array)
    {
        names = list
            .iter()
            .filter_map(|v| v.as_str().map(str::to_string))
            .collect();
    }
    names.sort();
    names.dedup();
    Ok(names)
}

/// Read-only verdict over one adopted endpoint (AC5): GET
/// probes only, never a submission. Absence is a finding in
/// the report (`available=false`), not an error — the base
/// installation is unaffected either way.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ComfyDoctorReport {
    /// Report schema (`saiakera.comfy-doctor.v1`).
    pub schema: String,
    /// Adopted origin that was probed.
    pub endpoint: String,
    /// Whether a compatible ComfyUI answered.
    pub available: bool,
    /// `available`, `unavailable` or `incompatible`.
    pub status: String,
    /// Stable refusal code when not available.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    /// Observed server version (`unknown` when unreported).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server_version: Option<String>,
    /// Observed server operating system.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server_os: Option<String>,
    /// Observed device names.
    pub devices: Vec<String>,
    /// Checkpoint filenames the server catalogs (bounded list).
    pub checkpoints: Vec<String>,
    /// Whole probe duration in milliseconds.
    pub duration_ms: u64,
}

/// Probes `config`'s endpoint read-only and reports the verdict.
pub fn doctor(config: &ComfyConfig) -> ComfyDoctorReport {
    let started = Instant::now();
    let client = HttpClient {
        authority: config.authority.clone(),
        timeout: config.request_timeout,
    };
    let base = ComfyDoctorReport {
        schema: COMFY_DOCTOR_SCHEMA.to_string(),
        endpoint: config.endpoint.clone(),
        available: false,
        status: "unavailable".to_string(),
        code: None,
        server_version: None,
        server_os: None,
        devices: Vec::new(),
        checkpoints: Vec::new(),
        duration_ms: 0,
    };
    match probe_system_stats(&client) {
        Ok(probe) => {
            let checkpoints = fetch_checkpoint_names(&client).unwrap_or_default();
            ComfyDoctorReport {
                available: true,
                status: "available".to_string(),
                server_version: Some(probe.version),
                server_os: Some(probe.os),
                devices: probe.devices,
                checkpoints: checkpoints.into_iter().take(256).collect(),
                ..base
            }
        }
        Err(e) => ComfyDoctorReport {
            status: if e.code == COMFY_INCOMPATIBLE {
                "incompatible".to_string()
            } else {
                "unavailable".to_string()
            },
            code: Some(e.code.to_string()),
            ..base
        },
    }
    .with_duration(started)
}

impl ComfyDoctorReport {
    fn with_duration(mut self, started: Instant) -> Self {
        self.duration_ms = started.elapsed().as_millis() as u64;
        self
    }
}
