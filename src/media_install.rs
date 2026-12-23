//! Private headless ComfyUI installation from a pinned,
//! grant-bound plan (SAI-232, key P02 of Media
//! 2026-12-23 v2; `doc-010` / `decision-009`).
//!
//! Saiakera is the provisioning authority, **not** a
//! Python resolver and not a global Python mutator: the
//! pinned `comfy-cli` (1.33.0) drives the supported
//! install route (`comfy install --fast-deps`, i.e. uv
//! resolution) against an **explicit private workspace**
//! inside a staged store directory, with a sanitized
//! environment (no inherited `VIRTUAL_ENV`, no
//! `PYTHONPATH`, stage-local home/cache/python dirs), so
//! neither an active global venv, the global Python, nor
//! comfy-cli's implicit recent-workspace precedence can
//! redirect the install. No frontend, Electron, driver
//! install or elevation is involved or required.
//!
//! The on-disk transaction mirrors the managed FFmpeg
//! install (SAI-215) step for step — cache lock, stale
//! stage clearing, private 0700 staging, a real probe of
//! the staged tree, then commit in recoverable order
//! (immutable version directory, active selection,
//! history receipt) — extended from a file bundle to a
//! provisioned workspace. The post-install probe reuses
//! the SAI-225 execution adapter read-only (`doctor` +
//! catalog snapshot); this module never rewrites it. An
//! interrupted install publishes nothing before the
//! version rename, so the active runtime is unchanged.
//!
//! The SAI-226 lifecycle contract is reused through
//! [`ComfyRuntimeAdapter`]: discovery lists retained
//! version manifests, verification re-observes one
//! manifest under its identity, and the desired profile
//! is [`crate::provider_lifecycle::DesiredProfile::comfy_runtime`].
//! Dependency locking stays with SAI-230
//! ([`crate::media_deps`]); execution stays with SAI-225
//! ([`crate::media_comfy`]).

use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::jobs::{JobError, MaintenanceGrant, PERMISSION_DENIED};
use crate::media_comfy::{ComfyConfig, fetch_catalog_snapshot};
use crate::media_deps::ToolObservation;
use crate::provider_lifecycle::{
    LIFECYCLE_VERIFY_FAILED, LifecycleError, ObservedInstance, ProviderAdapter,
};

/// Schema of the read-only install plan (SAI-232).
pub const COMFY_INSTALL_PLAN_SCHEMA: &str = "saiakera.comfy-install-plan.v1";
/// Schema of the install receipt (SAI-232).
pub const COMFY_INSTALL_RECEIPT_SCHEMA: &str = "saiakera.comfy-install-receipt.v1";
/// Schema of the install status report (SAI-232).
pub const COMFY_INSTALL_STATUS_SCHEMA: &str = "saiakera.comfy-install-status.v1";
/// Schema of the per-version manifest (SAI-232).
pub const COMFY_INSTALL_MANIFEST_SCHEMA: &str = "saiakera.comfy-install-manifest.v1";
/// Schema of the active selection document (SAI-232).
pub const COMFY_INSTALL_ACTIVE_SCHEMA: &str = "saiakera.comfy-install-active.v1";
/// Schema of the store history document (SAI-232).
pub const COMFY_INSTALL_HISTORY_SCHEMA: &str = "saiakera.comfy-install-history.v1";
/// Schema of the store reconciliation report (SAI-234).
pub const COMFY_INSTALL_RECONCILE_SCHEMA: &str = "saiakera.comfy-install-reconcile.v1";
/// Pinned comfy-cli version this installer drives.
pub const PINNED_COMFY_CLI_VERSION: &str = "1.33.0";
/// Approved minimal-profile ComfyUI version.
pub const MINIMAL_COMFYUI_VERSION: &str = "0.49.3";
/// Approved minimal-profile ComfyUI commit (tag `v0.49.3`).
pub const MINIMAL_COMFYUI_COMMIT: &str = "a75193d3fb7218b5bc53d8be6f2542a6cbcc5def";
/// Approved minimal-profile ComfyUI repository.
pub const MINIMAL_COMFYUI_URL: &str = "https://github.com/comfyanonymous/ComfyUI.git";
/// Approved minimal-profile checkpoint filename.
pub const MINIMAL_CHECKPOINT_NAME: &str = "v1-5-pruned-emaonly.safetensors";
/// Approved minimal-profile checkpoint URL.
pub const MINIMAL_CHECKPOINT_URL: &str = "https://huggingface.co/runwayml/stable-diffusion-v1-5/resolve/main/v1-5-pruned-emaonly.safetensors";
/// Approved minimal-profile checkpoint size in bytes
/// (observed at the SAI-225 real run; re-verified here).
pub const MINIMAL_CHECKPOINT_SIZE_BYTES: u64 = 4_265_146_304;
/// CUDA toolkit major.minor the minimal profile installs for.
pub const MINIMAL_CUDA_VERSION: &str = "12.6";
/// Declared Python series the uv route resolves into the
/// private stage (`UV_PYTHON`), never the global Python.
pub const INSTALL_PYTHON_SERIES: &str = "3.12";
/// Default download budget for the minimal profile: the
/// clone, the uv wheel cache, managed Python and the
/// checkpoint, with headroom, all declared in the plan.
/// Sized from the SAI-232 real leg, where the observed
/// proxy (uv cache + git + checkpoint) was 20.8 GB.
pub const MINIMAL_DOWNLOAD_BUDGET_BYTES: u64 = 24_000_000_000;
/// Default expanded-disk budget for the minimal profile:
/// workspace + venv + checkpoint + staged tooling.
pub const MINIMAL_DISK_BUDGET_BYTES: u64 = 32_000_000_000;
/// Nodes the staged probe requires in the real catalog.
pub const MINIMAL_REQUIRED_NODES: [&str; 5] = [
    "CheckpointLoaderSimple",
    "KSampler",
    "EmptyLatentImage",
    "VAEDecode",
    "SaveImage",
];
/// Stable code: a required upstream tool is absent.
pub const COMFY_INSTALL_TOOL_MISSING: &str = "comfy_install_tool_missing";
/// Stable code: comfy-cli is present but not the pinned
/// version; the installer refuses to drive another one.
pub const COMFY_INSTALL_TOOL_MISMATCH: &str = "comfy_install_tool_mismatch";
/// Stable code: the reviewed plan no longer matches the
/// request, toolchain or target it is presented with.
pub const COMFY_INSTALL_STALE_PLAN: &str = "comfy_install_stale_plan";
/// Stable code: the request itself is malformed.
pub const COMFY_INSTALL_INVALID_REQUEST: &str = "comfy_install_invalid_request";
/// Stable code: observed download or staged bytes exceed
/// the grant-bound budgets; nothing was committed.
pub const COMFY_INSTALL_BUDGET_EXCEEDED: &str = "comfy_install_budget_exceeded";
/// Stable code: the upstream installer ran and failed,
/// timed out or produced an incomplete workspace.
pub const COMFY_INSTALL_PROVISION_FAILED: &str = "comfy_install_provision_failed";
/// Stable code: the staged workspace failed the real
/// headless probe (server, catalog or required nodes).
pub const COMFY_INSTALL_PROBE_FAILED: &str = "comfy_install_probe_failed";
/// Stable code: no installed runtime (or named rollback
/// generation) exists in the store.
pub const COMFY_INSTALL_NOT_INSTALLED: &str = "comfy_install_not_installed";
/// Stable code: a simulated crash stopped the install
/// exactly at the named commit seam (tests only).
pub const COMFY_INSTALL_INJECTED_CRASH: &str = "comfy_install_injected_crash";
/// Maximum approved sources in one install request.
pub const MAX_INSTALL_SOURCES: usize = 8;
/// Default wall-clock bound for one installer run.
pub const DEFAULT_INSTALL_TIMEOUT: Duration = Duration::from_secs(1800);
/// Default wall-clock bound for the staged headless probe.
pub const DEFAULT_PROBE_TIMEOUT: Duration = Duration::from_secs(240);

fn job_err(code: &'static str, message: impl Into<String>) -> JobError {
    JobError {
        code,
        message: message.into(),
        path: None,
    }
}

fn install_err(code: &'static str, detail: String) -> JobError {
    job_err(code, detail)
}

fn blake3_hex(bytes: &[u8]) -> String {
    blake3::hash(bytes).to_hex().to_string()
}

fn canonical_string(value: &Value) -> String {
    match value {
        Value::Null => "null".to_string(),
        Value::Bool(flag) => flag.to_string(),
        Value::Number(number) => number.to_string(),
        Value::String(text) => serde_json::to_string(text).unwrap_or_default(),
        Value::Array(items) => {
            let parts: Vec<String> = items.iter().map(canonical_string).collect();
            format!("[{}]", parts.join(","))
        }
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            let parts: Vec<String> = keys
                .into_iter()
                .map(|key| {
                    format!(
                        "{}:{}",
                        serde_json::to_string(key).unwrap_or_default(),
                        canonical_string(&map[key])
                    )
                })
                .collect();
            format!("{{{}}}", parts.join(","))
        }
    }
}

fn canonical_digest(value: &Value) -> String {
    blake3_hex(canonical_string(value).as_bytes())
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    text.chars().take(max_chars).collect()
}

fn truncate_tail_lines(bytes: &[u8], lines: usize) -> String {
    let text = String::from_utf8_lossy(bytes).into_owned();
    let kept: Vec<&str> = text.lines().rev().take(lines).collect();
    let mut tail: Vec<&str> = kept.into_iter().rev().collect();
    tail.reverse();
    truncate_chars(&tail.join(" | "), 600)
}

/// One approved install source, pinned verbatim in the
/// plan a grant binds: kind (`comfyui` or `checkpoint`),
/// the exact URL fetched, its exact reference (commit
/// for the repository, filename for a checkpoint) and
/// optional expected size/digest re-verified after the
/// fetch. Nothing outside the declared sources is
/// fetched by Saiakera itself; the upstream installer
/// resolves only what the pinned route resolves.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ApprovedSource {
    /// Source kind: `comfyui` or `checkpoint`.
    pub kind: String,
    /// Exact URL fetched, verbatim.
    pub url: String,
    /// Exact reference: git commit for `comfyui`, target
    /// filename for `checkpoint`.
    pub reference: String,
    /// Expected byte size when pinned; re-verified.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_size_bytes: Option<u64>,
    /// Expected blake3 (64 hex) when pinned; re-verified.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_blake3: Option<String>,
}

/// Simulated crash seams for install tests (SAI-215
/// parity): returning at a seam leaves exactly the files
/// a real crash there would leave. The CLI never sets one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ComfyInstallCrashPoint {
    /// After provisioning the stage (nothing committed).
    AfterStage,
    /// After the version rename (active untouched).
    AfterVersionCommit,
    /// After the active-selection write (history pending).
    AfterActiveWrite,
}

/// One private-install request. The plan digest binds
/// every field except the simulated crash seam; the
/// explicit grant at apply time additionally covers the
/// target store, both budgets and the reviewed digest.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ComfyInstallRequest {
    /// Private store root the runtime installs into
    /// (the grant-bound target; never a global path).
    pub target_cache_dir: PathBuf,
    /// Approved sources, 1..=8, at most one `comfyui`.
    pub sources: Vec<ApprovedSource>,
    /// Download budget in bytes (clone + wheel cache +
    /// managed Python + checkpoints, observed honestly).
    pub download_budget_bytes: u64,
    /// Expanded staged-disk budget in bytes.
    pub disk_budget_bytes: u64,
    /// Simulated crash seam (tests only; CLI never sets).
    pub crash_after: Option<ComfyInstallCrashPoint>,
}

/// The approved minimal profile (SAI-232 AC3): pinned
/// ComfyUI commit + pinned SD1.5 checkpoint on an NVIDIA
/// host, with declared bounded budgets.
pub fn minimal_install_request(target_cache_dir: PathBuf) -> ComfyInstallRequest {
    ComfyInstallRequest {
        target_cache_dir,
        sources: vec![
            ApprovedSource {
                kind: "comfyui".to_string(),
                url: MINIMAL_COMFYUI_URL.to_string(),
                reference: MINIMAL_COMFYUI_COMMIT.to_string(),
                expected_size_bytes: None,
                expected_blake3: None,
            },
            ApprovedSource {
                kind: "checkpoint".to_string(),
                url: MINIMAL_CHECKPOINT_URL.to_string(),
                reference: MINIMAL_CHECKPOINT_NAME.to_string(),
                expected_size_bytes: Some(MINIMAL_CHECKPOINT_SIZE_BYTES),
                // Pinned from the SAI-232 real-leg receipt
                // (official runwayml file at the exact
                // SAI-225-observed size); re-verified after
                // every future download.
                expected_blake3: Some(
                    "2da04f4a2d5a205c9422c871eca1e93670e843d48752b4d35ab782d002e5dcae".to_string(),
                ),
            },
        ],
        download_budget_bytes: MINIMAL_DOWNLOAD_BUDGET_BYTES,
        disk_budget_bytes: MINIMAL_DISK_BUDGET_BYTES,
        crash_after: None,
    }
}

/// The per-user private ComfyUI store root: the explicit
/// override, else `$SAIAKERA_COMFY_CACHE`, else
/// `$XDG_CACHE_HOME/saiakera/comfy`, else
/// `$HOME/.cache/saiakera/comfy`. Resolving the root
/// writes nothing and never consults `PATH`.
pub fn comfy_cache_root(explicit: Option<&Path>) -> PathBuf {
    if let Some(dir) = explicit {
        return dir.to_path_buf();
    }
    if let Ok(value) = std::env::var("SAIAKERA_COMFY_CACHE")
        && !value.is_empty()
    {
        return PathBuf::from(value);
    }
    if let Ok(xdg) = std::env::var("XDG_CACHE_HOME")
        && !xdg.is_empty()
    {
        return PathBuf::from(xdg).join("saiakera").join("comfy");
    }
    if let Ok(home) = std::env::var("HOME")
        && !home.is_empty()
    {
        return PathBuf::from(home)
            .join(".cache")
            .join("saiakera")
            .join("comfy");
    }
    PathBuf::from(".cache").join("saiakera").join("comfy")
}

