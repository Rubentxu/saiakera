//! SAI-230: workflow dependency resolution into a native-
//! lock-referenced aggregate runtime lock, end to end.
//!
//! Stub leg (deterministic, offline): fake `comfy`/`uv`
//! shell stubs in the SAI-211 style emit the *observed*
//! upstream shapes — the comfy-cli 1.33.0 JSON envelope,
//! the `deps-in-workflow` dependencies document
//! (`custom_nodes` / `unknown_nodes`) and a native
//! `uv.lock` in the observed `[[package]]` layout. The
//! library and the CLI (`media deps plan|lock`) are driven
//! through the same stubs; the declared active
//! environment is snapshotted byte-for-byte around every
//! leg.
//!
//! Real leg: env-gated (`SAI230_REAL_COMFY_CLI`,
//! `SAI230_REAL_UV`, `SAI230_REAL_WORKSPACE`). Without the
//! env vars it prints `NOT_RUN` and passes; it never
//! fabricates a real run. The session's real run against
//! comfy-cli 1.33.0 + uv 0.13.5 is recorded separately in
//! `evidence/sai230-comfy-deps.json`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

use saiakera::media_comfy::{
    COMFY_GRAPH_REQUIREMENTS_SCHEMA, ComfyCatalogSnapshot, ComfyGraphModelRequirement,
    ComfyGraphNodeRequirement, ComfyGraphRequirements,
};
use saiakera::media_deps::{
    COMFY_DEPS_CONFLICT, COMFY_DEPS_STALE_PLAN, COMFY_DEPS_TOOL_MISSING, COMFY_RUNTIME_LOCK_SCHEMA,
    ComfyDepsRequest, DepsToolchain, NativeLockAdapter, NodePackPin, WorkflowDepSource,
    capture_runtime_lock, plan_comfy_deps, verify_runtime_lock,
};
use saiakera::provider_lifecycle::{DesiredProfile, ProviderLifecycle};
use serde_json::Value;

static SEQ: AtomicU64 = AtomicU64::new(0);

const OBJECT_INFO: &str = include_str!("../sdk/typescript/fixtures/comfy-object-info.json");
const CUSTOM_WORKFLOW: &str = include_str!("fixtures/sai230/custom-visual-workflow.json");
const IMPACT_PACK: &str = "https://github.com/ltdrdata/ComfyUI-Impact-Pack";

/// Native `uv.lock` bytes the stub `uv` writes in staging:
/// the observed uv 0.13.5 layout with one locked package.
const STUB_UV_LOCK: &str = r#"version = 1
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

[package.metadata]
requires-dist = [{ name = "packaging", specifier = "==24.2" }]
"#;

fn tmpdir(name: &str) -> PathBuf {
    let n = SEQ.fetch_add(1, Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!("sai230-{name}-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

fn write_stub(dir: &Path, program: &str, body: &str) -> PathBuf {
    std::fs::create_dir_all(dir).expect("create stub dir");
    let path = dir.join(program);
    std::fs::write(&path, body).expect("write stub");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755))
            .expect("chmod stub");
    }
    path
}

fn comfy_stub_body() -> String {
    r#"#!/bin/sh
# SAI-230 stub of comfy-cli: observed 1.33.0 envelope and
# deps-in-workflow dependencies-document shapes.
for a in "$@"; do
  if [ "$a" = "--version" ]; then
    echo '{"schema":"envelope/1","type":"envelope","ok":true,"command":"version","version":"1.33.0","where":null,"data":{"version":"1.33.0"},"error":null}'
    exit 0
  fi
done
prev=""
out=""
for a in "$@"; do
  if [ "$prev" = "--output" ]; then out="$a"; fi
  prev="$a"
done
case " $* " in
  *" deps-in-workflow "*)
    cat > "$out" <<'DOC'
{
    "custom_nodes": {
        "https://github.com/ltdrdata/ComfyUI-Impact-Pack": {
            "state": "not-installed",
            "hash": "-"
        }
    },
    "unknown_nodes": [
        "TotallyMadeUpNodeXYZ"
    ]
}
DOC
    exit 0
    ;;
  *" model list "*)
    echo "Model Name    Type    Size (human table, not JSON)"
    exit 0
    ;;
esac
echo "stub comfy: unhandled arguments: $*" >&2
exit 9
"#
    .to_string()
}

fn uv_stub_body(lock_text: &str) -> String {
    format!(
        r#"#!/bin/sh
# SAI-230 stub of uv: --version line and `lock` writing a
# fixed native uv.lock in the staging cwd.
for a in "$@"; do
  if [ "$a" = "--version" ]; then
    echo "uv 0.13.5 (x86_64-unknown-linux-gnu)"
    exit 0
  fi
done
case " $* " in
  *" lock "*)
    cat > uv.lock <<'LOCK'
{lock_text}LOCK
    exit 0
    ;;
esac
echo "stub uv: unhandled arguments: $*" >&2
exit 9
"#
    )
}

