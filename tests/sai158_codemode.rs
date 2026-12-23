//! SAI-158 live integration tests against a REAL OpenSandbox
//! server: guest TypeScript in a pinned Node session, host broker
//! over the single egress rule, native compare measurements,
//! confirmed cleanup. Run escalated (host network namespace) with:
//!
//! ```text
//! SAI157_OPENSANDBOX_ENDPOINT=http://127.0.0.1:18099 \
//!   cargo test --features opensandbox --test sai158_codemode -- --nocapture
//! ```
//!
//! The broker listens on host loopback; in rootless Docker the
//! guest reaches it via `host.containers.internal`, which the
//! tool sandbox's private netns cannot route — hence the escalated
//! (host-netns) run. Without an endpoint these tests assert the
//! precise `NOT_RUN` diagnosis. Every session created here is
//! terminated and confirmed gone; evidence lines print as
//! `SAI158_EVIDENCE {json}`.

#![cfg(feature = "opensandbox")]

use saiakera::codemode::{
    cleanup_confirmed, guest_shim_ts, isolated_verification, mint_parent_operation_id,
    mint_session_token, run_code_mode, start_broker, verify_code_mode_profile,
    write_guest_files, BrokerCore, CodeModeGrant, CodeModeSpec, NODE_IMAGE_BY_DIGEST,
};
use saiakera::discovery::{isolated_route_projection, route_value, DiscoveryGrant};
use saiakera::film::{ActorId, Film, FilmId, Shot, ShotId};
use saiakera::modules::rehearsal::{Rehearsal, ShotCamera};
use saiakera::modules::{Assembly, Camera, CameraMode, Form, Instance, Road};
use saiakera::operation::OperationRegistry;
use saiakera::procedural::{OrreryParams, ParameterValues};
use saiakera::sandbox::{
    confirm_gone, count_sessions, NetworkStance, OpenSandboxConfig, PinnedRecipe, SandboxSession,
    CleanupState, SandboxError, SANDBOX_INVALID_RECIPE, SANDBOX_NOT_RUN,
};
use std::collections::BTreeMap;
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

static LIVE_LOCK: Mutex<()> = Mutex::new(());
fn live_guard() -> MutexGuard<'static, ()> {
    LIVE_LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn evidence(phase: &str, value: serde_json::Value) {
    let mut obj = serde_json::Map::new();
    obj.insert("phase".into(), serde_json::Value::String(phase.into()));
    if let serde_json::Value::Object(map) = value {
        for (k, v) in map {
            obj.insert(k, v);
        }
    }
    eprintln!("SAI158_EVIDENCE {}", serde_json::Value::Object(obj));
}

fn live_config() -> Result<OpenSandboxConfig, SandboxError> {
    if let Ok(endpoint) = std::env::var("SAI158_OPENSANDBOX_ENDPOINT") {
        let endpoint = endpoint.trim().trim_end_matches('/').to_string();
        if !endpoint.is_empty() {
            return Ok(OpenSandboxConfig::new(endpoint));
        }
    }
    OpenSandboxConfig::from_env()
}

/// Returns the config, or asserts NOT_RUN and returns None.
fn require_live() -> Option<OpenSandboxConfig> {
    match live_config() {
        Ok(c) => Some(c),
        Err(e) => {
            assert_eq!(e.code, SANDBOX_NOT_RUN);
            evidence(
                "not_run",
                serde_json::json!({"verdict": "NOT_RUN", "code": e.code, "message": e.message}),
            );
            None
        }
    }
}

fn assert_clean(config: &OpenSandboxConfig, before: usize, phase: &str) {
    let after = count_sessions(config).expect("list sessions after");
    assert_eq!(before, after, "{phase}: no session may survive");
}

fn sphere(id: &str, radius: f32, position: [f32; 3]) -> Instance {
    Instance {
        id: id.to_string(),
        form: Form::Sphere,
        size: None,
        radius: Some(radius),
        position,
        parent: None,
        trajectory: None,
        transform: None,
        actor: None,
        part: None,
        representation: None,
    }
}

