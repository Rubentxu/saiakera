//! Portable project scaffolding: `init` and `demo` (SAI-053).
//!
//! Neither command existed before: the examples lived only in a
//! source checkout (`examples/*.json`), so a copied binary alone
//! could not create a usable project or run the reference shots.
//!
//! # Embedding design (declared)
//!
//! The minimal example inputs travel inside the binary with
//! `include_str!` at build time — `examples/puerto.json` (the
//! Puerto brief), `examples/near.json` (its 500 cm patch example)
//! and `examples/two-views.json` (the two-view continuity film).
//! The cost is the size of those three small JSON documents
//! (under 1 KiB together) compiled into the artifact; the gain is
//! that `init` and `demo` need no source checkout, no install
//! layout and no network. The embedded copies are parsed and
//! validated before anything is written, so a broken embedded
//! example fails as data, never as a half-created project.
//!
//! # What `init --template puerto [DIR]` writes
//!
//! A brand-new directory (default `./puerto`):
//!
//! - `puerto.json` — the embedded brief, byte for byte;
//! - `near.json` — the embedded patch example, so the documented
//!   `check puerto.json near.json` works as-is (exit 2: 500 cm
//!   still fails F72, by design);
//! - `README.md` — a quickstart naming the exact `inspect` /
//!   `plan` / `check` / `diagnose` / `lab` commands for the files
//!   just written;
//! - `.saiakera-complete` — the [`crate::publish::DirClaim`]
//!   marker, written last.
//!
//! # What `demo [DIR]` writes
//!
//! A brand-new output directory (default `./saiakera-demo`) and
//! nothing outside it:
//!
//! - the three embedded inputs (`puerto.json`, `near.json`,
//!   `two-views.json`);
//! - measured JSON reports: `puerto-inspect.json` (the `inspect`
//!   output), `puerto-plan.json` (the `plan` output) and
//!   `two-views-film.json` (the `film` report);
//! - `guide.mp4` plus `guide.manifest.json` **only when `ffmpeg`
//!   is found on PATH** (the base Puerto shot, as written, with
//!   no patch claimed). When `ffmpeg` is absent the video step
//!   is declared `not_run` with reason
//!   `ffmpeg_not_found_on_path` in the structured report and in
//!   the written `README.md`; no video file is faked;
//! - `demo-report.json` (the same report printed to stdout),
//!   `README.md` and the completion marker, last.
//!
//! # Atomicity, budget and honesty
//!
//! Both destinations are claimed with [`crate::publish::DirClaim`]:
//! an existing destination — directory or file — is rejected with
//! `destination_exists` without being touched, files inside are
//! published with [`crate::publish::publish_bytes`] (temp + hard
//! link, never partial), and any handled error before the marker
//! rolls the whole directory back. The residual kill-9 window of
//! `DirClaim` (documented in [`crate::publish`]) applies here too.
//!
//! Every measurement charges the shared
//! [`OperationContext`] (SAI-048): the inspect sweep, the plan
//! sweep, the film sweep and the guide encode all consume the one
//! context this operation received, and the token is consulted
//! before claiming, between steps and before committing. A
//! cancelled or over-budget operation therefore publishes no
//! directory and certifies no verdict; a step is only reported
//! `measured`/`encoded` after its computation returned `Ok`.
//! The two-view film declares no rules, so its step reports
//! `verdict_passed: null` — continuity geometry is measured and
//! reported, but no verdict is invented for undeclared rules.

use crate::discovery::{BUILD_REVISION, VERSION};
use crate::film::{self, Film};
use crate::guide;
use crate::headless_encode::{
    FFMPEG_PROGRAM, FFPROBE_PROGRAM, GUIDE_ENCODER, PROVIDER_REPLACED, PROVIDER_UNUSABLE,
    ResolvedProvider, VERIFIER_UNAVAILABLE, probe_encoder_facts_at, probe_provider_facts_at,
};
use crate::operation::{OperationContext, OperationError};
use crate::planner::{Brief, Patch};
use crate::publish::{DIR_COMPLETE_MARKER, DirClaim};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::error::Error;
use std::ffi::OsStr;
use std::fmt;
use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};

/// The only template `init` offers in this increment.
pub const PUERTO_TEMPLATE: &str = "puerto";
/// Default `init` destination when `[DIR]` is omitted.
pub const DEFAULT_INIT_DIR: &str = PUERTO_TEMPLATE;
/// Default `demo` output directory when `[DIR]` is omitted.
pub const DEFAULT_DEMO_DIR: &str = "saiakera-demo";

const PUERTO_JSON: &str = include_str!("../examples/puerto.json");
const PUERTO_NEAR_JSON: &str = include_str!("../examples/near.json");
const TWO_VIEWS_JSON: &str = include_str!("../examples/two-views.json");

/// Stable code: the destination already exists and was not touched.
pub const DESTINATION_EXISTS: &str = "destination_exists";
/// Stable code: the requested `init` template is not offered.
pub const UNKNOWN_TEMPLATE: &str = "unknown_template";
/// Stable code: the destination argument itself is unusable.
pub const INVALID_ARGUMENT: &str = "invalid_argument";
/// Stable code: an embedded template does not meet its contract.
pub const INVALID_TEMPLATE: &str = "invalid_template";
/// Stable code: writing inside the claimed directory failed.
pub const IO_ERROR: &str = "io_error";
/// Reason declared when the demo video step cannot run.
pub const FFMPEG_NOT_FOUND: &str = "ffmpeg_not_found_on_path";

/// Data-only provider requirements file inside a project
/// directory (SAI-214): requested profiles per target, never
/// commands, paths or credentials.
pub const TOOLS_REQUIREMENTS_FILE: &str = "saiakera.tools.json";
/// Per-target provider lock file inside a project directory
/// (SAI-214): path-free component identities and digests.
pub const TOOLS_LOCK_FILE: &str = "saiakera.tools.lock.json";
/// Schema of [`TOOLS_REQUIREMENTS_FILE`].
pub const TOOLS_REQUIREMENTS_SCHEMA: &str = "saiakera.tools-requirements.v1";
/// Schema of [`TOOLS_LOCK_FILE`].
pub const TOOLS_LOCK_SCHEMA: &str = "saiakera.tools-lock.v1";
/// Schema of the `tools plan` report.
pub const TOOLS_PLAN_SCHEMA: &str = "saiakera.tools-plan.v1";
/// Schema of the `tools sync` report.
pub const TOOLS_SYNC_SCHEMA: &str = "saiakera.tools-sync.v1";
/// Schema of the `tools adopt` report.
pub const TOOLS_ADOPT_SCHEMA: &str = "saiakera.tools-adopt.v1";
/// The only media target with a provider profile in this
/// increment (the MP4 guide).
pub const GUIDE_TARGET: &str = "guide.mp4";
/// Stable code: the data-only requirements file was rejected
/// (untrusted directive, embedded credential or invalid data).
pub const TOOLS_REQUIREMENT_REJECTED: &str = "tools_requirement_rejected";
/// Stable code: the requested profile/platform cannot be the
/// guide's fixed effective profile on this host.
pub const TOOLS_INCOMPATIBLE_TARGET: &str = "incompatible_target";
/// Stable code: no lock exists for the target yet.
pub const TOOLS_LOCK_MISSING: &str = "tools_lock_missing";
/// Stable code: the lock file exists but does not validate.
pub const TOOLS_LOCK_INVALID: &str = "tools_lock_invalid";
/// Stable code: an explicit adoption was rejected by the
/// bounded provider probe (stable probe reason inside).
pub const TOOLS_ADOPT_REJECTED: &str = "tools_adopt_rejected";
/// Stable code: the locked pair is not the pair on PATH.
pub const LOCKED_PROVIDER_MISMATCH: &str = "locked_provider_mismatch";
/// Stable code: no locked binary is present on PATH.
pub const LOCKED_PROVIDER_MISSING: &str = "locked_provider_missing";
/// Stable code: a same-version binary changed digest.
pub const LOCKED_PROVIDER_CHANGED: &str = "locked_provider_changed";
/// Stable code: the lock names another platform.
pub const LOCKED_PLATFORM_MISMATCH: &str = "locked_platform_mismatch";
/// Stable reason: the requirements file carries an execution
/// directive or a local path/URL (never executed).
pub const UNTRUSTED_EXECUTION_DIRECTIVE: &str = "untrusted_execution_directive";
/// Stable reason: the requirements file carries a credential.
pub const CREDENTIAL_IN_PROJECT_FILE: &str = "credential_in_project_file";
/// Stable reason: two or more distinct compatible pairs and
/// no lock selects one (plan chooses none).
pub const AMBIGUOUS_PAIR: &str = "ambiguous_pair";
/// Provenance reason for an observed-only provider: without
/// a trusted artifact digest it cannot be restored offline.
pub const OBSERVED_ONLY_NO_TRUSTED_ARTIFACT: &str = "observed_only_no_trusted_artifact";
/// Byte cap of a requirements or lock file read from disk.
pub const TOOLS_FILE_MAX_BYTES: u64 = 1024 * 1024;

/// Error of `init`/`demo`, serialized like every sibling module
/// error: `{"error": {"code", "message", "path"}}`, exit 1.
#[derive(Debug, Clone)]
pub struct ProjectError {
    /// Stable code, readable without interpreting human text.
    pub code: &'static str,
    /// Explanation for the person reading the error.
    pub message: String,
    /// Path of the failing datum (destination), when there is one.
    pub path: Option<String>,
}

impl ProjectError {
    fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            path: None,
        }
    }
    fn at(code: &'static str, message: impl Into<String>, path: &Path) -> Self {
        Self {
            code,
            message: message.into(),
            path: Some(path.display().to_string()),
        }
    }
}

impl fmt::Display for ProjectError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.path {
            Some(p) => write!(f, "{}: {} ({})", self.code, self.message, p),
            None => write!(f, "{}: {}", self.code, self.message),
        }
    }
}
impl Error for ProjectError {}
impl Serialize for ProjectError {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        #[derive(Serialize)]
        struct Body<'a> {
            error: Detail<'a>,
        }
        #[derive(Serialize)]
        struct Detail<'a> {
            code: &'a str,
            message: &'a str,
            path: Option<&'a str>,
        }
        Body {
            error: Detail {
                code: self.code,
                message: &self.message,
                path: self.path.as_deref(),
            },
        }
        .serialize(serializer)
    }
}

impl From<OperationError> for ProjectError {
    fn from(e: OperationError) -> Self {
        Self {
            code: e.code,
            message: e.message,
            path: None,
        }
    }
}

impl From<guide::GuideError> for ProjectError {
    fn from(e: guide::GuideError) -> Self {
        Self {
            code: e.code,
            message: e.message,
            path: None,
        }
    }
}

impl From<film::FilmError> for ProjectError {
    fn from(e: film::FilmError) -> Self {
        Self {
            code: e.code,
            message: e.message,
            path: None,
        }
    }
}

fn io_project_error(e: io::Error, path: Option<&Path>) -> ProjectError {
    let code = if e.kind() == io::ErrorKind::AlreadyExists {
        DESTINATION_EXISTS
    } else {
        IO_ERROR
    };
    match path {
        Some(p) => ProjectError::at(code, e.to_string(), p),
        None => ProjectError::new(code, e.to_string()),
    }
}

/// The effective guide encode profile (SAI-214): the exact
/// arguments the guide encoder launches (`libx264`, preset
/// `fast`, crf 17, `yuv420p`, MP4). A project requirement may
/// request this profile or nothing; any other value is an
/// incompatible target, never a silent substitution.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GuideProviderProfile {
    /// Exact encoder name (`libx264`).
    pub encoder: String,
    /// Encoder preset (`fast`).
    pub preset: String,
    /// Constant rate factor (17).
    pub crf: u32,
    /// Pixel format (`yuv420p`).
    pub pixel_format: String,
    /// Container (`mp4`).
    pub container: String,
}

/// The guide profile with its fixed effective values.
pub fn guide_provider_profile() -> GuideProviderProfile {
    GuideProviderProfile {
        encoder: GUIDE_ENCODER.to_string(),
        preset: "fast".to_string(),
        crf: 17,
        pixel_format: "yuv420p".to_string(),
        container: "mp4".to_string(),
    }
}

/// One target entry of the data-only requirements file:
/// every field optional, unknown fields denied. There is no
/// path, command or credential field to abuse.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct RequirementProfile {
    encoder: Option<String>,
    preset: Option<String>,
    crf: Option<u32>,
    pixel_format: Option<String>,
    container: Option<String>,
    platform: Option<String>,
}

/// The data-only requirements document (`saiakera.tools.json`).
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ToolsRequirementsFile {
    schema: String,
    #[serde(default)]
    targets: BTreeMap<String, RequirementProfile>,
}

/// Effective requirements for one target after loading: the
/// requested profile, an optional platform constraint, and a
/// rejection record when the file must not be acted on.
#[derive(Clone, Debug)]
pub struct EffectiveRequirements {
    /// Whether a requirements file was present at all.
    pub present: bool,
    /// Requested profile (the guide default when unwritten).
    pub profile: GuideProviderProfile,
    /// Requested platform constraint, when declared.
    pub platform: Option<String>,
    /// `(stable reason, detail)` when rejected; plan reports
    /// it and adopts/syncs refuse without executing anything
    /// the file names.
    pub rejection: Option<(&'static str, String)>,
    /// Requested-profile incompatibility with the guide's
    /// fixed effective values, when any.
    pub incompatible: Option<String>,
}

fn valid_tools_hash(value: &str) -> bool {
    value.len() == 64
        && value
            .chars()
            .all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c))
}

fn read_tools_file(project_dir: &Path, name: &str) -> Result<Option<Vec<u8>>, ProjectError> {
    let path = project_dir.join(name);
    if !path.exists() {
        return Ok(None);
    }
    let file = fs::File::open(&path).map_err(|e| io_project_error(e, Some(&path)))?;
    let mut raw = Vec::new();
    file.take(TOOLS_FILE_MAX_BYTES + 1)
        .read_to_end(&mut raw)
        .map_err(|e| io_project_error(e, Some(&path)))?;
    if raw.len() as u64 > TOOLS_FILE_MAX_BYTES {
        return Err(ProjectError::at(
            TOOLS_REQUIREMENT_REJECTED,
            format!("{name} exceeds the {TOOLS_FILE_MAX_BYTES} byte tools-file bound"),
            &path,
        ));
    }
    Ok(Some(raw))
}

fn scan_tools_directives(value: &Value, at: &str) -> Option<(&'static str, String)> {
    const CREDENTIAL_KEYS: &[&str] = &[
        "token",
        "password",
        "passwd",
        "secret",
        "credential",
        "credentials",
        "api_key",
        "apikey",
        "auth",
        "authorization",
        "private_key",
        "access_key",
    ];
    const EXECUTION_KEYS: &[&str] = &[
        "command",
        "commands",
        "script",
        "scripts",
        "shell",
        "exec",
        "execute",
        "hook",
        "hooks",
        "install",
        "download",
        "url",
        "uri",
        "fetch",
        "runner",
        "run",
        "program",
        "executable",
        "path",
        "binary",
        "binaries",
        "env",
        "environment",
        "preinstall",
        "postinstall",
    ];
    match value {
        Value::Object(map) => {
            for (key, child) in map {
                let lowered = key.to_ascii_lowercase();
                if CREDENTIAL_KEYS.contains(&lowered.as_str()) {
                    return Some((
                        CREDENTIAL_IN_PROJECT_FILE,
                        format!("credential field `{key}` at {at}; credentials stay local"),
                    ));
                }
                if EXECUTION_KEYS.contains(&lowered.as_str()) {
                    return Some((
                        UNTRUSTED_EXECUTION_DIRECTIVE,
                        format!("execution directive `{key}` at {at}; project files are data-only"),
                    ));
                }
                if let Some(found) = scan_tools_directives(child, &format!("{at}.{key}")) {
                    return Some(found);
                }
            }
            None
        }
        Value::Array(items) => items
            .iter()
            .enumerate()
            .find_map(|(index, child)| scan_tools_directives(child, &format!("{at}[{index}]"))),
        Value::String(text) => {
            if text.starts_with('/') || text.contains("://") {
                Some((
                    UNTRUSTED_EXECUTION_DIRECTIVE,
                    format!("local path or URL value at {at}; paths stay local"),
                ))
            } else {
                None
            }
        }
        _ => None,
    }
}

