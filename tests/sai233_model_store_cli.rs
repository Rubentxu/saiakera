//! SAI-233 CLI smoke: `media models status|plan|gc`
//! over the binary surface. Kept in its own test
//! binary on purpose: spawning the CLI subprocesses
//! from the library suite's parallel threads lets a
//! fork inherit another thread's transient cache-lock
//! descriptor (open-file-description locks outlive the
//! fork until exec), flaking unrelated lock acquisitions
//! in that process. Here the single test finishes its
//! library download before any spawn.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use saiakera::jobs::MaintenanceGrant;
use saiakera::media_models::{
    ModelDescriptor, ModelDownloadRequest, ModelSource, SD15_MODEL_LICENSE, download_model,
    plan_model_download,
};

const FILENAME: &str = "v1-5-pruned-emaonly.safetensors";

struct Store(PathBuf);

impl Store {
    fn new() -> Self {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir =
            std::env::temp_dir().join(format!("saiakera-sai233-cli-{}-{n}", std::process::id()));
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

fn model_bytes(len: usize, seed: u8) -> Vec<u8> {
    (0..len)
        .map(|i| ((i as u32).wrapping_mul(31).wrapping_add(u32::from(seed)) % 251) as u8)
        .collect()
}

#[test]
fn cli_models_status_plan_and_gc_dry_run_smoke() {
    let store = Store::new();
    let cache = store.cache();
    let bytes = model_bytes(10_000, 59);
    let source = store.path().join("fixture.safetensors");
    fs::write(&source, &bytes).unwrap();
    let digest = blake3::hash(&bytes).to_hex().to_string();
    let model = ModelDescriptor {
        filename: FILENAME.to_string(),
        role: "checkpoints".to_string(),
        expected_blake3: digest.clone(),
        expected_size_bytes: Some(bytes.len() as u64),
        license: SD15_MODEL_LICENSE.to_string(),
        license_accepted: true,
        source: ModelSource {
            kind: "local-file".to_string(),
            location: source.display().to_string(),
        },
    };
    let request = ModelDownloadRequest {
        cache_dir: cache.clone(),
        model,
        download_budget_bytes: 100_000,
        interrupt_after_bytes: None,
    };
    let plan = plan_model_download(&request).unwrap();
    download_model(
        &request,
        &plan.plan_digest,
        &MaintenanceGrant::owner("local-owner"),
        "2026-12-23",
    )
    .unwrap();

    let run = |args: &[String]| {
        let output = std::process::Command::new(env!("CARGO_BIN_EXE_saiakera"))
            .args(args.iter().map(String::as_str))
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{args:?} failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        serde_json::from_slice::<serde_json::Value>(&output.stdout)
            .unwrap_or_else(|e| panic!("{args:?} stdout is not JSON ({e}): {output:?}"))
    };

    let status = run(&[
        "media".to_string(),
        "models".to_string(),
        "status".to_string(),
        format!("--cache={}", cache.display()),
    ]);
    assert_eq!(status["schema"], "saiakera.model-status.v1");
    assert_eq!(status["models"].as_array().unwrap().len(), 1);
    assert_eq!(status["models"][0]["blake3"], digest);
    assert_eq!(status["models"][0]["license"], SD15_MODEL_LICENSE);

    let other_digest = blake3::hash(&model_bytes(10_000, 61)).to_hex().to_string();
    let plan = run(&[
        "media".to_string(),
        "models".to_string(),
        "plan".to_string(),
        format!("--cache={}", cache.display()),
        format!("--file={FILENAME}"),
        "--role=checkpoints".to_string(),
        format!("--blake3={other_digest}"),
        format!("--size={}", bytes.len()),
        format!("--license={SD15_MODEL_LICENSE}"),
        format!("--source-file={}", source.display()),
        "--download-budget=100000".to_string(),
    ]);
    assert_eq!(plan["schema"], "saiakera.model-download-plan.v1");
    // No --license-accepted on the CLI call above.
    assert_eq!(plan["status"], "license_not_accepted");
    assert_eq!(plan["required_space_bytes"], bytes.len() as u64);

    let gc = run(&[
        "media".to_string(),
        "models".to_string(),
        "gc".to_string(),
        "--dry-run".to_string(),
        format!("--cache={}", cache.display()),
    ]);
    assert_eq!(gc["schema"], "saiakera.model-gc-plan.v1");
    assert_eq!(gc["read_only"], true);
    assert_eq!(gc["removable_count"], 1);
    assert!(
        cache
            .join("models")
            .join("shared")
            .join("checkpoints")
            .join(&digest)
            .join(FILENAME)
            .exists(),
        "CLI dry-run deletes nothing"
    );
}
