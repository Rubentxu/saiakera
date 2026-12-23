//! Shared verified ComfyUI model store (SAI-233, key P04
//! of Media 2026-12-23 v2; `doc-010` / `decision-009`).
//!
//! One immutable, digest-verified model file is stored
//! once under the private ComfyUI cache (SAI-232) at
//! `models/shared/<role>/<blake3>/<filename>` and reused
//! by every compatible runtime profile through a
//! generated `extra_model_paths.yaml` — ComfyUI's
//! supported route for additional model directories —
//! never by copying bytes per profile. User-owned
//! external models are registered read-only: the file
//! stays where the user put it (hashed in place, never
//! moved, copied or deleted) and profiles reference its
//! directory the same way.
//!
//! The on-disk transaction mirrors the managed stores
//! (SAI-215/SAI-232) step for step: the shared per-cache
//! lock ([`crate::guide::managed_acquire_cache_lock`],
//! `install.lock`), private staging under the store,
//! integrity verification before publication, then an
//! atomic rename of the verified partial to its
//! immutable blob path, the index document and a
//! history receipt, each synced before the next.
//! Downloads are bounded by an explicit byte budget and
//! resumable after interruption: a partial under
//! `models/downloads/<blake3>.part` (bound to its
//! descriptor by a sidecar) is kept only while
//! incomplete, continued on the next run, and never
//! published until size and Blake3 match the pinned
//! descriptor. Sources are local fixture files and
//! loopback HTTP (with `Range` resume); real HTTPS is
//! refused honestly — the std-only client has no TLS,
//! exactly like the SAI-215 loopback fixture route.
//!
//! Garbage collection follows SAI-217 fail-closed
//! semantics over model references: profile bindings,
//! project pin files (`saiakera-models.json` in a
//! registered project), live ComfyUI job leases and
//! external ownership all retain; unknown or
//! unreachable references retain everything they might
//! cover. The dry-run plan writes nothing; apply
//! re-derives it under the cache lock and deletes only
//! managed blobs classified removable. External files
//! are never in the removable set.
//!
//! Licenses are caller-declared per model and recorded
//! in the index (the SD1.5 checkpoint pins CreativeML
//! OpenRAIL-M, [`SD15_MODEL_LICENSE`]); acceptance is
//! explicit and required before any fetch or
//! registration. Reports carry digests, sizes and
//! licenses — never credentials (sources with userinfo
//! are refused) and never external host paths.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Instant;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::jobs::{JobError, MaintenanceGrant, PERMISSION_DENIED};

/// Schema of the on-disk model index document.
pub const MODEL_INDEX_SCHEMA: &str = "saiakera.model-index.v1";
/// Schema of the on-disk per-profile binding document.
pub const MODEL_PROFILE_SCHEMA: &str = "saiakera.model-profile.v1";
/// Schema of the optional per-project model pin file
/// (`saiakera-models.json` inside a registered project).
pub const MODEL_PINS_SCHEMA: &str = "saiakera.model-pins.v1";
/// Schema of the download plan report.
pub const MODEL_DOWNLOAD_PLAN_SCHEMA: &str = "saiakera.model-download-plan.v1";
/// Schema of the download receipt.
pub const MODEL_DOWNLOAD_RECEIPT_SCHEMA: &str = "saiakera.model-download-receipt.v1";
/// Schema of the external registration receipt.
pub const MODEL_EXTERNAL_RECEIPT_SCHEMA: &str = "saiakera.model-external-receipt.v1";
/// Schema of the profile bind/unbind receipt.
pub const MODEL_BIND_RECEIPT_SCHEMA: &str = "saiakera.model-bind-receipt.v1";
/// Schema of the mapping (YAML write) receipt.
pub const MODEL_MAPPING_RECEIPT_SCHEMA: &str = "saiakera.model-mapping-receipt.v1";
/// Schema of the read-only store status report.
pub const MODEL_STATUS_SCHEMA: &str = "saiakera.model-status.v1";
/// Schema of the GC dry-run plan.
pub const MODEL_GC_PLAN_SCHEMA: &str = "saiakera.model-gc-plan.v1";
/// Schema of the GC apply report.
pub const MODEL_GC_SCHEMA: &str = "saiakera.model-gc.v1";
/// Schema of the store history document.
pub const MODEL_HISTORY_SCHEMA: &str = "saiakera.model-history.v1";
/// Schema of the partial-download sidecar.
const MODEL_PARTIAL_SCHEMA: &str = "saiakera.model-partial.v1";
/// License pinned for the approved SD1.5 checkpoint
/// (the SAI-232 minimal profile), recorded per model
/// at download/registration time, never invented from
/// upstream output.
pub const SD15_MODEL_LICENSE: &str = "CreativeML OpenRAIL-M";
/// Origin token: bytes owned by the managed store.
pub const MODEL_ORIGIN_MANAGED: &str = "managed";
/// Origin token: user-owned file outside the store,
/// referenced read-only.
pub const MODEL_ORIGIN_EXTERNAL: &str = "external";
/// Source kind: an approved local fixture file.
pub const MODEL_SOURCE_LOCAL_FILE: &str = "local-file";
/// Source kind: a loopback HTTP fixture with Range
/// resume.
pub const MODEL_SOURCE_LOOPBACK_HTTP: &str = "loopback-http";
/// Model roles ComfyUI can consume through
/// `extra_model_paths.yaml`, in declaration order.
pub const SUPPORTED_MODEL_ROLES: [&str; 7] = [
    "checkpoints",
    "loras",
    "vae",
    "clip",
    "unet",
    "controlnet",
    "embeddings",
];
/// Stable code: the request itself is malformed.
pub const MODEL_INVALID_REQUEST: &str = "comfy_model_invalid_request";
/// Stable code: bytes do not match the pinned digest
/// (or pinned size); nothing was published.
pub const MODEL_DIGEST_MISMATCH: &str = "comfy_model_digest_mismatch";
/// Stable code: the declared role contradicts the
/// registered role of a digest.
pub const MODEL_ROLE_MISMATCH: &str = "comfy_model_role_mismatch";
/// Stable code: the digest, profile or pin is not
/// registered in the store.
pub const MODEL_NOT_FOUND: &str = "comfy_model_not_found";
/// Stable code: a conflicting registration already
/// owns the digest (different role, filename or
/// origin).
pub const MODEL_CONFLICT: &str = "comfy_model_conflict";
/// Stable code: license acceptance was not declared;
/// nothing was fetched or registered.
pub const MODEL_LICENSE_NOT_ACCEPTED: &str = "comfy_model_license_not_accepted";
/// Stable code: the source ended or stopped before
/// the pinned total; the bounded partial is retained
/// for resume and nothing was published.
pub const MODEL_DOWNLOAD_INTERRUPTED: &str = "comfy_model_download_interrupted";
/// Stable code: the source could not be read or
/// served the request.
pub const MODEL_DOWNLOAD_FAILED: &str = "comfy_model_download_failed";
/// Stable code: the source is not an approved local
/// file or loopback HTTP origin (real HTTPS included).
pub const MODEL_SOURCE_NOT_APPROVED: &str = "comfy_model_source_not_approved";
/// Stable code: the declared size or the streamed
/// bytes exceed the byte budget.
pub const MODEL_BUDGET_EXCEEDED: &str = "comfy_model_budget_exceeded";
/// Stable code: the presented plan digest no longer
/// matches the re-derived plan.
pub const MODEL_STALE_PLAN: &str = "comfy_model_stale_plan";
/// Stable code: an external file changed since it was
/// registered under a digest.
pub const MODEL_EXTERNAL_CHANGED: &str = "comfy_model_external_changed";
/// Stable code: a store document does not verify;
/// refusing to guess from a torn store.
pub const MODEL_STORE_INVALID: &str = "comfy_model_store_invalid";
/// Maximum size of a store document read from disk.
pub const MODEL_DOCUMENT_MAX_BYTES: u64 = 16 * 1024 * 1024;
/// Read chunk for streaming hashes and downloads.
const STREAM_CHUNK_BYTES: usize = 64 * 1024;

fn model_err(code: &'static str, message: impl Into<String>) -> JobError {
    JobError {
        code,
        message: message.into(),
        path: None,
    }
}

fn invalid(message: impl Into<String>) -> JobError {
    model_err(MODEL_INVALID_REQUEST, message)
}

fn io_failed(message: String) -> JobError {
    model_err(MODEL_DOWNLOAD_FAILED, message)
}

fn store_invalid(message: String) -> JobError {
    model_err(MODEL_STORE_INVALID, message)
}

fn grant_denied(e: JobError) -> JobError {
    JobError {
        code: PERMISSION_DENIED,
        message: e.message,
        path: None,
    }
}

fn valid_blake3_hex(text: &str) -> bool {
    text.len() == 64
        && text
            .chars()
            .all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c))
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
    blake3::hash(canonical_string(value).as_bytes())
        .to_hex()
        .to_string()
}

/// Streams one file through Blake3 and returns
/// `(size, digest)`; checkpoint-sized files included.
fn hashed_file(path: &Path) -> Result<(u64, String), JobError> {
    let mut file = fs::File::open(path)
        .map_err(|e| io_failed(format!("cannot open {}: {e}", path.display())))?;
    let mut hasher = blake3::Hasher::new();
    let mut total: u64 = 0;
    let mut buf = vec![0u8; 1024 * 1024];
    loop {
        let n = file
            .read(&mut buf)
            .map_err(|e| io_failed(format!("cannot read {}: {e}", path.display())))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        total += n as u64;
    }
    Ok((total, hasher.finalize().to_hex().to_string()))
}

fn validate_filename(name: &str) -> Result<(), JobError> {
    if name.is_empty() || name.len() > 255 {
        return Err(invalid("a model filename must be 1..=255 bytes"));
    }
    if name == "." || name == ".." || name.contains('/') || name.contains('\\') {
        return Err(invalid(format!(
            "model filename `{name}` must be a single file name, never a path"
        )));
    }
    if name.chars().any(|c| c.is_control()) || name.trim() != name {
        return Err(invalid(format!(
            "model filename `{name}` contains control or edge whitespace"
        )));
    }
    Ok(())
}

fn validate_profile_id(profile_id: &str) -> Result<(), JobError> {
    let ok = !profile_id.is_empty()
        && profile_id.len() <= 64
        && profile_id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
        && profile_id
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphanumeric())
        && !profile_id.contains("..");
    if !ok {
        return Err(invalid(format!(
            "profile id `{profile_id}` must be 1..=64 chars of [A-Za-z0-9._-], start alphanumeric and contain no `..`"
        )));
    }
    Ok(())
}

fn validate_role(role: &str) -> Result<(), JobError> {
    if SUPPORTED_MODEL_ROLES.contains(&role) {
        Ok(())
    } else {
        Err(invalid(format!(
            "model role `{role}` is not supported (expected one of {})",
            SUPPORTED_MODEL_ROLES.join("|")
        )))
    }
}

fn validate_license(license: &str) -> Result<(), JobError> {
    if license.trim().is_empty()
        || license.chars().count() > 256
        || license.chars().any(|c| c.is_control())
    {
        return Err(invalid(
            "a model license must be declared explicitly (1..=256 chars, no control characters)",
        ));
    }
    Ok(())
}

/// One approved model source, pinned verbatim in the
/// descriptor a plan digest binds: a local fixture
/// file ([`MODEL_SOURCE_LOCAL_FILE`], location is the
/// path text) or a loopback HTTP origin
/// ([`MODEL_SOURCE_LOOPBACK_HTTP`], location is the
/// URL). Nothing outside the declared source is ever
/// fetched; userinfo (credentials) in an authority is
/// refused so reports never carry secrets.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ModelSource {
    /// `local-file` or `loopback-http`.
    pub kind: String,
    /// Path text (local file) or loopback URL (HTTP).
    pub location: String,
}

/// The pinned identity of one model artifact: content
/// digest, filename, compatible role, optional pinned
/// size, declared license with explicit acceptance,
/// and the single approved source. Downloads publish
/// only bytes matching the digest (and size, when
/// pinned).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ModelDescriptor {
    /// Single-component filename inside the role tree.
    pub filename: String,
    /// Compatible ComfyUI role (see
    /// [`SUPPORTED_MODEL_ROLES`]).
    pub role: String,
    /// Pinned Blake3 of the exact bytes (64 lowercase
    /// hex); always required, always re-verified.
    pub expected_blake3: String,
    /// Exact byte size when pinned; re-verified.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_size_bytes: Option<u64>,
    /// License declared by the caller for this model
    /// (for example CreativeML OpenRAIL-M for SD1.5).
    pub license: String,
    /// Explicit license acceptance; downloads and
    /// registrations refuse before any fetch without it.
    pub license_accepted: bool,
    /// The single approved source.
    pub source: ModelSource,
}

/// The approved SD1.5 checkpoint descriptor (SAI-232
/// minimal profile pin): filename, size and Blake3
/// are the SAI-232 pinned values, the license is
/// CreativeML OpenRAIL-M. The source stays
/// caller-supplied (a local fixture or loopback
/// origin in this increment; real HTTPS is refused).
pub fn sd15_checkpoint_descriptor(source: ModelSource) -> ModelDescriptor {
    ModelDescriptor {
        filename: crate::media_install::MINIMAL_CHECKPOINT_NAME.to_string(),
        role: "checkpoints".to_string(),
        expected_blake3: "2da04f4a2d5a205c9422c871eca1e93670e843d48752b4d35ab782d002e5dcae"
            .to_string(),
        expected_size_bytes: Some(crate::media_install::MINIMAL_CHECKPOINT_SIZE_BYTES),
        license: SD15_MODEL_LICENSE.to_string(),
        license_accepted: true,
        source,
    }
}

/// One bounded model download request. The plan
/// digest binds every field except the simulated
/// interruption seam.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModelDownloadRequest {
    /// Private ComfyUI store root the model joins (the
    /// SAI-232 cache root; models live under `models/`).
    pub cache_dir: PathBuf,
    /// Pinned model descriptor.
    pub model: ModelDescriptor,
    /// Download budget in bytes for this artifact
    /// (declared size and streamed bytes included);
    /// zero is refused as unbudgeted.
    pub download_budget_bytes: u64,
    /// Simulated interruption seam (tests only): stop
    /// after this many bytes written this run, as an
    /// interrupted download would, retaining the
    /// partial. The CLI never sets it.
    pub interrupt_after_bytes: Option<u64>,
}

/// A parsed loopback HTTP source.
#[derive(Clone, Debug, PartialEq, Eq)]
struct LoopbackUrl {
    authority: String,
    host: String,
    port: u16,
    path: String,
}

fn parse_loopback_url(location: &str) -> Result<LoopbackUrl, JobError> {
    let not_approved = |detail: String| model_err(MODEL_SOURCE_NOT_APPROVED, detail);
    if location.chars().any(|c| c.is_control() || c == ' ') || location.contains('#') {
        return Err(not_approved(format!(
            "source `{location}` is not a plain loopback HTTP URL"
        )));
    }
    let rest = location.strip_prefix("http://").ok_or_else(|| {
        not_approved(format!(
            "source `{location}` is not http:// loopback; this increment approves only local files and loopback http:// fixtures (real https sources are NOT_RUN)"
        ))
    })?;
    let (authority, path) = match rest.split_once('/') {
        Some((authority, tail)) => (authority.to_string(), format!("/{tail}")),
        None => (rest.to_string(), "/".to_string()),
    };
    if authority.contains('@') {
        return Err(not_approved(
            "a source authority must not carry credentials (userinfo is refused so reports never carry secrets)"
                .to_string(),
        ));
    }
    let (host, port) = match authority.split_once(':') {
        Some((host, port_text)) => {
            let port: u16 = port_text.parse().map_err(|_| {
                not_approved(format!("source `{location}` carries an invalid port"))
            })?;
            (host.to_string(), port)
        }
        None => (authority.to_string(), 80),
    };
    if host != "127.0.0.1" && host != "localhost" {
        return Err(not_approved(format!(
            "source host `{host}` is not an approved loopback fixture origin; refusing to connect"
        )));
    }
    Ok(LoopbackUrl {
        authority,
        host,
        port,
        path,
    })
}

fn validate_source(source: &ModelSource) -> Result<(), JobError> {
    match source.kind.as_str() {
        MODEL_SOURCE_LOCAL_FILE => {
            if source.location.is_empty() || source.location.chars().any(|c| c.is_control()) {
                return Err(invalid(
                    "a local-file source location must be a non-empty path without control characters",
                ));
            }
            Ok(())
        }
        MODEL_SOURCE_LOOPBACK_HTTP => {
            parse_loopback_url(&source.location)?;
            Ok(())
        }
        other => Err(invalid(format!(
            "model source kind `{other}` is not supported (local-file|loopback-http)"
        ))),
    }
}

fn validate_descriptor(model: &ModelDescriptor) -> Result<(), JobError> {
    validate_filename(&model.filename)?;
    validate_role(&model.role)?;
    if !valid_blake3_hex(&model.expected_blake3) {
        return Err(invalid(format!(
            "expected blake3 `{}` is not 64 lowercase hex chars",
            model.expected_blake3
        )));
    }
    if model.expected_size_bytes == Some(0) {
        return Err(invalid("a pinned expected size must be nonzero"));
    }
    validate_license(&model.license)?;
    validate_source(&model.source)
}

