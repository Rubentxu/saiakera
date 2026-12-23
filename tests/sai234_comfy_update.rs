//! SAI-234: managed ComfyUI runtime update and
//! rollback — staged candidate, catalog + portrait
//! recipe smoke and capability-diff gates before atomic
//! activation, previous generation and bound jobs
//! preserved, crash/failure reconciliation before retry,
//! and rollback to exact environment references with
//! shared models intact. Deterministic fake
//! provisioner/smoke throughout (the real comfy-cli
//! route stays SAI-232 evidence); the CLI legs drive the
//! shipped binary over a library-built store.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use saiakera::jobs::{CPU_BACKEND, MaintenanceGrant, backend_by_name, provider_bound_backend_name};
use saiakera::media_install::{
    ApprovedSource, COMFY_INSTALL_INJECTED_CRASH, COMFY_INSTALL_PROBE_FAILED,
    COMFY_INSTALL_STALE_PLAN, CheckpointObservation, ComfyInstallCrashPoint, ComfyInstallRequest,
    ComfyInstallToolchain, ComfyProvisioner, ComfyRuntimeAdapter, MINIMAL_CHECKPOINT_NAME,
    MINIMAL_COMFYUI_COMMIT, MINIMAL_COMFYUI_URL, PINNED_COMFY_CLI_VERSION, ProbeObservation,
    ProvisionObservation, comfy_active_manifest, comfy_install_status, comfy_manifest,
    environment_refs_of, install_comfy_runtime, plan_comfy_install, reconcile_comfy_store,
};
use saiakera::media_models::{
    ExternalModelRequest, ModelDescriptor, ModelDownloadRequest, ModelSource, SD15_MODEL_LICENSE,
    bind_model_to_profile, download_model, plan_model_download, register_external_model,
    write_extra_model_paths,
};
use saiakera::media_update::{
    COMFY_UPDATE_CAPABILITY_LOST, COMFY_UPDATE_SMOKE_FAILED, CatalogRecipeSmoke, ComfySmokeChecker,
    ComfySmokeContext, ComfySmokeObservation, apply_comfy_update, plan_comfy_update,
    rollback_comfy_update,
};
use saiakera::provider_lifecycle::{DesiredProfile, ProviderLifecycle, capability_diff};

const TODAY: &str = "2026-12-23";

struct Store(PathBuf);