fn adversarial_document() -> Rehearsal {
    let camera = Camera {
        eye: [0.0, 1.6, 5.0],
        eye_end: None,
        target: [0.0, 1.6, 0.0],
        target_actor: None,
        fov_deg: 35.0,
        up: None,
        mode: CameraMode::Fixed,
    };
    Rehearsal {
        version: 1,
        name: "sai158-fixture".to_string(),
        scene: Assembly {
            version: 1,
            name: "sai158-fixture".to_string(),
            road: Road {
                x_limits: [-8.0, 8.0],
                z_limits: [-8.0, 8.0],
            },
            camera: camera.clone(),
            subject: "sol".to_string(),
            instances: vec![
                sphere("sol", 0.4, [0.0, 1.6, 0.0]),
                sphere("blocker", 0.45, [0.0, 1.6, 2.5]),
            ],
            rig: None,
            clip: None,
            motion_track: None,
        },
        film: Film {
            version: 1,
            film: FilmId("sai158-fixture".to_string()),
            fps: 24,
            frame_rate: None,
            shots: vec![Shot {
                id: ShotId("uno".to_string()),
                start: 0,
                end: 6,
                world_origin: 0,
                camera_end_cm: 0,
                subjects: Vec::new(),
                time_mapping: None,
            }],
            subject: ActorId("probe".to_string()),
            rules: None,
            events: Vec::new(),
            continuity: None,
        },
        cameras: vec![ShotCamera {
            id: "uno".to_string(),
            note: None,
            camera,
            path: None,
            orbit: None,
        }],
        samples: vec![0, 5],
    }
}

fn orrery_grant() -> CodeModeGrant {
    let resolved = OrreryParams::resolve(&ParameterValues::new()).unwrap();
    let plan = resolved.expand(7).unwrap();
    CodeModeGrant::new(plan.document, plan.subject, plan.seed)
}

const MISS_SNIPPET: &str = r#"
import { sai, BrokerError } from "./sdk.ts";
import type { CompareArgs } from "./sdk.ts";
const disc = await sai.discover();
const firstArgs: CompareArgs = {
  candidates: [1.0, 1.3, 1.6].flatMap((h) => [180, -180].map((yaw_deg) => ({ yaw_deg, height_m: h }))),
  goals: ["show-transit", "clear-subject"], limit: 2, images: 0,
};
const first = await sai.compare(firstArgs);
let secondStatus = "not_tried";
let ninth = "not_tried";
if (first.status === "no_match") {
  const second = await sai.compare({
    candidates: [{ yaw_deg: 180, height_m: 1.9 }, { yaw_deg: -180, height_m: 1.9 }],
    goals: ["clear-subject"], limit: 2, images: 0,
  });
  secondStatus = second.status;
  try {
    await sai.compare({ candidates: [{ yaw_deg: 180, height_m: 1.0 }], goals: ["clear-subject"], limit: 2, images: 0 });
    ninth = "ACCEPTED";
  } catch (e) {
    ninth = (e as BrokerError).code;
  }
}
const ref0: string = first.attempts[0].candidates[0].ref ?? "";
const insp = await sai.inspect(ref0);
const worst = first.attempts[0].candidates[0].worst_fraction ?? -1;
const receipt = await sai.submit({
  summary: "miss path first=" + first.status + " second=" + secondStatus + " ninth=" + ninth + " worst@h1=" + worst,
  evidence_refs: [ref0],
  chosen: first.attempts[0].candidates[0].id,
});
console.log("SAI158_RESULT:" + JSON.stringify({
  first: first.status, second: secondStatus, ninth,
  inspect_id: insp.candidate.id, accepted: receipt.accepted,
  ops: disc.operations.map((o) => o.name).join(","),
}));
"#;