fn validate_download_request(request: &ModelDownloadRequest) -> Result<(), JobError> {
    if request.cache_dir.as_os_str().is_empty() {
        return Err(invalid("the target cache directory must not be empty"));
    }
    validate_descriptor(&request.model)?;
    if request.download_budget_bytes == 0 {
        return Err(invalid(
            "the download budget must be explicit and nonzero; an unbudgeted download is refused",
        ));
    }
    if let Some(expected) = request.model.expected_size_bytes
        && expected > request.download_budget_bytes
    {
        return Err(invalid(format!(
            "the pinned size alone declares {expected} bytes, over the {} byte download budget; raise the budget explicitly in a new plan",
            request.download_budget_bytes
        )));
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Store layout and documents (index, profiles, history).
// ---------------------------------------------------------------------------

fn models_root(cache_dir: &Path) -> PathBuf {
    cache_dir.join("models")
}

fn shared_root(cache_dir: &Path) -> PathBuf {
    models_root(cache_dir).join("shared")
}

fn downloads_root(cache_dir: &Path) -> PathBuf {
    models_root(cache_dir).join("downloads")
}

fn profiles_root(cache_dir: &Path) -> PathBuf {
    models_root(cache_dir).join("profiles")
}

fn index_path(cache_dir: &Path) -> PathBuf {
    models_root(cache_dir).join("index.json")
}

fn history_path(cache_dir: &Path) -> PathBuf {
    models_root(cache_dir).join("history.json")
}

fn blob_path(cache_dir: &Path, role: &str, blake3: &str, filename: &str) -> PathBuf {
    shared_root(cache_dir)
        .join(role)
        .join(blake3)
        .join(filename)
}

fn partial_path(cache_dir: &Path, blake3: &str) -> PathBuf {
    downloads_root(cache_dir).join(format!("{blake3}.part"))
}

fn partial_meta_path(cache_dir: &Path, blake3: &str) -> PathBuf {
    downloads_root(cache_dir).join(format!("{blake3}.part.json"))
}

fn ensure_models_dirs(cache_dir: &Path) -> Result<(), JobError> {
    for dir in [
        models_root(cache_dir),
        shared_root(cache_dir),
        downloads_root(cache_dir),
        profiles_root(cache_dir),
    ] {
        fs::create_dir_all(&dir).map_err(|e| {
            io_failed(format!(
                "cannot create the model store {}: {e}",
                dir.display()
            ))
        })?;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let _ = fs::set_permissions(models_root(cache_dir), fs::Permissions::from_mode(0o700));
    }
    Ok(())
}

fn read_document<T: serde::de::DeserializeOwned>(path: &Path, what: &str) -> Result<T, JobError> {
    let raw = fs::read(path)
        .map_err(|e| store_invalid(format!("cannot read the {what} {}: {e}", path.display())))?;
    if raw.len() as u64 > MODEL_DOCUMENT_MAX_BYTES {
        return Err(store_invalid(format!(
            "the {what} {} is {} bytes, over the {} byte bound; refusing to guess from an oversized store document",
            path.display(),
            raw.len(),
            MODEL_DOCUMENT_MAX_BYTES
        )));
    }
    serde_json::from_slice(&raw).map_err(|e| {
        store_invalid(format!(
            "the {what} {} does not parse: {e}; refusing to guess from a torn store document",
            path.display()
        ))
    })
}

/// Writes one store document atomically: synced
/// temporary file in the same directory, rename, then
/// a directory sync (SAI-215 commit discipline) so a
/// crash never leaves a torn document under its name.
fn write_document_atomic(dir: &Path, destination: &Path, text: &str) -> Result<(), JobError> {
    let temp = dir.join(format!(".doc-{}-{}.tmp", std::process::id(), {
        let d = blake3::hash(destination.to_string_lossy().as_bytes())
            .to_hex()
            .to_string();
        d[..8].to_string()
    }));
    let _ = fs::remove_file(&temp);
    crate::guide::managed_write_synced(&temp, text.as_bytes(), 0o644).map_err(|e| JobError {
        code: e.code,
        message: e.message,
        path: None,
    })?;
    fs::rename(&temp, destination).map_err(|e| {
        let _ = fs::remove_file(&temp);
        io_failed(format!("cannot commit {}: {e}", destination.display()))
    })?;
    let _ = crate::publish::sync_dir(dir);
    Ok(())
}

/// One registered model in the on-disk index: the
/// pinned identity plus its origin. External entries
/// carry the canonical host path here (private store
/// document); public reports omit it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ModelIndexEntry {
    /// Blake3 of the exact bytes (the store key).
    pub blake3: String,
    /// Single-component filename inside the role tree
    /// (for external models, the file's own name).
    pub filename: String,
    /// Compatible ComfyUI role.
    pub role: String,
    /// Exact size in bytes when registered/verified.
    pub size_bytes: u64,
    /// License declared at registration.
    pub license: String,
    /// License acceptance declared at registration.
    pub license_accepted: bool,
    /// `managed` (store-owned blob) or `external`
    /// (user-owned, read-only).
    pub origin: String,
    /// Canonical host path for external entries; absent
    /// for managed blobs (their path derives from
    /// role + digest + filename).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub external_path: Option<String>,
    /// Source kind that delivered a managed blob.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_kind: Option<String>,
    /// Source location that delivered a managed blob
    /// (fixture path or loopback URL; never credentials).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_location: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ModelIndexFile {
    schema: String,
    models: Vec<ModelIndexEntry>,
}

fn load_index(cache_dir: &Path) -> Result<Vec<ModelIndexEntry>, JobError> {
    let path = index_path(cache_dir);
    if !path.exists() {
        return Ok(Vec::new());
    }
    let doc: ModelIndexFile = read_document(&path, "model index")?;
    if doc.schema != MODEL_INDEX_SCHEMA {
        return Err(store_invalid(format!(
            "the model index {} is not a {MODEL_INDEX_SCHEMA} document",
            path.display()
        )));
    }
    for entry in &doc.models {
        if !valid_blake3_hex(&entry.blake3)
            || validate_filename(&entry.filename).is_err()
            || validate_role(&entry.role).is_err()
        {
            return Err(store_invalid(format!(
                "the model index {} carries a malformed entry for `{}`; refusing to guess from a torn store",
                path.display(),
                entry.blake3
            )));
        }
    }
    Ok(doc.models)
}

fn save_index(cache_dir: &Path, mut entries: Vec<ModelIndexEntry>) -> Result<(), JobError> {
    entries.sort_by(|a, b| a.blake3.cmp(&b.blake3));
    let doc = ModelIndexFile {
        schema: MODEL_INDEX_SCHEMA.to_string(),
        models: entries,
    };
    let text = serde_json::to_string_pretty(&doc)
        .map_err(|e| io_failed(format!("cannot serialize the model index: {e}")))?;
    write_document_atomic(&models_root(cache_dir), &index_path(cache_dir), &text)
}

/// One history receipt: what entered or left the
/// store, with byte and request evidence, never secrets.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ModelHistoryReceipt {
    /// Receipt schema (`saiakera.model-history.v1`).
    pub schema: String,
    /// `download`, `external` or `gc-remove`.
    pub kind: String,
    /// Commit date (`YYYY-MM-DD`, caller-injected).
    pub date: String,
    /// Model digest the receipt concerns.
    pub blake3: String,
    /// Model filename the receipt concerns.
    pub filename: String,
    /// Exact model size in bytes.
    pub size_bytes: u64,
    /// Requests to any source: downloads count their
    /// fetch; registration and GC are offline, always 0.
    pub requests_made: u32,
    /// Project world samples rendered: always zero.
    pub new_world_samples: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ModelHistoryFile {
    schema: String,
    receipts: Vec<ModelHistoryReceipt>,
}

fn load_history(cache_dir: &Path) -> Result<Vec<ModelHistoryReceipt>, JobError> {
    let path = history_path(cache_dir);
    if !path.exists() {
        return Ok(Vec::new());
    }
    let doc: ModelHistoryFile = read_document(&path, "model history")?;
    if doc.schema != MODEL_HISTORY_SCHEMA {
        return Err(store_invalid(format!(
            "the model history {} is not a {MODEL_HISTORY_SCHEMA} document",
            path.display()
        )));
    }
    Ok(doc.receipts)
}

fn append_history(cache_dir: &Path, receipt: ModelHistoryReceipt) -> Result<(), JobError> {
    let mut receipts = load_history(cache_dir)?;
    receipts.push(receipt);
    let doc = ModelHistoryFile {
        schema: MODEL_HISTORY_SCHEMA.to_string(),
        receipts,
    };
    let text = serde_json::to_string_pretty(&doc)
        .map_err(|e| io_failed(format!("cannot serialize the model history: {e}")))?;
    write_document_atomic(&models_root(cache_dir), &history_path(cache_dir), &text)
}

fn history_digest(cache_dir: &Path) -> String {
    match fs::read(history_path(cache_dir)) {
        Ok(raw) => blake3::hash(&raw).to_hex().to_string(),
        Err(_) => blake3::hash(b"").to_hex().to_string(),
    }
}

/// One profile binding: a model digest held under the
/// role it was registered with (checked again at
/// mapping time, so a changed index cannot silently
/// re-role a bound model).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ModelProfileBinding {
    /// Blake3 of the bound model.
    pub blake3: String,
    /// Role the model was bound under.
    pub role: String,
}

/// One runtime profile's persisted bindings (the
/// project-lock analogue for models: a profile doc
/// naming a digest protects its blob from GC).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ModelProfile {
    /// Profile schema (`saiakera.model-profile.v1`).
    pub schema: String,
    /// Sanitized profile identity.
    pub profile_id: String,
    /// Bound models, sorted by digest.
    pub bindings: Vec<ModelProfileBinding>,
}

fn profile_path(cache_dir: &Path, profile_id: &str) -> PathBuf {
    profiles_root(cache_dir).join(format!("{profile_id}.json"))
}

fn parse_profile(raw: &Path, text: &[u8]) -> Result<ModelProfile, JobError> {
    if text.len() as u64 > MODEL_DOCUMENT_MAX_BYTES {
        return Err(store_invalid(format!(
            "the profile {} is oversized; refusing to guess from a torn store",
            raw.display()
        )));
    }
    let profile: ModelProfile = serde_json::from_slice(text)
        .map_err(|e| store_invalid(format!("the profile {} does not parse: {e}", raw.display())))?;
    if profile.schema != MODEL_PROFILE_SCHEMA {
        return Err(store_invalid(format!(
            "the profile {} is not a {MODEL_PROFILE_SCHEMA} document",
            raw.display()
        )));
    }
    Ok(profile)
}

fn load_profile(cache_dir: &Path, profile_id: &str) -> Result<ModelProfile, JobError> {
    validate_profile_id(profile_id)?;
    let path = profile_path(cache_dir, profile_id);
    if !path.exists() {
        return Err(model_err(
            MODEL_NOT_FOUND,
            format!("profile `{profile_id}` has no binding document in this store"),
        ));
    }
    let raw = fs::read(&path)
        .map_err(|e| store_invalid(format!("cannot read the profile {}: {e}", path.display())))?;
    parse_profile(&path, &raw)
}

fn save_profile(cache_dir: &Path, profile: &ModelProfile) -> Result<(), JobError> {
    let mut normalized = profile.clone();
    normalized.bindings.sort_by(|a, b| a.blake3.cmp(&b.blake3));
    normalized.bindings.dedup();
    let text = serde_json::to_string_pretty(&normalized)
        .map_err(|e| io_failed(format!("cannot serialize the profile: {e}")))?;
    write_document_atomic(
        &profiles_root(cache_dir),
        &profile_path(cache_dir, &profile.profile_id),
        &text,
    )
}

/// Lists every readable profile document plus labels
/// for corrupt ones (GC/status fail-closed inputs: a
/// corrupt profile might bind anything, so callers
/// retain conservatively and name the unknowns).
fn list_profiles_lenient(cache_dir: &Path) -> (Vec<ModelProfile>, Vec<String>) {
    let mut profiles = Vec::new();
    let mut corrupt: Vec<String> = Vec::new();
    let root = profiles_root(cache_dir);
    let Ok(entries) = fs::read_dir(&root) else {
        return (profiles, corrupt);
    };
    let mut names: Vec<String> = entries
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| name.ends_with(".json"))
        .collect();
    names.sort();
    for name in names {
        let path = root.join(&name);
        match fs::read(&path) {
            Ok(raw) => match parse_profile(&path, &raw) {
                Ok(profile) => profiles.push(profile),
                Err(_) => corrupt.push(name),
            },
            Err(_) => corrupt.push(name),
        }
    }
    (profiles, corrupt)
}

/// Sidecar binding a resumable partial to the exact
/// descriptor (digest, source, pinned size) that
/// started it; a different descriptor discards the
/// partial instead of appending to foreign bytes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct PartialMeta {
    schema: String,
    blake3: String,
    source_kind: String,
    source_location: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    expected_size_bytes: Option<u64>,
}

fn meta_for(model: &ModelDescriptor) -> PartialMeta {
    PartialMeta {
        schema: MODEL_PARTIAL_SCHEMA.to_string(),
        blake3: model.expected_blake3.clone(),
        source_kind: model.source.kind.clone(),
        source_location: model.source.location.clone(),
        expected_size_bytes: model.expected_size_bytes,
    }
}

fn read_partial_meta(cache_dir: &Path, blake3: &str) -> Option<PartialMeta> {
    let path = partial_meta_path(cache_dir, blake3);
    let raw = fs::read(&path).ok()?;
    if raw.len() as u64 > MODEL_DOCUMENT_MAX_BYTES {
        return None;
    }
    let meta: PartialMeta = serde_json::from_slice(&raw).ok()?;
    if meta.schema != MODEL_PARTIAL_SCHEMA || meta.blake3 != blake3 {
        return None;
    }
    Some(meta)
}

fn write_partial_meta(cache_dir: &Path, model: &ModelDescriptor) -> Result<(), JobError> {
    let text = serde_json::to_string_pretty(&meta_for(model))
        .map_err(|e| io_failed(format!("cannot serialize the partial sidecar: {e}")))?;
    write_document_atomic(
        &downloads_root(cache_dir),
        &partial_meta_path(cache_dir, &model.expected_blake3),
        &text,
    )
}

fn discard_partial(cache_dir: &Path, blake3: &str) {
    let _ = fs::remove_file(partial_path(cache_dir, blake3));
    let _ = fs::remove_file(partial_meta_path(cache_dir, blake3));
}

/// Bytes of a partial that belongs to this exact
/// descriptor (0 when absent, foreign or unreadable).
fn valid_partial_len(cache_dir: &Path, model: &ModelDescriptor) -> u64 {
    if read_partial_meta(cache_dir, &model.expected_blake3).as_ref() != Some(&meta_for(model)) {
        return 0;
    }
    fs::metadata(partial_path(cache_dir, &model.expected_blake3))
        .map(|m| m.len())
        .unwrap_or(0)
}

/// Work counters proving what planning did not do:
/// at most one local metadata probe, no writes, no
/// World samples, no network.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ModelPlanCounters {
    /// Bounded source metadata probes (local-file stat).
    pub source_probes: u32,
    /// Files written: always zero for a plan.
    pub staging_writes: u32,
    /// Project world samples rendered: always zero.
    pub new_world_samples: u64,
}

/// The read-only download plan (SAI-233 AC2): required
/// space, bytes already present (verified blob or
/// resumable partial), the budget the grant binds and
/// the license position, plus the `plan_digest` apply
/// must present unchanged. Computing it writes
/// nothing and touches no network.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ModelDownloadPlan {
    /// Plan schema (`saiakera.model-download-plan.v1`).
    pub schema: String,
    /// `ready`, `already_present`, `license_not_accepted`
    /// or `degraded` (known size over budget, or an
    /// unreadable index).
    pub status: String,
    /// Always true: planning never downloads.
    pub read_only: bool,
    /// Always false: planning touches no network.
    pub network: bool,
    /// Digest over descriptor, budget and target
    /// store: apply re-derives it. Partial progress
    /// is reported, never bound, so a resume reuses
    /// the same reviewed plan.
    pub plan_digest: String,
    /// Pinned Blake3 of the artifact.
    pub blake3: String,
    /// Filename inside the role tree.
    pub filename: String,
    /// Compatible role.
    pub role: String,
    /// License declared for this model.
    pub license: String,
    /// License acceptance declared in the descriptor.
    pub license_accepted: bool,
    /// Approved source kind.
    pub source_kind: String,
    /// Approved source location (fixture path or
    /// loopback URL; credentials are refused upstream).
    pub source_location: String,
    /// Total bytes the artifact requires (`0` when
    /// neither pinned nor locally stat-able).
    pub required_space_bytes: u64,
    /// Bytes already present: the published blob size,
    /// else the resumable partial length, else 0.
    pub present_bytes: u64,
    /// Additional bytes still to fetch.
    pub additional_bytes_needed: u64,
    /// Whether the published blob already exists at
    /// its immutable path (apply re-verifies its hash).
    pub already_present: bool,
    /// Grant-bound download budget in bytes.
    pub download_budget_bytes: u64,
    /// What could not be observed (unknown HTTP total,
    /// unreadable index, …).
    pub unknowns: Vec<String>,
    /// Observed work counters.
    pub counters: ModelPlanCounters,
}

fn download_plan_digest(
    cache_dir: &Path,
    model: &ModelDescriptor,
    download_budget_bytes: u64,
) -> String {
    canonical_digest(&serde_json::json!({
        "cache_dir": cache_dir.display().to_string(),
        "model": serde_json::to_value(model).unwrap_or(Value::Null),
        "download_budget_bytes": download_budget_bytes,
    }))
}

/// Computes the read-only download plan. A local-file
/// source may be stat-ed (metadata only); a loopback
/// HTTP source is never contacted.
pub fn plan_model_download(request: &ModelDownloadRequest) -> Result<ModelDownloadPlan, JobError> {
    validate_download_request(request)?;
    let model = &request.model;
    let cache_dir = &request.cache_dir;
    let mut unknowns: Vec<String> = Vec::new();
    let mut source_probes = 0u32;

    let mut required = model.expected_size_bytes.unwrap_or(0);
    if required == 0 && model.source.kind == MODEL_SOURCE_LOCAL_FILE {
        source_probes += 1;
        match fs::metadata(&model.source.location) {
            Ok(meta) => required = meta.len(),
            Err(_) => unknowns.push(format!(
                "local source `{}` could not be stat-ed at plan time; its size stays unknown until apply",
                model.source.location
            )),
        }
    }
    if required == 0 && model.source.kind == MODEL_SOURCE_LOOPBACK_HTTP {
        unknowns.push(
            "the loopback HTTP total is unknown at plan time (planning never connects); the budget is enforced again while streaming"
                .to_string(),
        );
    }

    let blob = blob_path(
        cache_dir,
        &model.role,
        &model.expected_blake3,
        &model.filename,
    );
    let blob_len = fs::metadata(&blob)
        .ok()
        .filter(|m| m.is_file())
        .map(|m| m.len());
    let partial_len = valid_partial_len(cache_dir, model);
    if partial_len == 0
        && partial_path(cache_dir, &model.expected_blake3).exists()
        && read_partial_meta(cache_dir, &model.expected_blake3).is_none()
    {
        unknowns.push(
            "a partial without a matching sidecar is present; apply will discard and restart it"
                .to_string(),
        );
    }
    let (already_present, present_bytes) = match blob_len {
        Some(len) => (true, len),
        None => (false, partial_len),
    };
    if let Err(e) = load_index(cache_dir) {
        unknowns.push(format!("the store index is unreadable: {}", e.message));
    }

    let over_budget = required > request.download_budget_bytes;
    if over_budget {
        unknowns.push(format!(
            "the required {required} bytes exceed the {} byte download budget; apply refuses until a new plan raises it",
            request.download_budget_bytes
        ));
    }
    let status = if !model.license_accepted {
        "license_not_accepted"
    } else if already_present {
        "already_present"
    } else if over_budget || unknowns.iter().any(|u| u.starts_with("the store index")) {
        "degraded"
    } else {
        "ready"
    };

    Ok(ModelDownloadPlan {
        schema: MODEL_DOWNLOAD_PLAN_SCHEMA.to_string(),
        status: status.to_string(),
        read_only: true,
        network: false,
        plan_digest: download_plan_digest(cache_dir, model, request.download_budget_bytes),
        blake3: model.expected_blake3.clone(),
        filename: model.filename.clone(),
        role: model.role.clone(),
        license: model.license.clone(),
        license_accepted: model.license_accepted,
        source_kind: model.source.kind.clone(),
        source_location: model.source.location.clone(),
        required_space_bytes: required,
        present_bytes,
        additional_bytes_needed: required.saturating_sub(present_bytes),
        already_present,
        download_budget_bytes: request.download_budget_bytes,
        unknowns,
        counters: ModelPlanCounters {
            source_probes,
            staging_writes: 0,
            new_world_samples: 0,
        },
    })
}

// ---------------------------------------------------------------------------
// Bounded streaming fetchers (local file + loopback HTTP).
// ---------------------------------------------------------------------------

/// What one fetch run did to the partial file.
#[derive(Clone, Debug, PartialEq, Eq)]
struct FetchOutcome {
    /// Bytes written to the partial this run.
    written: u64,
    /// Offset the written bytes start at (0 when a
    /// 200 response forced a restart).
    effective_offset: u64,
    /// Total source length when observable.
    source_len: Option<u64>,
    /// HTTP requests sent this run (0 for local files).
    requests_made: u32,
    /// Stopped because the (simulated) interruption
    /// allowance ran out while more may remain.
    interrupted: bool,
    /// Stopped at the hard cap with more bytes
    /// remaining in the source.
    over_cap: bool,
    /// The partial offset lies beyond the (shrunken)
    /// local source; the caller discards and restarts.
    restart_needed: bool,
}

fn fetch_local(
    location: &str,
    out: &mut fs::File,
    offset: u64,
    hard_cap_total: u64,
    interrupt_after: Option<u64>,
) -> Result<FetchOutcome, JobError> {
    use std::io::Seek as _;
    let path = Path::new(location);
    let mut source = fs::File::open(path).map_err(|e| {
        io_failed(format!(
            "cannot open the approved source {}: {e}",
            path.display()
        ))
    })?;
    let source_len = source
        .metadata()
        .map_err(|e| {
            io_failed(format!(
                "cannot stat the approved source {}: {e}",
                path.display()
            ))
        })?
        .len();
    if offset > source_len {
        return Ok(FetchOutcome {
            written: 0,
            effective_offset: offset,
            source_len: Some(source_len),
            requests_made: 0,
            interrupted: false,
            over_cap: false,
            restart_needed: true,
        });
    }
    out.seek(std::io::SeekFrom::Start(offset))
        .map_err(|e| io_failed(format!("cannot seek the partial download: {e}")))?;
    source
        .seek(std::io::SeekFrom::Start(offset))
        .map_err(|e| io_failed(format!("cannot seek the approved source: {e}")))?;
    let mut written: u64 = 0;
    let mut interrupted = false;
    let mut over_cap = false;
    let mut buf = vec![0u8; STREAM_CHUNK_BYTES];
    loop {
        let hard_left = hard_cap_total.saturating_sub(offset + written);
        let interrupt_left = interrupt_after
            .map(|limit| limit.saturating_sub(written))
            .unwrap_or(u64::MAX);
        let allowance = hard_left.min(interrupt_left).min(STREAM_CHUNK_BYTES as u64);
        if allowance == 0 {
            if hard_left == 0 {
                over_cap = true;
            } else {
                interrupted = true;
            }
            break;
        }
        let n = source
            .read(&mut buf[..allowance as usize])
            .map_err(|e| io_failed(format!("cannot read the approved source: {e}")))?;
        if n == 0 {
            break;
        }
        out.write_all(&buf[..n])
            .map_err(|e| io_failed(format!("cannot write the partial download: {e}")))?;
        written += n as u64;
    }
    Ok(FetchOutcome {
        written,
        effective_offset: offset,
        source_len: Some(source_len),
        requests_made: 0,
        interrupted,
        over_cap,
        restart_needed: false,
    })
}

fn header_value(headers: &[(String, String)], name: &str) -> Option<String> {
    headers
        .iter()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value.clone())
}

fn parse_content_range(value: &str) -> Option<(u64, Option<u64>)> {
    // `bytes <start>-<end>/<total|*>`
    let rest = value.strip_prefix("bytes ")?.trim();
    let (range, total) = rest.split_once('/')?;
    let (start, _end) = range.split_once('-')?;
    let start: u64 = start.trim().parse().ok()?;
    let total = if total.trim() == "*" {
        None
    } else {
        Some(total.trim().parse().ok()?)
    };
    Some((start, total))
}