/// Loads the effective requirements for `target` from the
/// project's data-only file. Never executes anything the
/// file names: directives and credentials are rejected as
/// data, unknown fields are invalid, and an incompatible
/// requested profile is reported, not honored silently.
pub fn load_tools_requirements(
    project_dir: &Path,
    target: &str,
) -> Result<EffectiveRequirements, ProjectError> {
    let mut effective = EffectiveRequirements {
        present: false,
        profile: guide_provider_profile(),
        platform: None,
        rejection: None,
        incompatible: None,
    };
    let Some(raw) = read_tools_file(project_dir, TOOLS_REQUIREMENTS_FILE)? else {
        return Ok(effective);
    };
    effective.present = true;
    let value: Value = match serde_json::from_slice(&raw) {
        Ok(value) => value,
        Err(e) => {
            effective.rejection = Some((
                TOOLS_REQUIREMENT_REJECTED,
                format!("{TOOLS_REQUIREMENTS_FILE} is not valid JSON: {e}"),
            ));
            return Ok(effective);
        }
    };
    if let Some((reason, detail)) = scan_tools_directives(&value, "$") {
        effective.rejection = Some((reason, detail));
        return Ok(effective);
    }
    let file: ToolsRequirementsFile = match serde_json::from_value(value) {
        Ok(file) => file,
        Err(e) => {
            effective.rejection = Some((
                TOOLS_REQUIREMENT_REJECTED,
                format!("{TOOLS_REQUIREMENTS_FILE} does not match the data-only schema: {e}"),
            ));
            return Ok(effective);
        }
    };
    if file.schema != TOOLS_REQUIREMENTS_SCHEMA {
        effective.rejection = Some((
            TOOLS_REQUIREMENT_REJECTED,
            format!(
                "schema is `{}`; expected `{TOOLS_REQUIREMENTS_SCHEMA}`",
                file.schema
            ),
        ));
        return Ok(effective);
    }
    if let Some(requested) = file.targets.get(target) {
        let base = guide_provider_profile();
        let mut mismatches: Vec<String> = Vec::new();
        let check = |label: &str, got: &Option<String>, want: &str, out: &mut Vec<String>| {
            if let Some(value) = got
                && value != want
            {
                out.push(format!(
                    "{label} `{value}` is not the guide profile `{want}`"
                ));
            }
        };
        check(
            "encoder",
            &requested.encoder,
            &base.encoder,
            &mut mismatches,
        );
        check("preset", &requested.preset, &base.preset, &mut mismatches);
        check(
            "pixel_format",
            &requested.pixel_format,
            &base.pixel_format,
            &mut mismatches,
        );
        check(
            "container",
            &requested.container,
            &base.container,
            &mut mismatches,
        );
        if let Some(crf) = requested.crf
            && crf != base.crf
        {
            mismatches.push(format!(
                "crf `{crf}` is not the guide profile `{}`",
                base.crf
            ));
        }
        if !mismatches.is_empty() {
            effective.incompatible = Some(mismatches.join("; "));
        }
        effective.platform = requested.platform.clone();
    }
    Ok(effective)
}

/// The platform identity a lock records and sync compares:
/// `{arch}-{vendor}-{os}-{env}` for the running target
/// (for example `x86_64-unknown-linux-gnu`). Pure `cfg`
/// composition; the same build on the same platform always
/// names the same string.
pub fn current_platform() -> String {
    let arch = std::env::consts::ARCH;
    let os = std::env::consts::OS;
    let env = if cfg!(target_env = "musl") {
        "musl"
    } else if cfg!(target_env = "msvc") {
        "msvc"
    } else {
        "gnu"
    };
    match os {
        "linux" => format!("{arch}-unknown-linux-{env}"),
        "macos" => format!("{arch}-apple-darwin"),
        "windows" => format!("{arch}-pc-windows-{env}"),
        _ => format!("{arch}-unknown-{os}"),
    }
}

/// Observed ownership and origin of a provider executable
/// (SAI-214): `("system", "system")` for root-owned or
/// `/usr`, `/bin`, `/sbin`, `/opt` installs on any platform,
/// otherwise `("user", "user-local")`. Classification only —
/// adoption never modifies the external binary.
pub(crate) fn classify_ownership(path: &Path) -> (&'static str, &'static str) {
    let system_prefix = path.is_absolute()
        && ["/usr", "/bin", "/sbin", "/opt"]
            .iter()
            .any(|prefix| path.starts_with(prefix));
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let root_owned = fs::metadata(path).is_ok_and(|m| m.uid() == 0);
        if system_prefix || root_owned {
            return ("system", "system");
        }
    }
    #[cfg(not(unix))]
    {
        if system_prefix {
            return ("system", "system");
        }
    }
    ("user", "user-local")
}

/// License text honestly derivable from the verified
/// `-version` line: the line itself when it names a license
/// family, otherwise `unknown` — the first line of an ffmpeg
/// banner does not carry the full license text, and none is
/// invented.
fn license_of(version_line: &str) -> String {
    let upper = version_line.to_ascii_uppercase();
    if upper.contains("LGPL") {
        "LGPL (as printed in the version line)".to_string()
    } else if upper.contains("GPL") {
        "GPL (as printed in the version line)".to_string()
    } else if upper.contains("APACHE") {
        "Apache (as printed in the version line)".to_string()
    } else if upper.contains("BSD") {
        "BSD (as printed in the version line)".to_string()
    } else if upper.contains("MIT") {
        "MIT (as printed in the version line)".to_string()
    } else {
        "unknown".to_string()
    }
}

/// Streams a file through Blake3 and returns
/// `(bytes_hashed, lowercase hex)`. Hashing never executes
/// the file; callers pair it with the SAI-211 identity check
/// (`ResolvedProvider::check_unchanged`) around the probe.
pub fn file_identity_digest(path: &Path) -> Result<(u64, String), ProjectError> {
    let mut file = fs::File::open(path).map_err(|e| io_project_error(e, Some(path)))?;
    let mut hasher = blake3::Hasher::new();
    let mut buffer = [0u8; 64 * 1024];
    let mut total: u64 = 0;
    loop {
        let read = file
            .read(&mut buffer)
            .map_err(|e| io_project_error(e, Some(path)))?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
        total += read as u64;
    }
    Ok((total, hasher.finalize().to_hex().to_string()))
}

/// One path-free locked component identity (SAI-214): the
/// portable half of a `ResolvedProvider` — program, verified
/// version line, size and Blake3 digest. No host path, no
/// device/inode (host-local), no credential ever enters it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LockedComponent {
    /// Trusted program name (`ffmpeg` or `ffprobe`).
    pub program: String,
    /// Verified `-version` line of that program.
    pub version_line: String,
    /// File size in bytes when hashed.
    pub size_bytes: u64,
    /// Blake3 of the file bytes (64 lowercase hex).
    pub blake3_hex: String,
    /// Exact encoder this component provides, when it is
    /// the ffmpeg encoder component.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub encoder: Option<String>,
}

fn locked_component_json(component: &LockedComponent) -> Value {
    json!({
        "program": component.program,
        "version_line": component.version_line,
        "size_bytes": component.size_bytes,
        "blake3_hex": component.blake3_hex,
        "encoder": component.encoder,
    })
}

/// Blake3 of the canonical profile JSON: the effective
/// profile fingerprint jobs bind beside the pair digest.
pub fn guide_profile_digest(profile: &GuideProviderProfile) -> String {
    let canonical = json!({
        "encoder": profile.encoder,
        "preset": profile.preset,
        "crf": profile.crf,
        "pixel_format": profile.pixel_format,
        "container": profile.container,
    });
    blake3::hash(canonical.to_string().as_bytes())
        .to_hex()
        .to_string()
}

/// Blake3 of a provider pair: the effective profile plus
/// the ffmpeg component and the verifier component (or its
/// `absent:`/`rejected:` status). Two PATH entries with the
/// same pair digest are the same pair content; a different
/// verifier binary is a different pair.
pub fn provider_pair_digest(
    profile: &GuideProviderProfile,
    ffmpeg: &LockedComponent,
    verifier: Option<&LockedComponent>,
    verifier_status: &str,
) -> String {
    let verifier = match verifier {
        Some(component) => locked_component_json(component),
        None => json!({"status": verifier_status}),
    };
    let canonical = json!({
        "profile": {
            "encoder": profile.encoder,
            "preset": profile.preset,
            "crf": profile.crf,
            "pixel_format": profile.pixel_format,
            "container": profile.container,
        },
        "ffmpeg": locked_component_json(ffmpeg),
        "ffprobe": verifier,
    });
    blake3::hash(canonical.to_string().as_bytes())
        .to_hex()
        .to_string()
}

/// One provider pair candidate found on PATH (SAI-214):
/// an `ffmpeg` executable (with its sibling `ffprobe` when
/// present) probed once through the bounded SAI-211 probe.
/// The local executable path stays in memory only
/// (`ffmpeg_path` is skipped in serialization): portable
/// reports name the pair by digest, size, version, ownership
/// and origin, never by host path.
#[derive(Clone, Debug, Serialize)]
pub struct ProviderCandidate {
    /// Candidate index in PATH scan order.
    pub index: usize,
    /// Index of the PATH entry this candidate came from.
    pub path_entry_index: usize,
    /// Local executable path, never serialized.
    #[serde(skip)]
    pub ffmpeg_path: PathBuf,
    /// Trusted program name (`ffmpeg`).
    pub program: String,
    /// Whether the ffmpeg probe passed with the exact
    /// guide encoder listed under one identity.
    pub compatible: bool,
    /// Stable rejection reason; `None` only on a pass.
    pub reason: Option<&'static str>,
    /// Explanation, also on a pass.
    pub detail: String,
    /// Observed binary ownership (`system` or `user`).
    pub ownership: String,
    /// Observed origin (`system` or `user-local`).
    pub origin: String,
    /// Honestly derivable license text (see `license_of`).
    pub license: String,
    /// File size when hashed, when readable.
    pub size_bytes: Option<u64>,
    /// Blake3 of the file bytes, when readable.
    pub blake3_hex: Option<String>,
    /// Verified version line, when the probe produced one.
    pub version_line: Option<String>,
    /// Whether the exact guide encoder was listed.
    pub listed: bool,
    /// Whether an executable ffprobe sibling was present.
    pub verifier_present: bool,
    /// Whether the ffprobe sibling verified.
    pub verifier_compatible: bool,
    /// Verifier status: `None` when verified, otherwise
    /// `absent:<reason>` or `rejected:<reason>`.
    pub verifier_reason: Option<String>,
    /// Verified ffprobe version line, when it passed.
    pub verifier_version_line: Option<String>,
    /// Sibling ffprobe size, when hashed.
    pub verifier_size_bytes: Option<u64>,
    /// Sibling ffprobe Blake3, when hashed.
    pub verifier_blake3_hex: Option<String>,
    /// Pair digest over profile + components; only on a
    /// compatible candidate.
    pub pair_digest: Option<String>,
    /// What this candidate means for the requested target,
    /// filled by `tools plan`; empty outside a plan.
    pub impact: String,
}

pub(crate) fn sibling_program(dir: &Path, program: &str) -> Option<PathBuf> {
    let candidate = dir.join(program);
    if is_executable_file(&candidate) {
        return Some(candidate);
    }
    let exe = dir.join(format!("{program}.exe"));
    is_executable_file(&exe).then_some(exe)
}

fn probe_candidate(index: usize, path_entry_index: usize, candidate: PathBuf) -> ProviderCandidate {
    let facts = probe_encoder_facts_at(GUIDE_ENCODER, &candidate);
    let profile = guide_provider_profile();
    let classify_path = facts
        .resolved_path
        .clone()
        .or_else(|| candidate.canonicalize().ok())
        .unwrap_or_else(|| candidate.clone());
    let (ownership, origin) = classify_ownership(&classify_path);
    let digest_path = facts
        .resolved
        .as_ref()
        .map(|provider| provider.path().to_path_buf())
        .unwrap_or_else(|| classify_path.clone());
    let (size_bytes, blake3_hex) = match file_identity_digest(&digest_path) {
        Ok((size, digest)) => (Some(size), Some(digest)),
        Err(_) => (None, None),
    };

    // The verifier sibling (same directory as the candidate
    // as written on PATH) is probed independently (SAI-211):
    // a missing or rejected ffprobe never rejects the
    // encoding pair, it is part of the pair identity.
    let sibling_dir = candidate.parent().map(Path::to_path_buf);
    let sibling = sibling_dir.and_then(|dir| sibling_program(&dir, FFPROBE_PROGRAM));
    let (
        verifier_present,
        verifier_compatible,
        verifier_reason,
        verifier_version_line,
        verifier_size_bytes,
        verifier_blake3_hex,
        verifier_component,
    ) = match sibling {
        None => (
            false,
            false,
            Some(format!("absent:{VERIFIER_UNAVAILABLE}")),
            None,
            None,
            None,
            None,
        ),
        Some(path) => {
            let vfacts = probe_provider_facts_at(FFPROBE_PROGRAM, &path);
            match &vfacts.resolved {
                Some(provider) => {
                    let (vsize, vdigest) = match file_identity_digest(provider.path()) {
                        Ok(pair) => (Some(pair.0), Some(pair.1)),
                        Err(_) => (None, None),
                    };
                    let component = match (&vsize, &vdigest) {
                        (Some(size), Some(digest)) => Some(LockedComponent {
                            program: FFPROBE_PROGRAM.to_string(),
                            version_line: provider.version_line().to_string(),
                            size_bytes: *size,
                            blake3_hex: digest.clone(),
                            encoder: None,
                        }),
                        _ => None,
                    };
                    (
                        true,
                        component.is_some(),
                        None,
                        Some(provider.version_line().to_string()),
                        vsize,
                        vdigest,
                        component,
                    )
                }
                None => (
                    true,
                    false,
                    Some(format!(
                        "rejected:{}",
                        vfacts.reason.unwrap_or("provider_not_found")
                    )),
                    None,
                    None,
                    None,
                    None,
                ),
            }
        }
    };

    let mut compatible = facts.resolved.is_some() && blake3_hex.is_some();
    let mut reason = facts.reason;
    let mut detail = facts.detail.clone();
    if compatible
        && let Some(provider) = &facts.resolved
        && let Err(rejection) = provider.check_unchanged()
    {
        compatible = false;
        reason = Some(PROVIDER_REPLACED);
        detail = rejection.detail;
    }
    if facts.resolved.is_some() && blake3_hex.is_none() {
        reason = Some(PROVIDER_UNUSABLE);
        detail = format!(
            "provider {} could not be hashed; refusing it as a pair",
            digest_path.display()
        );
    }
    let (ownership, origin) = if let Some(provider) = &facts.resolved {
        classify_ownership(provider.path())
    } else {
        (ownership, origin)
    };
    let version_line = facts.version_line.clone().or_else(|| {
        facts
            .resolved
            .as_ref()
            .map(|p| p.version_line().to_string())
    });
    let license = license_of(version_line.as_deref().unwrap_or_default());
    let pair_digest = if compatible {
        let ffmpeg = LockedComponent {
            program: FFMPEG_PROGRAM.to_string(),
            version_line: version_line.clone().unwrap_or_default(),
            size_bytes: size_bytes.unwrap_or_default(),
            blake3_hex: blake3_hex.clone().unwrap_or_default(),
            encoder: Some(GUIDE_ENCODER.to_string()),
        };
        let status = verifier_component
            .as_ref()
            .map(|_| "verified")
            .unwrap_or_else(|| {
                verifier_reason
                    .as_deref()
                    .unwrap_or("absent:verifier_unavailable")
            });
        Some(provider_pair_digest(
            &profile,
            &ffmpeg,
            verifier_component.as_ref(),
            status,
        ))
    } else {
        None
    };
    ProviderCandidate {
        index,
        path_entry_index,
        ffmpeg_path: facts
            .resolved
            .as_ref()
            .map(|provider| provider.path().to_path_buf())
            .unwrap_or(candidate),
        program: FFMPEG_PROGRAM.to_string(),
        compatible,
        reason,
        detail,
        ownership: ownership.to_string(),
        origin: origin.to_string(),
        license,
        size_bytes,
        blake3_hex,
        version_line,
        listed: facts.listed,
        verifier_present,
        verifier_compatible,
        verifier_reason,
        verifier_version_line,
        verifier_size_bytes,
        verifier_blake3_hex,
        pair_digest,
        impact: String::new(),
    }
}

