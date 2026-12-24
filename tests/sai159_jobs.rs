//! SAI-159: local render jobs that can be resumed or cancelled
//! without duplicating work.
//!
//! The first check of the task drives a deterministic fake
//! renderer through interruptions after reservation, before
//! completion and during publication, while two clients over one
//! store submit the same approved intention. A real short CPU
//! render (`cpu-render-v1` over `render::rgb`) must resume by its
//! owner, a status-only grant must not cancel, and a changed
//! input under a reused idempotency key must conflict. No network
//! or provider call exists on any path: every backend is local.

use saiakera::budget::Amount;
use saiakera::jobs::{
    CPU_BACKEND, CpuRenderer, ExecPoint, FAKE_BACKEND, FakeRenderer, JobError, JobGrant,
    JobIntention, JobState, RenderBackend, RenderInput,
};
use saiakera::operation::OperationContext;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

const PROJECT: &str = "project-puerto";
const DATE: &str = "2026-12-21";
const EXPIRES: &str = "2026-12-31";

static SEQ: AtomicUsize = AtomicUsize::new(0);

fn tmpdir(name: &str) -> PathBuf {
    let n = SEQ.fetch_add(1, Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!("sai159-{name}-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

fn frames(value: u64) -> Amount {
    Amount {
        amount_value: value,
        unit: "frames".to_string(),
    }
}

fn open(dir: &Path) -> saiakera::jobs::JobStore {
    saiakera::jobs::JobStore::open(dir.join("jobs"), PROJECT, frames(1000))
        .expect("open the job store")
}

fn input() -> RenderInput {
    RenderInput {
        seed: None,
        frame: 72,
        count: 960,
        fps: 24,
        end_cm: 550,
    }
}

fn intention(key: &str, backend: &str, input: RenderInput) -> JobIntention {
    JobIntention {
        project_id: PROJECT.to_string(),
        owner: "alice".to_string(),
        idempotency_key: key.to_string(),
        base_revision: "revision-puerto-v1".to_string(),
        backend: backend.to_string(),
        input_digest: saiakera::jobs::input_digest(&input),
        input,
        quota: frames(120),
        expires_on: EXPIRES.to_string(),
    }
}

fn owner() -> JobGrant {
    JobGrant::owner("alice")
}

/// Local backend double over the published fake renderer: counts
/// every render, can fail on demand, and can cancel the shared
/// operation token to simulate an interruption mid-render.
#[derive(Clone, Default)]
struct CountingBackend {
    calls: Arc<AtomicUsize>,
    fail_with: Option<&'static str>,
    cancel_token: bool,
}

impl CountingBackend {
    fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }
}

impl RenderBackend for CountingBackend {
    fn name(&self) -> &str {
        FAKE_BACKEND
    }
    fn render(&mut self, input: &RenderInput, ctx: &OperationContext) -> Result<Vec<u8>, JobError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        if let Some(code) = self.fail_with {
            return Err(JobError {
                code,
                message: "the fake renderer was programmed to fail".to_string(),
                path: None,
            });
        }
        if self.cancel_token {
            ctx.token().cancel();
        }
        FakeRenderer.render(input, ctx).map_err(|e| JobError {
            code: e.code,
            message: e.message,
            path: None,
        })
    }
}

fn no_hook() -> impl FnMut(ExecPoint) -> Result<(), JobError> {
    |_| Ok(())
}

fn cleanup(dir: &Path) {
    let _ = std::fs::remove_dir_all(dir);
}

/// AC1: submission binds the intention, base revision, backend,
/// input digest and quota to one stable job id; a replay from a
/// second client over the same store returns the same job without
/// a second reservation, a changed input under the same
/// idempotency key conflicts, and the declared cap is enforced.
#[test]
fn submit_binds_intent_to_one_stable_job_without_duplicate_work() {
    let dir = tmpdir("bind");
    let store_a = open(&dir);
    let store_b = open(&dir);

    let first = store_a
        .submit(&intention("key-1", FAKE_BACKEND, input()), &owner(), DATE)
        .expect("first submit");
    assert!(first.created);
    let job_id = first.view.job_id.clone();
    assert!(job_id.starts_with("job-"));
    assert_eq!(first.view.state, JobState::Accepted);
    assert_eq!(first.view.quota, frames(120));

    // Second client, same approved intention: same job, no new
    // reservation, quota charged once against the cap.
    let replay = store_b
        .submit(&intention("key-1", FAKE_BACKEND, input()), &owner(), DATE)
        .expect("replay submit");
    assert!(!replay.created);
    assert_eq!(replay.view.job_id, job_id);
    let ledger = store_a.current_state().expect("ledger");
    assert_eq!(ledger.records.len(), 1, "one intent starts one job");

    // A different idempotency key over the same intention still
    // resolves to the same job (the intent, not the key, is the
    // identity); a changed input under the reused key conflicts.
    let other_key = store_b
        .submit(&intention("key-2", FAKE_BACKEND, input()), &owner(), DATE)
        .expect("same intent, other key");
    assert!(!other_key.created);
    assert_eq!(other_key.view.job_id, job_id);
    let mut changed = input();
    changed.end_cm = 500;
    let conflict = store_a
        .submit(&intention("key-1", FAKE_BACKEND, changed), &owner(), DATE)
        .expect_err("changed input under the reused key conflicts");
    assert_eq!(conflict.code, saiakera::jobs::IDEMPOTENCY_CONFLICT);

    // The cap binds: 8 jobs of 120 fit in 1000, the ninth does not.
    let many = open(&dir);
    // Release nothing: fill with distinct inputs under fresh keys.
    for i in 0..7u32 {
        let mut extra = input();
        extra.frame = 100 + i;
        many.submit(
            &intention(&format!("fill-{i}"), FAKE_BACKEND, extra),
            &owner(),
            DATE,
        )
        .expect("fill submit");
    }
    let mut over = input();
    over.frame = 999;
    let denied = many
        .submit(&intention("fill-over", FAKE_BACKEND, over), &owner(), DATE)
        .expect_err("over the cap");
    assert_eq!(denied.code, saiakera::jobs::INSUFFICIENT_QUOTA);
    cleanup(&dir);
}

/// First check, interruption after reservation: the client dies
/// after submitting and before executing; a fresh client resumes
/// the same job and the backend renders exactly once.
#[test]
fn interrupted_after_reservation_resumes_with_one_render() {
    let dir = tmpdir("after-reservation");
    let job_id = {
        let store = open(&dir);
        store
            .submit(&intention("k1", FAKE_BACKEND, input()), &owner(), DATE)
            .expect("submit")
            .view
            .job_id
    };
    let store = open(&dir);
    assert_eq!(
        store.status(&job_id, &owner()).expect("status").state,
        JobState::Accepted,
        "the reservation survives the client"
    );
    let mut backend = CountingBackend::default();
    let ctx = OperationContext::with_default_budget();
    let outcome = store
        .execute(&job_id, &owner(), &mut backend, &ctx, DATE, &mut no_hook())
        .expect("resume executes");
    assert_eq!(outcome.view.state, JobState::Complete);
    assert!(outcome.rendered);
    assert_eq!(backend.calls(), 1);
    saiakera::jobs::verify_receipt(&outcome.receipt, &outcome.handle)
        .expect("the receipt matches its handle");
    let path = store
        .open_artifact(&outcome.handle, &owner(), DATE)
        .expect("open artifact");
    assert!(path.is_file());
    cleanup(&dir);
}

/// First check + AC2, interruption before completion: the render
/// finished but the client dies before the draft is durable. The
/// job reads `unknown`, a concurrent execute is refused while a
/// claim is live, and the resume reconciles before re-claiming —
/// one job, one publication, a stale writer fenced out.
#[test]
fn uncertain_before_completion_reconciles_and_fences_stale_writer() {
    let dir = tmpdir("before-completion");
    let store = open(&dir);
    let job_id = store
        .submit(&intention("k1", FAKE_BACKEND, input()), &owner(), DATE)
        .expect("submit")
        .view
        .job_id;

    // Client A renders, then is interrupted before completion.
    let mut backend_a = CountingBackend::default();
    let mut interrupt = |point: ExecPoint| -> Result<(), JobError> {
        if point == ExecPoint::BeforeCompletion {
            Err(JobError {
                code: saiakera::jobs::INTERRUPTED,
                message: "simulated crash before completion".to_string(),
                path: None,
            })
        } else {
            Ok(())
        }
    };
    let err = store
        .execute(
            &job_id,
            &owner(),
            &mut backend_a,
            &OperationContext::with_default_budget(),
            DATE,
            &mut interrupt,
        )
        .expect_err("the interruption surfaces");
    assert_eq!(err.code, saiakera::jobs::INTERRUPTED);
    assert_eq!(backend_a.calls(), 1);
    let view = store.status(&job_id, &owner()).expect("status");
    assert_eq!(view.state, JobState::Unknown, "uncertain is explicit");
    assert!(
        store
            .current_state()
            .expect("ledger")
            .records
            .iter()
            .all(|r| r.state != JobState::Complete)
    );

    // Client B takes over: reconcile adopts the on-disk truth
    // (no durable draft), then one re-claim renders and publishes.
    let store_b = open(&dir);
    let reconciled = store_b
        .reconcile(&job_id, &owner(), DATE)
        .expect("reconcile");
    assert_eq!(reconciled.state, JobState::Unknown);
    let mut backend_b = CountingBackend::default();
    let outcome = store_b
        .execute(
            &job_id,
            &owner(),
            &mut backend_b,
            &OperationContext::with_default_budget(),
            DATE,
            &mut no_hook(),
        )
        .expect("resume completes");
    assert_eq!(outcome.view.state, JobState::Complete);
    assert_eq!(backend_b.calls(), 1);

    // A stale writer holding the interrupted generation cannot
    // publish over the completed job: its publish is fenced and
    // the artifact keeps the resumed digest.
    let stale = store.publish_with_generation(&job_id, 1, &outcome.handle.blake3_hex, &[]);
    assert!(stale.is_err(), "generation 1 is stale: {stale:?}");
    assert_eq!(stale.expect_err("stale").code, saiakera::jobs::STALE_WRITER);
    let after = store.status(&job_id, &owner()).expect("status");
    assert_eq!(after.artifact, Some(outcome.handle.clone()));
    cleanup(&dir);
}

/// AC2: while a worker holds the claim, a second execute cannot
/// start a parallel worker; it must reconcile first.
#[test]
fn running_claim_refuses_a_second_worker() {
    let dir = tmpdir("running");
    let store = open(&dir);
    let job_id = store
        .submit(&intention("k1", FAKE_BACKEND, input()), &owner(), DATE)
        .expect("submit")
        .view
        .job_id;

    struct ProbeBackend {
        store_dir: PathBuf,
        job_id: String,
        inner: CountingBackend,
    }
    impl RenderBackend for ProbeBackend {
        fn name(&self) -> &str {
            FAKE_BACKEND
        }
        fn render(
            &mut self,
            input: &RenderInput,
            ctx: &OperationContext,
        ) -> Result<Vec<u8>, JobError> {
            // Mid-render, claim live: a second client must be
            // refused, never a second concurrent worker.
            let other = open(&self.store_dir);
            let mut other_backend = CountingBackend::default();
            let err = other
                .execute(
                    &self.job_id,
                    &owner(),
                    &mut other_backend,
                    &OperationContext::with_default_budget(),
                    DATE,
                    &mut no_hook(),
                )
                .expect_err("second worker refused");
            assert_eq!(err.code, saiakera::jobs::JOB_RUNNING);
            assert_eq!(other_backend.calls(), 0, "no duplicate render started");
            let view = other.status(&self.job_id, &owner()).expect("status");
            assert_eq!(view.state, JobState::Running);
            self.inner.render(input, ctx)
        }
    }
    let mut probe = ProbeBackend {
        store_dir: dir.clone(),
        job_id: job_id.clone(),
        inner: CountingBackend::default(),
    };
    let outcome = store
        .execute(
            &job_id,
            &owner(),
            &mut probe,
            &OperationContext::with_default_budget(),
            DATE,
            &mut no_hook(),
        )
        .expect("the claimed worker completes");
    assert_eq!(outcome.view.state, JobState::Complete);
    cleanup(&dir);
}

/// First check + AC3, interruption during publication: the
/// artifact link happened but the completion mark did not. No
/// partial product is marked valid; the resume adopts the linked
/// bytes by digest without rendering or publishing twice.
#[test]
fn crash_during_publication_marks_nothing_valid_and_resume_adopts() {
    let dir = tmpdir("during-publication");
    let store = open(&dir);
    let job_id = store
        .submit(&intention("k1", FAKE_BACKEND, input()), &owner(), DATE)
        .expect("submit")
        .view
        .job_id;

    let mut backend = CountingBackend::default();
    let mut interrupt = |point: ExecPoint| -> Result<(), JobError> {
        if point == ExecPoint::DuringPublication {
            Err(JobError {
                code: saiakera::jobs::INTERRUPTED,
                message: "simulated crash during publication".to_string(),
                path: None,
            })
        } else {
            Ok(())
        }
    };
    let err = store
        .execute(
            &job_id,
            &owner(),
            &mut backend,
            &OperationContext::with_default_budget(),
            DATE,
            &mut interrupt,
        )
        .expect_err("the interruption surfaces");
    assert_eq!(err.code, saiakera::jobs::INTERRUPTED);
    assert_eq!(backend.calls(), 1);

    let view = store.status(&job_id, &owner()).expect("status");
    assert_ne!(view.state, JobState::Complete, "nothing valid is marked");
    assert_eq!(view.artifact, None, "no handle exists yet");
    let draft = view.draft.clone().expect("the durable draft survives");

    // A fresh client reconciles: the linked artifact verifies
    // against the draft digest and becomes the complete product
    // with no second render.
    let store_b = open(&dir);
    let mut backend_b = CountingBackend::default();
    let outcome = store_b
        .execute(
            &job_id,
            &owner(),
            &mut backend_b,
            &OperationContext::with_default_budget(),
            DATE,
            &mut no_hook(),
        )
        .expect("resume adopts the published bytes");
    assert_eq!(outcome.view.state, JobState::Complete);
    assert!(!outcome.rendered, "adoption does not re-render");
    assert_eq!(backend_b.calls(), 0);
    assert_eq!(outcome.handle.blake3_hex, draft.blake3_hex);
    let path = store_b
        .open_artifact(&outcome.handle, &owner(), DATE)
        .expect("adopted artifact opens");
    let bytes = std::fs::read(&path).expect("read artifact");
    assert_eq!(
        blake3::hash(&bytes).to_hex().to_string(),
        outcome.handle.blake3_hex,
        "the published bytes are complete, never partial"
    );
    cleanup(&dir);
}

/// AC2/AC5: a grant held for status alone cannot cancel, cannot
/// execute and cannot read another owner's job; the owner's
/// repeated cancellation is a safe no-op after the first.
#[test]
fn status_grant_cannot_cancel_and_repeated_cancel_is_safe() {
    let dir = tmpdir("cancel");
    let store = open(&dir);
    let job_id = store
        .submit(&intention("k1", FAKE_BACKEND, input()), &owner(), DATE)
        .expect("submit")
        .view
        .job_id;

    let watcher = JobGrant::status_only("alice");
    assert_eq!(
        store.status(&job_id, &watcher).expect("status").state,
        JobState::Accepted
    );
    let denied = store
        .cancel(&job_id, &watcher, DATE, "changed_mind")
        .expect_err("status alone cannot cancel");
    assert_eq!(denied.code, saiakera::jobs::PERMISSION_DENIED);
    assert_eq!(
        store.status(&job_id, &owner()).expect("status").state,
        JobState::Accepted,
        "the denied cancel changed nothing"
    );

    let stranger = JobGrant::owner("mallory");
    let denied = store
        .status(&job_id, &stranger)
        .expect_err("another owner cannot read the job");
    assert_eq!(denied.code, saiakera::jobs::PERMISSION_DENIED);

    let first = store
        .cancel(&job_id, &owner(), DATE, "changed_mind")
        .expect("owner cancels");
    assert!(first.applied);
    assert_eq!(first.view.state, JobState::Cancelled);
    let again = store
        .cancel(&job_id, &owner(), DATE, "changed_mind")
        .expect("repeated cancellation is safe");
    assert!(!again.applied, "the second cancel releases nothing");
    assert_eq!(again.view.state, JobState::Cancelled);

    let mut backend = CountingBackend::default();
    let err = store
        .execute(
            &job_id,
            &owner(),
            &mut backend,
            &OperationContext::with_default_budget(),
            DATE,
            &mut no_hook(),
        )
        .expect_err("a cancelled job never runs");
    assert_eq!(err.code, saiakera::jobs::INVALID_STATE);
    assert_eq!(backend.calls(), 0);
    cleanup(&dir);
}

/// AC3: artifact handles are bound to their project, digest and
/// bounded expiry; unrelated receipts and foreign-project
/// handles are rejected, and tampering is detected by digest.
#[test]
fn handles_reject_foreign_expired_tampered_and_unrelated_receipts() {
    let dir = tmpdir("handles");
    let store = open(&dir);
    let job_id = store
        .submit(&intention("k1", FAKE_BACKEND, input()), &owner(), DATE)
        .expect("submit")
        .view
        .job_id;
    let mut backend = CountingBackend::default();
    let outcome = store
        .execute(
            &job_id,
            &owner(),
            &mut backend,
            &OperationContext::with_default_budget(),
            DATE,
            &mut no_hook(),
        )
        .expect("complete");
    let handle = outcome.handle.clone();

    // Expiry is bounded by the intention's declared date.
    let expired = store
        .open_artifact(&handle, &owner(), "2027-01-01")
        .expect_err("past expiry");
    assert_eq!(expired.code, saiakera::jobs::HANDLE_EXPIRED);

    // A foreign project opening the same directory is refused at
    // open, and its handles do not transfer.
    let foreign = saiakera::jobs::JobStore::open(dir.join("jobs"), "other-project", frames(1000))
        .expect_err("foreign project");
    assert_eq!(foreign.code, saiakera::jobs::PROJECT_MISMATCH);

    // An unrelated receipt (another job's digest) is rejected
    // against this handle.
    let mut bogus = outcome.receipt.clone();
    bogus.blake3_hex = "0".repeat(64);
    let rejected = saiakera::jobs::verify_receipt(&bogus, &handle).expect_err("unrelated receipt");
    assert_eq!(rejected.code, saiakera::jobs::RECEIPT_MISMATCH);

    // Tampered bytes under the published name fail verification.
    let path = store.open_artifact(&handle, &owner(), DATE).expect("open");
    let mut bytes = std::fs::read(&path).expect("read");
    bytes[0] ^= 0xFF;
    std::fs::write(&path, &bytes).expect("tamper");
    let tampered = store
        .open_artifact(&handle, &owner(), DATE)
        .expect_err("tampered artifact");
    assert_eq!(tampered.code, saiakera::jobs::DIGEST_MISMATCH);
    cleanup(&dir);
}

/// AC5: a real short local render (CPU renderer, one view)
/// interrupted mid-render resumes by its owner to the same bytes
/// a direct render produces; another principal cannot resume it.
#[test]
fn real_cpu_render_resumes_by_owner_to_identical_bytes() {
    let dir = tmpdir("real-render");
    let store = open(&dir);
    let job_input = input();
    let job_id = store
        .submit(&intention("k-real", CPU_BACKEND, job_input), &owner(), DATE)
        .expect("submit")
        .view
        .job_id;

    // First attempt: the shared token cancels mid-render.
    struct CancellingCpu {
        armed: bool,
    }
    impl RenderBackend for CancellingCpu {
        fn name(&self) -> &str {
            CPU_BACKEND
        }
        fn render(
            &mut self,
            input: &RenderInput,
            ctx: &OperationContext,
        ) -> Result<Vec<u8>, JobError> {
            if self.armed {
                self.armed = false;
                ctx.token().cancel();
            }
            CpuRenderer.render(input, ctx).map_err(|e| JobError {
                code: e.code,
                message: e.message,
                path: None,
            })
        }
    }
    let mut flaky = CancellingCpu { armed: true };
    let err = store
        .execute(
            &job_id,
            &owner(),
            &mut flaky,
            &OperationContext::with_default_budget(),
            DATE,
            &mut no_hook(),
        )
        .expect_err("the cancellation interrupts the render");
    assert_eq!(err.code, saiakera::operation::OPERATION_CANCELLED);
    assert_eq!(
        store.status(&job_id, &owner()).expect("status").state,
        JobState::Unknown,
        "an interrupted render is uncertain, never failed or complete"
    );

    // A stranger cannot resume it.
    let mut cpu = CpuRenderer;
    let denied = store
        .execute(
            &job_id,
            &JobGrant::owner("mallory"),
            &mut cpu,
            &OperationContext::with_default_budget(),
            DATE,
            &mut no_hook(),
        )
        .expect_err("only the owner resumes");
    assert_eq!(denied.code, saiakera::jobs::PERMISSION_DENIED);

    // The owner resumes with a fresh client and token; the bytes
    // equal a direct render of the same view.
    let fresh = open(&dir);
    let outcome = fresh
        .execute(
            &job_id,
            &owner(),
            &mut cpu,
            &OperationContext::with_default_budget(),
            DATE,
            &mut no_hook(),
        )
        .expect("owner resumes the real render");
    assert_eq!(outcome.view.state, JobState::Complete);
    let path = fresh
        .open_artifact(&outcome.handle, &owner(), DATE)
        .expect("open");
    let bytes = std::fs::read(&path).expect("read artifact");
    assert_eq!(bytes.len(), saiakera::scene::W * saiakera::scene::H * 3);
    let direct_view = saiakera::scene::View::new(
        job_input.frame as u16,
        job_input.count as u16,
        job_input.fps,
        job_input.end_cm,
    );
    let direct = saiakera::render::rgb(&direct_view);
    assert_eq!(bytes, direct, "the resumed render is the real render");
    cleanup(&dir);
}

/// AC2: a backend failure marks the job `failed` and releases
/// its quota; resubmitting the same intention afterwards starts
/// the next generation of the same base id, never a duplicate.
#[test]
fn backend_failure_releases_quota_and_retry_is_a_new_generation() {
    let dir = tmpdir("failed");
    let store =
        saiakera::jobs::JobStore::open(dir.join("jobs"), PROJECT, frames(200)).expect("open");
    let first = store
        .submit(&intention("k1", FAKE_BACKEND, input()), &owner(), DATE)
        .expect("submit");
    let mut failing = CountingBackend {
        fail_with: Some("backend_unavailable"),
        ..CountingBackend::default()
    };
    let err = store
        .execute(
            &first.view.job_id,
            &owner(),
            &mut failing,
            &OperationContext::with_default_budget(),
            DATE,
            &mut no_hook(),
        )
        .expect_err("the backend failure surfaces");
    assert_eq!(err.code, "backend_unavailable");
    let view = store.status(&first.view.job_id, &owner()).expect("status");
    assert_eq!(view.state, JobState::Failed);
    assert_eq!(view.failure.as_deref(), Some("backend_unavailable"));

    // Quota was released: a fresh 120-frame intention fits the
    // 200 cap (it would not fit beside the failed 120).
    let second_input = RenderInput {
        frame: 200,
        ..input()
    };
    let second = store
        .submit(&intention("k2", FAKE_BACKEND, second_input), &owner(), DATE)
        .expect("released quota admits a new intention");
    store
        .cancel(&second.view.job_id, &owner(), DATE, "done_with_it")
        .expect("free the cap for the retry generation");

    // Same intention, same key: a new generation of the base id.
    let retry = store
        .submit(&intention("k1", FAKE_BACKEND, input()), &owner(), DATE)
        .expect("retry after failure");
    assert!(retry.created);
    assert_eq!(retry.view.base_id, first.view.base_id);
    assert_ne!(retry.view.job_id, first.view.job_id);
    let mut backend = CountingBackend::default();
    let outcome = store
        .execute(
            &retry.view.job_id,
            &owner(),
            &mut backend,
            &OperationContext::with_default_budget(),
            DATE,
            &mut no_hook(),
        )
        .expect("the retry generation completes");
    assert_eq!(outcome.view.state, JobState::Complete);
    cleanup(&dir);
}

/// The CLI control surface (optional in the task, present so the
/// SDK transport drives the same actions): submit with --run,
/// status and cancel over the binary, with grant checks.
#[test]
fn cli_job_submit_status_and_cancel_match_the_library() {
    let dir = tmpdir("cli");
    let store = dir.join("jobs");
    let bin = env!("CARGO_BIN_EXE_saiakera");
    let run = |args: &[&str]| {
        Command::new(bin)
            .args(args)
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .output()
            .expect("run the binary")
    };
    let submitted = run(&[
        "job",
        "submit",
        store.to_str().expect("utf8"),
        "--backend=fake-render-v1",
        "--base-revision=revision-puerto-v1",
        "--idempotency-key=cli-1",
        "--frame=72",
        "--count=960",
        "--fps=24",
        "--end-cm=550",
        "--quota=120:frames",
        "--expires=2026-12-31",
        "--date=2026-12-21",
        "--client=alice",
        "--cap=1000:frames",
        "--run",
    ]);
    assert!(
        submitted.status.success(),
        "submit --run: {}",
        String::from_utf8_lossy(&submitted.stderr)
    );
    let report: serde_json::Value =
        serde_json::from_slice(&submitted.stdout).expect("submit report");
    assert_eq!(report["job"]["state"], "complete");
    let job_id = report["job"]["job_id"]
        .as_str()
        .expect("job id")
        .to_string();

    let status = run(&[
        "job",
        "status",
        store.to_str().expect("utf8"),
        &job_id,
        "--client=alice",
        "--cap=1000:frames",
    ]);
    assert!(status.status.success(), "status");
    let stranger = run(&[
        "job",
        "status",
        store.to_str().expect("utf8"),
        &job_id,
        "--client=mallory",
        "--cap=1000:frames",
    ]);
    assert_eq!(stranger.status.code(), Some(1), "a stranger is denied");
    let cancelled = run(&[
        "job",
        "cancel",
        store.to_str().expect("utf8"),
        &job_id,
        "--reason=too_late",
        "--date=2026-12-21",
        "--client=alice",
        "--cap=1000:frames",
    ]);
    assert!(
        cancelled.status.success(),
        "cancel of a complete job is safe"
    );
    let report: serde_json::Value =
        serde_json::from_slice(&cancelled.stdout).expect("cancel report");
    assert_eq!(report["applied"], false, "nothing was released");
    assert_eq!(report["job"]["state"], "complete");
    cleanup(&dir);
}

/// SAI-221: a real long local computation (the shipped fake
/// renderer driven chunk by chunk under one claimed job, every
/// chunk charging the shared parent budget) is stopped through
/// the authorized `cancel` route from a second client, within
/// the measured checkpoint bound. Unauthorized cancel attempts
/// (status-only grant, stranger owner) are rejected and the
/// computation runs on; the authorized cancel stops it at the
/// next checkpoint, publishes no partial success, charges no
/// refund or renewal against the parent allowance, and leaves
/// an unrelated completed job, its approved artifact and a
/// later short synchronous execution untouched.
#[test]
fn authorized_cancel_stops_long_running_job_within_measured_bound() {
    use saiakera::operation::{
        CancellationToken, OPERATION_CANCELLED, OperationRegistry, ResourceAllowance,
    };
    use std::time::{Duration, Instant};

    /// Long local computation: repeated real renders of the
    /// shipped fake backend, one operation-charged chunk at a
    /// time, so cancellation lands at a genuine checkpoint.
    struct LongFakeBackend {
        chunks: Arc<AtomicUsize>,
        total: usize,
    }
    impl RenderBackend for LongFakeBackend {
        fn name(&self) -> &str {
            FAKE_BACKEND
        }
        fn render(
            &mut self,
            input: &RenderInput,
            ctx: &OperationContext,
        ) -> Result<Vec<u8>, JobError> {
            let mut last = Vec::new();
            for _ in 0..self.total {
                last = FakeRenderer.render(input, ctx)?;
                self.chunks.fetch_add(1, Ordering::SeqCst);
            }
            Ok(last)
        }
    }

    let dir = tmpdir("sai221-stop");
    let store = open(&dir);

    // The unrelated approved artifact: a short synchronous job
    // that completes before the long computation starts.
    let short_id = store
        .submit(&intention("k-short", FAKE_BACKEND, input()), &owner(), DATE)
        .expect("submit short job")
        .view
        .job_id;
    let mut short_backend = CountingBackend::default();
    let short_done = store
        .execute(
            &short_id,
            &owner(),
            &mut short_backend,
            &OperationContext::with_default_budget(),
            DATE,
            &mut no_hook(),
        )
        .expect("short synchronous job completes");
    assert_eq!(short_done.view.state, JobState::Complete);
    let short_digest = short_done.handle.blake3_hex.clone();

    // The long job (a distinct input, hence a distinct job),
    // executed on a worker thread under the shared parent
    // allowance of its operation registry entry.
    let long_id = store
        .submit(
            &intention(
                "k-long",
                FAKE_BACKEND,
                RenderInput {
                    frame: 400,
                    ..input()
                },
            ),
            &owner(),
            DATE,
        )
        .expect("submit long job")
        .view
        .job_id;
    let planned_chunks = 300_000usize;
    let chunks = Arc::new(AtomicUsize::new(0));
    let registry = Arc::new(OperationRegistry::new());
    let allowance = ResourceAllowance {
        samples: 10_000_000,
        ..ResourceAllowance::unlimited()
    };
    let token = CancellationToken::new();
    let live_token = token.clone();
    let worker = {
        let chunks = chunks.clone();
        let registry = registry.clone();
        let worker_store = store.clone();
        let worker_id = long_id.clone();
        std::thread::spawn(move || {
            let mut backend = LongFakeBackend {
                chunks,
                total: planned_chunks,
            };
            let mut hook = |_: ExecPoint| Ok(());
            worker_store.execute_registered(
                &worker_id,
                &owner(),
                &mut backend,
                &registry,
                allowance,
                token,
                DATE,
                &mut hook,
            )
        })
    };

    // Wait until the worker is genuinely mid-computation.
    let deadline = Instant::now() + Duration::from_secs(10);
    while chunks.load(Ordering::SeqCst) < 300 {
        assert!(Instant::now() < deadline, "worker never started rendering");
        std::thread::sleep(Duration::from_millis(2));
    }
    assert_eq!(
        open(&dir).status(&long_id, &owner()).expect("status").state,
        JobState::Running
    );

    // Negative controls: a status-only grant and a stranger
    // cannot cancel, and the computation visibly runs on.
    let canceller = open(&dir);
    let denied = canceller
        .cancel(
            &long_id,
            &JobGrant::status_only("alice"),
            DATE,
            "obsolete_superseded",
        )
        .expect_err("status alone cannot cancel a running job");
    assert_eq!(denied.code, saiakera::jobs::PERMISSION_DENIED);
    let denied = canceller
        .cancel(
            &long_id,
            &JobGrant::owner("mallory"),
            DATE,
            "obsolete_superseded",
        )
        .expect_err("a stranger cannot cancel the owner's job");
    assert_eq!(denied.code, saiakera::jobs::PERMISSION_DENIED);
    let before = chunks.load(Ordering::SeqCst);
    std::thread::sleep(Duration::from_millis(120));
    let after_denied = chunks.load(Ordering::SeqCst);
    assert!(
        after_denied > before,
        "unauthorized cancels changed nothing: worker still rendering ({before} -> {after_denied} chunks)"
    );
    assert_eq!(
        canceller.status(&long_id, &owner()).expect("status").state,
        JobState::Running,
        "the denied attempts left the claim running"
    );

    // Authorized cancel from the second client: measure until
    // the worker's execution actually returns.
    let stop_clock = Instant::now();
    let cancelled = canceller
        .cancel(&long_id, &owner(), DATE, "obsolete_superseded")
        .expect("owner cancels the obsolete computation");
    assert!(cancelled.applied);
    assert_eq!(cancelled.view.state, JobState::Cancelled);
    let outcome = worker.join().expect("worker thread joins");
    let stop_bound = stop_clock.elapsed();
    let stopped_chunks = chunks.load(Ordering::SeqCst);
    eprintln!(
        "SAI-221 measured cancel-to-stop bound: {stop_bound:?} \
         (chunks completed: {stopped_chunks}, planned: {planned_chunks}, poll: {:?})",
        saiakera::jobs::WORKER_CANCEL_POLL_INTERVAL
    );
    let err = outcome.expect_err("the stopped worker publishes no success");
    assert_eq!(err.code, OPERATION_CANCELLED);
    assert!(
        stop_bound < Duration::from_millis(1500),
        "stopped within the measured checkpoint bound, not the full render: {stop_bound:?}"
    );
    assert!(
        live_token.is_cancelled(),
        "the ledger cancellation reached the attempt token"
    );
    assert!(
        stopped_chunks < planned_chunks / 10,
        "stopped early: {stopped_chunks} of {planned_chunks} planned chunks ran"
    );

    // No partial success: cancelled, no handle, no draft.
    let view = canceller.status(&long_id, &owner()).expect("status");
    assert_eq!(view.state, JobState::Cancelled);
    assert_eq!(view.artifact, None, "no partial artifact is published");
    assert_eq!(view.draft, None, "the aborted render left no draft");

    // Parent budget preserved: executed chunks stay charged
    // (within the aborting chunk), the allowance is unchanged,
    // and re-executing the cancelled job charges nothing more.
    let budget = registry
        .budget_for(&long_id, allowance)
        .expect("parent budget survives the cancel");
    let usage = budget.usage();
    assert_eq!(usage.samples.limit, 10_000_000, "allowance not renewed");
    assert!(
        (usage.samples.used as usize) >= stopped_chunks
            && (usage.samples.used as usize) <= stopped_chunks + 1,
        "charged work stands, nothing refunded: used {} after {stopped_chunks} chunks",
        usage.samples.used
    );
    let mut backend = CountingBackend::default();
    let refused = canceller
        .execute(
            &long_id,
            &owner(),
            &mut backend,
            &OperationContext::with_shared_budget(CancellationToken::new(), budget.clone()),
            DATE,
            &mut no_hook(),
        )
        .expect_err("a cancelled job never runs again");
    assert_eq!(refused.code, saiakera::jobs::INVALID_STATE);
    assert_eq!(backend.calls(), 0);
    assert_eq!(
        budget.usage().samples.used,
        usage.samples.used,
        "the refused re-execution charged nothing"
    );

    // The unrelated job and its approved artifact are intact.
    let short_view = canceller.status(&short_id, &owner()).expect("short status");
    assert_eq!(short_view.state, JobState::Complete);
    assert_eq!(
        short_view.artifact.expect("handle survives").blake3_hex,
        short_digest
    );
    let short_path = canceller
        .open_artifact(&short_done.handle, &owner(), DATE)
        .expect("approved artifact still opens");
    let short_bytes = std::fs::read(&short_path).expect("read approved artifact");
    assert_eq!(
        blake3::hash(&short_bytes).to_hex().to_string(),
        short_digest,
        "the approved artifact bytes are unchanged"
    );

    // A short synchronous execution after the stop retains its
    // behaviour: it runs and completes normally.
    let after_id = store
        .submit(
            &intention(
                "k-after",
                FAKE_BACKEND,
                RenderInput {
                    frame: 300,
                    ..input()
                },
            ),
            &owner(),
            DATE,
        )
        .expect("submit after the stop")
        .view
        .job_id;
    let mut after_backend = CountingBackend::default();
    let after_done = store
        .execute(
            &after_id,
            &owner(),
            &mut after_backend,
            &OperationContext::with_default_budget(),
            DATE,
            &mut no_hook(),
        )
        .expect("short job after the stop completes");
    assert_eq!(after_done.view.state, JobState::Complete);
    assert!(after_done.rendered);
    cleanup(&dir);
}