impl Store {
    fn new(tag: &str) -> Self {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir =
            std::env::temp_dir().join(format!("saiakera-sai234-{tag}-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }

    fn cache(&self) -> PathBuf {
        self.0.join("cache")
    }
}

impl Drop for Store {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn fake_comfy(dir: &Path, version: &str) -> PathBuf {
    let script = dir.join("comfy");
    fs::write(
        &script,
        format!(
            "#!/bin/sh\n\
             for a in \"$@\"; do [ \"$a\" = \"--version\" ] && {{ printf '{{\"version\":\"{version}\"}}\\n'; exit 0; }}; done\n\
             for a in \"$@\"; do [ \"$a\" = \"--help\" ] && {{ echo \"Usage: comfy install --fast-deps --workspace --nvidia --commit\"; exit 0; }}; done\n\
             echo fake-comfy-ok\n"
        ),
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
    }
    script
}

fn toolchain(dir: &Path) -> ComfyInstallToolchain {
    let uv_script = dir.join("uv");
    fs::write(
        &uv_script,
        "#!/bin/sh\nfor a in \"$@\"; do [ \"$a\" = \"--version\" ] && { echo \"uv 0.13.5 (x86_64-unknown-linux-gnu)\"; exit 0; }; done\necho fake-uv-ok\n",
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        fs::set_permissions(&uv_script, fs::Permissions::from_mode(0o755)).unwrap();
    }
    ComfyInstallToolchain::new(
        Some(fake_comfy(dir, PINNED_COMFY_CLI_VERSION)),
        Some(uv_script),
    )
}

fn small_request(cache: &Path) -> ComfyInstallRequest {
    ComfyInstallRequest {
        target_cache_dir: cache.to_path_buf(),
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
                url: "https://example.test/v1-5-pruned-emaonly.safetensors".to_string(),
                reference: MINIMAL_CHECKPOINT_NAME.to_string(),
                expected_size_bytes: None,
                expected_blake3: None,
            },
        ],
        download_budget_bytes: 100_000,
        disk_budget_bytes: 100_000,
        crash_after: None,
    }
}

#[derive(Clone)]
struct FakeProvisioner {
    tag: String,
    fail_provision: bool,
    fail_probe: bool,
    /// `None` observes 3.12.14; `Some("unknown")` loses the
    /// optional `comfy.python_observed` capability.
    python_version: Option<String>,
    /// False loses the required `comfy.catalog_verified`.
    catalog_verified: bool,
    /// True drops CLIPTextEncode from the cataloged set,
    /// which the production recipe smoke must refuse.
    missing_clip: bool,
}

impl FakeProvisioner {
    fn new(tag: &str) -> Self {
        Self {
            tag: tag.to_string(),
            fail_provision: false,
            fail_probe: false,
            python_version: None,
            catalog_verified: true,
            missing_clip: false,
        }
    }
}

impl ComfyProvisioner for FakeProvisioner {
    fn provision(
        &self,
        stage: &Path,
        workspace: &Path,
        _plan: &saiakera::media_install::ComfyInstallPlan,
    ) -> Result<ProvisionObservation, saiakera::jobs::JobError> {
        if self.fail_provision {
            return Err(saiakera::jobs::JobError {
                code: "comfy_install_provision_failed",
                message: "fake provision failure".to_string(),
                path: None,
            });
        }
        fs::create_dir_all(workspace.join(".venv").join("bin")).unwrap();
        fs::create_dir_all(workspace.join("models").join("checkpoints")).unwrap();
        fs::create_dir_all(stage.join(".uv-cache")).unwrap();
        fs::write(
            workspace.join("main.py"),
            format!("# fake comfy {}\n", self.tag),
        )
        .unwrap();
        fs::write(workspace.join(".venv").join("bin").join("python"), []).unwrap();
        let checkpoint_bytes = format!("fake-checkpoint-{}", self.tag);
        fs::write(
            workspace
                .join("models")
                .join("checkpoints")
                .join(MINIMAL_CHECKPOINT_NAME),
            &checkpoint_bytes,
        )
        .unwrap();
        fs::write(stage.join(".uv-cache").join("blob"), [7u8; 128]).unwrap();
        Ok(ProvisionObservation {
            comfyui_version: "unknown".to_string(),
            comfyui_commit: MINIMAL_COMFYUI_COMMIT.to_string(),
            python_version: self
                .python_version
                .clone()
                .unwrap_or_else(|| "3.12.14".to_string()),
            torch_version: format!("2.14.1+fake-{}", self.tag),
            checkpoints: vec![CheckpointObservation {
                filename: MINIMAL_CHECKPOINT_NAME.to_string(),
                size_bytes: checkpoint_bytes.len() as u64,
                blake3: blake3::hash(checkpoint_bytes.as_bytes())
                    .to_hex()
                    .to_string(),
            }],
            download_bytes_observed: 128 + checkpoint_bytes.len() as u64,
            uv_cache_bytes: 128,
            comfy_cli_runs: 2,
            duration_ms: 11,
        })
    }

    fn probe(
        &self,
        _stage: &Path,
        _workspace: &Path,
        _plan: &saiakera::media_install::ComfyInstallPlan,
    ) -> Result<ProbeObservation, saiakera::jobs::JobError> {
        if self.fail_probe {
            return Err(saiakera::jobs::JobError {
                code: COMFY_INSTALL_PROBE_FAILED,
                message: "fake probe failure".to_string(),
                path: None,
            });
        }
        let mut nodes: Vec<String> = vec![
            "CheckpointLoaderSimple".to_string(),
            "EmptyLatentImage".to_string(),
            "KSampler".to_string(),
            "SaveImage".to_string(),
            "VAEDecode".to_string(),
        ];
        if !self.missing_clip {
            nodes.push("CLIPTextEncode".to_string());
        }
        nodes.sort();
        Ok(ProbeObservation {
            server_version: "0.49.3".to_string(),
            devices: vec!["cuda:0 fake".to_string()],
            node_count: if self.catalog_verified { 900 } else { 0 },
            catalog_revision: if self.catalog_verified {
                blake3::hash(format!("catalog-{}", self.tag).as_bytes())
                    .to_hex()
                    .to_string()
            } else {
                String::new()
            },
            checkpoints: vec![MINIMAL_CHECKPOINT_NAME.to_string()],
            cataloged_nodes: nodes,
            cataloged_models: vec![MINIMAL_CHECKPOINT_NAME.to_string()],
            duration_ms: 13,
        })
    }
}

/// Deterministic stub smoke: fixed pass (or fixed refusal)
/// recording how often the gate actually ran.
struct StubSmoke {
    fail: bool,
    calls: Arc<AtomicU64>,
}

impl StubSmoke {
    fn passing() -> (Self, Arc<AtomicU64>) {
        let calls = Arc::new(AtomicU64::new(0));
        (
            Self {
                fail: false,
                calls: calls.clone(),
            },
            calls,
        )
    }
}

impl ComfySmokeChecker for StubSmoke {
    fn smoke(
        &self,
        ctx: &ComfySmokeContext<'_>,
    ) -> Result<ComfySmokeObservation, saiakera::jobs::JobError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        if self.fail {
            return Err(saiakera::jobs::JobError {
                code: COMFY_UPDATE_SMOKE_FAILED,
                message: "stub smoke refusal".to_string(),
                path: None,
            });
        }
        Ok(ComfySmokeObservation {
            recipe_id: "character-portrait".to_string(),
            recipe_version: "1".to_string(),
            catalog_revision: ctx.probe.catalog_revision.clone(),
            verified_nodes: ctx.plan.required_nodes.clone(),
            verified_models: ctx
                .manifest
                .checkpoints
                .iter()
                .map(|c| c.filename.clone())
                .collect(),
            duration_ms: 3,
        })
    }
}

fn owner() -> MaintenanceGrant {
    MaintenanceGrant::owner("local-owner")
}

fn install_ok(
    request: &ComfyInstallRequest,
    toolchain: &ComfyInstallToolchain,
    provisioner: &FakeProvisioner,
) -> saiakera::media_install::ComfyInstallReceipt {
    let plan = plan_comfy_install(request, toolchain).unwrap();
    assert_eq!(plan.status, "ready", "{plan:?}");
    install_comfy_runtime(
        request,
        toolchain,
        &plan,
        &plan.plan_digest,
        &owner(),
        TODAY,
        provisioner,
    )
    .unwrap()
}

fn apply_update_ok(
    request: &ComfyInstallRequest,
    toolchain: &ComfyInstallToolchain,
    provisioner: &FakeProvisioner,
    smoke: &dyn ComfySmokeChecker,
    mapping: Option<(&str, &Path)>,
) -> saiakera::media_update::ComfyUpdateReceipt {
    let plan = plan_comfy_update(request, toolchain).unwrap();
    assert_eq!(plan.status, "ready", "{plan:?}");
    apply_comfy_update(
        request,
        toolchain,
        &plan.plan_digest,
        &owner(),
        TODAY,
        provisioner,
        smoke,
        mapping,
    )
    .unwrap()
}

/// Relative-path -> blake3 map of every regular file under
/// `root` (following no symlinks), for exact tree equality.
fn tree_digests(root: &Path) -> Vec<(String, String, u64)> {
    let mut out: Vec<(String, String, u64)> = Vec::new();
    let mut stack: Vec<PathBuf> = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let metadata = fs::symlink_metadata(&path).unwrap();
            if metadata.file_type().is_symlink() {
                out.push((
                    path.to_string_lossy().into_owned(),
                    "symlink".to_string(),
                    0,
                ));
            } else if metadata.is_dir() {
                stack.push(path);
            } else if metadata.is_file() {
                let bytes = fs::read(&path).unwrap();
                out.push((
                    path.strip_prefix(root)
                        .unwrap()
                        .to_string_lossy()
                        .into_owned(),
                    blake3::hash(&bytes).to_hex().to_string(),
                    bytes.len() as u64,
                ));
            }
        }
    }
    out.sort();
    out
}