/// Every ffmpeg candidate on the given PATH value, in PATH
/// order: one probe per directory holding an executable
/// `ffmpeg`, each through the bounded SAI-211 probe. No
/// project code runs; only the trusted `ffmpeg`/`ffprobe`
/// names are ever launched, with bounded output/deadlines.
pub fn enumerate_provider_candidates_on(path_var: &OsStr) -> Vec<ProviderCandidate> {
    let mut candidates = Vec::new();
    for (entry_index, dir) in std::env::split_paths(path_var).enumerate() {
        if let Some(candidate) = sibling_program(&dir, FFMPEG_PROGRAM) {
            let index = candidates.len();
            candidates.push(probe_candidate(index, entry_index, candidate));
        }
    }
    candidates
}

/// [`enumerate_provider_candidates_on`] over the process
/// `PATH` (empty when unset).
pub fn enumerate_provider_candidates() -> Vec<ProviderCandidate> {
    match std::env::var_os("PATH") {
        Some(path_var) => enumerate_provider_candidates_on(&path_var),
        None => Vec::new(),
    }
}

/// Where a locked pair came from (SAI-214). `origin` is the
/// operator-declared provenance (`system`, `user-local` or
/// `managed`); `ownership` is the observed binary owner
/// class. Only a `managed` origin with a trusted artifact
/// digest is `restorable`; every observed-only provider is
/// marked non-restorable without a trusted artifact, and
/// installation itself stays a separate operation (SAI-215).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProviderProvenance {
    /// Declared origin of the pair.
    pub origin: String,
    /// Observed ownership of the binaries.
    pub ownership: String,
    /// Whether a trusted artifact can restore this pair.
    pub restorable: bool,
    /// Why not, when not restorable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub non_restorable_reason: Option<String>,
    /// Trusted artifact digest (64 hex), managed only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trusted_artifact_digest: Option<String>,
    /// License text recorded at adoption (`unknown` when the
    /// version line does not name one).
    pub license: String,
}

/// One target entry of the provider lock: platform, fixed
/// profile, pair digest, path-free components, verifier
/// status and provenance. Local paths and credentials never
/// enter it, so the lock is reviewable and portable.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LockedTarget {
    /// Locked target name (`guide.mp4`).
    pub target: String,
    /// Platform the pair was adopted on.
    pub platform: String,
    /// Effective profile the binaries must serve.
    pub profile: GuideProviderProfile,
    /// Pair digest over profile + components.
    pub pair_digest: String,
    /// `verified`, `absent:<reason>` or `rejected:<reason>`.
    pub verifier_status: String,
    /// Locked components (ffmpeg required, ffprobe when
    /// verified), path-free.
    pub components: Vec<LockedComponent>,
    /// Provenance of the adoption.
    pub provenance: ProviderProvenance,
}

/// The provider lock document (`saiakera.tools.lock.json`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProviderLock {
    /// Lock schema identifier.
    pub schema: String,
    /// Locked targets, in adoption order.
    pub targets: Vec<LockedTarget>,
}

fn validate_locked_target(target: &LockedTarget) -> Result<(), String> {
    let bad = |detail: String| Err(detail);
    if target.target.is_empty() || target.platform.is_empty() {
        return bad("target and platform must not be empty".to_string());
    }
    if target.profile != guide_provider_profile() {
        return bad("profile is not the fixed guide profile".to_string());
    }
    if !valid_tools_hash(&target.pair_digest) {
        return bad("pair_digest is not 64 lowercase hex".to_string());
    }
    let ffmpeg: Vec<&LockedComponent> = target
        .components
        .iter()
        .filter(|c| c.program == FFMPEG_PROGRAM)
        .collect();
    let ffprobe: Vec<&LockedComponent> = target
        .components
        .iter()
        .filter(|c| c.program == FFPROBE_PROGRAM)
        .collect();
    if ffmpeg.len() != 1
        || ffprobe.len() > 1
        || target.components.len() != ffmpeg.len() + ffprobe.len()
    {
        return bad("components must be one ffmpeg and at most one ffprobe".to_string());
    }
    let ffmpeg = ffmpeg[0];
    if ffmpeg.encoder.as_deref() != Some(GUIDE_ENCODER)
        || !ffmpeg.version_line.starts_with("ffmpeg version ")
        || ffmpeg.size_bytes == 0
        || !valid_tools_hash(&ffmpeg.blake3_hex)
    {
        return bad("ffmpeg component identity is malformed".to_string());
    }
    if let Some(verifier) = ffprobe.first()
        && (!verifier.version_line.starts_with("ffprobe version ")
            || verifier.size_bytes == 0
            || !valid_tools_hash(&verifier.blake3_hex)
            || verifier.encoder.is_some())
    {
        return bad("ffprobe component identity is malformed".to_string());
    }
    let verifier_status = if ffprobe.first().is_some() {
        "verified"
    } else {
        target.verifier_status.as_str()
    };
    if ffprobe.first().is_some() && target.verifier_status != "verified" {
        return bad("verified ffprobe component requires verifier_status `verified`".to_string());
    }
    let recomputed = provider_pair_digest(
        &target.profile,
        ffmpeg,
        ffprobe.first().copied(),
        verifier_status,
    );
    if recomputed != target.pair_digest {
        return bad("pair_digest does not correspond to the locked components".to_string());
    }
    match target.provenance.origin.as_str() {
        "system" | "user-local" => {
            if target.provenance.restorable {
                return bad("an observed-only origin cannot claim restorability".to_string());
            }
        }
        "managed" => {
            let trusted = target
                .provenance
                .trusted_artifact_digest
                .as_deref()
                .is_some_and(valid_tools_hash);
            if !trusted {
                return bad("managed origin requires a trusted artifact digest".to_string());
            }
        }
        other => return bad(format!("unknown provenance origin `{other}`")),
    }
    if target.provenance.restorable
        && target
            .provenance
            .trusted_artifact_digest
            .as_deref()
            .is_none_or(|digest| !valid_tools_hash(digest))
    {
        return bad("restorable lock without a trusted artifact digest".to_string());
    }
    if !target.provenance.restorable
        && target
            .provenance
            .non_restorable_reason
            .as_deref()
            .is_none_or(str::is_empty)
    {
        return bad("non-restorable lock without a recorded reason".to_string());
    }
    Ok(())
}

fn validate_provider_lock(lock: &ProviderLock) -> Result<(), ProjectError> {
    let invalid = |detail: String| {
        ProjectError::new(
            TOOLS_LOCK_INVALID,
            format!("{TOOLS_LOCK_FILE} is invalid: {detail}"),
        )
    };
    if lock.schema != TOOLS_LOCK_SCHEMA {
        return Err(invalid(format!(
            "schema is `{}`; expected `{TOOLS_LOCK_SCHEMA}`",
            lock.schema
        )));
    }
    let mut seen: BTreeSet<&str> = BTreeSet::new();
    for target in &lock.targets {
        validate_locked_target(target).map_err(invalid)?;
        if !seen.insert(target.target.as_str()) {
            return Err(invalid(format!(
                "duplicate lock for target `{}`",
                target.target
            )));
        }
    }
    Ok(())
}

/// Loads and validates the project lock, if present. An
/// invalid lock is an error, never a silent fall-back to
/// PATH: callers fail closed and leave the file untouched.
pub fn load_provider_lock(project_dir: &Path) -> Result<Option<ProviderLock>, ProjectError> {
    let Some(raw) = read_tools_file(project_dir, TOOLS_LOCK_FILE)? else {
        return Ok(None);
    };
    let lock: ProviderLock = serde_json::from_slice(&raw).map_err(|e| {
        ProjectError::new(
            TOOLS_LOCK_INVALID,
            format!("{TOOLS_LOCK_FILE} does not parse as a provider lock: {e}"),
        )
    })?;
    validate_provider_lock(&lock)?;
    Ok(Some(lock))
}

/// The locked entry for `target`, when the lock holds one.
pub fn locked_target<'a>(lock: &'a ProviderLock, target: &str) -> Option<&'a LockedTarget> {
    lock.targets.iter().find(|entry| entry.target == target)
}

/// Blake3 of the canonical locked target JSON: the lock
/// fingerprint receipts and job bindings publish. Path-free
/// by construction (the lock holds no host paths).
pub fn locked_target_digest(target: &LockedTarget) -> String {
    let canonical = serde_json::to_string(target).expect("locked target serializes");
    blake3::hash(canonical.as_bytes()).to_hex().to_string()
}

/// One project's provider pin as a retirement scan sees it
/// (SAI-217): whether the project was reachable at all, and
/// when it locks `target` as `managed`, the cached bundle
/// digest that pin names plus the lock's pair digest and
/// fingerprint. An unreachable project (missing directory or
/// an invalid lock) is reported, never guessed: its pins are
/// unknown, so anything it might name stays protected until
/// the project is reachable again.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProviderPinScan {
    /// Whether the project directory and its lock were read.
    pub reachable: bool,
    /// Why not, when unreachable (stable code plus detail).
    pub unreachable_reason: Option<String>,
    /// Lock provenance origin for `target`, when locked.
    pub origin: Option<String>,
    /// Managed bundle digest the pin names, when `managed`.
    pub bundle_digest: Option<String>,
    /// Pair digest of the locked target, when locked.
    pub pair_digest: Option<String>,
    /// Lock fingerprint of the locked target, when locked.
    pub lock_digest: Option<String>,
}

/// Scans one project's lock for `target` without writing
/// anything (SAI-217): a missing directory or an invalid
/// lock yields `reachable: false` instead of an error, so
/// retirement planning can list the project as an
/// unreachable reference and protect every version until it
/// is reconciled — the lock itself is never modified here.
pub fn scan_provider_pin(project_dir: &Path, target: &str) -> ProviderPinScan {
    let unreachable = |reason: String| ProviderPinScan {
        reachable: false,
        unreachable_reason: Some(reason),
        origin: None,
        bundle_digest: None,
        pair_digest: None,
        lock_digest: None,
    };
    match std::fs::canonicalize(project_dir) {
        Ok(canonical) if canonical.is_dir() => {}
        Ok(_) => {
            return unreachable(format!(
                "project directory {} is not a directory",
                project_dir.display()
            ));
        }
        Err(e) => {
            return unreachable(format!(
                "project directory {} is not reachable: {e}",
                project_dir.display()
            ));
        }
    }
    let lock = match load_provider_lock(project_dir) {
        Ok(lock) => lock,
        Err(e) => return unreachable(format!("{}: {}", e.code, e.message)),
    };
    let Some(lock) = lock else {
        return ProviderPinScan {
            reachable: true,
            unreachable_reason: None,
            origin: None,
            bundle_digest: None,
            pair_digest: None,
            lock_digest: None,
        };
    };
    match locked_target(&lock, target) {
        None => ProviderPinScan {
            reachable: true,
            unreachable_reason: None,
            origin: None,
            bundle_digest: None,
            pair_digest: None,
            lock_digest: None,
        },
        Some(locked) => ProviderPinScan {
            reachable: true,
            unreachable_reason: None,
            origin: Some(locked.provenance.origin.clone()),
            bundle_digest: if locked.provenance.origin == "managed" {
                locked.provenance.trusted_artifact_digest.clone()
            } else {
                None
            },
            pair_digest: Some(locked.pair_digest.clone()),
            lock_digest: Some(locked_target_digest(locked)),
        },
    }
}

/// The `ffmpeg` component of a locked target.
pub fn locked_ffmpeg_component(target: &LockedTarget) -> Option<&LockedComponent> {
    target
        .components
        .iter()
        .find(|c| c.program == FFMPEG_PROGRAM)
}

/// The verified `ffprobe` component of a locked target.
pub fn locked_ffprobe_component(target: &LockedTarget) -> Option<&LockedComponent> {
    target
        .components
        .iter()
        .find(|c| c.program == FFPROBE_PROGRAM)
}

/// Classifies why no PATH candidate is the locked pair,
/// returning a stable code, a short reason token and the
/// distinct next action for that case (SAI-214 AC3).
/// Wrong platform wins first; a same-version different
/// digest (or a changed verifier) is `changed`; anything
/// else is `missing`.
fn classify_lock_mismatch(
    target: &LockedTarget,
    candidates: &[ProviderCandidate],
) -> (&'static str, &'static str, String) {
    let ffmpeg = locked_ffmpeg_component(target);
    let locked_version = ffmpeg.map(|c| c.version_line.as_str()).unwrap_or_default();
    let locked_digest = ffmpeg.map(|c| c.blake3_hex.as_str()).unwrap_or_default();
    if target.platform != current_platform() {
        return (
            LOCKED_PLATFORM_MISMATCH,
            "wrong_platform",
            format!(
                "locked platform is `{}` but this host is `{}`; re-adopt the provider on this platform instead of substituting another platform's pair",
                target.platform,
                current_platform()
            ),
        );
    }
    let changed = candidates.iter().any(|candidate| {
        candidate.version_line.as_deref() == Some(locked_version)
            && candidate
                .blake3_hex
                .as_deref()
                .is_some_and(|d| d != locked_digest)
    }) || candidates.iter().any(|candidate| {
        candidate.blake3_hex.as_deref() == Some(locked_digest)
            && candidate
                .pair_digest
                .as_deref()
                .is_some_and(|p| p != target.pair_digest)
    });
    if changed {
        return (
            LOCKED_PROVIDER_CHANGED,
            "changed",
            format!(
                "a binary with the locked version `{locked_version}` changed digest (locked ffmpeg {}); restore the exact locked binary or re-run `tools adopt` explicitly for the replacement — sync never adopts it silently",
                &locked_digest[..locked_digest.len().min(16)]
            ),
        );
    }
    (
        LOCKED_PROVIDER_MISSING,
        "missing",
        format!(
            "no binary with the locked pair digest `{}` is on PATH; provide the exact locked pair or re-adopt — installation is a separate operation (SAI-215), sync never resolves another version",
            &target.pair_digest[..target.pair_digest.len().min(16)]
        ),
    )
}

