//! SAI-158 offline broker-core tests: envelope validation,
//! replay/stale/grant gates, shared parent quota (AC9), reserve
//! batch rules (AC7/AC8) and proposal authority (AC6) — all
//! against the real `evaluate_compare` over a small supported
//! fixture, no sandbox needed. The live guest path is
//! `tests/sai158_codemode.rs`.

#![cfg(feature = "opensandbox")]

use saiakera::codemode::{
    guest_shim_ts, project_typescript_signatures, BrokerCore, CodeModeGrant, CODEMODE_COMPARE_SCHEMA,
    FOREIGN_EVIDENCE, MISSING_GRANT, REPLAY_DETECTED, SECOND_BATCH_NOT_ALLOWED, STALE_GENERATION,
    STALE_REVISION_CODEMODE, UNKNOWN_FIELD, UNKNOWN_FUNCTION,
};
use saiakera::compare::Goal;
use saiakera::film::{ActorId, Film, FilmId, Shot, ShotId};
use saiakera::modules::rehearsal::{Rehearsal, ShotCamera};
use saiakera::modules::{Assembly, Camera, CameraMode, Form, Instance, Road};
use saiakera::operation::OperationRegistry;
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::Duration;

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

/// Supported target fixture (SAI-152 adversarial): subject sphere
/// with a blocker on the base sight line; ±180° cameras clear it,
/// yaw 0 is fully blocked. Six output frames — fast to measure.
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

const TOKEN: &str = "test-token-0123456789abcdef";

fn core_with(grant: CodeModeGrant) -> Arc<BrokerCore> {
    let registry = OperationRegistry::new();
    BrokerCore::new(grant, TOKEN.to_string(), "op-parent-test".to_string(), &registry)
        .expect("core")
}

fn grant() -> CodeModeGrant {
    CodeModeGrant::new(adversarial_document(), "sol", 7)
}

struct Client {
    core: Arc<BrokerCore>,
    seq: u64,
    revision: String,
}

impl Client {
    fn new(core: Arc<BrokerCore>) -> Self {
        Client { core, seq: 0, revision: String::new() }
    }
    fn raw(&mut self, func: &str, args: Value, revision: &str) -> Value {
        self.seq += 1;
        let envelope = json!({
            "v": 1, "seq": self.seq, "nonce": format!("nonce-{}", self.seq),
            "fn": func, "revision": revision, "args": args,
        });
        let body = serde_json::to_vec(&envelope).unwrap();
        let (_, value) = self.core.handle(Some(TOKEN), &body);
        value
    }
    fn call(&mut self, func: &str, args: Value) -> Value {
        let revision = self.revision.clone();
        self.raw(func, args, &revision)
    }
    fn discover(&mut self) -> Value {
        let value = self.call("discover", json!({}));
        assert_eq!(value["ok"], true, "discover: {value}");
        self.revision = value["result"]["revision"].as_str().unwrap().to_string();
        value
    }
    fn compare(&mut self, candidates: Value, goals: Value) -> Value {
        self.call(
            "compare",
            json!({"candidates": candidates, "goals": goals, "limit": 2, "images": 0}),
        )
    }
}

fn batch_args(heights: &[f32]) -> Value {
    let mut out = Vec::new();
    for h in heights {
        for yaw in [180, -180] {
            out.push(json!({"yaw_deg": yaw, "height_m": h}));
        }
    }
    Value::Array(out)
}

#[test]
fn discover_projects_only_the_granted_subset() {
    let core = core_with(grant());
    let mut client = Client::new(core.clone());
    let found = client.discover();
    let result = &found["result"];
    assert_eq!(result["project_id"], "orrery-compare-project");
    let typescript = result["typescript"].as_str().unwrap();
    assert!(typescript.contains("compare("), "{typescript}");
    assert!(typescript.contains("inspect("), "{typescript}");
    assert!(typescript.contains("submit("), "{typescript}");
    assert!(!typescript.contains("review("), "ungranted review must not project: {typescript}");
    // The shim carries the same four functions and nothing else powerful.
    let shim = guest_shim_ts();
    for name in ["discover", "compare", "inspect", "submit"] {
        assert!(shim.contains(name), "shim missing {name}");
    }
    for banned in ["child_process", "node:fs", "exec(", "publish("] {
        assert!(!shim.contains(banned), "shim must not offer {banned}");
    }
    let snapshot = core.snapshot();
    assert_eq!(snapshot.parent_operation_id, "op-parent-test");
    assert_eq!(snapshot.calls_by_fn["discover"], 1);
}