/// The upstream toolchain, by explicit paths: Saiakera
/// launches only the binaries the caller names (or the
/// trusted `comfy` / `uv` names found on an explicit
/// directory list), never a shell string.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ComfyInstallToolchain {
    /// Pinned `comfy-cli` binary (`comfy`), when resolved.
    pub comfy_cli: Option<PathBuf>,
    /// `uv` binary, when resolved.
    pub uv: Option<PathBuf>,
}

impl ComfyInstallToolchain {
    /// Toolchain from explicit paths.
    pub fn new(comfy_cli: Option<PathBuf>, uv: Option<PathBuf>) -> Self {
        Self { comfy_cli, uv }
    }

    /// Resolves the trusted `comfy` and `uv` names inside
    /// `dirs` (the process `PATH` when empty, like the
    /// SAI-214 candidate scan). Absence stays absence.
    pub fn from_path_dirs(dirs: &[PathBuf]) -> Self {
        let mut owned: Vec<PathBuf> = dirs.to_vec();
        if owned.is_empty()
            && let Some(path) = std::env::var_os("PATH")
        {
            owned = std::env::split_paths(&path).collect();
        }
        let find = |name: &str| -> Option<PathBuf> {
            owned
                .iter()
                .map(|dir| dir.join(name))
                .find(|candidate| candidate.is_file())
        };
        Self::new(find("comfy"), find("uv"))
    }
}

/// Work counters proving what a plan did not do:
/// planning runs only bounded version/help probes,
/// writes nothing and renders no project frame.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct InstallPlanCounters {
    /// Bounded tool probes run (version + help answers).
    pub tool_probes: u32,
    /// Files written: always zero for a plan.
    pub staging_writes: u32,
    /// Project world samples rendered: always zero.
    pub new_world_samples: u64,
}

/// The read-only install plan (SAI-232 AC1/AC2): pinned
/// tool observations (versions and install help), the
/// approved sources and budgets the grant binds, the
/// target store, unknowns and the `plan_digest` apply
/// must present unchanged. Computing it writes nothing.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ComfyInstallPlan {
    /// Plan schema (`saiakera.comfy-install-plan.v1`).
    pub schema: String,
    /// `"ready"` or `"degraded"` (a tool is missing or
    /// comfy-cli is not the pinned version).
    pub status: String,
    /// Always true: planning never installs anything.
    pub read_only: bool,
    /// Always false: planning touches no network.
    pub network: bool,
    /// Digest over request, target, budgets, sources
    /// and observed tool identities: apply re-derives it.
    pub plan_digest: String,
    /// Target store root the grant binds, as text.
    pub target_cache_dir: String,
    /// Approved sources, verbatim.
    pub sources: Vec<ApprovedSource>,
    /// Grant-bound download budget in bytes.
    pub download_budget_bytes: u64,
    /// Grant-bound expanded-disk budget in bytes.
    pub disk_budget_bytes: u64,
    /// Declared accelerated route (`nvidia`, CUDA series).
    pub accelerator: String,
    /// Declared Python series resolved inside the stage.
    pub python_series: String,
    /// Pinned comfy-cli version required by the plan.
    pub pinned_comfy_cli: String,
    /// Observed toolchain (comfy-cli then uv).
    pub toolchain: Vec<ToolObservation>,
    /// Nodes the staged probe requires in the real catalog.
    pub required_nodes: Vec<String>,
    /// Platform identity planning observed.
    pub platform: String,
    /// What could not be observed (missing tools, …).
    pub unknowns: Vec<String>,
    /// Observed work counters.
    pub counters: InstallPlanCounters,
}

fn valid_blake3_hex(text: &str) -> bool {
    text.len() == 64 && text.chars().all(|c| c.is_ascii_hexdigit())
}

fn validate_install_request(request: &ComfyInstallRequest) -> Result<(), JobError> {
    let invalid = |detail: String| install_err(COMFY_INSTALL_INVALID_REQUEST, detail);
    if request.target_cache_dir.as_os_str().is_empty() {
        return Err(invalid(
            "the target cache directory must not be empty".to_string(),
        ));
    }
    if request.sources.is_empty() || request.sources.len() > MAX_INSTALL_SOURCES {
        return Err(invalid(format!(
            "an install declares 1..={MAX_INSTALL_SOURCES} approved sources, got {}",
            request.sources.len()
        )));
    }
    let mut comfyui = 0usize;
    let mut checkpoint_bytes: u64 = 0;
    for source in &request.sources {
        match source.kind.as_str() {
            "comfyui" => comfyui += 1,
            "checkpoint" => {
                checkpoint_bytes =
                    checkpoint_bytes.saturating_add(source.expected_size_bytes.unwrap_or(0));
            }
            other => {
                return Err(invalid(format!(
                    "approved source kind `{other}` is not supported (comfyui|checkpoint)"
                )));
            }
        }
        if !source.url.starts_with("https://") || source.url.len() < 12 {
            return Err(invalid(format!(
                "approved source `{}` must be an https URL",
                source.url
            )));
        }
        if source.reference.trim().is_empty() || source.reference.len() > 512 {
            return Err(invalid(
                "an approved source reference must be 1..=512 chars".to_string(),
            ));
        }
        if let Some(digest) = &source.expected_blake3
            && !valid_blake3_hex(digest)
        {
            return Err(invalid(format!(
                "approved source `{}` expected blake3 is not 64 hex chars",
                source.url
            )));
        }
    }
    if comfyui != 1 {
        return Err(invalid(
            "an install declares exactly one comfyui source".to_string(),
        ));
    }
    if request.download_budget_bytes == 0 || request.disk_budget_bytes == 0 {
        return Err(invalid(
            "download and disk budgets must be explicit and nonzero; an unbudgeted install is refused"
                .to_string(),
        ));
    }
    if checkpoint_bytes > request.download_budget_bytes {
        return Err(invalid(format!(
            "approved checkpoints alone declare {checkpoint_bytes} bytes, over the {} byte download budget; raise the budget explicitly in a new plan",
            request.download_budget_bytes
        )));
    }
    if checkpoint_bytes > request.disk_budget_bytes {
        return Err(invalid(format!(
            "approved checkpoints alone declare {checkpoint_bytes} bytes, over the {} byte disk budget; raise the budget explicitly in a new plan",
            request.disk_budget_bytes
        )));
    }
    Ok(())
}

/// Output of one bounded tool run: the child never
/// outlives the call, streams are drained to the end
/// (past-bound bytes counted and discarded, never
/// blocking the child), and a timeout kills and reaps.
struct BoundedRun {
    success: bool,
    timed_out: bool,
    stdout_kept: Vec<u8>,
    stderr_kept: Vec<u8>,
    stdout_bytes: u64,
    stderr_bytes: u64,
}

const RUN_KEEP_BYTES: usize = 1024 * 1024;

fn drain_counted<R: Read>(mut pipe: R) -> (Vec<u8>, u64) {
    let mut kept: Vec<u8> = Vec::new();
    let mut total: u64 = 0;
    let mut buf = [0u8; 8192];
    loop {
        match pipe.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                total += n as u64;
                if kept.len() < RUN_KEEP_BYTES {
                    let room = RUN_KEEP_BYTES - kept.len();
                    kept.extend_from_slice(&buf[..n.min(room)]);
                }
            }
        }
    }
    (kept, total)
}

fn run_bounded(
    program: &Path,
    args: &[String],
    cwd: Option<&Path>,
    env: Option<&[(std::ffi::OsString, std::ffi::OsString)]>,
    timeout: Duration,
) -> Result<BoundedRun, JobError> {
    let started = Instant::now();
    let failed = |message: String| {
        install_err(
            COMFY_INSTALL_PROVISION_FAILED,
            format!("could not run {}: {message}", program.display()),
        )
    };
    let mut command = Command::new(program);
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(dir) = cwd {
        command.current_dir(dir);
    }
    if let Some(pairs) = env {
        command.env_clear();
        for (key, value) in pairs {
            command.env(key, value);
        }
    }
    let mut child = command.spawn().map_err(|e| failed(e.to_string()))?;
    let Some(stdout_pipe) = child.stdout.take() else {
        let _ = child.kill();
        let _ = child.wait();
        return Err(failed("stdout is unavailable".to_string()));
    };
    let Some(stderr_pipe) = child.stderr.take() else {
        let _ = child.kill();
        let _ = child.wait();
        return Err(failed("stderr is unavailable".to_string()));
    };
    let deadline = started + timeout;
    let (stdout_kept, stdout_bytes, stderr_kept, stderr_bytes, status, timed_out) =
        std::thread::scope(|scope| {
            let out_thread = scope.spawn(move || drain_counted(stdout_pipe));
            let err_thread = scope.spawn(move || drain_counted(stderr_pipe));
            let mut timed_out = false;
            let status = loop {
                match child.try_wait() {
                    Ok(Some(status)) => break Some(status),
                    Ok(None) => {
                        if Instant::now() >= deadline {
                            timed_out = true;
                            let _ = child.kill();
                            break child.wait().ok();
                        }
                        std::thread::sleep(Duration::from_millis(25));
                    }
                    Err(_) => {
                        let _ = child.kill();
                        break child.wait().ok();
                    }
                }
            };
            let (stdout_kept, stdout_bytes) = out_thread.join().unwrap_or_default();
            let (stderr_kept, stderr_bytes) = err_thread.join().unwrap_or_default();
            (
                stdout_kept,
                stdout_bytes,
                stderr_kept,
                stderr_bytes,
                status,
                timed_out,
            )
        });
    Ok(BoundedRun {
        success: status.is_some_and(|s| s.success()) && !timed_out,
        timed_out,
        stdout_kept,
        stderr_kept,
        stdout_bytes,
        stderr_bytes,
    })
}

/// Extracts a dotted version (`1.33.0`) from tool output:
/// comfy-cli answers `--version` with a JSON envelope on
/// a pipe, uv with plain text; both end at the first
/// `major.minor.patch` token. `None` stays `unknown`.
fn parse_version_token(bytes: &[u8]) -> Option<String> {
    let text = String::from_utf8_lossy(bytes).into_owned();
    if let Ok(document) = serde_json::from_str::<Value>(&text)
        && let Some(version) = document.get("version").and_then(Value::as_str).or_else(|| {
            document
                .get("data")
                .and_then(|data| data.get("version"))
                .and_then(Value::as_str)
        })
    {
        return Some(version.trim().to_string());
    }
    let chars: Vec<char> = text.chars().collect();
    let mut i = 0;
    while i + 4 < chars.len() {
        if chars[i].is_ascii_digit() {
            let start = i;
            let mut j = i;
            while j < chars.len() && (chars[j].is_ascii_digit() || chars[j] == '.') {
                j += 1;
            }
            let token: String = chars[start..j].iter().collect();
            let parts = token.split('.').count();
            if parts >= 2 && token.chars().all(|c| c.is_ascii_digit() || c == '.') {
                return Some(token.trim_matches('.').to_string());
            }
            i = j;
        } else {
            i += 1;
        }
    }
    None
}

/// Observes one toolchain binary: path as resolved,
/// version as reported, and — for comfy-cli — whether
/// its `install --help` answers, so the supported route
/// is inspected evidence, never assumed. Absence is
/// data in the plan, not an error.
fn observe_install_tool(
    tool: &str,
    program: &Option<PathBuf>,
    help_args: Option<&[&str]>,
    help_needle: Option<&str>,
    probes: &mut u32,
) -> ToolObservation {
    let missing = |detail: String| ToolObservation {
        tool: tool.to_string(),
        path: None,
        version: "unknown".to_string(),
        status: "missing".to_string(),
        detail,
    };
    let Some(path) = program else {
        return missing(format!(
            "no `{tool}` binary was resolved; Saiakera launches only named binaries"
        ));
    };
    if !path.is_file() {
        return ToolObservation {
            tool: tool.to_string(),
            path: Some(path.display().to_string()),
            version: "unknown".to_string(),
            status: "missing".to_string(),
            detail: format!(
                "the named `{tool}` binary `{}` is not a file",
                path.display()
            ),
        };
    }
    *probes += 1;
    let timeout = Duration::from_secs(30);
    let version = run_bounded(&path, &["--version".to_string()], None, None, timeout)
        .ok()
        .and_then(|run| parse_version_token(&run.stdout_kept))
        .unwrap_or_else(|| "unknown".to_string());
    let mut detail = "the binary answered its version probe".to_string();
    let mut status = "observed".to_string();
    if let (Some(args), Some(needle)) = (help_args, help_needle) {
        *probes += 1;
        let rendered: Vec<String> = args.iter().map(|text| text.to_string()).collect();
        match run_bounded(&path, &rendered, None, None, timeout) {
            Ok(run) if run.success => {
                let text = String::from_utf8_lossy(&run.stdout_kept).into_owned()
                    + &String::from_utf8_lossy(&run.stderr_kept);
                if text.contains(needle) {
                    detail = format!(
                        "the binary answered its version probe and `{}` help names `{needle}`",
                        args.join(" ")
                    );
                } else {
                    status = "unsupported".to_string();
                    detail = format!(
                        "the `{}` help answered but does not name `{needle}`; the supported install route is not present",
                        args.join(" ")
                    );
                }
            }
            _ => {
                status = "unsupported".to_string();
                detail = format!(
                    "the `{}` help did not answer successfully; the supported install route is not present",
                    args.join(" ")
                );
            }
        }
    }
    ToolObservation {
        tool: tool.to_string(),
        path: Some(path.display().to_string()),
        version,
        status,
        detail,
    }
}

