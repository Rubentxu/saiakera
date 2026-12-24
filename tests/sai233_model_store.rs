//! SAI-233: shared verified model store — digest+role
//! reuse across two profiles via extra_model_paths.yaml,
//! bounded resumable downloads verified before atomic
//! publication, external models preserved read-only,
//! and a fail-closed GC dry-run/apply. Download
//! fixtures are local files and a loopback HTTP server
//! with Range support; no real network is used.

use std::fs;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use saiakera::budget::Amount;
use saiakera::jobs::{
    JobGrant, JobInput, JobIntention, JobStore, MaintenanceGrant, RenderInput, job_input_digest,
};
use saiakera::media_models::{
    ExternalModelRequest, MODEL_BUDGET_EXCEEDED, MODEL_DIGEST_MISMATCH, MODEL_DOWNLOAD_INTERRUPTED,
    MODEL_EXTERNAL_CHANGED, MODEL_LICENSE_NOT_ACCEPTED, MODEL_ROLE_MISMATCH, MODEL_STALE_PLAN,
    ModelDescriptor, ModelDownloadReceipt, ModelDownloadRequest, ModelGcRequest, ModelSource,
    SD15_MODEL_LICENSE, apply_model_gc, bind_model_to_profile, download_model, model_store_status,
    plan_model_download, plan_model_gc, register_external_model, render_extra_model_paths,
    unbind_model_from_profile, write_extra_model_paths,
};

const TODAY: &str = "2026-12-23";
const FILENAME: &str = "v1-5-pruned-emaonly.safetensors";

struct Store(PathBuf);