fn fetch_loopback_http(
    url: &LoopbackUrl,
    model: &ModelDescriptor,
    out: &mut fs::File,
    offset: u64,
    hard_cap_total: u64,
    interrupt_after: Option<u64>,
) -> Result<FetchOutcome, JobError> {
    use std::io::{BufRead as _, BufReader, Seek as _};
    use std::net::ToSocketAddrs as _;
    let mut addrs = (url.host.as_str(), url.port)
        .to_socket_addrs()
        .map_err(|e| io_failed(format!("cannot resolve the approved source: {e}")))?;
    let addr = addrs
        .next()
        .ok_or_else(|| io_failed("cannot resolve the approved source".to_string()))?;
    let mut stream =
        std::net::TcpStream::connect_timeout(&addr, std::time::Duration::from_secs(10))
            .map_err(|e| io_failed(format!("cannot connect to the approved source: {e}")))?;
    let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(30)));
    let _ = stream.set_write_timeout(Some(std::time::Duration::from_secs(30)));
    let range = if offset > 0 {
        format!("Range: bytes={offset}-\r\n")
    } else {
        String::new()
    };
    let request = format!(
        "GET {} HTTP/1.1\r\nHost: {}\r\nConnection: close\r\nAccept: */*\r\n{}\r\n",
        url.path, url.authority, range
    );
    stream
        .write_all(request.as_bytes())
        .map_err(|e| io_failed(format!("cannot fetch from the approved source: {e}")))?;
    let mut reader = BufReader::new(stream);
    // Bounded response head, then exactly the body.
    let mut head: Vec<u8> = Vec::new();
    let header_end = loop {
        let available = reader
            .fill_buf()
            .map_err(|e| io_failed(format!("cannot read from the approved source: {e}")))?;
        if available.is_empty() {
            return Err(io_failed(
                "the approved source closed before answering".to_string(),
            ));
        }
        let fill_len = available.len();
        head.extend_from_slice(available);
        reader.consume(fill_len);
        if let Some(pos) = head.windows(4).position(|w| w == b"\r\n\r\n") {
            break pos + 4;
        }
        if head.len() > 64 * 1024 {
            return Err(io_failed(
                "the approved source response head exceeds the 64 KiB bound".to_string(),
            ));
        }
    };
    // Every fill was copied into `head` and consumed,
    // so body bytes over-read past the header live in
    // `head[header_end..]` and replay first below.
    let head_text = String::from_utf8_lossy(&head[..header_end.min(head.len())]).into_owned();
    let mut lines = head_text.lines();
    let status_line = lines.next().unwrap_or_default().to_string();
    let status: u32 = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|code| code.parse().ok())
        .unwrap_or(0);
    let mut headers: Vec<(String, String)> = Vec::new();
    for line in lines {
        if let Some((name, value)) = line.split_once(':') {
            headers.push((name.trim().to_lowercase(), value.trim().to_string()));
        }
    }
    if header_value(&headers, "transfer-encoding")
        .is_some_and(|v| v.to_lowercase().contains("chunked"))
    {
        return Err(model_err(
            MODEL_SOURCE_NOT_APPROVED,
            "the approved source answered chunked; this bounded client requires Content-Length (chunked fixtures are unsupported)"
                .to_string(),
        ));
    }
    let content_length: Option<u64> =
        header_value(&headers, "content-length").and_then(|v| v.parse().ok());
    let source_len: Option<u64>;
    let mut effective_offset = offset;
    match status {
        206 => {
            let range_value = header_value(&headers, "content-range").unwrap_or_default();
            let (start, total) = parse_content_range(&range_value).ok_or_else(|| {
                io_failed(format!(
                    "the approved source answered 206 with an unparsable Content-Range `{range_value}`"
                ))
            })?;
            if start != offset {
                return Err(io_failed(format!(
                    "the approved source answered a range starting at {start}, not the requested {offset}; the partial is retained unchanged"
                )));
            }
            source_len = total;
        }
        200 => {
            source_len = content_length;
            if offset > 0 {
                // Range ignored: restart from zero
                // rather than append foreign bytes.
                out.seek(std::io::SeekFrom::Start(0))
                    .map_err(|e| io_failed(format!("cannot rewind the partial download: {e}")))?;
                out.set_len(0)
                    .map_err(|e| io_failed(format!("cannot truncate the partial download: {e}")))?;
                effective_offset = 0;
            }
        }
        416 => {
            // Range not satisfiable: the source is
            // exhausted at or before offset. Verify
            // downstream decides (complete, short, or
            // corrupt-longer) from size and digest.
            if offset == 0 {
                return Err(io_failed(
                    "the approved source answered 416 for offset 0".to_string(),
                ));
            }
            return Ok(FetchOutcome {
                written: 0,
                effective_offset: offset,
                source_len: model.expected_size_bytes,
                requests_made: 1,
                interrupted: false,
                over_cap: false,
                restart_needed: false,
            });
        }
        other => {
            return Err(io_failed(format!(
                "the approved source answered HTTP {other}; the partial is retained for resume"
            )));
        }
    }
    out.seek(std::io::SeekFrom::Start(effective_offset))
        .map_err(|e| io_failed(format!("cannot seek the partial download: {e}")))?;
    // Body bytes already buffered past the head.
    let mut pending: &[u8] = if head.len() > header_end {
        &head[header_end..]
    } else {
        &[]
    };
    let mut written: u64 = 0;
    let mut interrupted = false;
    let mut over_cap = false;
    let mut body_remaining: Option<u64> = content_length;
    let mut buf = vec![0u8; STREAM_CHUNK_BYTES];
    loop {
        if let Some(remaining) = body_remaining
            && remaining == 0
        {
            break;
        }
        let hard_left = hard_cap_total.saturating_sub(effective_offset + written);
        let interrupt_left = interrupt_after
            .map(|limit| limit.saturating_sub(written))
            .unwrap_or(u64::MAX);
        let mut allowance = hard_left.min(interrupt_left).min(STREAM_CHUNK_BYTES as u64);
        if let Some(remaining) = body_remaining {
            allowance = allowance.min(remaining);
        }
        if allowance == 0 {
            if hard_left == 0 {
                over_cap = true;
            } else {
                interrupted = true;
            }
            break;
        }
        let n = if !pending.is_empty() {
            let take = pending.len().min(allowance as usize);
            let chunk = pending[..take].to_vec();
            pending = &pending[take..];
            out.write_all(&chunk)
                .map_err(|e| io_failed(format!("cannot write the partial download: {e}")))?;
            take
        } else {
            let n = reader
                .read(&mut buf[..allowance as usize])
                .map_err(|e| io_failed(format!("cannot read from the approved source: {e}")))?;
            if n == 0 {
                break;
            }
            out.write_all(&buf[..n])
                .map_err(|e| io_failed(format!("cannot write the partial download: {e}")))?;
            n
        };
        written += n as u64;
        if let Some(remaining) = body_remaining {
            body_remaining = Some(remaining.saturating_sub(n as u64));
        }
    }
    Ok(FetchOutcome {
        written,
        effective_offset,
        source_len,
        requests_made: 1,
        interrupted,
        over_cap,
        restart_needed: false,
    })
}

fn fetch_into(
    model: &ModelDescriptor,
    out: &mut fs::File,
    offset: u64,
    hard_cap_total: u64,
    interrupt_after: Option<u64>,
) -> Result<FetchOutcome, JobError> {
    if model.source.kind == MODEL_SOURCE_LOCAL_FILE {
        fetch_local(
            &model.source.location,
            out,
            offset,
            hard_cap_total,
            interrupt_after,
        )
    } else {
        let url = parse_loopback_url(&model.source.location)?;
        fetch_loopback_http(&url, model, out, offset, hard_cap_total, interrupt_after)
    }
}

/// Work counters of one download run.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ModelDownloadCounters {
    /// Source requests sent (loopback HTTP only;
    /// local files are reads, not requests).
    pub requests_made: u32,
    /// Synced store writes committed (partial sidecar,
    /// blob publication, index, history).
    pub staging_writes: u32,
    /// Project world samples rendered: always zero.
    pub new_world_samples: u64,
}

/// Successful download receipt (SAI-233 AC2): the plan
/// discharged, the verified blob identity, how much
/// was resumed versus fetched this run, and the
/// license recorded in the index. No source location
/// is echoed beyond the store's own index document.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ModelDownloadReceipt {
    /// Receipt schema (`saiakera.model-download-receipt.v1`).
    pub schema: String,
    /// Reviewed plan digest this download discharged.
    pub plan_digest: String,
    /// Blake3 of the published bytes.
    pub blake3: String,
    /// Filename inside the role tree.
    pub filename: String,
    /// Compatible role.
    pub role: String,
    /// Exact published size in bytes.
    pub size_bytes: u64,
    /// License recorded at publication.
    pub license: String,
    /// License acceptance recorded at publication.
    pub license_accepted: bool,
    /// Always `managed` for downloads.
    pub origin: String,
    /// The verified blob already existed (second run
    /// reuses it without fetching).
    pub reused: bool,
    /// The blob existed without an index entry (crash
    /// between rename and index commit); this run
    /// completed the registration without fetching.
    pub recovered: bool,
    /// Partial bytes resumed from at run start.
    pub resumed_from_bytes: u64,
    /// Bytes fetched this run.
    pub downloaded_bytes: u64,
    /// Whole download wall-clock milliseconds.
    pub duration_ms: u64,
    /// Observed work counters.
    pub counters: ModelDownloadCounters,
}

fn managed_entry(model: &ModelDescriptor, size_bytes: u64) -> ModelIndexEntry {
    ModelIndexEntry {
        blake3: model.expected_blake3.clone(),
        filename: model.filename.clone(),
        role: model.role.clone(),
        size_bytes,
        license: model.license.clone(),
        license_accepted: model.license_accepted,
        origin: MODEL_ORIGIN_MANAGED.to_string(),
        external_path: None,
        source_kind: Some(model.source.kind.clone()),
        source_location: Some(model.source.location.clone()),
    }
}

fn reused_receipt(
    plan_digest: &str,
    _model: &ModelDescriptor,
    entry: &ModelIndexEntry,
    recovered: bool,
    staging_writes: u32,
    started: Instant,
) -> ModelDownloadReceipt {
    ModelDownloadReceipt {
        schema: MODEL_DOWNLOAD_RECEIPT_SCHEMA.to_string(),
        plan_digest: plan_digest.to_string(),
        blake3: entry.blake3.clone(),
        filename: entry.filename.clone(),
        role: entry.role.clone(),
        size_bytes: entry.size_bytes,
        license: entry.license.clone(),
        license_accepted: entry.license_accepted,
        origin: MODEL_ORIGIN_MANAGED.to_string(),
        reused: true,
        recovered,
        resumed_from_bytes: 0,
        downloaded_bytes: 0,
        duration_ms: started.elapsed().as_millis() as u64,
        counters: ModelDownloadCounters {
            requests_made: 0,
            staging_writes,
            new_world_samples: 0,
        },
    }
}

/// Downloads (or resumes) one pinned model under an
/// explicit maintenance grant (SAI-233 AC2):
/// re-derives the plan and refuses a stale digest or
/// an unaccepted license before any fetch; streams
/// bounded bytes into the resumable partial under the
/// shared cache lock; verifies size and Blake3, then
/// publishes atomically (blob rename, index, history).
/// An interrupted run retains the partial and
/// publishes nothing; a complete-length digest
/// mismatch discards the partial and publishes
/// nothing; an already-published blob is re-verified
/// and reused without fetching.
pub fn download_model(
    request: &ModelDownloadRequest,
    presented_plan_digest: &str,
    grant: &MaintenanceGrant,
    today: &str,
) -> Result<ModelDownloadReceipt, JobError> {
    if !crate::calendar::is_valid_date(today) {
        return Err(invalid(format!("today `{today}` is not a YYYY-MM-DD date")));
    }
    grant.require_maintenance().map_err(|e| grant_denied(e))?;
    let plan = plan_model_download(request)?;
    if presented_plan_digest != plan.plan_digest {
        return Err(model_err(
            MODEL_STALE_PLAN,
            format!(
                "plan digest `{presented_plan_digest}` does not match the re-derived plan `{}`; re-run read-only planning and review the new digest before downloading — nothing was fetched",
                plan.plan_digest
            ),
        ));
    }
    let model = &request.model;
    if !model.license_accepted {
        return Err(model_err(
            MODEL_LICENSE_NOT_ACCEPTED,
            format!(
                "license `{}` for `{}` was not explicitly accepted; nothing was fetched — declare acceptance in a new reviewed descriptor",
                model.license, model.filename
            ),
        ));
    }
    let started = Instant::now();
    let cache_dir = &request.cache_dir;
    fs::create_dir_all(cache_dir).map_err(|e| {
        io_failed(format!(
            "cannot create the model store {}: {e}",
            cache_dir.display()
        ))
    })?;
    let _lock = crate::guide::managed_acquire_cache_lock(cache_dir).map_err(|e| JobError {
        code: e.code,
        message: e.message,
        path: None,
    })?;
    crate::guide::managed_clear_stale_stages(cache_dir);
    ensure_models_dirs(cache_dir)?;

    let digest = model.expected_blake3.clone();
    let blob = blob_path(cache_dir, &model.role, &digest, &model.filename);
    let mut entries = load_index(cache_dir)?;
    let mut staging_writes: u32 = 0;

    if let Some(entry) = entries.iter().find(|e| e.blake3 == digest).cloned() {
        if entry.role != model.role {
            return Err(model_err(
                MODEL_ROLE_MISMATCH,
                format!(
                    "digest {digest} is registered under role `{}`; this descriptor declares `{}` — one digest keeps one role",
                    entry.role, model.role
                ),
            ));
        }
        if entry.filename != model.filename {
            return Err(model_err(
                MODEL_CONFLICT,
                format!(
                    "digest {digest} is registered as `{}`; this descriptor names `{}` — refusing a second identity for the same bytes",
                    entry.filename, model.filename
                ),
            ));
        }
        if entry.origin == MODEL_ORIGIN_EXTERNAL {
            return Err(model_err(
                MODEL_CONFLICT,
                format!(
                    "digest {digest} is registered as a user-owned external model at `{}`; it is already reusable read-only, so no managed copy is downloaded",
                    entry.external_path.clone().unwrap_or_default()
                ),
            ));
        }
        if let Some(expected) = model.expected_size_bytes
            && entry.size_bytes != expected
        {
            return Err(model_err(
                MODEL_DIGEST_MISMATCH,
                format!(
                    "digest {digest} is registered at {} bytes; this descriptor pins {expected} — refusing to publish over a conflicting size",
                    entry.size_bytes
                ),
            ));
        }
        if blob.is_file() && !blob.is_symlink() {
            let (size, hash) = hashed_file(&blob)?;
            if hash != digest
                || model
                    .expected_size_bytes
                    .is_some_and(|expected| size != expected)
            {
                return Err(model_err(
                    MODEL_DIGEST_MISMATCH,
                    format!(
                        "the published blob for {digest} no longer verifies ({} bytes, blake3 {hash}); refusing to reuse or overwrite it",
                        size
                    ),
                ));
            }
            return Ok(reused_receipt(
                &plan.plan_digest,
                model,
                &entry,
                false,
                0,
                started,
            ));
        }
        // Index entry without its blob: fall through
        // and download; publication upserts the entry.
    } else if blob.exists() {
        if !blob.is_file() || blob.is_symlink() {
            return Err(model_err(
                MODEL_CONFLICT,
                format!(
                    "the blob path for {digest} exists but is not a regular file; refusing to touch it"
                ),
            ));
        }
        let (size, hash) = hashed_file(&blob)?;
        if hash != digest
            || model
                .expected_size_bytes
                .is_some_and(|expected| size != expected)
        {
            return Err(model_err(
                MODEL_DIGEST_MISMATCH,
                format!(
                    "an unregistered file at the blob path for {digest} hashes to {hash} ({} bytes); refusing to overwrite foreign bytes",
                    size
                ),
            ));
        }
        let entry = managed_entry(model, size);
        entries.push(entry.clone());
        save_index(cache_dir, entries)?;
        staging_writes += 1;
        append_history(
            cache_dir,
            ModelHistoryReceipt {
                schema: MODEL_HISTORY_SCHEMA.to_string(),
                kind: "download".to_string(),
                date: today.to_string(),
                blake3: digest.clone(),
                filename: model.filename.clone(),
                size_bytes: size,
                requests_made: 0,
                new_world_samples: 0,
            },
        )?;
        staging_writes += 1;
        return Ok(reused_receipt(
            &plan.plan_digest,
            model,
            &entry,
            true,
            staging_writes,
            started,
        ));
    }

    // Local-file budget/length pre-checks, before any
    // partial exists: a source shorter than the pinned
    // size can never verify, and a source over the
    // budget is refused without streaming it.
    let pinned = model.expected_size_bytes;
    if model.source.kind == MODEL_SOURCE_LOCAL_FILE {
        let source_path = Path::new(&model.source.location);
        let source_len = fs::metadata(source_path)
            .map_err(|e| {
                io_failed(format!(
                    "cannot stat the approved source {}: {e}",
                    source_path.display()
                ))
            })?
            .len();
        if source_len > request.download_budget_bytes {
            return Err(model_err(
                MODEL_BUDGET_EXCEEDED,
                format!(
                    "the approved source is {source_len} bytes, over the {} byte download budget; raise the budget explicitly in a new plan — nothing was fetched",
                    request.download_budget_bytes
                ),
            ));
        }
        if let Some(expected) = pinned
            && source_len != expected
        {
            return Err(model_err(
                MODEL_DIGEST_MISMATCH,
                format!(
                    "the approved source is {source_len} bytes, not the pinned {expected}; refusing to stage bytes that cannot verify"
                ),
            ));
        }
    }

    // Resumable partial setup: a partial bound to a
    // different descriptor is discarded, never appended to.
    let expected_meta = meta_for(model);
    if read_partial_meta(cache_dir, &digest).as_ref() != Some(&expected_meta)
        && partial_path(cache_dir, &digest).exists()
    {
        discard_partial(cache_dir, &digest);
    }
    let resumed: u64 = match read_partial_meta(cache_dir, &digest) {
        Some(meta) if meta == expected_meta => fs::metadata(partial_path(cache_dir, &digest))
            .map(|m| m.len())
            .unwrap_or(0),
        _ => 0,
    };
    let resumed = if pinned.is_some_and(|expected| resumed > expected) {
        discard_partial(cache_dir, &digest);
        0
    } else {
        resumed
    };
    if resumed == 0 {
        write_partial_meta(cache_dir, model)?;
        staging_writes += 1;
    }
    let hard_cap_total: u64 = match pinned {
        Some(expected) => expected.saturating_add(1),
        None => request.download_budget_bytes,
    };
    let mut partial = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .open(partial_path(cache_dir, &digest))
        .map_err(|e| io_failed(format!("cannot open the partial download: {e}")))?;
    if resumed == 0 {
        partial
            .set_len(0)
            .map_err(|e| io_failed(format!("cannot truncate the partial download: {e}")))?;
    }
    let mut outcome = match fetch_into(
        model,
        &mut partial,
        resumed,
        hard_cap_total,
        request.interrupt_after_bytes,
    ) {
        Ok(outcome) => outcome,
        Err(e) => {
            let _ = partial.sync_all();
            return Err(e);
        }
    };
    if outcome.restart_needed {
        // The local source shrank below the partial:
        // discard the stale prefix once and restart.
        drop(partial);
        discard_partial(cache_dir, &digest);
        write_partial_meta(cache_dir, model)?;
        staging_writes += 1;
        partial = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .open(partial_path(cache_dir, &digest))
            .map_err(|e| io_failed(format!("cannot reopen the partial download: {e}")))?;
        partial
            .set_len(0)
            .map_err(|e| io_failed(format!("cannot truncate the partial download: {e}")))?;
        outcome = match fetch_into(
            model,
            &mut partial,
            0,
            hard_cap_total,
            request.interrupt_after_bytes,
        ) {
            Ok(outcome) => outcome,
            Err(e) => {
                let _ = partial.sync_all();
                return Err(e);
            }
        };
    }
    partial
        .sync_all()
        .map_err(|e| io_failed(format!("cannot sync the partial download: {e}")))?;
    let total = outcome.effective_offset + outcome.written;
    // A source ending exactly at the cap is complete,
    // not over it: the fetcher cannot peek past its
    // allowance, so a known total wins over the flag.
    let known_total = pinned.or(outcome.source_len);
    let reached_known_total = known_total.is_some_and(|expected| total == expected);

    if outcome.over_cap && !reached_known_total {
        if pinned.is_some() {
            drop(partial);
            discard_partial(cache_dir, &digest);
            return Err(model_err(
                MODEL_DIGEST_MISMATCH,
                format!(
                    "the approved source is longer than the pinned {} bytes for {digest}; the staged bytes were discarded and nothing was published",
                    pinned.unwrap_or_default()
                ),
            ));
        }
        return Err(model_err(
            MODEL_BUDGET_EXCEEDED,
            format!(
                "the download reached the {} byte budget at {total} bytes; the partial is retained for resume under a raised budget in a new plan",
                request.download_budget_bytes
            ),
        ));
    }
    if (outcome.interrupted && !reached_known_total)
        || known_total.is_some_and(|expected| total < expected)
    {
        return Err(model_err(
            MODEL_DOWNLOAD_INTERRUPTED,
            format!(
                "the download stopped at {total} bytes (resumed from {}, fetched {} this run); the bounded partial is retained and nothing was published — re-running resumes",
                outcome.effective_offset, outcome.written
            ),
        ));
    }

    let (size, hash) = hashed_file(&partial_path(cache_dir, &digest))?;
    if hash != digest || pinned.is_some_and(|expected| size != expected) {
        drop(partial);
        discard_partial(cache_dir, &digest);
        return Err(model_err(
            MODEL_DIGEST_MISMATCH,
            format!(
                "the completed download is {size} bytes with blake3 {hash}, not the pinned {digest}; the staged bytes were discarded and nothing was published"
            ),
        ));
    }
    if let Some(source_len) = outcome.source_len
        && size != source_len
    {
        return Err(model_err(
            MODEL_DOWNLOAD_INTERRUPTED,
            format!(
                "the download verified {size} of the source's {source_len} bytes; the partial is retained for resume"
            ),
        ));
    }

    // Atomic publication: synced partial, rename to
    // the immutable blob path, index, history — each
    // step synced before the next, so a crash replays
    // through the recovery branch above.
    let blob_parent = blob
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| shared_root(cache_dir));
    fs::create_dir_all(&blob_parent).map_err(|e| {
        io_failed(format!(
            "cannot create the blob directory {}: {e}",
            blob_parent.display()
        ))
    })?;
    partial
        .sync_all()
        .map_err(|e| io_failed(format!("cannot sync the verified download: {e}")))?;
    drop(partial);
    fs::rename(partial_path(cache_dir, &digest), &blob).map_err(|e| {
        io_failed(format!(
            "cannot publish the verified blob {}: {e}",
            blob.display()
        ))
    })?;
    staging_writes += 1;
    let _ = crate::publish::sync_dir(&blob_parent);
    if let Some(role_dir) = blob_parent.parent() {
        let _ = crate::publish::sync_dir(role_dir);
    }
    let _ = fs::remove_file(partial_meta_path(cache_dir, &digest));
    let entry = managed_entry(model, size);
    entries.retain(|existing| existing.blake3 != digest);
    entries.push(entry);
    save_index(cache_dir, entries)?;
    staging_writes += 1;
    append_history(cache_dir, ModelHistoryReceipt {
        schema: MODEL_HISTORY_SCHEMA.to_string(),
        kind: "download".to_string(),
        date: today.to_string(),
        blake3: digest.clone(),
        filename: model.filename.clone(),
        size_bytes: size,
        requests_made: outcome.requests_made,
        new_world_samples: 0,
    })
    .map_err(|e| model_err(
        e.code,
        format!(
            "the blob for {digest} was published and indexed, but its history receipt failed: {}",
            e.message
        ),
    ))?;
    staging_writes += 1;

    Ok(ModelDownloadReceipt {
        schema: MODEL_DOWNLOAD_RECEIPT_SCHEMA.to_string(),
        plan_digest: plan.plan_digest.clone(),
        blake3: digest,
        filename: model.filename.clone(),
        role: model.role.clone(),
        size_bytes: size,
        license: model.license.clone(),
        license_accepted: model.license_accepted,
        origin: MODEL_ORIGIN_MANAGED.to_string(),
        reused: false,
        recovered: false,
        resumed_from_bytes: outcome.effective_offset,
        downloaded_bytes: outcome.written,
        duration_ms: started.elapsed().as_millis() as u64,
        counters: ModelDownloadCounters {
            requests_made: outcome.requests_made,
            staging_writes,
            new_world_samples: 0,
        },
    })
}