/// The sanitized environment every installer/probe child
/// runs under: nothing inherited except `PATH` (so the
/// named `uv` stays resolvable for comfy-cli's uv route)
/// and locale; home, caches, uv python installs and temp
/// all point inside the private stage. An active global
/// venv, `PYTHONPATH`, pip settings and comfy-cli's
/// persisted recent-workspace state therefore cannot
/// redirect or leak into the install.
fn sanitized_env(stage: &Path) -> Vec<(std::ffi::OsString, std::ffi::OsString)> {
    use std::ffi::OsString;
    let mut env: Vec<(OsString, OsString)> = Vec::new();
    let mut push = |key: &str, value: OsString| env.push((OsString::from(key), value));
    push("PATH", std::env::var_os("PATH").unwrap_or_default());
    push("HOME", stage.join(".sai-home").into_os_string());
    push("XDG_CACHE_HOME", stage.join(".cache").into_os_string());
    push("XDG_CONFIG_HOME", stage.join(".config").into_os_string());
    push("XDG_DATA_HOME", stage.join(".local-share").into_os_string());
    push("UV_CACHE_DIR", stage.join(".uv-cache").into_os_string());
    push(
        "UV_PYTHON_INSTALL_DIR",
        stage.join(".uv-python").into_os_string(),
    );
    push("UV_PYTHON", OsString::from(INSTALL_PYTHON_SERIES));
    push("TMPDIR", stage.join(".tmp").into_os_string());
    push(
        "LANG",
        std::env::var_os("LANG").unwrap_or_else(|| OsString::from("C.UTF-8")),
    );
    push("TERM", OsString::from("dumb"));
    env
}

/// Computes the read-only install plan (SAI-232 AC1/AC2):
/// validates the request, observes the pinned toolchain
/// (versions + install help), and digests request,
/// target, budgets, sources and tool identities so the
/// explicit grant at apply binds exactly what was
/// reviewed. Writes nothing; absence degrades to
/// `status: "degraded"` with named unknowns.
pub fn plan_comfy_install(
    request: &ComfyInstallRequest,
    toolchain: &ComfyInstallToolchain,
) -> Result<ComfyInstallPlan, JobError> {
    validate_install_request(request)?;
    let mut probes: u32 = 0;
    let comfy_obs = observe_install_tool(
        "comfy-cli",
        &toolchain.comfy_cli,
        Some(&["install", "--help"]),
        Some("--fast-deps"),
        &mut probes,
    );
    let uv_obs = observe_install_tool("uv", &toolchain.uv, None, None, &mut probes);
    let mut unknowns: Vec<String> = Vec::new();
    let mut ready = true;
    if comfy_obs.status != "observed" {
        ready = false;
        unknowns.push(format!(
            "comfy-cli is {} ({}); the pinned {} route cannot be driven",
            comfy_obs.status, comfy_obs.detail, PINNED_COMFY_CLI_VERSION
        ));
    } else if comfy_obs.version != PINNED_COMFY_CLI_VERSION {
        ready = false;
        unknowns.push(format!(
            "comfy-cli {} is present but the plan pins {PINNED_COMFY_CLI_VERSION}; a different version is refused instead of driven on hope",
            comfy_obs.version
        ));
    }
    if uv_obs.status != "observed" {
        ready = false;
        unknowns.push(format!(
            "uv is {} ({}); the supported resolver route is unavailable",
            uv_obs.status, uv_obs.detail
        ));
    }
    let plan_digest = canonical_digest(&serde_json::json!({
        "target_cache_dir": request.target_cache_dir.display().to_string(),
        "sources": serde_json::to_value(&request.sources).unwrap_or(Value::Null),
        "download_budget_bytes": request.download_budget_bytes,
        "disk_budget_bytes": request.disk_budget_bytes,
        "accelerator": format!("nvidia-cuda{MINIMAL_CUDA_VERSION}"),
        "python_series": INSTALL_PYTHON_SERIES,
        "pinned_comfy_cli": PINNED_COMFY_CLI_VERSION,
        "comfy_cli": {"path": comfy_obs.path, "version": comfy_obs.version, "status": comfy_obs.status},
        "uv": {"path": uv_obs.path, "version": uv_obs.version, "status": uv_obs.status},
        "platform": crate::project::current_platform(),
    }));
    Ok(ComfyInstallPlan {
        schema: COMFY_INSTALL_PLAN_SCHEMA.to_string(),
        status: if ready { "ready" } else { "degraded" }.to_string(),
        read_only: true,
        network: false,
        plan_digest,
        target_cache_dir: request.target_cache_dir.display().to_string(),
        sources: request.sources.clone(),
        download_budget_bytes: request.download_budget_bytes,
        disk_budget_bytes: request.disk_budget_bytes,
        accelerator: format!("nvidia-cuda{MINIMAL_CUDA_VERSION}"),
        python_series: INSTALL_PYTHON_SERIES.to_string(),
        pinned_comfy_cli: PINNED_COMFY_CLI_VERSION.to_string(),
        toolchain: vec![comfy_obs, uv_obs],
        required_nodes: MINIMAL_REQUIRED_NODES
            .iter()
            .map(|node| node.to_string())
            .collect(),
        platform: crate::project::current_platform(),
        unknowns,
        counters: InstallPlanCounters {
            tool_probes: probes,
            staging_writes: 0,
            new_world_samples: 0,
        },
    })
}

/// Expanded byte size of a tree, without following
/// symlinks (a link counts its own length). Zero for a
/// missing root; reported, never invented.
fn tree_bytes(root: &Path) -> u64 {
    let mut total: u64 = 0;
    let mut stack: Vec<PathBuf> = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(metadata) = fs::symlink_metadata(&path) else {
                continue;
            };
            if metadata.file_type().is_symlink() {
                total = total.saturating_add(metadata.len());
            } else if metadata.is_dir() {
                stack.push(path);
            } else if metadata.is_file() {
                total = total.saturating_add(metadata.len());
            }
        }
    }
    total
}

/// Streams one file through blake3 (checkpoint-sized
/// files included) and returns size + digest.
fn hashed_file(path: &Path) -> Result<(u64, String), JobError> {
    let mut file = fs::File::open(path).map_err(|e| {
        install_err(
            COMFY_INSTALL_PROVISION_FAILED,
            format!("cannot open {}: {e}", path.display()),
        )
    })?;
    let mut hasher = blake3::Hasher::new();
    let mut total: u64 = 0;
    let mut buf = [0u8; 1024 * 1024];
    loop {
        let n = file.read(&mut buf).map_err(|e| {
            install_err(
                COMFY_INSTALL_PROVISION_FAILED,
                format!("cannot read {}: {e}", path.display()),
            )
        })?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        total += n as u64;
    }
    Ok((total, hasher.finalize().to_hex().to_string()))
}

/// Finds `filename` under `workspace/models` (bounded
/// walk, symlinks not followed): the model download
/// route's exact landing spot is upstream's choice, so
/// the provisioner proves the file by name instead of
/// guessing its directory.
fn find_checkpoint(workspace: &Path, filename: &str) -> Option<PathBuf> {
    let models = workspace.join("models");
    let mut stack: Vec<PathBuf> = vec![models];
    let mut visited: usize = 0;
    while let Some(dir) = stack.pop() {
        visited += 1;
        if visited > 512 {
            return None;
        }
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() && !path.is_symlink() {
                stack.push(path);
            } else if path.file_name().is_some_and(|name| name == filename) {
                return Some(path);
            }
        }
    }
    None
}

/// One observed checkpoint inside the staged workspace:
/// filename, exact size and streamed blake3.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CheckpointObservation {
    /// Checkpoint filename, verbatim.
    pub filename: String,
    /// Exact file size in bytes.
    pub size_bytes: u64,
    /// Blake3 of the exact file bytes.
    pub blake3: String,
}

/// What provisioning the stage actually observed: the
/// versions the upstream install landed, checkpoint
/// identities re-verified against the approved sources,
/// the honest download proxy (uv cache + git objects +
/// checkpoint bytes), and the runs/duration spent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProvisionObservation {
    /// ComfyUI version observed (`unknown` before probe).
    pub comfyui_version: String,
    /// ComfyUI commit observed from the workspace git
    /// checkout (`unknown` when unobservable).
    pub comfyui_commit: String,
    /// Workspace Python version (`unknown` when unobserved).
    pub python_version: String,
    /// Workspace torch version (`unknown` when unobserved).
    pub torch_version: String,
    /// Checkpoints observed, in source order.
    pub checkpoints: Vec<CheckpointObservation>,
    /// Download proxy: staged uv cache + `.git` + checkpoints.
    pub download_bytes_observed: u64,
    /// Bytes the stage-local uv cache held at measure time.
    pub uv_cache_bytes: u64,
    /// Upstream installer runs attempted.
    pub comfy_cli_runs: u32,
    /// Provisioning wall-clock milliseconds.
    pub duration_ms: u64,
}

/// What the staged headless probe actually observed
/// through the SAI-225 read-only adapter: a compatible
/// server answered, its version/devices, and the real
/// catalog with node count and revision.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProbeObservation {
    /// Server version from `/system_stats`.
    pub server_version: String,
    /// Device names the server reported.
    pub devices: Vec<String>,
    /// Nodes in the fetched real catalog snapshot.
    pub node_count: usize,
    /// Canonical catalog revision of that snapshot.
    pub catalog_revision: String,
    /// Checkpoint filenames the server catalogs.
    pub checkpoints: Vec<String>,
    /// Node class types the fetched catalog carries, in
    /// sorted order (SAI-234: the exact set a staged
    /// recipe smoke verifies against; empty only when a
    /// provisioner cannot observe the catalog verbatim,
    /// which the smoke then refuses as unverified).
    pub cataloged_nodes: Vec<String>,
    /// Model filenames the fetched catalog carries, in
    /// sorted order (SAI-234 smoke evidence).
    pub cataloged_models: Vec<String>,
    /// Whole probe wall-clock milliseconds.
    pub duration_ms: u64,
}

/// The provisioning seam: land a workspace in the stage
/// and prove it headlessly. The transaction core owns
/// budgets, staging, commit order and receipts; a
/// provisioner owns only how the bytes arrive and how
/// the staged tree is probed. Tests substitute fakes;
/// production uses [`ComfyCliProvisioner`].
pub trait ComfyProvisioner: Send + Sync {
    /// Provisions `workspace` (inside the private stage)
    /// from the plan's approved sources.
    fn provision(
        &self,
        stage: &Path,
        workspace: &Path,
        plan: &ComfyInstallPlan,
    ) -> Result<ProvisionObservation, JobError>;
    /// Probes the staged workspace headlessly (no
    /// frontend): the server must answer the SAI-225
    /// doctor and catalog it with the required nodes.
    fn probe(
        &self,
        stage: &Path,
        workspace: &Path,
        plan: &ComfyInstallPlan,
    ) -> Result<ProbeObservation, JobError>;
}

/// Production provisioner: pinned comfy-cli with the
/// explicit-workspace uv route, then the SAI-225
/// doctor/catalog probe over a loopback server launched
/// from the staged workspace's own venv, stopped before
/// returning. Every child runs sanitized, stdin closed,
/// bounded and reaped.
#[derive(Clone, Debug)]
pub struct ComfyCliProvisioner {
    comfy_cli: PathBuf,
    uv: PathBuf,
    install_timeout: Duration,
    probe_timeout: Duration,
}

impl ComfyCliProvisioner {
    /// Provisioner over explicit tool paths with the
    /// default bounds ([`DEFAULT_INSTALL_TIMEOUT`] /
    /// [`DEFAULT_PROBE_TIMEOUT`]).
    pub fn new(comfy_cli: PathBuf, uv: PathBuf) -> Self {
        Self {
            comfy_cli,
            uv,
            install_timeout: DEFAULT_INSTALL_TIMEOUT,
            probe_timeout: DEFAULT_PROBE_TIMEOUT,
        }
    }

    /// Provisioner with explicit wall-clock bounds.
    pub fn with_timeouts(
        comfy_cli: PathBuf,
        uv: PathBuf,
        install_timeout: Duration,
        probe_timeout: Duration,
    ) -> Self {
        Self {
            comfy_cli,
            uv,
            install_timeout,
            probe_timeout,
        }
    }

    fn comfy_run(
        &self,
        stage: &Path,
        workspace: &Path,
        tail: &[String],
        timeout: Duration,
    ) -> Result<(BoundedRun, Vec<(std::ffi::OsString, std::ffi::OsString)>), JobError> {
        let env = sanitized_env(stage);
        let mut args: Vec<String> = vec![
            "--workspace".to_string(),
            workspace.display().to_string(),
            "--skip-prompt".to_string(),
            "--json".to_string(),
            "--where".to_string(),
            "local".to_string(),
        ];
        args.extend(tail.iter().cloned());
        let _ = &self.uv;
        let run = run_bounded(&self.comfy_cli, &args, None, Some(&env), timeout)?;
        Ok((run, env))
    }

    fn run_refused(&self, what: &str, run: &BoundedRun) -> JobError {
        install_err(
            COMFY_INSTALL_PROVISION_FAILED,
            format!(
                "{what} failed (success={}, timed_out={}, stdout {} bytes, stderr {} bytes): stdout tail: {}; stderr tail: {}",
                run.success,
                run.timed_out,
                run.stdout_bytes,
                run.stderr_bytes,
                truncate_tail_lines(&run.stdout_kept, 3),
                truncate_tail_lines(&run.stderr_kept, 3)
            ),
        )
    }
}

