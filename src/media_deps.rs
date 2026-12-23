//! Workflow dependency resolution into a platform-specific
//! runtime lock (SAI-230, key P03 of Media 2026-12-23 v2;
//! `doc-010` / `decision-009`).
//!
//! Saiakera is the provisioning and reproducibility
//! authority, **not** a Python dependency resolver: it
//! delegates node mapping to `comfy-cli node deps-in-workflow`
//! (upstream ComfyUI-Manager mapping, comfy-cli >= 0.6) and
//! Python resolution to `uv`, then captures the native lock
//! output (`uv.lock`) verbatim by digest. It never invents a
//! `uv.lock`, never rewrites one, and never silently chooses
//! between incompatible versions: a conflict is attributed
//! to the profiles that declared it and refused, with
//! separate profiles proposed instead.
//!
//! The flow extends two existing seams without forking
//! either:
//!
//! - the SAI-228/229 declared requirements
//!   ([`crate::media_comfy::ComfyGraphRequirements`]) ride in
//!   as the declared side; the upstream mapping is compared
//!   against the actual catalog snapshot and dynamic
//!   requirements neither side resolves stay `unknown`;
//! - the SAI-226 provider lifecycle plan/verify shape
//!   (read-only plan with digest and counters, verify by
//!   re-observation under the exact identity): a plan
//!   mutates nothing outside a private staging directory,
//!   and lock capture re-checks the reviewed plan digest
//!   and the active-environment digest before and after
//!   the upstream resolver runs.
//!
//! Scope honesty: this module plans and captures locks. It
//! installs nothing, activates nothing and mutates no
//! Python environment (storage and activation are later
//! Media keys). Tool absence degrades to a precise plan
//! status (`degraded` / `conflict`), never to a fabricated
//! lock: capture without `uv` refuses.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::jobs::JobError;
use crate::media_comfy::{ComfyCatalogSnapshot, ComfyGraphRequirements};
use crate::provider_lifecycle::{
    LIFECYCLE_VERIFY_FAILED, LifecycleError, ObservedInstance, ProviderAdapter,
};

/// Schema of the read-only dependency plan (SAI-230).
pub const COMFY_DEPS_PLAN_SCHEMA: &str = "saiakera.comfy-deps-plan.v1";
/// Schema of the aggregate runtime lock (SAI-230).
pub const COMFY_RUNTIME_LOCK_SCHEMA: &str = "saiakera.comfy-runtime-lock.v1";
/// Stable code: a required upstream tool is absent.
pub const COMFY_DEPS_TOOL_MISSING: &str = "comfy_deps_tool_missing";
/// Stable code: an upstream tool ran and failed, timed out
/// or produced unusable output.
pub const COMFY_DEPS_TOOL_FAILED: &str = "comfy_deps_tool_failed";
/// Stable code: incompatible requirements were attributed
/// and refused; no version was chosen.
pub const COMFY_DEPS_CONFLICT: &str = "comfy_deps_conflict";
/// Stable code: the reviewed plan no longer matches the
/// request it is presented with.
pub const COMFY_DEPS_STALE_PLAN: &str = "comfy_deps_stale_plan";
/// Stable code: the aggregate lock does not verify against
/// the native lock bytes it references.
pub const COMFY_DEPS_LOCK_MISMATCH: &str = "comfy_deps_lock_mismatch";
/// Stable code: the declared active environment changed
/// while planning or capturing; nothing was activated.
pub const COMFY_DEPS_ACTIVE_ENV_CHANGED: &str = "comfy_deps_active_env_changed";
/// Stable code: the request itself is malformed.
pub const COMFY_DEPS_INVALID_REQUEST: &str = "comfy_deps_invalid_request";
/// Maximum workflow sources planned in one request.
pub const MAX_DEPS_SOURCES: usize = 16;
/// Maximum declared node-pack pins per source.
pub const MAX_DEPS_PINS_PER_SOURCE: usize = 64;
/// Maximum Python requirements merged into one resolution.
pub const MAX_DEPS_PYTHON_REQUIREMENTS: usize = 128;
/// Maximum bytes kept from one upstream tool stream.
pub const MAX_DEPS_TOOL_OUTPUT_BYTES: usize = 4 * 1024 * 1024;
/// Maximum native `uv.lock` bytes captured.
pub const MAX_DEPS_NATIVE_LOCK_BYTES: usize = 16 * 1024 * 1024;
/// Default per-tool wall-clock timeout.
pub const DEFAULT_DEPS_TOOL_TIMEOUT: Duration = Duration::from_secs(120);
/// Minimum comfy-cli version carrying `node deps-in-workflow`.
pub const MIN_COMFY_CLI_VERSION: (u64, u64) = (0, 6);

fn job_err(code: &'static str, message: impl Into<String>) -> JobError {
    JobError {
        code,
        message: message.into(),
        path: None,
    }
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

/// The upstream toolchain, by explicit paths: Saiakera
/// launches only the binaries the caller names (or the
/// trusted `comfy` / `uv` names found on an explicit
/// directory list), never a shell string.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DepsToolchain {
    /// `comfy-cli` binary (`comfy`), when resolved.
    pub comfy_cli: Option<PathBuf>,
    /// `uv` binary, when resolved.
    pub uv: Option<PathBuf>,
    /// ComfyUI workspace `deps-in-workflow` runs against.
    pub workspace: Option<PathBuf>,
    /// Upstream data mode: `remote`, `local` or `cache`.
    pub mode: String,
    /// Wall-clock timeout per upstream tool run.
    pub timeout: Duration,
}

impl DepsToolchain {
    /// Toolchain from explicit paths; `mode` must be
    /// `remote`, `local` or `cache`.
    pub fn new(
        comfy_cli: Option<PathBuf>,
        uv: Option<PathBuf>,
        workspace: Option<PathBuf>,
        mode: impl Into<String>,
    ) -> Self {
        Self {
            comfy_cli,
            uv,
            workspace,
            mode: mode.into(),
            timeout: DEFAULT_DEPS_TOOL_TIMEOUT,
        }
    }

    /// Resolves the trusted `comfy` and `uv` names inside
    /// `dirs` (the process `PATH` when empty, like the
    /// SAI-214 candidate scan). Absence stays absence: the
    /// fields are `None`, never a guessed location.
    pub fn from_path_dirs(dirs: &[PathBuf]) -> Self {
        let mut owned: Vec<PathBuf> = dirs.to_vec();
        if owned.is_empty() {
            if let Some(path) = std::env::var_os("PATH") {
                owned = std::env::split_paths(&path).collect();
            }
        }
        let find = |name: &str| -> Option<PathBuf> {
            owned
                .iter()
                .map(|dir| dir.join(name))
                .find(|candidate| candidate.is_file())
        };
        Self::new(find("comfy"), find("uv"), None, "remote")
    }

    /// Whether `mode` is one upstream `deps-in-workflow`
    /// accepts.
    pub fn mode_supported(&self) -> bool {
        matches!(self.mode.as_str(), "remote" | "local" | "cache")
    }
}

/// One caller-declared exact node-pack pin: `pack` at
/// exactly `version`. Pins are declarations, not
/// resolutions: two profiles pinning one pack at two
/// versions are an attributed conflict (AC3), never a
/// silent choice.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct NodePackPin {
    /// Node pack identity (registry id or upstream URL).
    pub pack: String,
    /// Exact declared version, verbatim.
    pub version: String,
}

/// One workflow source of a dependency request: the file
/// upstream mapping runs against, its declared SAI-228
/// requirements when known, its exact node pins and its
/// declared Python requirements.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WorkflowDepSource {
    /// Profile identity attributing this source's
    /// requirements (conflicts name it).
    pub profile_id: String,
    /// Workflow document the upstream mapper reads.
    pub workflow_path: PathBuf,
    /// Declared requirements (`saiakera.comfy-graph-requirements.v1`)
    /// when the caller already validated the graph;
    /// absent leaves node/model status to the catalog
    /// comparison and the upstream mapping.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requirements: Option<ComfyGraphRequirements>,
    /// Exact node-pack pins declared for this profile.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub node_pins: Vec<NodePackPin>,
    /// Python requirements declared for this profile,
    /// handed verbatim to the upstream resolver.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub python_requirements: Vec<String>,
}

/// One dependency planning/capture request. Planning is
/// noninteractive (upstream tools run with stdin closed
/// and no prompt flag) and writes only inside a private
/// staging directory.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ComfyDepsRequest {
    /// Workflow sources, 1..=16, profile ids unique.
    pub sources: Vec<WorkflowDepSource>,
    /// Request-level Python requirements merged into
    /// every source's declarations.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub python_requirements: Vec<String>,
    /// Declared active environment directory whose digest
    /// must not change across planning/capture. Absent
    /// leaves the comparison unrecorded (`unknown`),
    /// never claimed intact.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_env_dir: Option<PathBuf>,
    /// Directory literal model files are hashed from
    /// during capture; absent leaves every model digest
    /// `unknown`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_dir: Option<PathBuf>,
    /// Declared target platform; empty resolves to the
    /// observed host platform via
    /// [`crate::project::current_platform`].
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub platform: String,
    /// Declared Python version (`3.12`, `3.12.1` or a
    /// specifier such as `>=3.12`); empty leaves Python
    /// to the native lock's own `requires-python`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub python_version: Option<String>,
    /// Declared Torch version; when set it joins the
    /// upstream resolution as `torch==<version>`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub torch_version: Option<String>,
}

impl ComfyDepsRequest {
    /// Blake3 of the canonical request: what a reviewed
    /// plan binds and capture re-derives before trusting
    /// it (the SAI-226 stale-plan rule).
    pub fn request_digest(&self) -> String {
        canonical_digest(&serde_json::to_value(self).unwrap_or(Value::Null))
    }
}

/// One node pack exactly as upstream `deps-in-workflow`
/// spelled it: pack identity, install state and hash,
/// none of it re-interpreted.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct UpstreamNodePack {
    /// Pack identity (upstream git URL), verbatim.
    pub pack: String,
    /// Install state as reported (`not-installed`, …).
    pub state: String,
    /// Pack hash as reported (`-` when upstream has none).
    pub hash: String,
}

