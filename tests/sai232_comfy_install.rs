//! SAI-232: private ComfyUI installation from a pinned
//! plan — grant/digest/budget refusals, staged commit
//! with crash recovery, status/rollback diagnostics and
//! the SAI-226 lifecycle adapter, over a fake
//! provisioner (the real comfy-cli route is evidence
//! leg `evidence/sai232-comfy-install.json`).

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use saiakera::jobs::MaintenanceGrant;
use saiakera::media_install::{
    ApprovedSource, COMFY_INSTALL_BUDGET_EXCEEDED, COMFY_INSTALL_INJECTED_CRASH,
    COMFY_INSTALL_PROBE_FAILED, COMFY_INSTALL_STALE_PLAN, COMFY_INSTALL_TOOL_MISMATCH,
    CheckpointObservation, ComfyInstallCrashPoint, ComfyInstallRequest, ComfyInstallToolchain,
    ComfyProvisioner, ComfyRuntimeAdapter, MINIMAL_CHECKPOINT_NAME, MINIMAL_CHECKPOINT_SIZE_BYTES,
    MINIMAL_COMFYUI_COMMIT, MINIMAL_COMFYUI_URL, PINNED_COMFY_CLI_VERSION, ProbeObservation,
    ProvisionObservation, comfy_install_status, install_comfy_runtime, minimal_install_request,
    plan_comfy_install, rollback_comfy_install,
};
use saiakera::provider_lifecycle::{DesiredProfile, ProviderLifecycle};

const TODAY: &str = "2026-12-23";

struct Store(PathBuf);

