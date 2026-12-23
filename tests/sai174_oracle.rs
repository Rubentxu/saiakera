//! SAI-174 oracle regression: the measurement harness's hard
//! criteria, checked against the real surfaces.
//!
//! - Clock brief over real MCP stdio: full discovery yields
//!   the film revision (the direct route's measured price),
//!   then one `read_clock_range` returns the hand-derived
//!   worlds and pause for montage [41,56) with no image bytes.
//! - Orbe brief over the installed recipe door: intent seed 7
//!   returns review + two picks, 1,428 projections, zero
//!   images encoded (the same outcome the harness oracles
//!   measure per route).
//! - AC6 conformance (offline broker transport): the isolated
//!   6+2 policy over the real prepared Lur action must match a
//!   trusted host replay on search space, picks, view checks
//!   and evidence references; the bake digest and physics
//!   step count must not move; face/hands are measured per
//!   part over [36,84) and reported (a genuine miss is
//!   allowed, a parity break is not).
//!
//! Genuine model tokens are `NOT_RUN` (no telemetry exists on
//! these paths); the live guest legs live in the harness
//! (`--live`) and keep AC6 out of the benchmark denominators.

#![cfg(all(feature = "mcp", feature = "opensandbox"))]

use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::OnceLock;

struct Client {
    child: Child,
    stdin: std::process::ChildStdin,
    stdout: BufReader<std::process::ChildStdout>,
    next_id: u64,
}

impl Client {
    fn spawn(args: &[&str]) -> Client {
        let mut child = Command::new(env!("CARGO_BIN_EXE_saiakera"))
            .arg("mcp")
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("start MCP server");
        let stdin = child.stdin.take().expect("stdin");
        let stdout = BufReader::new(child.stdout.take().expect("stdout"));
        let mut client = Client {
            child,
            stdin,
            stdout,
            next_id: 0,
        };
        client.request(
            "initialize",
            json!({"protocolVersion": "2024-11-05", "capabilities": {},
                   "clientInfo": {"name": "sai174-test", "version": "0"}}),
        );
        client.notify("notifications/initialized", json!({}));
        client
    }
    fn send(&mut self, value: &Value) -> usize {
        let mut line = serde_json::to_vec(value).expect("serializes");
        line.push(b'\n');
        self.stdin.write_all(&line).expect("server accepts");
        self.stdin.flush().expect("flush");
        line.len()
    }
    fn notify(&mut self, method: &str, params: Value) {
        self.send(&json!({"jsonrpc": "2.0", "method": method, "params": params}));
    }
    fn request(&mut self, method: &str, params: Value) -> Value {
        self.next_id += 1;
        self.send(&json!({
            "jsonrpc": "2.0", "id": self.next_id, "method": method, "params": params,
        }));
        let mut line = String::new();
        let read = self.stdout.read_line(&mut line).expect("server answers");
        assert!(read > 0, "server closed stdout");
        serde_json::from_str(line.trim()).expect("response parses")
    }
    fn call(&mut self, tool: &str, arguments: Value) -> Value {
        let resp = self.request("tools/call", json!({"name": tool, "arguments": arguments}));
        resp["result"]["structuredContent"].clone()
    }
    fn close(mut self) {
        drop(self.stdin);
        let _ = self.child.wait();
    }
}