/// Per-node comparison of the declared requirements, the
/// upstream mapping and the actual catalog snapshot.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CatalogCompareEntry {
    /// Graph node id the entry is about.
    pub node_id: String,
    /// Node class type, verbatim.
    pub class_type: String,
    /// `python_module` observed for the class, when any
    /// side observed one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub python_module: Option<String>,
    /// `"observed"`, `"unknown"` or `"not_compared"`.
    pub catalog_status: String,
    /// `"mapped"`, `"unknown_node"` or `"not_run"`.
    pub upstream_status: String,
    /// True when neither upstream mapping nor catalog
    /// resolves this node: a dynamic requirement, marked
    /// unknown, never guessed (AC1).
    pub dynamic_unknown: bool,
    /// One-line attribution of the statuses above.
    pub detail: String,
}

/// One workflow source's mapping result inside a plan.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SourceDepsMapping {
    /// Profile identity of the source.
    pub profile_id: String,
    /// Workflow file name (never an absolute path).
    pub workflow_name: String,
    /// Blake3 of the workflow file bytes.
    pub workflow_digest: String,
    /// `"comfy-cli"` (upstream mapping ran), `"catalog"`
    /// (catalog projection only) or `"unavailable"`.
    pub mapping_source: String,
    /// Node packs upstream spelled, pack order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub node_packs: Vec<UpstreamNodePack>,
    /// Node types upstream could not map, verbatim.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unknown_nodes: Vec<String>,
    /// Declared-vs-catalog-vs-upstream comparison.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub catalog_compare: Vec<CatalogCompareEntry>,
    /// Declared exact pins of this source, verbatim.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub node_pins: Vec<NodePackPin>,
    /// Bounded unresolved descriptions for this source.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unresolved: Vec<String>,
}

/// One attributed incompatibility: the package two
/// profiles cannot share, who declared each side, and the
/// refusal remedy. A conflict never resolves by choosing.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DepsConflict {
    /// `"node_pack_pin"` or `"python_resolution"`.
    pub kind: String,
    /// Package or pack that cannot be shared.
    pub package: String,
    /// Profile ids attributing the incompatible sides.
    pub attributed_to: Vec<String>,
    /// One-line conflict and remedy.
    pub detail: String,
}

/// Observation of one upstream tool: path as resolved,
/// version as reported, status as observed. `"missing"`
/// and `"unsupported"` are data in the plan, not errors.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ToolObservation {
    /// Tool identity (`comfy-cli` or `uv`).
    pub tool: String,
    /// Resolved binary path, when found.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// Version as the tool reported it; `unknown` when
    /// unobserved.
    pub version: String,
    /// `"observed"`, `"missing"`, `"unsupported"` or
    /// `"failed"`.
    pub status: String,
    /// One-line attribution.
    pub detail: String,
}

/// Outcome of upstream model discovery, when the pinned
/// comfy-cli supports it at all: a model list Saiakera
/// could not machine-read is `unsupported_output`, never
/// a guessed inventory.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ModelDiscoveryObservation {
    /// `"observed"`, `"unsupported_output"` or `"not_run"`.
    pub status: String,
    /// One-line attribution.
    pub detail: String,
    /// Model names the tool listed, bounded; empty unless
    /// `observed`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub listed_models: Vec<String>,
}

/// Active-environment digest comparison across one call:
/// `unchanged` is only ever true when a directory was
/// declared and both digests were computed equal.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ActiveEnvObservation {
    /// Whether a directory comparison ran at all.
    pub compared: bool,
    /// Digest before the upstream runs (`unknown` when
    /// not compared or uncomputable).
    pub digest_before: String,
    /// Digest after the upstream runs.
    pub digest_after: String,
    /// True only when compared and equal.
    pub unchanged: bool,
    /// Files digested during the comparison.
    pub file_count: u64,
    /// True when the bounded walk truncated (names and
    /// lengths only past the bound).
    pub digest_truncated: bool,
}

/// Work counters proving what a plan or capture did:
/// upstream runs are counted, staging writes are counted,
/// and nothing here touches the active environment or
/// renders a project frame (always zero).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DepsCounters {
    /// `comfy-cli deps-in-workflow` runs attempted.
    pub comfy_cli_runs: u32,
    /// `uv lock` runs attempted (zero in plans).
    pub uv_runs: u32,
    /// Files written inside private staging directories.
    pub staging_writes: u32,
    /// Workflow sources planned.
    pub sources: usize,
    /// Attributed conflicts found.
    pub conflicts: usize,
    /// Project world samples rendered: always zero.
    pub new_world_samples: u64,
}

/// The declared/observed runtime environment triple every
/// plan and lock carries. Each field names its own
/// provenance; `unknown` is reported, never invented.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LockEnvironment {
    /// Platform identity (`linux-x86_64-gnu` style).
    pub platform: String,
    /// `"declared"`, `"observed"` or `"unknown"`.
    pub platform_status: String,
    /// Python identity or `requires-python` expression.
    pub python: String,
    /// `"declared"`, `"observed"` or `"unknown"`.
    pub python_status: String,
    /// Torch identity, or `unknown`.
    pub torch: String,
    /// `"declared"`, `"observed"` or `"unknown"`.
    pub torch_status: String,
}

/// The read-only dependency plan (SAI-230 AC1/AC3):
/// upstream mapping compared against the catalog,
/// attributed conflicts with proposed separate profiles,
/// unknowns, tool observations, the active-environment
/// comparison and the `plan_digest` capture must present
/// unchanged. Computing it writes only inside staging,
/// is noninteractive, and mutates no active environment.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ComfyDepsPlan {
    /// Plan schema (`saiakera.comfy-deps-plan.v1`).
    pub schema: String,
    /// `"ready"`, `"conflict"` or `"degraded"`.
    pub status: String,
    /// Always true: planning never activates or mutates
    /// an environment.
    pub read_only: bool,
    /// Always true: upstream tools run with stdin closed.
    pub noninteractive: bool,
    /// True when an upstream run could fetch remote data
    /// (comfy-cli `remote` mode), so the caller sees the
    /// network dimension instead of inferring it.
    pub network: bool,
    /// Digest of the request this plan reviewed.
    pub request_digest: String,
    /// Upstream tool observations, comfy-cli then uv.
    pub tool_observations: Vec<ToolObservation>,
    /// Upstream model-discovery outcome.
    pub model_discovery: ModelDiscoveryObservation,
    /// Per-source mapping and comparison results.
    pub sources: Vec<SourceDepsMapping>,
    /// Attributed incompatibilities; empty when compatible.
    pub conflicts: Vec<DepsConflict>,
    /// Separate profiles proposed instead of choosing a
    /// version (one per attributed profile) on conflict.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub proposed_profiles: Vec<String>,
    /// Python requirements merged for resolution,
    /// sorted and deduplicated, verbatim declarations.
    pub python_requirements: Vec<String>,
    /// Declared/observed environment triple.
    pub environment: LockEnvironment,
    /// Active-environment digest comparison.
    pub active_env: ActiveEnvObservation,
    /// What could not be observed (missing tools,
    /// unobserved licenses, unhashed models, …).
    pub unknowns: Vec<String>,
    /// Digest over request, mappings, conflicts and
    /// observations: capture re-derives it via the
    /// request digest and refuses a stale plan.
    pub plan_digest: String,
    /// Observed work counters.
    pub counters: DepsCounters,
}

/// One exact wheel identity captured from the native
/// `uv.lock`: name, version, file name and the sha256
/// the lock itself carries, verbatim.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WheelIdentity {
    /// Distribution name as locked.
    pub name: String,
    /// Locked version, verbatim.
    pub version: String,
    /// Wheel file name (URL basename from the lock).
    pub filename: String,
    /// `sha256:<hex>` exactly as the native lock spells it.
    pub sha256: String,
    /// Locked size in bytes when the lock carries one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size_bytes: Option<u64>,
    /// License status: `unknown` (the native lock carries
    /// no per-wheel license), never invented.
    pub license: String,
}

/// Reference to the captured native lock: the aggregate
/// lock points at these exact bytes by digest; it never
/// embeds a rewritten copy as its own authority.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct NativeLockRef {
    /// Resolving tool (`uv`).
    pub tool: String,
    /// Tool version as observed.
    pub tool_version: String,
    /// Blake3 of the exact native lock bytes.
    pub digest_blake3: String,
    /// `requires-python` the native lock declares.
    pub requires_python: String,
    /// Locked packages (excluding the staging root).
    pub package_count: usize,
}

/// One node pack inside the aggregate lock: upstream
/// spelling plus the declared pin version when a profile
/// pinned it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LockNodePack {
    /// Pack identity, verbatim.
    pub pack: String,
    /// Upstream install state, or `declared` for a
    /// pin-only pack upstream did not spell.
    pub state: String,
    /// Upstream hash, or `unknown` for a pin-only pack.
    pub hash: String,
    /// Declared exact version when pinned.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    /// `"observed"`, `"declared"` or `"unknown"`.
    pub status: String,
}

/// One model requirement inside the aggregate lock with
/// the digest of the file actually hashed, or an honest
/// `unknown` when no file was present to hash.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LockModel {
    /// Model filename, literally declared.
    pub name: String,
    /// Blake3 of `model_dir/<name>` bytes, or `unknown`.
    pub digest: String,
    /// Digest algorithm (`blake3` when observed).
    pub digest_algorithm: String,
    /// `"observed"`, `"declared"` (named, not hashed) or
    /// `"unknown"`.
    pub status: String,
    /// One-line attribution (catalog presence, absence).
    pub detail: String,
}

/// The aggregate runtime lock (SAI-230 AC2): native lock
/// reference by digest, exact wheel identities, node
/// packs with versions, model digests or unknowns,
/// Python/Torch/platform with provenance and license
/// status — assembled only from observed upstream output
/// and verbatim declarations.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ComfyRuntimeLock {
    /// Lock schema (`saiakera.comfy-runtime-lock.v1`).
    pub schema: String,
    /// Plan digest this capture discharged.
    pub plan_digest: String,
    /// Digest over every other field (self-digest empty):
    /// the aggregate lock identity.
    pub lock_digest: String,
    /// Native `uv.lock` reference by exact-byte digest.
    pub native_lock: NativeLockRef,
    /// Exact wheel identities from the native lock.
    pub wheels: Vec<WheelIdentity>,
    /// Node packs with upstream state/hash and pins.
    pub node_packs: Vec<LockNodePack>,
    /// Declared models with observed digests or unknowns.
    pub models: Vec<LockModel>,
    /// Python/Torch/platform with provenance.
    pub environment: LockEnvironment,
    /// License status summary: `unknown` — neither the
    /// native lock nor the upstream mapping carries
    /// per-artifact licenses in the observed output.
    pub license_status: String,
    /// Profile ids this lock was captured for.
    pub sources: Vec<String>,
}