impl Store {
    fn new(tag: &str) -> Self {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir =
            std::env::temp_dir().join(format!("saiakera-sai233-{tag}-{}-{n}", std::process::id()));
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

fn digest_of(bytes: &[u8]) -> String {
    blake3::hash(bytes).to_hex().to_string()
}

fn owner() -> MaintenanceGrant {
    MaintenanceGrant::owner("local-owner")
}

fn descriptor(
    bytes: &[u8],
    source_location: String,
    source_kind: &str,
    license_accepted: bool,
) -> ModelDescriptor {
    ModelDescriptor {
        filename: FILENAME.to_string(),
        role: "checkpoints".to_string(),
        expected_blake3: digest_of(bytes),
        expected_size_bytes: Some(bytes.len() as u64),
        license: SD15_MODEL_LICENSE.to_string(),
        license_accepted,
        source: ModelSource {
            kind: source_kind.to_string(),
            location: source_location,
        },
    }
}

fn run_download(
    cache: &Path,
    model: ModelDescriptor,
    budget: u64,
    interrupt_after: Option<u64>,
) -> Result<ModelDownloadReceipt, saiakera::jobs::JobError> {
    let request = ModelDownloadRequest {
        cache_dir: cache.to_path_buf(),
        model,
        download_budget_bytes: budget,
        interrupt_after_bytes: interrupt_after,
    };
    let plan = plan_model_download(&request).unwrap();
    download_model(&request, &plan.plan_digest, &owner(), TODAY)
}

fn download_ok(cache: &Path, model: ModelDescriptor, budget: u64) -> ModelDownloadReceipt {
    run_download(cache, model, budget, None).unwrap()
}

fn blob_path(cache: &Path, role: &str, blake3: &str, filename: &str) -> PathBuf {
    cache
        .join("models")
        .join("shared")
        .join(role)
        .join(blake3)
        .join(filename)
}

fn partial_path(cache: &Path, blake3: &str) -> PathBuf {
    cache
        .join("models")
        .join("downloads")
        .join(format!("{blake3}.part"))
}

/// Loopback HTTP fixture with Range support; records
/// every request head for assertions. Stops on drop.
struct FixtureServer {
    port: u16,
    requests: Arc<Mutex<Vec<String>>>,
    stop: Arc<AtomicBool>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl FixtureServer {
    fn new(data: Vec<u8>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        listener.set_nonblocking(true).unwrap();
        let requests: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let thread_requests = Arc::clone(&requests);
        let thread_stop = Arc::clone(&stop);
        let handle = std::thread::spawn(move || {
            while !thread_stop.load(Ordering::SeqCst) {
                match listener.accept() {
                    Ok((stream, _)) => serve_one(stream, &data, &thread_requests),
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
        });
        Self {
            port,
            requests,
            stop,
            handle: Some(handle),
        }
    }

    fn url(&self) -> String {
        format!("http://127.0.0.1:{}/model.safetensors", self.port)
    }

    fn requests(&self) -> Vec<String> {
        self.requests.lock().unwrap().clone()
    }
}

impl Drop for FixtureServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect(("127.0.0.1", self.port));
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

fn serve_one(mut stream: TcpStream, data: &[u8], log: &Arc<Mutex<Vec<String>>>) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
    let mut raw: Vec<u8> = Vec::new();
    let mut buf = [0u8; 4096];
    loop {
        match stream.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                raw.extend_from_slice(&buf[..n]);
                if raw.windows(4).any(|w| w == b"\r\n\r\n") || raw.len() > 64 * 1024 {
                    break;
                }
            }
            Err(_) => break,
        }
    }
    let text = String::from_utf8_lossy(&raw).into_owned();
    log.lock().unwrap().push(text.clone());
    let lowered = text.to_ascii_lowercase();
    let range_start: Option<usize> = lowered.find("range: bytes=").and_then(|pos| {
        let rest = &lowered[pos + "range: bytes=".len()..];
        let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
        digits.parse().ok()
    });
    let response: Vec<u8> = match range_start {
        Some(start) if start < data.len() => {
            let mut head = format!(
                "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {start}-{}/{}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                data.len() - 1,
                data.len(),
                data.len() - start
            )
            .into_bytes();
            head.extend_from_slice(&data[start..]);
            head
        }
        Some(_) => {
            b"HTTP/1.1 416 Range Not Satisfiable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                .to_vec()
        }
        None => {
            let mut head = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                data.len()
            )
            .into_bytes();
            head.extend_from_slice(data);
            head
        }
    };
    let _ = stream.write_all(&response);
    let _ = stream.flush();
}

#[test]
fn download_publishes_verified_blob_index_and_history() {
    let store = Store::new("publish");
    let cache = store.cache();
    let bytes = model_bytes(100_000, 7);
    let source = store.path().join("fixture.safetensors");
    fs::write(&source, &bytes).unwrap();
    let model = descriptor(&bytes, source.display().to_string(), "local-file", true);

    // Plan is read-only and reports required space.
    let request = ModelDownloadRequest {
        cache_dir: cache.clone(),
        model: model.clone(),
        download_budget_bytes: 200_000,
        interrupt_after_bytes: None,
    };
    let plan = plan_model_download(&request).unwrap();
    assert_eq!(plan.status, "ready");
    assert_eq!(plan.required_space_bytes, bytes.len() as u64);
    assert_eq!(plan.present_bytes, 0);
    assert_eq!(plan.additional_bytes_needed, bytes.len() as u64);
    assert_eq!(plan.license, SD15_MODEL_LICENSE);
    assert!(plan.license_accepted);
    assert_eq!(plan.counters.staging_writes, 0);
    assert!(!cache.exists(), "planning must write nothing");

    let receipt = download_ok(&cache, model.clone(), 200_000);
    assert!(!receipt.reused && !receipt.recovered);
    assert_eq!(receipt.downloaded_bytes, bytes.len() as u64);
    assert_eq!(receipt.resumed_from_bytes, 0);
    assert_eq!(receipt.counters.requests_made, 0);
    assert_eq!(receipt.counters.new_world_samples, 0);
    assert_eq!(receipt.license, SD15_MODEL_LICENSE);

    let blob = blob_path(&cache, "checkpoints", &receipt.blake3, FILENAME);
    assert_eq!(fs::read(&blob).unwrap(), bytes);
    assert!(!partial_path(&cache, &receipt.blake3).exists());
    let index_text = fs::read_to_string(cache.join("models").join("index.json")).unwrap();
    assert!(index_text.contains(&receipt.blake3), "{index_text}");
    assert!(index_text.contains(SD15_MODEL_LICENSE), "{index_text}");
    let history_text = fs::read_to_string(cache.join("models").join("history.json")).unwrap();
    assert!(history_text.contains("\"download\""), "{history_text}");

    // Second run reuses the verified blob without fetching.
    let again = download_ok(&cache, model, 200_000);
    assert!(again.reused);
    assert_eq!(again.downloaded_bytes, 0);
    assert_eq!(again.counters.requests_made, 0);
}

#[test]
fn interrupted_local_download_resumes_from_partial() {
    let store = Store::new("resume-local");
    let cache = store.cache();
    let bytes = model_bytes(100_000, 11);
    let source = store.path().join("fixture.safetensors");
    fs::write(&source, &bytes).unwrap();
    let model = descriptor(&bytes, source.display().to_string(), "local-file", true);
    let digest = model.expected_blake3.clone();

    let err = run_download(&cache, model.clone(), 200_000, Some(30_000)).unwrap_err();
    assert_eq!(err.code, MODEL_DOWNLOAD_INTERRUPTED, "{err:?}");
    assert_eq!(
        fs::metadata(partial_path(&cache, &digest)).unwrap().len(),
        30_000,
        "the bounded partial retains exactly the interrupted prefix"
    );
    assert!(!blob_path(&cache, "checkpoints", &digest, FILENAME).exists());
    assert!(model_store_status(&cache).unwrap().models.is_empty());

    // Plan reports the resumable position without fetching.
    let request = ModelDownloadRequest {
        cache_dir: cache.clone(),
        model: model.clone(),
        download_budget_bytes: 200_000,
        interrupt_after_bytes: None,
    };
    let plan = plan_model_download(&request).unwrap();
    assert_eq!(plan.present_bytes, 30_000);
    assert_eq!(plan.additional_bytes_needed, bytes.len() as u64 - 30_000);

    let receipt = download_ok(&cache, model, 200_000);
    assert_eq!(receipt.resumed_from_bytes, 30_000);
    assert_eq!(receipt.downloaded_bytes, bytes.len() as u64 - 30_000);
    assert_eq!(
        fs::read(blob_path(&cache, "checkpoints", &digest, FILENAME)).unwrap(),
        bytes
    );
    assert!(!partial_path(&cache, &digest).exists());
}

#[test]
fn http_loopback_resume_uses_range_header() {
    let store = Store::new("resume-http");
    let cache = store.cache();
    let bytes = model_bytes(90_000, 13);
    let server = FixtureServer::new(bytes.clone());
    let model = descriptor(&bytes, server.url(), "loopback-http", true);
    let digest = model.expected_blake3.clone();

    let err = run_download(&cache, model.clone(), 200_000, Some(40_000)).unwrap_err();
    assert_eq!(err.code, MODEL_DOWNLOAD_INTERRUPTED, "{err:?}");
    assert_eq!(server.requests().len(), 1);
    assert!(
        !server.requests()[0].to_ascii_lowercase().contains("range:"),
        "the first run starts at zero: {}",
        server.requests()[0]
    );

    let receipt = download_ok(&cache, model, 200_000);
    assert_eq!(receipt.resumed_from_bytes, 40_000);
    assert_eq!(receipt.downloaded_bytes, bytes.len() as u64 - 40_000);
    assert_eq!(receipt.counters.requests_made, 1);
    let requests = server.requests();
    assert_eq!(requests.len(), 2);
    assert!(
        requests[1]
            .to_ascii_lowercase()
            .contains("range: bytes=40000-"),
        "resume must ask for the missing suffix: {}",
        requests[1]
    );
    assert_eq!(
        fs::read(blob_path(&cache, "checkpoints", &digest, FILENAME)).unwrap(),
        bytes
    );
}

#[test]
fn wrong_digest_and_tampered_blob_are_rejected() {
    let store = Store::new("digest");
    let cache = store.cache();
    let bytes = model_bytes(60_000, 17);
    let source = store.path().join("fixture.safetensors");
    fs::write(&source, &bytes).unwrap();

    // Pinned digest of different bytes: refuse, discard, publish nothing.
    let mut wrong = descriptor(&bytes, source.display().to_string(), "local-file", true);
    wrong.expected_blake3 = digest_of(&model_bytes(60_000, 99));
    let wrong_digest = wrong.expected_blake3.clone();
    let err = run_download(&cache, wrong, 200_000, None).unwrap_err();
    assert_eq!(err.code, MODEL_DIGEST_MISMATCH, "{err:?}");
    assert!(!partial_path(&cache, &wrong_digest).exists());
    assert!(model_store_status(&cache).unwrap().models.is_empty());

    // Good publish, then tamper: reuse and mapping both refuse.
    let model = descriptor(&bytes, source.display().to_string(), "local-file", true);
    let digest = model.expected_blake3.clone();
    download_ok(&cache, model.clone(), 200_000);
    bind_model_to_profile(&cache, "portrait", &digest, None, &owner()).unwrap();
    let blob = blob_path(&cache, "checkpoints", &digest, FILENAME);
    let mut tampered = fs::read(&blob).unwrap();
    tampered[0] ^= 0xFF;
    fs::write(&blob, &tampered).unwrap();

    let err = run_download(&cache, model.clone(), 200_000, None).unwrap_err();
    assert_eq!(err.code, MODEL_DIGEST_MISMATCH, "{err:?}");
    let err = render_extra_model_paths(&cache, "portrait").unwrap_err();
    assert_eq!(err.code, MODEL_DIGEST_MISMATCH, "{err:?}");
    // The tampered bytes were not overwritten by either refusal.
    assert_eq!(fs::read(&blob).unwrap(), tampered);
}

#[test]
fn license_not_accepted_refuses_before_any_request() {
    let store = Store::new("license");
    let cache = store.cache();
    let bytes = model_bytes(20_000, 19);
    let server = FixtureServer::new(bytes.clone());
    let model = descriptor(&bytes, server.url(), "loopback-http", false);

    let request = ModelDownloadRequest {
        cache_dir: cache.clone(),
        model: model.clone(),
        download_budget_bytes: 100_000,
        interrupt_after_bytes: None,
    };
    assert_eq!(
        plan_model_download(&request).unwrap().status,
        "license_not_accepted"
    );
    let err = run_download(&cache, model, 100_000, None).unwrap_err();
    assert_eq!(err.code, MODEL_LICENSE_NOT_ACCEPTED, "{err:?}");
    assert!(server.requests().is_empty(), "nothing was fetched");
    assert!(!cache.exists(), "refusal happens before any store write");
}

#[test]
fn budget_and_stale_plan_refusals_publish_nothing() {
    let store = Store::new("budget");
    let cache = store.cache();
    let bytes = model_bytes(50_000, 23);
    let source = store.path().join("fixture.safetensors");
    fs::write(&source, &bytes).unwrap();

    // Unpinned size: plan measures the local source, apply enforces budget.
    let mut unpinned = descriptor(&bytes, source.display().to_string(), "local-file", true);
    unpinned.expected_size_bytes = None;
    let request = ModelDownloadRequest {
        cache_dir: cache.clone(),
        model: unpinned.clone(),
        download_budget_bytes: 49_999,
        interrupt_after_bytes: None,
    };
    let plan = plan_model_download(&request).unwrap();
    assert_eq!(plan.status, "degraded");
    assert_eq!(plan.required_space_bytes, bytes.len() as u64);
    let err = download_model(&request, &plan.plan_digest, &owner(), TODAY).unwrap_err();
    assert_eq!(err.code, MODEL_BUDGET_EXCEEDED, "{err:?}");
    assert!(!partial_path(&cache, &unpinned.expected_blake3).exists());

    // Stale digest: refuse before fetching.
    let pinned_model = descriptor(&bytes, source.display().to_string(), "local-file", true);
    let request = ModelDownloadRequest {
        cache_dir: cache.clone(),
        model: pinned_model,
        download_budget_bytes: 200_000,
        interrupt_after_bytes: None,
    };
    let err = download_model(&request, &"0".repeat(64), &owner(), TODAY).unwrap_err();
    assert_eq!(err.code, MODEL_STALE_PLAN, "{err:?}");
    assert!(model_store_status(&cache).unwrap().models.is_empty());
}

fn shared_tree_stats(cache: &Path) -> (usize, u64) {
    let mut count = 0usize;
    let mut total = 0u64;
    let shared = cache.join("models").join("shared");
    let mut stack = vec![shared];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else {
                count += 1;
                total += entry.metadata().map(|m| m.len()).unwrap_or(0);
            }
        }
    }
    (count, total)
}