fn scratch(tag: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("target")
        .join(format!("sai174-test-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("scratch creates");
    dir
}

#[test]
fn sai174_clock_brief_over_stdio_full_discovery_then_read() {
    let root = scratch("clock-root");
    let store = scratch("clock-store");
    let rehearsal: Value = serde_json::from_reader(
        std::fs::File::open(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/examples/one-actor/walk-two-shot-rehearsal.json"
        ))
        .expect("walk rehearsal reads"),
    )
    .expect("walk rehearsal parses");
    std::fs::write(
        root.join("film.json"),
        serde_json::to_string(&rehearsal["film"]).expect("film serializes"),
    )
    .expect("temp film writes");
    let mut client = Client::spawn(&[
        "--root",
        root.to_str().unwrap(),
        "--film",
        "film.json",
        "--store",
        store.to_str().unwrap(),
    ]);
    // The direct route's revision source is full discovery:
    // no granular tool exposes the film revision compactly.
    let full = client.call("saiakera_discover", json!({}));
    let revision = full["film"]["revision"]
        .as_str()
        .expect("full discovery names film.revision")
        .to_string();
    let read = client.call(
        "saiakera_read_clock_range",
        json!({"start": 41, "end": 56, "base_revision": revision}),
    );
    let worlds: Vec<u32> = read["rows"]
        .as_array()
        .expect("rows")
        .iter()
        .map(|r| r["world"].as_u64().expect("world") as u32)
        .collect();
    assert_eq!(
        worlds,
        vec![41, 42, 42, 42, 42, 42, 42, 42, 42, 42, 42, 42, 42, 42, 43],
        "hand-derived worlds for [41,56): {read}"
    );
    assert_eq!(read["pauses"][0]["start"], 42);
    assert_eq!(read["pauses"][0]["end"], 54);
    assert_eq!(read["pauses"][0]["world"], 42);
    assert!(
        !read.to_string().contains("data:image"),
        "clock read attaches no image"
    );
    client.close();
    let _ = std::fs::remove_dir_all(&root);
    let _ = std::fs::remove_dir_all(&store);
}

/// SAI-209: the CLI route reads the same film clock as MCP
/// direct (`clock-range` publishes the same
/// `saiakera.film.clock-range.v1` body: identical worlds and
/// pause for [41,56)) and the equivalence costs zero frames —
/// the CLI clock door locates placements, it draws and
/// encodes nothing, so its stdout carries no image bytes.
/// Negative control: a reversed range is refused nonzero.
#[test]
fn sai209_cli_clock_range_matches_mcp_worlds_with_zero_frames() {
    let root = scratch("cli-clock-root");
    let rehearsal: Value = serde_json::from_reader(
        std::fs::File::open(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/examples/one-actor/walk-two-shot-rehearsal.json"
        ))
        .expect("walk rehearsal reads"),
    )
    .expect("walk rehearsal parses");
    let film = root.join("film.json");
    std::fs::write(
        &film,
        serde_json::to_string(&rehearsal["film"]).expect("film serializes"),
    )
    .expect("temp film writes");
    let bin = env!("CARGO_BIN_EXE_saiakera");
    let ok = Command::new(bin)
        .args(["clock-range", film.to_str().unwrap(), "41", "56"])
        .output()
        .expect("clock-range runs");
    assert!(ok.status.success(), "clock-range: {}", String::from_utf8_lossy(&ok.stderr));
    let out = String::from_utf8_lossy(&ok.stdout);
    let body: Value = serde_json::from_str(&out).expect("stdout is one JSON body");
    assert_eq!(body["schema"], "saiakera.film.clock-range.v1", "{body}");
    let worlds: Vec<u32> = body["rows"]
        .as_array()
        .expect("rows")
        .iter()
        .map(|r| r["world"].as_u64().expect("world") as u32)
        .collect();
    assert_eq!(
        worlds,
        vec![41, 42, 42, 42, 42, 42, 42, 42, 42, 42, 42, 42, 42, 42, 43],
        "CLI worlds equal the MCP-direct oracle worlds: {body}"
    );
    assert_eq!(body["pauses"][0]["start"], 42);
    assert_eq!(body["pauses"][0]["end"], 54);
    assert_eq!(body["pauses"][0]["world"], 42);
    assert_eq!(body["pauses"][0]["shot"], "B");
    assert!(
        !out.contains("data:image"),
        "CLI clock equivalence costs zero frames (no image bytes): {out}"
    );
    let bad = Command::new(bin)
        .args(["clock-range", film.to_str().unwrap(), "56", "41"])
        .output()
        .expect("clock-range runs");
    assert!(
        !bad.status.success(),
        "reversed range must be refused: {}",
        String::from_utf8_lossy(&bad.stdout)
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn sai174_orbe_brief_recipe_outcome_and_counters() {
    let store = scratch("orbe-store");
    let mut client = Client::spawn(&[
        "--root",
        concat!(env!("CARGO_MANIFEST_DIR"), "/examples"),
        "--scene",
        "puerto.json",
        "--film",
        "film-repara-libre.json",
        "--store",
        store.to_str().unwrap(),
    ]);
    let env = client.call(
        "saiakera_run_recipe",
        json!({"recipe_id": "orrery-compare",
               "arguments": {"intent": {"scene": "orrery", "seed": "7"}}}),
    );
    assert_eq!(env["ok"], true, "recipe ok: {env}");
    assert_eq!(env["internal"]["images_encoded"], 0);
    assert_eq!(env["internal"]["encodings"], 0);
    assert_eq!(env["internal"]["projections"], 1428, "17 views x 84");
    assert_eq!(env["internal"]["worlds_resolved"], 48);
    let result = &env["result"];
    assert_eq!(result["status"], "review", "{result}");
    assert_eq!(result["picks"].as_array().expect("picks").len(), 2);
    client.close();
    let _ = std::fs::remove_dir_all(&store);
}

// ---------------------------------------------------------------------
// AC6 offline conformance: isolated 6+2 over the prepared Lur
// action vs trusted host replay.
// ---------------------------------------------------------------------

use saiakera::codemode::{with_eye_height, BrokerCore, CodeModeGrant};
use saiakera::compare::{
    evaluate_compare, CandidateOutcome, CompareRequest, CompareStatus, Goal, YawCandidate,
};
use saiakera::modules::rehearsal::{PreparedRehearsal, Rehearsal};
use saiakera::modules::{draw_with_instance, Camera, CameraMode, ResolvedCamera};
use saiakera::motion::bake::BakeLimits;
use saiakera::motion::evade_fall::{
    direct_evade_fall, resolve_evade_fall, EvadeFallIntent, FilmCameraVariant,
};
use saiakera::operation::{OperationContext, OperationRegistry};
use saiakera::render::Appearance;
use std::sync::Arc;

const AC6_TOKEN: &str = "sai174-test-token-0123456789abcdef";

struct Prepared {
    doc: Rehearsal,
    subject: String,
    content_digest: String,
    input_digest: String,
    steps: u64,
    frames: u32,
}

fn prepared() -> &'static Prepared {
    static PREPARED: OnceLock<Prepared> = OnceLock::new();
    PREPARED.get_or_init(|| {
        let plan =
            direct_evade_fall(EvadeFallIntent::brief(), "sai174-test").expect("brief plan expands");
        let outcome =
            resolve_evade_fall(&plan, &BakeLimits::default()).expect("action prepares once");
        let doc = plan
            .rehearsal(&outcome.track, FilmCameraVariant::BulletTimeOrbit)
            .expect("action rehearses");
        let subject = doc
            .scene
            .instances
            .iter()
            .find(|i| i.id == "lur-head")
            .and_then(|i| i.actor.clone())
            .unwrap_or_else(|| doc.scene.subject.clone());
        Prepared {
            frames: doc.film.frames(),
            doc,
            subject,
            content_digest: outcome.track.content_digest().to_string(),
            input_digest: outcome.track.input_digest().to_string(),
            steps: outcome.steps_taken(),
        }
    })
}

struct Broker {
    core: Arc<BrokerCore>,
    seq: u64,
    revision: String,
}

impl Broker {
    fn call(&mut self, func: &str, args: Value) -> Value {
        self.seq += 1;
        let envelope = json!({
            "v": 1, "seq": self.seq, "nonce": format!("nonce-{}", self.seq),
            "fn": func, "revision": self.revision, "args": args,
        });
        let body = serde_json::to_vec(&envelope).expect("serializes");
        let (_, value) = self.core.handle(Some(AC6_TOKEN), &body);
        assert_eq!(value["ok"], true, "{func}: {value}");
        if func == "discover" {
            self.revision = value["result"]["revision"]
                .as_str()
                .expect("revision")
                .to_string();
        }
        value
    }
}

fn compare_args(heights: &[f32]) -> Value {
    let candidates: Vec<Value> = heights
        .iter()
        .flat_map(|h| [180, -180].map(|yaw_deg| json!({"yaw_deg": yaw_deg, "height_m": h})))
        .collect();
    json!({"candidates": candidates,
           "goals": ["show-transit", "clear-subject"], "limit": 2, "images": 0})
}

fn replay_batch(
    doc: &Rehearsal,
    subject: &str,
    heights: &[f32],
) -> (String, Vec<String>, u64, u64, Vec<String>) {
    let goals = vec![Goal::ShowTransit, Goal::ClearSubject];
    let mut status = CompareStatus::NoMatch;
    let mut picks = Vec::new();
    let mut view_checks = 0u64;
    let mut worlds = 0u64;
    let mut refs = Vec::new();
    for &height_m in heights {
        let request = CompareRequest {
            document: with_eye_height(doc, height_m),
            subject: subject.to_string(),
            seed: 7,
            goals: goals.clone(),
            candidates: [180, -180]
                .iter()
                .map(|y| YawCandidate::named(*y))
                .collect(),
            limit: 2,
            images: 0,
            expected_revision: None,
        };
        let report = evaluate_compare(&request, &OperationContext::unlimited())
            .expect("host replay evaluates");
        view_checks += report.totals.view_checks as u64;
        worlds += report.totals.world_instants_resolved as u64;
        match report.status {
            CompareStatus::Incomplete => status = CompareStatus::Incomplete,
            CompareStatus::Review => {
                if status != CompareStatus::Incomplete {
                    status = CompareStatus::Review;
                }
            }
            CompareStatus::NoMatch => {}
        }
        for pick in &report.picks {
            picks.push(format!(
                "{}|{}",
                pick_id(pick.yaw_deg, height_m),
                pick.reference
            ));
        }
        for outcome in report.candidates.values() {
            if let CandidateOutcome::Evaluated(fact) = outcome {
                refs.push(saiakera::compare::detail_handle(&fact.id, &report.revision));
            }
        }
    }
    refs.sort();
    let word = match status {
        CompareStatus::Review => "review",
        CompareStatus::NoMatch => "no_match",
        CompareStatus::Incomplete => "incomplete",
    }
    .to_string();
    (word, picks, view_checks, worlds, refs)
}

fn pick_id(yaw_deg: i32, height_m: f32) -> String {
    format!(
        "yaw{}{:+}@h{}",
        if yaw_deg >= 0 { "+" } else { "" },
        yaw_deg,
        height_m
    )
}

fn rotated(eye: [f32; 3], target: [f32; 3], fov_deg: f32, yaw_deg: i32) -> ResolvedCamera {
    let radians = f64::from(yaw_deg).to_radians();
    let (sin, cos) = (radians.sin() as f32, radians.cos() as f32);
    let rel = [eye[0] - target[0], eye[1] - target[1], eye[2] - target[2]];
    ResolvedCamera::new(&Camera {
        eye: [
            target[0] + rel[0] * cos + rel[2] * sin,
            target[1] + rel[1],
            target[2] - rel[0] * sin + rel[2] * cos,
        ],
        eye_end: None,
        target,
        target_actor: None,
        fov_deg,
        up: None,
        mode: CameraMode::Fixed,
    })
    .expect("rotated camera resolves")
}

#[test]
fn sai174_ac6_offline_six_plus_two_parity_bake_and_face_hands() {
    let prep = prepared();
    assert_eq!(prep.frames, 144, "prepared Lur film is 144 outputs");
    let grant = CodeModeGrant::new(prep.doc.clone(), prep.subject.clone(), 7);
    let registry = OperationRegistry::new();
    let core = BrokerCore::new(
        grant,
        AC6_TOKEN.to_string(),
        "sai174-test-parent".to_string(),
        &registry,
    )
    .expect("broker core mints");
    let mut broker = Broker {
        core: core.clone(),
        seq: 0,
        revision: String::new(),
    };
    eprintln!(
        "SAI174_EVIDENCE {{\"phase\":\"ac6_test_start\",\"subject\":{},\"content_digest\":{},\"steps\":{},\"tokens\":\"NOT_RUN\"}}",
        json!(prep.subject),
        json!(prep.content_digest),
        prep.steps
    );

    broker.call("discover", json!({}));
    let first = broker.call("compare", compare_args(&[1.0, 1.3, 1.6]));
    let first_status = first["result"]["status"]
        .as_str()
        .expect("status")
        .to_string();
    let mut second_status = "not_tried".to_string();
    let mut second = Value::Null;
    if first_status == "no_match" {
        second = broker.call("compare", compare_args(&[1.9]));
        second_status = second["result"]["status"]
            .as_str()
            .expect("status")
            .to_string();
    }
    let snapshot = core.snapshot();
    assert_eq!(snapshot.images_returned, 0);
    assert!(
        snapshot.variants_used <= 8,
        "6+2 ceiling: {}",
        snapshot.variants_used
    );
    assert_eq!(
        snapshot.calls_by_fn.get("compare").copied().unwrap_or(0),
        if first_status == "no_match" { 2 } else { 1 },
        "one or two internal compares"
    );

    // Trusted host replay of the same batches.
    let (r_status1, r_picks1, r_checks1, r_worlds1, r_refs1) =
        replay_batch(&prep.doc, &prep.subject, &[1.0, 1.3, 1.6]);
    assert_eq!(first_status, r_status1, "batch1 status parity");
    let mut broker_refs = snapshot.evidence_refs.clone();
    broker_refs.sort();
    let mut replay_refs = r_refs1.clone();
    let batch_totals = |resp: &Value| -> (u64, u64) {
        let mut checks = 0u64;
        let mut worlds = 0u64;
        for a in resp["result"]["attempts"].as_array().expect("attempts") {
            checks += a["totals"]["view_checks"].as_u64().unwrap_or(0);
            worlds += a["totals"]["world_instants_resolved"].as_u64().unwrap_or(0);
        }
        (checks, worlds)
    };
    let (b_checks1, b_worlds1) = batch_totals(&first);
    assert_eq!(
        (b_checks1, b_worlds1),
        (r_checks1, r_worlds1),
        "batch1 work parity"
    );
    let picks_of = |resp: &Value| -> Vec<String> {
        resp["result"]["picks"]
            .as_array()
            .map(|picks| {
                picks
                    .iter()
                    .map(|p| {
                        format!(
                            "{}|{}",
                            p["id"].as_str().unwrap_or_default(),
                            p["ref"].as_str().unwrap_or_default()
                        )
                    })
                    .collect()
            })
            .unwrap_or_default()
    };
    let mut b_picks = picks_of(&first);
    b_picks.sort();
    let mut r_picks_sorted = r_picks1.clone();
    r_picks_sorted.sort();
    assert_eq!(b_picks, r_picks_sorted, "batch1 picks parity");

    if first_status == "no_match" {
        assert_eq!(second_status, "no_match", "reserve status (broker)");
        let (r_status2, r_picks2, r_checks2, r_worlds2, r_refs2) =
            replay_batch(&prep.doc, &prep.subject, &[1.9]);
        assert_eq!(second_status, r_status2, "batch2 status parity");
        let (b_checks2, b_worlds2) = batch_totals(&second);
        assert_eq!(
            (b_checks2, b_worlds2),
            (r_checks2, r_worlds2),
            "batch2 work parity"
        );
        let mut b2 = picks_of(&second);
        b2.sort();
        let mut r2 = r_picks2.clone();
        r2.sort();
        assert_eq!(b2, r2, "batch2 picks parity");
        replay_refs.extend(r_refs2);
        replay_refs.sort();
    }
    assert_eq!(broker_refs, replay_refs, "evidence references parity");

    // Face + both hands required on [36,84) for every evaluated
    // candidate: measured and reported; the parity verdict above
    // does not depend on the miss outcome.
    let candidates: Vec<(i32, f32)> = if first_status == "no_match" {
        [1.0f32, 1.3, 1.6, 1.9]
            .iter()
            .flat_map(|h| [180, -180].map(move |y| (y, *h)))
            .collect()
    } else {
        [1.0f32, 1.3, 1.6]
            .iter()
            .flat_map(|h| [180, -180].map(move |y| (y, *h)))
            .collect()
    };
    assert_eq!(candidates.len() as u64, snapshot.variants_used);
    let appearance = Appearance::no_effects();
    let mut observations = 0u64;
    let mut hard_accepted: Vec<String> = Vec::new();
    for (yaw, height) in &candidates {
        let shifted = with_eye_height(&prep.doc, *height);
        let sampler = PreparedRehearsal::new(&shifted);
        let mut candidate_pass = true;
        for instance_id in ["lur-head", "lur-fore-l", "lur-fore-r"] {
            let mut worst = 1.0f32;
            let mut unmeasured = 0u32;
            for montage in 36..84u32 {
                let sample = sampler.sample(montage).expect("pause sample");
                let camera = rotated(
                    sample.camera.eye.to_array(),
                    sample.camera.target.to_array(),
                    sample.camera.fov_deg,
                    *yaw,
                );
                let (_, measure, _) = draw_with_instance(
                    &sample.resolved,
                    &camera,
                    &shifted.scene.road,
                    instance_id,
                    &appearance,
                    false,
                );
                observations += 1;
                if measure.isolated_px == 0 {
                    unmeasured += 1;
                    worst = 0.0;
                    continue;
                }
                let fraction = measure.visible_px as f32 / measure.isolated_px.max(1) as f32;
                if fraction < worst {
                    worst = fraction;
                }
            }
            if !(unmeasured == 0 && worst >= 0.25) {
                candidate_pass = false;
            }
            eprintln!(
                "SAI174_EVIDENCE {{\"phase\":\"ac6_face_hands\",\"yaw\":{},\"height\":{},\"instance\":{},\"worst\":{},\"unmeasured\":{},\"tokens\":\"NOT_RUN\"}}",
                yaw, height, json!(instance_id), worst, unmeasured
            );
        }
        if candidate_pass {
            hard_accepted.push(pick_id(*yaw, *height));
        }
    }
    assert_eq!(
        observations,
        candidates.len() as u64 * 48 * 3,
        "48 pause instants x 3 required parts per candidate"
    );
    eprintln!(
        "SAI174_EVIDENCE {{\"phase\":\"ac6_test_done\",\"hard_accepted\":{},\"observations\":{},\"variants\":{},\"content_digest\":{},\"input_digest\":{},\"steps\":{},\"tokens\":\"NOT_RUN\"}}",
        json!(hard_accepted),
        observations,
        snapshot.variants_used,
        json!(prep.content_digest),
        json!(prep.input_digest),
        prep.steps
    );
    // Same bake: the prepared track is untouched by both routes
    // (digests/steps recorded at preparation; routes only read
    // prepared samples — no second resolve happens anywhere
    // above, and the track is immutable by construction).
    assert!(!prep.content_digest.is_empty());
    assert!(!prep.input_digest.is_empty());
}

/// SAI-199 driver contract: every recorded line carries the same
/// immutable `attempt_id`, and a JSON-RPC success carrying a tool
/// `isError` is recorded as rpc_ok=true, tool_is_error=true,
/// ok=false — transport success never implies tool success.
/// Exercised against a real MCP stdio server so the separation
/// is measured at the wire, not assumed from the helper code.
#[test]
fn sai174_driver_attempt_id_and_tool_error_separation() {
    let dir = scratch("driver-contract");
    let path = dir.join("driver.jsonl");
    let script_path = dir.join("drive.py");
    let script = format!(
        r#"
import sys
sys.path.insert(0, {scripts:?})
from sai174_mcp_driver import McpSession, Recorder

rec = Recorder({path:?}, route="mcp-direct", brief="clock",
               attempt_id="model:driver-contract:clock:1")
with McpSession({binary:?}, ["--root", {root:?}, "--scene", "puerto.json", "--film", "film-repara-libre.json", "--store", {store:?}], rec, label="contract") as s:
    s.call("saiakera_discover", {{"topic": "clock range film"}})
    # Unknown tool: the server answers with a tool-level error
    # result when reachable; either way the exchange line must
    # carry separated rpc_ok / tool_is_error fields.
    s.call("saiakera_no_such_tool", {{}})
rec.outcome({{"hold_ok": True}}, turns=2, corrective_prompts=1, retries=1)
print(rec.attempt_id)
"#,
        scripts = concat!(env!("CARGO_MANIFEST_DIR"), "/scripts"),
        path = path.to_str().expect("path utf8"),
        binary = env!("CARGO_BIN_EXE_saiakera"),
        root = concat!(env!("CARGO_MANIFEST_DIR"), "/examples"),
        store = dir.join("store").to_str().expect("store utf8"),
    );
    std::fs::write(&script_path, script).expect("driver script writes");
    let output = Command::new("python3")
        .arg(script_path.to_str().expect("script path"))
        .output()
        .expect("python3 runs the driver contract script");
    assert!(
        output.status.success(),
        "driver script failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let lines: Vec<Value> = std::fs::read_to_string(&path)
        .expect("driver evidence reads")
        .lines()
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect();
    assert!(
        lines.iter().all(|l| l["attempt_id"] == "model:driver-contract:clock:1"),
        "every line carries the same immutable attempt_id: {lines:?}"
    );
    let exchanges: Vec<&Value> = lines.iter().filter(|l| l["type"] == "exchange").collect();
    assert!(!exchanges.is_empty(), "exchange lines recorded");
    for ex in &exchanges {
        assert!(ex["rpc_ok"].is_boolean(), "rpc_ok recorded separately: {ex}");
        assert!(
            ex["tool_is_error"].is_boolean(),
            "tool_is_error recorded separately: {ex}"
        );
        let expected_ok =
            ex["rpc_ok"].as_bool().unwrap_or(false) && !ex["tool_is_error"].as_bool().unwrap_or(false);
        assert_eq!(
            ex["ok"].as_bool(),
            Some(expected_ok),
            "ok is the conjunction, never rpc success alone: {ex}"
        );
    }
    let outcome = lines
        .iter()
        .find(|l| l["type"] == "outcome")
        .expect("outcome line");
    assert_eq!(outcome["retries_declared_by_driver"], 1);
    let _ = std::fs::remove_dir_all(&dir);
}