/// Output of one bounded upstream run: exit status plus
/// at most `max_bytes` kept per stream.
struct BoundedRun {
    success: bool,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
}

/// Runs one tool with argv (never a shell), stdin closed
/// (the noninteractive guarantee), both streams drained
/// bounded, and a wall-clock timeout after which the
/// child is killed and reaped. The child never outlives
/// this call.
fn run_bounded(
    program: &Path,
    args: &[String],
    cwd: Option<&Path>,
    max_bytes: usize,
    timeout: Duration,
) -> Result<BoundedRun, JobError> {
    let failed = |message: String| job_err(COMFY_DEPS_TOOL_FAILED, message);
    let mut command = Command::new(program);
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(dir) = cwd {
        command.current_dir(dir);
    }
    let mut child = command
        .spawn()
        .map_err(|e| failed(format!("could not start {}: {e}", program.display())))?;
    let Some(stdout_pipe) = child.stdout.take() else {
        let _ = child.kill();
        let _ = child.wait();
        return Err(failed(format!(
            "the stdout of {} is unavailable",
            program.display()
        )));
    };
    let Some(stderr_pipe) = child.stderr.take() else {
        let _ = child.kill();
        let _ = child.wait();
        return Err(failed(format!(
            "the stderr of {} is unavailable",
            program.display()
        )));
    };
    let deadline = Instant::now() + timeout;
    std::thread::scope(|scope| -> Result<BoundedRun, JobError> {
        let stdout_reader = scope.spawn(move || {
            let mut buf = Vec::new();
            let _ = stdout_pipe
                .take((max_bytes + 1) as u64)
                .read_to_end(&mut buf);
            buf
        });
        let stderr_reader = scope.spawn(move || {
            let mut buf = Vec::new();
            let _ = stderr_pipe
                .take((max_bytes + 1) as u64)
                .read_to_end(&mut buf);
            buf
        });
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break status,
                Ok(None) => {
                    if Instant::now() >= deadline {
                        let _ = child.kill();
                        let _ = child.wait();
                        return Err(failed(format!(
                            "{} timed out after {} ms and was killed; no output was trusted",
                            program.display(),
                            timeout.as_millis()
                        )));
                    }
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(e) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(failed(format!(
                        "waiting on {} failed: {e}",
                        program.display()
                    )));
                }
            }
        };
        let mut stdout = stdout_reader.join().unwrap_or_default();
        let mut stderr = stderr_reader.join().unwrap_or_default();
        if stdout.len() > max_bytes || stderr.len() > max_bytes {
            return Err(failed(format!(
                "the output of {} exceeded the {} byte bound and was refused whole",
                program.display(),
                max_bytes
            )));
        }
        stdout.truncate(max_bytes);
        stderr.truncate(max_bytes);
        Ok(BoundedRun {
            success: status.success(),
            stdout,
            stderr,
        })
    })
}

/// Private staging directory for upstream runs, removed
/// on drop (success or failure). Nothing upstream writes
/// anywhere else on Saiakera's behalf.
struct StagingDir(PathBuf);

impl StagingDir {
    fn new(tag: &str) -> Result<Self, JobError> {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir =
            std::env::temp_dir().join(format!("saiakera-deps-{tag}-{}-{n}", std::process::id()));
        fs::create_dir_all(&dir).map_err(|e| {
            job_err(
                COMFY_DEPS_TOOL_FAILED,
                format!(
                    "could not create the staging directory {}: {e}",
                    dir.display()
                ),
            )
        })?;
        Ok(Self(dir))
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for StagingDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

const MAX_ENV_DIGEST_FILES: u64 = 4096;
const MAX_ENV_DIGEST_BYTES: u64 = 64 * 1024 * 1024;

/// Bounded digest of a directory tree: sorted relative
/// paths with per-file content digests (streamed),
/// symlinks by target text without following. Past the
/// bounds the walk records names and lengths only and
/// reports truncation. `None` when the root is not a
/// readable directory.
fn directory_digest(root: &Path) -> Option<(String, u64, bool)> {
    if !root.is_dir() {
        return None;
    }
    let mut entries: Vec<(String, PathBuf)> = Vec::new();
    let mut stack: Vec<(PathBuf, String)> = vec![(root.to_path_buf(), String::new())];
    while let Some((dir, prefix)) = stack.pop() {
        let read = fs::read_dir(&dir).ok()?;
        let mut children: Vec<PathBuf> = read.filter_map(|e| e.ok().map(|e| e.path())).collect();
        children.sort();
        // Push reversed so pops visit in sorted order.
        for child in children.into_iter().rev() {
            let name = child.file_name()?.to_string_lossy().into_owned();
            let rel = if prefix.is_empty() {
                name
            } else {
                format!("{prefix}/{name}")
            };
            entries.push((rel.clone(), child.clone()));
            if child.is_dir() && !child.is_symlink() {
                stack.push((child, rel));
            }
        }
    }
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    let mut hasher = blake3::Hasher::new();
    let mut total: u64 = 0;
    let mut truncated = false;
    let mut file_count: u64 = 0;
    for (rel, path) in &entries {
        let metadata = fs::symlink_metadata(path).ok()?;
        let len = metadata.len();
        hasher.update(rel.as_bytes());
        hasher.update(b"\0");
        if metadata.file_type().is_symlink() {
            let target = fs::read_link(path)
                .map(|t| t.to_string_lossy().into_owned())
                .unwrap_or_default();
            hasher.update(format!("link:{target}").as_bytes());
        } else if metadata.is_file() {
            file_count += 1;
            if file_count > MAX_ENV_DIGEST_FILES || total + len > MAX_ENV_DIGEST_BYTES {
                truncated = true;
                hasher.update(format!("len:{len}").as_bytes());
            } else {
                total += len;
                let mut file = fs::File::open(path).ok()?;
                let mut buf = [0u8; 8192];
                loop {
                    let read = file.read(&mut buf).ok()?;
                    if read == 0 {
                        break;
                    }
                    hasher.update(&buf[..read]);
                }
            }
        }
        hasher.update(b"\n");
    }
    Some((
        hasher.finalize().to_hex().to_string(),
        file_count,
        truncated,
    ))
}

fn active_env_before(dir: Option<&Path>) -> (String, u64, bool, Option<String>) {
    match dir {
        None => ("unknown".to_string(), 0, false, None),
        Some(path) => match directory_digest(path) {
            Some((digest, files, truncated)) => (digest, files, truncated, None),
            None => (
                "unknown".to_string(),
                0,
                false,
                Some(format!(
                    "active environment `{}` could not be digested; the comparison is unrecorded",
                    path.display()
                )),
            ),
        },
    }
}

fn active_env_after(
    dir: Option<&Path>,
    before: &str,
    before_files: u64,
    before_truncated: bool,
) -> (ActiveEnvObservation, Option<String>) {
    match dir {
        None => (
            ActiveEnvObservation {
                compared: false,
                digest_before: "unknown".to_string(),
                digest_after: "unknown".to_string(),
                unchanged: false,
                file_count: 0,
                digest_truncated: false,
            },
            None,
        ),
        Some(path) => match directory_digest(path) {
            Some((digest, files, truncated)) => {
                let unchanged = digest == before;
                let note = if unchanged {
                    None
                } else {
                    Some(format!(
                        "active environment `{}` changed during the upstream runs (digest {before} -> {digest}); the change is reported, not hidden",
                        path.display()
                    ))
                };
                (
                    ActiveEnvObservation {
                        compared: true,
                        digest_before: before.to_string(),
                        digest_after: digest,
                        unchanged,
                        file_count: files.max(before_files),
                        digest_truncated: truncated || before_truncated,
                    },
                    note,
                )
            }
            None => (
                ActiveEnvObservation {
                    compared: false,
                    digest_before: before.to_string(),
                    digest_after: "unknown".to_string(),
                    unchanged: false,
                    file_count: before_files,
                    digest_truncated: before_truncated,
                },
                Some(format!(
                    "active environment `{}` could not be re-digested after the upstream runs",
                    path.display()
                )),
            ),
        },
    }
}

fn observe_tool(
    tool: &str,
    program: &Option<PathBuf>,
    toolchain_timeout: Duration,
    apply_version_gate: bool,
) -> ToolObservation {
    let Some(path) = program else {
        return ToolObservation {
            tool: tool.to_string(),
            path: None,
            version: "unknown".to_string(),
            status: "missing".to_string(),
            detail: format!(
                "no `{tool}` binary was resolved; Saiakera launches only named binaries"
            ),
        };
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
    let version = run_bounded(
        path,
        &["--version".to_string()],
        None,
        64 * 1024,
        toolchain_timeout.min(Duration::from_secs(15)),
    )
    .ok()
    .and_then(|run| parse_tool_version(&run.stdout));
    let version_text = version.clone().unwrap_or_else(|| "unknown".to_string());
    if apply_version_gate
        && let Some((major, minor)) = version.as_deref().and_then(version_major_minor)
        && (major, minor) < MIN_COMFY_CLI_VERSION
    {
        return ToolObservation {
            tool: tool.to_string(),
            path: Some(path.display().to_string()),
            version: version_text.clone(),
            status: "unsupported".to_string(),
            detail: format!(
                "comfy-cli {version_text} predates deps-in-workflow (needs >= {}.{}); the mapping is not run",
                MIN_COMFY_CLI_VERSION.0, MIN_COMFY_CLI_VERSION.1
            ),
        };
    }
    ToolObservation {
        tool: tool.to_string(),
        path: Some(path.display().to_string()),
        status: "observed".to_string(),
        version: version_text,
        detail: "the binary answered its version probe".to_string(),
    }
}

fn declare_environment(request: &ComfyDepsRequest) -> LockEnvironment {
    let (platform, platform_status) = if request.platform.trim().is_empty() {
        (crate::project::current_platform(), "observed".to_string())
    } else {
        (request.platform.trim().to_string(), "declared".to_string())
    };
    let (python, python_status) = match &request.python_version {
        Some(text) if !text.trim().is_empty() => (text.trim().to_string(), "declared".to_string()),
        _ => ("unknown".to_string(), "unknown".to_string()),
    };
    let (torch, torch_status) = match &request.torch_version {
        Some(text) if !text.trim().is_empty() => (text.trim().to_string(), "declared".to_string()),
        _ => ("unknown".to_string(), "unknown".to_string()),
    };
    LockEnvironment {
        platform,
        platform_status,
        python,
        python_status,
        torch,
        torch_status,
    }
}

fn merged_python_requirements(request: &ComfyDepsRequest) -> Vec<String> {
    let mut merged: BTreeSet<String> = BTreeSet::new();
    for requirement in &request.python_requirements {
        merged.insert(requirement.trim().to_string());
    }
    for source in &request.sources {
        for requirement in &source.python_requirements {
            merged.insert(requirement.trim().to_string());
        }
    }
    // A declared Torch joins the upstream resolution
    // verbatim as a pin; undeclared Torch stays unknown
    // in the lock instead of being guessed here.
    if let Some(torch) = &request.torch_version
        && !torch.trim().is_empty()
    {
        merged.insert(format!("torch=={}", torch.trim()));
    }
    merged.into_iter().collect()
}

/// Parses one upstream `deps-in-workflow` output document
/// (`custom_nodes` / `unknown_nodes`, the observed 1.33
/// shape): packs by identity, unknown node types verbatim.
fn parse_upstream_deps(document: &Value) -> (Vec<UpstreamNodePack>, Vec<String>) {
    let mut packs = Vec::new();
    if let Some(map) = document.get("custom_nodes").and_then(Value::as_object) {
        for (pack, entry) in map {
            if packs.len() >= 256 {
                break;
            }
            packs.push(UpstreamNodePack {
                pack: truncate_chars(pack, 512),
                state: truncate_chars(
                    entry
                        .get("state")
                        .and_then(Value::as_str)
                        .unwrap_or("unknown"),
                    128,
                )
                .to_string(),
                hash: truncate_chars(
                    entry
                        .get("hash")
                        .and_then(Value::as_str)
                        .unwrap_or("unknown"),
                    256,
                )
                .to_string(),
            });
        }
    }
    packs.sort_by(|a, b| a.pack.cmp(&b.pack));
    let mut unknown: Vec<String> = document
        .get("unknown_nodes")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .take(256)
                .map(|text| truncate_chars(text, 256).to_string())
                .collect()
        })
        .unwrap_or_default();
    unknown.sort();
    unknown.dedup();
    (packs, unknown)
}

fn absolute_workflow_path(path: &Path) -> PathBuf {
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .map(|cwd| cwd.join(path))
            .unwrap_or_else(|_| path.to_path_buf())
    }
}

