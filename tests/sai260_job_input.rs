//! SAI-260: jobs carry domain-differentiated inputs.
//!
//! Characterization of the union `JobInput::{Cinematic,
//! Media, Legacy}` over the one job manager:
//!
//! - AC1: flat v1 stores (pre-SAI-252 frame-seeded and
//!   SAI-252 seed-field forms) read back as legacy inputs
//!   with byte-identical digests, verify on reopen and
//!   resume to the same artifact bytes.
//! - AC2: the evolved media route writes `MediaInput` under
//!   its own names/units (`seed`/`steps`/`width_px`/
//!   `height_px`) — no `frame`/`count`/`fps`/`end_cm` key
//!   carries generative meaning — while the cinematic route
//!   renders the identical view as the legacy flat form.
//! - AC3: CLI flag sets select exactly one domain; mixing
//!   them refuses before any store contact.
//!
//! The legacy aliasing (steps from `count`, width from
//! `fps`, height from `end_cm`, seed from `frame`) is
//! exercised only through the media legacy adapter.

use saiakera::budget::Amount;
use saiakera::jobs::{
    CPU_BACKEND, CinematicInput, CpuRenderer, ExecutableSeed, FAKE_BACKEND, FakeRenderer, JobGrant,
    JobInput, JobIntention, JobState, JobStore, MediaInput, RenderBackend, RenderInput,
    input_digest, job_id_for, job_input_digest,
};
use saiakera::media_comfy::{ComfyImageMaterial, ImageParams};
use saiakera::operation::OperationContext;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

const DATE: &str = "2026-12-21";
const EXPIRES: &str = "2027-06-30";

static SEQ: AtomicUsize = AtomicUsize::new(0);