/// AC7+AC9+AC1+AC5: one real isolated miss-path composition over
/// the authorized orrery reference. ±180° at 1/1.3/1.6 m is a
/// complete no_match; only then both directions at 1.9 m, once,
/// under a changed goal profile; the ninth variant is rejected
/// by the shared parent allowance; zero image payloads; the
/// bounded summary covers both attempts.
#[test]
fn sai158_ac7_miss_path_two_batches_shared_allowance() {
    let _live = live_guard();
    let Some(config) = require_live() else { return };
    let before = count_sessions(&config).expect("before");
    let mut spec = CodeModeSpec::new(orrery_grant(), MISS_SNIPPET);
    spec.command_timeout_ms = 300_000;
    let outcome = run_code_mode(&config, &spec).expect("miss path composition");
    assert_eq!(outcome.record.cleanup, CleanupState::Confirmed);
    assert!(cleanup_confirmed(&outcome));
    assert_eq!(outcome.guest_exit_code, Some(0), "stderr: {}", outcome.guest_stderr);
    let result = outcome.guest_result.clone().expect("guest result line");
    assert_eq!(result["first"], "no_match", "guest result: {result}");
    assert_eq!(result["second"], "no_match", "guest result: {result}");
    assert_eq!(result["ninth"], "operation_budget_exceeded", "guest result: {result}");
    assert_eq!(result["accepted"], true);
    assert_eq!(result["inspect_id"], "yaw+180@h1");
    assert_eq!(result["ops"], "discover,compare,inspect,submit");
    let broker = &outcome.broker;
    assert_eq!(broker.first_batch_status.as_deref(), Some("no_match"));
    assert!(broker.reserve_dispatched);
    assert_eq!(broker.variants_used, 8);
    assert_eq!(broker.variants_limit, 8);
    assert_eq!(broker.images_returned, 0);
    assert_eq!(broker.calls_by_fn.get("compare").copied(), Some(3), "batch1 + reserve batch + ninth attempt (charged call, rejected on variants)");
    assert_eq!(broker.proposals.len(), 1);
    assert!(!outcome.guest_stdout.contains("data:image"), "zero image payloads");
    assert!(!outcome.guest_stdout.contains("isolated_px"), "no pixel arrays to guest");
    assert!(!outcome.guest_stdout.contains("/var/mnt"), "no host paths to guest");
    assert!(!outcome.guest_stdout.contains("GPU"), "no raw GPU commands");
    assert!(outcome.record.session_id.len() > 8);
    assert!(confirm_gone(&config, &outcome.record.session_id).unwrap());
    assert_clean(&config, before, "ac7");
    evidence(
        "ac7_miss_path",
        serde_json::json!({
            "verdict": "PASS",
            "session_id": outcome.record.session_id,
            "image": NODE_IMAGE_BY_DIGEST,
            "recipe_digest": outcome.record.recipe_digest,
            "parent_operation_id": broker.parent_operation_id,
            "generation": broker.generation,
            "variants_used": broker.variants_used,
            "variants_limit": broker.variants_limit,
            "calls_by_fn": broker.calls_by_fn,
            "rejections_by_code": broker.rejections_by_code,
            "first_batch_status": broker.first_batch_status,
            "reserve_dispatched": broker.reserve_dispatched,
            "images_returned": broker.images_returned,
            "evidence_refs_count": broker.evidence_refs.len(),
            "guest_result": result,
            "cleanup": outcome.record.cleanup.name(),
            "sessions_before": before,
        }),
    );
}

const SUCCESS_SNIPPET: &str = r#"
import { sai, BrokerError } from "./sdk.ts";
await sai.discover();
const first = await sai.compare({
  candidates: [1.0, 1.3, 1.6].flatMap((h) => [180, -180].map((yaw_deg) => ({ yaw_deg, height_m: h }))),
  goals: ["clear-subject"], limit: 2, images: 0,
});
let reserveCode = "not_tried";
try {
  await sai.compare({
    candidates: [{ yaw_deg: 180, height_m: 1.9 }, { yaw_deg: -180, height_m: 1.9 }],
    goals: ["clear-subject"], limit: 2, images: 0,
  });
  reserveCode = "ACCEPTED";
} catch (e) {
  reserveCode = (e as BrokerError).code;
}
const pickRef: string = first.picks[0]?.ref ?? "";
const insp = await sai.inspect(pickRef);
const receipt = await sai.submit({
  summary: "success path status=" + first.status + " reserve=" + reserveCode,
  evidence_refs: [pickRef],
  chosen: first.picks[0]?.id,
});
console.log("SAI158_RESULT:" + JSON.stringify({
  status: first.status, reserveCode, pick: first.picks[0]?.id ?? "", inspect_id: insp.candidate.id, accepted: receipt.accepted,
}));
"#;

/// AC8 first-success leg: six visits, pick inspected under the
/// same parent, reserve batch refused by the broker even though
/// the guest asks for it.
#[test]
fn sai158_ac8_first_success_six_visits_no_second_batch() {
    let _live = live_guard();
    let Some(config) = require_live() else { return };
    let before = count_sessions(&config).expect("before");
    let spec = CodeModeSpec::new(CodeModeGrant::new(adversarial_document(), "sol", 7), SUCCESS_SNIPPET);
    let outcome = run_code_mode(&config, &spec).expect("success composition");
    assert_eq!(outcome.record.cleanup, CleanupState::Confirmed);
    assert_eq!(outcome.guest_exit_code, Some(0), "stderr: {}", outcome.guest_stderr);
    let result = outcome.guest_result.clone().expect("guest result");
    assert_eq!(result["status"], "review", "{result}");
    assert_eq!(result["reserveCode"], "second_batch_not_allowed", "{result}");
    assert_eq!(result["accepted"], true);
    let broker = &outcome.broker;
    assert_eq!(broker.variants_used, 6);
    assert!(!broker.reserve_dispatched);
    assert_eq!(broker.first_batch_status.as_deref(), Some("review"));
    assert_eq!(broker.images_returned, 0);
    assert!(confirm_gone(&config, &outcome.record.session_id).unwrap());
    assert_clean(&config, before, "ac8-success");
    evidence(
        "ac8_first_success",
        serde_json::json!({
            "verdict": "PASS",
            "session_id": outcome.record.session_id,
            "parent_operation_id": broker.parent_operation_id,
            "variants_used": broker.variants_used,
            "first_batch_status": broker.first_batch_status,
            "reserve_dispatched": broker.reserve_dispatched,
            "calls_by_fn": broker.calls_by_fn,
            "rejections_by_code": broker.rejections_by_code,
            "guest_result": result,
            "cleanup": outcome.record.cleanup.name(),
        }),
    );
}