impl ComfyProvisioner for ComfyCliProvisioner {
    fn provision(
        &self,
        stage: &Path,
        workspace: &Path,
        plan: &ComfyInstallPlan,
    ) -> Result<ProvisionObservation, JobError> {
        let started = Instant::now();
        let provision_failed = |detail: String| install_err(COMFY_INSTALL_PROVISION_FAILED, detail);
        for dir in [
            stage.join(".sai-home"),
            stage.join(".cache"),
            stage.join(".config"),
            stage.join(".local-share"),
            stage.join(".uv-cache"),
            stage.join(".uv-python"),
            stage.join(".tmp"),
        ]
        .iter()
        {
            fs::create_dir_all(dir)
                .map_err(|e| provision_failed(format!("cannot create {}: {e}", dir.display())))?;
        }
        let comfyui_source = plan
            .sources
            .iter()
            .find(|source| source.kind == "comfyui")
            .ok_or_else(|| provision_failed("the plan declares no comfyui source".to_string()))?;
        // comfy-cli 1.33.0 accepts `--commit` only with
        // `--version nightly` (observed on the SAI-232
        // real leg: a bare `--commit` is a usage error);
        // the commit sha remains the exact pin either way.
        let mut args: Vec<String> = vec![
            "install".to_string(),
            "--url".to_string(),
            comfyui_source.url.clone(),
            "--version".to_string(),
            "nightly".to_string(),
            "--commit".to_string(),
            comfyui_source.reference.clone(),
            "--nvidia".to_string(),
            "--cuda-version".to_string(),
            MINIMAL_CUDA_VERSION.to_string(),
            "--fast-deps".to_string(),
        ];
        let (run, _env) = self.comfy_run(stage, workspace, &args, self.install_timeout)?;
        let mut runs: u32 = 1;
        if !run.success {
            return Err(self.run_refused("comfy install (uv route)", &run));
        }
        if !workspace.join("main.py").is_file() {
            return Err(provision_failed(format!(
                "comfy install reported success but {} is not a ComfyUI workspace (no main.py); the staged tree is refused",
                workspace.display()
            )));
        }
        args.clear();
        let _ = &args;

        // Checkpoints: each approved source downloads
        // through the same pinned route into the explicit
        // workspace, then is located and re-verified
        // (size and blake3) against its pinned expectation.
        let mut checkpoints: Vec<CheckpointObservation> = Vec::new();
        let mut checkpoint_bytes: u64 = 0;
        for source in plan.sources.iter().filter(|s| s.kind == "checkpoint") {
            let mut dl_args: Vec<String> = vec![
                "model".to_string(),
                "download".to_string(),
                "--url".to_string(),
                source.url.clone(),
                "--type".to_string(),
                "checkpoints".to_string(),
                "--filename".to_string(),
                source.reference.clone(),
            ];
            let (run, _env) = self.comfy_run(stage, workspace, &dl_args, self.install_timeout)?;
            runs += 1;
            if !run.success {
                return Err(self.run_refused("comfy model download", &run));
            }
            let found = match find_checkpoint(workspace, &source.reference) {
                Some(path) => path,
                None => {
                    // Second supported landing: an explicit
                    // workspace-relative model path.
                    dl_args.push("--relative-path".to_string());
                    dl_args.push("models/checkpoints".to_string());
                    let (run2, _env2) =
                        self.comfy_run(stage, workspace, &dl_args, self.install_timeout)?;
                    runs += 1;
                    if !run2.success {
                        return Err(self.run_refused("comfy model download (relative path)", &run2));
                    }
                    match find_checkpoint(workspace, &source.reference) {
                        Some(path) => path,
                        None => {
                            return Err(provision_failed(format!(
                                "checkpoint `{}` was not found under {} after download; the staged tree is refused",
                                source.reference,
                                workspace.join("models").display()
                            )));
                        }
                    }
                }
            };
            let (size, digest) = hashed_file(&found)?;
            if let Some(expected) = source.expected_size_bytes
                && size != expected
            {
                return Err(provision_failed(format!(
                    "checkpoint `{}` is {size} bytes, not the approved {expected}; refusing the staged tree",
                    source.reference
                )));
            }
            if let Some(expected) = &source.expected_blake3
                && &digest != expected
            {
                return Err(provision_failed(format!(
                    "checkpoint `{}` blake3 {digest} does not match the approved {expected}; refusing the staged tree",
                    source.reference
                )));
            }
            checkpoint_bytes = checkpoint_bytes.saturating_add(size);
            checkpoints.push(CheckpointObservation {
                filename: source.reference.clone(),
                size_bytes: size,
                blake3: digest,
            });
        }

        // Observed versions from the workspace itself:
        // git commit when the checkout carries one, the
        // venv interpreter and torch when importable.
        // Unobservable stays `unknown`, never invented.
        let env = sanitized_env(stage);
        let comfyui_commit = run_bounded(
            &PathBuf::from("git"),
            &[
                "-C".to_string(),
                workspace.display().to_string(),
                "rev-parse".to_string(),
                "HEAD".to_string(),
            ],
            None,
            Some(&env),
            Duration::from_secs(15),
        )
        .ok()
        .filter(|run| run.success)
        .and_then(|run| {
            let text = String::from_utf8_lossy(&run.stdout_kept).into_owned();
            let head = text.trim().to_string();
            if head.len() == 40 && head.chars().all(|c| c.is_ascii_hexdigit()) {
                Some(head)
            } else {
                None
            }
        })
        .unwrap_or_else(|| "unknown".to_string());
        let venv_python = workspace.join(".venv").join("bin").join("python");
        let (python_version, torch_version) = if venv_python.is_file() {
            let python_version = run_bounded(
                &venv_python,
                &["--version".to_string()],
                None,
                Some(&env),
                Duration::from_secs(30),
            )
            .ok()
            .and_then(|run| {
                let text = String::from_utf8_lossy(&run.stdout_kept).into_owned();
                text.split_whitespace().last().map(str::to_string)
            })
            .unwrap_or_else(|| "unknown".to_string());
            let torch_version = run_bounded(
                &venv_python,
                &[
                    "-c".to_string(),
                    "import torch; print(torch.__version__)".to_string(),
                ],
                None,
                Some(&env),
                Duration::from_secs(120),
            )
            .ok()
            .filter(|run| run.success)
            .and_then(|run| {
                let text = String::from_utf8_lossy(&run.stdout_kept).into_owned();
                let version = text.trim().to_string();
                if version.is_empty() {
                    None
                } else {
                    Some(version)
                }
            })
            .unwrap_or_else(|| "unknown".to_string());
            (python_version, torch_version)
        } else {
            ("unknown".to_string(), "unknown".to_string())
        };

        let uv_cache_bytes = tree_bytes(&stage.join(".uv-cache"));
        let git_bytes = tree_bytes(&workspace.join(".git"));
        let download_bytes_observed = uv_cache_bytes
            .saturating_add(git_bytes)
            .saturating_add(checkpoint_bytes);
        Ok(ProvisionObservation {
            comfyui_version: "unknown".to_string(),
            comfyui_commit,
            python_version,
            torch_version,
            checkpoints,
            download_bytes_observed,
            uv_cache_bytes,
            comfy_cli_runs: runs,
            duration_ms: started.elapsed().as_millis() as u64,
        })
    }

    fn probe(
        &self,
        stage: &Path,
        workspace: &Path,
        plan: &ComfyInstallPlan,
    ) -> Result<ProbeObservation, JobError> {
        let started = Instant::now();
        let probe_failed = |detail: String| install_err(COMFY_INSTALL_PROBE_FAILED, detail);
        let venv_python = workspace.join(".venv").join("bin").join("python");
        if !venv_python.is_file() || !workspace.join("main.py").is_file() {
            return Err(probe_failed(format!(
                "staged workspace {} has no .venv python or main.py; the headless probe cannot run",
                workspace.display()
            )));
        }
        let port = {
            let listener = std::net::TcpListener::bind("127.0.0.1:0")
                .map_err(|e| probe_failed(format!("cannot reserve a loopback probe port: {e}")))?;
            listener
                .local_addr()
                .map(|addr| addr.port())
                .map_err(|e| probe_failed(format!("cannot read the probe port: {e}")))?
        };
        let endpoint = format!("http://127.0.0.1:{port}");
        let log_path = stage.join(".probe-server.log");
        let log_file = fs::File::create(&log_path).map_err(|e| {
            probe_failed(format!(
                "cannot create the probe log {}: {e}",
                log_path.display()
            ))
        })?;
        let mut command = Command::new(&venv_python);
        command
            .arg("main.py")
            .arg("--listen")
            .arg("127.0.0.1")
            .arg("--port")
            .arg(port.to_string())
            .arg("--disable-auto-launch")
            .current_dir(workspace)
            .stdin(Stdio::null())
            .stdout(Stdio::from(log_file.try_clone().map_err(|e| {
                probe_failed(format!("cannot clone the probe log handle: {e}"))
            })?))
            .stderr(Stdio::from(log_file));
        command.env_clear();
        for (key, value) in sanitized_env(stage) {
            command.env(key, value);
        }
        let mut child = command
            .spawn()
            .map_err(|e| probe_failed(format!("cannot start the staged ComfyUI server: {e}")))?;
        let result = (|| -> Result<ProbeObservation, JobError> {
            let config = ComfyConfig::with_timeouts(
                &endpoint,
                Duration::from_secs(10),
                Duration::from_millis(500),
                Duration::from_secs(60),
            )?;
            let deadline = Instant::now() + self.probe_timeout;
            loop {
                if let Ok(Some(status)) = child.try_wait() {
                    let tail = fs::read(&log_path)
                        .map(|bytes| truncate_tail_lines(&bytes, 4))
                        .unwrap_or_default();
                    return Err(probe_failed(format!(
                        "the staged ComfyUI server exited early ({status}); probe log tail: {tail}"
                    )));
                }
                let report = crate::media_comfy::doctor(&config);
                if report.available {
                    let snapshot = fetch_catalog_snapshot(&config).map_err(|e| {
                        probe_failed(format!(
                            "the staged server answered doctor but its catalog could not be fetched ([{}] {})",
                            e.code, e.message
                        ))
                    })?;
                    let missing: Vec<&String> = plan
                        .required_nodes
                        .iter()
                        .filter(|node| !snapshot.catalogs_node(node))
                        .collect();
                    if !missing.is_empty() {
                        return Err(probe_failed(format!(
                            "the real catalog from the staged server lacks required nodes: {}",
                            missing
                                .iter()
                                .map(|node| node.as_str())
                                .collect::<Vec<_>>()
                                .join(", ")
                        )));
                    }
                    return Ok(ProbeObservation {
                        server_version: report
                            .server_version
                            .clone()
                            .unwrap_or_else(|| "unknown".to_string()),
                        devices: report.devices.clone(),
                        node_count: snapshot.node_count(),
                        catalog_revision: snapshot.revision().to_string(),
                        checkpoints: report.checkpoints.clone(),
                        cataloged_nodes: snapshot.node_class_types(),
                        cataloged_models: snapshot.model_names(),
                        duration_ms: started.elapsed().as_millis() as u64,
                    });
                }
                if Instant::now() >= deadline {
                    let tail = fs::read(&log_path)
                        .map(|bytes| truncate_tail_lines(&bytes, 4))
                        .unwrap_or_default();
                    return Err(probe_failed(format!(
                        "the staged ComfyUI server did not answer within {:?}; last doctor {} ({}); probe log tail: {tail}",
                        self.probe_timeout,
                        report.status,
                        report.code.as_deref().unwrap_or("unknown")
                    )));
                }
                std::thread::sleep(Duration::from_millis(500));
            }
        })();
        let _ = child.kill();
        let _ = child.wait();
        result
    }
}

/// Per-version manifest: the observed identity of one
/// committed runtime. The instance id is the blake3 of
/// this document's canonical form with the id field
/// empty, so a substituted manifest never verifies.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ComfyInstallManifest {
    /// Manifest schema (`saiakera.comfy-install-manifest.v1`).
    pub schema: String,
    /// Immutable instance identity (self-digest empty).
    pub instance_id: String,
    /// ComfyUI version the probe observed.
    pub comfyui_version: String,
    /// ComfyUI commit observed (`unknown` when unobservable).
    pub comfyui_commit: String,
    /// Workspace Python version observed.
    pub python_version: String,
    /// Workspace torch version observed.
    pub torch_version: String,
    /// Pinned comfy-cli version that provisioned it.
    pub comfy_cli_version: String,
    /// uv version the plan observed.
    pub uv_version: String,
    /// Checkpoints with exact size + blake3.
    pub checkpoints: Vec<CheckpointObservation>,
    /// Server version the staged probe observed.
    pub server_version: String,
    /// Real catalog node count at probe time.
    pub node_count: usize,
    /// Real catalog revision at probe time.
    pub catalog_revision: String,
    /// Devices the staged server reported.
    pub devices: Vec<String>,
    /// Approved sources the plan bound, verbatim.
    pub sources: Vec<ApprovedSource>,
    /// Plan digest this install discharged.
    pub plan_digest: String,
    /// Download proxy observed (uv cache + git + checkpoints).
    pub download_bytes_observed: u64,
    /// Expanded staged bytes at commit (cache purged).
    pub staged_bytes: u64,
    /// Probe wall-clock milliseconds.
    pub probe_duration_ms: u64,
    /// Provisioning wall-clock milliseconds.
    pub provision_duration_ms: u64,
    /// Commit date (`YYYY-MM-DD`, injected).
    pub installed_on: String,
    /// License status: `unknown` (neither upstream route
    /// names per-artifact licenses in observed output).
    pub license_status: String,
}