#[test]
fn two_profiles_share_one_model_without_duplicating_bytes() {
    let store = Store::new("share");
    let cache = store.cache();
    let bytes = model_bytes(80_000, 29);
    let source = store.path().join("fixture.safetensors");
    fs::write(&source, &bytes).unwrap();
    let model = descriptor(&bytes, source.display().to_string(), "local-file", true);
    let digest = model.expected_blake3.clone();
    download_ok(&cache, model, 200_000);

    let first =
        bind_model_to_profile(&cache, "profile-a", &digest, Some("checkpoints"), &owner()).unwrap();
    assert!(first.bound && first.changed);
    let second = bind_model_to_profile(&cache, "profile-b", &digest, None, &owner()).unwrap();
    assert!(second.bound && second.changed);
    // Idempotent re-bind reports no change.
    let again = bind_model_to_profile(&cache, "profile-a", &digest, None, &owner()).unwrap();
    assert!(again.bound && !again.changed);
    // Incompatible role never binds.
    let err =
        bind_model_to_profile(&cache, "profile-c", &digest, Some("loras"), &owner()).unwrap_err();
    assert_eq!(err.code, MODEL_ROLE_MISMATCH, "{err:?}");

    let ws_a = store.path().join("ws-a");
    let ws_b = store.path().join("ws-b");
    fs::create_dir_all(&ws_a).unwrap();
    fs::create_dir_all(&ws_b).unwrap();
    let map_a = write_extra_model_paths(
        &cache,
        "profile-a",
        &ws_a.join("extra_model_paths.yaml"),
        &owner(),
    )
    .unwrap();
    let map_b = write_extra_model_paths(
        &cache,
        "profile-b",
        &ws_b.join("extra_model_paths.yaml"),
        &owner(),
    )
    .unwrap();
    assert_eq!(map_a.models.len(), 1);
    assert_eq!(map_a.models, map_b.models);
    let yaml_a = fs::read_to_string(ws_a.join("extra_model_paths.yaml")).unwrap();
    let yaml_b = fs::read_to_string(ws_b.join("extra_model_paths.yaml")).unwrap();
    let canonical_shared = fs::canonicalize(cache.join("models").join("shared"))
        .unwrap()
        .display()
        .to_string();
    for yaml in [&yaml_a, &yaml_b] {
        assert!(yaml.contains("saiakera_shared:"), "{yaml}");
        assert!(yaml.contains(&canonical_shared), "{yaml}");
        assert!(yaml.contains("checkpoints: checkpoints"), "{yaml}");
    }

    // One physical copy serves both profiles.
    let (count, total) = shared_tree_stats(&cache);
    assert_eq!(count, 1);
    assert_eq!(total, bytes.len() as u64);

    let status = model_store_status(&cache).unwrap();
    assert_eq!(status.models.len(), 1);
    assert_eq!(
        status.models[0].referenced_by,
        vec!["profile-a".to_string(), "profile-b".to_string()]
    );

    // Unbinding one profile keeps the other protected.
    let unbound = unbind_model_from_profile(&cache, "profile-b", &digest, &owner()).unwrap();
    assert!(!unbound.bound && unbound.changed);
    let status = model_store_status(&cache).unwrap();
    assert_eq!(
        status.models[0].referenced_by,
        vec!["profile-a".to_string()]
    );
}