const INCOMPLETE_SNIPPET: &str = r#"
import { sai, BrokerError } from "./sdk.ts";
await sai.discover();
const first = await sai.compare({
  candidates: [1.0, 1.3, 1.6].flatMap((h) => [9999, -9999].map((yaw_deg) => ({ yaw_deg, height_m: h }))),
  goals: ["clear-subject"], limit: 2, images: 0,
});
let reserveCode = "not_tried";
try {
  await sai.compare({
    candidates: [{ yaw_deg: 9999, height_m: 1.9 }, { yaw_deg: -9999, height_m: 1.9 }],
    goals: ["clear-subject"], limit: 2, images: 0,
  });
  reserveCode = "ACCEPTED";
} catch (e) {
  reserveCode = (e as BrokerError).code;
}
const receipt = await sai.submit({
  summary: "incomplete path status=" + first.status + " reserve=" + reserveCode,
  evidence_refs: [],
});
console.log("SAI158_RESULT:" + JSON.stringify({ status: first.status, reserveCode, accepted: receipt.accepted }));
"#;

/// AC8 incomplete leg: failed candidates make the first batch
/// incomplete; the reserve batch is never dispatched.
#[test]
fn sai158_ac8_incomplete_never_second_batch() {
    let _live = live_guard();
    let Some(config) = require_live() else { return };
    let before = count_sessions(&config).expect("before");
    let mut grant = CodeModeGrant::new(adversarial_document(), "sol", 7);
    grant.yaws_deg = vec![9999, -9999];
    let spec = CodeModeSpec::new(grant, INCOMPLETE_SNIPPET);
    let outcome = run_code_mode(&config, &spec).expect("incomplete composition");
    assert_eq!(outcome.record.cleanup, CleanupState::Confirmed);
    assert_eq!(outcome.guest_exit_code, Some(0), "stderr: {}", outcome.guest_stderr);
    let result = outcome.guest_result.clone().expect("guest result");
    assert_eq!(result["status"], "incomplete", "{result}");
    assert_eq!(result["reserveCode"], "second_batch_not_allowed", "{result}");
    assert_eq!(outcome.broker.variants_used, 6);
    assert!(!outcome.broker.reserve_dispatched);
    assert_eq!(outcome.broker.first_batch_status.as_deref(), Some("incomplete"));
    assert!(confirm_gone(&config, &outcome.record.session_id).unwrap());
    assert_clean(&config, before, "ac8-incomplete");
    evidence(
        "ac8_incomplete",
        serde_json::json!({
            "verdict": "PASS",
            "session_id": outcome.record.session_id,
            "variants_used": outcome.broker.variants_used,
            "first_batch_status": outcome.broker.first_batch_status,
            "guest_result": result,
            "cleanup": outcome.record.cleanup.name(),
        }),
    );
}

const LOOP_SNIPPET: &str = r#"
import { sai } from "./sdk.ts";
await sai.discover();
const first = await sai.compare({
  candidates: [1.0, 1.3, 1.6].flatMap((h) => [180, -180].map((yaw_deg) => ({ yaw_deg, height_m: h }))),
  goals: ["clear-subject"], limit: 2, images: 0,
});
console.log("SAI158_BATCH1_DONE " + first.status);
while (true) {}
"#;

const REUSE_SNIPPET: &str = r#"
import { sai } from "./sdk.ts";
const disc = await sai.discover();
const receipt = await sai.submit({ summary: "reuse after confirmed cleanup rev=" + disc.revision.slice(0, 8), evidence_refs: [] });
console.log("SAI158_RESULT:" + JSON.stringify({ accepted: receipt.accepted, project: disc.project_id }));
"#;