fn stderr_tail(stderr: &[u8], max_lines: usize) -> String {
    let text = String::from_utf8_lossy(stderr);
    let lines: Vec<&str> = text
        .lines()
        .filter(|line| !line.trim().is_empty())
        .collect();
    let start = lines.len().saturating_sub(max_lines);
    truncate_chars(&lines[start..].join(" / "), 512)
}

fn push_bounded(list: &mut Vec<String>, entry: String, cap: usize) {
    if list.len() < cap && !list.contains(&entry) {
        list.push(entry);
    }
}

fn read_workflow_bytes(path: &Path, profile_id: &str) -> Result<Vec<u8>, JobError> {
    let metadata = fs::metadata(path).map_err(|e| {
        job_err(
            COMFY_DEPS_INVALID_REQUEST,
            format!(
                "workflow `{}` of profile `{profile_id}` cannot be read: {e}",
                path.display()
            ),
        )
    })?;
    if metadata.len() > MAX_DEPS_NATIVE_LOCK_BYTES as u64 {
        return Err(job_err(
            COMFY_DEPS_INVALID_REQUEST,
            format!(
                "workflow `{}` of profile `{profile_id}` is {} bytes, over the {} byte bound",
                path.display(),
                metadata.len(),
                MAX_DEPS_NATIVE_LOCK_BYTES
            ),
        ));
    }
    fs::read(path).map_err(|e| {
        job_err(
            COMFY_DEPS_INVALID_REQUEST,
            format!(
                "workflow `{}` of profile `{profile_id}` cannot be read: {e}",
                path.display()
            ),
        )
    })
}

/// Plans dependency resolution for one request (AC1/AC3):
/// delegates node mapping to `comfy-cli node
/// deps-in-workflow` when the pinned tool is present,
/// compares the declared requirements against the actual
/// catalog snapshot, attributes incompatible exact pins
/// without choosing between them, and records the
/// active-environment digest before/after. Read-only and
/// noninteractive: the only writes are upstream outputs
/// inside a private staging directory, removed on return.
///
/// # Errors
/// [`COMFY_DEPS_INVALID_REQUEST`] for a malformed request
/// or an unreadable workflow file. Tool absence, tool
/// failure and conflicts are plan data (`degraded` /
/// `conflict`), not errors.
pub fn plan_comfy_deps(
    request: &ComfyDepsRequest,
    toolchain: &DepsToolchain,
    catalog: Option<&ComfyCatalogSnapshot>,
) -> Result<ComfyDepsPlan, JobError> {
    validate_request(request, toolchain)?;
    let mut unknowns: Vec<String> = Vec::new();
    let (digest_before, files_before, truncated_before, before_note) =
        active_env_before(request.active_env_dir.as_deref());
    if let Some(note) = before_note {
        unknowns.push(note);
    }
    if request.active_env_dir.is_none() {
        unknowns.push(
            "no active environment directory was declared; intactness is unrecorded, never claimed"
                .to_string(),
        );
    }
    let comfy_obs = observe_tool("comfy-cli", &toolchain.comfy_cli, toolchain.timeout, true);
    let uv_obs = observe_tool("uv", &toolchain.uv, toolchain.timeout, false);
    let comfy_usable = comfy_obs.status == "observed";
    let mut counters = DepsCounters {
        comfy_cli_runs: 0,
        uv_runs: 0,
        staging_writes: 0,
        sources: request.sources.len(),
        conflicts: 0,
        new_world_samples: 0,
    };
    let staging = if comfy_usable {
        Some(StagingDir::new("plan")?)
    } else {
        None
    };
    let mut mappings: Vec<SourceDepsMapping> = Vec::new();
    let mut network = false;
    for (index, source) in request.sources.iter().enumerate() {
        let bytes = read_workflow_bytes(&source.workflow_path, &source.profile_id)?;
        let workflow_digest = blake3_hex(&bytes);
        let workflow_name = source
            .workflow_path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| "workflow".to_string());
        let mut unresolved: Vec<String> = Vec::new();
        if let Some(requirements) = &source.requirements {
            for entry in &requirements.unresolved {
                push_bounded(&mut unresolved, entry.clone(), 64);
            }
        }
        let (mut packs, mut unknown_nodes, mapping_source) = if comfy_usable {
            let staging = staging.as_ref().expect("staging exists when usable");
            let output = staging.path().join(format!("deps-{index}.json"));
            let mut args: Vec<String> = Vec::new();
            if let Some(workspace) = &toolchain.workspace {
                args.push("--workspace".to_string());
                args.push(workspace.display().to_string());
            }
            args.push("--json".to_string());
            args.extend(
                [
                    "node",
                    "deps-in-workflow",
                    "--workflow",
                    &absolute_workflow_path(&source.workflow_path)
                        .display()
                        .to_string(),
                    "--output",
                    &output.display().to_string(),
                    "--mode",
                    &toolchain.mode,
                ]
                .iter()
                .map(|text| text.to_string()),
            );
            counters.comfy_cli_runs += 1;
            counters.staging_writes += 1;
            if toolchain.mode == "remote" {
                network = true;
            }
            let program = toolchain.comfy_cli.clone().expect("usable implies present");
            match run_bounded(
                &program,
                &args,
                None,
                MAX_DEPS_TOOL_OUTPUT_BYTES,
                toolchain.timeout,
            ) {
                Ok(run) if run.success && output.is_file() => {
                    match fs::read(&output)
                        .ok()
                        .and_then(|raw| serde_json::from_slice::<Value>(&raw).ok())
                    {
                        Some(document) => {
                            let (packs, unknown) = parse_upstream_deps(&document);
                            (packs, unknown, "comfy-cli")
                        }
                        None => {
                            push_bounded(
                                &mut unresolved,
                                format!(
                                    "comfy-cli deps-in-workflow output for `{workflow_name}` was not a readable dependencies document; the mapping is unavailable"
                                ),
                                64,
                            );
                            (Vec::new(), Vec::new(), "unavailable")
                        }
                    }
                }
                Ok(run) => {
                    push_bounded(
                        &mut unresolved,
                        format!(
                            "comfy-cli deps-in-workflow failed for `{workflow_name}`: {}",
                            stderr_tail(&run.stderr, 2)
                        ),
                        64,
                    );
                    (Vec::new(), Vec::new(), "unavailable")
                }
                Err(error) => {
                    push_bounded(
                        &mut unresolved,
                        format!(
                            "comfy-cli deps-in-workflow could not run for `{workflow_name}`: {}",
                            truncate_chars(&error.message, 384)
                        ),
                        64,
                    );
                    (Vec::new(), Vec::new(), "unavailable")
                }
            }
        } else if catalog.is_some() || source.requirements.is_some() {
            (Vec::new(), Vec::new(), "catalog")
        } else {
            (Vec::new(), Vec::new(), "unavailable")
        };
        packs.sort_by(|a, b| a.pack.cmp(&b.pack));
        unknown_nodes.sort();
        unknown_nodes.dedup();

        let mut catalog_compare: Vec<CatalogCompareEntry> = Vec::new();
        if let Some(requirements) = &source.requirements {
            for node in &requirements.nodes {
                let catalog_status = match catalog {
                    Some(snapshot) if snapshot.catalogs_node(&node.class_type) => "observed",
                    Some(_) => "unknown",
                    None => "not_compared",
                }
                .to_string();
                let python_module = node
                    .python_module
                    .clone()
                    .filter(|module| !module.is_empty())
                    .or_else(|| {
                        catalog
                            .and_then(|snapshot| snapshot.node_python_module(&node.class_type))
                            .filter(|module| !module.is_empty())
                            .map(str::to_string)
                    });
                let upstream_status = if mapping_source == "comfy-cli" {
                    if unknown_nodes.contains(&node.class_type) {
                        "unknown_node"
                    } else {
                        "mapped"
                    }
                } else {
                    "not_run"
                }
                .to_string();
                let dynamic_unknown = upstream_status == "unknown_node"
                    || catalog_status == "unknown"
                    || (mapping_source == "unavailable" && node.status == "unknown")
                    || (mapping_source == "catalog" && node.status == "unknown");
                let detail = if dynamic_unknown {
                    format!(
                        "node `{}` ({}) is a dynamic requirement: upstream {}, catalog {}",
                        node.node_id, node.class_type, upstream_status, catalog_status
                    )
                } else {
                    format!(
                        "node `{}` ({}) upstream {}, catalog {}",
                        node.node_id, node.class_type, upstream_status, catalog_status
                    )
                };
                catalog_compare.push(CatalogCompareEntry {
                    node_id: node.node_id.clone(),
                    class_type: node.class_type.clone(),
                    python_module,
                    catalog_status,
                    upstream_status,
                    dynamic_unknown,
                    detail,
                });
            }
            if let Some(snapshot) = catalog {
                for model in &requirements.models {
                    if let Some(name) = &model.name
                        && !snapshot.catalogs_model(name)
                    {
                        push_bounded(
                            &mut unresolved,
                            format!(
                                "model `{name}` declared by profile `{}` is not in catalog revision {}",
                                source.profile_id,
                                snapshot.revision()
                            ),
                            64,
                        );
                    }
                }
            }
        }
        mappings.push(SourceDepsMapping {
            profile_id: source.profile_id.clone(),
            workflow_name,
            workflow_digest,
            mapping_source: mapping_source.to_string(),
            node_packs: packs,
            unknown_nodes,
            catalog_compare,
            node_pins: source.node_pins.clone(),
            unresolved,
        });
    }

    // Attributed exact-pin conflicts (AC3): one pack at
    // two declared versions can never share one lock.
    let mut by_pack: BTreeMap<String, BTreeMap<String, BTreeSet<String>>> = BTreeMap::new();
    for source in &request.sources {
        for pin in &source.node_pins {
            by_pack
                .entry(pin.pack.clone())
                .or_default()
                .entry(pin.version.clone())
                .or_default()
                .insert(source.profile_id.clone());
        }
    }
    let mut conflicts: Vec<DepsConflict> = Vec::new();
    for (pack, versions) in &by_pack {
        if versions.len() > 1 {
            let mut attributed: Vec<String> = versions
                .values()
                .flat_map(|profiles| profiles.iter().cloned())
                .collect();
            attributed.sort();
            attributed.dedup();
            let sides: Vec<String> = versions
                .iter()
                .map(|(version, profiles)| {
                    format!(
                        "{} (declared by {})",
                        version,
                        profiles.iter().cloned().collect::<Vec<_>>().join(", ")
                    )
                })
                .collect();
            conflicts.push(DepsConflict {
                kind: "node_pack_pin".to_string(),
                package: pack.clone(),
                attributed_to: attributed,
                detail: format!(
                    "pack `{pack}` is pinned incompatibly: {}; no version was chosen — split into separate profiles or refuse one pin",
                    sides.join(" vs ")
                ),
            });
        }
    }
    let mut proposed_profiles: Vec<String> = Vec::new();
    if !conflicts.is_empty() {
        let mut attributed: BTreeSet<String> = BTreeSet::new();
        for conflict in &conflicts {
            for profile in &conflict.attributed_to {
                attributed.insert(profile.clone());
            }
        }
        proposed_profiles = attributed.into_iter().collect();
    }
    counters.conflicts = conflicts.len();

    let model_discovery = observe_model_discovery(toolchain, comfy_usable);
    let environment = declare_environment(request);
    let python_requirements = merged_python_requirements(request);
    let (active_env, after_note) = active_env_after(
        request.active_env_dir.as_deref(),
        &digest_before,
        files_before,
        truncated_before,
    );
    if let Some(note) = after_note {
        unknowns.push(note);
    }
    if active_env.compared && !active_env.unchanged {
        unknowns.push(
            "the declared active environment changed across planning; treat the plan as evidence, not as a clean run"
                .to_string(),
        );
    }
    if catalog.is_none() {
        unknowns.push(
            "no catalog snapshot was supplied; catalog comparisons are not_compared".to_string(),
        );
    }
    if uv_obs.status != "observed" {
        unknowns.push(format!(
            "uv is {}: lock capture will refuse rather than invent a native lock",
            uv_obs.status
        ));
    } else {
        unknowns.push("uv was not run during planning; capture runs it in staging".to_string());
    }
    if environment.python_status == "unknown" {
        unknowns.push(
            "Python is undeclared; the native lock's requires-python will be the observed value"
                .to_string(),
        );
    }
    if environment.torch_status == "unknown" {
        unknowns.push("Torch is undeclared and stays unknown in the aggregate lock".to_string());
    }
    for mapping in &mappings {
        if mapping.mapping_source == "unavailable" {
            unknowns.push(format!(
                "profile `{}` has no upstream or catalog mapping; its requirements stay unknown",
                mapping.profile_id
            ));
        }
        for pack in &mapping.node_packs {
            if pack.hash == "-" || pack.hash.is_empty() {
                unknowns.push(format!(
                    "pack `{}` carries no upstream hash (`-`); its version stays as upstream spelled it",
                    pack.pack
                ));
            }
        }
    }
    unknowns.push(
        "per-artifact licenses are unobserved: neither the native lock nor the upstream mapping carries them"
            .to_string(),
    );
    unknowns.push(
        "model digests are captured only from files present under a declared model directory"
            .to_string(),
    );

    let status = if !conflicts.is_empty() {
        "conflict"
    } else if mappings.iter().any(|m| m.mapping_source == "unavailable")
        || comfy_obs.status != "observed"
    {
        "degraded"
    } else {
        "ready"
    }
    .to_string();

    let request_digest = request.request_digest();
    let mut plan = ComfyDepsPlan {
        schema: COMFY_DEPS_PLAN_SCHEMA.to_string(),
        status,
        read_only: true,
        noninteractive: true,
        network,
        request_digest: request_digest.clone(),
        tool_observations: vec![comfy_obs, uv_obs],
        model_discovery,
        sources: mappings,
        conflicts,
        proposed_profiles,
        python_requirements,
        environment,
        active_env,
        unknowns,
        plan_digest: String::new(),
        counters,
    };
    plan.plan_digest = plan_digest_of(&plan);
    Ok(plan)
}