fn uv_fail_stub_body() -> String {
    r#"#!/bin/sh
for a in "$@"; do
  if [ "$a" = "--version" ]; then
    echo "uv 0.13.5 (x86_64-unknown-linux-gnu)"
    exit 0
  fi
done
case " $* " in
  *" lock "*)
    echo "error: No solution found when resolving dependencies:" >&2
    echo "  Because packaging==24.2 is pinned and stub-conflicts==1.0 is required, we can conclude that the requirements are unsatisfiable." >&2
    exit 1
    ;;
esac
exit 9
"#
    .to_string()
}

fn snapshot() -> ComfyCatalogSnapshot {
    ComfyCatalogSnapshot::from_object_info_text(OBJECT_INFO).expect("pinned catalog snapshot")
}

fn declared_requirements() -> ComfyGraphRequirements {
    ComfyGraphRequirements {
        schema: COMFY_GRAPH_REQUIREMENTS_SCHEMA.to_string(),
        catalog_revision: snapshot().revision().to_string(),
        nodes: vec![
            ComfyGraphNodeRequirement {
                node_id: "1".to_string(),
                class_type: "KSampler".to_string(),
                python_module: Some("comfy.samplers".to_string()),
                status: "observed".to_string(),
            },
            ComfyGraphNodeRequirement {
                node_id: "3".to_string(),
                class_type: "TotallyMadeUpNodeXYZ".to_string(),
                python_module: None,
                status: "unknown".to_string(),
            },
        ],
        node_packages: vec!["comfy.samplers".to_string()],
        models: vec![
            ComfyGraphModelRequirement {
                name: Some("pinned.safetensors".to_string()),
                status: "declared".to_string(),
                detail: String::new(),
            },
            ComfyGraphModelRequirement {
                name: Some("other.safetensors".to_string()),
                status: "declared".to_string(),
                detail: String::new(),
            },
            ComfyGraphModelRequirement {
                name: Some("ghost.safetensors".to_string()),
                status: "declared".to_string(),
                detail: String::new(),
            },
            ComfyGraphModelRequirement {
                name: None,
                status: "unknown".to_string(),
                detail: "model input is dynamic".to_string(),
            },
        ],
        unresolved: vec![
            "node \"3\" class \"TotallyMadeUpNodeXYZ\" has no observed node package or schema"
                .to_string(),
        ],
    }
}

fn write_active_env(dir: &Path) -> BTreeMap<String, Vec<u8>> {
    let env_dir = dir.join("active-env");
    std::fs::create_dir_all(env_dir.join("lib")).expect("active env dirs");
    std::fs::write(env_dir.join("pyvenv.cfg"), b"home = /fake\n").expect("cfg");
    std::fs::write(env_dir.join("lib/site.py"), b"# active env marker\n").expect("marker");
    snapshot_tree(&env_dir)
}