/// AC3: non-terminating guest compute ends within its command
/// budget, cleanup is confirmed before reuse, and a fresh
/// composition on a fresh session works immediately after.
#[test]
fn sai158_ac3_nonterminating_ends_cleanup_before_reuse() {
    let _live = live_guard();
    let Some(config) = require_live() else { return };
    let before = count_sessions(&config).expect("before");
    let mut spec = CodeModeSpec::new(CodeModeGrant::new(adversarial_document(), "sol", 7), LOOP_SNIPPET);
    spec.command_timeout_ms = 4_000;
    let started = Instant::now();
    let outcome = run_code_mode(&config, &spec).expect("loop composition returns");
    let elapsed = started.elapsed();
    assert!(outcome.guest_stdout.contains("SAI158_BATCH1_DONE review"), "stdout: {}", outcome.guest_stdout);
    assert_ne!(outcome.guest_exit_code, Some(0), "loop must not exit cleanly: {outcome:?}");
    assert_eq!(outcome.record.cleanup, CleanupState::Confirmed);
    assert_eq!(outcome.broker.variants_used, 6);
    assert!(confirm_gone(&config, &outcome.record.session_id).unwrap());
    assert_clean(&config, before, "ac3-loop");
    evidence(
        "ac3_nonterminating",
        serde_json::json!({
            "verdict": "PASS",
            "session_id": outcome.record.session_id,
            "elapsed_ms": elapsed.as_millis(),
            "guest_exit_code": outcome.guest_exit_code,
            "variants_used": outcome.broker.variants_used,
            "cleanup": outcome.record.cleanup.name(),
        }),
    );

    // Reuse: only after the confirmed cleanup above.
    let spec2 = CodeModeSpec::new(CodeModeGrant::new(adversarial_document(), "sol", 7), REUSE_SNIPPET);
    let outcome2 = run_code_mode(&config, &spec2).expect("reuse composition");
    assert_eq!(outcome2.record.cleanup, CleanupState::Confirmed);
    assert_eq!(outcome2.guest_exit_code, Some(0), "stderr: {}", outcome2.guest_stderr);
    assert_eq!(outcome2.broker.proposals.len(), 1);
    assert!(confirm_gone(&config, &outcome2.record.session_id).unwrap());
    assert_clean(&config, before, "ac3-reuse");
    evidence(
        "ac3_reuse",
        serde_json::json!({
            "verdict": "PASS",
            "session_id": outcome2.record.session_id,
            "guest_result": outcome2.guest_result,
            "cleanup": outcome2.record.cleanup.name(),
        }),
    );
}

const NEGATIVE_SNIPPET: &str = r#"
import { sai, nextBrokerSeq } from "./sdk.ts";
const disc = await sai.discover();
const url: string = process.env.SAI158_BROKER_URL ?? "";
const token: string = process.env.SAI158_BROKER_TOKEN ?? "";
async function raw(body: any): Promise<any> {
  const res = await fetch(url + "/invoke", {
    method: "POST",
    headers: { "content-type": "application/json", "x-sai158-token": token },
    body: JSON.stringify(body),
  });
  return res.json();
}
function env(fn: string, args: any, revision: string): any {
  return { v: 1, seq: nextBrokerSeq(), nonce: crypto.randomUUID(), fn, revision, args };
}
const codes: Record<string, string> = {};
// Replay: identical bytes twice.
const replayEnv = env("compare", { candidates: [{ yaw_deg: 180, height_m: 1.0 }], goals: ["clear-subject"], limit: 2, images: 0 }, disc.revision);
const r1 = await raw(replayEnv);
codes.replay_first = r1.ok ? "ok" : String(r1.code);
const r2 = await raw(replayEnv);
codes.replay_second = String(r2.code);
// Missing grant (known but ungranted) and persist primitive.
const reviewResp = await raw(env("review", {}, disc.revision));
codes.review_fn = String(reviewResp.code);
codes.review_alt = String(reviewResp.alternative ?? "");
const persistResp = await raw(env("persist", { path: "/tmp/host" }, disc.revision));
codes.persist_fn = String(persistResp.code);
codes.persist_alt = String(persistResp.alternative ?? "");
// Stale revision.
codes.stale = String((await raw(env("compare", { candidates: [{ yaw_deg: 180, height_m: 1.0 }], goals: ["clear-subject"], limit: 2, images: 0 }, "00".repeat(32)))).code);
// Guest-invented operation_id at top level.
const sneaky = env("compare", { candidates: [{ yaw_deg: 180, height_m: 1.0 }], goals: ["clear-subject"], limit: 2, images: 0 }, disc.revision);
sneaky.operation_id = "op-forged";
codes.forged_op = String((await raw(sneaky)).code);
// Legit compare, then fabricated handle (right revision, unknown candidate).
const legit = await sai.compare({ candidates: [{ yaw_deg: 180, height_m: 1.0 }, { yaw_deg: -180, height_m: 1.0 }], goals: ["clear-subject"], limit: 2, images: 0 });
const realRef: string = legit.attempts[0].candidates[0].ref ?? "";
const bogusRef = realRef.replace("yaw+180", "yaw+999");
try { await sai.inspect(bogusRef); codes.fabricated = "ACCEPTED"; } catch (e: any) { codes.fabricated = String(e.code); }
// Verdict claim in a proposal.
codes.verdict_claim = String((await raw(env("submit", { summary: "measured!", verdict: "measured" }, disc.revision))).code);
// Clean finish.
const receipt = await sai.submit({ summary: "negatives exercised", evidence_refs: [realRef] });
console.log("SAI158_RESULT:" + JSON.stringify({ codes, accepted: receipt.accepted }));
"#;