fn staging_leftovers(cache: &Path) -> Vec<String> {
    match fs::read_dir(cache) {
        Ok(entries) => entries
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|name| name.starts_with(".staging-"))
            .collect(),
        Err(_) => Vec::new(),
    }
}

/// SAI-234 AC1+AC3 happy path: stage v2 separately, smoke
/// the staged catalog + portrait recipe and diff
/// capabilities before atomic activation; the previous
/// generation, its bound job name and the shared models
/// (managed blob + external file) survive; rollback then
/// restores v1's exact environment references and mapping.
#[test]
fn happy_update_smoke_diff_then_exact_rollback_with_models_and_jobs() {
    let store = Store::new("happy");
    let cache = store.cache();
    let toolchain = toolchain(store.path());
    let request = small_request(&cache);

    let v1 = install_ok(&request, &toolchain, &FakeProvisioner::new("v1"));
    let env1 = environment_refs_of(&comfy_manifest(&cache, &v1.instance_id).unwrap());

    // Jobs bound to v1 before the update (SAI-214/159 seam).
    let desired = DesiredProfile::comfy_runtime();
    let bound_v1 =
        provider_bound_backend_name(CPU_BACKEND, &v1.instance_id, &desired.profile_digest())
            .unwrap();

    // External sentinel installation: must never be mutated.
    let external_comfy = store.path().join("external-comfy");
    fs::create_dir_all(external_comfy.join("custom_nodes")).unwrap();
    fs::write(
        external_comfy.join("main.py"),
        "# external comfy sentinel\n",
    )
    .unwrap();
    fs::write(
        external_comfy.join("custom_nodes").join("node.py"),
        "sentinel node bytes\n",
    )
    .unwrap();
    let external_before = tree_digests(&external_comfy);

    // Shared models: one managed blob bound to both
    // runtime profiles, one external file bound to v1.
    let source_file = store.path().join("fixture.safetensors");
    let managed_bytes: Vec<u8> = (0..512u32).map(|i| (i % 251) as u8).collect();
    fs::write(&source_file, &managed_bytes).unwrap();
    let managed_digest = blake3::hash(&managed_bytes).to_hex().to_string();
    let descriptor = ModelDescriptor {
        filename: MINIMAL_CHECKPOINT_NAME.to_string(),
        role: "checkpoints".to_string(),
        expected_blake3: managed_digest.clone(),
        expected_size_bytes: Some(managed_bytes.len() as u64),
        license: SD15_MODEL_LICENSE.to_string(),
        license_accepted: true,
        source: ModelSource {
            kind: "local-file".to_string(),
            location: source_file.display().to_string(),
        },
    };
    let dl_request = ModelDownloadRequest {
        cache_dir: cache.clone(),
        model: descriptor,
        download_budget_bytes: 1_000_000,
        interrupt_after_bytes: None,
    };
    let dl_plan = plan_model_download(&dl_request).unwrap();
    download_model(&dl_request, &dl_plan.plan_digest, &owner(), TODAY).unwrap();

    let external_file = store.path().join("external-model.safetensors");
    let external_bytes: Vec<u8> = (0..256u32).map(|i| ((i * 7) % 251) as u8).collect();
    fs::write(&external_file, &external_bytes).unwrap();
    let external_receipt = register_external_model(
        &ExternalModelRequest {
            cache_dir: cache.clone(),
            path: external_file.clone(),
            role: "checkpoints".to_string(),
            license: SD15_MODEL_LICENSE.to_string(),
            license_accepted: true,
            expected_blake3: None,
        },
        &owner(),
        TODAY,
    )
    .unwrap();
    assert_eq!(external_receipt.bytes_copied, 0);

    bind_model_to_profile(&cache, "runtime-v1", &managed_digest, None, &owner()).unwrap();
    bind_model_to_profile(
        &cache,
        "runtime-v1",
        &external_receipt.blake3,
        None,
        &owner(),
    )
    .unwrap();
    bind_model_to_profile(&cache, "runtime-v2", &managed_digest, None, &owner()).unwrap();
    bind_model_to_profile(
        &cache,
        "runtime-v2",
        &external_receipt.blake3,
        None,
        &owner(),
    )
    .unwrap();

    let ws1 = store.path().join("ws1");
    let ws2 = store.path().join("ws2");
    fs::create_dir_all(&ws1).unwrap();
    fs::create_dir_all(&ws2).unwrap();
    let map_out1 = ws1.join("extra_model_paths.yaml");
    let map_out2 = ws2.join("extra_model_paths.yaml");
    let map1 = write_extra_model_paths(&cache, "runtime-v1", &map_out1, &owner()).unwrap();
    let map1_text = fs::read_to_string(&map_out1).unwrap();
    let blob_before = fs::read(
        cache
            .join("models/shared/checkpoints")
            .join(&managed_digest)
            .join(MINIMAL_CHECKPOINT_NAME),
    )
    .unwrap();

    // Read-only update plan: stable digest naming v1's
    // exact references, and the store tree is untouched.
    let tree_before_plan = tree_digests(&cache);
    let plan = plan_comfy_update(&request, &toolchain).unwrap();
    let plan_again = plan_comfy_update(&request, &toolchain).unwrap();
    assert_eq!(plan.plan_digest, plan_again.plan_digest);
    assert_eq!(plan.status, "ready");
    assert!(plan.read_only && !plan.network);
    assert_eq!(
        plan.current_instance_id.as_deref(),
        Some(v1.instance_id.as_str())
    );
    assert_eq!(plan.current_environment.as_ref(), Some(&env1));
    assert_eq!(plan.recipe_id, "character-portrait");
    assert_eq!(plan.counters.staging_writes, 0);
    assert_eq!(
        tree_digests(&cache),
        tree_before_plan,
        "planning writes nothing"
    );

    // v2 loses only the optional python_observed capability.
    let v2_probe = FakeProvisioner {
        python_version: Some("unknown".to_string()),
        ..FakeProvisioner::new("v2")
    };
    let receipt = apply_update_ok(
        &request,
        &toolchain,
        &v2_probe,
        &CatalogRecipeSmoke::portrait(),
        Some(("runtime-v2", &map_out2)),
    );
    assert!(receipt.active);
    assert_ne!(receipt.instance_id, v1.instance_id);
    assert_eq!(
        receipt.previous_instance_id.as_deref(),
        Some(v1.instance_id.as_str())
    );
    assert_eq!(receipt.previous_environment.as_ref(), Some(&env1));
    assert!(receipt.environment.torch_version.contains("v2"));
    assert_eq!(receipt.smoke.recipe_id, "character-portrait");
    assert_eq!(receipt.smoke.recipe_version, "1");
    assert!(
        receipt
            .smoke
            .verified_nodes
            .contains(&"CLIPTextEncode".to_string()),
        "production smoke verified the full template: {:?}",
        receipt.smoke.verified_nodes
    );
    assert_eq!(
        receipt.smoke.verified_models,
        vec![MINIMAL_CHECKPOINT_NAME.to_string()]
    );
    assert!(
        receipt
            .capability_diff
            .lost_required_capabilities
            .is_empty()
    );
    assert_eq!(
        receipt.capability_diff.lost_optional_capabilities,
        vec!["comfy.python_observed".to_string()]
    );
    assert_eq!(receipt.reconcile.completed_history_receipts, 0);
    assert!(!receipt.global_interrupt);
    assert_eq!(receipt.counters.new_world_samples, 0);
    let mapping2 = receipt.model_mapping.expect("mapping rewritten");
    assert!(
        mapping2
            .models
            .iter()
            .any(|m| m.blake3 == managed_digest && m.origin == "managed"),
        "{mapping2:?}"
    );
    assert!(
        mapping2
            .models
            .iter()
            .any(|m| m.blake3 == external_receipt.blake3 && m.origin == "external"),
        "{mapping2:?}"
    );

    // Previous generation retained verbatim; new jobs bind
    // the new identity while v1's bound name still resolves.
    let status = comfy_install_status(&cache).unwrap();
    assert_eq!(status.generations.len(), 2);
    assert_eq!(
        comfy_manifest(&cache, &v1.instance_id).map(|m| environment_refs_of(&m)),
        Some(env1.clone())
    );
    let bound_v2 =
        provider_bound_backend_name(CPU_BACKEND, &receipt.instance_id, &desired.profile_digest())
            .unwrap();
    assert_ne!(bound_v1, bound_v2);
    assert!(
        backend_by_name(&bound_v1).is_ok(),
        "v1-bound jobs still resolve"
    );
    assert_eq!(
        provider_bound_backend_name(CPU_BACKEND, &v1.instance_id, &desired.profile_digest())
            .unwrap(),
        bound_v1
    );

    // The shared diff agrees with the SAI-226 lifecycle plan
    // over the same two observed instances.
    let mut lifecycle = ProviderLifecycle::new(ComfyRuntimeAdapter::new(cache.clone()));
    let discovered = lifecycle.discover(&desired);
    assert_eq!(discovered.len(), 2);
    let v1_observed = discovered
        .iter()
        .find(|o| o.instance_id == v1.instance_id)
        .unwrap()
        .clone();
    let v2_observed = discovered
        .iter()
        .find(|o| o.instance_id == receipt.instance_id)
        .unwrap()
        .clone();
    let pure = capability_diff(Some(&v1_observed), &v2_observed, &desired);
    assert_eq!(
        pure.lost_optional_capabilities,
        receipt.capability_diff.lost_optional_capabilities
    );
    assert_eq!(
        pure.lost_required_capabilities,
        receipt.capability_diff.lost_required_capabilities
    );
    assert_eq!(
        pure.gained_capabilities,
        receipt.capability_diff.gained_capabilities
    );

    // Rollback restores v1's exact references + mapping.
    let rolled = rollback_comfy_update(
        &cache,
        Some(&v1.instance_id),
        &owner(),
        TODAY,
        Some(("runtime-v1", &map_out1)),
    )
    .unwrap();
    assert_eq!(rolled.to_instance_id, v1.instance_id);
    assert_eq!(
        rolled.from_instance_id.as_deref(),
        Some(receipt.instance_id.as_str())
    );
    assert_eq!(
        rolled.environment, env1,
        "exact references restored verbatim"
    );
    assert_eq!(rolled.requests_made, 0);
    assert!(!rolled.global_interrupt);
    assert_eq!(rolled.completed_history_receipts, 0);
    let restored_mapping = rolled.model_mapping.expect("mapping rewritten on rollback");
    assert_eq!(restored_mapping.yaml_blake3, map1.yaml_blake3);
    assert_eq!(fs::read_to_string(&map_out1).unwrap(), map1_text);
    assert_eq!(
        comfy_install_status(&cache)
            .unwrap()
            .active_instance_id
            .as_deref(),
        Some(v1.instance_id.as_str())
    );
    assert_eq!(
        comfy_active_manifest(&cache)
            .unwrap()
            .map(|m| environment_refs_of(&m)),
        Some(env1)
    );

    // Shared bytes and the external installation are intact.
    let blob_after = fs::read(
        cache
            .join("models/shared/checkpoints")
            .join(&managed_digest)
            .join(MINIMAL_CHECKPOINT_NAME),
    )
    .unwrap();
    assert_eq!(blob_after, blob_before);
    assert_eq!(fs::read(&external_file).unwrap(), external_bytes);
    assert_eq!(tree_digests(&external_comfy), external_before);
}