fn locked_mismatch_error(target: &LockedTarget, candidates: &[ProviderCandidate]) -> ProjectError {
    let (code, token, next_action) = classify_lock_mismatch(target, candidates);
    ProjectError::new(
        code,
        format!(
            "[locked_provider_mismatch:{token}] locked pair {} for `{}` is not the pair on PATH. Next action: {next_action}",
            &target.pair_digest[..target.pair_digest.len().min(16)],
            target.target
        ),
    )
}

/// A locked pair resolved against a PATH value (SAI-214):
/// the verified encoder provider to launch, the locked
/// target it matched, the lock fingerprint and the locked
/// verifier component when one was adopted.
#[derive(Clone)]
pub struct LockedResolution {
    /// Verified provider under its SAI-211 identity.
    pub provider: ResolvedProvider,
    /// The locked target entry that matched.
    pub target: LockedTarget,
    /// Lock fingerprint (`locked_target_digest`).
    pub lock_digest: String,
    /// Locked ffprobe component, when adopted.
    pub verifier: Option<LockedComponent>,
    /// Index of the matching candidate in scan order.
    pub candidate_index: usize,
}

/// Resolves the locked pair for `target` against the given
/// PATH value without adopting anything else: candidates
/// are probed through SAI-211 and only a candidate whose
/// pair digest equals the locked pair digest resolves —
/// identical-content duplicates resolve to the first, since
/// their bytes are the locked bytes. No lock (or no entry
/// for the target) is `Ok(None)`; an invalid lock, a wrong
/// platform or a missing/changed pair is an exact mismatch
/// error and nothing is substituted.
pub fn resolve_locked_provider_on(
    project_dir: &Path,
    target: &str,
    path_var: &OsStr,
) -> Result<Option<LockedResolution>, ProjectError> {
    let Some(lock) = load_provider_lock(project_dir)? else {
        return Ok(None);
    };
    let Some(locked) = locked_target(&lock, target).cloned() else {
        return Ok(None);
    };
    if locked.platform != current_platform() {
        return Err(locked_mismatch_error(&locked, &[]));
    }
    let candidates = enumerate_provider_candidates_on(path_var);
    let Some(candidate) = candidates
        .iter()
        .find(|c| c.compatible && c.pair_digest.as_deref() == Some(locked.pair_digest.as_str()))
    else {
        return Err(locked_mismatch_error(&locked, &candidates));
    };
    let facts = probe_encoder_facts_at(GUIDE_ENCODER, &candidate.ffmpeg_path);
    let Some(provider) = facts.resolved else {
        return Err(locked_mismatch_error(&locked, &candidates));
    };
    let ffmpeg = locked_ffmpeg_component(&locked).expect("validated lock has ffmpeg");
    let (size, digest) = file_identity_digest(provider.path())?;
    if size != ffmpeg.size_bytes || digest != ffmpeg.blake3_hex {
        return Err(locked_mismatch_error(&locked, &candidates));
    }
    provider.check_unchanged().map_err(|rejection| {
        ProjectError::new(
            LOCKED_PROVIDER_MISMATCH,
            format!(
                "[locked_provider_mismatch:changed] {} Next action: restore the exact locked binary or re-run `tools adopt` explicitly",
                rejection.detail
            ),
        )
    })?;
    Ok(Some(LockedResolution {
        provider,
        lock_digest: locked_target_digest(&locked),
        verifier: locked_ffprobe_component(&locked).cloned(),
        target: locked,
        candidate_index: candidate.index,
    }))
}

/// [`resolve_locked_provider_on`] over the process `PATH`.
pub fn resolve_locked_provider(
    project_dir: &Path,
    target: &str,
) -> Result<Option<LockedResolution>, ProjectError> {
    match std::env::var_os("PATH") {
        Some(path_var) => resolve_locked_provider_on(project_dir, target, &path_var),
        None => resolve_locked_provider_on(project_dir, target, OsStr::new("")),
    }
}

/// An explicit adoption request (SAI-214 AC2): the operator
/// names the exact ffmpeg (and optionally ffprobe) to pin.
/// The paths are invocation-local; the lock written from
/// them contains no host path. External binaries are only
/// probed and hashed, never modified.
#[derive(Clone, Debug)]
pub struct AdoptRequest {
    /// Project directory holding the lock file.
    pub project_dir: PathBuf,
    /// Target to lock (`guide.mp4`).
    pub target: String,
    /// Explicit ffmpeg executable to adopt.
    pub ffmpeg: PathBuf,
    /// Explicit ffprobe executable, when named; otherwise
    /// the verified sibling of `ffmpeg` is recorded.
    pub ffprobe: Option<PathBuf>,
    /// Declared origin (`system`, `user-local`, `managed`);
    /// derived from the binary when omitted.
    pub origin: Option<String>,
    /// Trusted artifact digest (64 hex); required for a
    /// `managed`, restorable adoption.
    pub artifact_digest: Option<String>,
}

/// Report of an explicit adoption: the locked pair identity
/// and provenance, path-free.
#[derive(Clone, Debug, Serialize)]
pub struct AdoptReport {
    /// Report schema (`saiakera.tools-adopt.v1`).
    pub schema: &'static str,
    /// Locked target.
    pub target: String,
    /// Lock file name inside the project.
    pub lock_file: &'static str,
    /// Platform recorded in the lock.
    pub platform: String,
    /// Pair digest of the adopted pair.
    pub pair_digest: String,
    /// Lock fingerprint of the adopted entry.
    pub lock_digest: String,
    /// Verifier status recorded for the pair.
    pub verifier_status: String,
    /// Path-free locked components.
    pub components: Vec<LockedComponent>,
    /// Recorded provenance.
    pub provenance: ProviderProvenance,
    /// Whether a previous entry for the target was replaced.
    pub replaced_existing: bool,
}

fn write_provider_lock(project_dir: &Path, lock: &ProviderLock) -> Result<(), ProjectError> {
    let text = json_string(lock)?;
    let dest = project_dir.join(TOOLS_LOCK_FILE);
    let prefix = format!(".saiakera-tools-lock-{}-", std::process::id());
    let temp = crate::publish::reserve_temp_path(project_dir, &prefix, ".part")
        .map_err(|e| io_project_error(e, Some(&dest)))?;
    let written = (|| -> Result<(), ProjectError> {
        let mut file = fs::OpenOptions::new()
            .write(true)
            .open(&temp)
            .map_err(|e| io_project_error(e, Some(&temp)))?;
        use std::io::Write as _;
        file.write_all(text.as_bytes())
            .map_err(|e| io_project_error(e, Some(&temp)))?;
        file.sync_all()
            .map_err(|e| io_project_error(e, Some(&temp)))
    })();
    if let Err(e) = written {
        let _ = fs::remove_file(&temp);
        return Err(e);
    }
    // Same-directory rename replaces any previous lock in
    // one step; a failed write above never reaches here, so
    // the previous lock stays byte-intact on failure.
    fs::rename(&temp, &dest).map_err(|e| {
        let _ = fs::remove_file(&temp);
        io_project_error(e, Some(&dest))
    })?;
    let _ = crate::publish::sync_dir(project_dir);
    Ok(())
}

/// Adopts an explicitly named provider pair for `target`
/// into the project lock (SAI-214 AC2). The ffmpeg must pass
/// the bounded SAI-211 probe with the exact guide encoder
/// listed; an explicitly named ffprobe must pass its own
/// probe. Records platform, immutable component identities
/// (version line, size, Blake3), the effective profile and
/// provenance. Observed-only (`system`/`user-local`)
/// providers are marked non-restorable without a trusted
/// artifact; only `managed` with a valid artifact digest is
/// restorable. External binaries are never modified, and a
/// rejected adoption leaves any existing lock untouched.
pub fn adopt_provider(request: &AdoptRequest) -> Result<AdoptReport, ProjectError> {
    let project_dir = &request.project_dir;
    if request.target != GUIDE_TARGET {
        return Err(ProjectError::new(
            INVALID_ARGUMENT,
            format!(
                "tools adopt only locks the `{GUIDE_TARGET}` target in this increment; got `{}`",
                request.target
            ),
        ));
    }
    let requirements = load_tools_requirements(project_dir, &request.target)?;
    if let Some((reason, detail)) = &requirements.rejection {
        return Err(ProjectError::new(
            TOOLS_REQUIREMENT_REJECTED,
            format!("[{reason}] {detail}"),
        ));
    }
    if let Some(detail) = &requirements.incompatible {
        return Err(ProjectError::new(
            TOOLS_INCOMPATIBLE_TARGET,
            format!("[incompatible_target] {detail}"),
        ));
    }
    if let Some(platform) = &requirements.platform
        && platform != &current_platform()
    {
        return Err(ProjectError::new(
            TOOLS_INCOMPATIBLE_TARGET,
            format!(
                "[incompatible_target] required platform `{platform}` is not this host `{}`",
                current_platform()
            ),
        ));
    }
    let origin_declared = match request.origin.as_deref() {
        None => None,
        Some(origin @ ("system" | "user-local" | "managed")) => Some(origin.to_string()),
        Some(other) => {
            return Err(ProjectError::new(
                INVALID_ARGUMENT,
                format!("unknown origin `{other}`; expected system, user-local or managed"),
            ));
        }
    };
    if let Some(digest) = &request.artifact_digest
        && !valid_tools_hash(digest)
    {
        return Err(ProjectError::new(
            INVALID_ARGUMENT,
            "artifact digest is not 64 lowercase hex".to_string(),
        ));
    }
    if origin_declared.as_deref() == Some("managed") && request.artifact_digest.is_none() {
        return Err(ProjectError::new(
            INVALID_ARGUMENT,
            "origin `managed` requires a trusted artifact digest; without one the pair is observed-only and non-restorable (installation is SAI-215)".to_string(),
        ));
    }
    if origin_declared.as_deref() != Some("managed") && request.artifact_digest.is_some() {
        return Err(ProjectError::new(
            INVALID_ARGUMENT,
            "a trusted artifact digest requires origin `managed`".to_string(),
        ));
    }

    let facts = probe_encoder_facts_at(GUIDE_ENCODER, &request.ffmpeg);
    let Some(provider) = facts.resolved else {
        return Err(ProjectError::new(
            TOOLS_ADOPT_REJECTED,
            format!(
                "[{}] {}",
                facts.reason.unwrap_or("encoder_not_listed"),
                facts.detail
            ),
        ));
    };
    let (ffmpeg_size, ffmpeg_digest) = file_identity_digest(provider.path())?;
    provider.check_unchanged().map_err(|rejection| {
        ProjectError::new(
            TOOLS_ADOPT_REJECTED,
            format!("[{}] {}", rejection.reason, rejection.detail),
        )
    })?;
    let ffmpeg_component = LockedComponent {
        program: FFMPEG_PROGRAM.to_string(),
        version_line: provider.version_line().to_string(),
        size_bytes: ffmpeg_size,
        blake3_hex: ffmpeg_digest,
        encoder: Some(GUIDE_ENCODER.to_string()),
    };

    let ffprobe_path = match &request.ffprobe {
        Some(path) => Some(path.clone()),
        None => provider
            .path()
            .parent()
            .and_then(|dir| sibling_program(dir, FFPROBE_PROGRAM)),
    };
    let mut components = vec![ffmpeg_component.clone()];
    let mut verifier_status = format!("absent:{VERIFIER_UNAVAILABLE}");
    if let Some(path) = &ffprobe_path {
        let vfacts = probe_provider_facts_at(FFPROBE_PROGRAM, path);
        match &vfacts.resolved {
            Some(vprovider) => {
                let (vsize, vdigest) = file_identity_digest(vprovider.path())?;
                vprovider.check_unchanged().map_err(|rejection| {
                    ProjectError::new(
                        TOOLS_ADOPT_REJECTED,
                        format!("[{}] {}", rejection.reason, rejection.detail),
                    )
                })?;
                verifier_status = "verified".to_string();
                components.push(LockedComponent {
                    program: FFPROBE_PROGRAM.to_string(),
                    version_line: vprovider.version_line().to_string(),
                    size_bytes: vsize,
                    blake3_hex: vdigest,
                    encoder: None,
                });
            }
            None => {
                if request.ffprobe.is_some() {
                    // An explicitly named verifier that
                    // fails is a rejected adoption, never a
                    // silent downgrade to encoding-only.
                    return Err(ProjectError::new(
                        TOOLS_ADOPT_REJECTED,
                        format!(
                            "[{}] explicitly named ffprobe was rejected: {}",
                            vfacts.reason.unwrap_or("provider_not_found"),
                            vfacts.detail
                        ),
                    ));
                }
                verifier_status =
                    format!("rejected:{}", vfacts.reason.unwrap_or("provider_not_found"));
            }
        }
    }

    let (observed_ownership, observed_origin) = classify_ownership(provider.path());
    let origin = origin_declared.unwrap_or_else(|| observed_origin.to_string());
    let restorable = origin == "managed" && request.artifact_digest.is_some();
    let provenance = ProviderProvenance {
        origin: origin.clone(),
        ownership: observed_ownership.to_string(),
        restorable,
        non_restorable_reason: (!restorable).then(|| OBSERVED_ONLY_NO_TRUSTED_ARTIFACT.to_string()),
        trusted_artifact_digest: request.artifact_digest.clone(),
        license: license_of(provider.version_line()),
    };
    let profile = guide_provider_profile();
    let pair_digest = provider_pair_digest(
        &profile,
        &ffmpeg_component,
        components.iter().find(|c| c.program == FFPROBE_PROGRAM),
        &verifier_status,
    );
    let locked = LockedTarget {
        target: request.target.clone(),
        platform: current_platform(),
        profile,
        pair_digest: pair_digest.clone(),
        verifier_status: verifier_status.clone(),
        components: components.clone(),
        provenance,
    };
    let existing = load_provider_lock(project_dir)?;
    let replaced_existing = existing
        .as_ref()
        .is_some_and(|lock| locked_target(lock, &request.target).is_some());
    let mut lock = existing.unwrap_or(ProviderLock {
        schema: TOOLS_LOCK_SCHEMA.to_string(),
        targets: Vec::new(),
    });
    lock.targets.retain(|entry| entry.target != request.target);
    lock.targets.push(locked.clone());
    validate_provider_lock(&lock)?;
    write_provider_lock(project_dir, &lock)?;
    Ok(AdoptReport {
        schema: TOOLS_ADOPT_SCHEMA,
        target: request.target.clone(),
        lock_file: TOOLS_LOCK_FILE,
        platform: locked.platform.clone(),
        pair_digest,
        lock_digest: locked_target_digest(&locked),
        verifier_status,
        components,
        provenance: locked.provenance.clone(),
        replaced_existing,
    })
}

/// Work counters of a `tools plan` scan.
#[derive(Clone, Debug, Serialize)]
pub struct ToolsPlanCounters {
    /// PATH entries considered.
    pub path_entries: usize,
    /// Executable ffmpeg candidates seen.
    pub candidates_seen: usize,
    /// Compatible candidate entries.
    pub compatible: usize,
    /// Rejected candidate entries.
    pub rejected: usize,
    /// Distinct compatible pair digests.
    pub distinct_compatible_pairs: usize,
}