#[test]
fn external_model_is_readonly_and_shared() {
    let store = Store::new("external");
    let cache = store.cache();
    let user_dir = store.path().join("user-models");
    fs::create_dir_all(&user_dir).unwrap();
    let external = user_dir.join("my-checkpoint.safetensors");
    let bytes = model_bytes(50_000, 31);
    fs::write(&external, &bytes).unwrap();
    let before_meta = fs::metadata(&external).unwrap();
    let before_modified = before_meta.modified().unwrap();
    let digest = digest_of(&bytes);

    let request = |expected: Option<String>| ExternalModelRequest {
        cache_dir: cache.clone(),
        path: external.clone(),
        role: "checkpoints".to_string(),
        license: SD15_MODEL_LICENSE.to_string(),
        license_accepted: true,
        expected_blake3: expected,
    };
    // Wrong pin: refused, nothing registered.
    let err = register_external_model(
        &request(Some(digest_of(&model_bytes(50_000, 3)))),
        &owner(),
        TODAY,
    )
    .unwrap_err();
    assert_eq!(err.code, MODEL_DIGEST_MISMATCH, "{err:?}");
    assert!(model_store_status(&cache).unwrap().models.is_empty());

    let receipt = register_external_model(&request(Some(digest.clone())), &owner(), TODAY).unwrap();
    assert_eq!(receipt.bytes_copied, 0);
    assert!(!receipt.reused);
    assert_eq!(receipt.blake3, digest);
    assert_eq!(fs::read(&external).unwrap(), bytes);
    assert_eq!(
        fs::metadata(&external).unwrap().modified().unwrap(),
        before_modified,
        "registration must not touch the user file"
    );
    let again = register_external_model(&request(Some(digest.clone())), &owner(), TODAY).unwrap();
    assert!(again.reused);

    bind_model_to_profile(&cache, "external-profile", &digest, None, &owner()).unwrap();
    let yaml = render_extra_model_paths(&cache, "external-profile").unwrap();
    let parent = fs::canonicalize(&user_dir).unwrap().display().to_string();
    assert!(
        yaml.contains(&format!("saiakera_external_{}", &digest[..16])),
        "{yaml}"
    );
    assert!(yaml.contains(&parent), "{yaml}");
    assert!(yaml.contains("checkpoints: ."), "{yaml}");

    // Changed external bytes: registration and mapping both refuse.
    let mut changed = bytes.clone();
    changed.push(1);
    fs::write(&external, &changed).unwrap();
    let err = register_external_model(&request(None), &owner(), TODAY).unwrap_err();
    assert_eq!(err.code, MODEL_EXTERNAL_CHANGED, "{err:?}");
    let err = render_extra_model_paths(&cache, "external-profile").unwrap_err();
    assert_eq!(err.code, MODEL_EXTERNAL_CHANGED, "{err:?}");

    // Restoring the bytes makes the mapping valid again; the
    // directory still holds only the user's own file.
    fs::write(&external, &bytes).unwrap();
    assert!(render_extra_model_paths(&cache, "external-profile").is_ok());
    let mut names: Vec<String> = fs::read_dir(&user_dir)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    assert_eq!(names, vec!["my-checkpoint.safetensors".to_string()]);
}

