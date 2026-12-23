//! SAI-235: creative model profiles — one pinned
//! manifest resolving model roles/versions, custom node
//! packs, Python requirements and recipe dependencies
//! against the shared store (SAI-233/P04) and the exact
//! platform-lock reference (SAI-230/P03), offline.
//!
//! Fixtures are deterministic: a local external model
//! file registered in a temp store, a hand-built
//! `ComfyRuntimeLock` document (field-equality leg only;
//! native-byte capture/verification stays SAI-230's
//! stub+real legs, NOT_RUN here), and the pinned
//! `/object_info` snapshot fixture from SAI-227/230.
//! No ComfyUI server runs on this host; nothing is
//! installed and no weights are loaded by any leg.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use saiakera::jobs::MaintenanceGrant;
use saiakera::media_comfy::{
    COMFY_GRAPH_REQUIREMENTS_SCHEMA, ComfyCatalogSnapshot, ComfyGraphNodeRequirement,
    ComfyGraphRequirements,
};
use saiakera::media_deps::{
    COMFY_RUNTIME_LOCK_SCHEMA, ComfyRuntimeLock, LockEnvironment, LockNodePack, NativeLockRef,
    NodePackPin, WheelIdentity,
};
use saiakera::media_models::{
    CreativeModelProfile, CreativeProfileLockRef, CreativeProfileModel, CreativeProfileRecipeRef,
    CreativeProfileResolveRequest, ExternalModelRequest, MODEL_CONFLICT,
    MODEL_CREATIVE_PROFILE_SCHEMA, MODEL_INVALID_REQUEST, MODEL_PROFILE_REVISION_NOT_FOUND,
    MODEL_STALE_PLAN, SD15_MODEL_LICENSE, UNKNOWN_LICENSE, active_creative_profile,
    parse_creative_profile, register_external_model, resolve_creative_profile,
    rollback_creative_profile, save_creative_profile,
};
use saiakera::media_recipe::{creative_profile_for_recipe, portrait_recipe};
use saiakera::provider_lifecycle::DesiredProfile;

static SEQ: AtomicU64 = AtomicU64::new(0);

const OBJECT_INFO: &str = include_str!("../sdk/typescript/fixtures/comfy-object-info.json");
const PACK: &str = "https://github.com/ltdrdata/ComfyUI-Impact-Pack";
const LOCK_DIGEST: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const NATIVE_DIGEST: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