// ---------------------------------------------------------------------------
// External (user-owned) registration: read-only, in place.
// ---------------------------------------------------------------------------

/// One external registration request: the user-owned
/// file's path plus its pinned role/license position.
/// The file is hashed in place; nothing is copied,
/// moved or written near it, ever.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExternalModelRequest {
    /// Private ComfyUI store root holding the index.
    pub cache_dir: PathBuf,
    /// The user-owned model file (outside the store).
    pub path: PathBuf,
    /// Compatible ComfyUI role for these bytes.
    pub role: String,
    /// License declared by the user for this model.
    pub license: String,
    /// Explicit license acceptance (required).
    pub license_accepted: bool,
    /// Optional pinned Blake3; when present the
    /// hashed bytes must match exactly.
    pub expected_blake3: Option<String>,
}

/// Work counters of one external registration.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ModelExternalCounters {
    /// Synced index writes committed (0 on reuse).
    pub staging_writes: u32,
    /// Requests to any source: registration is
    /// offline, always zero.
    pub requests_made: u32,
    /// Project world samples rendered: always zero.
    pub new_world_samples: u64,
}

/// External registration receipt: the verified digest
/// and the recorded license position. `bytes_copied`
/// is always zero — the file stayed where it was.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ExternalModelReceipt {
    /// Receipt schema (`saiakera.model-external-receipt.v1`).
    pub schema: String,
    /// Blake3 hashed in place.
    pub blake3: String,
    /// The file's own name (canonical target name).
    pub filename: String,
    /// Compatible role recorded.
    pub role: String,
    /// Exact size in bytes.
    pub size_bytes: u64,
    /// License recorded.
    pub license: String,
    /// License acceptance recorded.
    pub license_accepted: bool,
    /// Always `external`.
    pub origin: String,
    /// Bytes copied by registration: always zero.
    pub bytes_copied: u64,
    /// The same path + digest was already registered.
    pub reused: bool,
    /// Observed work counters.
    pub counters: ModelExternalCounters,
}

/// Registers a user-owned external model read-only
/// (SAI-233 AC1): canonicalizes the path, streams its
/// Blake3 in place, records license + acceptance and
/// the canonical path in the private index. Reuse is
/// by digest + compatible role at mapping time; the
/// file itself is never copied, moved or deleted by
/// any operation in this module.
pub fn register_external_model(
    request: &ExternalModelRequest,
    grant: &MaintenanceGrant,
    today: &str,
) -> Result<ExternalModelReceipt, JobError> {
    if !crate::calendar::is_valid_date(today) {
        return Err(invalid(format!("today `{today}` is not a YYYY-MM-DD date")));
    }
    grant.require_maintenance().map_err(|e| grant_denied(e))?;
    validate_role(&request.role)?;
    validate_license(&request.license)?;
    if !request.license_accepted {
        return Err(model_err(
            MODEL_LICENSE_NOT_ACCEPTED,
            format!(
                "license `{}` for the external model was not explicitly accepted; nothing was registered",
                request.license
            ),
        ));
    }
    if let Some(expected) = &request.expected_blake3
        && !valid_blake3_hex(expected)
    {
        return Err(invalid(format!(
            "expected blake3 `{expected}` is not 64 lowercase hex chars"
        )));
    }
    let canonical = fs::canonicalize(&request.path).map_err(|e| {
        invalid(format!(
            "the external model {} is not reachable: {e}",
            request.path.display()
        ))
    })?;
    if !canonical.is_file() {
        return Err(invalid(format!(
            "the external model {} is not a regular file",
            request.path.display()
        )));
    }
    if let Ok(cache_canonical) = fs::canonicalize(&request.cache_dir)
        && canonical.starts_with(cache_canonical.join("models"))
    {
        return Err(invalid(format!(
            "the external model {} is already inside the managed store; managed blobs are reused by download, not re-registered",
            request.path.display()
        )));
    }
    let filename = canonical
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .ok_or_else(|| invalid("the external model path has no file name"))?;
    validate_filename(&filename)?;
    let (size, hash) = hashed_file(&canonical)?;
    if let Some(expected) = &request.expected_blake3
        && expected != &hash
    {
        return Err(model_err(
            MODEL_DIGEST_MISMATCH,
            format!(
                "the external model hashes to {hash} ({size} bytes), not the pinned {expected}; nothing was registered"
            ),
        ));
    }
    let canonical_text = canonical.display().to_string();

    let cache_dir = &request.cache_dir;
    fs::create_dir_all(cache_dir).map_err(|e| {
        io_failed(format!(
            "cannot create the model store {}: {e}",
            cache_dir.display()
        ))
    })?;
    let _lock = crate::guide::managed_acquire_cache_lock(cache_dir).map_err(|e| JobError {
        code: e.code,
        message: e.message,
        path: None,
    })?;
    ensure_models_dirs(cache_dir)?;
    let mut entries = load_index(cache_dir)?;

    if let Some(existing) = entries
        .iter()
        .find(|e| e.external_path.as_deref() == Some(canonical_text.as_str()))
        .cloned()
    {
        if existing.blake3 != hash {
            return Err(model_err(
                MODEL_EXTERNAL_CHANGED,
                format!(
                    "the external file at that path now hashes to {hash}, not its registered {}; re-registering changed bytes is refused — remove the stale binding first",
                    existing.blake3
                ),
            ));
        }
        if existing.role != request.role {
            return Err(model_err(
                MODEL_ROLE_MISMATCH,
                format!(
                    "digest {hash} is registered under role `{}`; this request declares `{}`",
                    existing.role, request.role
                ),
            ));
        }
        return Ok(ExternalModelReceipt {
            schema: MODEL_EXTERNAL_RECEIPT_SCHEMA.to_string(),
            blake3: hash,
            filename,
            role: existing.role,
            size_bytes: existing.size_bytes,
            license: existing.license,
            license_accepted: existing.license_accepted,
            origin: MODEL_ORIGIN_EXTERNAL.to_string(),
            bytes_copied: 0,
            reused: true,
            counters: ModelExternalCounters {
                staging_writes: 0,
                requests_made: 0,
                new_world_samples: 0,
            },
        });
    }
    if let Some(existing) = entries.iter().find(|e| e.blake3 == hash).cloned() {
        return Err(model_err(
            MODEL_CONFLICT,
            format!(
                "digest {hash} is already registered (origin `{}`, role `{}`); refusing a second identity for the same bytes",
                existing.origin, existing.role
            ),
        ));
    }
    entries.push(ModelIndexEntry {
        blake3: hash.clone(),
        filename: filename.clone(),
        role: request.role.clone(),
        size_bytes: size,
        license: request.license.clone(),
        license_accepted: true,
        origin: MODEL_ORIGIN_EXTERNAL.to_string(),
        external_path: Some(canonical_text),
        source_kind: None,
        source_location: None,
    });
    save_index(cache_dir, entries)?;
    append_history(
        cache_dir,
        ModelHistoryReceipt {
            schema: MODEL_HISTORY_SCHEMA.to_string(),
            kind: "external".to_string(),
            date: today.to_string(),
            blake3: hash.clone(),
            filename: filename.clone(),
            size_bytes: size,
            requests_made: 0,
            new_world_samples: 0,
        },
    )?;
    Ok(ExternalModelReceipt {
        schema: MODEL_EXTERNAL_RECEIPT_SCHEMA.to_string(),
        blake3: hash,
        filename,
        role: request.role.clone(),
        size_bytes: size,
        license: request.license.clone(),
        license_accepted: true,
        origin: MODEL_ORIGIN_EXTERNAL.to_string(),
        bytes_copied: 0,
        reused: false,
        counters: ModelExternalCounters {
            staging_writes: 2,
            requests_made: 0,
            new_world_samples: 0,
        },
    })
}

// ---------------------------------------------------------------------------
// Profiles: persisted bindings (the project-lock analogue).
// ---------------------------------------------------------------------------

/// Work counters of one bind/unbind.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ModelBindCounters {
    /// Synced profile writes committed (0 when the
    /// binding already matched the request).
    pub staging_writes: u32,
    /// Requests to any source: always zero (offline).
    pub requests_made: u32,
    /// Project world samples rendered: always zero.
    pub new_world_samples: u64,
}

/// Bind/unbind receipt: the profile's binding state
/// after the operation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ModelBindReceipt {
    /// Receipt schema (`saiakera.model-bind-receipt.v1`).
    pub schema: String,
    /// Sanitized profile identity.
    pub profile_id: String,
    /// Model digest concerned.
    pub blake3: String,
    /// Role the model is registered under.
    pub role: String,
    /// Whether the profile binds the digest after
    /// this operation.
    pub bound: bool,
    /// Whether this call changed the profile document.
    pub changed: bool,
    /// Bindings the profile holds after this operation.
    pub bindings_count: usize,
    /// Observed work counters.
    pub counters: ModelBindCounters,
}

fn with_store_lock<T, F>(cache_dir: &Path, f: F) -> Result<T, JobError>
where
    F: FnOnce(&mut Vec<ModelIndexEntry>) -> Result<T, JobError>,
{
    fs::create_dir_all(cache_dir).map_err(|e| {
        io_failed(format!(
            "cannot create the model store {}: {e}",
            cache_dir.display()
        ))
    })?;
    let _lock = crate::guide::managed_acquire_cache_lock(cache_dir).map_err(|e| JobError {
        code: e.code,
        message: e.message,
        path: None,
    })?;
    ensure_models_dirs(cache_dir)?;
    let mut entries = load_index(cache_dir)?;
    f(&mut entries)
}

/// Binds one registered model to a runtime profile
/// (SAI-233 AC1): the profile document gains the
/// digest under its registered role. Idempotent for
/// an existing binding; a declared `expected_role`
/// contradicting the registered role is refused.
pub fn bind_model_to_profile(
    cache_dir: &Path,
    profile_id: &str,
    blake3: &str,
    expected_role: Option<&str>,
    grant: &MaintenanceGrant,
) -> Result<ModelBindReceipt, JobError> {
    grant.require_maintenance().map_err(|e| grant_denied(e))?;
    validate_profile_id(profile_id)?;
    if !valid_blake3_hex(blake3) {
        return Err(invalid(format!(
            "model digest `{blake3}` is not 64 lowercase hex chars"
        )));
    }
    if let Some(role) = expected_role {
        validate_role(role)?;
    }
    let (role, bound, changed, count, writes) = with_store_lock(cache_dir, |entries| {
        let entry = entries
            .iter()
            .find(|e| e.blake3 == blake3)
            .ok_or_else(|| {
                model_err(
                    MODEL_NOT_FOUND,
                    format!("digest {blake3} is not registered in this model store"),
                )
            })?
            .clone();
        if let Some(expected) = expected_role
            && expected != entry.role
        {
            return Err(model_err(
                MODEL_ROLE_MISMATCH,
                format!(
                    "digest {blake3} is registered under role `{}`; this binding declares `{expected}` — incompatible roles never share",
                    entry.role
                ),
            ));
        }
        let mut profile = match load_profile(cache_dir, profile_id) {
            Ok(profile) => profile,
            Err(e) if e.code == MODEL_NOT_FOUND => ModelProfile {
                schema: MODEL_PROFILE_SCHEMA.to_string(),
                profile_id: profile_id.to_string(),
                bindings: Vec::new(),
            },
            Err(e) => return Err(e),
        };
        if let Some(existing) = profile.bindings.iter().find(|b| b.blake3 == blake3) {
            if existing.role != entry.role {
                return Err(model_err(
                    MODEL_ROLE_MISMATCH,
                    format!(
                        "profile `{profile_id}` binds {blake3} under stale role `{}`; the registered role is `{}`",
                        existing.role, entry.role
                    ),
                ));
            }
            return Ok((entry.role, true, false, profile.bindings.len(), 0));
        }
        profile.bindings.push(ModelProfileBinding {
            blake3: blake3.to_string(),
            role: entry.role.clone(),
        });
        let count = profile.bindings.len();
        save_profile(cache_dir, &profile)?;
        Ok((entry.role, true, true, count, 1))
    })?;
    Ok(ModelBindReceipt {
        schema: MODEL_BIND_RECEIPT_SCHEMA.to_string(),
        profile_id: profile_id.to_string(),
        blake3: blake3.to_string(),
        role,
        bound,
        changed,
        bindings_count: count,
        counters: ModelBindCounters {
            staging_writes: writes,
            requests_made: 0,
            new_world_samples: 0,
        },
    })
}

/// Removes one binding from a runtime profile.
/// Idempotent: unbinding an absent digest reports
/// `changed: false` and keeps the profile document.
pub fn unbind_model_from_profile(
    cache_dir: &Path,
    profile_id: &str,
    blake3: &str,
    grant: &MaintenanceGrant,
) -> Result<ModelBindReceipt, JobError> {
    grant.require_maintenance().map_err(|e| grant_denied(e))?;
    validate_profile_id(profile_id)?;
    if !valid_blake3_hex(blake3) {
        return Err(invalid(format!(
            "model digest `{blake3}` is not 64 lowercase hex chars"
        )));
    }
    let (role, count, changed, writes) = with_store_lock(cache_dir, |entries| {
        let registered_role = entries
            .iter()
            .find(|e| e.blake3 == blake3)
            .map(|e| e.role.clone());
        let mut profile = load_profile(cache_dir, profile_id)?;
        let before = profile.bindings.len();
        let bound = profile
            .bindings
            .iter()
            .find(|b| b.blake3 == blake3)
            .map(|b| b.role.clone());
        profile.bindings.retain(|b| b.blake3 != blake3);
        let changed = profile.bindings.len() != before;
        let writes = if changed {
            save_profile(cache_dir, &profile)?;
            1
        } else {
            0
        };
        let role = bound.or(registered_role).ok_or_else(|| {
            model_err(
                MODEL_NOT_FOUND,
                format!("digest {blake3} is neither bound nor registered"),
            )
        })?;
        Ok((role, profile.bindings.len(), changed, writes))
    })?;
    Ok(ModelBindReceipt {
        schema: MODEL_BIND_RECEIPT_SCHEMA.to_string(),
        profile_id: profile_id.to_string(),
        blake3: blake3.to_string(),
        role,
        bound: false,
        changed,
        bindings_count: count,
        counters: ModelBindCounters {
            staging_writes: writes,
            requests_made: 0,
            new_world_samples: 0,
        },
    })
}

// ---------------------------------------------------------------------------
// Mapping: extra_model_paths.yaml rendering and writing.
// ---------------------------------------------------------------------------

/// One model a mapping exposes to a workspace.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MappedModel {
    /// Blake3 of the exposed bytes.
    pub blake3: String,
    /// Filename inside the role tree (for external
    /// models, the file's own name).
    pub filename: String,
    /// Compatible role exposed.
    pub role: String,
    /// `managed` or `external`.
    pub origin: String,
}

/// Work counters of one mapping write.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ModelMapCounters {
    /// Synced YAML writes committed: 1 on success.
    pub staging_writes: u32,
    /// Requests to any source: always zero (offline).
    pub requests_made: u32,
    /// Project world samples rendered: always zero.
    pub new_world_samples: u64,
}

/// Mapping receipt: the YAML digest and the models it
/// exposes. The YAML file itself carries the absolute
/// base paths (it is a local config, not a report).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ModelMappingReceipt {
    /// Receipt schema (`saiakera.model-mapping-receipt.v1`).
    pub schema: String,
    /// Sanitized profile identity mapped.
    pub profile_id: String,
    /// Blake3 of the exact YAML bytes written.
    pub yaml_blake3: String,
    /// YAML size in bytes.
    pub yaml_bytes: u64,
    /// Models the YAML exposes, digest order.
    pub models: Vec<MappedModel>,
    /// Observed work counters.
    pub counters: ModelMapCounters,
}

fn yaml_scalar(text: &str) -> String {
    let needs_quote = text.is_empty()
        || text != text.trim()
        || text
            .chars()
            .any(|c| matches!(c, ':' | '#' | '"' | '\'' | '\\') || c.is_control())
        || text.chars().next().is_some_and(|c| {
            matches!(
                c,
                '-' | '?'
                    | ','
                    | '['
                    | ']'
                    | '{'
                    | '}'
                    | '&'
                    | '*'
                    | '!'
                    | '|'
                    | '>'
                    | '%'
                    | '@'
                    | '`'
            )
        });
    if needs_quote {
        serde_json::to_string(text).unwrap_or_else(|_| "\"\"".to_string())
    } else {
        text.to_string()
    }
}