fn frames(value: u64) -> Amount {
    Amount {
        amount_value: value,
        unit: "frames".to_string(),
    }
}

fn submit_comfy_job(store_dir: &Path, key: &str, expires_on: &str, submit_date: &str) {
    let jobs = JobStore::open(store_dir.to_path_buf(), "project-x", frames(1_000)).unwrap();
    // A pre-union flat comfy job, as saved stores hold it: the
    // lease fixture keeps the exact legacy form and digest.
    let input = JobInput::Legacy(RenderInput {
        seed: None,
        frame: 1,
        count: 10,
        fps: 24,
        end_cm: 100,
    });
    let intention = JobIntention {
        project_id: "project-x".to_string(),
        owner: "alice".to_string(),
        idempotency_key: key.to_string(),
        base_revision: "revision-x-v1".to_string(),
        backend: "comfy-image-v1+wf-aaaaaaaaaaaaaaaa-mt-bbbbbbbbbbbbbbbb".to_string(),
        input_digest: job_input_digest(&input),
        input,
        quota: frames(10),
        expires_on: expires_on.to_string(),
    };
    jobs.submit(&intention, &JobGrant::owner("alice"), submit_date)
        .unwrap();
}

fn gc_entry<'a>(
    plan: &'a saiakera::media_models::ModelGcPlan,
    blake3: &str,
) -> &'a saiakera::media_models::ModelGcEntry {
    plan.entries
        .iter()
        .find(|entry| entry.blake3 == blake3)
        .unwrap_or_else(|| panic!("no GC entry for {blake3}: {:?}", plan.entries))
}