fn plan_digest_of(plan: &ComfyDepsPlan) -> String {
    canonical_digest(&serde_json::json!({
        "schema": plan.schema,
        "status": plan.status,
        "request_digest": plan.request_digest,
        "tool_observations": plan.tool_observations.iter().map(|o| serde_json::json!({
            "tool": o.tool, "status": o.status, "version": o.version,
        })).collect::<Vec<_>>(),
        "model_discovery_status": plan.model_discovery.status,
        "sources": serde_json::to_value(&plan.sources).unwrap_or(Value::Null),
        "conflicts": serde_json::to_value(&plan.conflicts).unwrap_or(Value::Null),
        "proposed_profiles": plan.proposed_profiles,
        "python_requirements": plan.python_requirements,
        "environment": serde_json::to_value(&plan.environment).unwrap_or(Value::Null),
        "active_env": serde_json::to_value(&plan.active_env).unwrap_or(Value::Null),
        "unknowns": plan.unknowns,
        "counters": serde_json::to_value(&plan.counters).unwrap_or(Value::Null),
    }))
}

fn observe_model_discovery(
    toolchain: &DepsToolchain,
    comfy_usable: bool,
) -> ModelDiscoveryObservation {
    if !comfy_usable {
        return ModelDiscoveryObservation {
            status: "not_run".to_string(),
            detail: "comfy-cli is missing or unsupported; model discovery was not run".to_string(),
            listed_models: Vec::new(),
        };
    }
    let Some(workspace) = &toolchain.workspace else {
        return ModelDiscoveryObservation {
            status: "not_run".to_string(),
            detail: "model discovery needs a comfy-cli workspace; none was declared".to_string(),
            listed_models: Vec::new(),
        };
    };
    let program = toolchain.comfy_cli.clone().expect("usable implies present");
    let args = vec![
        "--workspace".to_string(),
        workspace.display().to_string(),
        "--json".to_string(),
        "model".to_string(),
        "list".to_string(),
    ];
    match run_bounded(
        &program,
        &args,
        None,
        MAX_DEPS_TOOL_OUTPUT_BYTES,
        toolchain.timeout,
    ) {
        Ok(run) if run.success => {
            let names = parse_model_list(&run.stdout);
            match names {
                Some(listed) => ModelDiscoveryObservation {
                    status: "observed".to_string(),
                    detail: "comfy-cli model list emitted a machine-readable inventory".to_string(),
                    listed_models: listed,
                },
                None => ModelDiscoveryObservation {
                    status: "unsupported_output".to_string(),
                    detail: "comfy-cli model list did not emit machine-readable JSON in this version; no inventory was guessed from its table output".to_string(),
                    listed_models: Vec::new(),
                },
            }
        }
        Ok(run) => ModelDiscoveryObservation {
            status: "not_run".to_string(),
            detail: format!(
                "comfy-cli model list failed: {}",
                stderr_tail(&run.stderr, 2)
            ),
            listed_models: Vec::new(),
        },
        Err(error) => ModelDiscoveryObservation {
            status: "not_run".to_string(),
            detail: format!(
                "comfy-cli model list could not run: {}",
                truncate_chars(&error.message, 384)
            ),
            listed_models: Vec::new(),
        },
    }
}

/// Extracts model names from a machine-readable model
/// list: a JSON array, or an envelope whose `data` is an
/// array of names / `{name}` objects. Anything else
/// (including comfy-cli's human table) is `None`.
fn parse_model_list(stdout: &[u8]) -> Option<Vec<String>> {
    let text = String::from_utf8_lossy(stdout);
    let trimmed = text.trim();
    if !trimmed.starts_with('[') && !trimmed.starts_with('{') {
        return None;
    }
    let value: Value = serde_json::from_str(trimmed).ok()?;
    let items = match &value {
        Value::Array(items) => items.clone(),
        Value::Object(_) => match value.get("data") {
            Some(Value::Array(items)) => items.clone(),
            _ => return None,
        },
        _ => return None,
    };
    let mut names: Vec<String> = Vec::new();
    for item in &items {
        if names.len() >= 256 {
            break;
        }
        match item {
            Value::String(name) => names.push(truncate_chars(name, 256).to_string()),
            Value::Object(_) => {
                if let Some(name) = item.get("name").and_then(Value::as_str) {
                    names.push(truncate_chars(name, 256).to_string());
                }
            }
            _ => {}
        }
    }
    Some(names)
}

/// One package extracted from a native `uv.lock`, before
/// wheel projection. Name/version stay on the extraction
/// record (tests and future projections read them);
/// wheels already carry them per artifact.
#[allow(dead_code)]
struct ParsedPackage {
    name: String,
    version: String,
    is_root: bool,
    wheels: Vec<WheelIdentity>,
}

fn quoted_field<'a>(text: &'a str, key: &str) -> Option<&'a str> {
    let needle = format!("{key} = \"");
    let start = text.find(&needle)? + needle.len();
    let rest = &text[start..];
    let end = rest.find('"')?;
    Some(&rest[..end])
}