/// SAI-234 AC1/AC2 negative gates: a failed production
/// smoke, a lost required capability, a failed provision
/// and a failed probe each leave v1 active with no new
/// generation committed and no stage left behind.
#[test]
fn failed_smoke_capability_and_stage_never_activate() {
    let store = Store::new("gates");
    let cache = store.cache();
    let toolchain = toolchain(store.path());
    let request = small_request(&cache);
    let v1 = install_ok(&request, &toolchain, &FakeProvisioner::new("v1"));
    let assert_v1_active = |label: &str| {
        let status = comfy_install_status(&cache).unwrap();
        assert_eq!(
            status.active_instance_id.as_deref(),
            Some(v1.instance_id.as_str()),
            "{label}: known-good runtime stays active"
        );
        assert_eq!(status.generations.len(), 1, "{label}: nothing committed");
        assert!(
            staging_leftovers(&cache).is_empty(),
            "{label}: no stage left"
        );
    };

    // (a) Production smoke refuses a catalog missing a
    // template node (CLIPTextEncode) — before activation.
    let plan = plan_comfy_update(&request, &toolchain).unwrap();
    let missing_clip = FakeProvisioner {
        missing_clip: true,
        ..FakeProvisioner::new("v2")
    };
    let err = apply_comfy_update(
        &request,
        &toolchain,
        &plan.plan_digest,
        &owner(),
        TODAY,
        &missing_clip,
        &CatalogRecipeSmoke::portrait(),
        None,
    )
    .unwrap_err();
    assert_eq!(err.code, COMFY_UPDATE_SMOKE_FAILED, "{err:?}");
    assert_v1_active("smoke failure");

    // (b) Stub smoke passes, but the diff loses the required
    // catalog capability: activation refuses on the diff gate.
    let (stub, calls) = StubSmoke::passing();
    let no_catalog = FakeProvisioner {
        catalog_verified: false,
        ..FakeProvisioner::new("v3")
    };
    let plan = plan_comfy_update(&request, &toolchain).unwrap();
    let err = apply_comfy_update(
        &request,
        &toolchain,
        &plan.plan_digest,
        &owner(),
        TODAY,
        &no_catalog,
        &stub,
        None,
    )
    .unwrap_err();
    assert_eq!(err.code, COMFY_UPDATE_CAPABILITY_LOST, "{err:?}");
    assert!(err.message.contains("comfy.catalog_verified"), "{err:?}");
    assert_eq!(
        calls.load(Ordering::SeqCst),
        1,
        "smoke ran before the diff gate"
    );
    assert_v1_active("capability loss");

    // (c) Provision failure and (d) probe failure.
    for (label, provisioner, code) in [
        (
            "provision failure",
            FakeProvisioner {
                fail_provision: true,
                ..FakeProvisioner::new("v4")
            },
            "comfy_install_provision_failed",
        ),
        (
            "probe failure",
            FakeProvisioner {
                fail_probe: true,
                ..FakeProvisioner::new("v5")
            },
            COMFY_INSTALL_PROBE_FAILED,
        ),
    ] {
        let plan = plan_comfy_update(&request, &toolchain).unwrap();
        let err = apply_comfy_update(
            &request,
            &toolchain,
            &plan.plan_digest,
            &owner(),
            TODAY,
            &provisioner,
            &CatalogRecipeSmoke::portrait(),
            None,
        )
        .unwrap_err();
        assert_eq!(err.code, code, "{label}: {err:?}");
        assert_v1_active(label);
    }
}