fn verify_bound_model(cache_dir: &Path, entry: &ModelIndexEntry) -> Result<(), JobError> {
    if entry.origin == MODEL_ORIGIN_EXTERNAL {
        let stored = entry.external_path.as_deref().ok_or_else(|| {
            store_invalid(format!(
                "the external entry for {} carries no path; refusing to map it",
                entry.blake3
            ))
        })?;
        let path = Path::new(stored);
        if !path.is_file() {
            return Err(model_err(
                MODEL_NOT_FOUND,
                format!(
                    "the external model {} (`{}`) is no longer a file; refusing to map a missing model",
                    entry.filename, entry.blake3
                ),
            ));
        }
        let (size, hash) = hashed_file(path)?;
        if hash != entry.blake3 || size != entry.size_bytes {
            return Err(model_err(
                MODEL_EXTERNAL_CHANGED,
                format!(
                    "the external model `{}` now hashes to {hash} ({size} bytes), not its registered {} ({} bytes); refusing to map changed bytes",
                    entry.filename, entry.blake3, entry.size_bytes
                ),
            ));
        }
        return Ok(());
    }
    let blob = blob_path(cache_dir, &entry.role, &entry.blake3, &entry.filename);
    if !blob.is_file() || blob.is_symlink() {
        return Err(model_err(
            MODEL_NOT_FOUND,
            format!(
                "the managed blob for {} (`{}`) is missing; refusing to map an absent model",
                entry.filename, entry.blake3
            ),
        ));
    }
    let (size, hash) = hashed_file(&blob)?;
    if hash != entry.blake3 || size != entry.size_bytes {
        return Err(model_err(
            MODEL_DIGEST_MISMATCH,
            format!(
                "the managed blob for `{}` no longer verifies ({} bytes, blake3 {hash}); refusing to map tampered bytes",
                entry.filename, size
            ),
        ));
    }
    Ok(())
}

fn render_mapping(
    cache_dir: &Path,
    profile_id: &str,
) -> Result<(String, Vec<MappedModel>), JobError> {
    validate_profile_id(profile_id)?;
    let entries = load_index(cache_dir)?;
    let profile = load_profile(cache_dir, profile_id)?;
    if profile.bindings.is_empty() {
        return Err(invalid(format!(
            "profile `{profile_id}` binds no models; nothing to map"
        )));
    }
    // section -> (base_path, role -> subdir)
    let mut sections: BTreeMap<String, (String, BTreeMap<String, String>)> = BTreeMap::new();
    let mut models: Vec<MappedModel> = Vec::new();
    let shared_canonical: Option<String> =
        if entries.iter().any(|e| e.origin == MODEL_ORIGIN_MANAGED) {
            Some(
                fs::canonicalize(shared_root(cache_dir))
                    .map_err(|e| {
                        store_invalid(format!(
                            "cannot canonicalize the shared model root {}: {e}",
                            shared_root(cache_dir).display()
                        ))
                    })?
                    .display()
                    .to_string(),
            )
        } else {
            None
        };
    for binding in &profile.bindings {
        let entry = entries
            .iter()
            .find(|e| e.blake3 == binding.blake3)
            .ok_or_else(|| {
                model_err(
                    MODEL_NOT_FOUND,
                    format!(
                        "profile `{profile_id}` binds {} which is not registered in this store",
                        binding.blake3
                    ),
                )
            })?;
        if binding.role != entry.role {
            return Err(model_err(
                MODEL_ROLE_MISMATCH,
                format!(
                    "profile `{profile_id}` binds {} under role `{}`; it is registered under `{}`",
                    binding.blake3, binding.role, entry.role
                ),
            ));
        }
        verify_bound_model(cache_dir, entry)?;
        models.push(MappedModel {
            blake3: entry.blake3.clone(),
            filename: entry.filename.clone(),
            role: entry.role.clone(),
            origin: entry.origin.clone(),
        });
        if entry.origin == MODEL_ORIGIN_MANAGED {
            let base = shared_canonical.clone().ok_or_else(|| {
                store_invalid(
                    "the shared model root is unavailable for a managed mapping".to_string(),
                )
            })?;
            let section = sections
                .entry("saiakera_shared".to_string())
                .or_insert_with(|| (base, BTreeMap::new()));
            section.1.insert(entry.role.clone(), entry.role.clone());
        } else {
            let stored = entry.external_path.as_deref().unwrap_or_default();
            let parent = Path::new(stored)
                .parent()
                .map(|p| p.display().to_string())
                .unwrap_or_default();
            if parent.is_empty() {
                return Err(store_invalid(format!(
                    "the external entry for {} has no parent directory; refusing to map it",
                    entry.blake3
                )));
            }
            let name = format!("saiakera_external_{}", &entry.blake3[..16]);
            match sections.get(&name) {
                Some((existing_base, _)) if existing_base != &parent => {
                    return Err(model_err(
                        MODEL_CONFLICT,
                        format!(
                            "external sections collide for `{name}` with different base paths; refusing to guess"
                        ),
                    ));
                }
                Some(_) => {}
                None => {
                    sections.insert(name.clone(), (parent, BTreeMap::new()));
                }
            }
            if let Some(section) = sections.get_mut(&name) {
                section.1.insert(entry.role.clone(), ".".to_string());
            }
        }
    }
    let mut text = String::new();
    text.push_str(&format!(
        "# Generated by saiakera (SAI-233) for profile `{profile_id}`: shared verified model store.\n"
    ));
    text.push_str(
        "# Do not edit: regenerate with `media models map`. External models are referenced read-only; nothing under a base path is moved or deleted by saiakera.\n",
    );
    for (section_name, (base, roles)) in &sections {
        text.push_str(&format!("{}:\n", yaml_scalar(section_name)));
        text.push_str(&format!("  base_path: {}\n", yaml_scalar(base)));
        for (role, subdir) in roles {
            text.push_str(&format!(
                "  {}: {}\n",
                yaml_scalar(role),
                yaml_scalar(subdir)
            ));
        }
    }
    models.sort_by(|a, b| a.blake3.cmp(&b.blake3));
    Ok((text, models))
}

/// Renders the `extra_model_paths.yaml` document for
/// one profile read-only (SAI-233 AC1): every bound
/// model is re-verified by digest first (managed blob
/// or external file), so changed bytes fail closed
/// instead of being pointed at a workspace.
pub fn render_extra_model_paths(cache_dir: &Path, profile_id: &str) -> Result<String, JobError> {
    Ok(render_mapping(cache_dir, profile_id)?.0)
}

/// Writes the rendered mapping to `output_path`
/// atomically (synced temp + rename + directory sync
/// in the destination directory) under the store lock.
/// The destination is normally
/// `<workspace>/extra_model_paths.yaml`, the location
/// ComfyUI auto-discovers; a caller managing an
/// immutable generated workspace can instead write a
/// store-side file and pass it with ComfyUI's
/// `--extra-model-paths-config` flag.
pub fn write_extra_model_paths(
    cache_dir: &Path,
    profile_id: &str,
    output_path: &Path,
    grant: &MaintenanceGrant,
) -> Result<ModelMappingReceipt, JobError> {
    grant.require_maintenance().map_err(|e| grant_denied(e))?;
    validate_profile_id(profile_id)?;
    if output_path.as_os_str().is_empty() || output_path.is_dir() {
        return Err(invalid(format!(
            "the mapping output `{}` must be a file path, not a directory",
            output_path.display()
        )));
    }
    let parent: PathBuf = output_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."));
    if !parent.is_dir() {
        return Err(invalid(format!(
            "the mapping output directory {} does not exist; refusing to create workspace directories implicitly",
            parent.display()
        )));
    }
    let (text, models) =
        with_store_lock(cache_dir, |_entries| render_mapping(cache_dir, profile_id))?;
    let temp = parent.join(format!(".extra_model_paths-{}.tmp", std::process::id()));
    let _ = fs::remove_file(&temp);
    crate::guide::managed_write_synced(&temp, text.as_bytes(), 0o644).map_err(|e| JobError {
        code: e.code,
        message: e.message,
        path: None,
    })?;
    if let Err(e) = fs::rename(&temp, output_path) {
        let _ = fs::remove_file(&temp);
        return Err(io_failed(format!(
            "cannot commit the mapping to {}: {e}",
            output_path.display()
        )));
    }
    let _ = crate::publish::sync_dir(&parent);
    Ok(ModelMappingReceipt {
        schema: MODEL_MAPPING_RECEIPT_SCHEMA.to_string(),
        profile_id: profile_id.to_string(),
        yaml_blake3: blake3::hash(text.as_bytes()).to_hex().to_string(),
        yaml_bytes: text.len() as u64,
        models,
        counters: ModelMapCounters {
            staging_writes: 1,
            requests_made: 0,
            new_world_samples: 0,
        },
    })
}

// ---------------------------------------------------------------------------
// Read-only status.
// ---------------------------------------------------------------------------

/// One registered model as status reports it:
/// path-free (external host paths stay in the private
/// index and the generated YAML only).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ModelStatusEntry {
    /// Blake3 of the registered bytes.
    pub blake3: String,
    /// Filename inside the role tree (external: its own name).
    pub filename: String,
    /// Compatible role.
    pub role: String,
    /// Exact size in bytes.
    pub size_bytes: u64,
    /// License recorded.
    pub license: String,
    /// License acceptance recorded.
    pub license_accepted: bool,
    /// `managed` or `external`.
    pub origin: String,
    /// Whether the bytes are currently a regular file
    /// (managed blob present / external path present).
    /// Presence is not verification; mapping re-hashes.
    pub present: bool,
    /// Profiles binding this digest (sorted).
    pub referenced_by: Vec<String>,
}

/// One resumable partial present in the store.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ModelPartialInfo {
    /// Digest stem of the partial file.
    pub blake3: String,
    /// Partial size in bytes.
    pub size_bytes: u64,
}

/// Read-only store diagnostics (SAI-233): registered
/// models with origin, license position and profile
/// references, resumable partials, and honest unknowns
/// (corrupt profile documents, orphan blob files). An
/// empty store is a report, not an error.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ModelStoreStatus {
    /// Report schema (`saiakera.model-status.v1`).
    pub schema: String,
    /// Store root inspected, as text.
    pub cache_dir: String,
    /// Registered models, digest order.
    pub models: Vec<ModelStatusEntry>,
    /// Profile ids with a readable binding document.
    pub profiles: Vec<String>,
    /// Resumable partials retained for resume.
    pub partials: Vec<ModelPartialInfo>,
    /// What could not be verified from the store.
    pub unknowns: Vec<String>,
}

/// Inspects the model store read-only; writes nothing,
/// launches nothing and hashes nothing (presence is
/// stat-only — mapping is the verifying operation).
pub fn model_store_status(cache_dir: &Path) -> Result<ModelStoreStatus, JobError> {
    let entries = load_index(cache_dir)?;
    let (profiles, corrupt) = list_profiles_lenient(cache_dir);
    let mut unknowns: Vec<String> = corrupt
        .iter()
        .map(|name| format!("profile document `{name}` is unreadable; its bindings are unknown"))
        .collect();
    let mut referenced: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for profile in &profiles {
        for binding in &profile.bindings {
            referenced
                .entry(binding.blake3.clone())
                .or_default()
                .push(profile.profile_id.clone());
        }
    }
    let mut models: Vec<ModelStatusEntry> = entries
        .iter()
        .map(|entry| {
            let present = if entry.origin == MODEL_ORIGIN_EXTERNAL {
                entry
                    .external_path
                    .as_deref()
                    .map(|stored| Path::new(stored).is_file())
                    .unwrap_or(false)
            } else {
                blob_path(cache_dir, &entry.role, &entry.blake3, &entry.filename).is_file()
            };
            ModelStatusEntry {
                blake3: entry.blake3.clone(),
                filename: entry.filename.clone(),
                role: entry.role.clone(),
                size_bytes: entry.size_bytes,
                license: entry.license.clone(),
                license_accepted: entry.license_accepted,
                origin: entry.origin.clone(),
                present,
                referenced_by: referenced.get(&entry.blake3).cloned().unwrap_or_default(),
            }
        })
        .collect();
    models.sort_by(|a, b| a.blake3.cmp(&b.blake3));

    let mut partials: Vec<ModelPartialInfo> = Vec::new();
    if let Ok(read) = fs::read_dir(downloads_root(cache_dir)) {
        for entry in read.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if let Some(stem) = name.strip_suffix(".part") {
                partials.push(ModelPartialInfo {
                    blake3: stem.to_string(),
                    size_bytes: entry.metadata().map(|m| m.len()).unwrap_or(0),
                });
            }
        }
    }
    partials.sort_by(|a, b| a.blake3.cmp(&b.blake3));

    // Orphan blob files (present under shared/ but not
    // indexed) are unknowns, never silently dropped.
    let indexed: BTreeSet<&str> = entries.iter().map(|e| e.blake3.as_str()).collect();
    if let Ok(roles) = fs::read_dir(shared_root(cache_dir)) {
        for role_dir in roles.flatten() {
            if !role_dir.path().is_dir() {
                continue;
            }
            let Ok(digests) = fs::read_dir(role_dir.path()) else {
                continue;
            };
            for digest_dir in digests.flatten() {
                let digest_name = digest_dir.file_name().to_string_lossy().into_owned();
                if digest_dir.path().is_dir() && !indexed.contains(digest_name.as_str()) {
                    unknowns.push(format!(
                        "blob directory `{digest_name}` under `{}` is not in the index; it is retained unobserved",
                        role_dir.file_name().to_string_lossy()
                    ));
                }
            }
        }
    }

    Ok(ModelStoreStatus {
        schema: MODEL_STATUS_SCHEMA.to_string(),
        cache_dir: cache_dir.display().to_string(),
        models,
        profiles: profiles
            .iter()
            .map(|p| p.profile_id.clone())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect(),
        partials,
        unknowns,
    })
}

// ---------------------------------------------------------------------------
// Garbage collection (SAI-217 semantics over model references).
// ---------------------------------------------------------------------------

/// One GC request (SAI-233 AC3). `projects` are
/// registered project directories scanned for
/// `saiakera-models.json` pin files; `job_stores` are
/// job-store directories scanned read-only for live
/// ComfyUI jobs. `today` is the caller-injected
/// reference date for stale-lease checks and the plan
/// digest.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModelGcRequest {
    /// Private model store root (ComfyUI cache root).
    pub cache_dir: PathBuf,
    /// Projects whose pin files protect digests.
    pub projects: Vec<PathBuf>,
    /// Job-store directories scanned for live leases.
    pub job_stores: Vec<PathBuf>,
    /// Reference date (`YYYY-MM-DD`).
    pub today: String,
}

/// Work counters of one GC plan or apply.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ModelGcCounters {
    /// Registered models scanned.
    pub models_scanned: usize,
    /// Readable profile documents scanned.
    pub profiles_scanned: usize,
    /// Registered projects scanned for pins.
    pub projects_scanned: usize,
    /// Job stores actually read for leases.
    pub job_stores_scanned: usize,
    /// Live ComfyUI job leases found.
    pub leases_found: usize,
    /// Requests made: GC planning is offline, always zero.
    pub requests_made: u32,
    /// Project world samples rendered: always zero.
    pub new_world_samples: u64,
}

/// One model as a GC plan sees it (SAI-233 AC3):
/// `retained` with every blocking reason, or
/// `removable` (reason `unused`). Reason tokens:
/// `profile_binding`, `project_pin`, `job_lease_active`,
/// `job_lease_stale`, `external_ownership`,
/// `unknown_ownership`, `unreachable_reference`,
/// `unverified_contents`, `unused`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ModelGcEntry {
    /// Model digest (for orphan files, the directory name).
    pub blake3: String,
    /// Filename inside the role tree (orphans: disk name).
    pub filename: String,
    /// Registered role (`unknown` for orphans outside a role dir).
    pub role: String,
    /// `managed` or `external`.
    pub origin: String,
    /// Exact bytes (index size; disk size for orphans).
    pub size_bytes: u64,
    /// `retained` or `removable`.
    pub status: String,
    /// Every reason for that status, in check order.
    pub reasons: Vec<String>,
    /// Profiles binding this digest (sorted).
    pub profiles: Vec<String>,
}

/// The GC dry-run plan (SAI-233 AC3): retained and
/// removable models with reasons, expected recoverable
/// bytes, unreachable references and the digest apply
/// must present unchanged. Read-only: writes nothing,
/// hashes nothing (presence/size only — mapping is
/// the verifying operation), launches nothing.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ModelGcPlan {
    /// Plan schema (`saiakera.model-gc-plan.v1`).
    pub schema: String,
    /// Always true: planning deletes nothing.
    pub read_only: bool,
    /// Every entry classified, digest order.
    pub entries: Vec<ModelGcEntry>,
    /// Entries whose status is `retained`.
    pub retained_count: usize,
    /// Entries whose status is `removable`.
    pub removable_count: usize,
    /// Bytes an apply would reclaim from the removable set.
    pub expected_recoverable_bytes: u64,
    /// External entries (always retained, never deleted).
    pub external_count: usize,
    /// Bytes held by resumable partials (never GC candidates).
    pub partial_bytes: u64,
    /// Labels of named projects that were unreachable.
    pub unreachable_projects: Vec<String>,
    /// Labels of named job stores that were unreachable.
    pub unreachable_job_stores: Vec<String>,
    /// What could not be verified (corrupt profiles, orphans).
    pub unknowns: Vec<String>,
    /// Digest over entries, pins, leases, unreachable
    /// references and date: what apply re-derives.
    pub plan_digest: String,
    /// How retained models become removable, and how a
    /// removed model is restored (re-download under a
    /// new reviewed plan).
    pub recovery: String,
    /// Observed work counters.
    pub counters: ModelGcCounters,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ModelPinsFile {
    schema: String,
    digests: Vec<String>,
}

/// Path-free label for an unreachable project/store in
/// GC reports (SAI-217 precedent): a digest prefix of
/// its canonical (or declared) path.
fn path_label(prefix: &str, path: &Path) -> String {
    let canonical = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let digest = blake3::hash(canonical.to_string_lossy().as_bytes())
        .to_hex()
        .to_string();
    format!("{prefix}-{}", &digest[..16])
}

struct LeaseInfo {
    label: String,
    stale: bool,
}

/// Scans job stores read-only for live ComfyUI leases:
/// non-terminal records on a ComfyUI backend. Stale
/// (`unknown` state or expired) leases protect exactly
/// like active ones (SAI-217 fail-closed rule). An
/// unreadable store is unreachable: callers retain
/// everything it might cover.
fn scan_comfy_leases(job_stores: &[PathBuf], today: &str) -> (Vec<LeaseInfo>, Vec<String>, usize) {
    let mut leases: Vec<LeaseInfo> = Vec::new();
    let mut unreachable: Vec<String> = Vec::new();
    let mut scanned = 0usize;
    for store in job_stores {
        match crate::jobs::load_ledger_readonly(store) {
            Ok(Some(ledger)) => {
                scanned += 1;
                for record in &ledger.records {
                    if record.state.is_terminal() {
                        continue;
                    }
                    if !crate::media_comfy::is_comfy_backend(&record.intention.backend) {
                        continue;
                    }
                    let stale = record.state == crate::jobs::JobState::Unknown
                        || !crate::calendar::is_valid_date(&record.intention.expires_on)
                        || record.intention.expires_on.as_str() < today;
                    leases.push(LeaseInfo {
                        label: format!("{}:{}", record.job_id, record.state.name()),
                        stale,
                    });
                }
            }
            Ok(None) => {
                scanned += 1;
            }
            Err(_) => {
                unreachable.push(path_label("job-store", store));
            }
        }
    }
    (leases, unreachable, scanned)
}

fn scan_project_pins(projects: &[PathBuf]) -> (BTreeSet<String>, Vec<String>, usize) {
    let mut digests: BTreeSet<String> = BTreeSet::new();
    let mut unreachable: Vec<String> = Vec::new();
    let mut scanned = 0usize;
    for project in projects {
        let canonical = match fs::canonicalize(project) {
            Ok(path) if path.is_dir() => path,
            _ => {
                unreachable.push(path_label("project", project));
                continue;
            }
        };
        scanned += 1;
        let pins_path = canonical.join("saiakera-models.json");
        if !pins_path.exists() {
            continue;
        }
        let parsed: Result<ModelPinsFile, JobError> = (|| {
            let doc: ModelPinsFile = read_document(&pins_path, "model pins")?;
            if doc.schema != MODEL_PINS_SCHEMA {
                return Err(store_invalid(format!(
                    "the pin file {} is not a {MODEL_PINS_SCHEMA} document",
                    pins_path.display()
                )));
            }
            for digest in &doc.digests {
                if !valid_blake3_hex(digest) {
                    return Err(store_invalid(format!(
                        "the pin file {} carries a malformed digest `{digest}`",
                        pins_path.display()
                    )));
                }
            }
            Ok(doc)
        })();
        match parsed {
            Ok(doc) => {
                digests.extend(doc.digests);
            }
            Err(_) => {
                unreachable.push(path_label("project", project));
            }
        }
    }
    (digests, unreachable, scanned)
}