/// Extracts `(url, hash, size)` artifact rows from one
/// inline-table segment (`sdist = { … }` or the entries of
/// `wheels = [ { … }, … ]`), in document order.
fn artifact_rows(segment: &str) -> Vec<(String, String, Option<u64>)> {
    let mut rows = Vec::new();
    let mut rest = segment;
    while let Some(url_start) = rest.find("url = \"") {
        let after_url = &rest[url_start + "url = \"".len()..];
        let Some(url_end) = after_url.find('"') else {
            break;
        };
        let url = &after_url[..url_end];
        let after = &after_url[url_end..];
        let Some(hash) = quoted_field(after, "hash") else {
            break;
        };
        let entry_end = after.find('}').unwrap_or(after.len());
        let entry = &after[..entry_end];
        let size = entry.find("size = ").and_then(|pos| {
            let digits: String = entry[pos + "size = ".len()..]
                .chars()
                .take_while(|c| c.is_ascii_digit())
                .collect();
            digits.parse::<u64>().ok()
        });
        rows.push((url.to_string(), hash.to_string(), size));
        rest = &after_url[url_end..];
    }
    rows
}

/// Parses the observed native `uv.lock` subset (extraction
/// only; the bytes are never rewritten): top-level
/// `requires-python`, per-package name/version and the
/// `sdist`/`wheels` url+hash+size rows upstream locked.
fn parse_uv_lock(text: &str) -> Result<(String, Vec<ParsedPackage>), JobError> {
    let failed = |detail: &str| {
        job_err(
            COMFY_DEPS_TOOL_FAILED,
            format!("the native uv.lock could not be read: {detail}"),
        )
    };
    let mut requires_python = String::new();
    let mut blocks: Vec<String> = Vec::new();
    let mut current: Option<String> = None;
    for line in text.lines() {
        if line.trim() == "[[package]]" {
            if let Some(block) = current.take() {
                blocks.push(block);
            }
            current = Some(String::new());
            continue;
        }
        match &mut current {
            Some(block) => {
                block.push_str(line);
                block.push('\n');
            }
            None => {
                if requires_python.is_empty()
                    && let Some(value) = quoted_field(line, "requires-python")
                {
                    requires_python = value.to_string();
                }
            }
        }
    }
    if let Some(block) = current.take() {
        blocks.push(block);
    }
    if blocks.is_empty() {
        return Err(failed("it carries no [[package]] entries"));
    }
    let mut packages = Vec::new();
    for block in &blocks {
        let Some(name) = quoted_field(block, "name") else {
            continue;
        };
        let version = quoted_field(block, "version")
            .unwrap_or_default()
            .to_string();
        let is_root = block.lines().any(|line| {
            line.trim_start().starts_with("source =")
                && (line.contains("virtual") || line.contains("editable"))
        });
        let mut wheels: Vec<WheelIdentity> = Vec::new();
        if let Some(sdist_start) = block.find("sdist = {") {
            let segment = &block[sdist_start..];
            let segment = &segment[..segment.find('\n').unwrap_or(segment.len())];
            for (url, hash, size) in artifact_rows(segment) {
                wheels.push(wheel_identity(name, &version, &url, &hash, size));
            }
        }
        if let Some(wheels_start) = block.find("wheels = [") {
            let after = &block[wheels_start + "wheels = [".len()..];
            let depth_end = after.find("\n]");
            let segment = depth_end.map(|end| &after[..end]).unwrap_or(after);
            for (url, hash, size) in artifact_rows(segment) {
                wheels.push(wheel_identity(name, &version, &url, &hash, size));
            }
        }
        packages.push(ParsedPackage {
            name: name.to_string(),
            version,
            is_root,
            wheels,
        });
    }
    if packages.is_empty() {
        return Err(failed("no readable [[package]] name was found"));
    }
    Ok((requires_python, packages))
}

fn wheel_identity(
    name: &str,
    version: &str,
    url: &str,
    hash: &str,
    size: Option<u64>,
) -> WheelIdentity {
    WheelIdentity {
        name: name.to_string(),
        version: version.to_string(),
        filename: url.rsplit('/').next().unwrap_or(url).to_string(),
        sha256: hash.to_string(),
        size_bytes: size,
        license: "unknown".to_string(),
    }
}

/// Maps a declared Python version to the staging
/// project's `requires-python`: specifiers verbatim,
/// `3.12` to `>=3.12,<3.13`, `3` to `>=3,<4`, undeclared
/// to the conservative `>=3.9`.
fn requires_python_expr(declared: Option<&str>) -> String {
    let Some(text) = declared.map(str::trim).filter(|text| !text.is_empty()) else {
        return ">=3.9".to_string();
    };
    if text.starts_with(['<', '>', '=', '~', '!']) {
        return text.to_string();
    }
    let parts: Vec<&str> = text.split('.').collect();
    let numeric = parts
        .iter()
        .all(|part| !part.is_empty() && part.chars().all(|c| c.is_ascii_digit()));
    if numeric && parts.len() == 1 {
        let major: u64 = parts[0].parse().unwrap_or(3);
        let following = major_next(major);
        return format!(">={major},<{following}");
    }
    if numeric && parts.len() >= 2 {
        let major: u64 = parts[0].parse().unwrap_or(3);
        let minor: u64 = parts[1].parse().unwrap_or(9);
        let following = next(minor);
        return format!(">={major}.{minor},<{major}.{following}");
    }
    ">=3.9".to_string()
}

fn next(value: u64) -> u64 {
    value + 1
}

fn major_next(major: u64) -> u64 {
    major + 1
}

fn staging_pyproject(request: &ComfyDepsRequest, requirements: &[String]) -> String {
    let mut out = String::new();
    out.push_str("[project]\n");
    out.push_str("name = \"saiakera-comfy-runtime\"\n");
    out.push_str("version = \"0.0.0\"\n");
    out.push_str(&format!(
        "requires-python = \"{}\"\n",
        requires_python_expr(request.python_version.as_deref())
    ));
    out.push_str("dependencies = [\n");
    for requirement in requirements {
        out.push_str(&format!("    \"{requirement}\",\n"));
    }
    out.push_str("]\n");
    out
}

fn stream_blake3(path: &Path) -> Option<String> {
    let mut file = fs::File::open(path).ok()?;
    let mut hasher = blake3::Hasher::new();
    let mut buf = [0u8; 65536];
    loop {
        let read = file.read(&mut buf).ok()?;
        if read == 0 {
            break;
        }
        hasher.update(&buf[..read]);
    }
    Some(hasher.finalize().to_hex().to_string())
}

fn lock_digest_of(lock: &ComfyRuntimeLock) -> String {
    let mut value = serde_json::to_value(lock).unwrap_or(Value::Null);
    if let Some(map) = value.as_object_mut() {
        map.insert("lock_digest".to_string(), Value::String(String::new()));
    }
    canonical_digest(&value)
}