/// SAI-234 AC2: a crash after the version commit leaves
/// the previous runtime active and the new version as a
/// retained orphan; reconciliation reports it without
/// activating it, and the retry reuses it idempotently.
#[test]
fn crash_after_version_commit_reconciles_orphan_then_retry_reuses() {
    let store = Store::new("crash-version");
    let cache = store.cache();
    let toolchain = toolchain(store.path());
    let request = small_request(&cache);
    let v1 = install_ok(&request, &toolchain, &FakeProvisioner::new("v1"));

    let mut crashing = request.clone();
    crashing.crash_after = Some(ComfyInstallCrashPoint::AfterVersionCommit);
    let plan = plan_comfy_update(&crashing, &toolchain).unwrap();
    let err = apply_comfy_update(
        &crashing,
        &toolchain,
        &plan.plan_digest,
        &owner(),
        TODAY,
        &FakeProvisioner::new("v2"),
        &CatalogRecipeSmoke::portrait(),
        None,
    )
    .unwrap_err();
    assert_eq!(err.code, COMFY_INSTALL_INJECTED_CRASH);
    let status = comfy_install_status(&cache).unwrap();
    assert_eq!(
        status.active_instance_id.as_deref(),
        Some(v1.instance_id.as_str())
    );
    assert_eq!(status.generations.len(), 2, "committed orphan retained");

    let report = reconcile_comfy_store(&cache, &owner(), TODAY).unwrap();
    assert!(report.active_consistent);
    assert_eq!(report.completed_history_receipts, 0);
    assert_eq!(report.orphan_versions.len(), 1);
    assert_ne!(report.orphan_versions[0], v1.instance_id);
    assert_eq!(
        comfy_install_status(&cache)
            .unwrap()
            .active_instance_id
            .as_deref(),
        Some(v1.instance_id.as_str()),
        "reconcile never activates the orphan"
    );
    let again = reconcile_comfy_store(&cache, &owner(), TODAY).unwrap();
    assert_eq!(again.completed_history_receipts, 0);
    assert_eq!(again.orphan_versions.len(), 1);

    // Retry completes through the retained version.
    let receipt = apply_update_ok(
        &request,
        &toolchain,
        &FakeProvisioner::new("v2"),
        &CatalogRecipeSmoke::portrait(),
        None,
    );
    assert_eq!(receipt.instance_id, report.orphan_versions[0]);
    let status = comfy_install_status(&cache).unwrap();
    assert_eq!(status.generations.len(), 2);
    assert_eq!(
        status.active_instance_id.as_deref(),
        Some(receipt.instance_id.as_str())
    );
}