/// Computes the GC dry-run plan (SAI-233 AC3). Pure
/// snapshot reads: index and profile documents are
/// whole-file atomic documents, ledgers load
/// read-only, pins are small JSON files. Nothing is
/// written, hashed, moved or deleted.
pub fn plan_model_gc(request: &ModelGcRequest) -> Result<ModelGcPlan, JobError> {
    if !crate::calendar::is_valid_date(&request.today) {
        return Err(invalid(format!(
            "today `{}` is not a YYYY-MM-DD date",
            request.today
        )));
    }
    let cache_dir = &request.cache_dir;
    let entries_index = load_index(cache_dir)?;
    let (profiles, corrupt_profiles) = list_profiles_lenient(cache_dir);
    let (pin_digests, unreachable_projects, projects_scanned) =
        scan_project_pins(&request.projects);
    let (leases, unreachable_job_stores, job_stores_scanned) =
        scan_comfy_leases(&request.job_stores, &request.today);

    let mut unknowns: Vec<String> = corrupt_profiles
        .iter()
        .map(|name| format!("profile document `{name}` is unreadable; its bindings are unknown"))
        .collect();
    let retain_all_unreachable = !corrupt_profiles.is_empty()
        || !unreachable_projects.is_empty()
        || !unreachable_job_stores.is_empty();

    let mut profile_refs: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for profile in &profiles {
        for binding in &profile.bindings {
            profile_refs
                .entry(binding.blake3.clone())
                .or_default()
                .push(profile.profile_id.clone());
        }
    }
    for refs in profile_refs.values_mut() {
        refs.sort();
    }
    let external_digests: BTreeSet<String> = entries_index
        .iter()
        .filter(|e| e.origin == MODEL_ORIGIN_EXTERNAL)
        .map(|e| e.blake3.clone())
        .collect();
    let has_active_lease = leases.iter().any(|lease| !lease.stale);
    let has_stale_lease = leases.iter().any(|lease| lease.stale);

    let mut plan_entries: Vec<ModelGcEntry> = Vec::new();
    for entry in &entries_index {
        let mut reasons: Vec<String> = Vec::new();
        let refs = profile_refs.get(&entry.blake3).cloned().unwrap_or_default();
        if entry.origin == MODEL_ORIGIN_EXTERNAL {
            reasons.push("external_ownership".to_string());
            let present = entry
                .external_path
                .as_deref()
                .map(|stored| Path::new(stored).is_file())
                .unwrap_or(false);
            if !present {
                reasons.push("unverified_contents".to_string());
                unknowns.push(format!(
                    "the external model {} (`{}`) is no longer a file; its index entry is retained for reconciliation",
                    entry.filename, entry.blake3
                ));
            }
        } else {
            if !refs.is_empty() {
                reasons.push("profile_binding".to_string());
            }
            if pin_digests.contains(&entry.blake3) {
                reasons.push("project_pin".to_string());
            }
            if has_active_lease {
                reasons.push("job_lease_active".to_string());
            }
            if has_stale_lease {
                reasons.push("job_lease_stale".to_string());
            }
            if external_digests.contains(&entry.blake3) {
                reasons.push("external_ownership".to_string());
            }
            let blob = blob_path(cache_dir, &entry.role, &entry.blake3, &entry.filename);
            let verified_shape = blob.is_file()
                && !blob.is_symlink()
                && fs::metadata(&blob).map(|m| m.len()).unwrap_or(0) == entry.size_bytes;
            if !verified_shape {
                reasons.push("unverified_contents".to_string());
            }
        }
        if retain_all_unreachable && entry.origin != MODEL_ORIGIN_EXTERNAL {
            reasons.push("unreachable_reference".to_string());
        }
        let (status, reasons) = if reasons.is_empty() {
            ("removable".to_string(), vec!["unused".to_string()])
        } else {
            ("retained".to_string(), reasons)
        };
        plan_entries.push(ModelGcEntry {
            blake3: entry.blake3.clone(),
            filename: entry.filename.clone(),
            role: entry.role.clone(),
            origin: entry.origin.clone(),
            size_bytes: entry.size_bytes,
            status,
            reasons,
            profiles: refs,
        });
    }

    // Orphan blob files: present under shared/ with no
    // index entry. Always retained (unknown ownership);
    // apply never deletes what the index does not own.
    let indexed: BTreeSet<&str> = entries_index.iter().map(|e| e.blake3.as_str()).collect();
    if let Ok(roles) = fs::read_dir(shared_root(cache_dir)) {
        for role_dir in roles.flatten() {
            let role_name = role_dir.file_name().to_string_lossy().into_owned();
            if !role_dir.path().is_dir() || role_dir.path().is_symlink() {
                continue;
            }
            let Ok(digests) = fs::read_dir(role_dir.path()) else {
                continue;
            };
            for digest_dir in digests.flatten() {
                if !digest_dir.path().is_dir() || digest_dir.path().is_symlink() {
                    continue;
                }
                let digest_name = digest_dir.file_name().to_string_lossy().into_owned();
                if indexed.contains(digest_name.as_str()) {
                    continue;
                }
                unknowns.push(format!(
                    "blob directory `{digest_name}` under `{role_name}` is not in the index; it is retained unobserved"
                ));
                if let Ok(files) = fs::read_dir(digest_dir.path()) {
                    for file in files.flatten() {
                        let meta = file.metadata().ok();
                        plan_entries.push(ModelGcEntry {
                            blake3: digest_name.clone(),
                            filename: file.file_name().to_string_lossy().into_owned(),
                            role: role_name.clone(),
                            origin: MODEL_ORIGIN_MANAGED.to_string(),
                            size_bytes: meta.map(|m| m.len()).unwrap_or(0),
                            status: "retained".to_string(),
                            reasons: vec!["unknown_ownership".to_string()],
                            profiles: Vec::new(),
                        });
                    }
                }
            }
        }
    }
    plan_entries.sort_by(|a, b| {
        a.blake3
            .cmp(&b.blake3)
            .then_with(|| a.filename.cmp(&b.filename))
    });

    let mut partial_bytes: u64 = 0;
    if let Ok(read) = fs::read_dir(downloads_root(cache_dir)) {
        for entry in read.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.ends_with(".part") {
                partial_bytes =
                    partial_bytes.saturating_add(entry.metadata().map(|m| m.len()).unwrap_or(0));
            }
        }
    }

    let retained_count = plan_entries
        .iter()
        .filter(|e| e.status == "retained")
        .count();
    let removable: Vec<&ModelGcEntry> = plan_entries
        .iter()
        .filter(|e| e.status == "removable")
        .collect();
    let expected_recoverable_bytes: u64 = removable.iter().map(|e| e.size_bytes).sum();
    let external_count = entries_index
        .iter()
        .filter(|e| e.origin == MODEL_ORIGIN_EXTERNAL)
        .count();

    let lease_basis: Vec<Value> = leases
        .iter()
        .map(|lease| serde_json::json!([lease.label, lease.stale]))
        .collect();
    let pin_basis: Vec<Value> = pin_digests
        .iter()
        .map(|digest| Value::String(digest.clone()))
        .collect();
    let entry_basis: Vec<Value> = plan_entries
        .iter()
        .map(|entry| {
            serde_json::json!([
                entry.blake3,
                entry.filename,
                entry.role,
                entry.origin,
                entry.size_bytes,
                entry.status,
                entry.reasons,
                entry.profiles,
            ])
        })
        .collect();
    let plan_digest = canonical_digest(&serde_json::json!({
        "entries": entry_basis,
        "pins": pin_basis,
        "leases": lease_basis,
        "unreachable_projects": unreachable_projects,
        "unreachable_job_stores": unreachable_job_stores,
        "corrupt_profiles": corrupt_profiles,
        "partial_bytes": partial_bytes,
        "today": request.today,
    }));

    Ok(ModelGcPlan {
        schema: MODEL_GC_PLAN_SCHEMA.to_string(),
        read_only: true,
        retained_count,
        removable_count: removable.len(),
        expected_recoverable_bytes,
        external_count,
        partial_bytes,
        unreachable_projects,
        unreachable_job_stores,
        unknowns,
        plan_digest,
        recovery: "a retained model becomes removable when its last profile binding and project pin are removed, no live ComfyUI job leases the store, and unreachable references are reconciled; a removed model is restored by re-downloading it under a new reviewed plan (external files are never removed)".to_string(),
        entries: plan_entries,
        counters: ModelGcCounters {
            models_scanned: entries_index.len(),
            profiles_scanned: profiles.len(),
            projects_scanned,
            job_stores_scanned,
            leases_found: leases.len(),
            requests_made: 0,
            new_world_samples: 0,
        },
    })
}

/// One version a GC apply actually removed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ModelRemovedVersion {
    /// Model digest removed.
    pub blake3: String,
    /// Filename removed.
    pub filename: String,
    /// Bytes actually deleted for this model.
    pub size_bytes: u64,
}

/// Successful GC apply report (SAI-233 AC3): what was
/// removed, actual bytes reclaimed against the reviewed
/// expectation, and the external entries preserved
/// (their files are never touched).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ModelGcReport {
    /// Report schema (`saiakera.model-gc.v1`).
    pub schema: String,
    /// Models removed by this call, digest order.
    pub removed: Vec<ModelRemovedVersion>,
    /// Bytes actually reclaimed by this call.
    pub bytes_reclaimed: u64,
    /// Recoverable bytes of the rechecked reviewed plan.
    pub expected_recoverable_bytes: u64,
    /// External entries preserved untouched.
    pub external_preserved: usize,
    /// Blake3 of the committed history document.
    pub receipt_digest: String,
    /// Observed work counters of the rechecked plan.
    pub counters: ModelGcCounters,
}

/// Applies a reviewed GC plan (SAI-233 AC3): requires
/// the maintenance grant and the exact dry-run digest;
/// re-derives the plan under the cache lock and only
/// then deletes managed blobs classified removable,
/// dropping their index entries and recording one
/// history receipt per removal. Referenced, leased,
/// pinned, external and unknown-ownership models are
/// retained by construction — apply deletes nothing
/// the rechecked plan retained.
pub fn apply_model_gc(
    request: &ModelGcRequest,
    presented_plan_digest: &str,
    grant: &MaintenanceGrant,
) -> Result<ModelGcReport, JobError> {
    grant.require_maintenance().map_err(|e| grant_denied(e))?;
    if !crate::calendar::is_valid_date(&request.today) {
        return Err(invalid(format!(
            "today `{}` is not a YYYY-MM-DD date",
            request.today
        )));
    }
    let cache_dir = request.cache_dir.clone();
    fs::create_dir_all(&cache_dir).map_err(|e| {
        io_failed(format!(
            "cannot create the model store {}: {e}",
            cache_dir.display()
        ))
    })?;
    let _lock = crate::guide::managed_acquire_cache_lock(&cache_dir).map_err(|e| JobError {
        code: e.code,
        message: e.message,
        path: None,
    })?;
    ensure_models_dirs(&cache_dir)?;
    let plan = plan_model_gc(request)?;
    if presented_plan_digest != plan.plan_digest {
        return Err(model_err(
            MODEL_STALE_PLAN,
            format!(
                "GC plan digest `{presented_plan_digest}` does not match the re-derived plan `{}`; re-run the dry-run and review the new digest before applying — nothing was deleted",
                plan.plan_digest
            ),
        ));
    }
    let mut entries = load_index(&cache_dir)?;
    let removable: Vec<ModelGcEntry> = plan
        .entries
        .iter()
        .filter(|e| e.status == "removable" && e.origin == MODEL_ORIGIN_MANAGED)
        .cloned()
        .collect();
    let mut removed: Vec<ModelRemovedVersion> = Vec::new();
    let mut bytes_reclaimed: u64 = 0;
    for target in &removable {
        let Some(entry) = entries.iter().find(|e| e.blake3 == target.blake3).cloned() else {
            continue;
        };
        let blob = blob_path(&cache_dir, &entry.role, &entry.blake3, &entry.filename);
        let meta = fs::symlink_metadata(&blob).map_err(|e| {
            io_failed(format!(
                "cannot stat the removable blob {}: {e}",
                blob.display()
            ))
        })?;
        if meta.file_type().is_symlink() || !meta.is_file() {
            return Err(store_invalid(format!(
                "the removable blob {} is not a regular file; refusing to delete through a substituted path",
                blob.display()
            )));
        }
        let actual = meta.len();
        fs::remove_file(&blob).map_err(|e| {
            io_failed(format!(
                "cannot delete the removable blob {}: {e}",
                blob.display()
            ))
        })?;
        bytes_reclaimed = bytes_reclaimed.saturating_add(actual);
        if let Some(digest_dir) = blob.parent() {
            let _ = fs::remove_dir(digest_dir);
            if let Some(role_dir) = digest_dir.parent() {
                let _ = crate::publish::sync_dir(role_dir);
                let _ = fs::remove_dir(role_dir);
                if let Some(shared) = role_dir.parent() {
                    let _ = crate::publish::sync_dir(shared);
                }
            }
        }
        entries.retain(|e| e.blake3 != target.blake3);
        removed.push(ModelRemovedVersion {
            blake3: target.blake3.clone(),
            filename: target.filename.clone(),
            size_bytes: actual,
        });
    }
    if !removed.is_empty() {
        save_index(&cache_dir, entries)?;
        for gone in &removed {
            append_history(
                &cache_dir,
                ModelHistoryReceipt {
                    schema: MODEL_HISTORY_SCHEMA.to_string(),
                    kind: "gc-remove".to_string(),
                    date: request.today.clone(),
                    blake3: gone.blake3.clone(),
                    filename: gone.filename.clone(),
                    size_bytes: gone.size_bytes,
                    requests_made: 0,
                    new_world_samples: 0,
                },
            )?;
        }
    }
    let external_preserved = load_index(&cache_dir)?
        .iter()
        .filter(|e| e.origin == MODEL_ORIGIN_EXTERNAL)
        .count();
    Ok(ModelGcReport {
        schema: MODEL_GC_SCHEMA.to_string(),
        removed,
        bytes_reclaimed,
        expected_recoverable_bytes: plan.expected_recoverable_bytes,
        external_preserved,
        receipt_digest: history_digest(&cache_dir),
        counters: plan.counters.clone(),
    })
}

// ---------------------------------------------------------------------------
// Creative model profiles (SAI-235, key M06): a pinned
// manifest resolving model roles/versions, custom node
// packages and recipe dependencies into one lock-shaped
// document. The profile *references* exact identities —
// artifact digests owned by this store (P04, SAI-233),
// the platform runtime lock owned by environment
// resolution (P03, SAI-230) — and duplicates neither: no
// auto-install, no weight loading in Rust, no network.
// ---------------------------------------------------------------------------

/// Schema of the pinned creative model profile (SAI-235).
pub const MODEL_CREATIVE_PROFILE_SCHEMA: &str = "saiakera.model-creative-profile.v1";
/// Schema of the offline profile resolution report.
pub const MODEL_CREATIVE_RESOLUTION_SCHEMA: &str = "saiakera.model-creative-resolution.v1";
/// Schema of the profile save/rollback receipt.
pub const MODEL_CREATIVE_RECEIPT_SCHEMA: &str = "saiakera.model-creative-receipt.v1";
/// Stable code: a retained profile revision was requested
/// for rollback but does not exist; nothing changed.
pub const MODEL_PROFILE_REVISION_NOT_FOUND: &str = "comfy_model_profile_revision_not_found";
/// Maximum model entries in one creative profile.
pub const MAX_CREATIVE_PROFILE_MODELS: usize = 64;
/// Maximum declared Python requirements in one profile.
pub const MAX_CREATIVE_PROFILE_PYTHON_REQUIREMENTS: usize = 128;
/// Maximum recipe requirement nodes pinned beside a profile.
pub const MAX_CREATIVE_PROFILE_REQUIREMENT_NODES: usize = 512;
/// License spelling that stays honestly unknown (AC4/AC5).
pub const UNKNOWN_LICENSE: &str = "unknown";

/// One model role pinned by a creative profile: the exact
/// artifact identity (Blake3 when known; absent stays
/// `unknown_hash` at resolution, never upgraded), its
/// role and filename, and the license declared for it
/// with explicit acceptance. Storage stays P04's: the
/// entry names bytes the shared store owns or not.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CreativeProfileModel {
    /// Compatible ComfyUI role (see [`SUPPORTED_MODEL_ROLES`]).
    pub role: String,
    /// Single-component filename inside the role tree.
    pub filename: String,
    /// Pinned Blake3 of the exact bytes; absent means the
    /// hash is unknown and resolution can never claim
    /// `verified` for this entry (AC4).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_blake3: Option<String>,
    /// Exact byte size when pinned; re-verified.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_size_bytes: Option<u64>,
    /// License declared for this model (`unknown` stays
    /// unknown; never invented).
    pub license: String,
    /// Explicit license acceptance; resolution blocks
    /// the entry while this is false.
    pub license_accepted: bool,
}

/// Exact reference to the SAI-230 platform runtime lock
/// (P03 owns environment resolution): aggregate lock
/// digest plus the native `uv.lock` digest it captures,
/// and the environment triple it was captured under.
/// Empty digests mean *unpinned* (both empty, reported
/// as an unknown), never a guessed lock.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CreativeProfileLockRef {
    /// `ComfyRuntimeLock::lock_digest`; empty when unpinned.
    pub lock_digest: String,
    /// Native lock Blake3 the aggregate references.
    pub native_lock_digest_blake3: String,
    /// Platform identity the lock was captured for.
    pub platform: String,
    /// Python identity or `requires-python` expression.
    pub python: String,
    /// Torch identity, or `unknown`.
    pub torch: String,
}

impl CreativeProfileLockRef {
    /// Whether this reference pins a lock at all.
    pub fn is_pinned(&self) -> bool {
        !self.lock_digest.is_empty() || !self.native_lock_digest_blake3.is_empty()
    }

    /// An unpinned reference: resolution reports the lock
    /// as not observed instead of inventing one.
    pub fn unpinned(platform: impl Into<String>) -> Self {
        Self {
            lock_digest: String::new(),
            native_lock_digest_blake3: String::new(),
            platform: platform.into(),
            python: "unknown".to_string(),
            torch: "unknown".to_string(),
        }
    }
}

/// Exact recipe reference beside a profile (SAI-231 owns
/// recipe semantics): recipe identity and version, the
/// catalog revision the pinned requirements were derived
/// under (empty when unpinned), and the canonical
/// requirements digest the profile binds.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CreativeProfileRecipeRef {
    /// Recipe identity (`character-portrait`).
    pub recipe_id: String,
    /// Recipe version; another version is another profile.
    pub recipe_version: String,
    /// Pinned catalog revision; empty stays unpinned.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub catalog_revision: String,
    /// Blake3 of the canonical requirements document.
    pub requirements_digest: String,
}

/// The pinned creative model profile (SAI-235 AC1/AC5):
/// model roles with exact artifact identities and
/// licenses, custom node-pack pins, Python requirements,
/// the recipe dependency requirements document, and the
/// platform lock reference — one manifest, digest-bound,
/// reproducible offline (AC4). It installs nothing and
/// loads no weights; resolution only reports.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CreativeModelProfile {
    /// Profile schema (`saiakera.model-creative-profile.v1`).
    pub schema: String,
    /// Sanitized profile identity (store profile rules).
    pub profile_id: String,
    /// Profile version; revisions are immutable and
    /// retained for rollback (AC3).
    pub profile_version: String,
    /// Exact platform-lock reference (P03).
    pub platform_lock: CreativeProfileLockRef,
    /// Recipe reference, when the profile serves a recipe.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recipe: Option<CreativeProfileRecipeRef>,
    /// Model roles pinned by this profile.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub models: Vec<CreativeProfileModel>,
    /// Custom node-pack pins, exact versions (SAI-230 shape).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub node_pins: Vec<crate::media_deps::NodePackPin>,
    /// Python requirements declared for the resolution.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub python_requirements: Vec<String>,
    /// Recipe dependencies (`saiakera.comfy-graph-requirements.v1`)
    /// pinned beside the profile; catalog drift is
    /// judged against its revision (AC3).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requirements: Option<crate::media_comfy::ComfyGraphRequirements>,
}

/// Canonical Blake3 of a requirements document: what a
/// recipe reference binds, independent of field order in
/// the source that produced it.
pub fn creative_requirements_digest(
    requirements: &crate::media_comfy::ComfyGraphRequirements,
) -> String {
    canonical_digest(&serde_json::to_value(requirements).unwrap_or(Value::Null))
}

fn validate_profile_version(version: &str) -> Result<(), JobError> {
    let ok = !version.is_empty()
        && version.chars().count() <= 64
        && !version
            .chars()
            .any(|c| c.is_control() || c == '/' || c == '\\');
    if !ok {
        return Err(invalid(format!(
            "profile version `{version}` must be 1..=64 chars without control characters or path separators"
        )));
    }
    Ok(())
}

impl CreativeModelProfile {
    /// Blake3 of the canonical manifest: revisions,
    /// rollbacks and offline reproductions bind this
    /// exact identity.
    pub fn profile_digest(&self) -> String {
        canonical_digest(&serde_json::to_value(self).unwrap_or(Value::Null))
    }