/// AC2/AC3/AC6 negative gauntlet in one real guest session:
/// replay, forged operation id, missing grant, persist attempt,
/// stale revision, fabricated handle, verdict claim — each
/// rejected by the broker with its stable code, legit work
/// unaffected.
#[test]
fn sai158_ac3_negative_gauntlet_in_guest() {
    let _live = live_guard();
    let Some(config) = require_live() else { return };
    let before = count_sessions(&config).expect("before");
    let spec = CodeModeSpec::new(CodeModeGrant::new(adversarial_document(), "sol", 7), NEGATIVE_SNIPPET);
    let outcome = run_code_mode(&config, &spec).expect("negative composition");
    assert_eq!(outcome.record.cleanup, CleanupState::Confirmed);
    assert_eq!(outcome.guest_exit_code, Some(0), "stderr: {}", outcome.guest_stderr);
    let result = outcome.guest_result.clone().expect("guest result");
    let codes = &result["codes"];
    assert_eq!(codes["replay_first"], "ok", "{result}");
    assert_eq!(codes["replay_second"], "replay_detected", "{result}");
    assert_eq!(codes["review_fn"], "missing_grant", "{result}");
    assert_eq!(codes["persist_fn"], "unknown_function", "{result}");
    // SAI-203 AC3: the denied guest receives a bounded reason
    // and a permitted alternative — never a host path or an
    // install primitive — and the failed branches charge
    // nothing (variants_used below stays at the legit work).
    let review_alt = codes["review_alt"].as_str().unwrap_or("");
    let persist_alt = codes["persist_alt"].as_str().unwrap_or("");
    assert!(review_alt.contains("granted operations"), "review alt: {review_alt}");
    assert!(persist_alt.contains("discover"), "persist alt: {persist_alt}");
    assert!(!review_alt.contains("/var/") && !persist_alt.contains("/var/"), "no host paths in alternatives");
    assert!(!persist_alt.contains("install"), "no install primitive: {persist_alt}");
    assert_eq!(codes["stale"], "stale_revision", "{result}");
    assert_eq!(codes["forged_op"], "unknown_field", "{result}");
    assert_eq!(codes["fabricated"], "foreign_detail_reference", "{result}");
    assert_eq!(codes["verdict_claim"], "unknown_field", "{result}");
    assert_eq!(result["accepted"], true);
    let broker = &outcome.broker;
    assert_eq!(broker.variants_used, 3, "replay first dispatch (1) + legit compare (2); the replay itself charges nothing");
    for (code, _) in [
        ("replay_detected", 1),
        ("missing_grant", 1),
        ("unknown_function", 1),
        ("stale_revision", 1),
        ("unknown_field", 2),
        ("foreign_detail_reference", 1),
    ] {
        assert!(broker.rejections_by_code.get(code).copied().unwrap_or(0) >= 1, "broker must record {code}: {:?}", broker.rejections_by_code);
    }
    assert!(confirm_gone(&config, &outcome.record.session_id).unwrap());
    assert_clean(&config, before, "ac3-negatives");
    evidence(
        "ac3_negative_gauntlet",
        serde_json::json!({
            "verdict": "PASS",
            "session_id": outcome.record.session_id,
            "guest_codes": codes,
            "rejections_by_code": broker.rejections_by_code,
            "variants_used": broker.variants_used,
            "cleanup": outcome.record.cleanup.name(),
        }),
    );
}

const TRANSPORT_SNIPPET: &str = r#"
import { sai, BrokerError } from "./sdk.ts";
await sai.discover();
let transport = "not_tried";
try {
  const u = new URL(process.env.SAI158_BROKER_URL ?? "");
  await fetch("http://host.containers.internal:" + (Number(u.port) + 1) + "/invoke", { method: "POST", body: "{}" });
  transport = "ACCEPTED";
} catch (e) {
  transport = "fetch_failed";
}
let reserveCode = "not_tried";
try {
  await sai.compare({
    candidates: [{ yaw_deg: 180, height_m: 1.9 }, { yaw_deg: -180, height_m: 1.9 }],
    goals: ["clear-subject"], limit: 2, images: 0,
  });
  reserveCode = "ACCEPTED";
} catch (e) {
  reserveCode = (e as BrokerError).code;
}
const receipt = await sai.submit({ summary: "transport failure then reserve attempt", evidence_refs: [] });
console.log("SAI158_RESULT:" + JSON.stringify({ transport, reserveCode, accepted: receipt.accepted }));
"#;