fn tmpdir(name: &str) -> PathBuf {
    let n = SEQ.fetch_add(1, Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!("sai235-{name}-{}-{n}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

fn model_bytes(len: usize, seed: u8) -> Vec<u8> {
    (0..len)
        .map(|i| ((i as u32).wrapping_mul(31).wrapping_add(u32::from(seed)) % 251) as u8)
        .collect()
}

fn digest_of(bytes: &[u8]) -> String {
    blake3::hash(bytes).to_hex().to_string()
}

/// Registers one external model in a fresh temp store and
/// returns (cache_dir, digest, size).
fn seeded_store(tag: &str) -> (PathBuf, String, u64) {
    let root = tmpdir(tag);
    let cache = root.join("cache");
    let bytes = model_bytes(4096, 7);
    let file = root.join("v1-5-pruned-emaonly.safetensors");
    fs::write(&file, &bytes).expect("write model fixture");
    let digest = digest_of(&bytes);
    register_external_model(
        &ExternalModelRequest {
            cache_dir: cache.clone(),
            path: file,
            role: "checkpoints".to_string(),
            license: SD15_MODEL_LICENSE.to_string(),
            license_accepted: true,
            expected_blake3: Some(digest.clone()),
        },
        &MaintenanceGrant::owner("local-owner"),
        "2026-12-23",
    )
    .expect("register external model");
    (cache, digest, bytes.len() as u64)
}

fn fixture_lock() -> ComfyRuntimeLock {
    ComfyRuntimeLock {
        schema: COMFY_RUNTIME_LOCK_SCHEMA.to_string(),
        plan_digest: "c".repeat(64),
        lock_digest: LOCK_DIGEST.to_string(),
        native_lock: NativeLockRef {
            tool: "uv".to_string(),
            tool_version: "0.13.5".to_string(),
            digest_blake3: NATIVE_DIGEST.to_string(),
            requires_python: ">=3.12".to_string(),
            package_count: 1,
        },
        wheels: vec![WheelIdentity {
            name: "packaging".to_string(),
            version: "24.2".to_string(),
            filename: "packaging-24.2-py3-none-any.whl".to_string(),
            sha256: format!("sha256:{}", "d".repeat(64)),
            size_bytes: Some(65451),
            license: UNKNOWN_LICENSE.to_string(),
        }],
        node_packs: vec![LockNodePack {
            pack: PACK.to_string(),
            state: "not-installed".to_string(),
            hash: "-".to_string(),
            version: Some("8.10".to_string()),
            status: "observed".to_string(),
        }],
        models: Vec::new(),
        environment: LockEnvironment {
            platform: "linux-x86_64-gnu".to_string(),
            platform_status: "observed".to_string(),
            python: ">=3.12".to_string(),
            python_status: "observed".to_string(),
            torch: "unknown".to_string(),
            torch_status: "unknown".to_string(),
        },
        license_status: UNKNOWN_LICENSE.to_string(),
        sources: vec!["portrait".to_string()],
    }
}

fn lock_ref() -> CreativeProfileLockRef {
    CreativeProfileLockRef {
        lock_digest: LOCK_DIGEST.to_string(),
        native_lock_digest_blake3: NATIVE_DIGEST.to_string(),
        platform: "linux-x86_64-gnu".to_string(),
        python: ">=3.12".to_string(),
        torch: "unknown".to_string(),
    }
}

fn pinned_model(digest: &str, size: u64) -> CreativeProfileModel {
    CreativeProfileModel {
        role: "checkpoints".to_string(),
        filename: "v1-5-pruned-emaonly.safetensors".to_string(),
        expected_blake3: Some(digest.to_string()),
        expected_size_bytes: Some(size),
        license: SD15_MODEL_LICENSE.to_string(),
        license_accepted: true,
    }
}

fn base_profile(digest: &str, size: u64) -> CreativeModelProfile {
    CreativeModelProfile {
        schema: MODEL_CREATIVE_PROFILE_SCHEMA.to_string(),
        profile_id: "portrait-sd15".to_string(),
        profile_version: "1".to_string(),
        platform_lock: lock_ref(),
        recipe: None,
        models: vec![pinned_model(digest, size)],
        node_pins: vec![NodePackPin {
            pack: PACK.to_string(),
            version: "8.10".to_string(),
        }],
        python_requirements: vec!["packaging==24.2".to_string()],
        requirements: None,
    }
}

fn resolve(
    cache: &Path,
    profile: CreativeModelProfile,
) -> saiakera::media_models::CreativeProfileResolutionReport {
    resolve_creative_profile(&CreativeProfileResolveRequest {
        profile,
        cache_dir: cache.to_path_buf(),
        platform_lock: Some(fixture_lock()),
        catalog: None,
    })
    .expect("resolve creative profile")
}

#[test]
fn ac1_ac2_ready_resolution_reports_exact_identities_without_effects() {
    let (cache, digest, size) = seeded_store("ready");
    let report = resolve(&cache, base_profile(&digest, size));
    assert_eq!(report.status, "ready", "{report:?}");
    assert!(report.read_only && report.offline && !report.network);
    assert_eq!(report.platform_lock.status, "matched");
    assert_eq!(report.models.len(), 1);
    assert_eq!(report.models[0].status, "verified");
    assert_eq!(report.models[0].license_status, "matched");
    assert_eq!(report.models[0].expected_blake3, digest);
    assert_eq!(report.node_pins[0].status, "matched");
    assert_eq!(report.python_requirements[0].status, "locked");
    assert_eq!(report.counters.installs, 0);
    assert_eq!(report.counters.weights_loaded, 0);
    assert_eq!(report.counters.requests_made, 0);
    assert_eq!(report.counters.writes, 0);
    assert_eq!(report.counters.new_world_samples, 0);
    assert!(!report.resolution_digest.is_empty());
}

#[test]
fn ac2_missing_role_license_and_acceptance_are_blocked_not_guessed() {
    let (cache, digest, size) = seeded_store("blocked");

    // Missing digest: valid hash, never registered.
    let ghost = digest_of(b"never registered bytes");
    let report = resolve(&cache, base_profile(&ghost, size));
    assert_eq!(report.status, "blocked");
    assert_eq!(report.models[0].status, "missing");

    // Role mismatch: same digest pinned under another role.
    let mut profile = base_profile(&digest, size);
    profile.models[0].role = "loras".to_string();
    let report = resolve(&cache, profile);
    assert_eq!(report.status, "blocked");
    assert_eq!(report.models[0].status, "role_mismatch");

    // License mismatch: store says CreativeML OpenRAIL-M.
    let mut profile = base_profile(&digest, size);
    profile.models[0].license = "MIT".to_string();
    let report = resolve(&cache, profile);
    assert_eq!(report.status, "blocked");
    assert_eq!(report.models[0].license_status, "mismatch");
    assert_eq!(report.models[0].status, "unverified");

    // Acceptance not declared: blocked before any trust.
    let mut profile = base_profile(&digest, size);
    profile.models[0].license_accepted = false;
    let report = resolve(&cache, profile);
    assert_eq!(report.status, "blocked");
    assert_eq!(report.models[0].license_status, "not_accepted");

    // Unknown license metadata: degraded, never matched.
    let mut profile = base_profile(&digest, size);
    profile.models[0].license = UNKNOWN_LICENSE.to_string();
    let report = resolve(&cache, profile);
    assert_eq!(report.status, "degraded", "{report:?}");
    assert_eq!(report.models[0].status, "verified");
    assert_eq!(report.models[0].license_status, UNKNOWN_LICENSE);
}

#[test]
fn ac2_incompatible_lock_pin_and_python_are_reported() {
    let (cache, digest, size) = seeded_store("lockbad");

    // Wrong pinned lock digest.
    let mut profile = base_profile(&digest, size);
    profile.platform_lock.lock_digest = "e".repeat(64);
    let report = resolve(&cache, profile);
    assert_eq!(report.status, "blocked");
    assert_eq!(report.platform_lock.status, "mismatch");

    // Pin version the lock does not carry.
    let mut profile = base_profile(&digest, size);
    profile.node_pins[0].version = "9.9".to_string();
    let report = resolve(&cache, profile);
    assert_eq!(report.status, "blocked");
    assert_eq!(report.node_pins[0].status, "version_mismatch");

    // Python requirement no locked wheel provides.
    let mut profile = base_profile(&digest, size);
    profile.python_requirements = vec!["torch==2.0".to_string()];
    let report = resolve(&cache, profile);
    assert_eq!(report.status, "blocked");
    assert_eq!(report.python_requirements[0].status, "missing");

    // Lock not observed at all: degraded, pins uncompared.
    let report = resolve_creative_profile(&CreativeProfileResolveRequest {
        profile: base_profile(&digest, size),
        cache_dir: cache.clone(),
        platform_lock: None,
        catalog: None,
    })
    .expect("resolve without lock");
    assert_eq!(report.status, "degraded");
    assert_eq!(report.platform_lock.status, "not_observed");
    assert_eq!(report.node_pins[0].status, "not_observed");
}

#[test]
fn ac1_validate_refuses_conflicting_and_malformed_manifests() {
    let (cache, digest, size) = seeded_store("validate");

    // Duplicate (role, filename) slot.
    let mut profile = base_profile(&digest, size);
    profile.models.push(profile.models[0].clone());
    assert_eq!(profile.validate().unwrap_err().code, MODEL_CONFLICT);

    // One digest under two roles.
    let mut profile = base_profile(&digest, size);
    let mut other = profile.models[0].clone();
    other.role = "loras".to_string();
    other.filename = "other.safetensors".to_string();
    profile.models.push(other);
    assert_eq!(profile.validate().unwrap_err().code, MODEL_CONFLICT);

    // One pack at two versions.
    let mut profile = base_profile(&digest, size);
    profile.node_pins.push(NodePackPin {
        pack: PACK.to_string(),
        version: "9.9".to_string(),
    });
    assert_eq!(profile.validate().unwrap_err().code, MODEL_CONFLICT);

    // Half-pinned platform lock.
    let mut profile = base_profile(&digest, size);
    profile.platform_lock.native_lock_digest_blake3.clear();
    assert_eq!(profile.validate().unwrap_err().code, MODEL_INVALID_REQUEST);

    // Malformed pinned hash (unknown must be expressed by omission).
    let mut profile = base_profile(&digest, size);
    profile.models[0].expected_blake3 = Some("unknown".to_string());
    assert_eq!(profile.validate().unwrap_err().code, MODEL_INVALID_REQUEST);

    // Unsupported role.
    let mut profile = base_profile(&digest, size);
    profile.models[0].role = "weights".to_string();
    assert_eq!(profile.validate().unwrap_err().code, MODEL_INVALID_REQUEST);

    // Resolution validates too, before touching the store.
    let mut profile = base_profile(&digest, size);
    profile.models[0].expected_blake3 = Some("zz".to_string());
    let err = resolve_creative_profile(&CreativeProfileResolveRequest {
        profile,
        cache_dir: cache.clone(),
        platform_lock: None,
        catalog: None,
    })
    .unwrap_err();
    assert_eq!(err.code, MODEL_INVALID_REQUEST);
}

#[test]
fn ac3_save_rollback_retains_exact_revisions_offline() {
    let (cache, digest, size) = seeded_store("rollback");
    let owner = MaintenanceGrant::owner("local-owner");

    let v1 = base_profile(&digest, size);
    let receipt = save_creative_profile(&cache, &v1, &owner, "2026-12-23").expect("save v1");
    assert_eq!(receipt.kind, "save");
    assert_eq!(receipt.from_version, None);
    assert_eq!(receipt.profile_digest, v1.profile_digest());
    assert_eq!(receipt.requests_made, 0);
    assert_eq!(
        active_creative_profile(&cache, "portrait-sd15")
            .expect("active")
            .expect("some")
            .profile_digest(),
        v1.profile_digest()
    );

    // v2 activates without deleting v1.
    let mut v2 = base_profile(&digest, size);
    v2.profile_version = "2".to_string();
    v2.python_requirements = vec!["packaging==24.2".to_string(), "torch".to_string()];
    let receipt = save_creative_profile(&cache, &v2, &owner, "2026-12-23").expect("save v2");
    assert_eq!(receipt.from_version.as_deref(), Some("1"));
    assert_eq!(receipt.revisions_retained, 2);

    // Same version, different content: immutable, refused.
    let mut tampered = v1.clone();
    tampered.python_requirements = vec!["numpy".to_string()];
    assert_eq!(
        save_creative_profile(&cache, &tampered, &owner, "2026-12-23")
            .unwrap_err()
            .code,
        MODEL_CONFLICT
    );

    // Rollback restores the exact v1 manifest, offline.
    let receipt = rollback_creative_profile(&cache, "portrait-sd15", "1", &owner, "2026-12-23")
        .expect("rollback to v1");
    assert_eq!(receipt.kind, "rollback");
    assert_eq!(receipt.from_version.as_deref(), Some("2"));
    assert_eq!(receipt.profile_version, "1");
    assert_eq!(receipt.profile_digest, v1.profile_digest());
    assert_eq!(receipt.requests_made, 0);
    assert_eq!(receipt.revisions_retained, 2);
    let active = active_creative_profile(&cache, "portrait-sd15")
        .expect("active")
        .expect("some");
    assert_eq!(active, v1);

    // Missing revision: stable refusal, active unchanged.
    let err =
        rollback_creative_profile(&cache, "portrait-sd15", "9", &owner, "2026-12-23").unwrap_err();
    assert_eq!(err.code, MODEL_PROFILE_REVISION_NOT_FOUND);
    assert_eq!(
        active_creative_profile(&cache, "portrait-sd15")
            .expect("active")
            .expect("some"),
        v1
    );

    // Read-only grant cannot save or roll back.
    let guest = MaintenanceGrant::read_only("guest");
    assert_eq!(
        save_creative_profile(&cache, &v2, &guest, "2026-12-23")
            .unwrap_err()
            .code,
        "permiso_denegado"
    );
    assert_eq!(
        rollback_creative_profile(&cache, "portrait-sd15", "2", &guest, "2026-12-23")
            .unwrap_err()
            .code,
        "permiso_denegado"
    );
}

#[test]
fn ac4_offline_reproduction_is_deterministic_and_unknown_hash_stays_unknown() {
    let (cache, digest, size) = seeded_store("offline");

    // No pinned hash: filename present in store, hash unknown.
    let mut profile = base_profile(&digest, size);
    profile.models[0].expected_blake3 = None;
    profile.models[0].expected_size_bytes = None;
    let first = resolve_creative_profile(&CreativeProfileResolveRequest {
        profile: profile.clone(),
        cache_dir: cache.clone(),
        platform_lock: None,
        catalog: None,
    })
    .expect("resolve unknown hash");
    assert_eq!(first.status, "degraded", "{first:?}");
    assert_eq!(first.models[0].status, "unknown_hash");
    assert_eq!(first.models[0].expected_blake3, UNKNOWN_LICENSE);
    assert_eq!(first.counters.requests_made, 0);
    assert_eq!(first.counters.writes, 0);

    // Serialize -> parse -> resolve twice: identical digests.
    let bytes = serde_json::to_vec_pretty(&profile).expect("serialize manifest");
    let parsed = parse_creative_profile(&bytes).expect("parse pinned manifest");
    assert_eq!(parsed, profile);
    assert_eq!(parsed.profile_digest(), profile.profile_digest());
    for _ in 0..2 {
        let again = resolve_creative_profile(&CreativeProfileResolveRequest {
            profile: parsed.clone(),
            cache_dir: cache.clone(),
            platform_lock: None,
            catalog: None,
        })
        .expect("reproduce offline");
        assert_eq!(again.resolution_digest, first.resolution_digest);
        assert_eq!(again.models[0].status, "unknown_hash");
    }
}

#[test]
fn ac3_catalog_drift_and_missing_recipe_dependencies_are_blocked() {
    let (cache, digest, size) = seeded_store("drift");
    let snapshot =
        ComfyCatalogSnapshot::from_object_info_text(OBJECT_INFO).expect("pinned snapshot");
    let present = snapshot
        .node_class_types()
        .into_iter()
        .next()
        .expect("fixture catalogs at least one node class");

    let requirements_for = |revision: &str, extra_node: Option<&str>| {
        let mut nodes = vec![ComfyGraphNodeRequirement {
            node_id: "1".to_string(),
            class_type: present.clone(),
            python_module: None,
            status: "observed".to_string(),
        }];
        if let Some(class_type) = extra_node {
            nodes.push(ComfyGraphNodeRequirement {
                node_id: "2".to_string(),
                class_type: class_type.to_string(),
                python_module: None,
                status: "unknown".to_string(),
            });
        }
        ComfyGraphRequirements {
            schema: COMFY_GRAPH_REQUIREMENTS_SCHEMA.to_string(),
            catalog_revision: revision.to_string(),
            nodes,
            node_packages: Vec::new(),
            // The pinned snapshot fixture catalogs nodes only;
            // model readiness is judged against the store above.
            models: Vec::new(),
            unresolved: Vec::new(),
        }
    };

    // Pinned at the observed revision: matched, ready path.
    let mut profile = base_profile(&digest, size);
    profile.recipe = Some(CreativeProfileRecipeRef {
        recipe_id: "character-portrait".to_string(),
        recipe_version: "1".to_string(),
        catalog_revision: snapshot.revision().to_string(),
        requirements_digest: saiakera::media_models::creative_requirements_digest(
            &requirements_for(snapshot.revision(), None),
        ),
    });
    profile.requirements = Some(requirements_for(snapshot.revision(), None));
    let report = resolve_creative_profile(&CreativeProfileResolveRequest {
        profile: profile.clone(),
        cache_dir: cache.clone(),
        platform_lock: Some(fixture_lock()),
        catalog: Some(snapshot.clone()),
    })
    .expect("resolve matched catalog");
    assert_eq!(report.status, "ready", "{report:?}");
    assert_eq!(
        report.recipe.as_ref().expect("recipe").catalog_status,
        "matched"
    );

    // Drift: pinned revision moved underneath the profile.
    let drifted_revision = "f".repeat(64);
    let mut drifted = profile.clone();
    drifted.requirements = Some(requirements_for(&drifted_revision, None));
    drifted.recipe.as_mut().expect("recipe").catalog_revision = drifted_revision.clone();
    drifted.recipe.as_mut().expect("recipe").requirements_digest =
        saiakera::media_models::creative_requirements_digest(&requirements_for(
            &drifted_revision,
            None,
        ));
    let report = resolve_creative_profile(&CreativeProfileResolveRequest {
        profile: drifted,
        cache_dir: cache.clone(),
        platform_lock: Some(fixture_lock()),
        catalog: Some(snapshot.clone()),
    })
    .expect("resolve drifted catalog");
    assert_eq!(report.status, "blocked");
    let recipe = report.recipe.as_ref().expect("recipe");
    assert_eq!(recipe.catalog_status, "drift");
    assert_eq!(
        recipe.observed_catalog_revision.as_deref(),
        Some(snapshot.revision())
    );

    // Missing node class from the pinned requirements.
    let mut missing = profile.clone();
    missing.requirements = Some(requirements_for(
        snapshot.revision(),
        Some("NoSuchNodeSAI235"),
    ));
    missing.recipe.as_mut().expect("recipe").requirements_digest =
        saiakera::media_models::creative_requirements_digest(&requirements_for(
            snapshot.revision(),
            Some("NoSuchNodeSAI235"),
        ));
    let report = resolve_creative_profile(&CreativeProfileResolveRequest {
        profile: missing,
        cache_dir: cache.clone(),
        platform_lock: Some(fixture_lock()),
        catalog: Some(snapshot),
    })
    .expect("resolve missing node");
    assert_eq!(report.status, "blocked");
    let recipe = report.recipe.as_ref().expect("recipe");
    assert_eq!(recipe.missing_nodes, vec!["NoSuchNodeSAI235".to_string()]);
}

#[test]
fn ac5_recipe_builder_binds_requirements_and_lifecycle_projection() {
    let descriptor = portrait_recipe();
    let profile = creative_profile_for_recipe(
        &descriptor,
        "portrait-sd15",
        "1",
        CreativeProfileLockRef::unpinned("linux-x86_64-gnu"),
        vec![CreativeProfileModel {
            role: "checkpoints".to_string(),
            filename: "v1-5-pruned-emaonly.safetensors".to_string(),
            expected_blake3: None,
            expected_size_bytes: None,
            license: SD15_MODEL_LICENSE.to_string(),
            license_accepted: true,
        }],
        Vec::new(),
        Vec::new(),
    );
    profile.validate().expect("built profile validates");
    let recipe = profile.recipe.as_ref().expect("recipe ref");
    assert_eq!(recipe.recipe_id, descriptor.recipe_id);
    assert_eq!(
        recipe.requirements_digest,
        saiakera::media_models::creative_requirements_digest(&descriptor.requirements)
    );

    // Tampering with the pinned requirements breaks the binding.
    let mut tampered = profile.clone();
    tampered
        .requirements
        .as_mut()
        .expect("requirements")
        .catalog_revision = "0".repeat(64);
    assert_eq!(tampered.validate().unwrap_err().code, MODEL_STALE_PLAN);

    // The SAI-226 projection names the verified-profile capability.
    let desired = DesiredProfile::creative_model_profile();
    assert_eq!(desired.provider_id, "comfy-model-profile");
    assert_eq!(
        desired.required_capabilities,
        vec!["model.profile_verified"]
    );
    assert!(!desired.profile_digest().is_empty());
}

#[test]
fn cli_profiles_resolve_save_rollback_active_round_trip() {
    let root = tmpdir("cli");
    let cache = root.join("cache");
    let bytes = model_bytes(2048, 11);
    let model_file = root.join("v1-5-pruned-emaonly.safetensors");
    fs::write(&model_file, &bytes).expect("write model fixture");
    let digest = digest_of(&bytes);
    let bin = env!("CARGO_BIN_EXE_saiakera");
    let run = |args: &[String]| -> serde_json::Value {
        let out = Command::new(bin)
            .args(args)
            .stdin(std::process::Stdio::null())
            .output()
            .expect("run saiakera cli");
        assert!(
            out.status.success(),
            "cli {args:?} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        serde_json::from_slice(&out.stdout).expect("cli stdout is json")
    };
    let cache_arg = format!("--cache={}", cache.display());
    run(&[
        "media".to_string(),
        "models".to_string(),
        "register-external".to_string(),
        format!("--path={}", model_file.display()),
        "--role=checkpoints".to_string(),
        format!("--license={SD15_MODEL_LICENSE}"),
        "--license-accepted".to_string(),
        "--maintenance-grant".to_string(),
        cache_arg.clone(),
    ]);

    // Unpinned lock + no catalog: degraded (unknowns stay honest).
    let mut profile = base_profile(&digest, bytes.len() as u64);
    profile.platform_lock = CreativeProfileLockRef::unpinned("linux-x86_64-gnu");
    profile.node_pins.clear();
    profile.python_requirements.clear();
    let profile_file = root.join("profile.json");
    fs::write(
        &profile_file,
        serde_json::to_vec_pretty(&profile).expect("serialize profile"),
    )
    .expect("write profile fixture");
    let profile_arg = format!("--profile-file={}", profile_file.display());

    let report = run(&[
        "media".to_string(),
        "profiles".to_string(),
        "resolve".to_string(),
        profile_arg.clone(),
        cache_arg.clone(),
        "--catalog=none".to_string(),
    ]);
    assert_eq!(report["status"], "degraded", "{report}");
    assert_eq!(report["models"][0]["status"], "verified");
    assert_eq!(report["counters"]["installs"], 0);
    assert_eq!(report["counters"]["weights_loaded"], 0);

    let saved = run(&[
        "media".to_string(),
        "profiles".to_string(),
        "save".to_string(),
        profile_arg.clone(),
        "--maintenance-grant".to_string(),
        cache_arg.clone(),
    ]);
    assert_eq!(saved["kind"], "save");
    assert_eq!(saved["profile_version"], "1");

    let mut v2 = profile.clone();
    v2.profile_version = "2".to_string();
    let profile2_file = root.join("profile2.json");
    fs::write(
        &profile2_file,
        serde_json::to_vec_pretty(&v2).expect("serialize v2"),
    )
    .expect("write v2 fixture");
    run(&[
        "media".to_string(),
        "profiles".to_string(),
        "save".to_string(),
        format!("--profile-file={}", profile2_file.display()),
        "--maintenance-grant".to_string(),
        cache_arg.clone(),
    ]);

    let active = run(&[
        "media".to_string(),
        "profiles".to_string(),
        "active".to_string(),
        "--profile=portrait-sd15".to_string(),
        cache_arg.clone(),
    ]);
    assert_eq!(active["profile_version"], "2");

    let rolled = run(&[
        "media".to_string(),
        "profiles".to_string(),
        "rollback".to_string(),
        "--profile=portrait-sd15".to_string(),
        "--to=1".to_string(),
        "--maintenance-grant".to_string(),
        cache_arg.clone(),
    ]);
    assert_eq!(rolled["kind"], "rollback");
    assert_eq!(rolled["from_version"], "2");
    assert_eq!(rolled["profile_digest"], profile.profile_digest());

    // Negative controls: save without grant and resolve of a
    // malformed manifest both refuse with structured errors.
    let out = Command::new(bin)
        .args(["media", "profiles", "save", &profile_arg, &cache_arg])
        .stdin(std::process::Stdio::null())
        .output()
        .expect("run saiakera cli");
    assert!(!out.status.success(), "save without grant must refuse");
    let bad_file = root.join("bad.json");
    fs::write(&bad_file, b"{\"schema\":\"nope\"}").expect("write bad fixture");
    let out = Command::new(bin)
        .args([
            "media",
            "profiles",
            "resolve",
            &format!("--profile-file={}", bad_file.display()),
            &cache_arg,
        ])
        .stdin(std::process::Stdio::null())
        .output()
        .expect("run saiakera cli");
    assert!(!out.status.success(), "malformed manifest must refuse");
}