#[test]
fn first_success_batch_blocks_the_reserve_batch() {
    // AC8: six visits on first success; never a second batch.
    let core = core_with(grant());
    let mut client = Client::new(core.clone());
    client.discover();
    let batch = client.compare(batch_args(&[1.0, 1.3, 1.6]), json!(["clear-subject"]));
    assert_eq!(batch["ok"], true, "{batch}");
    let result = &batch["result"];
    assert_eq!(result["schema"], CODEMODE_COMPARE_SCHEMA);
    assert_eq!(result["status"], "review");
    assert_eq!(result["images"], 0);
    assert_eq!(result["variants_requested"], 6);
    assert_eq!(result["variants_evaluated"], 6);
    assert!(!result["picks"].as_array().unwrap().is_empty());
    let serialized = result.to_string();
    assert!(!serialized.contains("data:image"), "no image payloads cross");
    assert!(!serialized.contains("isolated_px"), "no pixel arrays cross");
    assert!(!serialized.contains("/var/"), "no host paths cross");

    let reserve = client.compare(batch_args(&[1.9]), json!(["clear-subject"]));
    assert_eq!(reserve["code"], SECOND_BATCH_NOT_ALLOWED, "{reserve}");
    let snapshot = core.snapshot();
    assert_eq!(snapshot.variants_used, 6, "six visits, no second batch");
    assert!(!snapshot.reserve_dispatched);
    assert_eq!(snapshot.first_batch_status.as_deref(), Some("review"));
}

#[test]
fn complete_no_match_allows_one_reserve_batch_then_quota_ends() {
    // AC7+AC9 core: no_match first batch (show-transit is not
    // satisfied at ±180° here), reserve batch under a changed
    // goal profile, shared eight-variant allowance, ninth
    // rejected; guest-supplied operation ids never mint quota.
    let core = core_with(grant());
    let mut client = Client::new(core.clone());
    client.discover();
    // A guest-invented parent id is an unknown field: rejected,
    // charged nothing, and the real parent budget is untouched.
    client.seq += 1;
    let sneaky = json!({
        "v": 1, "seq": client.seq, "nonce": "sneaky-1", "fn": "compare",
        "revision": client.revision, "operation_id": "op-fresh-quota",
        "args": {"candidates": batch_args(&[1.0]), "goals": ["clear-subject"], "limit": 2, "images": 0},
    });
    let (_, value) = core.handle(Some(TOKEN), &serde_json::to_vec(&sneaky).unwrap());
    assert_eq!(value["code"], UNKNOWN_FIELD, "{value}");
    assert_eq!(core.snapshot().variants_used, 0);

    let batch = client.compare(batch_args(&[1.0, 1.3, 1.6]), json!(["show-transit"]));
    assert_eq!(batch["ok"], true, "{batch}");
    assert_eq!(batch["result"]["status"], "no_match");
    assert_eq!(batch["result"]["budget"]["variants_used"], 6);

    // Profile change between batches (different goal): still the
    // same parent allowance.
    let reserve = client.compare(batch_args(&[1.9]), json!(["clear-subject"]));
    assert_eq!(reserve["ok"], true, "{reserve}");
    assert_eq!(reserve["result"]["budget"]["parent_operation_id"], "op-parent-test");
    assert_eq!(core.snapshot().variants_used, 8);
    assert!(core.snapshot().reserve_dispatched);

    // A second reserve request is refused by the reserve gate.
    let again_reserve = client.compare(batch_args(&[1.9]), json!(["clear-subject"]));
    assert_eq!(again_reserve["code"], SECOND_BATCH_NOT_ALLOWED, "{again_reserve}");
    // Ninth variant under any height/profile: the shared parent
    // allowance rejects it whole, nothing more charged (AC9).
    let ninth = client.compare(
        json!([{"yaw_deg": 180, "height_m": 1.0}]),
        json!(["show-transit", "clear-subject"]),
    );
    assert_eq!(ninth["code"], "operation_budget_exceeded", "{ninth}");
    assert_eq!(core.snapshot().variants_used, 8);
}