fn tmpdir(name: &str) -> PathBuf {
    let n = SEQ.fetch_add(1, Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!("sai260-{name}-{}-{n}", std::process::id()));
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

fn open(dir: &Path, project: &str) -> JobStore {
    JobStore::open(dir.join("jobs"), project, frames(100_000)).expect("open store")
}

fn owner() -> JobGrant {
    JobGrant::owner("alice")
}

fn no_hook() -> impl FnMut(saiakera::jobs::ExecPoint) -> Result<(), saiakera::jobs::JobError> {
    |_| Ok(())
}

fn intention(key: &str, backend: &str, input: JobInput, project: &str) -> JobIntention {
    JobIntention {
        project_id: project.to_string(),
        owner: "alice".to_string(),
        idempotency_key: key.to_string(),
        base_revision: "revision-sai260-v1".to_string(),
        backend: backend.to_string(),
        input_digest: job_input_digest(&input),
        input,
        quota: frames(120),
        expires_on: EXPIRES.to_string(),
    }
}

fn blake3_hex(text: &str) -> String {
    blake3::hash(text.as_bytes()).to_hex().to_string()
}

/// AC1: a store holding a pre-SAI-252 flat input (no seed
/// key; the seed the media backend read from `frame`) and a
/// SAI-252 flat input (seed field beside an untouched frame)
/// verifies on reopen with the exact pre-union digests and
/// resumes: the cpu job renders the identical view bytes.
#[test]
fn legacy_flat_store_verifies_and_resumes_with_identical_digests() {
    let dir = tmpdir("legacy");
    let store = open(&dir, "project-legacy");

    let pre252 = RenderInput {
        frame: 72,
        count: 960,
        fps: 24,
        end_cm: 550,
        seed: None,
    };
    let pre_intention = intention(
        "legacy-pre252",
        CPU_BACKEND,
        JobInput::Legacy(pre252),
        "project-legacy",
    );
    // The digest a pre-union binary bound for this intention.
    assert_eq!(
        pre_intention.input_digest,
        input_digest(&pre252),
        "legacy job digest is the pre-union digest"
    );
    assert_eq!(
        pre_intention.input_digest,
        blake3_hex(r#"{"count":960,"end_cm":550,"fps":24,"frame":72}"#)
    );
    let submitted = store
        .submit(&pre_intention, &owner(), DATE)
        .expect("legacy submit");
    assert!(submitted.created);

    let flat252 = RenderInput {
        frame: 24,
        count: 960,
        fps: 24,
        end_cm: 550,
        seed: Some(ExecutableSeed::new(65_535).expect("seed inside")),
    };
    let flat_intention = intention(
        "legacy-252",
        FAKE_BACKEND,
        JobInput::Legacy(flat252),
        "project-legacy",
    );
    assert_eq!(
        flat_intention.input_digest,
        blake3_hex(r#"{"count":960,"end_cm":550,"fps":24,"frame":24,"seed":65535}"#)
    );
    store
        .submit(&flat_intention, &owner(), DATE)
        .expect("sai-252 flat submit");

    // The persisted ledger holds the flat forms, no kind tag.
    let ledger: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(dir.join("jobs/jobs.json")).expect("ledger"))
            .expect("ledger parses");
    let records = ledger["records"].as_array().expect("records");
    assert_eq!(records.len(), 2);
    for record in records {
        let input = &record["intention"]["input"];
        assert!(
            input.get("kind").is_none(),
            "legacy wire stays flat: {input}"
        );
        assert!(input.get("frame").is_some());
    }

    // Reopen (the resumed client): both verify and resume.
    let reopened = open(&dir, "project-legacy");
    let view = reopened
        .status(&submitted.view.job_id, &owner())
        .expect("legacy status after reopen");
    assert_eq!(view.input, JobInput::Legacy(pre252));
    assert_eq!(view.input_digest, pre_intention.input_digest);

    let mut cpu = CpuRenderer;
    let outcome = reopened
        .execute(
            &submitted.view.job_id,
            &owner(),
            &mut cpu,
            &OperationContext::with_default_budget(),
            DATE,
            &mut no_hook(),
        )
        .expect("legacy cpu resume");
    assert_eq!(outcome.view.state, JobState::Complete);
    let path = reopened
        .open_artifact(&outcome.handle, &owner(), DATE)
        .expect("open artifact");
    let bytes = std::fs::read(&path).expect("read artifact");
    let direct = saiakera::render::rgb(&saiakera::scene::View::new(72, 960, 24, 550));
    assert_eq!(bytes, direct, "legacy resume renders the declared view");
}

/// AC2 (cinematic side): the evolved cinematic route renders
/// the identical view bytes as the legacy flat form for the
/// same coordinates, under its own versioned digest and job
/// identity.
#[test]
fn cinematic_route_is_semantically_intact_under_its_own_digest() {
    let dir = tmpdir("cinematic");
    let store = open(&dir, "project-cine");
    let cinematic = JobInput::Cinematic(CinematicInput {
        frame: 72,
        count: 960,
        fps: 24,
        end_cm: 550,
    });
    let evolved = intention("evolved-cine", CPU_BACKEND, cinematic, "project-cine");
    assert_eq!(
        evolved.input_digest,
        blake3_hex(r#"{"count":960,"domain":"cinematic","end_cm":550,"fps":24,"frame":72,"v":1}"#)
    );
    let legacy = intention(
        "evolved-cine",
        CPU_BACKEND,
        JobInput::Legacy(RenderInput {
            frame: 72,
            count: 960,
            fps: 24,
            end_cm: 550,
            seed: None,
        }),
        "project-cine",
    );
    assert_ne!(
        job_id_for(&evolved),
        job_id_for(&legacy),
        "same coordinates, different contract, different job"
    );

    let submitted = store.submit(&evolved, &owner(), DATE).expect("submit");
    let wire = serde_json::to_value(&submitted.view).expect("view serializes");
    assert_eq!(wire["input"]["kind"], "cinematic");
    assert!(wire["input"].get("seed").is_none());

    let mut cpu = CpuRenderer;
    let outcome = store
        .execute(
            &submitted.view.job_id,
            &owner(),
            &mut cpu,
            &OperationContext::with_default_budget(),
            DATE,
            &mut no_hook(),
        )
        .expect("execute");
    let path = store
        .open_artifact(&outcome.handle, &owner(), DATE)
        .expect("open artifact");
    let bytes = std::fs::read(&path).expect("read artifact");
    let direct = saiakera::render::rgb(&saiakera::scene::View::new(72, 960, 24, 550));
    assert_eq!(
        bytes, direct,
        "cinematic semantics intact: same view, same bytes"
    );
}

/// AC2 (media side): parameters travel under their own names
/// and units end to end — `ImageParams` to job input to store
/// validation — with no cinematic key on the wire, and the
/// cpu renderer refuses a media input instead of drawing a
/// view from generative numbers.
#[test]
fn media_route_uses_own_names_and_refuses_cinematic_keys() {
    let params = ImageParams {
        seed: 42,
        steps: 20,
        width: 512,
        height: 512,
    };
    let input = params.to_job_input();
    let media = input.as_media().expect("media variant");
    assert_eq!(media.seed.get(), 42);
    assert_eq!(
        (media.steps, media.width_px, media.height_px),
        (20, 512, 512)
    );
    let wire = serde_json::to_value(input).expect("media serializes");
    let mut keys: Vec<&str> = wire
        .as_object()
        .expect("object")
        .keys()
        .map(String::as_str)
        .collect();
    keys.sort_unstable();
    assert_eq!(keys, ["height_px", "kind", "seed", "steps", "width_px"]);
    assert_eq!(
        ImageParams::from_job_input(&input).expect("roundtrip"),
        params
    );

    // The comfy material intention binds the media variant.
    let material = ComfyImageMaterial::builtin("a blue cube", "", "model.safetensors", 7.0);
    let comfy_intention = material.intention(
        "project-media",
        "alice",
        "media-key",
        params,
        frames(1),
        EXPIRES,
    );
    assert!(comfy_intention.input.as_media().is_some());
    let wire = serde_json::to_value(comfy_intention.input).expect("serializes");
    for cinematic_key in ["frame", "count", "fps", "end_cm"] {
        assert!(
            wire.get(cinematic_key).is_none(),
            "no {cinematic_key}: {wire}"
        );
    }
    assert_eq!(
        comfy_intention.input_digest,
        blake3_hex(
            r#"{"domain":"media","height_px":512,"seed":42,"steps":20,"v":1,"width_px":512}"#
        )
    );

    // Store-level validation speaks media names and paths.
    let dir = tmpdir("media");
    let store = open(&dir, "project-media");
    let refuse = |input: JobInput| {
        store
            .submit(
                &intention("k-refuse", FAKE_BACKEND, input, "project-media"),
                &owner(),
                DATE,
            )
            .expect_err("invalid media input refuses")
    };
    let err = refuse(JobInput::Media(MediaInput {
        seed: ExecutableSeed::new(42).expect("seed"),
        steps: 0,
        width_px: 512,
        height_px: 512,
    }));
    assert_eq!(err.path.as_deref(), Some("intencion.input.steps"));
    let err = refuse(JobInput::Media(MediaInput {
        seed: ExecutableSeed(65_536),
        steps: 20,
        width_px: 512,
        height_px: 512,
    }));
    assert_eq!(err.path.as_deref(), Some("intencion.input.seed"));
    let err = refuse(JobInput::Media(MediaInput {
        seed: ExecutableSeed::new(42).expect("seed"),
        steps: 20,
        width_px: 15,
        height_px: 512,
    }));
    assert_eq!(err.path.as_deref(), Some("intencion.input.width_px"));

    // A valid media job submits and renders under the fake
    // backend; the cpu renderer refuses it by domain.
    let submitted = store
        .submit(
            &intention(
                "media-ok",
                FAKE_BACKEND,
                params.to_job_input(),
                "project-media",
            ),
            &owner(),
            DATE,
        )
        .expect("media submit");
    assert_eq!(submitted.view.input, params.to_job_input());
    let mut fake = FakeRenderer;
    let outcome = store
        .execute(
            &submitted.view.job_id,
            &owner(),
            &mut fake,
            &OperationContext::with_default_budget(),
            DATE,
            &mut no_hook(),
        )
        .expect("fake renders the media job by digest");
    assert_eq!(outcome.view.state, JobState::Complete);
    let mut cpu = CpuRenderer;
    let err = cpu
        .render(
            &params.to_job_input(),
            &OperationContext::with_default_budget(),
        )
        .expect_err("cpu refuses media");
    assert_eq!(err.code, saiakera::jobs::INVALID_INTENTION);
    assert_eq!(err.path.as_deref(), Some("input.kind"));
}

/// AC1/AC2 seam: the legacy aliasing lives only in the media
/// legacy adapter. Both flat forms read through it; a
/// cinematic evolved input never converts to parameters.
#[test]
fn legacy_aliasing_lives_only_in_the_adapter() {
    let pre252 = RenderInput {
        frame: 42,
        count: 20,
        fps: 512,
        end_cm: 512,
        seed: None,
    };
    assert_eq!(
        ImageParams::from_legacy_input(&pre252).expect("pre-252 reads"),
        ImageParams {
            seed: 42,
            steps: 20,
            width: 512,
            height: 512,
        },
        "pre-252: seed <- frame, steps/count, width/fps, height/end_cm"
    );
    let flat252 = RenderInput {
        frame: 24,
        seed: Some(ExecutableSeed::new(65_535).expect("seed inside")),
        ..pre252
    };
    assert_eq!(
        ImageParams::from_job_input(&JobInput::Legacy(flat252)).expect("252 reads via adapter"),
        ImageParams {
            seed: 65_535,
            steps: 20,
            width: 512,
            height: 512,
        }
    );
    let over = RenderInput {
        frame: 65_536,
        ..pre252
    };
    let err = ImageParams::from_legacy_input(&over).expect_err("over-bound legacy seed");
    assert!(
        err.message.contains("seed 65536 exceeds"),
        "{}",
        err.message
    );

    let err = ImageParams::from_job_input(&JobInput::Cinematic(CinematicInput {
        frame: 42,
        count: 20,
        fps: 512,
        end_cm: 512,
    }))
    .expect_err("cinematic declares no image parameters");
    assert_eq!(err.code, saiakera::jobs::INVALID_INTENTION);
    assert_eq!(err.path.as_deref(), Some("input.kind"));
}

/// AC3: the CLI selects exactly one input domain per submit.
/// Cinematic flags publish a cinematic view; media flags
/// publish a media view with no cinematic key; mixing the
/// sets, or omitting the media seed, refuses before submit.
#[test]
fn cli_job_submit_selects_one_domain() {
    let dir = tmpdir("cli");
    let store_dir = dir.join("store");
    let run = |extra: &[&str], key: &str| {
        let mut args = vec![
            "job".to_string(),
            "submit".to_string(),
            store_dir.to_string_lossy().into_owned(),
            "--backend=fake-render-v1".to_string(),
            "--base-revision=rev-cli".to_string(),
            format!("--idempotency-key={key}"),
            "--quota=120:frames".to_string(),
            "--expires=2027-06-30".to_string(),
            "--date=2026-12-21".to_string(),
            "--client=alice".to_string(),
            "--cap=100000:frames".to_string(),
        ];
        args.extend(extra.iter().map(|s| s.to_string()));
        Command::new(env!("CARGO_BIN_EXE_saiakera"))
            .args(&args)
            .output()
            .expect("cli runs")
    };

    let cinematic = run(
        &["--frame=72", "--count=960", "--fps=24", "--end-cm=550"],
        "cli-cine",
    );
    assert!(
        cinematic.status.success(),
        "{}",
        String::from_utf8_lossy(&cinematic.stderr)
    );
    let body: serde_json::Value =
        serde_json::from_slice(&cinematic.stdout).expect("cinematic view parses");
    assert_eq!(body["job"]["input"]["kind"], "cinematic");
    assert_eq!(body["job"]["input"]["frame"], 72);

    let media = run(
        &["--steps=20", "--width=512", "--height=512", "--seed=42"],
        "cli-media",
    );
    assert!(
        media.status.success(),
        "{}",
        String::from_utf8_lossy(&media.stderr)
    );
    let body: serde_json::Value = serde_json::from_slice(&media.stdout).expect("media view parses");
    assert_eq!(body["job"]["input"]["kind"], "media");
    assert_eq!(body["job"]["input"]["steps"], 20);
    for cinematic_key in ["frame", "count", "fps", "end_cm"] {
        assert!(
            body["job"]["input"].get(cinematic_key).is_none(),
            "{cinematic_key} leaked"
        );
    }

    let mixed = run(
        &[
            "--frame=72",
            "--count=960",
            "--fps=24",
            "--end-cm=550",
            "--steps=20",
        ],
        "cli-mixed",
    );
    assert!(!mixed.status.success(), "mixed domains refuse");
    assert!(
        String::from_utf8_lossy(&mixed.stderr).contains("one input domain"),
        "{}",
        String::from_utf8_lossy(&mixed.stderr)
    );

    let seedless = run(
        &["--steps=20", "--width=512", "--height=512"],
        "cli-seedless",
    );
    assert!(!seedless.status.success(), "media domain requires its seed");
    assert!(
        String::from_utf8_lossy(&seedless.stderr).contains("--seed"),
        "{}",
        String::from_utf8_lossy(&seedless.stderr)
    );
}