/// Read-only `tools plan --for guide.mp4` report (SAI-214
/// AC1): requested profile, compatible and rejected
/// candidates with ownership, size, license, origin and
/// impact, the lock state, and the distinct next action.
/// Planning writes nothing and executes no project code;
/// only trusted `ffmpeg`/`ffprobe` names are probed.
#[derive(Clone, Debug, Serialize)]
pub struct ToolsPlanReport {
    /// Report schema (`saiakera.tools-plan.v1`).
    pub schema: &'static str,
    /// Requested target.
    pub target: String,
    /// Always true: planning never writes.
    pub read_only: bool,
    /// Always false: no network is used.
    pub network: bool,
    /// Always false: project files are data, never code.
    pub executed_project_code: bool,
    /// This host's platform identity.
    pub platform: String,
    /// Requested profile (requirements or guide default).
    pub requested_profile: GuideProviderProfile,
    /// Requested platform constraint, when declared.
    pub requested_platform: Option<String>,
    /// Whether a requirements file was present.
    pub requirements_present: bool,
    /// `present`, `absent` or `rejected`.
    pub requirements_status: &'static str,
    /// Stable rejection reason, when rejected.
    pub requirement_reason: Option<&'static str>,
    /// Rejection detail, when rejected.
    pub requirement_detail: Option<String>,
    /// Whether a lock file was present and valid for the
    /// target (see `lock_status`).
    pub lock_present: bool,
    /// `absent`, `present` or `invalid`.
    pub lock_status: &'static str,
    /// Invalid-lock detail, when invalid.
    pub lock_detail: Option<String>,
    /// The locked entry for the target, when present.
    pub lock: Option<LockedTarget>,
    /// All candidates in PATH order (empty when the
    /// requirements were rejected before any probe).
    pub candidates: Vec<ProviderCandidate>,
    /// Scan counters.
    pub counters: ToolsPlanCounters,
    /// Whether two or more distinct compatible pairs exist
    /// with no lock selecting one.
    pub ambiguous: bool,
    /// Index of the selected candidate, when named.
    pub selected_candidate_index: Option<usize>,
    /// Pair digest of the selection, when named.
    pub selected_pair_digest: Option<String>,
    /// Overall plan status (`compatible`, `ambiguous`,
    /// `locked_selected`, `locked_mismatch`,
    /// `no_compatible_candidate`, `incompatible_target`,
    /// `requirement_rejected`, `lock_invalid`).
    pub status: String,
    /// Stable reason for a non-selected outcome.
    pub reason: Option<String>,
    /// Human-readable detail of the status.
    pub detail: String,
    /// The distinct next action for this status.
    pub next_action: String,
}

/// `tools plan` over an explicit PATH value (the process
/// PATH through [`plan_tools`]). Read-only: it reads the
/// project's data files and probes trusted provider names
/// on PATH, and writes nothing.
pub fn plan_tools_on(
    project_dir: &Path,
    target: &str,
    path_var: &OsStr,
) -> Result<ToolsPlanReport, ProjectError> {
    if target != GUIDE_TARGET {
        return Err(ProjectError::new(
            INVALID_ARGUMENT,
            format!(
                "tools plan only supports --for {GUIDE_TARGET} in this increment; got `{target}`"
            ),
        ));
    }
    let platform = current_platform();
    let requirements = load_tools_requirements(project_dir, target)?;
    let (requirements_status, requirement_reason, requirement_detail) =
        match &requirements.rejection {
            Some((reason, detail)) => ("rejected", Some(*reason), Some(detail.clone())),
            None if requirements.present => ("present", None, None),
            None => ("absent", None, None),
        };
    let (lock_status, lock_detail, lock) = match load_provider_lock(project_dir) {
        Ok(Some(found)) => ("present", None, locked_target(&found, target).cloned()),
        Ok(None) => ("absent", None, None),
        Err(e) => ("invalid", Some(e.message.clone()), None),
    };
    let lock_present = lock_status == "present" && lock.is_some();
    let path_entries = std::env::split_paths(path_var).count();
    let rejected_requirements = requirements.rejection.is_some();
    let mut candidates = if rejected_requirements {
        Vec::new()
    } else {
        enumerate_provider_candidates_on(path_var)
    };
    let compatible_entries = candidates.iter().filter(|c| c.compatible).count();
    let distinct_pairs: BTreeSet<&str> = candidates
        .iter()
        .filter(|c| c.compatible)
        .filter_map(|c| c.pair_digest.as_deref())
        .collect();
    let counters = ToolsPlanCounters {
        path_entries,
        candidates_seen: candidates.len(),
        compatible: compatible_entries,
        rejected: candidates.len() - compatible_entries,
        distinct_compatible_pairs: distinct_pairs.len(),
    };

    let platform_incompatible = requirements
        .platform
        .as_deref()
        .is_some_and(|wanted| wanted != platform);
    let profile_incompatible = requirements.incompatible.clone().or_else(|| {
        platform_incompatible.then(|| {
            format!(
                "required platform `{}` is not this host `{platform}`",
                requirements.platform.as_deref().unwrap_or_default()
            )
        })
    });

    let status: String;
    let mut reason: Option<String> = None;
    let detail: String;
    let next_action: String;
    let mut selected_candidate_index: Option<usize> = None;
    let mut selected_pair_digest: Option<String> = None;
    let mut ambiguous = false;

    if let Some((rej_reason, rej_detail)) = &requirements.rejection {
        status = "requirement_rejected".to_string();
        reason = Some((*rej_reason).to_string());
        detail = rej_detail.clone();
        next_action = "remove the directive/credential from saiakera.tools.json and keep paths and credentials local; plan executed no project code and probed no candidate under a rejected file".to_string();
    } else if let Some(incompatible) = &profile_incompatible {
        status = "incompatible_target".to_string();
        reason = Some(TOOLS_INCOMPATIBLE_TARGET.to_string());
        detail = incompatible.clone();
        next_action = "request the fixed guide profile (libx264/fast/crf 17/yuv420p/mp4) on this platform in saiakera.tools.json; the guide never substitutes another profile silently".to_string();
    } else if lock_status == "invalid" {
        status = "lock_invalid".to_string();
        reason = Some(TOOLS_LOCK_INVALID.to_string());
        detail = lock_detail.clone().unwrap_or_default();
        next_action = "repair or remove the invalid lock file manually; it was not overwritten and no pair was selected from it".to_string();
    } else if let Some(locked) = &lock {
        // A wrong-platform lock never selects, even when a
        // same-digest binary happens to be present.
        let found = (locked.platform == platform).then(|| {
            candidates.iter().find(|c| {
                c.compatible && c.pair_digest.as_deref() == Some(locked.pair_digest.as_str())
            })
        });
        match found {
            Some(Some(candidate)) => {
                status = "locked_selected".to_string();
                detail = format!(
                    "the locked pair {} is present on PATH at entry {}",
                    &locked.pair_digest[..16],
                    candidate.path_entry_index
                );
                next_action = "none: reproduce the guide with the locked pair, or validate it offline with `tools sync --locked --offline`".to_string();
                selected_candidate_index = Some(candidate.index);
                selected_pair_digest = Some(locked.pair_digest.clone());
            }
            _ => {
                let (code, token, action) = classify_lock_mismatch(locked, &candidates);
                status = "locked_mismatch".to_string();
                reason = Some(token.to_string());
                detail = format!(
                    "[{code}] locked pair {} is not present verbatim on PATH",
                    &locked.pair_digest[..16]
                );
                next_action = action;
                let _ = code;
            }
        }
    } else if distinct_pairs.is_empty() {
        status = "no_compatible_candidate".to_string();
        reason = Some("no_compatible_candidate".to_string());
        detail = "no ffmpeg on PATH passed the bounded probe with the exact libx264 encoder listed"
            .to_string();
        next_action = "provide an ffmpeg with libx264 on PATH; installing providers is a separate operation (SAI-215) and plan never downloads".to_string();
    } else if distinct_pairs.len() == 1 {
        let candidate = candidates
            .iter()
            .find(|c| c.compatible)
            .expect("one compatible");
        status = "compatible".to_string();
        detail = "exactly one compatible pair exists on PATH".to_string();
        next_action = "adopt it explicitly to pin it across PATH orders: `tools adopt --for guide.mp4 --ffmpeg <local-path>`".to_string();
        selected_candidate_index = Some(candidate.index);
        selected_pair_digest = candidate.pair_digest.clone();
    } else {
        status = "ambiguous".to_string();
        reason = Some(AMBIGUOUS_PAIR.to_string());
        ambiguous = true;
        detail = format!(
            "{} distinct compatible pairs exist on PATH; plan chooses none",
            distinct_pairs.len()
        );
        next_action = "adopt one pair explicitly: `tools adopt --for guide.mp4 --ffmpeg <local-path>`; the lock then selects that pair in any PATH order".to_string();
    }

    for candidate in &mut candidates {
        candidate.impact = if !candidate.compatible {
            "rejected before selection: not eligible for guide.mp4".to_string()
        } else if Some(candidate.index) == selected_candidate_index {
            "selected pair for guide.mp4".to_string()
        } else if lock.is_some() || profile_incompatible.is_some() {
            "compatible but ignored: the lock/outcome names another (or no) pair".to_string()
        } else if ambiguous {
            "compatible but unselected: ambiguous pairs are never chosen silently".to_string()
        } else {
            "the only compatible pair; PATH-derived until adopted".to_string()
        };
    }

    Ok(ToolsPlanReport {
        schema: TOOLS_PLAN_SCHEMA,
        target: target.to_string(),
        read_only: true,
        network: false,
        executed_project_code: false,
        platform,
        requested_profile: requirements.profile.clone(),
        requested_platform: requirements.platform.clone(),
        requirements_present: requirements.present,
        requirements_status,
        requirement_reason,
        requirement_detail,
        lock_present,
        lock_status,
        lock_detail,
        lock,
        candidates,
        counters,
        ambiguous,
        selected_candidate_index,
        selected_pair_digest,
        status,
        reason,
        detail,
        next_action,
    })
}

/// [`plan_tools_on`] over the process `PATH`.
pub fn plan_tools(project_dir: &Path, target: &str) -> Result<ToolsPlanReport, ProjectError> {
    match std::env::var_os("PATH") {
        Some(path_var) => plan_tools_on(project_dir, target, &path_var),
        None => plan_tools_on(project_dir, target, OsStr::new("")),
    }
}

/// Successful `tools sync --locked --offline` report
/// (SAI-214 AC3): the locked pair is present verbatim.
/// Failures are `ProjectError`s with distinct codes and
/// next actions; sync writes no project file in either case.
#[derive(Clone, Debug, Serialize)]
pub struct ToolsSyncReport {
    /// Report schema (`saiakera.tools-sync.v1`).
    pub schema: &'static str,
    /// Synced target.
    pub target: String,
    /// Always `locked_ok` on success.
    pub status: &'static str,
    /// Locking platform (equal to this host on success).
    pub platform: String,
    /// Locked pair digest found verbatim.
    pub pair_digest: String,
    /// Lock fingerprint validated.
    pub lock_digest: String,
    /// Path-free locked components.
    pub components: Vec<LockedComponent>,
    /// Recorded provenance.
    pub provenance: ProviderProvenance,
    /// Whether the pair is restorable from a trusted artifact.
    pub restorable: bool,
    /// Why not, when observed-only.
    pub non_restorable_reason: Option<String>,
    /// Index of the matching candidate in scan order.
    pub candidate_index: usize,
    /// PATH entry index of the matching candidate.
    pub path_entry_index: usize,
    /// Always false: sync never uses the network.
    pub network: bool,
    /// Always false: sync never resolves another version.
    pub resolved_other_version: bool,
    /// Always true: the locked pair was validated as-is.
    pub locked: bool,
    /// Next action after a successful validation.
    pub next_action: &'static str,
}

/// Validates the locked installation for `target` against
/// the given PATH value, offline and without resolving any
/// other version (SAI-214 AC3). Missing, changed and
/// wrong-platform binaries yield distinct error codes and
/// next actions; every failure path leaves all project
/// files byte-intact (sync writes nothing ever).
pub fn sync_tools_locked_on(
    project_dir: &Path,
    target: &str,
    path_var: &OsStr,
) -> Result<ToolsSyncReport, ProjectError> {
    if target != GUIDE_TARGET {
        return Err(ProjectError::new(
            INVALID_ARGUMENT,
            format!(
                "tools sync only locks the `{GUIDE_TARGET}` target in this increment; got `{target}`"
            ),
        ));
    }
    let requirements = load_tools_requirements(project_dir, target)?;
    if let Some((reason, detail)) = &requirements.rejection {
        return Err(ProjectError::new(
            TOOLS_REQUIREMENT_REJECTED,
            format!(
                "[{reason}] {detail} Next action: clean saiakera.tools.json (data-only; paths and credentials stay local) and retry"
            ),
        ));
    }
    let Some(lock) = load_provider_lock(project_dir)? else {
        return Err(ProjectError::new(
            TOOLS_LOCK_MISSING,
            format!(
                "[lock_missing] no {TOOLS_LOCK_FILE} locks `{target}` in this project. Next action: adopt a pair explicitly first (`tools adopt --for {GUIDE_TARGET} --ffmpeg <local-path>`); sync never resolves one implicitly"
            ),
        ));
    };
    let Some(locked) = locked_target(&lock, target).cloned() else {
        return Err(ProjectError::new(
            TOOLS_LOCK_MISSING,
            format!(
                "[lock_missing] the lock holds no entry for `{target}`. Next action: adopt a pair explicitly first (`tools adopt --for {GUIDE_TARGET} --ffmpeg <local-path>`); sync never resolves one implicitly"
            ),
        ));
    };
    if locked.platform != current_platform() {
        return Err(locked_mismatch_error(&locked, &[]));
    }
    let candidates = enumerate_provider_candidates_on(path_var);
    let Some(candidate) = candidates
        .iter()
        .find(|c| c.compatible && c.pair_digest.as_deref() == Some(locked.pair_digest.as_str()))
    else {
        return Err(locked_mismatch_error(&locked, &candidates));
    };
    // Re-probe the matching candidate once more under the
    // SAI-211 identity and re-check its digest, so a binary
    // replaced between scan and validation cannot pass.
    let facts = probe_encoder_facts_at(GUIDE_ENCODER, &candidate.ffmpeg_path);
    let Some(provider) = facts.resolved else {
        return Err(locked_mismatch_error(&locked, &candidates));
    };
    let ffmpeg = locked_ffmpeg_component(&locked).expect("validated lock has ffmpeg");
    let (size, digest) = file_identity_digest(provider.path())?;
    if size != ffmpeg.size_bytes || digest != ffmpeg.blake3_hex {
        return Err(locked_mismatch_error(&locked, &candidates));
    }
    provider.check_unchanged().map_err(|rejection| {
        ProjectError::new(
            LOCKED_PROVIDER_MISMATCH,
            format!(
                "[locked_provider_mismatch:changed] {} Next action: restore the exact locked binary or re-run `tools adopt` explicitly",
                rejection.detail
            ),
        )
    })?;
    Ok(ToolsSyncReport {
        schema: TOOLS_SYNC_SCHEMA,
        target: target.to_string(),
        status: "locked_ok",
        platform: locked.platform.clone(),
        pair_digest: locked.pair_digest.clone(),
        lock_digest: locked_target_digest(&locked),
        components: locked.components.clone(),
        provenance: locked.provenance.clone(),
        restorable: locked.provenance.restorable,
        non_restorable_reason: locked.provenance.non_restorable_reason.clone(),
        candidate_index: candidate.index,
        path_entry_index: candidate.path_entry_index,
        network: false,
        resolved_other_version: false,
        locked: true,
        next_action: "none: the locked pair is present verbatim; reproduce the guide with it",
    })
}