    /// Validates the manifest as data: published schema,
    /// bounded counts, supported roles, single filenames,
    /// license spellings, valid pinned hashes, no
    /// duplicate (role, filename), no digest registered
    /// under two roles/filenames, no pack pinned at two
    /// versions, and a coherent (both-empty or both-valid)
    /// platform-lock reference. A recipe reference must
    /// bind the pinned requirements document when both
    /// ride along.
    ///
    /// # Errors
    /// [`MODEL_INVALID_REQUEST`] for malformed data;
    /// [`MODEL_CONFLICT`] for the duplicate attributions.
    pub fn validate(&self) -> Result<(), JobError> {
        if self.schema != MODEL_CREATIVE_PROFILE_SCHEMA {
            return Err(invalid(format!(
                "creative profile schema `{}` is not {MODEL_CREATIVE_PROFILE_SCHEMA}",
                self.schema
            )));
        }
        validate_profile_id(&self.profile_id)?;
        validate_profile_version(&self.profile_version)?;
        let lock = &self.platform_lock;
        let pinned_pair = (
            lock.lock_digest.is_empty(),
            lock.native_lock_digest_blake3.is_empty(),
        );
        if pinned_pair.0 != pinned_pair.1 {
            return Err(invalid(
                "the platform lock reference must pin both digests or neither; a half-pinned lock is not an identity",
            ));
        }
        if lock.is_pinned()
            && (!valid_blake3_hex(&lock.lock_digest)
                || !valid_blake3_hex(&lock.native_lock_digest_blake3))
        {
            return Err(invalid(
                "pinned platform lock digests must be 64 lowercase hex chars",
            ));
        }
        if self.models.len() > MAX_CREATIVE_PROFILE_MODELS {
            return Err(invalid(format!(
                "a creative profile pins at most {MAX_CREATIVE_PROFILE_MODELS} model entries"
            )));
        }
        let mut seen_slots: BTreeSet<(&str, &str)> = BTreeSet::new();
        let mut seen_digests: BTreeMap<&str, (&str, &str)> = BTreeMap::new();
        for model in &self.models {
            validate_role(&model.role)?;
            validate_filename(&model.filename)?;
            validate_license(&model.license)?;
            if let Some(digest) = &model.expected_blake3
                && !valid_blake3_hex(digest)
            {
                return Err(invalid(format!(
                    "pinned model hash `{digest}` is not 64 lowercase hex chars; omit it to keep the hash unknown"
                )));
            }
            if !seen_slots.insert((&model.role, &model.filename)) {
                return Err(model_err(
                    MODEL_CONFLICT,
                    format!(
                        "model slot {}/{} is pinned twice; one exact entry per role and filename",
                        model.role, model.filename
                    ),
                ));
            }
            if let Some(digest) = &model.expected_blake3 {
                match seen_digests.get(digest.as_str()) {
                    Some(&(role, filename)) if role != model.role || filename != model.filename => {
                        return Err(model_err(
                            MODEL_CONFLICT,
                            format!(
                                "digest {digest} is pinned under two identities ({role}/{filename} and {}/{}); exact identities never share",
                                model.role, model.filename
                            ),
                        ));
                    }
                    _ => {
                        seen_digests.insert(digest, (&model.role, &model.filename));
                    }
                }
            }
        }
        if self.python_requirements.len() > MAX_CREATIVE_PROFILE_PYTHON_REQUIREMENTS {
            return Err(invalid(format!(
                "a creative profile declares at most {MAX_CREATIVE_PROFILE_PYTHON_REQUIREMENTS} Python requirements"
            )));
        }
        for requirement in &self.python_requirements {
            if requirement.trim().is_empty() || requirement.chars().count() > 512 {
                return Err(invalid(
                    "a Python requirement must be 1..=512 chars and never blank",
                ));
            }
        }
        let mut pin_versions: BTreeMap<&str, &str> = BTreeMap::new();
        for pin in &self.node_pins {
            if pin.pack.trim().is_empty() || pin.version.trim().is_empty() {
                return Err(invalid(
                    "a node-pack pin needs a non-empty pack and version",
                ));
            }
            match pin_versions.get(pin.pack.as_str()) {
                Some(&seen) if seen != pin.version => {
                    return Err(model_err(
                        MODEL_CONFLICT,
                        format!(
                            "node pack `{}` is pinned at two versions ({seen} and {}); split the profiles instead of choosing",
                            pin.pack, pin.version
                        ),
                    ));
                }
                _ => {
                    pin_versions.insert(&pin.pack, &pin.version);
                }
            }
        }
        if let Some(requirements) = &self.requirements {
            if requirements.schema != crate::media_comfy::COMFY_GRAPH_REQUIREMENTS_SCHEMA {
                return Err(invalid(format!(
                    "pinned requirements schema `{}` is not {}",
                    requirements.schema,
                    crate::media_comfy::COMFY_GRAPH_REQUIREMENTS_SCHEMA
                )));
            }
            if requirements.nodes.len() > MAX_CREATIVE_PROFILE_REQUIREMENT_NODES {
                return Err(invalid(format!(
                    "pinned requirements exceed {MAX_CREATIVE_PROFILE_REQUIREMENT_NODES} nodes"
                )));
            }
        }
        if let (Some(recipe), Some(requirements)) = (&self.recipe, &self.requirements) {
            if recipe.recipe_id.trim().is_empty() || recipe.recipe_version.trim().is_empty() {
                return Err(invalid("a recipe reference needs recipe id and version"));
            }
            let bound = creative_requirements_digest(requirements);
            if !recipe.requirements_digest.is_empty() && recipe.requirements_digest != bound {
                return Err(model_err(
                    MODEL_STALE_PLAN,
                    "the recipe reference does not bind the pinned requirements document; the manifest is stale or tampered",
                ));
            }
        }
        Ok(())
    }
}

/// Parses one pinned manifest from bytes (the offline
/// reproduction entry, AC4): size-bounded, strict fields,
/// then full validation. Parsing never touches the store,
/// the network or any tool.
pub fn parse_creative_profile(bytes: &[u8]) -> Result<CreativeModelProfile, JobError> {
    if bytes.len() as u64 > MODEL_DOCUMENT_MAX_BYTES {
        return Err(invalid("the creative profile manifest is oversized"));
    }
    let profile: CreativeModelProfile = serde_json::from_slice(bytes)
        .map_err(|e| invalid(format!("the creative profile manifest does not parse: {e}")))?;
    profile.validate()?;
    Ok(profile)
}

/// One model entry after offline resolution against the
/// shared store: exact status, separate license status,
/// and observed facts. `verified` requires a pinned hash
/// matching the store entry by digest (role, filename,
/// size and license all agree) with the bytes re-hashed
/// at their store path; anything less is reported, never
/// upgraded (AC2/AC4).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CreativeModelResolution {
    /// Pinned role.
    pub role: String,
    /// Pinned filename.
    pub filename: String,
    /// Pinned hash, or `unknown` when the manifest pins none.
    pub expected_blake3: String,
    /// `verified`, `missing`, `digest_mismatch`,
    /// `role_mismatch`, `unknown_hash` or `unverified`.
    pub status: String,
    /// `matched`, `mismatch`, `unknown`, `not_accepted`
    /// or `not_checked` (no store entry to compare).
    pub license_status: String,
    /// License the store recorded for the matched entry.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observed_license: Option<String>,
    /// Exact size the store recorded for the matched entry.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observed_size_bytes: Option<u64>,
    /// One-line attribution of the verdict.
    pub detail: String,
}

/// One node-pack pin after comparison with the observed
/// platform lock (P03): matched, version mismatch,
/// missing from the lock, or unobserved.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CreativePinResolution {
    /// Pack identity, verbatim.
    pub pack: String,
    /// Pinned exact version.
    pub version: String,
    /// `matched`, `version_mismatch`, `missing` or `not_observed`.
    pub status: String,
    /// One-line attribution.
    pub detail: String,
}

/// One declared Python requirement after comparison with
/// the observed lock's wheel names.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CreativePythonResolution {
    /// Requirement verbatim as declared.
    pub requirement: String,
    /// `locked`, `missing` or `not_observed`.
    pub status: String,
    /// One-line attribution.
    pub detail: String,
}

/// Recipe-dependency resolution against an observed
/// catalog snapshot: pinned revision vs observed revision
/// (drift, AC3), missing node classes and models from
/// the pinned requirements.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CreativeRecipeResolution {
    /// Recipe identity.
    pub recipe_id: String,
    /// Recipe version.
    pub recipe_version: String,
    /// `matched`, `drift`, `not_observed` or `unpinned`.
    pub catalog_status: String,
    /// Pinned catalog revision (empty when unpinned).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub pinned_catalog_revision: String,
    /// Observed catalog revision, when a snapshot was given.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observed_catalog_revision: Option<String>,
    /// Pinned node classes the snapshot does not catalog.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub missing_nodes: Vec<String>,
    /// Pinned literal models the snapshot does not catalog.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub missing_models: Vec<String>,
    /// One-line attribution.
    pub detail: String,
}

/// Platform-lock resolution: the profile's exact
/// reference (P03) against the observed aggregate lock.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CreativeLockResolution {
    /// `matched`, `mismatch`, `unpinned` or `not_observed`.
    pub status: String,
    /// Expected aggregate lock digest (empty when unpinned).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub expected_lock_digest: String,
    /// Observed aggregate lock digest, when a lock was given.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observed_lock_digest: Option<String>,
    /// One-line attribution.
    pub detail: String,
}

/// Work counters proving resolution stayed offline and
/// inert: store probes and catalog checks counted,
/// installs and weight loads always zero (AC2).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CreativeProfileCounters {
    /// Store index lookups performed.
    pub store_probes: u32,
    /// Blob/external files re-hashed for exactness.
    pub rehashes: u32,
    /// Files written: always zero for resolution.
    pub writes: u32,
    /// Requests to any source: always zero (offline).
    pub requests_made: u32,
    /// Installations driven: always zero (AC2).
    pub installs: u32,
    /// Weight files loaded into Rust: always zero (AC2).
    pub weights_loaded: u32,
    /// Project world samples rendered: always zero.
    pub new_world_samples: u64,
}

/// Offline resolution request: the pinned manifest, the
/// store to resolve against (P04), and the already
/// captured platform lock / catalog snapshot when the
/// caller observed them (P03 / SAI-227). Resolution runs
/// no tool, touches no network and writes nothing.
#[derive(Clone, Debug)]
pub struct CreativeProfileResolveRequest {
    /// Pinned manifest to resolve.
    pub profile: CreativeModelProfile,
    /// Private model store root (P04).
    pub cache_dir: PathBuf,
    /// Captured aggregate runtime lock, when observed.
    pub platform_lock: Option<crate::media_deps::ComfyRuntimeLock>,
    /// Observed catalog snapshot, when available.
    pub catalog: Option<crate::media_comfy::ComfyCatalogSnapshot>,
}

/// The offline resolution report (SAI-235 AC2/AC4):
/// overall `ready` only when every model verifies, the
/// lock matches (or is honestly unpinned/not observed
/// only as `degraded`), pins and requirements resolve,
/// and no catalog drift stands. Missing or incompatible
/// resources are named per entry; nothing is installed
/// and no weights are loaded.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CreativeProfileResolutionReport {
    /// Report schema (`saiakera.model-creative-resolution.v1`).
    pub schema: String,
    /// `ready`, `blocked` or `degraded` (unknowns only).
    pub status: String,
    /// Always true: resolution writes nothing.
    pub read_only: bool,
    /// Always true: resolution is offline.
    pub offline: bool,
    /// Always false: no network is touched.
    pub network: bool,
    /// Profile identity resolved.
    pub profile_id: String,
    /// Profile version resolved.
    pub profile_version: String,
    /// Canonical manifest digest resolved under.
    pub profile_digest: String,
    /// Platform-lock resolution (P03 reference).
    pub platform_lock: CreativeLockResolution,
    /// Per-model resolutions against the store (P04).
    pub models: Vec<CreativeModelResolution>,
    /// Node-pack pin resolutions against the lock.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub node_pins: Vec<CreativePinResolution>,
    /// Python requirement resolutions against the lock.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub python_requirements: Vec<CreativePythonResolution>,
    /// Recipe-dependency resolution, when pinned.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recipe: Option<CreativeRecipeResolution>,
    /// What could not be observed (unknowns, never passes).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unknowns: Vec<String>,
    /// Digest over this report's own fields (self empty
    /// while computing): identical determinations
    /// reproduce identical digests offline (AC4).
    pub resolution_digest: String,
    /// Observed work counters.
    pub counters: CreativeProfileCounters,
}

fn python_requirement_name(requirement: &str) -> String {
    requirement
        .trim()
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
        .collect::<String>()
        .to_ascii_lowercase()
}

/// Resolves one pinned creative profile offline
/// (SAI-235 AC1/AC2/AC4): model identities and licenses
/// against the shared store (P04), node pins and Python
/// requirements against the captured platform lock
/// (P03), recipe dependencies against the observed
/// catalog snapshot. Read-only: no installs, no weight
/// loading, no network, no writes. A torn store index
/// fails closed with [`MODEL_STORE_INVALID`].
///
/// # Errors
/// [`MODEL_INVALID_REQUEST`]/[`MODEL_CONFLICT`] from
/// manifest validation; [`MODEL_STORE_INVALID`] when the
/// store index does not verify.
pub fn resolve_creative_profile(
    request: &CreativeProfileResolveRequest,
) -> Result<CreativeProfileResolutionReport, JobError> {
    let profile = &request.profile;
    profile.validate()?;
    let entries = load_index(&request.cache_dir)?;
    let mut counters = CreativeProfileCounters {
        store_probes: 0,
        rehashes: 0,
        writes: 0,
        requests_made: 0,
        installs: 0,
        weights_loaded: 0,
        new_world_samples: 0,
    };
    let mut unknowns: Vec<String> = Vec::new();
    let mut blocked = false;
    let mut models: Vec<CreativeModelResolution> = Vec::new();
    for model in &profile.models {
        counters.store_probes += 1;
        let mut license_status = if !model.license_accepted {
            "not_accepted".to_string()
        } else if model.license == UNKNOWN_LICENSE {
            UNKNOWN_LICENSE.to_string()
        } else {
            "not_checked".to_string()
        };
        let (status, observed_license, observed_size, detail) = match &model.expected_blake3 {
            None => {
                match entries
                    .iter()
                    .find(|e| e.role == model.role && e.filename == model.filename)
                {
                    Some(entry) => {
                        if license_status == "not_checked" {
                            license_status = license_verdict(&model.license, &entry.license);
                        }
                        unknowns.push(format!(
                            "model {}/{} pins no hash; its store digest {} stays unverified",
                            model.role, model.filename, entry.blake3
                        ));
                        (
                            "unknown_hash".to_string(),
                            Some(entry.license.clone()),
                            Some(entry.size_bytes),
                            format!(
                                "hash unknown: filename present in the store under digest {} but the manifest pins no hash; never upgraded to verified",
                                entry.blake3
                            ),
                        )
                    }
                    None => (
                        "missing".to_string(),
                        None,
                        None,
                        "absent from the store index and the manifest pins no hash to look up"
                            .to_string(),
                    ),
                }
            }
            Some(digest) => match entries.iter().find(|e| &e.blake3 == digest) {
                None => (
                    "missing".to_string(),
                    None,
                    None,
                    format!("digest {digest} is not registered in this model store"),
                ),
                Some(entry) => {
                    let verdict = license_verdict(&model.license, &entry.license);
                    if license_status == "not_checked" || license_status == UNKNOWN_LICENSE {
                        license_status = verdict;
                    }
                    if entry.role != model.role {
                        (
                            "role_mismatch".to_string(),
                            Some(entry.license.clone()),
                            Some(entry.size_bytes),
                            format!(
                                "digest registered under role `{}`; the profile pins role `{}`",
                                entry.role, model.role
                            ),
                        )
                    } else if entry.filename != model.filename {
                        (
                            "digest_mismatch".to_string(),
                            Some(entry.license.clone()),
                            Some(entry.size_bytes),
                            format!(
                                "digest registered as filename `{}`; the profile pins `{}`",
                                entry.filename, model.filename
                            ),
                        )
                    } else if model
                        .expected_size_bytes
                        .is_some_and(|size| size != entry.size_bytes)
                    {
                        (
                            "digest_mismatch".to_string(),
                            Some(entry.license.clone()),
                            Some(entry.size_bytes),
                            format!(
                                "pinned size {:?} contradicts the store size {} for digest {digest}",
                                model.expected_size_bytes, entry.size_bytes
                            ),
                        )
                    } else {
                        counters.rehashes += 1;
                        let path = if entry.origin == MODEL_ORIGIN_EXTERNAL {
                            entry.external_path.as_ref().map(PathBuf::from)
                        } else {
                            Some(blob_path(
                                &request.cache_dir,
                                &entry.role,
                                &entry.blake3,
                                &entry.filename,
                            ))
                        };
                        match path {
                            Some(path) => match hashed_file(&path) {
                                Ok((_, actual)) if &actual == digest => {
                                    if license_status == "mismatch" {
                                        (
                                            "unverified".to_string(),
                                            Some(entry.license.clone()),
                                            Some(entry.size_bytes),
                                            format!(
                                                "bytes verify under {digest} but the license contradicts the store license `{}`",
                                                entry.license
                                            ),
                                        )
                                    } else {
                                        (
                                            "verified".to_string(),
                                            Some(entry.license.clone()),
                                            Some(entry.size_bytes),
                                            format!(
                                                "digest, role, filename and re-hashed bytes agree under {digest}"
                                            ),
                                        )
                                    }
                                }
                                Ok((_, actual)) => (
                                    "digest_mismatch".to_string(),
                                    Some(entry.license.clone()),
                                    Some(entry.size_bytes),
                                    format!(
                                        "bytes at the store path re-hash to {actual}, not the pinned {digest}; the artifact drifted"
                                    ),
                                ),
                                Err(e) => (
                                    "digest_mismatch".to_string(),
                                    Some(entry.license.clone()),
                                    Some(entry.size_bytes),
                                    format!(
                                        "bytes for {digest} cannot be re-hashed ({}); unverified, never assumed",
                                        e.message
                                    ),
                                ),
                            },
                            None => (
                                "unverified".to_string(),
                                Some(entry.license.clone()),
                                Some(entry.size_bytes),
                                "no readable store path for this entry; unverified".to_string(),
                            ),
                        }
                    }
                }
            },
        };
        if matches!(
            status.as_str(),
            "missing" | "digest_mismatch" | "role_mismatch" | "unverified"
        ) || license_status == "mismatch"
            || license_status == "not_accepted"
        {
            blocked = true;
        }
        if license_status == UNKNOWN_LICENSE {
            unknowns.push(format!(
                "license for {}/{} is unknown on the manifest or the store side",
                model.role, model.filename
            ));
        }
        models.push(CreativeModelResolution {
            role: model.role.clone(),
            filename: model.filename.clone(),
            expected_blake3: model
                .expected_blake3
                .clone()
                .unwrap_or_else(|| UNKNOWN_LICENSE.to_string()),
            status,
            license_status,
            observed_license,
            observed_size_bytes: observed_size,
            detail,
        });
    }
    let (lock_resolution, node_pins, python_requirements) =
        resolve_platform_ref(profile, request.platform_lock.as_ref(), &mut unknowns);
    if lock_resolution.status == "mismatch"
        || node_pins
            .iter()
            .any(|p| matches!(p.status.as_str(), "version_mismatch" | "missing"))
        || python_requirements.iter().any(|p| p.status == "missing")
    {
        blocked = true;
    }
    let recipe = resolve_recipe_ref(profile, request.catalog.as_ref(), &mut unknowns);
    if let Some(recipe) = &recipe
        && (recipe.catalog_status == "drift"
            || !recipe.missing_nodes.is_empty()
            || !recipe.missing_models.is_empty())
    {
        blocked = true;
    }
    let degraded = !blocked
        && (models
            .iter()
            .any(|m| m.status == "unknown_hash" || m.license_status == UNKNOWN_LICENSE)
            || lock_resolution.status == "unpinned"
            || lock_resolution.status == "not_observed"
            || node_pins.iter().any(|p| p.status == "not_observed")
            || python_requirements
                .iter()
                .any(|p| p.status == "not_observed")
            || recipe.as_ref().is_some_and(|r| {
                r.catalog_status == "not_observed" || r.catalog_status == "unpinned"
            }));
    let status = if blocked {
        "blocked"
    } else if degraded {
        "degraded"
    } else {
        "ready"
    };
    let mut report = CreativeProfileResolutionReport {
        schema: MODEL_CREATIVE_RESOLUTION_SCHEMA.to_string(),
        status: status.to_string(),
        read_only: true,
        offline: true,
        network: false,
        profile_id: profile.profile_id.clone(),
        profile_version: profile.profile_version.clone(),
        profile_digest: profile.profile_digest(),
        platform_lock: lock_resolution,
        models,
        node_pins,
        python_requirements,
        recipe,
        unknowns,
        resolution_digest: String::new(),
        counters,
    };
    report.resolution_digest =
        canonical_digest(&serde_json::to_value(&report).unwrap_or(Value::Null));
    Ok(report)
}