impl Store {
    fn new(tag: &str) -> Self {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir =
            std::env::temp_dir().join(format!("saiakera-sai232-{tag}-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Store {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn fake_hex(seed: &str) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in seed.bytes() {
        hash ^= byte as u64;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{hash:016x}{hash:016x}{hash:016x}{hash:016x}")
}

/// Writes an executable fake `comfy` answering the
/// version probe with `version` and `install --help`
/// naming the uv route, like the pinned 1.33.0 shape.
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

fn toolchain(dir: &Path, comfy_version: &str) -> ComfyInstallToolchain {
    // A fake `uv` too: the real binary is slow to spawn
    // under parallel test load, and only its version
    // answer matters to planning. The real uv route is
    // covered by the SAI-232 evidence leg.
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
    ComfyInstallToolchain::new(Some(fake_comfy(dir, comfy_version)), Some(uv_script))
}

/// Small-budget request (the minimal profile's pinned
/// 4.26 GB checkpoint would dwarf fake bytes).
fn small_request(store: &Path) -> ComfyInstallRequest {
    ComfyInstallRequest {
        target_cache_dir: store.to_path_buf(),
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
    download_bytes: Option<u64>,
    fail_probe: bool,
    fail_provision: bool,
}

impl FakeProvisioner {
    fn new(tag: &str) -> Self {
        Self {
            tag: tag.to_string(),
            download_bytes: None,
            fail_probe: false,
            fail_provision: false,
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
        let download = self
            .download_bytes
            .unwrap_or(128 + checkpoint_bytes.len() as u64);
        Ok(ProvisionObservation {
            comfyui_version: "unknown".to_string(),
            comfyui_commit: MINIMAL_COMFYUI_COMMIT.to_string(),
            python_version: "3.12.14".to_string(),
            torch_version: format!("2.14.1+fake-{}", self.tag),
            checkpoints: vec![CheckpointObservation {
                filename: MINIMAL_CHECKPOINT_NAME.to_string(),
                size_bytes: checkpoint_bytes.len() as u64,
                blake3: fake_hex(&checkpoint_bytes),
            }],
            download_bytes_observed: download,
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
        Ok(ProbeObservation {
            server_version: "0.49.3".to_string(),
            devices: vec!["cuda:0 fake".to_string()],
            node_count: 900,
            catalog_revision: fake_hex(&format!("catalog-{}", self.tag)),
            checkpoints: vec![MINIMAL_CHECKPOINT_NAME.to_string()],
            cataloged_nodes: vec![
                "CLIPTextEncode".to_string(),
                "CheckpointLoaderSimple".to_string(),
                "EmptyLatentImage".to_string(),
                "KSampler".to_string(),
                "SaveImage".to_string(),
                "VAEDecode".to_string(),
            ],
            cataloged_models: vec![MINIMAL_CHECKPOINT_NAME.to_string()],
            duration_ms: 13,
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

#[test]
fn plan_is_ready_stable_and_writes_nothing() {
    let store = Store::new("plan");
    let target = store.path().join("cache");
    let toolchain = toolchain(store.path(), PINNED_COMFY_CLI_VERSION);
    let request = small_request(&target);
    let first = plan_comfy_install(&request, &toolchain).unwrap();
    let second = plan_comfy_install(&request, &toolchain).unwrap();
    assert_eq!(first.status, "ready");
    assert_eq!(first.plan_digest, second.plan_digest);
    assert_eq!(first.pinned_comfy_cli, PINNED_COMFY_CLI_VERSION);
    assert!(
        first
            .toolchain
            .iter()
            .any(|obs| obs.tool == "comfy-cli" && obs.version == PINNED_COMFY_CLI_VERSION),
        "{first:?}"
    );
    assert!(!target.exists(), "planning must write nothing");
}

#[test]
fn happy_install_status_and_lifecycle_adapter() {
    let store = Store::new("happy");
    let target = store.path().join("cache");
    let toolchain = toolchain(store.path(), PINNED_COMFY_CLI_VERSION);
    let request = small_request(&target);
    let receipt = install_ok(&request, &toolchain, &FakeProvisioner::new("v1"));
    assert!(receipt.active);
    assert_eq!(receipt.comfyui_version, "0.49.3");
    assert_eq!(receipt.comfy_cli_version, PINNED_COMFY_CLI_VERSION);
    assert_eq!(receipt.node_count, 900);
    assert!(receipt.download_bytes_observed <= receipt.download_budget_bytes);
    assert!(receipt.staged_bytes <= receipt.disk_budget_bytes);
    assert_eq!(receipt.counters.new_world_samples, 0);

    let status = comfy_install_status(&target).unwrap();
    assert!(status.installed);
    assert_eq!(
        status.active_instance_id.as_deref(),
        Some(receipt.instance_id.as_str())
    );
    assert_eq!(status.generations.len(), 1);
    assert!(status.generations[0].active);

    // SAI-226: discover through the adapter, plan and
    // activate the retained generation under the grant.
    let mut lifecycle = ProviderLifecycle::new(ComfyRuntimeAdapter::new(target.clone()));
    let desired = DesiredProfile::comfy_runtime();
    let discovered = lifecycle.discover(&desired);
    assert_eq!(discovered.len(), 1);
    assert!(discovered[0].has_capability("comfy.catalog_verified"));
    let plan = lifecycle.plan(&desired, &receipt.instance_id).unwrap();
    let activation = lifecycle
        .activate(&desired, &receipt.instance_id, &plan.plan_digest, &owner())
        .unwrap();
    assert_eq!(activation.active_instance_id, receipt.instance_id);
}

#[test]
fn apply_refuses_without_grant_and_with_stale_digest() {
    let store = Store::new("refuse");
    let target = store.path().join("cache");
    let toolchain = toolchain(store.path(), PINNED_COMFY_CLI_VERSION);
    let request = small_request(&target);
    let first = install_ok(&request, &toolchain, &FakeProvisioner::new("v1"));
    let plan = plan_comfy_install(&request, &toolchain).unwrap();

    let no_grant = install_comfy_runtime(
        &request,
        &toolchain,
        &plan,
        &plan.plan_digest,
        &MaintenanceGrant::read_only("guest"),
        TODAY,
        &FakeProvisioner::new("v2"),
    )
    .unwrap_err();
    assert_eq!(no_grant.code, "permiso_denegado");

    let mut stale = plan.plan_digest.clone();
    stale.replace_range(0..1, if stale.starts_with('0') { "1" } else { "0" });
    let stale_err = install_comfy_runtime(
        &request,
        &toolchain,
        &plan,
        &stale,
        &owner(),
        TODAY,
        &FakeProvisioner::new("v2"),
    )
    .unwrap_err();
    assert_eq!(stale_err.code, COMFY_INSTALL_STALE_PLAN);

    let status = comfy_install_status(&target).unwrap();
    assert_eq!(
        status.active_instance_id.as_deref(),
        Some(first.instance_id.as_str()),
        "both refusals leave the active runtime unchanged"
    );
    assert_eq!(status.generations.len(), 1);
}

#[test]
fn budget_and_probe_failures_keep_active_runtime() {
    let store = Store::new("budget");
    let target = store.path().join("cache");
    let toolchain = toolchain(store.path(), PINNED_COMFY_CLI_VERSION);
    let request = small_request(&target);
    let first = install_ok(&request, &toolchain, &FakeProvisioner::new("v1"));
    let plan = plan_comfy_install(&request, &toolchain).unwrap();

    let over = FakeProvisioner {
        download_bytes: Some(request.download_budget_bytes + 1),
        ..FakeProvisioner::new("v2")
    };
    let err = install_comfy_runtime(
        &request,
        &toolchain,
        &plan,
        &plan.plan_digest,
        &owner(),
        TODAY,
        &over,
    )
    .unwrap_err();
    assert_eq!(err.code, COMFY_INSTALL_BUDGET_EXCEEDED);

    let failing_probe = FakeProvisioner {
        fail_probe: true,
        ..FakeProvisioner::new("v3")
    };
    let err = install_comfy_runtime(
        &request,
        &toolchain,
        &plan,
        &plan.plan_digest,
        &owner(),
        TODAY,
        &failing_probe,
    )
    .unwrap_err();
    assert_eq!(err.code, COMFY_INSTALL_PROBE_FAILED);

    let failing_provision = FakeProvisioner {
        fail_provision: true,
        ..FakeProvisioner::new("v4")
    };
    let err = install_comfy_runtime(
        &request,
        &toolchain,
        &plan,
        &plan.plan_digest,
        &owner(),
        TODAY,
        &failing_provision,
    )
    .unwrap_err();
    assert_eq!(err.code, "comfy_install_provision_failed");

    let status = comfy_install_status(&target).unwrap();
    assert_eq!(
        status.active_instance_id.as_deref(),
        Some(first.instance_id.as_str())
    );
    assert_eq!(status.generations.len(), 1, "no failed stage was committed");
    let leftovers: Vec<String> = fs::read_dir(&target)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|name| name.starts_with(".staging-"))
        .collect();
    assert!(
        leftovers.is_empty(),
        "failed stages are removed: {leftovers:?}"
    );
}

#[test]
fn unpinned_comfy_cli_is_refused() {
    let store = Store::new("mismatch");
    let target = store.path().join("cache");
    let toolchain = toolchain(store.path(), "1.32.0");
    let request = minimal_install_request(target.clone());
    let _ = MINIMAL_CHECKPOINT_SIZE_BYTES;
    let plan = plan_comfy_install(&request, &toolchain).unwrap();
    assert_eq!(plan.status, "degraded");
    let err = install_comfy_runtime(
        &request,
        &toolchain,
        &plan,
        &plan.plan_digest,
        &owner(),
        TODAY,
        &FakeProvisioner::new("v1"),
    )
    .unwrap_err();
    assert_eq!(err.code, COMFY_INSTALL_TOOL_MISMATCH);
    assert!(!target.exists(), "a refused install stages nothing");
}

fn crashing(
    request: &ComfyInstallRequest,
    toolchain: &ComfyInstallToolchain,
    provisioner: &FakeProvisioner,
    point: ComfyInstallCrashPoint,
) -> saiakera::jobs::JobError {
    let mut crashing_request = request.clone();
    crashing_request.crash_after = Some(point);
    let plan = plan_comfy_install(&crashing_request, toolchain).unwrap();
    install_comfy_runtime(
        &crashing_request,
        toolchain,
        &plan,
        &plan.plan_digest,
        &owner(),
        TODAY,
        provisioner,
    )
    .unwrap_err()
}

#[test]
fn crash_after_stage_leaves_active_unchanged_and_recovers() {
    let store = Store::new("crash-stage");
    let target = store.path().join("cache");
    let toolchain = toolchain(store.path(), PINNED_COMFY_CLI_VERSION);
    let request = small_request(&target);
    let first = install_ok(&request, &toolchain, &FakeProvisioner::new("v1"));

    let err = crashing(
        &request,
        &toolchain,
        &FakeProvisioner::new("v2"),
        ComfyInstallCrashPoint::AfterStage,
    );
    assert_eq!(err.code, COMFY_INSTALL_INJECTED_CRASH);
    let status = comfy_install_status(&target).unwrap();
    assert_eq!(
        status.active_instance_id.as_deref(),
        Some(first.instance_id.as_str())
    );
    assert_eq!(status.generations.len(), 1);

    // Recovery: the stale stage is cleared and the same
    // install completes.
    let second = install_ok(&request, &toolchain, &FakeProvisioner::new("v2"));
    assert_ne!(second.instance_id, first.instance_id);
    let status = comfy_install_status(&target).unwrap();
    assert_eq!(
        status.active_instance_id.as_deref(),
        Some(second.instance_id.as_str())
    );
    assert_eq!(status.generations.len(), 2);
}

#[test]
fn crash_after_version_commit_keeps_previous_active_then_recovers() {
    let store = Store::new("crash-version");
    let target = store.path().join("cache");
    let toolchain = toolchain(store.path(), PINNED_COMFY_CLI_VERSION);
    let request = small_request(&target);
    let first = install_ok(&request, &toolchain, &FakeProvisioner::new("v1"));

    let err = crashing(
        &request,
        &toolchain,
        &FakeProvisioner::new("v2"),
        ComfyInstallCrashPoint::AfterVersionCommit,
    );
    assert_eq!(err.code, COMFY_INSTALL_INJECTED_CRASH);
    let status = comfy_install_status(&target).unwrap();
    assert_eq!(
        status.active_instance_id.as_deref(),
        Some(first.instance_id.as_str()),
        "the version rename alone never switches the active runtime"
    );
    assert_eq!(
        status.generations.len(),
        2,
        "the staged version is retained"
    );

    let second = install_ok(&request, &toolchain, &FakeProvisioner::new("v2"));
    let status = comfy_install_status(&target).unwrap();
    assert_eq!(
        status.active_instance_id.as_deref(),
        Some(second.instance_id.as_str())
    );
    assert_eq!(
        status.generations.len(),
        2,
        "recovery reuses the committed version"
    );
    assert_eq!(
        second.previous_instance_id.as_deref(),
        Some(first.instance_id.as_str())
    );
}

#[test]
fn crash_after_active_write_is_usable_and_rerun_is_idempotent() {
    let store = Store::new("crash-active");
    let target = store.path().join("cache");
    let toolchain = toolchain(store.path(), PINNED_COMFY_CLI_VERSION);
    let request = small_request(&target);
    let first = install_ok(&request, &toolchain, &FakeProvisioner::new("v1"));

    let err = crashing(
        &request,
        &toolchain,
        &FakeProvisioner::new("v2"),
        ComfyInstallCrashPoint::AfterActiveWrite,
    );
    assert_eq!(err.code, COMFY_INSTALL_INJECTED_CRASH);
    let status = comfy_install_status(&target).unwrap();
    assert!(status.installed);
    let crashed_active = status.active_instance_id.clone().unwrap();
    assert_ne!(crashed_active, first.instance_id);

    // The active runtime is already the new version and
    // verifies; re-running completes the history without
    // minting a second generation for the same content.
    let second = install_ok(&request, &toolchain, &FakeProvisioner::new("v2"));
    assert_eq!(second.instance_id, crashed_active);
    let status = comfy_install_status(&target).unwrap();
    assert_eq!(status.generations.len(), 2);
}

#[test]
fn rollback_is_offline_and_grant_bound() {
    let store = Store::new("rollback");
    let target = store.path().join("cache");
    let toolchain = toolchain(store.path(), PINNED_COMFY_CLI_VERSION);
    let request = small_request(&target);
    let first = install_ok(&request, &toolchain, &FakeProvisioner::new("v1"));
    let second = install_ok(&request, &toolchain, &FakeProvisioner::new("v2"));

    let refused =
        rollback_comfy_install(&target, None, &MaintenanceGrant::read_only("guest"), TODAY)
            .unwrap_err();
    assert_eq!(refused.code, "permiso_denegado");
    assert_eq!(
        comfy_install_status(&target)
            .unwrap()
            .active_instance_id
            .as_deref(),
        Some(second.instance_id.as_str())
    );

    let rolled = rollback_comfy_install(&target, None, &owner(), TODAY).unwrap();
    assert_eq!(
        rolled.from_instance_id.as_deref(),
        Some(second.instance_id.as_str())
    );
    assert_eq!(rolled.to_instance_id, first.instance_id);
    assert_eq!(rolled.requests_made, 0);
    assert_eq!(
        comfy_install_status(&target)
            .unwrap()
            .active_instance_id
            .as_deref(),
        Some(first.instance_id.as_str())
    );

    let forward =
        rollback_comfy_install(&target, Some(&second.instance_id), &owner(), TODAY).unwrap();
    assert_eq!(forward.to_instance_id, second.instance_id);
}

#[test]
fn empty_store_status_is_a_report_not_an_error() {
    let store = Store::new("empty");
    let target = store.path().join("cache");
    let status = comfy_install_status(&target).unwrap();
    assert!(!status.installed);
    assert_eq!(status.active_instance_id, None);
    assert!(status.generations.is_empty());
    let err = rollback_comfy_install(&target, None, &owner(), TODAY).unwrap_err();
    assert_eq!(err.code, "comfy_install_not_installed");
}