#[test]
fn partial_first_batch_never_unlocks_reserve() {
    // AC8: a partial result (subset of the first profile) is not
    // a completed first batch, whatever its status.
    let core = core_with(grant());
    let mut client = Client::new(core.clone());
    client.discover();
    let partial = client.compare(batch_args(&[1.0]), json!(["show-transit"]));
    assert_eq!(partial["result"]["status"], "no_match");
    let reserve = client.compare(batch_args(&[1.9]), json!(["show-transit"]));
    assert_eq!(reserve["code"], SECOND_BATCH_NOT_ALLOWED, "{reserve}");
    assert_eq!(core.snapshot().variants_used, 2);
    assert_eq!(core.snapshot().first_batch_status, None);
}

#[test]
fn incomplete_coverage_never_unlocks_reserve() {
    // AC8: a first batch whose candidates fail (here: advertised
    // yaws outside the compare policy) is incomplete — zero picks
    // certified, gaps named — and the reserve batch stays locked.
    let mut grant = grant();
    grant.yaws_deg = vec![9999, -9999];
    let core = core_with(grant);
    let mut client = Client::new(core.clone());
    client.discover();
    let candidates = json!([
        {"yaw_deg": 9999, "height_m": 1.0}, {"yaw_deg": -9999, "height_m": 1.0},
        {"yaw_deg": 9999, "height_m": 1.3}, {"yaw_deg": -9999, "height_m": 1.3},
        {"yaw_deg": 9999, "height_m": 1.6}, {"yaw_deg": -9999, "height_m": 1.6},
    ]);
    let batch = client.compare(candidates, json!(["clear-subject"]));
    assert_eq!(batch["ok"], true, "{batch}");
    assert_eq!(batch["result"]["status"], "incomplete", "{batch}");
    assert_eq!(batch["result"]["variants_evaluated"], 0);
    let reserve = client.compare(
        json!([{"yaw_deg": 9999, "height_m": 1.9}, {"yaw_deg": -9999, "height_m": 1.9}]),
        json!(["clear-subject"]),
    );
    assert_eq!(reserve["code"], SECOND_BATCH_NOT_ALLOWED, "{reserve}");
    assert_eq!(core.snapshot().variants_used, 6);
}

#[test]
fn replay_stale_and_wrong_generation_are_rejected() {
    let core = core_with(grant());
    let mut client = Client::new(core.clone());
    client.discover();
    // Replay: identical envelope bytes twice.
    client.seq += 1;
    let envelope = json!({
        "v": 1, "seq": client.seq, "nonce": "replay-me", "fn": "compare",
        "revision": client.revision,
        "args": {"candidates": batch_args(&[1.0]), "goals": ["clear-subject"], "limit": 2, "images": 0},
    });
    let body = serde_json::to_vec(&envelope).unwrap();
    let (_, first) = core.handle(Some(TOKEN), &body);
    assert_eq!(first["ok"], true, "{first}");
    let (_, second) = core.handle(Some(TOKEN), &body);
    assert_eq!(second["code"], REPLAY_DETECTED, "{second}");
    assert_eq!(core.snapshot().variants_used, 2, "replay must not charge twice");

    // Stale revision envelope.
    let stale = client.raw(
        "compare",
        json!({"candidates": batch_args(&[1.0]), "goals": ["clear-subject"], "limit": 2, "images": 0}),
        &"0".repeat(64),
    );
    assert_eq!(stale["code"], STALE_REVISION_CODEMODE, "{stale}");

    // Wrong generation token.
    client.seq += 1;
    let envelope = json!({
        "v": 1, "seq": client.seq, "nonce": "wrong-gen", "fn": "discover",
        "revision": client.revision, "args": {},
    });
    let (_, value) = core.handle(Some("not-the-token"), &serde_json::to_vec(&envelope).unwrap());
    assert_eq!(value["code"], STALE_GENERATION, "{value}");

    // Rotation: the pre-rotation revision goes stale immediately.
    let mut other = adversarial_document();
    other.name = "sai158-fixture-rotated".to_string();
    core.rotate_document(other);
    let stale = client.call(
        "compare",
        json!({"candidates": batch_args(&[1.0]), "goals": ["clear-subject"], "limit": 2, "images": 0}),
    );
    assert_eq!(stale["code"], STALE_REVISION_CODEMODE, "{stale}");
}