/// [`sync_tools_locked_on`] over the process `PATH`.
pub fn sync_tools_locked(
    project_dir: &Path,
    target: &str,
) -> Result<ToolsSyncReport, ProjectError> {
    match std::env::var_os("PATH") {
        Some(path_var) => sync_tools_locked_on(project_dir, target, &path_var),
        None => sync_tools_locked_on(project_dir, target, OsStr::new("")),
    }
}

/// Stable `saiakera.init.v1` report of a created project.
#[derive(Debug, Clone, Serialize)]
pub struct InitReport {
    /// Report schema identifier.
    pub schema: &'static str,
    /// Package version that created the project.
    pub version: &'static str,
    /// Build revision of the creating binary.
    pub build_revision: &'static str,
    /// Template name, as requested.
    pub template: String,
    /// Destination directory, as given.
    pub output_dir: String,
    /// Files written inside the project, marker included.
    pub files: Vec<String>,
}

/// One measured (or honestly not-run) step of `demo`.
#[derive(Debug, Clone, Serialize)]
pub struct DemoStep {
    /// Step name (`puerto_inspect`, `puerto_plan`,
    /// `two_views_film`, `guide_video`).
    pub name: &'static str,
    /// `measured` or `encoded` when the step ran to completion;
    /// `not_run` when it was skipped and says why in `summary`.
    pub status: &'static str,
    /// Declared output file of the step, when it produced one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    /// Measured findings of the step, as data. Never a verdict
    /// the step did not measure.
    pub summary: Value,
}

/// Operation accounting declared by `demo`: the shared budget it
/// ran under and the frame-measures it actually charged.
#[derive(Debug, Clone, Serialize)]
pub struct OperationSummary {
    /// Total frame-measures the operation budget allowed.
    pub budget_limit: u64,
    /// Frame-measures charged across every step.
    pub frames_charged: u64,
}

/// Stable `saiakera.demo.v1` report of a demo run.
#[derive(Debug, Clone, Serialize)]
pub struct DemoReport {
    /// Report schema identifier.
    pub schema: &'static str,
    /// Package version that ran the demo.
    pub version: &'static str,
    /// Build revision of the running binary.
    pub build_revision: &'static str,
    /// Declared output directory, as given.
    pub output_dir: String,
    /// Every file the demo wrote, inside `output_dir` only.
    pub files: Vec<String>,
    /// What ran, what it measured, and what did not run.
    pub steps: Vec<DemoStep>,
    /// Shared-budget accounting of the whole run.
    pub operation: OperationSummary,
}

fn parse_puerto_brief() -> Result<Brief, ProjectError> {
    let brief: Brief = serde_json::from_str(PUERTO_JSON).map_err(|e| {
        ProjectError::new(
            INVALID_TEMPLATE,
            format!("the embedded puerto template does not parse: {e}"),
        )
    })?;
    brief.validate().map_err(|e| {
        ProjectError::new(
            INVALID_TEMPLATE,
            format!("the embedded puerto template does not validate: {e}"),
        )
    })?;
    Ok(brief)
}

fn parse_two_views_film() -> Result<Film, ProjectError> {
    let film: Film = serde_json::from_str(TWO_VIEWS_JSON).map_err(|e| {
        ProjectError::new(
            INVALID_TEMPLATE,
            format!("the embedded two-views example does not parse: {e}"),
        )
    })?;
    film.validate().map_err(ProjectError::from)?;
    Ok(film)
}

/// Claim `dest` as a new directory: parents are created as
/// needed (a nested new path is welcome), an occupied name —
/// file, directory or symlink — is rejected untouched.
fn claim_new_dir(dest: &Path) -> Result<DirClaim, ProjectError> {
    if dest.as_os_str().is_empty() {
        return Err(ProjectError::new(
            INVALID_ARGUMENT,
            "the destination directory must not be empty",
        ));
    }
    if fs::symlink_metadata(dest).is_ok() {
        return Err(ProjectError::at(
            DESTINATION_EXISTS,
            format!("the destination already exists: {}", dest.display()),
            dest,
        ));
    }
    if let Some(parent) = dest.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent).map_err(|e| io_project_error(e, Some(parent)))?;
    }
    DirClaim::claim(dest).map_err(|e| {
        if e.kind() == io::ErrorKind::AlreadyExists {
            ProjectError::at(
                DESTINATION_EXISTS,
                format!("the destination already exists: {}", dest.display()),
                dest,
            )
        } else {
            io_project_error(e, Some(dest))
        }
    })
}

fn publish_str(dir: &Path, name: &str, content: &str) -> Result<(), ProjectError> {
    let dest = dir.join(name);
    crate::publish::publish_bytes(&dest, content.as_bytes())
        .map_err(|e| io_project_error(e, Some(&dest)))
}

fn json_string<T: Serialize>(value: &T) -> Result<String, ProjectError> {
    let mut text = serde_json::to_string_pretty(value)
        .map_err(|e| ProjectError::new(IO_ERROR, format!("could not serialize a report: {e}")))?;
    text.push('\n');
    Ok(text)
}

fn is_executable_file(path: &Path) -> bool {
    if !path.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::metadata(path).is_ok_and(|m| m.permissions().mode() & 0o111 != 0)
    }
    #[cfg(not(unix))]
    {
        true
    }
}

/// First executable named `program` on PATH, if any. Mirrors the
/// binary's `doctor` probe so `demo` and `doctor` agree on
/// whether ffmpeg is present.
fn find_program(program: &str) -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        let candidate = dir.join(program);
        if is_executable_file(&candidate) {
            return Some(candidate);
        }
        #[cfg(windows)]
        {
            let exe = dir.join(format!("{program}.exe"));
            if is_executable_file(&exe) {
                return Some(exe);
            }
        }
    }
    None
}

fn init_readme() -> String {
    format!(
        "# Puerto rehearsal project\n\
         \n\
         Created by `saiakera init --template {PUERTO_TEMPLATE}`. The scene \
         and patch in this directory are embedded copies from the binary: \
         no source checkout is needed to rehearse them.\n\
         \n\
         Files:\n\
         \n\
         - `puerto.json` — the Puerto shot brief (base camera 200 cm; the \
         probe is still blocked, so `inspect` exits 2 by design).\n\
         - `near.json` — a patch example moving the camera to 500 cm; \
         `check` still fails it (only F72), exit 2.\n\
         - `{DIR_COMPLETE_MARKER}` — completion marker written last; its \
         presence means this directory was built completely.\n\
         \n\
         Try, from this directory:\n\
         \n\
         ```bash\n\
         saiakera inspect puerto.json           # exit 2: base shot fails F72\n\
         saiakera plan puerto.json              # exit 0: a passing candidate exists\n\
         saiakera check puerto.json near.json   # exit 2: 500 cm still fails F72\n\
         saiakera diagnose puerto.json near.json\n\
         saiakera lab puerto.json report.html\n\
         ```\n"
    )
}

fn demo_readme(guide_encoded: bool) -> String {
    let guide_line = if guide_encoded {
        "- `guide.mp4` (+ `guide.manifest.json`) — the base Puerto shot \
         encoded as written (no patch claimed). Produced because \
         `ffmpeg` was found on PATH."
    } else {
        "- Video step: **NOT_RUN** — `ffmpeg` was not found on PATH, so no \
         `guide.mp4` was produced and none is faked. The measured JSON \
         reports below are complete; install ffmpeg and run \
         `saiakera guide puerto.json guide.mp4` from this directory to \
         encode the same shot."
    };
    format!(
        "# Saiakera demo\n\
         \n\
         Generated by `saiakera demo` from examples embedded in the \
         binary; no source checkout was needed. Everything in this \
         directory was written by that one run.\n\
         \n\
         Inputs:\n\
         \n\
         - `puerto.json` — the Puerto shot brief (base camera 200 cm).\n\
         - `near.json` — patch example at 500 cm (still fails F72).\n\
         - `two-views.json` — the two-view continuity film (shots A and B).\n\
         \n\
         Measured reports:\n\
         \n\
         - `puerto-inspect.json` — `inspect` of the base shot (fails F72).\n\
         - `puerto-plan.json` — `plan` over the declared candidates.\n\
         - `two-views-film.json` — `film` report of the two-view assembly.\n\
         - `demo-report.json` — the run's own report, step by step.\n\
         \n\
         {guide_line}\n\
         \n\
         Re-run any step yourself, for example:\n\
         \n\
         ```bash\n\
         saiakera inspect puerto.json\n\
         saiakera plan puerto.json\n\
         saiakera film two-views.json\n\
         ```\n"
    )
}

/// Create a usable project from `template` in the new directory
/// `dest` (see the module docs for the exact layout).
///
/// Rejects an existing destination without touching it, writes
/// nothing outside `dest`, and rolls the whole directory back on
/// any handled error — including cancellation or budget
/// exhaustion through `ctx`, consulted before claiming, between
/// writes and before committing. `init` itself measures no frame,
/// so it charges none; it certifies only that the files it lists
/// were completely written, which the completion marker attests.
pub fn init_project(
    dest: &Path,
    template: &str,
    ctx: &OperationContext,
) -> Result<InitReport, ProjectError> {
    if template != PUERTO_TEMPLATE {
        return Err(ProjectError::at(
            UNKNOWN_TEMPLATE,
            format!(
                "unknown template '{template}'; the only template offered is '{PUERTO_TEMPLATE}'"
            ),
            dest,
        ));
    }
    ctx.check()?;
    // The embedded copy must prove usable before the name is claimed.
    let _brief = parse_puerto_brief().map_err(|e| ProjectError::at(e.code, e.message, dest))?;
    let claim = claim_new_dir(dest)?;
    let dir = claim.path().to_path_buf();
    let built = (|| -> Result<Vec<String>, ProjectError> {
        publish_str(&dir, "puerto.json", PUERTO_JSON)?;
        ctx.check()?;
        publish_str(&dir, "near.json", PUERTO_NEAR_JSON)?;
        publish_str(&dir, "README.md", &init_readme())?;
        ctx.check()?;
        Ok(vec![
            "puerto.json".to_string(),
            "near.json".to_string(),
            "README.md".to_string(),
            DIR_COMPLETE_MARKER.to_string(),
        ])
    })();
    let files = match built {
        Ok(files) => files,
        Err(e) => {
            drop(claim);
            return Err(e);
        }
    };
    if let Err(e) = ctx.check() {
        drop(claim);
        return Err(e.into());
    }
    claim
        .commit(DIR_COMPLETE_MARKER)
        .map_err(|e| io_project_error(e, Some(dest)))?;
    Ok(InitReport {
        schema: "saiakera.init.v1",
        version: VERSION,
        build_revision: BUILD_REVISION,
        template: template.to_string(),
        output_dir: dest.display().to_string(),
        files,
    })
}

/// Build the demo contents inside the already-claimed `dir` and
/// return the report (its `demo-report.json` copy is published
/// here, last among the files). Any error propagates so the
/// caller can roll the claimed directory back whole.
fn build_demo(
    dir: &Path,
    dest_as_given: &Path,
    brief: &Brief,
    film: &Film,
    ffmpeg_present: bool,
    ctx: &OperationContext,
) -> Result<DemoReport, ProjectError> {
    publish_str(dir, "puerto.json", PUERTO_JSON)?;
    publish_str(dir, "near.json", PUERTO_NEAR_JSON)?;
    publish_str(dir, "two-views.json", TWO_VIEWS_JSON)?;
    let mut files: Vec<String> = vec![
        "puerto.json".to_string(),
        "near.json".to_string(),
        "two-views.json".to_string(),
    ];
    let mut steps: Vec<DemoStep> = Vec::new();

    // Puerto inspect: the base shot measurement, under the budget.
    let evaluation = brief.evaluate_with_ctx(brief.camera_end_cm, ctx)?;
    let inspect_doc = json!({
        "base_revision": brief.revision(),
        "evaluation": evaluation,
    });
    publish_str(dir, "puerto-inspect.json", &json_string(&inspect_doc)?)?;
    files.push("puerto-inspect.json".to_string());
    steps.push(DemoStep {
        name: "puerto_inspect",
        status: "measured",
        file: Some("puerto-inspect.json".to_string()),
        summary: json!({
            "passed": evaluation.passed,
            "failed_frames": evaluation.failed_frames,
            "first_failure_frame": evaluation.first_failure.map(|(f, _)| f),
            "first_failure_reason": evaluation.first_failure.map(|(_, r)| r),
        }),
    });

    // Puerto plan: candidates measured, decision over them.
    let plan = brief.plan_with_ctx(None, ctx)?;
    publish_str(dir, "puerto-plan.json", &json_string(&plan)?)?;
    files.push("puerto-plan.json".to_string());
    let selected_end_cm = match &plan.patch {
        Some(Patch::SetCameraEnd { end_cm, .. }) => Some(*end_cm),
        _ => None,
    };
    steps.push(DemoStep {
        name: "puerto_plan",
        status: "measured",
        file: Some("puerto-plan.json".to_string()),
        summary: json!({
            "plan_status": plan.status,
            "selected_end_cm": selected_end_cm,
        }),
    });

    // Two-view continuity: the assembly report. The example
    // declares no rules, so there is no verdict to report and
    // none is invented: `verdict_passed` stays null.
    let film_report = film.report_with_ctx(ctx)?;
    publish_str(dir, "two-views-film.json", &json_string(&film_report)?)?;
    files.push("two-views-film.json".to_string());
    steps.push(DemoStep {
        name: "two_views_film",
        status: "measured",
        file: Some("two-views-film.json".to_string()),
        summary: json!({
            "shots": film_report.shots.len(),
            "frames": film_report.frames,
            "cuts": film_report.cuts.len(),
            "verdict_passed": film_report.verdict.as_ref().map(|v| v.passed),
        }),
    });

    // Guide video: encoded only when ffmpeg is really there.
    // Absent ffmpeg is a declared NOT_RUN with the measured
    // reports kept — never an error, never a faked file. Present
    // but failing ffmpeg aborts the run (and rolls back) instead
    // of being silently downgraded.
    let guide_encoded = if ffmpeg_present {
        let source = dir.join("puerto.json");
        let guide_dest = dir.join("guide.mp4");
        let source_str = source.to_str().ok_or_else(|| {
            ProjectError::at(
                INVALID_ARGUMENT,
                "the demo directory path is not valid UTF-8",
                dest_as_given,
            )
        })?;
        let dest_str = guide_dest.to_str().ok_or_else(|| {
            ProjectError::at(
                INVALID_ARGUMENT,
                "the demo directory path is not valid UTF-8",
                dest_as_given,
            )
        })?;
        guide::run_with_ctx(source_str, dest_str, None, ctx)?;
        files.push("guide.mp4".to_string());
        files.push("guide.manifest.json".to_string());
        steps.push(DemoStep {
            name: "guide_video",
            status: "encoded",
            file: Some("guide.mp4".to_string()),
            summary: json!({ "ffmpeg": "found_on_path" }),
        });
        true
    } else {
        steps.push(DemoStep {
            name: "guide_video",
            status: "not_run",
            file: None,
            summary: json!({ "reason": FFMPEG_NOT_FOUND }),
        });
        false
    };

    publish_str(dir, "README.md", &demo_readme(guide_encoded))?;
    files.push("README.md".to_string());
    files.push("demo-report.json".to_string());
    files.push(DIR_COMPLETE_MARKER.to_string());
    let report = DemoReport {
        schema: "saiakera.demo.v1",
        version: VERSION,
        build_revision: BUILD_REVISION,
        output_dir: dest_as_given.display().to_string(),
        files,
        steps,
        operation: OperationSummary {
            budget_limit: ctx.limit(),
            frames_charged: ctx.used(),
        },
    };
    publish_str(dir, "demo-report.json", &json_string(&report)?)?;
    Ok(report)
}