/// SAI-234 AC2: a crash after the stage leaves a stale
/// stage that reconciliation clears before the retry.
#[test]
fn crash_after_stage_reconcile_clears_then_retry() {
    let store = Store::new("crash-stage");
    let cache = store.cache();
    let toolchain = toolchain(store.path());
    let request = small_request(&cache);
    let v1 = install_ok(&request, &toolchain, &FakeProvisioner::new("v1"));

    let mut crashing = request.clone();
    crashing.crash_after = Some(ComfyInstallCrashPoint::AfterStage);
    let plan = plan_comfy_update(&crashing, &toolchain).unwrap();
    let err = apply_comfy_update(
        &crashing,
        &toolchain,
        &plan.plan_digest,
        &owner(),
        TODAY,
        &FakeProvisioner::new("v2"),
        &CatalogRecipeSmoke::portrait(),
        None,
    )
    .unwrap_err();
    assert_eq!(err.code, COMFY_INSTALL_INJECTED_CRASH);
    assert_eq!(
        comfy_install_status(&cache)
            .unwrap()
            .active_instance_id
            .as_deref(),
        Some(v1.instance_id.as_str())
    );
    assert!(
        !staging_leftovers(&cache).is_empty(),
        "the interrupted stage remains for reconciliation"
    );

    let report = reconcile_comfy_store(&cache, &owner(), TODAY).unwrap();
    assert_eq!(report.stale_stages_cleared.len(), 1, "{report:?}");
    assert!(staging_leftovers(&cache).is_empty());

    let receipt = apply_update_ok(
        &request,
        &toolchain,
        &FakeProvisioner::new("v2"),
        &CatalogRecipeSmoke::portrait(),
        None,
    );
    assert_eq!(
        comfy_install_status(&cache)
            .unwrap()
            .active_instance_id
            .as_deref(),
        Some(receipt.instance_id.as_str())
    );
}