#[test]
fn missing_grant_unknown_function_and_persist_attempts() {
    let core = core_with(grant());
    let mut client = Client::new(core.clone());
    client.discover();
    assert_eq!(client.call("review", json!({}))["code"], MISSING_GRANT);
    assert_eq!(client.call("persist", json!({"path": "/tmp/x"}))["code"], UNKNOWN_FUNCTION);
    assert_eq!(client.call("shell", json!({"cmd": "id"}))["code"], UNKNOWN_FUNCTION);
    // A persist flag smuggled into compare args is an unknown field.
    let sneaky = client.call(
        "compare",
        json!({"candidates": batch_args(&[1.0]), "goals": ["clear-subject"], "limit": 2, "images": 0, "persist": true}),
    );
    assert_eq!(sneaky["code"], UNKNOWN_FIELD, "{sneaky}");
    assert_eq!(core.snapshot().variants_used, 0);
}

#[test]
fn fabricated_handles_and_verdict_claims_are_rejected() {
    let core = core_with(grant());
    let mut client = Client::new(core.clone());
    client.discover();
    let batch = client.compare(batch_args(&[1.0]), json!(["clear-subject"]));
    assert_eq!(batch["ok"], true);
    let real_ref = batch["result"]["attempts"][0]["candidates"][0]["ref"]
        .as_str()
        .unwrap()
        .to_string();

    let bogus_ref = real_ref.replace("yaw+180", "yaw+999");
    let bogus = client.call("inspect", json!({"ref": bogus_ref}));
    assert_eq!(bogus["code"], "foreign_detail_reference", "{bogus}");

    let inspected = client.call("inspect", json!({"ref": real_ref}));
    assert_eq!(inspected["ok"], true, "{inspected}");
    assert_eq!(inspected["result"]["candidate"]["id"], "yaw+180@h1");

    // Proposal citing a fabricated reference.
    let bad_submit = client.call(
        "submit",
        json!({"summary": "found it", "evidence_refs": ["sai-compare-detail/v1:yaw+180:deadbeef"]}),
    );
    assert_eq!(bad_submit["code"], FOREIGN_EVIDENCE, "{bad_submit}");

    // Proposal claiming a measured verdict: unknown field, rejected.
    let verdict = client.call(
        "submit",
        json!({"summary": "measured pass", "verdict": "measured", "evidence_refs": []}),
    );
    assert_eq!(verdict["code"], UNKNOWN_FIELD, "{verdict}");

    // Clean proposal with the real reference is accepted and stays
    // labelled guest-authored; the host snapshot keeps it separate
    // from measured status.
    let good = client.call(
        "submit",
        json!({"summary": "batch one clears at plus-minus 180", "evidence_refs": [real_ref], "chosen": "yaw+180@h1"}),
    );
    assert_eq!(good["ok"], true, "{good}");
    assert_eq!(good["result"]["provenance"], "guest_authored_unmeasured");
    let snapshot = core.snapshot();
    assert_eq!(snapshot.proposals.len(), 1);
    assert_eq!(snapshot.proposals[0].chosen.as_deref(), Some("yaw+180@h1"));
    assert_eq!(snapshot.images_returned, 0);
}

#[test]
fn cancellation_and_deadline_charge_nothing() {
    let core = core_with(grant());
    let mut client = Client::new(core.clone());
    client.discover();
    core.cancel();
    let cancelled = client.compare(batch_args(&[1.0]), json!(["clear-subject"]));
    assert_eq!(cancelled["code"], "operation_cancelled", "{cancelled}");
    assert_eq!(core.snapshot().variants_used, 0);
    assert!(core.snapshot().cancelled);

    let mut grant = grant();
    grant.time_budget = Duration::from_millis(1);
    let core = core_with(grant);
    std::thread::sleep(Duration::from_millis(10));
    let mut client = Client::new(core.clone());
    let late = client.call("discover", json!({}));
    assert_eq!(late["code"], "operation_deadline_exceeded", "{late}");
    assert_eq!(core.snapshot().variants_used, 0);
}

#[test]
fn projection_comes_from_the_same_grant_object() {
    let mut grant = grant();
    grant.operations = vec!["discover".into(), "submit".into()];
    let text = project_typescript_signatures(&grant);
    assert!(text.contains("discover("));
    assert!(text.contains("submit("));
    assert!(!text.contains("compare("), "ungranted compare must not project");
    assert!(!text.contains("inspect("));
    let _ = Goal::ClearSubject;
}