fn manifest_digest(manifest: &ComfyInstallManifest) -> String {
    // Identity binds content, not evidence-of-the-moment:
    // durations and the commit date are blanked so a
    // crash-recovery re-run of the same content mints
    // the same instance (SAI-215 idempotency).
    let mut clone = manifest.clone();
    clone.instance_id = String::new();
    clone.probe_duration_ms = 0;
    clone.provision_duration_ms = 0;
    clone.installed_on = String::new();
    canonical_digest(&serde_json::to_value(&clone).unwrap_or(Value::Null))
}

/// Active-selection document (SAI-215 parity, own schema).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ComfyInstallActive {
    schema: String,
    instance_id: String,
    version: String,
    manifest_digest: String,
}

/// One history receipt (SAI-232): what was activated,
/// what it replaced, and the observed byte/time evidence.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ComfyInstallHistoryReceipt {
    /// Receipt schema (`saiakera.comfy-install-history.v1`).
    pub schema: String,
    /// `install` or `rollback`.
    pub kind: String,
    /// Commit date (`YYYY-MM-DD`).
    pub date: String,
    /// Instance activated by this receipt.
    pub instance_id: String,
    /// ComfyUI version activated.
    pub version: String,
    /// Instance replaced, when any (retained on disk).
    pub previous_instance_id: Option<String>,
    /// Plan digest discharged (empty for rollback).
    pub plan_digest: String,
    /// Download proxy observed (0 for rollback: offline).
    pub download_bytes_observed: u64,
    /// Expanded staged bytes of the activated version.
    pub staged_bytes: u64,
    /// Provisioning + probe milliseconds (0 offline rollback).
    pub duration_ms: u64,
    /// Requests to any source: activations count their
    /// download in bytes; rollback is offline, always 0.
    pub requests_made: u32,
    /// Project world samples rendered: always zero.
    pub new_world_samples: u64,
    /// True only for a receipt completed by store
    /// reconciliation (SAI-234) after a crash between the
    /// active-selection write and the history append;
    /// pre-SAI-234 documents without the field read as
    /// false.
    #[serde(default)]
    pub recovered: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ComfyInstallHistory {
    schema: String,
    receipts: Vec<ComfyInstallHistoryReceipt>,
}

fn guide_to_job(e: crate::guide::GuideError) -> JobError {
    JobError {
        code: e.code,
        message: e.message,
        path: None,
    }
}

fn install_io_err(detail: String) -> JobError {
    install_err(COMFY_INSTALL_PROVISION_FAILED, detail)
}

fn read_active(root: &Path) -> Result<Option<ComfyInstallActive>, JobError> {
    let path = root.join("active.json");
    if !path.exists() {
        return Ok(None);
    }
    let raw = fs::read(&path).map_err(|e| {
        install_io_err(format!(
            "cannot read the active selection {}: {e}",
            path.display()
        ))
    })?;
    if raw.len() > 1024 * 1024 {
        return Err(install_io_err(format!(
            "the active selection {} is {} bytes, over the 1 MiB bound; refusing to guess a selection",
            path.display(),
            raw.len()
        )));
    }
    let active: ComfyInstallActive = serde_json::from_slice(&raw).map_err(|e| {
        install_io_err(format!(
            "the active selection {} does not parse: {e}; refusing to guess a previous working runtime",
            path.display()
        ))
    })?;
    if active.schema != COMFY_INSTALL_ACTIVE_SCHEMA || !valid_blake3_hex(&active.instance_id) {
        return Err(install_io_err(format!(
            "the active selection {} is not a {COMFY_INSTALL_ACTIVE_SCHEMA} document naming an instance digest",
            path.display()
        )));
    }
    Ok(Some(active))
}

fn write_active(
    root: &Path,
    instance_id: &str,
    version: &str,
    manifest_digest_value: &str,
) -> Result<(), JobError> {
    let doc = ComfyInstallActive {
        schema: COMFY_INSTALL_ACTIVE_SCHEMA.to_string(),
        instance_id: instance_id.to_string(),
        version: version.to_string(),
        manifest_digest: manifest_digest_value.to_string(),
    };
    let text = serde_json::to_string_pretty(&doc)
        .map_err(|e| install_io_err(format!("cannot serialize the active selection: {e}")))?;
    let temp = root.join(format!(
        ".active-{}-{}.tmp",
        std::process::id(),
        &instance_id[..instance_id.len().min(8)]
    ));
    let _ = fs::remove_file(&temp);
    crate::guide::managed_write_synced(&temp, text.as_bytes(), 0o644).map_err(guide_to_job)?;
    fs::rename(&temp, root.join("active.json")).map_err(|e| {
        let _ = fs::remove_file(&temp);
        install_io_err(format!("cannot commit the active selection: {e}"))
    })?;
    let _ = crate::publish::sync_dir(root);
    Ok(())
}

fn load_history(root: &Path) -> Result<Vec<ComfyInstallHistoryReceipt>, JobError> {
    let path = root.join("history.json");
    if !path.exists() {
        return Ok(Vec::new());
    }
    let raw = fs::read(&path).map_err(|e| {
        install_io_err(format!(
            "cannot read the install history {}: {e}",
            path.display()
        ))
    })?;
    if raw.len() > 16 * 1024 * 1024 {
        return Err(install_io_err(format!(
            "the install history {} is {} bytes, over the 16 MiB bound; refusing to guess a previous runtime",
            path.display(),
            raw.len()
        )));
    }
    let history: ComfyInstallHistory = serde_json::from_slice(&raw).map_err(|e| {
        install_io_err(format!(
            "the install history {} does not parse: {e}; refusing to guess a previous runtime",
            path.display()
        ))
    })?;
    if history.schema != COMFY_INSTALL_HISTORY_SCHEMA {
        return Err(install_io_err(format!(
            "the install history {} is not a {COMFY_INSTALL_HISTORY_SCHEMA} document",
            path.display()
        )));
    }
    Ok(history.receipts)
}

fn append_history(root: &Path, receipt: ComfyInstallHistoryReceipt) -> Result<(), JobError> {
    let mut receipts = load_history(root)?;
    receipts.push(receipt);
    let doc = ComfyInstallHistory {
        schema: COMFY_INSTALL_HISTORY_SCHEMA.to_string(),
        receipts,
    };
    let text = serde_json::to_string_pretty(&doc)
        .map_err(|e| install_io_err(format!("cannot serialize the install history: {e}")))?;
    let temp = root.join(format!(".history-{}.tmp", std::process::id()));
    let _ = fs::remove_file(&temp);
    crate::guide::managed_write_synced(&temp, text.as_bytes(), 0o644).map_err(guide_to_job)?;
    fs::rename(&temp, root.join("history.json")).map_err(|e| {
        let _ = fs::remove_file(&temp);
        install_io_err(format!("cannot commit the install history: {e}"))
    })?;
    let _ = crate::publish::sync_dir(root);
    Ok(())
}

fn version_dir(root: &Path, instance_id: &str) -> PathBuf {
    root.join("versions").join(instance_id)
}

fn read_manifest(root: &Path, instance_id: &str) -> Option<ComfyInstallManifest> {
    let path = version_dir(root, instance_id).join("manifest.json");
    let raw = fs::read(&path).ok()?;
    if raw.len() > 1024 * 1024 {
        return None;
    }
    let manifest: ComfyInstallManifest = serde_json::from_slice(&raw).ok()?;
    if manifest.schema != COMFY_INSTALL_MANIFEST_SCHEMA {
        return None;
    }
    if manifest_digest(&manifest) != instance_id {
        return None;
    }
    Some(manifest)
}

/// The exact environment references one retained
/// generation pins (SAI-234 AC3): every identity a
/// rollback must restore verbatim from the generation's
/// own self-verifying manifest — ComfyUI commit and
/// version, workspace Python and torch, the toolchain
/// versions that provisioned it, the probed catalog
/// revision and node count, and each checkpoint's exact
/// size and Blake3. Rollback never substitutes a
/// Manager snapshot or a newer lookup for these values.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ComfyEnvironmentRefs {
    /// Immutable instance identity.
    pub instance_id: String,
    /// ComfyUI version observed at install.
    pub comfyui_version: String,
    /// ComfyUI git commit observed at install.
    pub comfyui_commit: String,
    /// Workspace Python version observed.
    pub python_version: String,
    /// Workspace torch version observed.
    pub torch_version: String,
    /// Pinned comfy-cli version that provisioned it.
    pub comfy_cli_version: String,
    /// uv version the install plan observed.
    pub uv_version: String,
    /// Server version the staged probe observed.
    pub server_version: String,
    /// Real catalog revision at probe time.
    pub catalog_revision: String,
    /// Real catalog node count at probe time.
    pub node_count: usize,
    /// Checkpoints with exact size + Blake3.
    pub checkpoints: Vec<CheckpointObservation>,
}

/// The exact environment references a manifest pins.
pub fn environment_refs_of(manifest: &ComfyInstallManifest) -> ComfyEnvironmentRefs {
    ComfyEnvironmentRefs {
        instance_id: manifest.instance_id.clone(),
        comfyui_version: manifest.comfyui_version.clone(),
        comfyui_commit: manifest.comfyui_commit.clone(),
        python_version: manifest.python_version.clone(),
        torch_version: manifest.torch_version.clone(),
        comfy_cli_version: manifest.comfy_cli_version.clone(),
        uv_version: manifest.uv_version.clone(),
        server_version: manifest.server_version.clone(),
        catalog_revision: manifest.catalog_revision.clone(),
        node_count: manifest.node_count,
        checkpoints: manifest.checkpoints.clone(),
    }
}

/// The verifiable manifest of one retained generation,
/// when a version directory carries one whose
/// self-digest still matches its identity. `None` is
/// absence or unverifiable contents, never a guess.
pub fn comfy_manifest(cache_dir: &Path, instance_id: &str) -> Option<ComfyInstallManifest> {
    read_manifest(cache_dir, instance_id)
}

/// The verifiable manifest named by the active
/// selection, when any. A corrupt active document is an
/// error (fail closed, like status); a selection naming
/// no verifiable generation reads as `None` here and is
/// reported as an unknown by status/reconcile.
pub fn comfy_active_manifest(cache_dir: &Path) -> Result<Option<ComfyInstallManifest>, JobError> {
    let active = read_active(cache_dir)?;
    Ok(match active {
        Some(selection) => read_manifest(cache_dir, &selection.instance_id),
        None => None,
    })
}

/// Work counters of one activation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct InstallCounters {
    /// Upstream installer runs attempted.
    pub comfy_cli_runs: u32,
    /// Synced store writes committed (manifest, active, history).
    pub staging_writes: u32,
    /// Whole activation wall-clock milliseconds.
    pub duration_ms: u64,
    /// Project world samples rendered: always zero.
    pub new_world_samples: u64,
}

/// Successful install receipt (SAI-232 AC2/AC3): the
/// plan discharged, the committed instance and previous
/// retained instance, observed versions, checkpoint
/// identities, budget evidence (declared vs observed
/// bytes) and timings. Path-free except the target root
/// the plan itself declared.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ComfyInstallReceipt {
    /// Receipt schema (`saiakera.comfy-install-receipt.v1`).
    pub schema: String,
    /// Reviewed plan digest this activation discharged.
    pub plan_digest: String,
    /// Newly active instance identity.
    pub instance_id: String,
    /// Instance replaced, when any; it stays retained.
    pub previous_instance_id: Option<String>,
    /// Whether the active selection names this instance.
    pub active: bool,
    /// ComfyUI version the probe observed.
    pub comfyui_version: String,
    /// ComfyUI commit observed.
    pub comfyui_commit: String,
    /// Workspace Python version observed.
    pub python_version: String,
    /// Workspace torch version observed.
    pub torch_version: String,
    /// Pinned comfy-cli version that provisioned it.
    pub comfy_cli_version: String,
    /// uv version the plan observed.
    pub uv_version: String,
    /// Checkpoints committed with size + blake3.
    pub checkpoints: Vec<CheckpointObservation>,
    /// Server version the staged probe observed.
    pub server_version: String,
    /// Real catalog nodes at probe time.
    pub node_count: usize,
    /// Real catalog revision at probe time.
    pub catalog_revision: String,
    /// Devices the staged server reported.
    pub devices: Vec<String>,
    /// Grant-bound download budget in bytes.
    pub download_budget_bytes: u64,
    /// Download proxy observed in bytes.
    pub download_bytes_observed: u64,
    /// Grant-bound expanded-disk budget in bytes.
    pub disk_budget_bytes: u64,
    /// Expanded staged bytes committed (cache purged).
    pub staged_bytes: u64,
    /// Provisioning wall-clock milliseconds.
    pub provision_duration_ms: u64,
    /// Staged-probe wall-clock milliseconds.
    pub probe_duration_ms: u64,
    /// Observed work counters.
    pub counters: InstallCounters,
}

fn crash_error(point: ComfyInstallCrashPoint) -> JobError {
    install_err(
        COMFY_INSTALL_INJECTED_CRASH,
        format!(
            "simulated crash injected after {point:?}; the install stopped exactly there, leaving the on-disk state a real crash would leave"
        ),
    )
}

fn tool_version(plan: &ComfyInstallPlan, tool: &str) -> String {
    plan.toolchain
        .iter()
        .find(|obs| obs.tool == tool)
        .map(|obs| obs.version.clone())
        .unwrap_or_else(|| "unknown".to_string())
}