fn snapshot_tree(root: &Path) -> BTreeMap<String, Vec<u8>> {
    fn walk(root: &Path, dir: &Path, out: &mut BTreeMap<String, Vec<u8>>) {
        for entry in std::fs::read_dir(dir).expect("read dir") {
            let entry = entry.expect("entry");
            let path = entry.path();
            let rel = path
                .strip_prefix(root)
                .expect("rel")
                .to_string_lossy()
                .into_owned();
            if path.is_dir() {
                walk(root, &path, out);
            } else {
                out.insert(rel, std::fs::read(&path).expect("read file"));
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(root, root, &mut out);
    out
}

fn base_request(workflow: PathBuf, active_env: &Path) -> ComfyDepsRequest {
    ComfyDepsRequest {
        sources: vec![WorkflowDepSource {
            profile_id: "main".to_string(),
            workflow_path: workflow,
            requirements: Some(declared_requirements()),
            node_pins: vec![NodePackPin {
                pack: IMPACT_PACK.to_string(),
                version: "1.2.3".to_string(),
            }],
            python_requirements: vec!["packaging==24.2".to_string()],
        }],
        python_requirements: Vec::new(),
        active_env_dir: Some(active_env.to_path_buf()),
        model_dir: None,
        platform: String::new(),
        python_version: None,
        torch_version: None,
    }
}

fn stub_toolchain(dir: &Path, uv: PathBuf) -> (DepsToolchain, PathBuf) {
    let comfy = write_stub(dir, "comfy", &comfy_stub_body());
    let workspace = dir.join("ws");
    std::fs::create_dir_all(&workspace).expect("workspace dir");
    (
        DepsToolchain::new(Some(comfy), Some(uv), Some(workspace.clone()), "remote"),
        workspace,
    )
}

fn run_cli(args: &[String]) -> (bool, String, String) {
    let mut command = Command::new(env!("CARGO_BIN_EXE_saiakera"));
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let output = command.output().expect("spawn saiakera");
    (
        output.status.success(),
        String::from_utf8_lossy(&output.stdout).to_string(),
        String::from_utf8_lossy(&output.stderr).to_string(),
    )
}

fn parse_json(text: &str, what: &str) -> Value {
    serde_json::from_str(text.trim()).unwrap_or_else(|_| panic!("{what} is not JSON: {text}"))
}

/// AC1 (stub leg): the plan delegates mapping to comfy-cli,
/// carries its packs/unknowns verbatim, compares against
/// the pinned catalog marking the dynamic node, and
/// leaves the declared active environment byte-identical.
#[test]
fn stub_plan_delegates_compares_and_never_mutates_active_env() {
    let dir = tmpdir("plan");
    let workflow = dir.join("custom-visual.json");
    std::fs::write(&workflow, CUSTOM_WORKFLOW).expect("workflow");
    let env_before = write_active_env(&dir);
    let active_env = dir.join("active-env");
    let uv = write_stub(&dir.join("bin"), "uv", &uv_stub_body(STUB_UV_LOCK));
    let (toolchain, _ws) = stub_toolchain(&dir.join("bin"), uv);
    let request = base_request(workflow, &active_env);
    let snap = snapshot();

    let plan = plan_comfy_deps(&request, &toolchain, Some(&snap)).expect("plan");
    assert_eq!(plan.schema, "saiakera.comfy-deps-plan.v1");
    assert_eq!(plan.status, "ready", "unknowns: {:?}", plan.unknowns);
    assert!(plan.read_only && plan.noninteractive);
    assert!(plan.network, "remote mode must be visible in the plan");
    assert_eq!(plan.counters.comfy_cli_runs, 1);
    assert_eq!(plan.counters.uv_runs, 0, "planning never resolves");
    assert_eq!(plan.counters.new_world_samples, 0);
    let comfy_obs = &plan.tool_observations[0];
    assert_eq!(comfy_obs.tool, "comfy-cli");
    assert_eq!(comfy_obs.status, "observed");
    assert_eq!(comfy_obs.version, "1.33.0");
    assert_eq!(plan.tool_observations[1].version, "0.13.5");

    let source = &plan.sources[0];
    assert_eq!(source.mapping_source, "comfy-cli");
    assert_eq!(source.node_packs.len(), 1);
    assert_eq!(source.node_packs[0].pack, IMPACT_PACK);
    assert_eq!(source.node_packs[0].state, "not-installed");
    assert_eq!(source.node_packs[0].hash, "-");
    assert_eq!(
        source.unknown_nodes,
        vec!["TotallyMadeUpNodeXYZ".to_string()]
    );

    let sampler = source
        .catalog_compare
        .iter()
        .find(|e| e.class_type == "KSampler")
        .expect("KSampler compare");
    assert_eq!(sampler.catalog_status, "observed");
    assert_eq!(sampler.python_module.as_deref(), Some("comfy.samplers"));
    assert!(!sampler.dynamic_unknown);
    let made_up = source
        .catalog_compare
        .iter()
        .find(|e| e.class_type == "TotallyMadeUpNodeXYZ")
        .expect("made-up compare");
    assert_eq!(made_up.catalog_status, "unknown");
    assert_eq!(made_up.upstream_status, "unknown_node");
    assert!(made_up.dynamic_unknown, "detail: {}", made_up.detail);

    // The stub's human-table model list is reported as
    // unsupported output, never parsed into an inventory.
    assert_eq!(plan.model_discovery.status, "unsupported_output");
    assert!(plan.model_discovery.listed_models.is_empty());

    assert!(plan.active_env.compared);
    assert!(plan.active_env.unchanged, "digests must match");
    assert_eq!(plan.active_env.digest_before, plan.active_env.digest_after);
    assert_eq!(snapshot_tree(&active_env), env_before);
    assert!(plan.conflicts.is_empty());
    assert!(plan.proposed_profiles.is_empty());

    // Deterministic: a second identical plan re-derives
    // the same digests (the SAI-226 stale-plan rule).
    let again = plan_comfy_deps(&request, &toolchain, Some(&snap)).expect("second plan");
    assert_eq!(again.plan_digest, plan.plan_digest);
    assert_eq!(again.request_digest, plan.request_digest);

    // Serde round-trip of the published plan is lossless.
    let round_trip: saiakera::media_deps::ComfyDepsPlan =
        serde_json::from_value(serde_json::to_value(&plan).expect("to value")).expect("round trip");
    assert_eq!(round_trip, plan);
}

/// AC2 (stub leg): capture resolves through the stub `uv`,
/// references the native lock bytes by digest, carries
/// wheel identities/hashes verbatim, attaches the declared
/// pin, hashes only present model files, and verifies
/// against the exact bytes (and refuses tampered ones).
#[test]
fn stub_capture_references_native_lock_and_verifies() {
    let dir = tmpdir("lock");
    let workflow = dir.join("custom-visual.json");
    std::fs::write(&workflow, CUSTOM_WORKFLOW).expect("workflow");
    let env_before = write_active_env(&dir);
    let active_env = dir.join("active-env");
    let model_dir = dir.join("models");
    std::fs::create_dir_all(&model_dir).expect("model dir");
    std::fs::write(model_dir.join("pinned.safetensors"), b"fake-model-bytes").expect("model file");
    let uv = write_stub(&dir.join("bin"), "uv", &uv_stub_body(STUB_UV_LOCK));
    let (toolchain, _ws) = stub_toolchain(&dir.join("bin"), uv);
    let mut request = base_request(workflow, &active_env);
    request.model_dir = Some(model_dir.clone());
    let snap = snapshot();

    let plan = plan_comfy_deps(&request, &toolchain, Some(&snap)).expect("plan");
    let lock = capture_runtime_lock(&request, &toolchain, Some(&snap), &plan)
        .expect("capture through stub uv");
    assert_eq!(lock.schema, COMFY_RUNTIME_LOCK_SCHEMA);
    assert_eq!(lock.plan_digest, plan.plan_digest);
    assert_eq!(lock.native_lock.tool, "uv");
    assert_eq!(lock.native_lock.tool_version, "0.13.5");
    assert_eq!(
        lock.native_lock.digest_blake3,
        blake3::hash(STUB_UV_LOCK.as_bytes()).to_hex().to_string()
    );
    assert_eq!(lock.native_lock.requires_python, ">=3.12");
    assert_eq!(lock.native_lock.package_count, 1);
    assert_eq!(lock.wheels.len(), 2, "sdist + wheel rows of packaging");
    let wheel = lock
        .wheels
        .iter()
        .find(|w| w.filename.ends_with(".whl"))
        .expect("wheel row");
    assert_eq!(wheel.name, "packaging");
    assert_eq!(wheel.version, "24.2");
    assert_eq!(wheel.filename, "packaging-24.2-py3-none-any.whl");
    assert_eq!(
        wheel.sha256,
        "sha256:09abb1bccd265c01f4a3aa3f7a7db064b36514d2cba19a2f694fe6150451a759"
    );
    assert_eq!(wheel.size_bytes, Some(65451));
    assert_eq!(wheel.license, "unknown");
    assert_eq!(lock.license_status, "unknown");

    let pack = lock
        .node_packs
        .iter()
        .find(|p| p.pack == IMPACT_PACK)
        .expect("impact pack in lock");
    assert_eq!(pack.status, "observed");
    assert_eq!(pack.state, "not-installed");
    assert_eq!(pack.hash, "-");
    assert_eq!(
        pack.version.as_deref(),
        Some("1.2.3"),
        "declared pin attached"
    );

    let pinned = lock
        .models
        .iter()
        .find(|m| m.name == "pinned.safetensors")
        .expect("pinned model");
    assert_eq!(pinned.status, "observed");
    assert_eq!(
        pinned.digest,
        blake3::hash(b"fake-model-bytes").to_hex().to_string()
    );
    let other = lock
        .models
        .iter()
        .find(|m| m.name == "other.safetensors")
        .expect("other model");
    assert_eq!(other.status, "declared", "named and cataloged, not hashed");
    assert_eq!(other.digest, "unknown");
    let ghost = lock
        .models
        .iter()
        .find(|m| m.name == "ghost.safetensors")
        .expect("ghost model");
    assert_eq!(ghost.status, "unknown", "absent and uncataloged");
    assert_eq!(lock.models.len(), 3, "the dynamic model carries no name");

    assert_eq!(lock.environment.python, ">=3.12");
    assert_eq!(lock.environment.python_status, "observed");
    assert_eq!(lock.environment.torch, "unknown");
    assert_eq!(lock.environment.platform_status, "observed");
    assert_eq!(lock.sources, vec!["main".to_string()]);

    verify_runtime_lock(&lock, STUB_UV_LOCK.as_bytes()).expect("verify exact bytes");
    let tampered = format!("{STUB_UV_LOCK}# tampered\n");
    let error = verify_runtime_lock(&lock, tampered.as_bytes()).expect_err("tamper refused");
    assert_eq!(error.code, saiakera::media_deps::COMFY_DEPS_LOCK_MISMATCH);

    // Round-trip lossless.
    let round_trip: saiakera::media_deps::ComfyRuntimeLock =
        serde_json::from_value(serde_json::to_value(&lock).expect("to value")).expect("round trip");
    assert_eq!(round_trip, lock);

    assert_eq!(snapshot_tree(&active_env), env_before);

    // SAI-226 seam: the lock projects to an observed
    // instance and the native-lock adapter re-observes
    // the captured file under its exact identity.
    let instance = saiakera::provider_lifecycle::observed_instance_of_runtime_lock(&lock);
    assert_eq!(instance.provider_id, "comfy-deps");
    assert_eq!(instance.instance_id, lock.lock_digest);
    assert!(
        instance
            .capabilities
            .contains(&"python.lock_captured".to_string())
    );
    assert!(
        instance
            .capabilities
            .contains(&"comfy.deps_mapping".to_string())
    );

    let captured = dir.join("captured-uv.lock");
    std::fs::write(&captured, STUB_UV_LOCK).expect("captured lock file");
    let mut lifecycle = ProviderLifecycle::new(NativeLockAdapter::new(captured.clone(), "0.13.5"));
    let desired = DesiredProfile::comfy_deps();
    let discovered = lifecycle.discover(&desired);
    assert_eq!(discovered.len(), 1);
    assert_eq!(
        discovered[0].instance_id,
        blake3::hash(STUB_UV_LOCK.as_bytes()).to_hex().to_string()
    );
    lifecycle
        .verify(&desired, &discovered[0].instance_id)
        .expect("adapter verify");
    std::fs::write(&captured, b"tampered").expect("tamper file");
    assert!(
        lifecycle
            .verify(&desired, &discovered[0].instance_id)
            .is_err()
    );
}

/// AC3 (stub leg): incompatible exact pins are an
/// attributed conflict with separate profiles proposed;
/// capture refuses and chooses nothing.
#[test]
fn conflicting_pins_are_attributed_and_refused() {
    let dir = tmpdir("conflict");
    let left = dir.join("left.json");
    let right = dir.join("right.json");
    std::fs::write(&left, CUSTOM_WORKFLOW).expect("left workflow");
    std::fs::write(&right, CUSTOM_WORKFLOW).expect("right workflow");
    let requirements = ComfyGraphRequirements {
        schema: COMFY_GRAPH_REQUIREMENTS_SCHEMA.to_string(),
        catalog_revision: String::new(),
        nodes: Vec::new(),
        node_packages: Vec::new(),
        models: Vec::new(),
        unresolved: Vec::new(),
    };
    let request = ComfyDepsRequest {
        sources: vec![
            WorkflowDepSource {
                profile_id: "left".to_string(),
                workflow_path: left,
                requirements: Some(requirements.clone()),
                node_pins: vec![NodePackPin {
                    pack: IMPACT_PACK.to_string(),
                    version: "1.0.0".to_string(),
                }],
                python_requirements: Vec::new(),
            },
            WorkflowDepSource {
                profile_id: "right".to_string(),
                workflow_path: right,
                requirements: Some(requirements),
                node_pins: vec![NodePackPin {
                    pack: IMPACT_PACK.to_string(),
                    version: "2.0.0".to_string(),
                }],
                python_requirements: Vec::new(),
            },
        ],
        python_requirements: Vec::new(),
        active_env_dir: None,
        model_dir: None,
        platform: String::new(),
        python_version: None,
        torch_version: None,
    };
    // No tools resolved: pins conflict before any resolver.
    let toolchain = DepsToolchain::new(None, None, None, "remote");
    let plan = plan_comfy_deps(&request, &toolchain, None).expect("conflict is plan data");
    assert_eq!(plan.status, "conflict");
    assert_eq!(plan.conflicts.len(), 1);
    let conflict = &plan.conflicts[0];
    assert_eq!(conflict.kind, "node_pack_pin");
    assert_eq!(conflict.package, IMPACT_PACK);
    assert_eq!(
        conflict.attributed_to,
        vec!["left".to_string(), "right".to_string()]
    );
    assert!(conflict.detail.contains("1.0.0"), "{}", conflict.detail);
    assert!(conflict.detail.contains("2.0.0"), "{}", conflict.detail);
    assert!(
        conflict.detail.contains("no version was chosen"),
        "{}",
        conflict.detail
    );
    assert_eq!(
        plan.proposed_profiles,
        vec!["left".to_string(), "right".to_string()]
    );
    assert_eq!(plan.counters.conflicts, 1);
    assert!(!plan.active_env.compared, "no directory declared, no claim");

    let error = capture_runtime_lock(&request, &toolchain, None, &plan)
        .expect_err("conflicted plan must refuse capture");
    assert_eq!(error.code, COMFY_DEPS_CONFLICT);
    assert!(
        error.message.contains("no version was chosen"),
        "{}",
        error.message
    );
    assert!(error.message.contains("left"), "{}", error.message);
}

/// AC2 negative controls: a failing upstream resolver is
/// an attributed conflict (no lock), and a missing `uv`
/// refuses capture instead of inventing a native lock.
#[test]
fn uv_failure_and_missing_uv_refuse_without_inventing() {
    let dir = tmpdir("uvfail");
    let workflow = dir.join("custom-visual.json");
    std::fs::write(&workflow, CUSTOM_WORKFLOW).expect("workflow");
    let request = base_request(workflow.clone(), &dir.join("active-env"));
    let snap = snapshot();

    let uv_fail = write_stub(&dir.join("bin"), "uv-fail", &uv_fail_stub_body());
    let (toolchain, _ws) = stub_toolchain(&dir.join("bin"), uv_fail);
    let plan = plan_comfy_deps(&request, &toolchain, Some(&snap)).expect("plan");
    assert_eq!(plan.status, "ready");
    let error = capture_runtime_lock(&request, &toolchain, Some(&snap), &plan)
        .expect_err("unresolvable requirements refuse");
    assert_eq!(error.code, COMFY_DEPS_CONFLICT);
    assert!(
        error.message.contains("could not resolve"),
        "{}",
        error.message
    );
    assert!(error.message.contains("unsatisfiable"), "{}", error.message);
    assert!(
        error.message.contains("no lock was captured"),
        "{}",
        error.message
    );

    let missing = DepsToolchain::new(None, None, None, "remote");
    let mut request2 = base_request(workflow, &dir.join("active-env"));
    request2.active_env_dir = None;
    let plan2 = plan_comfy_deps(&request2, &missing, Some(&snap)).expect("degraded plan");
    assert_eq!(plan2.status, "degraded");
    assert_eq!(plan2.sources[0].mapping_source, "catalog");
    let error2 = capture_runtime_lock(&request2, &missing, Some(&snap), &plan2)
        .expect_err("missing uv must refuse");
    assert_eq!(error2.code, COMFY_DEPS_TOOL_MISSING);
    assert!(
        error2.message.contains("does not invent"),
        "{}",
        error2.message
    );

    // A stale request refuses even against a ready plan.
    let mut moved = request2.clone();
    moved.python_requirements = vec!["packaging==25.0".to_string()];
    let stale = capture_runtime_lock(&moved, &missing, Some(&snap), &plan2)
        .expect_err("stale request refused");
    assert_eq!(stale.code, COMFY_DEPS_STALE_PLAN);
}

/// CLI parity (stub leg): `media deps plan` publishes the
/// same plan the library computes, `media deps lock`
/// discharges its digest, a wrong digest is
/// `comfy_deps_stale_plan`, incompatible pins surface as
/// a conflict plan (exit 0) whose lock refuses (exit 1),
/// and the active environment stays byte-identical.
#[test]
fn cli_plan_lock_parity_conflict_and_stale() {
    let dir = tmpdir("cli");
    let bin = dir.join("bin");
    let comfy = write_stub(&bin, "comfy", &comfy_stub_body());
    let uv = write_stub(&bin, "uv", &uv_stub_body(STUB_UV_LOCK));
    let workspace = dir.join("ws");
    std::fs::create_dir_all(&workspace).expect("workspace");
    let workflow = dir.join("workflow.json");
    std::fs::write(&workflow, CUSTOM_WORKFLOW).expect("workflow");
    let env_before = write_active_env(&dir);
    let active_env = dir.join("active-env");
    let catalog = dir.join("object-info.json");
    std::fs::write(&catalog, OBJECT_INFO).expect("catalog file");

    let common = |extra: &[String]| -> Vec<String> {
        let mut args = vec![
            format!("--catalog={}", catalog.display()),
            format!("--comfy-cli={}", comfy.display()),
            format!("--uv={}", uv.display()),
            format!("--workspace={}", workspace.display()),
            format!("--active-env={}", active_env.display()),
            "--requirements=packaging==24.2".to_string(),
        ];
        args.extend(extra.iter().cloned());
        args
    };

    let mut plan_args = vec![
        "media".to_string(),
        "deps".to_string(),
        "plan".to_string(),
        workflow.to_string_lossy().into_owned(),
    ];
    plan_args.extend(common(&[]));
    let (ok, stdout, stderr) = run_cli(&plan_args);
    assert!(ok, "deps plan succeeds as data: {stderr}");
    let plan_json = parse_json(&stdout, "CLI plan");
    assert_eq!(plan_json["schema"], "saiakera.comfy-deps-plan.v1");
    assert_eq!(plan_json["status"], "ready");
    assert_eq!(plan_json["sources"][0]["mapping_source"], "comfy-cli");
    assert_eq!(
        plan_json["sources"][0]["node_packs"][0]["pack"],
        IMPACT_PACK
    );
    assert_eq!(plan_json["active_env"]["unchanged"], true);
    let plan_digest = plan_json["plan_digest"]
        .as_str()
        .expect("digest")
        .to_string();

    let mut lock_args = vec![
        "media".to_string(),
        "deps".to_string(),
        "lock".to_string(),
        workflow.to_string_lossy().into_owned(),
        format!("--plan-digest={plan_digest}"),
    ];
    lock_args.extend(common(&[]));
    let (ok, stdout, stderr) = run_cli(&lock_args);
    assert!(ok, "deps lock captured: {stderr}");
    let lock_json = parse_json(&stdout, "CLI lock");
    assert_eq!(lock_json["schema"], COMFY_RUNTIME_LOCK_SCHEMA);
    assert_eq!(lock_json["wheels"][0]["name"], "packaging");
    assert_eq!(
        lock_json["native_lock"]["digest_blake3"],
        blake3::hash(STUB_UV_LOCK.as_bytes()).to_hex().to_string()
    );
    assert_eq!(snapshot_tree(&active_env), env_before);

    // Wrong digest: stale refusal, no lock on stdout.
    let mut stale_args = vec![
        "media".to_string(),
        "deps".to_string(),
        "lock".to_string(),
        workflow.to_string_lossy().into_owned(),
        "--plan-digest=deadbeef".to_string(),
    ];
    stale_args.extend(common(&[]));
    let (ok, stdout, stderr) = run_cli(&stale_args);
    assert!(!ok, "stale lock must fail");
    assert!(stdout.trim().is_empty(), "no lock published on refusal");
    let error = parse_json(&stderr, "stale error");
    assert_eq!(error["error"]["code"], "comfy_deps_stale_plan");

    // Library parity on the affected fields: same plan
    // status/mapping and same captured wheels.
    let snap = snapshot();
    let doc: Value = serde_json::from_str(CUSTOM_WORKFLOW).expect("workflow doc");
    let requirements = saiakera::media_comfy::import_visual_workflow(&doc, Some(&snap), None)
        .map(|bp| bp.requirements)
        .unwrap_or_else(|_| ComfyGraphRequirements {
            schema: COMFY_GRAPH_REQUIREMENTS_SCHEMA.to_string(),
            catalog_revision: snap.revision().to_string(),
            nodes: Vec::new(),
            node_packages: Vec::new(),
            models: Vec::new(),
            unresolved: vec!["parity fallback".to_string()],
        });
    let lib_request = ComfyDepsRequest {
        sources: vec![WorkflowDepSource {
            profile_id: "workflow".to_string(),
            workflow_path: workflow.clone(),
            requirements: Some(requirements),
            node_pins: Vec::new(),
            python_requirements: Vec::new(),
        }],
        python_requirements: vec!["packaging==24.2".to_string()],
        active_env_dir: Some(active_env.clone()),
        model_dir: None,
        platform: String::new(),
        python_version: None,
        torch_version: None,
    };
    let toolchain = DepsToolchain::new(
        Some(comfy.clone()),
        Some(uv.clone()),
        Some(workspace.clone()),
        "remote",
    );
    let lib_plan = plan_comfy_deps(&lib_request, &toolchain, Some(&snap)).expect("lib plan");
    assert_eq!(
        lib_plan.status,
        plan_json["status"].as_str().unwrap_or_default()
    );
    assert_eq!(
        serde_json::to_value(&lib_plan.sources[0].node_packs).expect("packs value"),
        plan_json["sources"][0]["node_packs"]
    );
    assert_eq!(snapshot_tree(&active_env), env_before);

    // CLI conflict leg: two profiles pinning one pack at
    // two versions plan as data (exit 0); lock refuses
    // (exit 1, comfy_deps_conflict) and publishes nothing.
    let left = dir.join("conflict-left.json");
    let right = dir.join("conflict-right.json");
    std::fs::write(&left, CUSTOM_WORKFLOW).expect("left workflow");
    std::fs::write(&right, CUSTOM_WORKFLOW).expect("right workflow");
    let pins = format!("--pins={IMPACT_PACK}@1.0.0,{IMPACT_PACK}@2.0.0");
    let mut conflict_plan_args = vec![
        "media".to_string(),
        "deps".to_string(),
        "plan".to_string(),
        left.to_string_lossy().into_owned(),
        right.to_string_lossy().into_owned(),
        pins.clone(),
    ];
    conflict_plan_args.extend(common(&[]));
    let (ok, stdout, stderr) = run_cli(&conflict_plan_args);
    assert!(ok, "conflict plan is data: {stderr}");
    let conflict_json = parse_json(&stdout, "CLI conflict plan");
    assert_eq!(conflict_json["status"], "conflict");
    assert_eq!(conflict_json["conflicts"][0]["kind"], "node_pack_pin");
    assert_eq!(conflict_json["conflicts"][0]["package"], IMPACT_PACK);
    assert_eq!(
        conflict_json["proposed_profiles"],
        serde_json::json!(["conflict-left", "conflict-right"])
    );
    let conflict_digest = conflict_json["plan_digest"]
        .as_str()
        .expect("digest")
        .to_string();
    let mut conflict_lock_args = vec![
        "media".to_string(),
        "deps".to_string(),
        "lock".to_string(),
        left.to_string_lossy().into_owned(),
        right.to_string_lossy().into_owned(),
        pins,
        format!("--plan-digest={conflict_digest}"),
    ];
    conflict_lock_args.extend(common(&[]));
    let (ok, stdout, stderr) = run_cli(&conflict_lock_args);
    assert!(!ok, "conflicted lock must refuse");
    assert!(stdout.trim().is_empty(), "no lock published on conflict");
    let error = parse_json(&stderr, "conflict error");
    assert_eq!(error["error"]["code"], "comfy_deps_conflict");
    assert_eq!(snapshot_tree(&active_env), env_before);
}

/// Real leg (env-gated): with a real comfy-cli, a real
/// `uv` and a real workspace, the custom-node fixture
/// maps through upstream Manager data and the captured
/// native lock digest equals an independently re-run
/// `uv lock` over the same declared requirements.
/// Without the env vars this is an honest NOT_RUN.
#[test]
fn real_leg_matches_independent_uv_lock() {
    let (Some(comfy), Some(uv), Some(workspace)) = (
        std::env::var_os("SAI230_REAL_COMFY_CLI"),
        std::env::var_os("SAI230_REAL_UV"),
        std::env::var_os("SAI230_REAL_WORKSPACE"),
    ) else {
        eprintln!(
            "NOT_RUN sai230_real_leg: SAI230_REAL_COMFY_CLI/SAI230_REAL_UV/SAI230_REAL_WORKSPACE unset (stub leg covers the contract)"
        );
        return;
    };
    let dir = tmpdir("real");
    let workflow = dir.join("custom-visual.json");
    std::fs::write(&workflow, CUSTOM_WORKFLOW).expect("workflow");
    let env_before = write_active_env(&dir);
    let active_env = dir.join("active-env");
    let snap = snapshot();
    let mut toolchain = DepsToolchain::new(
        Some(PathBuf::from(comfy)),
        Some(PathBuf::from(&uv)),
        Some(PathBuf::from(&workspace)),
        "remote",
    );
    // Remote Manager fetches can take minutes on a cold
    // network path; the real leg allows them room.
    toolchain.timeout = std::time::Duration::from_secs(600);
    let request = ComfyDepsRequest {
        sources: vec![WorkflowDepSource {
            profile_id: "real".to_string(),
            workflow_path: workflow,
            requirements: Some(declared_requirements()),
            node_pins: Vec::new(),
            python_requirements: vec!["packaging==24.2".to_string()],
        }],
        python_requirements: Vec::new(),
        active_env_dir: Some(active_env.clone()),
        model_dir: None,
        platform: String::new(),
        python_version: Some("3.12".to_string()),
        torch_version: None,
    };
    let plan = plan_comfy_deps(&request, &toolchain, Some(&snap)).expect("real plan");
    assert_eq!(plan.sources[0].mapping_source, "comfy-cli", "{plan:?}");
    assert!(
        plan.sources[0]
            .node_packs
            .iter()
            .any(|pack| pack.pack == IMPACT_PACK),
        "upstream mapped the Impact pack: {:?}",
        plan.sources[0].node_packs
    );
    assert!(plan.active_env.unchanged);
    let lock =
        capture_runtime_lock(&request, &toolchain, Some(&snap), &plan).expect("real capture");
    assert!(
        lock.wheels.iter().any(|w| w.name == "packaging"
            && w.sha256.starts_with("sha256:")
            && w.sha256.len() == 7 + 64),
        "packaging wheel captured verbatim: {:?}",
        lock.wheels
    );

    // Independent oracle: re-run uv lock by hand over the
    // same staging project shape and compare digests.
    let oracle = dir.join("oracle");
    std::fs::create_dir_all(&oracle).expect("oracle dir");
    std::fs::write(
        oracle.join("pyproject.toml"),
        "[project]\nname = \"saiakera-comfy-runtime\"\nversion = \"0.0.0\"\nrequires-python = \">=3.12,<3.13\"\ndependencies = [\n    \"packaging==24.2\",\n]\n",
    )
    .expect("oracle pyproject");
    let output = Command::new(&uv)
        .args(["lock", "--no-progress"])
        .current_dir(&oracle)
        .stdin(Stdio::null())
        .output()
        .expect("oracle uv lock");
    assert!(output.status.success(), "oracle uv lock failed");
    let oracle_bytes = std::fs::read(oracle.join("uv.lock")).expect("oracle lock");
    assert_eq!(
        lock.native_lock.digest_blake3,
        blake3::hash(&oracle_bytes).to_hex().to_string(),
        "captured native lock must equal the independent uv lock byte-for-byte"
    );
    verify_runtime_lock(&lock, &oracle_bytes).expect("verify against oracle bytes");
    assert_eq!(snapshot_tree(&active_env), env_before);
}