/// Run the Puerto and two-view examples into the new output
/// directory `dest`, writing ONLY inside it (see the module docs
/// for the exact layout and the ffmpeg `not_run` degradation).
///
/// An existing destination is rejected untouched. Every
/// measurement charges `ctx`; cancellation or budget exhaustion
/// aborts before the completion marker, rolls the directory
/// back and certifies nothing. Findings (the base shot failing
/// F72, the plan's selection) are report data, not errors.
pub fn run_demo(dest: &Path, ctx: &OperationContext) -> Result<DemoReport, ProjectError> {
    ctx.check()?;
    let brief = parse_puerto_brief().map_err(|e| ProjectError::at(e.code, e.message, dest))?;
    let film = parse_two_views_film().map_err(|e| ProjectError::at(e.code, e.message, dest))?;
    let ffmpeg_present = find_program("ffmpeg").is_some();
    let claim = claim_new_dir(dest)?;
    let dir = claim.path().to_path_buf();
    let built = build_demo(&dir, dest, &brief, &film, ffmpeg_present, ctx);
    let report = match built {
        Ok(report) => report,
        Err(e) => {
            drop(claim);
            return Err(e);
        }
    };
    if let Err(e) = ctx.check() {
        drop(claim);
        return Err(e.into());
    }
    claim
        .commit(DIR_COMPLETE_MARKER)
        .map_err(|e| io_project_error(e, Some(dest)))?;
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::operation::{OPERATION_BUDGET_EXCEEDED, OPERATION_CANCELLED};
    use std::collections::BTreeMap;
    use std::sync::atomic::{AtomicU32, Ordering};

    static SEQ: AtomicU32 = AtomicU32::new(0);

    fn tmpdir(name: &str) -> PathBuf {
        let n = SEQ.fetch_add(1, Ordering::SeqCst);
        let dir =
            std::env::temp_dir().join(format!("sai053-project-{name}-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn snapshot(dir: &Path) -> BTreeMap<String, Vec<u8>> {
        let mut out = BTreeMap::new();
        for entry in fs::read_dir(dir).unwrap().flatten() {
            let path = entry.path();
            if path.is_file() {
                out.insert(
                    entry.file_name().to_string_lossy().into_owned(),
                    fs::read(&path).unwrap(),
                );
            }
        }
        out
    }

    /// The embedded copies stay valid as the checked-out examples
    /// evolve: brief, patch and film all parse and validate.
    #[test]
    fn embedded_templates_parse_and_validate() {
        parse_puerto_brief().unwrap();
        parse_two_views_film().unwrap();
        let patch: Patch = serde_json::from_str(PUERTO_NEAR_JSON).unwrap();
        assert!(matches!(patch, Patch::SetCameraEnd { .. }));
    }

    #[test]
    fn init_creates_the_declared_project() {
        let root = tmpdir("init");
        let dest = root.join("proj");
        let ctx = OperationContext::with_default_budget();
        let report = init_project(&dest, PUERTO_TEMPLATE, &ctx).unwrap();
        assert_eq!(report.schema, "saiakera.init.v1");
        assert_eq!(
            fs::read(dest.join("puerto.json")).unwrap(),
            PUERTO_JSON.as_bytes()
        );
        assert_eq!(
            fs::read(dest.join("near.json")).unwrap(),
            PUERTO_NEAR_JSON.as_bytes()
        );
        assert!(dest.join("README.md").is_file());
        assert!(dest.join(DIR_COMPLETE_MARKER).is_file());
        assert_eq!(report.files.len(), snapshot(&dest).len());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn second_init_is_rejected_without_touching_the_first_project() {
        let root = tmpdir("init-twice");
        let dest = root.join("proj");
        let ctx = OperationContext::with_default_budget();
        init_project(&dest, PUERTO_TEMPLATE, &ctx).unwrap();
        let before = snapshot(&dest);
        let err = init_project(&dest, PUERTO_TEMPLATE, &ctx).unwrap_err();
        assert_eq!(err.code, DESTINATION_EXISTS);
        assert_eq!(snapshot(&dest), before, "first project byte-intact");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn init_rejects_an_existing_file_without_touching_it() {
        let root = tmpdir("init-file");
        let dest = root.join("proj");
        fs::write(&dest, b"keep me\n").unwrap();
        let ctx = OperationContext::with_default_budget();
        let err = init_project(&dest, PUERTO_TEMPLATE, &ctx).unwrap_err();
        assert_eq!(err.code, DESTINATION_EXISTS);
        assert_eq!(fs::read(&dest).unwrap(), b"keep me\n");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn init_creates_a_nested_new_path() {
        let root = tmpdir("init-nested");
        let dest = root.join("a").join("b").join("proj");
        let ctx = OperationContext::with_default_budget();
        init_project(&dest, PUERTO_TEMPLATE, &ctx).unwrap();
        assert!(dest.join("puerto.json").is_file());
        assert!(dest.join(DIR_COMPLETE_MARKER).is_file());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn init_unknown_template_creates_nothing() {
        let root = tmpdir("init-unknown");
        let dest = root.join("proj");
        let ctx = OperationContext::with_default_budget();
        let err = init_project(&dest, "nope", &ctx).unwrap_err();
        assert_eq!(err.code, UNKNOWN_TEMPLATE);
        assert!(!dest.exists());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn cancelled_init_publishes_nothing() {
        let root = tmpdir("init-cancelled");
        let dest = root.join("proj");
        let ctx = OperationContext::with_default_budget();
        ctx.token().cancel();
        let err = init_project(&dest, PUERTO_TEMPLATE, &ctx).unwrap_err();
        assert_eq!(err.code, OPERATION_CANCELLED);
        assert!(!dest.exists(), "no partial project appears");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn tiny_budget_demo_rolls_back_the_whole_directory() {
        let root = tmpdir("demo-budget");
        let dest = root.join("out");
        let ctx = OperationContext::new(1);
        let err = run_demo(&dest, &ctx).unwrap_err();
        assert_eq!(err.code, OPERATION_BUDGET_EXCEEDED);
        assert!(!dest.exists(), "aborted demo leaves no directory behind");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn cancelled_demo_publishes_nothing() {
        let root = tmpdir("demo-cancelled");
        let dest = root.join("out");
        let ctx = OperationContext::with_default_budget();
        ctx.token().cancel();
        let err = run_demo(&dest, &ctx).unwrap_err();
        assert_eq!(err.code, OPERATION_CANCELLED);
        assert!(!dest.exists());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn demo_produces_measured_outputs_and_an_honest_guide_step() {
        let root = tmpdir("demo");
        let dest = root.join("out");
        let ctx = OperationContext::with_default_budget();
        let report = run_demo(&dest, &ctx).unwrap();
        assert_eq!(report.schema, "saiakera.demo.v1");
        for name in [
            "puerto.json",
            "near.json",
            "two-views.json",
            "puerto-inspect.json",
            "puerto-plan.json",
            "two-views-film.json",
            "demo-report.json",
            "README.md",
            DIR_COMPLETE_MARKER,
        ] {
            assert!(dest.join(name).is_file(), "{name} was written");
        }
        // The written report is the returned report.
        let written: Value =
            serde_json::from_str(&fs::read_to_string(dest.join("demo-report.json")).unwrap())
                .unwrap();
        let written_files: Vec<&str> = written["files"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|f| f.as_str())
            .collect();
        assert_eq!(written_files, report.files);
        assert_eq!(written["steps"].as_array().unwrap().len(), 4);

        let inspect_step = &report.steps[0];
        assert_eq!(inspect_step.name, "puerto_inspect");
        assert_eq!(inspect_step.status, "measured");
        assert_eq!(inspect_step.summary["passed"], false);
        assert_eq!(inspect_step.summary["first_failure_frame"], 72);

        let plan_step = &report.steps[1];
        assert_eq!(plan_step.name, "puerto_plan");
        assert_eq!(plan_step.summary["plan_status"], "proposed");
        assert_eq!(plan_step.summary["selected_end_cm"], 550);

        let film_step = &report.steps[2];
        assert_eq!(film_step.name, "two_views_film");
        assert_eq!(film_step.summary["shots"], 2);
        assert_eq!(film_step.summary["frames"], 120);
        assert!(
            film_step.summary["verdict_passed"].is_null(),
            "no rules declared, no verdict invented: {}",
            film_step.summary
        );

        let guide_step = &report.steps[3];
        assert_eq!(guide_step.name, "guide_video");
        if guide_step.status == "encoded" {
            assert!(dest.join("guide.mp4").is_file());
            assert!(dest.join("guide.manifest.json").is_file());
        } else {
            assert_eq!(guide_step.status, "not_run");
            assert_eq!(guide_step.summary["reason"], FFMPEG_NOT_FOUND);
            assert!(!dest.join("guide.mp4").exists(), "no faked video");
            let readme = fs::read_to_string(dest.join("README.md")).unwrap();
            assert!(readme.contains("NOT_RUN"), "README declares NOT_RUN");
        }
        // The shared budget was really charged and is declared.
        assert_eq!(report.operation.budget_limit, 120_000);
        assert!(report.operation.frames_charged > 0);
        assert_eq!(report.operation.frames_charged, ctx.used());
        // Nothing outside the output directory was created.
        let root_entries: Vec<String> = fs::read_dir(&root)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(root_entries, ["out"]);

        let _ = fs::remove_dir_all(&root);
    }

    // ---- SAI-214: provider plan / adopt / sync / resolve ----

    #[cfg(unix)]
    fn write_stub_pair(dir: &Path, version: &str, extra_comment: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let bin = dir.join("bin");
        fs::create_dir_all(&bin).unwrap();
        let ffmpeg = bin.join("ffmpeg");
        fs::write(
            &ffmpeg,
            format!(
                "#!/bin/sh\n# {extra_comment}\n\
                 for a in \"$@\"; do case \"$a\" in \\\n                 -version) echo \"ffmpeg version {version} Copyright test\"; exit 0;; \\\n                 -encoders) printf \"Encoders:\\n V....D libx264 stub listing\\n\"; exit 0;; \\\n                 esac; done\ncat >/dev/null; exit 0\n"
            ),
        )
        .unwrap();
        fs::set_permissions(&ffmpeg, fs::Permissions::from_mode(0o755)).unwrap();
        // Let the written inode settle before the first
        // exec (some filesystems answer ETXTBSY briefly).
        std::thread::sleep(std::time::Duration::from_millis(25));
        let ffprobe = bin.join("ffprobe");
        fs::write(
            &ffprobe,
            format!(
                "#!/bin/sh\nfor a in \"$@\"; do case \"$a\" in \\\n                 -version) echo \"ffprobe version {version} Copyright test\"; exit 0;; \\\n                 esac; done\nexit 0\n"
            ),
        )
        .unwrap();
        fs::set_permissions(&ffprobe, fs::Permissions::from_mode(0o755)).unwrap();
        bin
    }

    #[cfg(unix)]
    fn path_var(dirs: &[&Path]) -> std::ffi::OsString {
        std::env::join_paths(dirs.iter().map(|d| d.to_path_buf())).unwrap()
    }

    #[cfg(unix)]
    fn project_snapshot(dir: &Path) -> BTreeMap<String, Vec<u8>> {
        snapshot(dir)
    }

    /// SAI-214 first check, plan side: two compatible pairs
    /// in opposite PATH orders are ambiguous with no lock
    /// (plan chooses none), and planning writes nothing.
    #[cfg(unix)]
    #[test]
    fn sai214_plan_is_ambiguous_for_two_pairs_in_both_orders() {
        let root = tmpdir("sai214-plan-ambiguous");
        let dir_a = root.join("a");
        let dir_b = root.join("b");
        fs::create_dir_all(&dir_a).unwrap();
        fs::create_dir_all(&dir_b).unwrap();
        let bin_a = write_stub_pair(&dir_a, "9.9.9-a", "pair a");
        let bin_b = write_stub_pair(&dir_b, "9.9.9-b", "pair b");
        let project = root.join("project");
        fs::create_dir_all(&project).unwrap();

        for dirs in [
            &[bin_a.as_path(), bin_b.as_path()],
            &[bin_b.as_path(), bin_a.as_path()],
        ] {
            let before = project_snapshot(&project);
            let report = plan_tools_on(&project, GUIDE_TARGET, &path_var(dirs)).unwrap();
            assert_eq!(report.schema, TOOLS_PLAN_SCHEMA);
            assert!(report.read_only && !report.network && !report.executed_project_code);
            assert_eq!(report.status, "ambiguous", "{}", report.detail);
            assert_eq!(report.reason.as_deref(), Some(AMBIGUOUS_PAIR));
            assert!(report.ambiguous);
            assert_eq!(report.selected_candidate_index, None, "plan chooses none");
            assert_eq!(report.counters.candidates_seen, 2);
            assert_eq!(report.counters.compatible, 2);
            assert_eq!(report.counters.rejected, 0);
            assert_eq!(report.counters.distinct_compatible_pairs, 2);
            for candidate in &report.candidates {
                assert!(candidate.compatible);
                assert!(candidate.size_bytes.unwrap() > 0);
                assert_eq!(candidate.blake3_hex.as_ref().unwrap().len(), 64);
                assert_eq!(candidate.license, "unknown");
                assert_eq!(candidate.ownership, "user");
                assert_eq!(candidate.origin, "user-local");
                assert!(
                    candidate.impact.contains("unselected"),
                    "{}",
                    candidate.impact
                );
                assert!(candidate.pair_digest.is_some());
            }
            assert_ne!(
                report.candidates[0].pair_digest, report.candidates[1].pair_digest,
                "the two pairs are distinct content"
            );
            assert_eq!(project_snapshot(&project), before, "plan is read-only");
        }
        let _ = fs::remove_dir_all(&root);
    }

    /// SAI-214 first check, lock side: after explicitly
    /// pinning pair A, resolution and sync select A in both
    /// PATH orders; the lock holds no local path; sync
    /// passes offline without resolving another version.
    #[cfg(unix)]
    #[test]
    fn sai214_adopt_pins_one_pair_across_path_orders() {
        let root = tmpdir("sai214-adopt");
        let dir_a = root.join("a");
        let dir_b = root.join("b");
        fs::create_dir_all(&dir_a).unwrap();
        fs::create_dir_all(&dir_b).unwrap();
        let bin_a = write_stub_pair(&dir_a, "9.9.9-a", "pair a");
        let bin_b = write_stub_pair(&dir_b, "9.9.9-b", "pair b");
        let project = root.join("project");
        fs::create_dir_all(&project).unwrap();

        let ffmpeg_a = bin_a.join("ffmpeg");
        let report = adopt_provider(&AdoptRequest {
            project_dir: project.clone(),
            target: GUIDE_TARGET.to_string(),
            ffmpeg: ffmpeg_a.clone(),
            ffprobe: None,
            origin: None,
            artifact_digest: None,
        })
        .unwrap();
        assert_eq!(report.schema, TOOLS_ADOPT_SCHEMA);
        assert_eq!(report.verifier_status, "verified");
        assert_eq!(
            report.components.len(),
            2,
            "ffmpeg + verified ffprobe sibling"
        );
        assert!(
            !report.provenance.restorable,
            "observed-only is non-restorable"
        );
        assert_eq!(
            report.provenance.non_restorable_reason.as_deref(),
            Some(OBSERVED_ONLY_NO_TRUSTED_ARTIFACT)
        );
        let lock_text = fs::read_to_string(project.join(TOOLS_LOCK_FILE)).unwrap();
        assert!(
            !lock_text.contains(&dir_a.display().to_string()),
            "local paths stay local: lock holds no host path\n{lock_text}"
        );
        assert!(
            !lock_text.contains("bin/ffmpeg"),
            "no executable path in lock"
        );

        let (_, digest_a) = file_identity_digest(&ffmpeg_a).unwrap();
        for dirs in [
            &[bin_a.as_path(), bin_b.as_path()],
            &[bin_b.as_path(), bin_a.as_path()],
        ] {
            let resolution = resolve_locked_provider_on(&project, GUIDE_TARGET, &path_var(dirs))
                .unwrap()
                .expect("locked pair resolves");
            let (_, resolved_digest) = file_identity_digest(resolution.provider.path()).unwrap();
            assert_eq!(
                resolved_digest, digest_a,
                "selected pair is A in either order"
            );
            assert_eq!(resolution.target.pair_digest, report.pair_digest);
            assert_eq!(resolution.lock_digest, report.lock_digest);
            assert!(resolution.verifier.is_some());

            let sync = sync_tools_locked_on(&project, GUIDE_TARGET, &path_var(dirs)).unwrap();
            assert_eq!(sync.status, "locked_ok");
            assert!(!sync.network && !sync.resolved_other_version && sync.locked);
            assert_eq!(sync.pair_digest, report.pair_digest);
        }

        // Plan now names the locked selection in both orders.
        for dirs in [
            &[bin_a.as_path(), bin_b.as_path()],
            &[bin_b.as_path(), bin_a.as_path()],
        ] {
            let plan = plan_tools_on(&project, GUIDE_TARGET, &path_var(dirs)).unwrap();
            assert_eq!(plan.status, "locked_selected");
            assert_eq!(
                plan.selected_pair_digest.as_deref(),
                Some(report.pair_digest.as_str())
            );
            assert!(plan.lock_present);
        }
        let _ = fs::remove_dir_all(&root);
    }

    /// SAI-214 AC3 negative controls: missing, changed and
    /// wrong-platform sync failures carry distinct codes and
    /// next actions, and every failure leaves the project
    /// files byte-intact.
    #[cfg(unix)]
    #[test]
    fn sai214_sync_missing_changed_and_wrong_platform_are_distinct() {
        let root = tmpdir("sai214-sync-failures");
        let dir_a = root.join("a");
        fs::create_dir_all(&dir_a).unwrap();
        let bin_a = write_stub_pair(&dir_a, "9.9.9-a", "pair a");
        let project = root.join("project");
        fs::create_dir_all(&project).unwrap();
        adopt_provider(&AdoptRequest {
            project_dir: project.clone(),
            target: GUIDE_TARGET.to_string(),
            ffmpeg: bin_a.join("ffmpeg"),
            ffprobe: None,
            origin: None,
            artifact_digest: None,
        })
        .unwrap();

        // Missing: PATH with no candidate at all.
        let empty = root.join("empty");
        fs::create_dir_all(&empty).unwrap();
        let before = project_snapshot(&project);
        let err = sync_tools_locked_on(&project, GUIDE_TARGET, &path_var(&[&empty])).unwrap_err();
        assert_eq!(err.code, LOCKED_PROVIDER_MISSING, "{err}");
        assert!(err.message.contains("missing"), "{err}");
        assert!(err.message.contains("Next action"), "{err}");
        assert_eq!(
            project_snapshot(&project),
            before,
            "failure leaves files intact"
        );

        // Changed: same version line, different bytes.
        let dir_a2 = root.join("a2");
        fs::create_dir_all(&dir_a2).unwrap();
        let bin_a2 = write_stub_pair(&dir_a2, "9.9.9-a", "pair a, replaced bytes");
        let err = sync_tools_locked_on(&project, GUIDE_TARGET, &path_var(&[&bin_a2])).unwrap_err();
        assert_eq!(err.code, LOCKED_PROVIDER_CHANGED, "{err}");
        assert!(err.message.contains("changed"), "{err}");
        assert!(err.message.contains("tools adopt"), "{err}");
        assert_eq!(project_snapshot(&project), before);

        // Wrong platform: hand-edited lock platform.
        let lock_path = project.join(TOOLS_LOCK_FILE);
        let mut lock: Value =
            serde_json::from_str(&fs::read_to_string(&lock_path).unwrap()).unwrap();
        lock["targets"][0]["platform"] = json!("aarch64-apple-darwin");
        fs::write(&lock_path, serde_json::to_string_pretty(&lock).unwrap()).unwrap();
        let before_platform = project_snapshot(&project);
        let err = sync_tools_locked_on(&project, GUIDE_TARGET, &path_var(&[&bin_a])).unwrap_err();
        assert_eq!(err.code, LOCKED_PLATFORM_MISMATCH, "{err}");
        assert!(err.message.contains("wrong_platform"), "{err}");
        assert_eq!(project_snapshot(&project), before_platform);
        let plan = plan_tools_on(&project, GUIDE_TARGET, &path_var(&[&bin_a])).unwrap();
        assert_eq!(plan.status, "locked_mismatch");
        assert_eq!(plan.reason.as_deref(), Some("wrong_platform"));
        assert_eq!(plan.selected_candidate_index, None);
        let _ = fs::remove_dir_all(&root);
    }

    /// SAI-214 AC1 negative controls: execution directives
    /// and credentials in the data-only file are rejected
    /// with stable reasons and no candidate is probed; an
    /// incompatible requested profile is a distinct status.
    #[cfg(unix)]
    #[test]
    fn sai214_plan_rejects_directives_credentials_and_incompatible_profiles() {
        let root = tmpdir("sai214-plan-rejects");
        let dir_a = root.join("a");
        fs::create_dir_all(&dir_a).unwrap();
        let bin_a = write_stub_pair(&dir_a, "9.9.9-a", "pair a");
        let project = root.join("project");
        fs::create_dir_all(&project).unwrap();
        let requirements = project.join(TOOLS_REQUIREMENTS_FILE);

        fs::write(
            &requirements,
            format!(
                "{{\"schema\":\"{TOOLS_REQUIREMENTS_SCHEMA}\",\"targets\":{{\"guide.mp4\":{{\"command\":\"curl https://example.invalid/x\"}}}}}}"
            ),
        )
        .unwrap();
        let plan = plan_tools_on(&project, GUIDE_TARGET, &path_var(&[&bin_a])).unwrap();
        assert_eq!(plan.status, "requirement_rejected");
        assert_eq!(plan.requirement_reason, Some(UNTRUSTED_EXECUTION_DIRECTIVE));
        assert!(
            plan.candidates.is_empty(),
            "no candidate probed under a rejected file"
        );
        assert!(plan.executed_project_code == false);

        fs::write(
            &requirements,
            format!(
                "{{\"schema\":\"{TOOLS_REQUIREMENTS_SCHEMA}\",\"targets\":{{\"guide.mp4\":{{\"token\":\"s3cr3t\"}}}}}}"
            ),
        )
        .unwrap();
        let plan = plan_tools_on(&project, GUIDE_TARGET, &path_var(&[&bin_a])).unwrap();
        assert_eq!(plan.status, "requirement_rejected");
        assert_eq!(plan.requirement_reason, Some(CREDENTIAL_IN_PROJECT_FILE));

        fs::write(
            &requirements,
            format!(
                "{{\"schema\":\"{TOOLS_REQUIREMENTS_SCHEMA}\",\"targets\":{{\"guide.mp4\":{{\"crf\":28}}}}}}"
            ),
        )
        .unwrap();
        let plan = plan_tools_on(&project, GUIDE_TARGET, &path_var(&[&bin_a])).unwrap();
        assert_eq!(plan.status, "incompatible_target");
        assert_eq!(plan.reason.as_deref(), Some(TOOLS_INCOMPATIBLE_TARGET));
        assert_eq!(plan.selected_candidate_index, None);
        let _ = fs::remove_dir_all(&root);
    }

    /// SAI-214 AC2 negative controls: a provider that fails
    /// the bounded probe cannot be adopted and never creates
    /// or rewrites a lock; a managed origin without a
    /// trusted artifact digest is refused, with one it is
    /// the only restorable shape.
    #[cfg(unix)]
    #[test]
    fn sai214_adopt_rejects_failed_providers_and_preserves_the_lock() {
        use std::os::unix::fs::PermissionsExt;
        let root = tmpdir("sai214-adopt-rejects");
        let bad_dir = root.join("bad");
        fs::create_dir_all(&bad_dir).unwrap();
        let bad = bad_dir.join("ffmpeg");
        fs::write(
            &bad,
            "#!/bin/sh\necho \"ffmpeg version 9.9.9-bad Copyright\"; exit 7\n",
        )
        .unwrap();
        fs::set_permissions(&bad, fs::Permissions::from_mode(0o755)).unwrap();
        let project = root.join("project");
        fs::create_dir_all(&project).unwrap();

        let err = adopt_provider(&AdoptRequest {
            project_dir: project.clone(),
            target: GUIDE_TARGET.to_string(),
            ffmpeg: bad.clone(),
            ffprobe: None,
            origin: None,
            artifact_digest: None,
        })
        .unwrap_err();
        assert_eq!(err.code, TOOLS_ADOPT_REJECTED, "{err}");
        assert!(err.message.contains("provider_exit_failed"), "{err}");
        assert!(!project.join(TOOLS_LOCK_FILE).exists(), "no lock created");

        let dir_a = root.join("a");
        fs::create_dir_all(&dir_a).unwrap();
        let bin_a = write_stub_pair(&dir_a, "9.9.9-a", "pair a");
        adopt_provider(&AdoptRequest {
            project_dir: project.clone(),
            target: GUIDE_TARGET.to_string(),
            ffmpeg: bin_a.join("ffmpeg"),
            ffprobe: None,
            origin: Some("managed".to_string()),
            artifact_digest: None,
        })
        .expect_err("managed without artifact digest is refused");
        let managed = adopt_provider(&AdoptRequest {
            project_dir: project.clone(),
            target: GUIDE_TARGET.to_string(),
            ffmpeg: bin_a.join("ffmpeg"),
            ffprobe: None,
            origin: Some("managed".to_string()),
            artifact_digest: Some("e".repeat(64)),
        })
        .unwrap();
        assert!(managed.provenance.restorable);
        assert_eq!(managed.provenance.origin, "managed");

        let before = fs::read(project.join(TOOLS_LOCK_FILE)).unwrap();
        let err = adopt_provider(&AdoptRequest {
            project_dir: project.clone(),
            target: GUIDE_TARGET.to_string(),
            ffmpeg: bad,
            ffprobe: None,
            origin: None,
            artifact_digest: None,
        })
        .unwrap_err();
        assert_eq!(err.code, TOOLS_ADOPT_REJECTED);
        assert_eq!(
            fs::read(project.join(TOOLS_LOCK_FILE)).unwrap(),
            before,
            "rejected re-adoption leaves the lock byte-intact"
        );
        let _ = fs::remove_dir_all(&root);
    }

    /// SAI-214: a tampered lock (pair digest no longer
    /// matching its components) is invalid, sync refuses it
    /// with its own code, and the file is left untouched.
    #[cfg(unix)]
    #[test]
    fn sai214_tampered_lock_is_invalid_and_untouched() {
        let root = tmpdir("sai214-tampered");
        let dir_a = root.join("a");
        fs::create_dir_all(&dir_a).unwrap();
        let bin_a = write_stub_pair(&dir_a, "9.9.9-a", "pair a");
        let project = root.join("project");
        fs::create_dir_all(&project).unwrap();
        adopt_provider(&AdoptRequest {
            project_dir: project.clone(),
            target: GUIDE_TARGET.to_string(),
            ffmpeg: bin_a.join("ffmpeg"),
            ffprobe: None,
            origin: None,
            artifact_digest: None,
        })
        .unwrap();
        let lock_path = project.join(TOOLS_LOCK_FILE);
        let mut lock: Value =
            serde_json::from_str(&fs::read_to_string(&lock_path).unwrap()).unwrap();
        let original = lock["targets"][0]["pair_digest"]
            .as_str()
            .unwrap()
            .to_string();
        let flipped = format!(
            "{}{}",
            if original.starts_with('a') { "b" } else { "a" },
            &original[1..]
        );
        lock["targets"][0]["pair_digest"] = json!(flipped);
        fs::write(&lock_path, serde_json::to_string_pretty(&lock).unwrap()).unwrap();
        let before = fs::read(&lock_path).unwrap();
        let err = sync_tools_locked_on(&project, GUIDE_TARGET, &path_var(&[&bin_a])).unwrap_err();
        assert_eq!(err.code, TOOLS_LOCK_INVALID, "{err}");
        assert_eq!(fs::read(&lock_path).unwrap(), before);
        let plan = plan_tools_on(&project, GUIDE_TARGET, &path_var(&[&bin_a])).unwrap();
        assert_eq!(plan.status, "lock_invalid");
        assert_eq!(plan.selected_candidate_index, None);
        let _ = fs::remove_dir_all(&root);
    }

    /// SAI-217: a retirement pin scan reports a managed
    /// project's bundle/pair/lock fingerprint, an empty
    /// project as reachable with no pin, and a missing
    /// project or invalid lock as unreachable (never a
    /// guessed pin), writing nothing.
    #[cfg(unix)]
    #[test]
    fn sai217_scan_provider_pin_managed_empty_missing_and_invalid() {
        let root = tmpdir("sai217-pin-scan");
        let dir_a = root.join("a");
        fs::create_dir_all(&dir_a).unwrap();
        let bin_a = write_stub_pair(&dir_a, "9.9.9-a", "pair a");
        let project = root.join("project");
        fs::create_dir_all(&project).unwrap();

        // No lock yet: reachable, no pin.
        let empty = scan_provider_pin(&project, GUIDE_TARGET);
        assert!(empty.reachable && empty.origin.is_none() && empty.bundle_digest.is_none());

        // Missing project: unreachable with a reason.
        let missing = scan_provider_pin(&root.join("nowhere"), GUIDE_TARGET);
        assert!(!missing.reachable && missing.unreachable_reason.is_some());

        // Managed adoption: the scan names bundle, pair, lock.
        let artifact = "e".repeat(64);
        let report = adopt_provider(&AdoptRequest {
            project_dir: project.clone(),
            target: GUIDE_TARGET.to_string(),
            ffmpeg: bin_a.join("ffmpeg"),
            ffprobe: None,
            origin: Some("managed".to_string()),
            artifact_digest: Some(artifact.clone()),
        })
        .unwrap();
        let before = fs::read(project.join(TOOLS_LOCK_FILE)).unwrap();
        let scan = scan_provider_pin(&project, GUIDE_TARGET);
        assert!(scan.reachable && scan.unreachable_reason.is_none());
        assert_eq!(scan.origin.as_deref(), Some("managed"));
        assert_eq!(scan.bundle_digest.as_deref(), Some(artifact.as_str()));
        assert_eq!(
            scan.pair_digest.as_deref(),
            Some(report.pair_digest.as_str())
        );
        assert_eq!(
            scan.lock_digest.as_deref(),
            Some(report.lock_digest.as_str())
        );
        assert_eq!(fs::read(project.join(TOOLS_LOCK_FILE)).unwrap(), before);

        // Corrupt lock: unreachable, file untouched.
        fs::write(project.join(TOOLS_LOCK_FILE), "{corrupt").unwrap();
        let corrupt = fs::read(project.join(TOOLS_LOCK_FILE)).unwrap();
        let scan = scan_provider_pin(&project, GUIDE_TARGET);
        assert!(!scan.reachable && scan.unreachable_reason.is_some());
        assert_eq!(fs::read(project.join(TOOLS_LOCK_FILE)).unwrap(), corrupt);
        let _ = fs::remove_dir_all(&root);
    }
}
