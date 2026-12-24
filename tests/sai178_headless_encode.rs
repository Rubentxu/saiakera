//! SAI-178: bounded headless encode job binding (portable
//! half).
//!
//! These tests prove the binding logic on the existing job
//! ledger — profile digest in the job identity, conflict
//! before any render, cancel with pending work and retry of
//! the original intention, one producer at a time — plus the
//! encoder chain through the discovered external ffmpeg when
//! one is present. They are CPU-only by construction and
//! certify no GPU output: the device session evidence belongs
//! to the Bevy adapter run (`spike` mode `encode`), whose
//! verdict is reported separately from these.

use saiakera::budget::Amount;
use saiakera::headless_encode::{
    ColorRange, EncodeProfile, FfmpegEncoder, decode_all_frames, discover_encoder, encode_intention,
};
use saiakera::jobs::{
    CinematicInput, IDEMPOTENCY_CONFLICT, JobGrant, JobInput, JobState, RenderBackend,
    verify_receipt,
};
use saiakera::operation::{CancellationToken, OperationContext};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

const PROJECT: &str = "sai178-encode";
const DATE: &str = "2026-12-22";
const EXPIRES: &str = "2027-06-30";

static SEQ: AtomicUsize = AtomicUsize::new(0);

fn tmpdir(name: &str) -> PathBuf {
    let n = SEQ.fetch_add(1, Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!("sai178-{name}-{}-{n}", std::process::id()));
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
    saiakera::jobs::JobStore::open(dir.join("jobs"), PROJECT, frames(10_000))
        .expect("open the job store")
}

fn encode_input() -> JobInput {
    JobInput::Cinematic(CinematicInput {
        frame: 0,
        count: 24,
        fps: 24,
        end_cm: 500,
    })
}

fn intention_for(profile: &EncodeProfile, key: &str) -> saiakera::jobs::JobIntention {
    encode_intention(
        PROJECT,
        "director",
        key,
        "revision-sai178-v1",
        profile,
        encode_input(),
        frames(24),
        EXPIRES,
    )
}

/// Slow portable stand-in for the device backend: renders
/// frame by frame, signalling progress and honouring the
/// shared cancellation token between frames, exactly like
/// the adapter loop. Counts sessions (initializations) so
/// the retry can prove the same single producer resumed.
#[derive(Clone)]
struct SlowBackend {
    backend_name: String,
    frames_done: Arc<AtomicUsize>,
    sessions: Arc<AtomicUsize>,
    session_started: bool,
    frames_per_attempt: usize,
}
impl SlowBackend {
    fn new(backend_name: String) -> Self {
        Self {
            backend_name,
            frames_done: Arc::new(AtomicUsize::new(0)),
            sessions: Arc::new(AtomicUsize::new(0)),
            session_started: false,
            frames_per_attempt: 24,
        }
    }
}
impl RenderBackend for SlowBackend {
    fn name(&self) -> &str {
        &self.backend_name
    }
    fn render(
        &mut self,
        input: &JobInput,
        ctx: &OperationContext,
    ) -> Result<Vec<u8>, saiakera::jobs::JobError> {
        if !self.session_started {
            self.session_started = true;
            self.sessions.fetch_add(1, Ordering::SeqCst);
        }
        assert_eq!(
            input.cinematic_fields().expect("cinematic input").count as usize,
            self.frames_per_attempt
        );
        let mut bytes = Vec::new();
        for frame in 0..self.frames_per_attempt {
            // A pending readback at this point is where the
            // cancellation lands: the token is rechecked
            // before the next frame is admitted, and the
            // attempt returns no bytes at all.
            ctx.check()?;
            std::thread::sleep(std::time::Duration::from_millis(15));
            bytes.extend_from_slice(format!("frame-{frame};").as_bytes());
            self.frames_done.store(frame + 1, Ordering::SeqCst);
        }
        Ok(bytes)
    }
}