/// One staged candidate runtime (SAI-234): provisioned
/// and probed inside the private stage under the cache
/// lock, with its self-verifying manifest already
/// computed, but **not yet committed** — the active
/// selection still names the previous generation. The
/// managed update (`media_update`) gates this stage with
/// a recipe smoke and a capability diff before calling
/// the shared commit; plain install commits immediately.
/// Dropping without committing publishes nothing; the
/// caller discards the stage explicitly on gate refusal.
pub(crate) struct StagedComfyRuntime {
    /// Store root the stage lives under.
    pub(crate) root: PathBuf,
    /// Private staging directory (0700).
    pub(crate) stage: PathBuf,
    /// Staged workspace inside the stage.
    pub(crate) workspace: PathBuf,
    /// Self-verifying manifest of the candidate.
    pub(crate) manifest: ComfyInstallManifest,
    /// Provisioning observation of the stage.
    pub(crate) provisioned: ProvisionObservation,
    /// Headless probe observation of the stage.
    pub(crate) probe: ProbeObservation,
    /// Expanded staged bytes at measure time.
    pub(crate) staged_bytes: u64,
    /// Active instance observed before staging.
    pub(crate) previous_instance_id: Option<String>,
    /// Re-derived install plan the stage discharged.
    pub(crate) plan: ComfyInstallPlan,
    started: Instant,
    _lock: fs::File,
}

impl StagedComfyRuntime {
    /// Removes the uncommitted stage; the active
    /// selection and every retained generation stay
    /// untouched.
    pub(crate) fn discard(&self) {
        let _ = fs::remove_dir_all(&self.stage);
    }
}

/// Stages one candidate runtime privately (SAI-232
/// transaction, first half): re-derives the plan and
/// refuses a stale digest, a degraded toolchain or an
/// over-budget stage before any commit; provisions and
/// probes the stage headlessly and writes its manifest
/// inside the stage. Nothing is published: failures
/// remove the stage (except the deliberate
/// `AfterStage` crash seam, which leaves it for
/// reconciliation exactly like a real crash) and keep
/// the previous active runtime.
#[allow(clippy::too_many_arguments)]
pub(crate) fn prepare_comfy_stage(
    request: &ComfyInstallRequest,
    toolchain: &ComfyInstallToolchain,
    plan: &ComfyInstallPlan,
    presented_plan_digest: &str,
    grant: &MaintenanceGrant,
    today: &str,
    provisioner: &dyn ComfyProvisioner,
) -> Result<StagedComfyRuntime, JobError> {
    if !crate::calendar::is_valid_date(today) {
        return Err(install_err(
            COMFY_INSTALL_INVALID_REQUEST,
            format!("today `{today}` is not a YYYY-MM-DD date"),
        ));
    }
    grant.require_maintenance().map_err(|e| JobError {
        code: PERMISSION_DENIED,
        message: e.message,
        path: None,
    })?;
    let started = Instant::now();
    let fresh = plan_comfy_install(request, toolchain)?;
    if presented_plan_digest != plan.plan_digest || fresh.plan_digest != plan.plan_digest {
        return Err(install_err(
            COMFY_INSTALL_STALE_PLAN,
            format!(
                "plan digest `{presented_plan_digest}` does not match the reviewed plan `{}` or the re-derived plan `{}`; re-run read-only planning and review the new digest before installing — nothing was staged",
                plan.plan_digest, fresh.plan_digest
            ),
        ));
    }
    if fresh.status != "ready" {
        let tool = fresh
            .toolchain
            .iter()
            .find(|obs| obs.status != "observed")
            .map(|obs| obs.tool.clone())
            .unwrap_or_else(|| "comfy-cli".to_string());
        let code = if tool == "comfy-cli"
            && fresh.toolchain.iter().any(|obs| {
                obs.tool == "comfy-cli"
                    && obs.version != PINNED_COMFY_CLI_VERSION
                    && obs.status == "observed"
            }) {
            COMFY_INSTALL_TOOL_MISMATCH
        } else {
            COMFY_INSTALL_TOOL_MISSING
        };
        return Err(install_err(
            code,
            format!(
                "the toolchain cannot drive the pinned install route ({}); nothing was staged — {}",
                fresh
                    .unknowns
                    .first()
                    .cloned()
                    .unwrap_or_else(|| "unknown".to_string()),
                fresh
                    .toolchain
                    .iter()
                    .find(|obs| obs.status != "observed")
                    .map(|obs| obs.detail.clone())
                    .unwrap_or_else(|| "see plan unknowns".to_string())
            ),
        ));
    }
    let root = request.target_cache_dir.clone();
    let versions_root = root.join("versions");
    fs::create_dir_all(&versions_root).map_err(|e| {
        install_io_err(format!(
            "cannot create the managed store {}: {e}",
            versions_root.display()
        ))
    })?;
    let lock = crate::guide::managed_acquire_cache_lock(&root).map_err(guide_to_job)?;
    let previous_instance_id = read_active(&root)?
        .map(|active| active.instance_id)
        .filter(|id| {
            // Reinstalling the already-active instance is
            // idempotent confirmation, not a replacement.
            !id.is_empty()
        });
    crate::guide::managed_clear_stale_stages(&root);

    let stage = root.join(format!(
        ".staging-{}-{}",
        std::process::id(),
        &fresh.plan_digest[..fresh.plan_digest.len().min(16)]
    ));
    let _ = fs::remove_dir_all(&stage);
    fs::create_dir(&stage).map_err(|e| {
        install_io_err(format!(
            "cannot create the staging directory {}: {e}",
            stage.display()
        ))
    })?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let _ = fs::set_permissions(&stage, fs::Permissions::from_mode(0o700));
    }
    // The workspace itself is deliberately not created:
    // comfy-cli refuses a pre-existing non-git directory
    // (`install_target_not_git_repo`, SAI-232 real leg)
    // and creates it as the clone target. Provisioners
    // that materialize files create it themselves.
    let workspace = stage.join("workspace");
    let provisioned = match provisioner.provision(&stage, &workspace, &fresh) {
        Ok(observed) => observed,
        Err(e) => {
            let _ = fs::remove_dir_all(&stage);
            return Err(e);
        }
    };
    if request.crash_after == Some(ComfyInstallCrashPoint::AfterStage) {
        return Err(crash_error(ComfyInstallCrashPoint::AfterStage));
    }
    if provisioned.download_bytes_observed > fresh.download_budget_bytes {
        let _ = fs::remove_dir_all(&stage);
        return Err(install_err(
            COMFY_INSTALL_BUDGET_EXCEEDED,
            format!(
                "the staged download proxy is {} bytes, over the grant-bound {} byte download budget; the stage was removed and the active runtime is unchanged",
                provisioned.download_bytes_observed, fresh.download_budget_bytes
            ),
        ));
    }
    // The uv wheel cache was download evidence, not part
    // of the runtime: purge it before the disk measure
    // and commit so the retained tree is the workspace.
    // Probe scratch is transient for the same reason.
    let _ = fs::remove_dir_all(stage.join(".uv-cache"));
    let _ = fs::remove_dir_all(stage.join(".tmp"));
    let _ = fs::remove_file(stage.join(".probe-server.log"));
    let probe = match provisioner.probe(&stage, &workspace, &fresh) {
        Ok(observed) => observed,
        Err(e) => {
            let _ = fs::remove_dir_all(&stage);
            return Err(e);
        }
    };
    // Probe scratch from the run above is transient too:
    // neither the retained tree nor its byte count may
    // depend on a server log's length.
    let _ = fs::remove_dir_all(stage.join(".tmp"));
    let _ = fs::remove_file(stage.join(".probe-server.log"));
    let staged_bytes = tree_bytes(&stage);
    if staged_bytes > fresh.disk_budget_bytes {
        let _ = fs::remove_dir_all(&stage);
        return Err(install_err(
            COMFY_INSTALL_BUDGET_EXCEEDED,
            format!(
                "the staged tree is {staged_bytes} bytes, over the grant-bound {} byte disk budget; the stage was removed and the active runtime is unchanged",
                fresh.disk_budget_bytes
            ),
        ));
    }
    let comfyui_version = if probe.server_version == "unknown" {
        "unknown".to_string()
    } else {
        probe.server_version.clone()
    };
    let mut manifest = ComfyInstallManifest {
        schema: COMFY_INSTALL_MANIFEST_SCHEMA.to_string(),
        instance_id: String::new(),
        comfyui_version: comfyui_version.clone(),
        comfyui_commit: provisioned.comfyui_commit.clone(),
        python_version: provisioned.python_version.clone(),
        torch_version: provisioned.torch_version.clone(),
        comfy_cli_version: tool_version(&fresh, "comfy-cli"),
        uv_version: tool_version(&fresh, "uv"),
        checkpoints: provisioned.checkpoints.clone(),
        server_version: probe.server_version.clone(),
        node_count: probe.node_count,
        catalog_revision: probe.catalog_revision.clone(),
        devices: probe.devices.clone(),
        sources: fresh.sources.clone(),
        plan_digest: fresh.plan_digest.clone(),
        download_bytes_observed: provisioned.download_bytes_observed,
        staged_bytes,
        probe_duration_ms: probe.duration_ms,
        provision_duration_ms: provisioned.duration_ms,
        installed_on: today.to_string(),
        license_status: "unknown".to_string(),
    };
    let instance_id = manifest_digest(&manifest);
    manifest.instance_id = instance_id.clone();
    let manifest_text = serde_json::to_string_pretty(&manifest).map_err(|e| {
        let _ = fs::remove_dir_all(&stage);
        install_io_err(format!("cannot serialize the manifest: {e}"))
    })?;
    if let Err(e) = crate::guide::managed_write_synced(
        &stage.join("manifest.json"),
        manifest_text.as_bytes(),
        0o644,
    )
    .map_err(guide_to_job)
    {
        let _ = fs::remove_dir_all(&stage);
        return Err(e);
    }
    let _ = crate::publish::sync_dir(&stage);
    Ok(StagedComfyRuntime {
        root,
        stage,
        workspace,
        manifest,
        provisioned,
        probe,
        staged_bytes,
        previous_instance_id,
        plan: fresh,
        started,
        _lock: lock,
    })
}

/// Commits one staged candidate (SAI-232 transaction,
/// second half) in recoverable order — immutable version
/// directory, active selection, history receipt. A crash
/// between commits leaves a recoverable store: before the
/// rename the previous active runtime is untouched; after
/// the active write the new runtime is already usable and
/// reconciliation (SAI-234) completes the missing receipt.
/// The previous generation is retained, never deleted.
pub(crate) fn commit_comfy_stage(
    staged: StagedComfyRuntime,
    request: &ComfyInstallRequest,
    today: &str,
) -> Result<ComfyInstallReceipt, JobError> {
    let StagedComfyRuntime {
        root,
        stage,
        workspace: _workspace,
        manifest,
        provisioned,
        probe,
        staged_bytes,
        previous_instance_id,
        plan: fresh,
        started,
        _lock: _held,
    } = staged;
    let versions_root = root.join("versions");
    let instance_id = manifest.instance_id.clone();
    let comfyui_version = manifest.comfyui_version.clone();

    // Commit 1: the immutable version directory (rename).
    let dest = version_dir(&root, &instance_id);
    if dest.exists() {
        match read_manifest(&root, &instance_id) {
            Some(existing) if existing == manifest => {
                let _ = fs::remove_dir_all(&stage);
            }
            _ => {
                let _ = fs::remove_dir_all(&stage);
                return Err(install_io_err(format!(
                    "cached version {instance_id} exists but does not match the newly provisioned manifest; refusing to overwrite it — remove the corrupted cache version manually"
                )));
            }
        }
    } else {
        fs::rename(&stage, &dest).map_err(|e| {
            let _ = fs::remove_dir_all(&stage);
            install_io_err(format!(
                "cannot commit the managed version {}: {e}",
                dest.display()
            ))
        })?;
        let _ = crate::publish::sync_dir(&versions_root);
        let _ = crate::publish::sync_dir(&root);
    }
    if request.crash_after == Some(ComfyInstallCrashPoint::AfterVersionCommit) {
        return Err(crash_error(ComfyInstallCrashPoint::AfterVersionCommit));
    }
    // Commit 2: the active selection (atomic rename).
    write_active(&root, &instance_id, &comfyui_version, &instance_id)?;
    if request.crash_after == Some(ComfyInstallCrashPoint::AfterActiveWrite) {
        return Err(crash_error(ComfyInstallCrashPoint::AfterActiveWrite));
    }
    // Commit 3: the history receipt. A failure here
    // surfaces as an install failure; the selection stays
    // committed and a re-run completes idempotently.
    let previous = previous_instance_id.clone().filter(|id| id != &instance_id);
    append_history(
        &root,
        ComfyInstallHistoryReceipt {
            schema: COMFY_INSTALL_HISTORY_SCHEMA.to_string(),
            kind: "install".to_string(),
            date: today.to_string(),
            instance_id: instance_id.clone(),
            version: comfyui_version.clone(),
            previous_instance_id: previous.clone(),
            plan_digest: fresh.plan_digest.clone(),
            download_bytes_observed: provisioned.download_bytes_observed,
            staged_bytes,
            duration_ms: provisioned.duration_ms + probe.duration_ms,
            requests_made: 0,
            new_world_samples: 0,
            recovered: false,
        },
    )?;
    Ok(ComfyInstallReceipt {
        schema: COMFY_INSTALL_RECEIPT_SCHEMA.to_string(),
        plan_digest: fresh.plan_digest.clone(),
        instance_id: instance_id.clone(),
        previous_instance_id: previous,
        active: true,
        comfyui_version,
        comfyui_commit: provisioned.comfyui_commit.clone(),
        python_version: provisioned.python_version.clone(),
        torch_version: provisioned.torch_version.clone(),
        comfy_cli_version: manifest.comfy_cli_version.clone(),
        uv_version: manifest.uv_version.clone(),
        checkpoints: provisioned.checkpoints.clone(),
        server_version: probe.server_version.clone(),
        node_count: probe.node_count,
        catalog_revision: probe.catalog_revision.clone(),
        devices: probe.devices.clone(),
        download_budget_bytes: fresh.download_budget_bytes,
        download_bytes_observed: provisioned.download_bytes_observed,
        disk_budget_bytes: fresh.disk_budget_bytes,
        staged_bytes,
        provision_duration_ms: provisioned.duration_ms,
        probe_duration_ms: probe.duration_ms,
        counters: InstallCounters {
            comfy_cli_runs: provisioned.comfy_cli_runs,
            staging_writes: 3,
            duration_ms: started.elapsed().as_millis() as u64,
            new_world_samples: 0,
        },
    })
}