#[test]
fn gc_dry_run_respects_bindings_pins_jobs_external_and_unreachable() {
    let store = Store::new("gc");
    let cache = store.cache();

    // Four managed/external models with distinct seeds.
    let mut digests: Vec<String> = Vec::new();
    let mut blobs: Vec<PathBuf> = Vec::new();
    for (seed, bind) in [(41u8, true), (43, false), (47, false)] {
        let bytes = model_bytes(40_000, seed);
        let source = store.path().join(format!("fixture-{seed}.safetensors"));
        fs::write(&source, &bytes).unwrap();
        let model = descriptor(&bytes, source.display().to_string(), "local-file", true);
        let digest = model.expected_blake3.clone();
        download_ok(&cache, model, 200_000);
        if bind {
            bind_model_to_profile(&cache, "gc-profile", &digest, None, &owner()).unwrap();
        }
        digests.push(digest.clone());
        blobs.push(blob_path(&cache, "checkpoints", &digest, FILENAME));
    }
    let (shared_digest, pinned_digest, unused_digest) =
        (digests[0].clone(), digests[1].clone(), digests[2].clone());
    let unused_blob = blobs[2].clone();

    // External model (user-owned).
    let user_dir = store.path().join("user-models");
    fs::create_dir_all(&user_dir).unwrap();
    let external = user_dir.join("mine.safetensors");
    let external_bytes = model_bytes(30_000, 53);
    fs::write(&external, &external_bytes).unwrap();
    let external_modified = fs::metadata(&external).unwrap().modified().unwrap();
    let external_digest = digest_of(&external_bytes);
    register_external_model(
        &ExternalModelRequest {
            cache_dir: cache.clone(),
            path: external.clone(),
            role: "checkpoints".to_string(),
            license: SD15_MODEL_LICENSE.to_string(),
            license_accepted: true,
            expected_blake3: Some(external_digest.clone()),
        },
        &owner(),
        TODAY,
    )
    .unwrap();

    // Project pin file protecting the second model.
    let project = store.path().join("project");
    fs::create_dir_all(&project).unwrap();
    fs::write(
        project.join("saiakera-models.json"),
        serde_json::to_string_pretty(&serde_json::json!({
            "schema": "saiakera.model-pins.v1",
            "digests": [pinned_digest],
        }))
        .unwrap(),
    )
    .unwrap();

    let gc_request = |projects: Vec<PathBuf>, job_stores: Vec<PathBuf>| ModelGcRequest {
        cache_dir: cache.clone(),
        projects,
        job_stores,
        today: TODAY.to_string(),
    };

    // Phase A: bindings, pins and external ownership retain; unused is removable.
    let request = gc_request(vec![project.clone()], vec![]);
    let plan = plan_model_gc(&request).unwrap();
    assert!(plan.read_only);
    assert_eq!(
        gc_entry(&plan, &shared_digest).reasons,
        vec!["profile_binding".to_string()]
    );
    assert_eq!(
        gc_entry(&plan, &pinned_digest).reasons,
        vec!["project_pin".to_string()]
    );
    assert_eq!(
        gc_entry(&plan, &external_digest).reasons,
        vec!["external_ownership".to_string()]
    );
    let unused = gc_entry(&plan, &unused_digest);
    assert_eq!(unused.status, "removable");
    assert_eq!(unused.reasons, vec!["unused".to_string()]);
    assert_eq!(plan.expected_recoverable_bytes, 40_000);
    assert_eq!(plan.external_count, 1);
    assert!(unused_blob.exists(), "dry-run deletes nothing");

    // Stale digest apply refuses and deletes nothing.
    let err = apply_model_gc(&request, &"0".repeat(64), &owner()).unwrap_err();
    assert_eq!(err.code, MODEL_STALE_PLAN, "{err:?}");
    assert!(unused_blob.exists());

    let report = apply_model_gc(&request, &plan.plan_digest, &owner()).unwrap();
    assert_eq!(report.removed.len(), 1);
    assert_eq!(report.removed[0].blake3, unused_digest);
    assert_eq!(report.bytes_reclaimed, 40_000);
    assert_eq!(report.external_preserved, 1);
    assert!(!unused_blob.exists());
    assert!(
        blobs[0].exists() && blobs[1].exists(),
        "referenced blobs survive"
    );
    assert_eq!(fs::read(&external).unwrap(), external_bytes);
    assert_eq!(
        fs::metadata(&external).unwrap().modified().unwrap(),
        external_modified,
        "GC never touches the external file"
    );
    assert_eq!(model_store_status(&cache).unwrap().models.len(), 3);

    // Re-download the unused model for the lease phases.
    let unused_bytes = model_bytes(40_000, 47);
    let unused_model = descriptor(
        &unused_bytes,
        store
            .path()
            .join("fixture-47.safetensors")
            .display()
            .to_string(),
        "local-file",
        true,
    );
    assert_eq!(unused_model.expected_blake3, unused_digest);
    download_ok(&cache, unused_model, 200_000);
    assert!(unused_blob.exists());

    // Phase B: a live ComfyUI job retains everything managed.
    let active_jobs = store.path().join("jobs-active");
    submit_comfy_job(&active_jobs, "live-1", "2026-12-31", TODAY);
    let request = gc_request(vec![project.clone()], vec![active_jobs]);
    let plan = plan_model_gc(&request).unwrap();
    assert_eq!(plan.counters.leases_found, 1);
    let entry = gc_entry(&plan, &unused_digest);
    assert_eq!(entry.status, "retained");
    assert!(
        entry.reasons.contains(&"job_lease_active".to_string()),
        "{entry:?}"
    );
    assert!(unused_blob.exists());

    // Phase C: an expired (stale) lease protects exactly like an active one.
    let stale_jobs = store.path().join("jobs-stale");
    submit_comfy_job(&stale_jobs, "stale-1", "2026-01-01", "2025-12-20");
    let request = gc_request(vec![project.clone()], vec![stale_jobs]);
    let plan = plan_model_gc(&request).unwrap();
    let entry = gc_entry(&plan, &unused_digest);
    assert_eq!(entry.status, "retained");
    assert!(
        entry.reasons.contains(&"job_lease_stale".to_string()),
        "{entry:?}"
    );
    assert!(unused_blob.exists());

    // Phase D: an unreachable project retains the unused model too.
    let missing = store.path().join("no-such-project");
    let request = gc_request(vec![missing], vec![]);
    let plan = plan_model_gc(&request).unwrap();
    assert_eq!(plan.unreachable_projects.len(), 1);
    let entry = gc_entry(&plan, &unused_digest);
    assert_eq!(entry.status, "retained");
    assert!(
        entry.reasons.contains(&"unreachable_reference".to_string()),
        "{entry:?}"
    );
    assert!(unused_blob.exists(), "planning never deletes");
}