fn license_verdict(declared: &str, observed: &str) -> String {
    if declared == UNKNOWN_LICENSE || observed == UNKNOWN_LICENSE {
        UNKNOWN_LICENSE.to_string()
    } else if declared == observed {
        "matched".to_string()
    } else {
        "mismatch".to_string()
    }
}

fn resolve_platform_ref(
    profile: &CreativeModelProfile,
    lock: Option<&crate::media_deps::ComfyRuntimeLock>,
    unknowns: &mut Vec<String>,
) -> (
    CreativeLockResolution,
    Vec<CreativePinResolution>,
    Vec<CreativePythonResolution>,
) {
    let reference = &profile.platform_lock;
    let resolution = match lock {
        None => {
            if reference.is_pinned() {
                unknowns.push(format!(
                    "platform lock {} was not observed; node pins and Python requirements stay uncompared",
                    reference.lock_digest
                ));
                CreativeLockResolution {
                    status: "not_observed".to_string(),
                    expected_lock_digest: reference.lock_digest.clone(),
                    observed_lock_digest: None,
                    detail: "the pinned lock was not presented; environment resolution is P03's capture, not guessed here".to_string(),
                }
            } else {
                unknowns.push(
                    "the profile pins no platform lock; the environment stays unpinned".to_string(),
                );
                CreativeLockResolution {
                    status: "unpinned".to_string(),
                    expected_lock_digest: String::new(),
                    observed_lock_digest: None,
                    detail: "no platform lock is pinned by this profile; nothing was invented"
                        .to_string(),
                }
            }
        }
        Some(lock) => {
            if !reference.is_pinned() {
                unknowns.push(format!(
                    "platform lock {} was observed but the profile pins none; it is not bound",
                    lock.lock_digest
                ));
                CreativeLockResolution {
                    status: "unpinned".to_string(),
                    expected_lock_digest: String::new(),
                    observed_lock_digest: Some(lock.lock_digest.clone()),
                    detail: "a lock was observed but this profile does not pin it; identities stay unbound".to_string(),
                }
            } else {
                let env_matches = |declared: &str, observed: &str| -> bool {
                    declared.is_empty() || declared == UNKNOWN_LICENSE || declared == observed
                };
                let matches = lock.schema == crate::media_deps::COMFY_RUNTIME_LOCK_SCHEMA
                    && lock.lock_digest == reference.lock_digest
                    && lock.native_lock.digest_blake3 == reference.native_lock_digest_blake3
                    && env_matches(&reference.platform, &lock.environment.platform)
                    && env_matches(&reference.python, &lock.environment.python)
                    && env_matches(&reference.torch, &lock.environment.torch);
                CreativeLockResolution {
                    status: if matches { "matched" } else { "mismatch" }.to_string(),
                    expected_lock_digest: reference.lock_digest.clone(),
                    observed_lock_digest: Some(lock.lock_digest.clone()),
                    detail: if matches {
                        "aggregate digest, native lock digest and declared environment agree"
                            .to_string()
                    } else {
                        format!(
                            "observed lock {} (native {}) does not match the pinned reference {} (native {}); full native-byte verification stays verify_runtime_lock",
                            lock.lock_digest,
                            lock.native_lock.digest_blake3,
                            reference.lock_digest,
                            reference.native_lock_digest_blake3
                        )
                    },
                }
            }
        }
    };
    let node_pins: Vec<CreativePinResolution> = profile
        .node_pins
        .iter()
        .map(|pin| match lock {
            None => CreativePinResolution {
                pack: pin.pack.clone(),
                version: pin.version.clone(),
                status: "not_observed".to_string(),
                detail: "no platform lock observed; the pin is declared only".to_string(),
            },
            Some(lock) => match lock.node_packs.iter().find(|p| p.pack == pin.pack) {
                None => CreativePinResolution {
                    pack: pin.pack.clone(),
                    version: pin.version.clone(),
                    status: "missing".to_string(),
                    detail: "the observed lock spells no such node pack".to_string(),
                },
                Some(pack) => match &pack.version {
                    Some(version) if *version == pin.version => CreativePinResolution {
                        pack: pin.pack.clone(),
                        version: pin.version.clone(),
                        status: "matched".to_string(),
                        detail: "the lock carries this pack at the pinned version".to_string(),
                    },
                    Some(version) => CreativePinResolution {
                        pack: pin.pack.clone(),
                        version: pin.version.clone(),
                        status: "version_mismatch".to_string(),
                        detail: format!(
                            "the lock carries `{}` at version {version}; the pin demands {}",
                            pin.pack, pin.version
                        ),
                    },
                    None => CreativePinResolution {
                        pack: pin.pack.clone(),
                        version: pin.version.clone(),
                        status: "not_observed".to_string(),
                        detail:
                            "the lock spells the pack without a version; the pin stays unverified"
                                .to_string(),
                    },
                },
            },
        })
        .collect();
    let wheel_names: BTreeSet<String> = lock
        .map(|l| {
            l.wheels
                .iter()
                .map(|w| w.name.to_ascii_lowercase())
                .collect()
        })
        .unwrap_or_default();
    let python_requirements: Vec<CreativePythonResolution> = profile
        .python_requirements
        .iter()
        .map(|requirement| match lock {
            None => CreativePythonResolution {
                requirement: requirement.clone(),
                status: "not_observed".to_string(),
                detail: "no platform lock observed; the requirement is declared only".to_string(),
            },
            Some(_) => {
                let name = python_requirement_name(requirement);
                if wheel_names.contains(&name) {
                    CreativePythonResolution {
                        requirement: requirement.clone(),
                        status: "locked".to_string(),
                        detail: format!("distribution `{name}` is locked in the native lock"),
                    }
                } else {
                    CreativePythonResolution {
                        requirement: requirement.clone(),
                        status: "missing".to_string(),
                        detail: format!(
                            "no locked wheel provides `{name}`; resolution would need P03 capture, never an implicit install"
                        ),
                    }
                }
            }
        })
        .collect();
    (resolution, node_pins, python_requirements)
}

fn resolve_recipe_ref(
    profile: &CreativeModelProfile,
    catalog: Option<&crate::media_comfy::ComfyCatalogSnapshot>,
    unknowns: &mut Vec<String>,
) -> Option<CreativeRecipeResolution> {
    let reference = profile.recipe.as_ref()?;
    let pinned_revision = if !reference.catalog_revision.is_empty() {
        reference.catalog_revision.clone()
    } else {
        profile
            .requirements
            .as_ref()
            .map(|r| r.catalog_revision.clone())
            .unwrap_or_default()
    };
    let mut missing_nodes: Vec<String> = Vec::new();
    let mut missing_models: Vec<String> = Vec::new();
    let (catalog_status, observed_revision, detail) = match catalog {
        None => {
            if pinned_revision.is_empty() {
                unknowns.push(format!(
                    "recipe {}@{} pins no catalog revision and none was observed",
                    reference.recipe_id, reference.recipe_version
                ));
                (
                    "unpinned".to_string(),
                    None,
                    "no catalog snapshot observed and no revision pinned; node/model readiness unknown".to_string(),
                )
            } else {
                unknowns.push(format!(
                    "catalog revision {pinned_revision} was pinned but no snapshot was observed"
                ));
                (
                    "not_observed".to_string(),
                    None,
                    "the pinned catalog revision was not re-observed; drift cannot be judged"
                        .to_string(),
                )
            }
        }
        Some(snapshot) => {
            if let Some(requirements) = &profile.requirements {
                let mut seen_nodes: BTreeSet<&str> = BTreeSet::new();
                for node in &requirements.nodes {
                    if seen_nodes.insert(node.class_type.as_str())
                        && !snapshot.catalogs_node(&node.class_type)
                    {
                        missing_nodes.push(node.class_type.clone());
                    }
                }
                for model in &requirements.models {
                    if let Some(name) = &model.name
                        && !snapshot.catalogs_model(name)
                        && !missing_models.contains(name)
                    {
                        missing_models.push(name.clone());
                    }
                }
            }
            let observed = snapshot.revision().to_string();
            if pinned_revision.is_empty() {
                (
                    "unpinned".to_string(),
                    Some(observed),
                    "no catalog revision is pinned; the observed snapshot is reported, not bound"
                        .to_string(),
                )
            } else if pinned_revision == observed {
                (
                    "matched".to_string(),
                    Some(observed),
                    "observed catalog revision equals the pinned revision".to_string(),
                )
            } else {
                (
                    "drift".to_string(),
                    Some(observed.clone()),
                    format!(
                        "catalog drift: pinned revision {pinned_revision}, observed {observed}; re-author the requirements instead of reusing them blindly"
                    ),
                )
            }
        }
    };
    Some(CreativeRecipeResolution {
        recipe_id: reference.recipe_id.clone(),
        recipe_version: reference.recipe_version.clone(),
        catalog_status,
        pinned_catalog_revision: pinned_revision,
        observed_catalog_revision: observed_revision,
        missing_nodes,
        missing_models,
        detail,
    })
}

/// Save/rollback receipt for a creative profile revision
/// (SAI-235 AC3): offline by construction, naming the
/// exact manifest digest now active and how many
/// revisions stay retained for further rollback.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CreativeProfileReceipt {
    /// Receipt schema (`saiakera.model-creative-receipt.v1`).
    pub schema: String,
    /// `save` or `rollback`.
    pub kind: String,
    /// Profile identity concerned.
    pub profile_id: String,
    /// Version active before this operation, when any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_version: Option<String>,
    /// Version active after this operation.
    pub profile_version: String,
    /// Canonical digest of the revision now active.
    pub profile_digest: String,
    /// Commit date (`YYYY-MM-DD`, caller-injected).
    pub date: String,
    /// Immutable revisions retained for this profile.
    pub revisions_retained: usize,
    /// Requests made: save/rollback are offline, always 0.
    pub requests_made: u32,
    /// Project world samples rendered: always zero.
    pub new_world_samples: u64,
}

/// Schema of the private active-pointer document.
const MODEL_CREATIVE_ACTIVE_SCHEMA: &str = "saiakera.model-creative-active.v1";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct CreativeActiveFile {
    schema: String,
    profile_id: String,
    version: String,
    profile_digest: String,
}

fn creative_root(cache_dir: &Path) -> PathBuf {
    models_root(cache_dir).join("creative-profiles")
}

fn creative_dir(cache_dir: &Path, profile_id: &str) -> PathBuf {
    creative_root(cache_dir).join(profile_id)
}

fn creative_revision_path(cache_dir: &Path, profile_id: &str, version: &str) -> PathBuf {
    creative_dir(cache_dir, profile_id).join(format!("v{version}.json"))
}

fn creative_active_path(cache_dir: &Path, profile_id: &str) -> PathBuf {
    creative_dir(cache_dir, profile_id).join("active.json")
}

fn load_creative_active(
    cache_dir: &Path,
    profile_id: &str,
) -> Result<Option<(String, String)>, JobError> {
    let path = creative_active_path(cache_dir, profile_id);
    if !path.exists() {
        return Ok(None);
    }
    let doc: CreativeActiveFile = read_document(&path, "creative profile active pointer")?;
    if doc.schema != MODEL_CREATIVE_ACTIVE_SCHEMA || doc.profile_id != profile_id {
        return Err(store_invalid(format!(
            "the creative profile pointer {} does not verify for `{profile_id}`",
            path.display()
        )));
    }
    Ok(Some((doc.version, doc.profile_digest)))
}

fn count_creative_revisions(cache_dir: &Path, profile_id: &str) -> usize {
    let root = creative_dir(cache_dir, profile_id);
    fs::read_dir(&root)
        .map(|entries| {
            entries
                .flatten()
                .filter(|e| {
                    let name = e.file_name().to_string_lossy().into_owned();
                    name.starts_with('v') && name.ends_with(".json") && name != "active.json"
                })
                .count()
        })
        .unwrap_or(0)
}

fn set_creative_active(
    cache_dir: &Path,
    profile_id: &str,
    version: &str,
    digest: &str,
) -> Result<(), JobError> {
    let doc = CreativeActiveFile {
        schema: MODEL_CREATIVE_ACTIVE_SCHEMA.to_string(),
        profile_id: profile_id.to_string(),
        version: version.to_string(),
        profile_digest: digest.to_string(),
    };
    let text = serde_json::to_string_pretty(&doc).map_err(|e| {
        io_failed(format!(
            "cannot serialize the creative profile pointer: {e}"
        ))
    })?;
    write_document_atomic(
        &creative_dir(cache_dir, profile_id),
        &creative_active_path(cache_dir, profile_id),
        &text,
    )
}

fn creative_receipt(
    kind: &str,
    profile: &CreativeModelProfile,
    from_version: Option<String>,
    date: &str,
    cache_dir: &Path,
) -> CreativeProfileReceipt {
    CreativeProfileReceipt {
        schema: MODEL_CREATIVE_RECEIPT_SCHEMA.to_string(),
        kind: kind.to_string(),
        profile_id: profile.profile_id.clone(),
        from_version,
        profile_version: profile.profile_version.clone(),
        profile_digest: profile.profile_digest(),
        date: date.to_string(),
        revisions_retained: count_creative_revisions(cache_dir, &profile.profile_id),
        requests_made: 0,
        new_world_samples: 0,
    }
}

/// Saves one immutable creative-profile revision and
/// activates it (SAI-235 AC3): the previous revision
/// stays retained on disk for rollback. Re-saving the
/// same version with different content is a conflict —
/// revisions never mutate. Maintenance grant required;
/// the operation is offline and touches only the private
/// store.
pub fn save_creative_profile(
    cache_dir: &Path,
    profile: &CreativeModelProfile,
    grant: &MaintenanceGrant,
    date: &str,
) -> Result<CreativeProfileReceipt, JobError> {
    grant.require_maintenance().map_err(grant_denied)?;
    profile.validate()?;
    let _lock = crate::guide::managed_acquire_cache_lock(cache_dir).map_err(|e| JobError {
        code: e.code,
        message: e.message,
        path: None,
    })?;
    let dir = creative_dir(cache_dir, &profile.profile_id);
    fs::create_dir_all(&dir).map_err(|e| {
        io_failed(format!(
            "cannot create the creative profile directory {}: {e}",
            dir.display()
        ))
    })?;
    let from_version = load_creative_active(cache_dir, &profile.profile_id)?.map(|(v, _)| v);
    let target = creative_revision_path(cache_dir, &profile.profile_id, &profile.profile_version);
    if target.exists() {
        let raw = fs::read(&target).map_err(|e| {
            store_invalid(format!("cannot read revision {}: {e}", target.display()))
        })?;
        let existing = parse_creative_profile(&raw)?;
        if existing.profile_digest() != profile.profile_digest() {
            return Err(model_err(
                MODEL_CONFLICT,
                format!(
                    "revision {} of `{}` already exists with different content; revisions are immutable — save a new version",
                    profile.profile_version, profile.profile_id
                ),
            ));
        }
    } else {
        let text = serde_json::to_string_pretty(profile)
            .map_err(|e| io_failed(format!("cannot serialize the creative profile: {e}")))?;
        write_document_atomic(&dir, &target, &text)?;
    }
    set_creative_active(
        cache_dir,
        &profile.profile_id,
        &profile.profile_version,
        &profile.profile_digest(),
    )?;
    Ok(creative_receipt(
        "save",
        profile,
        from_version,
        date,
        cache_dir,
    ))
}

/// Rolls a creative profile back to a retained revision
/// (SAI-235 AC3), fully offline: the active pointer
/// moves, no revision is deleted, and the receipt names
/// the exact digest restored. A missing revision is
/// [`MODEL_PROFILE_REVISION_NOT_FOUND`] and changes
/// nothing.
pub fn rollback_creative_profile(
    cache_dir: &Path,
    profile_id: &str,
    to_version: &str,
    grant: &MaintenanceGrant,
    date: &str,
) -> Result<CreativeProfileReceipt, JobError> {
    grant.require_maintenance().map_err(grant_denied)?;
    validate_profile_id(profile_id)?;
    validate_profile_version(to_version)?;
    let _lock = crate::guide::managed_acquire_cache_lock(cache_dir).map_err(|e| JobError {
        code: e.code,
        message: e.message,
        path: None,
    })?;
    let target = creative_revision_path(cache_dir, profile_id, to_version);
    if !target.exists() {
        return Err(model_err(
            MODEL_PROFILE_REVISION_NOT_FOUND,
            format!(
                "profile `{profile_id}` has no retained revision `{to_version}`; the active pointer is unchanged"
            ),
        ));
    }
    let raw = fs::read(&target)
        .map_err(|e| store_invalid(format!("cannot read revision {}: {e}", target.display())))?;
    let profile = parse_creative_profile(&raw)?;
    if profile.profile_id != profile_id || profile.profile_version != to_version {
        return Err(store_invalid(format!(
            "revision {} names a different profile or version; refusing to guess",
            target.display()
        )));
    }
    let from_version = load_creative_active(cache_dir, profile_id)?.map(|(v, _)| v);
    set_creative_active(cache_dir, profile_id, to_version, &profile.profile_digest())?;
    Ok(creative_receipt(
        "rollback",
        &profile,
        from_version,
        date,
        cache_dir,
    ))
}

/// The currently active creative-profile revision, when
/// the store holds one: re-parsed and digest-checked
/// against its pointer, so a torn store reads as
/// [`MODEL_STORE_INVALID`], never as a guess.
pub fn active_creative_profile(
    cache_dir: &Path,
    profile_id: &str,
) -> Result<Option<CreativeModelProfile>, JobError> {
    validate_profile_id(profile_id)?;
    let Some((version, digest)) = load_creative_active(cache_dir, profile_id)? else {
        return Ok(None);
    };
    let path = creative_revision_path(cache_dir, profile_id, &version);
    let raw = fs::read(&path).map_err(|e| {
        store_invalid(format!(
            "the active revision {} is unreadable: {e}",
            path.display()
        ))
    })?;
    let profile = parse_creative_profile(&raw)?;
    if profile.profile_digest() != digest {
        return Err(store_invalid(
            "the active creative profile revision does not match its pointer digest; refusing to guess from a torn store".to_string(),
        ));
    }
    Ok(Some(profile))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sai233_yaml_scalar_quotes_only_when_needed() {
        assert_eq!(yaml_scalar("/cache/models/shared"), "/cache/models/shared");
        assert_eq!(yaml_scalar("checkpoints"), "checkpoints");
        assert_eq!(yaml_scalar("."), ".");
        assert_eq!(yaml_scalar("/path/with: colon"), "\"/path/with: colon\"");
        assert_eq!(yaml_scalar("-leading"), "\"-leading\"");
        assert_eq!(yaml_scalar(""), "\"\"");
        assert_eq!(yaml_scalar("trailing "), "\"trailing \"");
    }

    #[test]
    fn sai233_profile_ids_and_filenames_reject_escape() {
        assert!(validate_profile_id("portrait-v2").is_ok());
        assert!(validate_profile_id("../escape").is_err());
        assert!(validate_profile_id("a/b").is_err());
        assert!(validate_profile_id(".hidden").is_err());
        assert!(validate_profile_id("a..b").is_err());
        assert!(validate_filename("model.safetensors").is_ok());
        assert!(validate_filename("../model.safetensors").is_err());
        assert!(validate_filename("sub/model.safetensors").is_err());
        assert!(validate_filename("..").is_err());
    }

    #[test]
    fn sai233_sources_refuse_credentials_and_remote_hosts() {
        let good = ModelSource {
            kind: MODEL_SOURCE_LOOPBACK_HTTP.to_string(),
            location: "http://127.0.0.1:19090/model.safetensors".to_string(),
        };
        assert!(validate_source(&good).is_ok());
        for location in [
            "http://user:secret@127.0.0.1:19090/model.safetensors",
            "https://huggingface.co/models/model.safetensors",
            "http://192.168.1.10/model.safetensors",
            "http://127.0.0.1:19090/model.safetensors#frag",
        ] {
            let source = ModelSource {
                kind: MODEL_SOURCE_LOOPBACK_HTTP.to_string(),
                location: location.to_string(),
            };
            let err = validate_source(&source).unwrap_err();
            assert_eq!(err.code, MODEL_SOURCE_NOT_APPROVED, "{location}");
            assert!(!err.message.contains(":secret@"), "{location}");
        }
    }

    #[test]
    fn sai233_sd15_descriptor_pins_the_sai232_checkpoint() {
        let descriptor = sd15_checkpoint_descriptor(ModelSource {
            kind: MODEL_SOURCE_LOCAL_FILE.to_string(),
            location: "/fixture/model.safetensors".to_string(),
        });
        assert_eq!(descriptor.filename, "v1-5-pruned-emaonly.safetensors");
        assert_eq!(descriptor.role, "checkpoints");
        assert_eq!(descriptor.license, SD15_MODEL_LICENSE);
        assert!(descriptor.license_accepted);
        assert_eq!(
            descriptor.expected_size_bytes,
            Some(crate::media_install::MINIMAL_CHECKPOINT_SIZE_BYTES)
        );
        assert!(valid_blake3_hex(&descriptor.expected_blake3));
    }
}