/// SAI-234 AC2 (manual reconcile): a crash after the
/// active write leaves the new runtime active with its
/// history receipt missing; reconciliation completes it
/// exactly once from the manifest, then rollback works.
#[test]
fn crash_after_active_write_manual_reconcile_completes_once() {
    let store = Store::new("crash-active");
    let cache = store.cache();
    let toolchain = toolchain(store.path());
    let request = small_request(&cache);
    let v1 = install_ok(&request, &toolchain, &FakeProvisioner::new("v1"));
    let env1 = environment_refs_of(&comfy_manifest(&cache, &v1.instance_id).unwrap());

    let mut crashing = request.clone();
    crashing.crash_after = Some(ComfyInstallCrashPoint::AfterActiveWrite);
    let plan = plan_comfy_update(&crashing, &toolchain).unwrap();
    let err = apply_comfy_update(
        &crashing,
        &toolchain,
        &plan.plan_digest,
        &owner(),
        TODAY,
        &FakeProvisioner::new("v2"),
        &CatalogRecipeSmoke::portrait(),
        None,
    )
    .unwrap_err();
    assert_eq!(err.code, COMFY_INSTALL_INJECTED_CRASH);
    let crashed_active = comfy_install_status(&cache)
        .unwrap()
        .active_instance_id
        .unwrap();
    assert_ne!(crashed_active, v1.instance_id);

    let report = reconcile_comfy_store(&cache, &owner(), TODAY).unwrap();
    assert_eq!(report.completed_history_receipts, 1);
    assert_eq!(
        report.active_instance_id.as_deref(),
        Some(crashed_active.as_str())
    );
    let again = reconcile_comfy_store(&cache, &owner(), TODAY).unwrap();
    assert_eq!(
        again.completed_history_receipts, 0,
        "completion is idempotent"
    );

    let rolled = rollback_comfy_update(&cache, None, &owner(), TODAY, None).unwrap();
    assert_eq!(rolled.to_instance_id, v1.instance_id);
    assert_eq!(rolled.environment, env1);
    assert_eq!(rolled.completed_history_receipts, 0);
}

/// SAI-234 AC2 (rollback auto-reconcile): the same crash
/// is completed inside rollback itself, so the implicit
/// rollback target is never hidden by the missing receipt.
#[test]
fn crash_after_active_write_rollback_reconciles_itself() {
    let store = Store::new("crash-rollback");
    let cache = store.cache();
    let toolchain = toolchain(store.path());
    let request = small_request(&cache);
    let v1 = install_ok(&request, &toolchain, &FakeProvisioner::new("v1"));
    let env1 = environment_refs_of(&comfy_manifest(&cache, &v1.instance_id).unwrap());

    let mut crashing = request.clone();
    crashing.crash_after = Some(ComfyInstallCrashPoint::AfterActiveWrite);
    let plan = plan_comfy_update(&crashing, &toolchain).unwrap();
    let _ = apply_comfy_update(
        &crashing,
        &toolchain,
        &plan.plan_digest,
        &owner(),
        TODAY,
        &FakeProvisioner::new("v2"),
        &CatalogRecipeSmoke::portrait(),
        None,
    )
    .unwrap_err();

    let rolled = rollback_comfy_update(&cache, None, &owner(), TODAY, None).unwrap();
    assert_eq!(rolled.completed_history_receipts, 1);
    assert_eq!(rolled.to_instance_id, v1.instance_id);
    assert_eq!(rolled.environment, env1);
    assert_eq!(
        comfy_install_status(&cache)
            .unwrap()
            .active_instance_id
            .as_deref(),
        Some(v1.instance_id.as_str())
    );
}

/// SAI-234 AC1 negatives: a stale update digest (current
/// runtime moved after planning) and missing grants refuse
/// before anything is staged or switched.
#[test]
fn stale_digest_and_grant_refusals_leave_no_trace() {
    let store = Store::new("stale");
    let cache = store.cache();
    let toolchain = toolchain(store.path());
    let request = small_request(&cache);
    let v1 = install_ok(&request, &toolchain, &FakeProvisioner::new("v1"));

    let stale_plan = plan_comfy_update(&request, &toolchain).unwrap();
    let v2 = install_ok(&request, &toolchain, &FakeProvisioner::new("v2"));

    let err = apply_comfy_update(
        &request,
        &toolchain,
        &stale_plan.plan_digest,
        &owner(),
        TODAY,
        &FakeProvisioner::new("v3"),
        &CatalogRecipeSmoke::portrait(),
        None,
    )
    .unwrap_err();
    assert_eq!(err.code, COMFY_INSTALL_STALE_PLAN, "{err:?}");
    let status = comfy_install_status(&cache).unwrap();
    assert_eq!(
        status.active_instance_id.as_deref(),
        Some(v2.instance_id.as_str())
    );
    assert_eq!(
        status.generations.len(),
        2,
        "the refused update staged nothing committed"
    );
    assert!(staging_leftovers(&cache).is_empty());

    let fresh_plan = plan_comfy_update(&request, &toolchain).unwrap();
    let no_grant = apply_comfy_update(
        &request,
        &toolchain,
        &fresh_plan.plan_digest,
        &MaintenanceGrant::read_only("guest"),
        TODAY,
        &FakeProvisioner::new("v3"),
        &CatalogRecipeSmoke::portrait(),
        None,
    )
    .unwrap_err();
    assert_eq!(no_grant.code, "permiso_denegado");
    let rb = rollback_comfy_update(
        &cache,
        None,
        &MaintenanceGrant::read_only("guest"),
        TODAY,
        None,
    )
    .unwrap_err();
    assert_eq!(rb.code, "permiso_denegado");
    assert_eq!(
        comfy_install_status(&cache)
            .unwrap()
            .active_instance_id
            .as_deref(),
        Some(v2.instance_id.as_str())
    );
    assert_eq!(comfy_install_status(&cache).unwrap().generations.len(), 2);
    let _ = v1;
}