#[test]
fn changed_profile_under_same_key_conflicts_before_any_render() {
    let dir = tmpdir("conflict");
    let store = open(&dir);
    let owner = JobGrant::owner("director");
    let profile = EncodeProfile::h264_broadcast_24();
    let first = store
        .submit(&intention_for(&profile, "encode-key"), &owner, DATE)
        .expect("first submit");
    assert!(first.created);

    // Same idempotency key, changed range: the profile digest
    // rides in the backend name, hence in the bound intention.
    let mut changed = profile.clone();
    changed.range = ColorRange::Full;
    let conflict = store
        .submit(&intention_for(&changed, "encode-key"), &owner, DATE)
        .unwrap_err();
    assert_eq!(conflict.code, IDEMPOTENCY_CONFLICT);

    // Same key, changed encoder: also a conflict.
    let mut changed_encoder = profile.clone();
    changed_encoder.encoder = "libopenh264".to_string();
    let conflict = store
        .submit(&intention_for(&changed_encoder, "encode-key"), &owner, DATE)
        .unwrap_err();
    assert_eq!(conflict.code, IDEMPOTENCY_CONFLICT);

    // The ledger still holds exactly the first job, untouched:
    // the conflict happened at submit, before any render.
    let view = store
        .status(&first.view.job_id, &owner)
        .expect("status of first job");
    assert_eq!(view.state, JobState::Accepted);
    assert_eq!(view.backend, profile.backend_name());

    // Replaying the original intention is a replay, not work.
    let replay = store
        .submit(&intention_for(&profile, "encode-key"), &owner, DATE)
        .expect("replay");
    assert!(!replay.created);
    assert_eq!(replay.view.job_id, first.view.job_id);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn cancel_with_pending_work_then_retry_original_intention() {
    let dir = tmpdir("cancel-retry");
    let store = open(&dir);
    let owner = JobGrant::owner("director");
    let profile = EncodeProfile::h264_broadcast_24();
    let intention = intention_for(&profile, "encode-key");
    let submitted = store.submit(&intention, &owner, DATE).expect("submit");
    let job_id = submitted.view.job_id.clone();

    let mut backend = SlowBackend::new(profile.backend_name());
    let frames_done = Arc::clone(&backend.frames_done);
    let sessions = Arc::clone(&backend.sessions);
    let token = CancellationToken::new();
    let worker_token = token.clone();
    let worker_store_dir = dir.join("jobs");
    let worker_job_id = job_id.clone();
    let worker = std::thread::spawn(move || {
        let worker_store =
            saiakera::jobs::JobStore::open(worker_store_dir, PROJECT, frames(10_000)).unwrap();
        let ctx = OperationContext::with_token(worker_token, 1_000_000);
        let mut hook = |_: saiakera::jobs::ExecPoint| Ok(());
        let result = worker_store.execute(
            &worker_job_id,
            &JobGrant::owner("director"),
            &mut backend,
            &ctx,
            DATE,
            &mut hook,
        );
        (result, backend)
    });

    // Wait until frames are being produced (a readback is in
    // flight in the five-frame neighbourhood), then cancel
    // both the job record and the shared token.
    while frames_done.load(Ordering::SeqCst) < 3 {
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    let canceller = open(&dir);
    let cancelled = canceller
        .cancel(&job_id, &owner, DATE, "encode-cancel-check")
        .expect("cancel");
    assert!(cancelled.applied);
    token.cancel();

    let (outcome, mut backend) = worker.join().expect("worker joined");
    let err = outcome.unwrap_err();
    assert_eq!(err.code, saiakera::operation::OPERATION_CANCELLED);

    // No late publication, no partial movie reported complete:
    // the job is cancelled, holds no handle, and its artifact
    // file was never linked.
    let view = store.status(&job_id, &owner).expect("status after cancel");
    assert_eq!(view.state, JobState::Cancelled);
    assert!(view.artifact.is_none());
    let artifact_path = dir
        .join("jobs")
        .join("artifacts")
        .join(format!("{job_id}.bin"));
    assert!(
        !artifact_path.exists(),
        "no artifact bytes may appear after cancellation"
    );
    assert!(backend.frames_done.load(Ordering::SeqCst) < 24);
    let cancelled_frames = backend.frames_done.load(Ordering::SeqCst);

    // Retry the original intention: next generation, same base.
    let retry = store.submit(&intention, &owner, DATE).expect("resubmit");
    assert!(retry.created);
    assert_eq!(retry.view.base_id, submitted.view.base_id);
    assert_ne!(retry.view.job_id, job_id);
    assert!(retry.view.job_id.ends_with("-g2"));

    let ctx = OperationContext::unlimited();
    let mut hook = |_: saiakera::jobs::ExecPoint| Ok(());
    let done = store
        .execute(
            &retry.view.job_id,
            &owner,
            &mut backend,
            &ctx,
            DATE,
            &mut hook,
        )
        .expect("retry execute");
    assert!(done.rendered);
    verify_receipt(&done.receipt, &done.handle).expect("receipt matches handle");
    let opened = store
        .open_artifact(&done.handle, &owner, DATE)
        .expect("open artifact");
    let bytes = std::fs::read(&opened).expect("artifact bytes");
    assert!(bytes.starts_with(b"frame-0;"));
    assert!(bytes.ends_with(b"frame-23;"));
    assert_eq!(
        sessions.load(Ordering::SeqCst),
        1,
        "one producer session served the cancelled attempt and the retry"
    );
    assert!(
        cancelled_frames < 24,
        "the cancelled attempt stopped mid-session"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn encoder_chain_roundtrips_when_ffmpeg_is_discovered() {
    let profile = EncodeProfile::h264_broadcast_24();
    match discover_encoder(&profile.encoder) {
        None => {
            // Explicit absence: the caller surfaces
            // encoder_unavailable; nothing is substituted.
            let err = FfmpegEncoder::start(&profile).unwrap_err();
            assert_eq!(err.code, saiakera::headless_encode::ENCODER_UNAVAILABLE);
        }
        Some(info) => {
            assert_eq!(info.name, "libx264");
            assert!(!info.ffmpeg_version.is_empty());
            let mut small = profile.clone();
            small.width = 64;
            small.height = 48;
            small.frames = 3;
            let mut encoder = FfmpegEncoder::start(&small).expect("encoder starts");
            for frame in 0..3_u8 {
                let mut rgba = vec![0_u8; small.frame_bytes()];
                for (i, px) in rgba.chunks_mut(4).enumerate() {
                    px[0] = frame * 80;
                    px[1] = (i % 251) as u8;
                    px[2] = 200;
                    px[3] = 255;
                }
                encoder.write_frame(&rgba).expect("frame fed");
            }
            assert_eq!(encoder.frames_written(), 3);
            let movie = encoder.finish().expect("movie bytes");
            assert!(!movie.is_empty());
            let decoded = decode_all_frames(&movie, small.width, small.height).expect("decode all");
            assert_eq!(decoded.len(), 3, "every encoded frame decodes, in order");
            for frame in &decoded {
                assert_eq!(frame.len(), small.frame_bytes());
            }
        }
    }
}