/// AC8 transport-failure leg: after a failed broker dial the
/// guest still cannot jump to the reserve batch; the broker
/// records zero variants.
#[test]
fn sai158_ac8_transport_failure_never_second_batch() {
    let _live = live_guard();
    let Some(config) = require_live() else { return };
    let before = count_sessions(&config).expect("before");
    let spec = CodeModeSpec::new(CodeModeGrant::new(adversarial_document(), "sol", 7), TRANSPORT_SNIPPET);
    let outcome = run_code_mode(&config, &spec).expect("transport composition");
    assert_eq!(outcome.record.cleanup, CleanupState::Confirmed);
    assert_eq!(outcome.guest_exit_code, Some(0), "stderr: {}", outcome.guest_stderr);
    let result = outcome.guest_result.clone().expect("guest result");
    assert_eq!(result["transport"], "fetch_failed", "{result}");
    assert_eq!(result["reserveCode"], "second_batch_not_allowed", "{result}");
    assert_eq!(outcome.broker.variants_used, 0);
    assert!(!outcome.broker.reserve_dispatched);
    assert!(confirm_gone(&config, &outcome.record.session_id).unwrap());
    assert_clean(&config, before, "ac8-transport");
    evidence(
        "ac8_transport_failure",
        serde_json::json!({
            "verdict": "PASS",
            "session_id": outcome.record.session_id,
            "guest_result": result,
            "variants_used": outcome.broker.variants_used,
            "cleanup": outcome.record.cleanup.name(),
        }),
    );
}