/// Installs the planned private ComfyUI runtime under
/// an explicit maintenance grant (SAI-232 AC2): re-derives
/// the plan and refuses a stale digest, a degraded
/// toolchain or an over-budget stage before any commit;
/// stages privately (0700) in the target store, probes
/// the staged workspace headlessly, then commits in
/// recoverable order — version directory, active
/// selection, history receipt. Failures before the
/// version rename publish nothing and keep the previous
/// active runtime; a crash between commits is completed
/// idempotently by re-running the same install. The
/// previous generation is retained, never deleted.
pub fn install_comfy_runtime(
    request: &ComfyInstallRequest,
    toolchain: &ComfyInstallToolchain,
    plan: &ComfyInstallPlan,
    presented_plan_digest: &str,
    grant: &MaintenanceGrant,
    today: &str,
    provisioner: &dyn ComfyProvisioner,
) -> Result<ComfyInstallReceipt, JobError> {
    let staged = prepare_comfy_stage(
        request,
        toolchain,
        plan,
        presented_plan_digest,
        grant,
        today,
        provisioner,
    )?;
    commit_comfy_stage(staged, request, today)
}

/// Store reconciliation report (SAI-234 AC2): what an
/// interrupted operation left behind and what
/// reconciliation completed before any retry. Reconcile
/// never guesses an activation: a committed-but-never-
/// activated version stays an orphan (retained,
/// activatable explicitly), a selection naming no
/// verifiable generation stays inconsistent and named,
/// and only the missing history receipt of the already
/// active generation is completed — from that
/// generation's own manifest, marked `recovered`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ComfyReconcileReport {
    /// Report schema (`saiakera.comfy-install-reconcile.v1`).
    pub schema: String,
    /// Store root reconciled, as text.
    pub cache_dir: String,
    /// Reference date (`YYYY-MM-DD`) of the run.
    pub date: String,
    /// Active instance identity, when a selection exists.
    pub active_instance_id: Option<String>,
    /// Whether the active selection names a verifiable
    /// generation (trivially true with no selection).
    pub active_consistent: bool,
    /// Stale `.staging-*` directory names removed.
    pub stale_stages_cleared: Vec<String>,
    /// History receipts completed for the active
    /// generation after an interrupted activation.
    pub completed_history_receipts: u32,
    /// Verifiable generations neither active nor ever
    /// receipted (crash after the version commit).
    /// Retained; reconcile never activates them.
    pub orphan_versions: Vec<String>,
    /// Version directories whose manifest does not
    /// verify; retained but never activatable.
    pub unverifiable_versions: Vec<String>,
    /// Every verifiable generation, sorted by identity.
    pub generations: Vec<String>,
    /// What could not be verified or completed.
    pub unknowns: Vec<String>,
    /// Synced store writes committed (completed receipts).
    pub writes: u32,
    /// Requests to any source: always zero (offline).
    pub requests_made: u32,
    /// Project world samples rendered: always zero.
    pub new_world_samples: u64,
}

/// Reconciles the store under its cache lock (caller
/// holds it): clears stale stages, completes the active
/// generation's missing history receipt from its own
/// manifest when a crash interrupted the commit order,
/// and reports orphans and unverifiable versions without
/// activating or deleting anything else.
pub(crate) fn reconcile_locked(root: &Path, today: &str) -> Result<ComfyReconcileReport, JobError> {
    let mut unknowns: Vec<String> = Vec::new();
    let mut stale_stages_cleared: Vec<String> = Vec::new();
    if let Ok(entries) = fs::read_dir(root) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with(".staging-") {
                stale_stages_cleared.push(name);
            }
        }
    }
    stale_stages_cleared.sort();
    crate::guide::managed_clear_stale_stages(root);

    let mut generations: Vec<String> = Vec::new();
    let mut unverifiable_versions: Vec<String> = Vec::new();
    let versions_root = root.join("versions");
    if versions_root.is_dir()
        && let Ok(entries) = fs::read_dir(&versions_root)
    {
        let mut names: Vec<String> = entries
            .flatten()
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        for name in names {
            if !valid_blake3_hex(&name) {
                unknowns.push(format!(
                    "store entry `{name}` is not an instance digest; it is not a managed generation"
                ));
                continue;
            }
            if read_manifest(root, &name).is_some() {
                generations.push(name);
            } else {
                unverifiable_versions.push(name);
            }
        }
    }

    let active = read_active(root)?;
    let active_instance_id = active
        .as_ref()
        .map(|selection| selection.instance_id.clone());
    let active_consistent = match &active_instance_id {
        None => true,
        Some(id) => generations.iter().any(|known| known == id),
    };
    if let Some(id) = &active_instance_id
        && !active_consistent
    {
        unknowns.push(format!(
            "the active selection names `{id}` but no verifiable generation carries it; reconcile never guesses a replacement — name an explicit retained generation to roll back to"
        ));
    }

    let mut receipts = load_history(root)?;
    let mut completed_history_receipts: u32 = 0;
    if let Some(id) = &active_instance_id
        && !receipts.iter().any(|receipt| &receipt.instance_id == id)
        && let Some(manifest) = read_manifest(root, id)
    {
        let previous_instance_id = receipts
            .iter()
            .rev()
            .map(|receipt| receipt.instance_id.clone())
            .find(|known| known != id);
        let date = if crate::calendar::is_valid_date(&manifest.installed_on) {
            manifest.installed_on.clone()
        } else {
            today.to_string()
        };
        append_history(
            root,
            ComfyInstallHistoryReceipt {
                schema: COMFY_INSTALL_HISTORY_SCHEMA.to_string(),
                kind: "install".to_string(),
                date,
                instance_id: id.clone(),
                version: manifest.comfyui_version.clone(),
                previous_instance_id,
                plan_digest: manifest.plan_digest.clone(),
                download_bytes_observed: manifest.download_bytes_observed,
                staged_bytes: manifest.staged_bytes,
                duration_ms: manifest.provision_duration_ms + manifest.probe_duration_ms,
                requests_made: 0,
                new_world_samples: 0,
                recovered: true,
            },
        )?;
        completed_history_receipts += 1;
        receipts = load_history(root)?;
    }

    let orphan_versions: Vec<String> = generations
        .iter()
        .filter(|id| Some((*id).as_str()) != active_instance_id.as_deref())
        .filter(|id| !receipts.iter().any(|receipt| &receipt.instance_id == *id))
        .cloned()
        .collect();

    Ok(ComfyReconcileReport {
        schema: COMFY_INSTALL_RECONCILE_SCHEMA.to_string(),
        cache_dir: root.display().to_string(),
        date: today.to_string(),
        active_instance_id,
        active_consistent,
        stale_stages_cleared,
        completed_history_receipts,
        orphan_versions,
        unverifiable_versions,
        generations,
        unknowns,
        writes: completed_history_receipts,
        requests_made: 0,
        new_world_samples: 0,
    })
}

/// Reconciles interrupted operations in a store under
/// the maintenance grant (SAI-234 AC2): clears stale
/// stages and completes the active generation's missing
/// history receipt, then reports orphans, unverifiable
/// versions and any inconsistent selection. Offline and
/// idempotent — a second run completes nothing. Run it
/// (or any update/rollback, which reconciles first)
/// before retrying an interrupted activation; the
/// active selection itself is never changed here.
pub fn reconcile_comfy_store(
    cache_dir: &Path,
    grant: &MaintenanceGrant,
    today: &str,
) -> Result<ComfyReconcileReport, JobError> {
    if !crate::calendar::is_valid_date(today) {
        return Err(install_err(
            COMFY_INSTALL_INVALID_REQUEST,
            format!("today `{today}` is not a YYYY-MM-DD date"),
        ));
    }
    grant.require_maintenance().map_err(|e| JobError {
        code: PERMISSION_DENIED,
        message: e.message,
        path: None,
    })?;
    fs::create_dir_all(cache_dir.join("versions")).map_err(|e| {
        install_io_err(format!(
            "cannot create the managed store {}: {e}",
            cache_dir.display()
        ))
    })?;
    let _lock = crate::guide::managed_acquire_cache_lock(cache_dir).map_err(guide_to_job)?;
    reconcile_locked(cache_dir, today)
}

/// One retained generation as status observes it from
/// its manifest (verification re-checks the digest).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ComfyGenerationSummary {
    /// Immutable instance identity.
    pub instance_id: String,
    /// ComfyUI version in the manifest.
    pub version: String,
    /// ComfyUI commit in the manifest.
    pub comfyui_commit: String,
    /// Workspace Python version in the manifest.
    pub python_version: String,
    /// Workspace torch version in the manifest.
    pub torch_version: String,
    /// First checkpoint blake3, when any was committed.
    pub checkpoint_blake3: Option<String>,
    /// Expanded staged bytes recorded at commit.
    pub staged_bytes: u64,
    /// Whether the active selection names this generation.
    pub active: bool,
}

/// Read-only store diagnostics (SAI-232): installed or
/// not, active selection, retained generations with
/// their observed versions, and honest unknowns (a
/// version directory whose manifest does not verify is
/// listed as an unknown, never silently dropped or
/// invented). An empty store is a report, not an error:
/// the CPU baseline needs no Python to stay usable.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ComfyInstallStatus {
    /// Report schema (`saiakera.comfy-install-status.v1`).
    pub schema: String,
    /// Store root inspected, as text.
    pub cache_dir: String,
    /// Platform identity observed.
    pub platform: String,
    /// Whether any generation is retained in the store.
    pub installed: bool,
    /// Active instance identity, when a selection exists.
    pub active_instance_id: Option<String>,
    /// Active ComfyUI version, when observable.
    pub active_version: Option<String>,
    /// Retained generations, sorted by instance identity.
    pub generations: Vec<ComfyGenerationSummary>,
    /// What could not be verified from the store.
    pub unknowns: Vec<String>,
}

/// Inspects the store read-only; writes nothing and
/// launches nothing. A corrupt active selection fails
/// closed exactly like the SAI-215 cache.
pub fn comfy_install_status(cache_dir: &Path) -> Result<ComfyInstallStatus, JobError> {
    let active = read_active(cache_dir)?;
    let mut unknowns: Vec<String> = Vec::new();
    let mut generations: Vec<ComfyGenerationSummary> = Vec::new();
    let versions_root = cache_dir.join("versions");
    if versions_root.is_dir()
        && let Ok(entries) = fs::read_dir(&versions_root)
    {
        let mut names: Vec<String> = entries
            .flatten()
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        for name in names {
            if !valid_blake3_hex(&name) {
                unknowns.push(format!(
                    "store entry `{name}` is not an instance digest; it is not a managed generation"
                ));
                continue;
            }
            match read_manifest(cache_dir, &name) {
                Some(manifest) => generations.push(ComfyGenerationSummary {
                    instance_id: name.clone(),
                    version: manifest.comfyui_version.clone(),
                    comfyui_commit: manifest.comfyui_commit.clone(),
                    python_version: manifest.python_version.clone(),
                    torch_version: manifest.torch_version.clone(),
                    checkpoint_blake3: manifest
                        .checkpoints
                        .first()
                        .map(|checkpoint| checkpoint.blake3.clone()),
                    staged_bytes: manifest.staged_bytes,
                    active: active
                        .as_ref()
                        .is_some_and(|selection| selection.instance_id == name),
                }),
                None => unknowns.push(format!(
                    "generation `{name}` carries no verifiable manifest; it is retained but unobserved"
                )),
            }
        }
    }
    let active_version = active.as_ref().and_then(|selection| {
        generations
            .iter()
            .find(|generation| generation.instance_id == selection.instance_id)
            .map(|generation| generation.version.clone())
    });
    if let Some(selection) = &active
        && !generations
            .iter()
            .any(|generation| generation.instance_id == selection.instance_id)
    {
        unknowns.push(format!(
            "the active selection names `{}` but no verifiable generation carries it",
            selection.instance_id
        ));
    }
    Ok(ComfyInstallStatus {
        schema: COMFY_INSTALL_STATUS_SCHEMA.to_string(),
        cache_dir: cache_dir.display().to_string(),
        platform: crate::project::current_platform(),
        installed: !generations.is_empty(),
        active_instance_id: active.map(|selection| selection.instance_id),
        active_version,
        generations,
        unknowns,
    })
}

/// Successful rollback receipt: offline by construction.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ComfyInstallRollbackReceipt {
    /// Receipt schema (`saiakera.comfy-install-receipt.v1`).
    pub schema: String,
    /// Instance active before the rollback, when any.
    pub from_instance_id: Option<String>,
    /// Instance restored.
    pub to_instance_id: String,
    /// ComfyUI version restored.
    pub version: String,
    /// Exact environment references restored from the
    /// target generation's own manifest (SAI-234 AC3).
    pub environment: ComfyEnvironmentRefs,
    /// History receipts reconciliation completed before
    /// resolving the target (SAI-234 AC2).
    pub completed_history_receipts: u32,
    /// Requests made: rollback is offline, always zero.
    pub requests_made: u32,
    /// Project world samples rendered: always zero.
    pub new_world_samples: u64,
}