/// SAI-234 public CLI consumer: `media update plan` is
/// byte-identical to the library plan, reconcile and
/// rollback drive the real binary over a library-built
/// store, and ungranted rollback refuses.
#[test]
fn cli_update_plan_reconcile_and_rollback() {
    let store = Store::new("cli");
    let cache = store.cache();
    let toolchain = toolchain(store.path());
    let request = small_request(&cache);
    let v1 = install_ok(&request, &toolchain, &FakeProvisioner::new("v1"));
    let v2 = install_ok(&request, &toolchain, &FakeProvisioner::new("v2"));
    let comfy = fake_comfy(store.path(), PINNED_COMFY_CLI_VERSION);
    let uv = store.path().join("uv");
    let bin = env!("CARGO_BIN_EXE_saiakera");

    let run = |args: &[String]| {
        Command::new(bin)
            .args(args)
            .output()
            .expect("spawn saiakera binary")
    };
    let cache_arg = format!("--cache={}", cache.display());
    let comfy_arg = format!("--comfy-cli={}", comfy.display());
    let uv_arg = format!("--uv={}", uv.display());

    let planned = run(&[
        "media".to_string(),
        "update".to_string(),
        "plan".to_string(),
        cache_arg.clone(),
        comfy_arg.clone(),
        uv_arg.clone(),
    ]);
    assert!(
        planned.status.success(),
        "plan stderr: {}",
        String::from_utf8_lossy(&planned.stderr)
    );
    let doc: serde_json::Value = serde_json::from_slice(&planned.stdout).unwrap();
    assert_eq!(doc["schema"], "saiakera.comfy-update-plan.v1");
    assert_eq!(doc["status"], "ready");
    assert_eq!(doc["current_instance_id"], v2.instance_id);
    // The CLI builds the minimal-profile request (real
    // budgets); the library twin must use the same request
    // shape and toolchain paths for a byte-identical digest.
    let cli_request = saiakera::media_install::minimal_install_request(cache.clone());
    let library = plan_comfy_update(&cli_request, &toolchain).unwrap();
    assert_eq!(doc["plan_digest"], library.plan_digest);

    let reconciled = run(&[
        "media".to_string(),
        "update".to_string(),
        "reconcile".to_string(),
        "--maintenance-grant".to_string(),
        cache_arg.clone(),
        format!("--date={TODAY}"),
    ]);
    assert!(
        reconciled.status.success(),
        "reconcile stderr: {}",
        String::from_utf8_lossy(&reconciled.stderr)
    );
    let doc: serde_json::Value = serde_json::from_slice(&reconciled.stdout).unwrap();
    assert_eq!(doc["schema"], "saiakera.comfy-install-reconcile.v1");
    assert_eq!(doc["completed_history_receipts"], 0);
    assert_eq!(doc["active_consistent"], true);

    let refused = run(&[
        "media".to_string(),
        "update".to_string(),
        "rollback".to_string(),
        cache_arg.clone(),
        format!("--date={TODAY}"),
    ]);
    assert!(!refused.status.success(), "ungranted rollback must refuse");

    let rolled = run(&[
        "media".to_string(),
        "update".to_string(),
        "rollback".to_string(),
        "--maintenance-grant".to_string(),
        cache_arg.clone(),
        format!("--date={TODAY}"),
    ]);
    assert!(
        rolled.status.success(),
        "rollback stderr: {}",
        String::from_utf8_lossy(&rolled.stderr)
    );
    let doc: serde_json::Value = serde_json::from_slice(&rolled.stdout).unwrap();
    assert_eq!(doc["schema"], "saiakera.comfy-update-rollback.v1");
    assert_eq!(doc["to_instance_id"], v1.instance_id);
    assert_eq!(doc["environment"]["instance_id"], v1.instance_id);
    assert_eq!(doc["global_interrupt"], false);
    assert_eq!(doc["requests_made"], 0);
    assert_eq!(
        comfy_install_status(&cache)
            .unwrap()
            .active_instance_id
            .as_deref(),
        Some(v1.instance_id.as_str())
    );

    // Degraded planning stays a report (exit 0), never a crash.
    let degraded = run(&[
        "media".to_string(),
        "update".to_string(),
        "plan".to_string(),
        cache_arg.clone(),
        "--comfy-cli=/nonexistent/comfy".to_string(),
        "--uv=/nonexistent/uv".to_string(),
    ]);
    assert!(degraded.status.success());
    let doc: serde_json::Value = serde_json::from_slice(&degraded.stdout).unwrap();
    assert_eq!(doc["status"], "degraded");
}