/// Captures the aggregate runtime lock for a reviewed
/// plan (AC2): re-checks the request digest, refuses a
/// conflicted plan naming its attribution, resolves the
/// declared Python requirements with upstream `uv` in a
/// private staging directory, and assembles the
/// aggregate lock from the native `uv.lock` bytes (by
/// digest), the plan's upstream node packs and pins, and
/// model files actually present. The captured `uv.lock`
/// is referenced, never rewritten or invented; on any
/// refusal no lock is produced and no version is chosen.
///
/// # Errors
/// [`COMFY_DEPS_STALE_PLAN`] when the request moved since
/// planning; [`COMFY_DEPS_CONFLICT`] with the attributed
/// conflict when the plan conflicts or `uv` cannot
/// resolve; [`COMFY_DEPS_TOOL_MISSING`] without `uv`;
/// [`COMFY_DEPS_ACTIVE_ENV_CHANGED`] when the declared
/// active environment moved across capture.
pub fn capture_runtime_lock(
    request: &ComfyDepsRequest,
    toolchain: &DepsToolchain,
    catalog: Option<&ComfyCatalogSnapshot>,
    plan: &ComfyDepsPlan,
) -> Result<ComfyRuntimeLock, JobError> {
    validate_request(request, toolchain)?;
    if request.request_digest() != plan.request_digest {
        return Err(job_err(
            COMFY_DEPS_STALE_PLAN,
            format!(
                "the request digest {} does not match the reviewed plan {}; re-run read-only planning and review the new digest before capturing",
                request.request_digest(),
                plan.request_digest
            ),
        ));
    }
    if plan.status == "conflict" || !plan.conflicts.is_empty() {
        let first = plan
            .conflicts
            .first()
            .map(|conflict| conflict.detail.clone())
            .unwrap_or_else(|| "the plan is conflicted".to_string());
        return Err(job_err(
            COMFY_DEPS_CONFLICT,
            format!(
                "{first}; no lock was captured and no version was chosen — proposed separate profiles: {}",
                if plan.proposed_profiles.is_empty() {
                    "none named".to_string()
                } else {
                    plan.proposed_profiles.join(", ")
                }
            ),
        ));
    }
    let Some(uv) = toolchain.uv.clone().filter(|path| path.is_file()) else {
        return Err(job_err(
            COMFY_DEPS_TOOL_MISSING,
            "no usable `uv` binary was resolved; Saiakera does not invent a native lock without its resolver",
        ));
    };
    if let Some(dir) = &request.active_env_dir
        && plan.active_env.compared
        && let Some((digest, _, _)) = directory_digest(dir)
        && digest != plan.active_env.digest_after
    {
        return Err(job_err(
            COMFY_DEPS_ACTIVE_ENV_CHANGED,
            format!(
                "the declared active environment `{}` moved since planning ({} -> {}); nothing was captured against a moving target",
                dir.display(),
                plan.active_env.digest_after,
                digest
            ),
        ));
    }
    let uv_version = run_bounded(
        &uv,
        &["--version".to_string()],
        None,
        64 * 1024,
        toolchain.timeout.min(Duration::from_secs(15)),
    )
    .ok()
    .and_then(|run| parse_tool_version(&run.stdout))
    .or_else(|| {
        plan.tool_observations
            .iter()
            .find(|obs| obs.tool == "uv" && obs.status == "observed")
            .map(|obs| obs.version.clone())
    })
    .unwrap_or_else(|| "unknown".to_string());

    let requirements = merged_python_requirements(request);
    let staging = StagingDir::new("lock")?;
    fs::write(
        staging.path().join("pyproject.toml"),
        staging_pyproject(request, &requirements),
    )
    .map_err(|e| {
        job_err(
            COMFY_DEPS_TOOL_FAILED,
            format!("could not write the staging project: {e}"),
        )
    })?;
    let run = run_bounded(
        &uv,
        &["lock".to_string(), "--no-progress".to_string()],
        Some(staging.path()),
        MAX_DEPS_TOOL_OUTPUT_BYTES,
        toolchain.timeout,
    )?;
    if !run.success {
        return Err(job_err(
            COMFY_DEPS_CONFLICT,
            format!(
                "uv could not resolve the declared Python requirements ({}): {}; no lock was captured and no version was chosen — split the requirements into separate profiles and re-plan",
                plan.sources
                    .iter()
                    .map(|source| source.profile_id.clone())
                    .collect::<Vec<_>>()
                    .join(", "),
                stderr_tail(&run.stderr, 4)
            ),
        ));
    }
    let lock_path = staging.path().join("uv.lock");
    let native_bytes = fs::read(&lock_path).map_err(|e| {
        job_err(
            COMFY_DEPS_TOOL_FAILED,
            format!("uv reported success but no native uv.lock was captured: {e}"),
        )
    })?;
    if native_bytes.len() > MAX_DEPS_NATIVE_LOCK_BYTES {
        return Err(job_err(
            COMFY_DEPS_TOOL_FAILED,
            format!(
                "the native uv.lock is {} bytes, over the {} byte capture bound; it was refused whole",
                native_bytes.len(),
                MAX_DEPS_NATIVE_LOCK_BYTES
            ),
        ));
    }
    let native_text = String::from_utf8_lossy(&native_bytes).into_owned();
    let (requires_python, packages) = parse_uv_lock(&native_text)?;
    let mut wheels: Vec<WheelIdentity> = Vec::new();
    let mut package_count = 0usize;
    for package in &packages {
        if package.is_root {
            continue;
        }
        package_count += 1;
        wheels.extend(package.wheels.iter().cloned());
    }
    wheels.sort_by(|a, b| {
        a.name
            .cmp(&b.name)
            .then_with(|| a.version.cmp(&b.version))
            .then_with(|| a.filename.cmp(&b.filename))
    });

    if let Some(dir) = &request.active_env_dir
        && let Some((digest, _, _)) = directory_digest(dir)
        && plan.active_env.compared
        && digest != plan.active_env.digest_after
    {
        return Err(job_err(
            COMFY_DEPS_ACTIVE_ENV_CHANGED,
            format!(
                "the declared active environment `{}` changed while uv resolved in staging; the captured lock was discarded",
                dir.display()
            ),
        ));
    }

    // Node packs: upstream spellings from the plan, with
    // declared pins attached; pin-only packs are declared,
    // never upgraded to observed.
    let mut pack_map: BTreeMap<String, LockNodePack> = BTreeMap::new();
    for mapping in &plan.sources {
        for pack in &mapping.node_packs {
            pack_map
                .entry(pack.pack.clone())
                .or_insert_with(|| LockNodePack {
                    pack: pack.pack.clone(),
                    state: pack.state.clone(),
                    hash: pack.hash.clone(),
                    version: None,
                    status: "observed".to_string(),
                });
        }
    }
    for source in &request.sources {
        for pin in &source.node_pins {
            let entry = pack_map
                .entry(pin.pack.clone())
                .or_insert_with(|| LockNodePack {
                    pack: pin.pack.clone(),
                    state: "declared".to_string(),
                    hash: "unknown".to_string(),
                    version: None,
                    status: "declared".to_string(),
                });
            entry.version = Some(pin.version.clone());
            if entry.status == "observed" {
                entry.status = "observed".to_string();
            }
        }
    }
    let node_packs: Vec<LockNodePack> = pack_map.into_values().collect();

    // Models: literal declarations hashed only from
    // files actually present under the declared root.
    let mut model_names: BTreeSet<String> = BTreeSet::new();
    for source in &request.sources {
        if let Some(requirements) = &source.requirements {
            for model in &requirements.models {
                if let Some(name) = &model.name {
                    model_names.insert(name.clone());
                }
            }
        }
    }
    let mut models: Vec<LockModel> = Vec::new();
    for name in &model_names {
        let in_catalog = catalog.map(|snapshot| snapshot.catalogs_model(name));
        let catalog_detail = match in_catalog {
            Some(true) => format!(
                "cataloged in revision {}",
                catalog.expect("present").revision()
            ),
            Some(false) => format!(
                "not in catalog revision {}",
                catalog.expect("present").revision()
            ),
            None => "no catalog compared".to_string(),
        };
        let file = request
            .model_dir
            .as_ref()
            .map(|dir| dir.join(name))
            .filter(|path| path.is_file());
        match file.and_then(|path| stream_blake3(&path)) {
            Some(digest) => models.push(LockModel {
                name: name.clone(),
                digest,
                digest_algorithm: "blake3".to_string(),
                status: "observed".to_string(),
                detail: format!("hashed from the declared model directory; {catalog_detail}"),
            }),
            None => models.push(LockModel {
                name: name.clone(),
                digest: "unknown".to_string(),
                digest_algorithm: "unknown".to_string(),
                status: if in_catalog == Some(true) {
                    "declared".to_string()
                } else {
                    "unknown".to_string()
                },
                detail: format!(
                    "no file was present to hash ({}); {catalog_detail}",
                    if request.model_dir.is_some() {
                        "absent under the declared model directory"
                    } else {
                        "no model directory declared"
                    }
                ),
            }),
        }
    }

    let mut environment = plan.environment.clone();
    if !requires_python.is_empty() {
        environment.python = requires_python.clone();
        environment.python_status = "observed".to_string();
    }

    let mut lock = ComfyRuntimeLock {
        schema: COMFY_RUNTIME_LOCK_SCHEMA.to_string(),
        plan_digest: plan.plan_digest.clone(),
        lock_digest: String::new(),
        native_lock: NativeLockRef {
            tool: "uv".to_string(),
            tool_version: uv_version,
            digest_blake3: blake3_hex(&native_bytes),
            requires_python,
            package_count,
        },
        wheels,
        node_packs,
        models,
        environment,
        license_status: "unknown".to_string(),
        sources: request
            .sources
            .iter()
            .map(|source| source.profile_id.clone())
            .collect(),
    };
    lock.lock_digest = lock_digest_of(&lock);
    Ok(lock)
}

/// Verifies an aggregate lock against the exact native
/// lock bytes it references: byte digest, re-parsed wheel
/// identities and the aggregate self-digest must all
/// match verbatim (the SAI-226 verify rule: re-observe,
/// never substitute).
///
/// # Errors
/// [`COMFY_DEPS_LOCK_MISMATCH`] on any divergence.
pub fn verify_runtime_lock(
    lock: &ComfyRuntimeLock,
    native_lock_bytes: &[u8],
) -> Result<(), JobError> {
    let mismatch = |detail: String| job_err(COMFY_DEPS_LOCK_MISMATCH, detail);
    if lock.schema != COMFY_RUNTIME_LOCK_SCHEMA {
        return Err(mismatch(format!(
            "lock schema `{}` is not {COMFY_RUNTIME_LOCK_SCHEMA}",
            lock.schema
        )));
    }
    if blake3_hex(native_lock_bytes) != lock.native_lock.digest_blake3 {
        return Err(mismatch(
            "the native lock bytes do not match the aggregate lock's digest; the referenced lock changed or was substituted"
                .to_string(),
        ));
    }
    let text = String::from_utf8_lossy(native_lock_bytes).into_owned();
    let (_requires, packages) = parse_uv_lock(&text)?;
    let mut wheels: Vec<WheelIdentity> = Vec::new();
    for package in &packages {
        if !package.is_root {
            wheels.extend(package.wheels.iter().cloned());
        }
    }
    wheels.sort_by(|a, b| {
        a.name
            .cmp(&b.name)
            .then_with(|| a.version.cmp(&b.version))
            .then_with(|| a.filename.cmp(&b.filename))
    });
    if wheels != lock.wheels {
        return Err(mismatch(
            "the wheels re-parsed from the native lock differ from the aggregate lock; no substitution was made"
                .to_string(),
        ));
    }
    if lock_digest_of(lock) != lock.lock_digest {
        return Err(mismatch(
            "the aggregate lock digest does not re-derive from its own fields; it was altered after capture"
                .to_string(),
        ));
    }
    Ok(())
}

/// SAI-226 adapter over a captured native `uv.lock`:
/// discovery re-reads the file and mints the instance
/// identity as the blake3 of its exact bytes; verification
/// re-observes under that identity and refuses any other.
/// This is observation of an already-captured artifact —
/// storage and activation stay out of SAI-230.
pub struct NativeLockAdapter {
    native_lock_path: PathBuf,
    uv_version: String,
}

impl NativeLockAdapter {
    /// Adapter over one captured native lock path.
    pub fn new(native_lock_path: PathBuf, uv_version: impl Into<String>) -> Self {
        Self {
            native_lock_path,
            uv_version: uv_version.into(),
        }
    }

    fn observe(&self) -> Option<ObservedInstance> {
        let bytes = fs::read(&self.native_lock_path).ok()?;
        if bytes.len() > MAX_DEPS_NATIVE_LOCK_BYTES {
            return None;
        }
        let text = String::from_utf8_lossy(&bytes).into_owned();
        let (_requires, packages) = parse_uv_lock(&text).ok()?;
        let wheel_count: usize = packages
            .iter()
            .filter(|package| !package.is_root)
            .map(|package| package.wheels.len())
            .sum();
        let mut capabilities = vec!["python.lock_captured".to_string()];
        if wheel_count > 0 {
            capabilities.push("python.wheels_captured".to_string());
        }
        Some(ObservedInstance {
            provider_id: "comfy-deps".to_string(),
            instance_id: blake3_hex(&bytes),
            version: self.uv_version.clone(),
            platform: crate::project::current_platform(),
            capabilities,
            size_bytes: bytes.len() as u64,
            origin: "captured".to_string(),
            ownership: "user".to_string(),
            license: "unknown".to_string(),
            revoked: false,
            expires_on: None,
        })
    }
}

impl ProviderAdapter for NativeLockAdapter {
    fn provider_id(&self) -> &str {
        "comfy-deps"
    }

    fn discover(
        &self,
        _desired: &crate::provider_lifecycle::DesiredProfile,
    ) -> Vec<ObservedInstance> {
        self.observe().into_iter().collect()
    }