/// Rolls the active selection back to a retained
/// generation, fully offline (SAI-226/216 parity):
/// `to_instance_id` when named, else the instance the
/// most recent history receipt replaced. Requires the
/// maintenance grant; the target must carry a verifiable
/// manifest, whose exact environment references the
/// receipt restores verbatim (SAI-234 AC3). Interrupted
/// operations are reconciled first (SAI-234 AC2), so a
/// crash between the active write and the history append
/// cannot hide the rollback target. On any refusal the
/// selection is untouched.
pub fn rollback_comfy_install(
    cache_dir: &Path,
    to_instance_id: Option<&str>,
    grant: &MaintenanceGrant,
    today: &str,
) -> Result<ComfyInstallRollbackReceipt, JobError> {
    if !crate::calendar::is_valid_date(today) {
        return Err(install_err(
            COMFY_INSTALL_INVALID_REQUEST,
            format!("today `{today}` is not a YYYY-MM-DD date"),
        ));
    }
    grant.require_maintenance().map_err(|e| JobError {
        code: PERMISSION_DENIED,
        message: e.message,
        path: None,
    })?;
    fs::create_dir_all(cache_dir).map_err(|e| {
        install_io_err(format!(
            "cannot create the managed store {}: {e}",
            cache_dir.display()
        ))
    })?;
    let _lock = crate::guide::managed_acquire_cache_lock(cache_dir).map_err(guide_to_job)?;
    let reconciled = reconcile_locked(cache_dir, today)?;
    let current = read_active(cache_dir)?;
    let current_id = current.as_ref().map(|a| a.instance_id.clone());
    let target_id = match to_instance_id {
        Some(id) => id.to_string(),
        None => {
            let receipts = load_history(cache_dir)?;
            receipts
                .iter()
                .rev()
                .filter_map(|receipt| receipt.previous_instance_id.clone())
                .find(|id| Some(id.as_str()) != current_id.as_deref())
                .ok_or_else(|| {
                    install_err(
                        COMFY_INSTALL_NOT_INSTALLED,
                        "no earlier retained generation exists in history; install a runtime first or name an explicit retained instance"
                            .to_string(),
                    )
                })?
        }
    };
    let manifest = read_manifest(cache_dir, &target_id).ok_or_else(|| {
        install_err(
            COMFY_INSTALL_NOT_INSTALLED,
            format!(
                "no verifiable generation carries instance `{target_id}`; nothing was substituted and the active selection is untouched"
            ),
        )
    })?;
    write_active(cache_dir, &target_id, &manifest.comfyui_version, &target_id)?;
    append_history(
        cache_dir,
        ComfyInstallHistoryReceipt {
            schema: COMFY_INSTALL_HISTORY_SCHEMA.to_string(),
            kind: "rollback".to_string(),
            date: today.to_string(),
            instance_id: target_id.clone(),
            version: manifest.comfyui_version.clone(),
            previous_instance_id: current_id.clone(),
            plan_digest: String::new(),
            download_bytes_observed: 0,
            staged_bytes: manifest.staged_bytes,
            duration_ms: 0,
            requests_made: 0,
            new_world_samples: 0,
            recovered: false,
        },
    )?;
    Ok(ComfyInstallRollbackReceipt {
        schema: COMFY_INSTALL_RECEIPT_SCHEMA.to_string(),
        from_instance_id: current_id,
        to_instance_id: target_id.clone(),
        version: manifest.comfyui_version.clone(),
        environment: environment_refs_of(&manifest),
        completed_history_receipts: reconciled.completed_history_receipts,
        requests_made: 0,
        new_world_samples: 0,
    })
}

/// The observed instance a retained manifest names,
/// without probing anything (SAI-226 seam, SAI-234
/// update gate): the manifest digest as identity,
/// capabilities only where the manifest captured them
/// (`comfy.catalog_verified` when the staged probe
/// verified a real catalog, `comfy.checkpoint_present`
/// when checkpoints were committed,
/// `comfy.python_observed` when the workspace Python
/// was observed), staged size, and the manifest license
/// status verbatim. Declared-vs-observed stays honest:
/// an unobserved fact projects absent, so generic
/// planning/diff surfaces it instead of passing silently.
pub fn observed_instance_of_manifest(manifest: &ComfyInstallManifest) -> ObservedInstance {
    ObservedInstance {
        provider_id: "comfy-ui".to_string(),
        instance_id: manifest.instance_id.clone(),
        version: manifest.comfyui_version.clone(),
        platform: crate::project::current_platform(),
        capabilities: manifest_capabilities(manifest),
        size_bytes: manifest.staged_bytes,
        origin: "managed".to_string(),
        ownership: "user".to_string(),
        license: manifest.license_status.clone(),
        revoked: false,
        expires_on: None,
    }
}

fn manifest_capabilities(manifest: &ComfyInstallManifest) -> Vec<String> {
    let mut capabilities: Vec<String> = Vec::new();
    if manifest.node_count > 0 && !manifest.catalog_revision.is_empty() {
        capabilities.push("comfy.catalog_verified".to_string());
    }
    if !manifest.checkpoints.is_empty() {
        capabilities.push("comfy.checkpoint_present".to_string());
    }
    if manifest.python_version != "unknown" {
        capabilities.push("comfy.python_observed".to_string());
    }
    capabilities
}

/// SAI-226 adapter over the private store: discovery
/// lists retained generations from their manifests,
/// verification re-reads one manifest under its exact
/// identity and confirms the workspace entry points
/// still exist. Storage/activation stay with the
/// transaction above; this adapter only observes.
pub struct ComfyRuntimeAdapter {
    store_root: PathBuf,
}

impl ComfyRuntimeAdapter {
    /// Adapter over one store root.
    pub fn new(store_root: PathBuf) -> Self {
        Self { store_root }
    }

    fn observe_all(&self) -> Vec<ObservedInstance> {
        let mut observed = Vec::new();
        let versions_root = self.store_root.join("versions");
        let Ok(entries) = fs::read_dir(&versions_root) else {
            return observed;
        };
        let mut names: Vec<String> = entries
            .flatten()
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .filter(|name| valid_blake3_hex(name))
            .collect();
        names.sort();
        for name in names {
            let Some(manifest) = read_manifest(&self.store_root, &name) else {
                continue;
            };
            observed.push(ObservedInstance {
                provider_id: "comfy-ui".to_string(),
                instance_id: name,
                version: manifest.comfyui_version.clone(),
                platform: crate::project::current_platform(),
                capabilities: manifest_capabilities(&manifest),
                size_bytes: manifest.staged_bytes,
                origin: "managed".to_string(),
                ownership: "user".to_string(),
                license: "unknown".to_string(),
                revoked: false,
                expires_on: None,
            });
        }
        observed
    }
}

impl ProviderAdapter for ComfyRuntimeAdapter {
    fn provider_id(&self) -> &str {
        "comfy-ui"
    }

    fn discover(
        &self,
        _desired: &crate::provider_lifecycle::DesiredProfile,
    ) -> Vec<ObservedInstance> {
        self.observe_all()
    }

    fn verify_instance(
        &self,
        _desired: &crate::provider_lifecycle::DesiredProfile,
        instance: &ObservedInstance,
    ) -> Result<ObservedInstance, LifecycleError> {
        let verify_failed = |detail: String| LifecycleError::new(LIFECYCLE_VERIFY_FAILED, detail);
        let manifest = read_manifest(&self.store_root, &instance.instance_id).ok_or_else(|| {
            verify_failed(format!(
                "no verifiable manifest carries instance `{}`; substitution is refused",
                instance.instance_id
            ))
        })?;
        let workspace = version_dir(&self.store_root, &instance.instance_id).join("workspace");
        if !workspace.join("main.py").is_file()
            || !workspace.join(".venv").join("bin").join("python").exists()
        {
            return Err(verify_failed(format!(
                "instance `{}` workspace {} no longer carries its entry points; it was not re-observed",
                instance.instance_id,
                workspace.display()
            )));
        }
        Ok(ObservedInstance {
            provider_id: "comfy-ui".to_string(),
            instance_id: instance.instance_id.clone(),
            version: manifest.comfyui_version.clone(),
            platform: crate::project::current_platform(),
            capabilities: manifest_capabilities(&manifest),
            size_bytes: manifest.staged_bytes,
            origin: "managed".to_string(),
            ownership: "user".to_string(),
            license: "unknown".to_string(),
            revoked: false,
            expires_on: None,
        })
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;

    fn env_map(stage: &Path) -> BTreeMap<String, String> {
        sanitized_env(stage)
            .into_iter()
            .map(|(k, v)| {
                (
                    k.to_string_lossy().into_owned(),
                    v.to_string_lossy().into_owned(),
                )
            })
            .collect()
    }

    #[test]
    fn sanitized_env_isolates_stage_and_drops_globals() {
        let stage = Path::new("/tmp/example-stage");
        let env = env_map(stage);
        assert!(!env.contains_key("VIRTUAL_ENV"));
        assert!(!env.contains_key("PYTHONPATH"));
        assert!(!env.contains_key("PYTHONHOME"));
        assert!(!env.contains_key("PIP_REQUIRE_VIRTUALENV"));
        assert!(!env.contains_key("COMFY_WHERE"));
        assert_eq!(
            env.get("HOME").map(String::as_str),
            Some("/tmp/example-stage/.sai-home")
        );
        assert_eq!(env.get("UV_PYTHON").map(String::as_str), Some("3.12"));
        assert!(
            env.get("UV_CACHE_DIR")
                .is_some_and(|v| v.starts_with("/tmp/example-stage/"))
        );
        assert!(
            env.get("UV_PYTHON_INSTALL_DIR")
                .is_some_and(|v| v.starts_with("/tmp/example-stage/"))
        );
        assert!(env.contains_key("PATH"));
    }

    #[test]
    fn version_token_reads_envelope_and_plain_text() {
        let envelope = br#"{"schema":"envelope/1","version":"1.33.0","data":{"version":"1.33.0"}}"#;
        assert_eq!(parse_version_token(envelope).as_deref(), Some("1.33.0"));
        assert_eq!(
            parse_version_token(b"uv 0.13.5 (x86_64-unknown-linux-gnu)").as_deref(),
            Some("0.13.5")
        );
        assert_eq!(parse_version_token(b"no version here"), None);
    }

    #[test]
    fn invalid_requests_are_refused_before_probes() {
        let toolchain = ComfyInstallToolchain::new(None, None);
        let mut request = minimal_install_request(PathBuf::from("/tmp/store"));
        request.download_budget_bytes = 0;
        let err = plan_comfy_install(&request, &toolchain).unwrap_err();
        assert_eq!(err.code, COMFY_INSTALL_INVALID_REQUEST);

        let mut request = minimal_install_request(PathBuf::from("/tmp/store"));
        request.download_budget_bytes = MINIMAL_CHECKPOINT_SIZE_BYTES - 1;
        let err = plan_comfy_install(&request, &toolchain).unwrap_err();
        assert_eq!(err.code, COMFY_INSTALL_INVALID_REQUEST);

        let mut request = minimal_install_request(PathBuf::from("/tmp/store"));
        request.sources[0].kind = "conjugated".to_string();
        let err = plan_comfy_install(&request, &toolchain).unwrap_err();
        assert_eq!(err.code, COMFY_INSTALL_INVALID_REQUEST);
    }

    #[test]
    fn degraded_plan_names_missing_tools() {
        let toolchain = ComfyInstallToolchain::new(None, None);
        let request = minimal_install_request(PathBuf::from("/tmp/store"));
        let plan = plan_comfy_install(&request, &toolchain).unwrap();
        assert_eq!(plan.status, "degraded");
        assert!(plan.read_only && !plan.network);
        assert_eq!(plan.counters.staging_writes, 0);
        assert_eq!(plan.counters.tool_probes, 0);
        assert_eq!(plan.toolchain.len(), 2);
        assert!(plan.toolchain.iter().all(|obs| obs.status == "missing"));
        assert!(plan.unknowns.iter().any(|u| u.contains("comfy-cli")));
        assert!(!plan.plan_digest.is_empty());
    }

    #[test]
    fn manifest_identity_ignores_timings_but_not_content() {
        let mut manifest = ComfyInstallManifest {
            schema: COMFY_INSTALL_MANIFEST_SCHEMA.to_string(),
            instance_id: String::new(),
            comfyui_version: "0.49.3".to_string(),
            comfyui_commit: MINIMAL_COMFYUI_COMMIT.to_string(),
            python_version: "3.12.14".to_string(),
            torch_version: "2.14.1+cu126".to_string(),
            comfy_cli_version: PINNED_COMFY_CLI_VERSION.to_string(),
            uv_version: "0.13.5".to_string(),
            checkpoints: vec![CheckpointObservation {
                filename: MINIMAL_CHECKPOINT_NAME.to_string(),
                size_bytes: 10,
                blake3: "a".repeat(64),
            }],
            server_version: "0.49.3".to_string(),
            node_count: 900,
            catalog_revision: "b".repeat(64),
            devices: vec!["cuda:0".to_string()],
            sources: vec![],
            plan_digest: "c".repeat(64),
            download_bytes_observed: 100,
            staged_bytes: 200,
            probe_duration_ms: 5,
            provision_duration_ms: 7,
            installed_on: "2026-12-23".to_string(),
            license_status: "unknown".to_string(),
        };
        let first = manifest_digest(&manifest);
        manifest.probe_duration_ms = 999;
        manifest.provision_duration_ms = 888;
        manifest.installed_on = "2027-01-01".to_string();
        assert_eq!(manifest_digest(&manifest), first);
        manifest.torch_version = "2.15.0".to_string();
        assert_ne!(manifest_digest(&manifest), first);
    }
}