/// AC8 cancellation leg with manual composition: the snippet
/// completes batch one, then loops; the host interrupts the
/// background execution, terminates with confirmed cleanup, and
/// the broker record proves six variants and no second batch.
#[test]
fn sai158_ac8_cancellation_interrupts_guest() {
    let _live = live_guard();
    let Some(config) = require_live() else { return };
    let before = count_sessions(&config).expect("before");
    let token = mint_session_token();
    let parent = mint_parent_operation_id(&token, "cancel-leg");
    let registry = OperationRegistry::new();
    let core = BrokerCore::new(
        CodeModeGrant::new(adversarial_document(), "sol", 7),
        token.clone(),
        parent,
        &registry,
    )
    .expect("core");
    let broker = start_broker(core).expect("broker");
    let port = broker.port();
    let mut env_map = BTreeMap::new();
    env_map.insert("SAI158_BROKER_URL".to_string(), format!("http://host.containers.internal:{port}"));
    env_map.insert("SAI158_BROKER_TOKEN".to_string(), token);
    let recipe = PinnedRecipe {
        image_by_digest: NODE_IMAGE_BY_DIGEST.to_string(),
        argv: vec!["tail".into(), "-f".into(), "/dev/null".into()],
        cpu: "500m".into(),
        memory: "512Mi".into(),
        storage: None,
        timeout_secs: 300,
        command_timeout_ms: 300_000,
        uid: 10001,
        gid: 10001,
        network: NetworkStance::BrokerOnly {
            target_ip: "169.254.1.2".to_string(),
            port,
        },
        env: env_map,
        max_output_bytes: 256 * 1024,
    };
    let digest = recipe.selection_digest();
    let mut session = SandboxSession::create(&config, &recipe, &digest).expect("session");
    let written = write_guest_files(&mut session, LOOP_SNIPPET).expect("write files");
    assert_eq!(written.exit_code, Some(0), "stderr: {}", written.stderr);
    let execution_id = session
        .run_background(&["node".to_string(), "/tmp/sai158/snippet.ts".to_string()])
        .expect("background snippet");
    // Wait until the broker records batch one.
    let deadline = Instant::now() + Duration::from_secs(60);
    let mut variants = 0u64;
    while Instant::now() < deadline {
        let snap = broker.core().snapshot();
        variants = snap.variants_used;
        // Variants charge before measurement; wait until the
        // broker also records the completed first batch, so the
        // interrupt lands while the guest is in its loop.
        if variants == 6 && snap.first_batch_status.is_some() {
            break;
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    assert_eq!(variants, 6, "batch one must complete before cancel");
    session.interrupt(&execution_id).expect("interrupt loop");
    let record = session.terminate();
    assert_eq!(record.cleanup, CleanupState::Confirmed);
    let snapshot = broker.shutdown();
    assert_eq!(snapshot.variants_used, 6);
    assert!(!snapshot.reserve_dispatched);
    assert_eq!(snapshot.proposals.len(), 0, "killed guest submits nothing");
    assert!(confirm_gone(&config, &record.session_id).unwrap());
    assert_clean(&config, before, "ac8-cancel");
    evidence(
        "ac8_cancellation",
        serde_json::json!({
            "verdict": "PASS",
            "session_id": record.session_id,
            "execution_id": execution_id,
            "variants_used": snapshot.variants_used,
            "first_batch_status": snapshot.first_batch_status,
            "cleanup": record.cleanup.name(),
        }),
    );
    let _ = guest_shim_ts();
}

/// SAI-203 AC1/AC2: one projection distinguishes compiled,
/// configured, authorized and verified in the CLI/library
/// route surface; a zero broker port is refused before any
/// session exists; and a ready broker profile is verified
/// against the disposable authorized host (real session,
/// strict read-back admission, confirmed cleanup, no
/// survivor). Offline, the verification leg preserves the
/// honest NOT_RUN diagnosis instead of inventing evidence.
#[test]
fn sai203_isolated_route_states_and_disposable_verification() {
    let _live = live_guard();
    // Offline matrix (runs in every build): the three
    // unverified rungs stay distinct and uncallable, and the
    // same creative brief never routes isolated below verified.
    let brief = "a new rule for the camera orbit";
    let mut grant = DiscoveryGrant::cli();
    grant.isolated_compiled = true;
    grant.isolated_endpoint = None;
    grant.isolated_verification = None;
    let compiled = isolated_route_projection(&grant);
    assert_eq!(compiled["state"], "compiled", "{compiled}");
    grant.isolated_endpoint = Some("http://127.0.0.1:18099".to_string());
    grant.cinematic_pair_fixed = false;
    assert_eq!(isolated_route_projection(&grant)["state"], "configured");
    grant.cinematic_pair_fixed = true;
    let authorized = isolated_route_projection(&grant);
    assert_eq!(authorized["state"], "authorized", "{authorized}");
    assert_eq!(authorized["callable"], false);
    let routed = route_value(brief, &grant);
    assert_eq!(routed["path"], "direct", "{routed}");
    assert_eq!(routed["isolated_route"]["callable"], false);

    // Strict port validation refuses before construction,
    // with or without a live endpoint.
    let bad_port = verify_code_mode_profile(
        &OpenSandboxConfig::new("http://127.0.0.1:18099"),
        "169.254.1.2",
        0,
    )
    .unwrap_err();
    assert_eq!(bad_port.code, SANDBOX_INVALID_RECIPE, "{bad_port}");

    // Live leg: verify the ready broker profile against the
    // disposable authorized host, then project `verified`.
    let Some(config) = require_live() else {
        evidence(
            "sai203_offline_not_run",
            serde_json::json!({"verdict": "NOT_RUN", "offline_matrix": "PASS"}),
        );
        return;
    };
    let before = count_sessions(&config).expect("before");
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("ephemeral port");
    let port = listener.local_addr().expect("addr").port();
    drop(listener);
    let profile = verify_code_mode_profile(&config, "169.254.1.2", port)
        .expect("disposable-host verification");
    assert!(confirm_gone(&config, &profile.session_id).unwrap());
    assert_clean(&config, before, "sai203-verify");
    assert_eq!(profile.image_by_digest, NODE_IMAGE_BY_DIGEST);
    assert!(
        saiakera::discovery::recognized_enforcement_tokens(&profile.enforcement_mode)
            .is_some(),
        "enforcement mode must be recognized: {}",
        profile.enforcement_mode
    );
    assert_eq!(profile.policy_mode, "enforcing");
    grant.isolated_verification = Some(isolated_verification(&profile));
    let verified = isolated_route_projection(&grant);
    assert_eq!(verified["state"], "verified", "{verified}");
    assert_eq!(verified["callable"], true);
    let routed_live = route_value(brief, &grant);
    assert_eq!(routed_live["path"], "isolated-composition");
    // The failed verification branch (bad port) created nothing.
    let bad_live = verify_code_mode_profile(&config, "169.254.1.2", 0).unwrap_err();
    assert_eq!(bad_live.code, SANDBOX_INVALID_RECIPE);
    assert_clean(&config, before, "sai203-bad-port");
    evidence(
        "sai203_verified_profile",
        serde_json::json!({
            "verdict": "PASS",
            "session_id": profile.session_id,
            "endpoint": profile.endpoint,
            "policy_mode": profile.policy_mode,
            "enforcement_mode": profile.enforcement_mode,
            "backend_type": profile.backend_type,
            "recipe_digest": profile.recipe_digest,
            "broker_port": port,
            "projection_state": verified["state"],
            "sessions_before": before,
        }),
    );
}