    fn verify_instance(
        &self,
        _desired: &crate::provider_lifecycle::DesiredProfile,
        instance: &ObservedInstance,
    ) -> Result<ObservedInstance, LifecycleError> {
        self.observe()
            .filter(|fresh| fresh.instance_id == instance.instance_id)
            .ok_or_else(|| {
                LifecycleError::new(
                    LIFECYCLE_VERIFY_FAILED,
                    format!(
                        "the captured native lock at `{}` no longer re-observes under identity `{}`; no other lock was substituted",
                        self.native_lock_path.display(),
                        &instance.instance_id[..instance.instance_id.len().min(16)]
                    ),
                )
            })
    }
}

/// Parses a tool version line: the JSON envelope comfy-cli
/// prints for `--version` (`{"version":"1.33.0",…}`), or
/// the first dotted-numeric token (`uv 0.13.5 (…)`).
fn parse_tool_version(stdout: &[u8]) -> Option<String> {
    let text = String::from_utf8_lossy(stdout);
    if let Ok(value) = serde_json::from_str::<Value>(text.trim()) {
        if let Some(version) = value.get("version").and_then(Value::as_str) {
            return Some(version.trim().to_string());
        }
    }
    for token in text.split_whitespace() {
        let cleaned = token.trim_matches(|c: char| !(c.is_ascii_digit() || c == '.'));
        if cleaned.contains('.')
            && cleaned.chars().all(|c| c.is_ascii_digit() || c == '.')
            && cleaned.chars().next().is_some_and(|c| c.is_ascii_digit())
        {
            return Some(cleaned.trim_end_matches('.').to_string());
        }
    }
    None
}

/// `(major, minor)` of a dotted version, when parseable.
fn version_major_minor(version: &str) -> Option<(u64, u64)> {
    let mut parts = version.split('.');
    let major: u64 = parts.next()?.parse().ok()?;
    let minor: u64 = parts.next()?.parse().ok()?;
    Some((major, minor))
}

fn validate_python_requirement(text: &str) -> Result<(), JobError> {
    let trimmed = text.trim();
    let bad = |detail: &str| {
        job_err(
            COMFY_DEPS_INVALID_REQUEST,
            format!("Python requirement {text:?} is invalid: {detail}"),
        )
    };
    if trimmed.is_empty() {
        return Err(bad("it is empty"));
    }
    if trimmed.len() > 256 {
        return Err(bad("it exceeds 256 bytes"));
    }
    if trimmed.starts_with('-')
        || trimmed
            .chars()
            .any(|c| matches!(c, '"' | '\'' | '\n' | '\r' | '\\'))
    {
        return Err(bad(
            "it must be a plain requirement specifier without quotes, escapes or flags",
        ));
    }
    Ok(())
}

fn validate_request(request: &ComfyDepsRequest, toolchain: &DepsToolchain) -> Result<(), JobError> {
    let bad = |message: String| job_err(COMFY_DEPS_INVALID_REQUEST, message);
    if !toolchain.mode_supported() {
        return Err(bad(format!(
            "comfy-cli mode `{}` is not one of remote, local or cache",
            toolchain.mode
        )));
    }
    if request.sources.is_empty() || request.sources.len() > MAX_DEPS_SOURCES {
        return Err(bad(format!(
            "a dependency request needs 1..={MAX_DEPS_SOURCES} workflow sources; {} were declared",
            request.sources.len()
        )));
    }
    let mut profile_ids = BTreeSet::new();
    for source in &request.sources {
        if source.profile_id.trim().is_empty() || source.profile_id.len() > 128 {
            return Err(bad(format!(
                "source profile id {:?} must be 1..128 bytes",
                source.profile_id
            )));
        }
        if !profile_ids.insert(source.profile_id.clone()) {
            return Err(bad(format!(
                "profile id `{}` is declared twice; every source needs its own attribution",
                source.profile_id
            )));
        }
        if source.workflow_path.as_os_str().is_empty() {
            return Err(bad(format!(
                "source `{}` names no workflow file",
                source.profile_id
            )));
        }
        if source.node_pins.len() > MAX_DEPS_PINS_PER_SOURCE {
            return Err(bad(format!(
                "source `{}` declares {} node pins; the bound is {MAX_DEPS_PINS_PER_SOURCE}",
                source.profile_id,
                source.node_pins.len()
            )));
        }
        for pin in &source.node_pins {
            if pin.pack.trim().is_empty() || pin.version.trim().is_empty() {
                return Err(bad(format!(
                    "source `{}` declares an empty node pin; both pack and version are required",
                    source.profile_id
                )));
            }
        }
        for requirement in &source.python_requirements {
            validate_python_requirement(requirement)?;
        }
    }
    for requirement in &request.python_requirements {
        validate_python_requirement(requirement)?;
    }
    if request.python_requirements.len()
        + request
            .sources
            .iter()
            .map(|s| s.python_requirements.len())
            .sum::<usize>()
        > MAX_DEPS_PYTHON_REQUIREMENTS
    {
        return Err(bad(format!(
            "merged Python requirements exceed the {MAX_DEPS_PYTHON_REQUIREMENTS} bound"
        )));
    }
    if let Some(torch) = &request.torch_version {
        validate_python_requirement(&format!("torch=={torch}"))?;
    }
    if let Some(python) = &request.python_version
        && !python.trim().is_empty()
    {
        let text = python.trim();
        let dotted_numeric = text
            .split('.')
            .all(|part| !part.is_empty() && part.chars().all(|c| c.is_ascii_digit()));
        if !dotted_numeric && !text.starts_with(['<', '>', '=', '~', '!']) {
            return Err(bad(format!(
                "declared Python version `{python}` is neither a dotted version (3.12) nor a specifier (>=3.12)"
            )));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    // The observed real `uv lock` shape (uv 0.13.5, one
    // tiny dependency), trimmed to the locked artifacts.
    const SAMPLE_UV_LOCK: &str = r#"version = 1
revision = 5
requires-python = ">=3.12"

[[package]]
name = "packaging"
version = "24.2"
source = { registry = "https://pypi.org/simple" }
sdist = { url = "https://files.pythonhosted.org/packages/aa/packaging-24.2.tar.gz", hash = "sha256:c228a6dc5e932d346bc5739379109d49e8853dd8223571c7c5b55260edc0b97f", size = 163950, upload-time = "2024-11-08T09:47:47.202Z" }
wheels = [
    { url = "https://files.pythonhosted.org/packages/bb/packaging-24.2-py3-none-any.whl", hash = "sha256:09abb1bccd265c01f4a3aa3f7a7db064b36514d2cba19a2f694fe6150451a759", size = 65451, upload-time = "2024-11-08T09:47:44.722Z" },
]

[[package]]
name = "saiakera-comfy-runtime"
version = "0.0.0"
source = { virtual = "." }
dependencies = [
    { name = "packaging" },
]
"#;

    #[test]
    fn uv_lock_parser_extracts_wheels_and_root() {
        let (requires, packages) = parse_uv_lock(SAMPLE_UV_LOCK).expect("parse");
        assert_eq!(requires, ">=3.12");
        assert_eq!(packages.len(), 2);
        let packaging = packages
            .iter()
            .find(|p| p.name == "packaging")
            .expect("pkg");
        assert!(!packaging.is_root);
        assert_eq!(packaging.wheels.len(), 2);
        assert_eq!(packaging.wheels[0].filename, "packaging-24.2.tar.gz");
        assert_eq!(
            packaging.wheels[1].sha256,
            "sha256:09abb1bccd265c01f4a3aa3f7a7db064b36514d2cba19a2f694fe6150451a759"
        );
        assert_eq!(packaging.wheels[1].size_bytes, Some(65451));
        assert_eq!(packaging.wheels[1].license, "unknown");
        let root = packages.iter().find(|p| p.is_root).expect("root");
        assert_eq!(root.name, "saiakera-comfy-runtime");
        assert!(root.wheels.is_empty());
    }

    #[test]
    fn requires_python_expr_maps_declarations() {
        assert_eq!(requires_python_expr(None), ">=3.9");
        assert_eq!(requires_python_expr(Some("  ")), ">=3.9");
        assert_eq!(requires_python_expr(Some(">=3.12")), ">=3.12");
        assert_eq!(requires_python_expr(Some("3.12")), ">=3.12,<3.13");
        assert_eq!(requires_python_expr(Some("3.12.1")), ">=3.12,<3.13");
        assert_eq!(requires_python_expr(Some("3")), ">=3,<4");
    }

    #[test]
    fn tool_version_parses_envelope_and_plain() {
        let envelope = br#"{"schema":"envelope/1","type":"envelope","ok":true,"command":"version","version":"1.33.0","where":null,"data":{"version":"1.33.0"},"error":null}"#;
        assert_eq!(parse_tool_version(envelope).as_deref(), Some("1.33.0"));
        assert_eq!(
            parse_tool_version(b"uv 0.13.5 (x86_64-unknown-linux-gnu)\n").as_deref(),
            Some("0.13.5")
        );
        assert_eq!(version_major_minor("1.33.0"), Some((1, 33)));
        assert_eq!(version_major_minor("0.5.2"), Some((0, 5)));
    }

    #[test]
    fn upstream_deps_parser_reads_observed_shape() {
        let document: Value = serde_json::json!({
            "custom_nodes": {
                "https://github.com/ltdrdata/ComfyUI-Impact-Pack": {
                    "state": "not-installed",
                    "hash": "-"
                }
            },
            "unknown_nodes": ["TotallyMadeUpNodeXYZ"]
        });
        let (packs, unknown) = parse_upstream_deps(&document);
        assert_eq!(packs.len(), 1);
        assert_eq!(packs[0].state, "not-installed");
        assert_eq!(packs[0].hash, "-");
        assert_eq!(unknown, vec!["TotallyMadeUpNodeXYZ".to_string()]);
    }

    #[test]
    fn directory_digest_detects_mutation() {
        let dir =
            std::env::temp_dir().join(format!("saiakera-deps-digest-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("sub")).expect("mkdir");
        fs::write(dir.join("a.txt"), b"one").expect("write");
        fs::write(dir.join("sub/b.txt"), b"two").expect("write");
        let (first, files, truncated) = directory_digest(&dir).expect("digest");
        assert_eq!(files, 2);
        assert!(!truncated);
        let (again, _, _) = directory_digest(&dir).expect("digest again");
        assert_eq!(first, again);
        fs::write(dir.join("a.txt"), b"changed").expect("mutate");
        let (changed, _, _) = directory_digest(&dir).expect("digest changed");
        assert_ne!(first, changed);
        let _ = fs::remove_dir_all(&dir);
    }
}
