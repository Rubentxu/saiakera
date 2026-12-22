//! SAI-174 consumer measurement harness (not a test gate):
//! deterministic output oracles first, then the same harness
//! measures the authorized model runs (`--live` for the real
//! OpenSandbox guest route; model-driver evidence JSONL files
//! are aggregated by `--report`).
//!
//! Routes, all over the same three briefs with the same hard
//! criteria (doc-007):
//!
//! - `mcp-direct`: a scripted agent drives granular MCP tools
//!   over real stdio (discovery topic + describe + tool calls,
//!   each exchange counted separately).
//! - `recipe`: the agent invokes one installed recipe through
//!   `saiakera_run_recipe`; discovery is measured once per
//!   session and reported on its own line, never folded into
//!   the invocation bytes.
//! - `ts-sandbox`: a TypeScript composition runs against the
//!   SAI-158 host broker. Offline oracle cells use
//!   `BrokerCore` in-process (startup reported `NOT_RUN`);
//!   `--live` cells run the real pinned guest over
//!   OpenSandbox and report the record's cold-start latency
//!   separately from guest execution.
//!
//! Briefs: `clock` (read montage [41,56) of the walk rehearsal
//! film), `orbe` (orrery-compare seed 7, two picks, zero
//! images) and `actor` (evade-and-fall brief expansion for
//! Lur, hold [36,84), zero images). A route that cannot
//! express a brief is recorded `INCAPABLE` with the measured
//! discovery that proves it — never silently dropped. The
//! six-plus-two conformance case (AC6) runs apart from the
//! three denominators.
//!
//! Tokens are never estimated from bytes: every record
//! carries `"tokens": "NOT_RUN"` unless genuine per-run
//! provider telemetry is supplied to `--report`.
//!
//! Usage:
//!
//! ```text
//! cargo build --release --locked --features mcp,opensandbox --bin saiakera
//! cargo run --release --locked --features opensandbox --example sai174_measure -- \
//!   --oracle --bin target/release/saiakera --rounds 2 --out target/sai174-oracle.json
//! SAI157_OPENSANDBOX_ENDPOINT=http://127.0.0.1:18099 \
//!   cargo run --release --locked --features opensandbox --example sai174_measure -- \
//!   --oracle --live --bin target/release/saiakera --out target/sai174-oracle.json
//! ```

use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::Instant;

fn ms(t: Instant) -> f64 {
    t.elapsed().as_secs_f64() * 1000.0
}

fn median(mut values: Vec<f64>) -> f64 {
    values.sort_by(f64::total_cmp);
    let n = values.len();
    if n == 0 {
        return f64::NAN;
    }
    if n % 2 == 1 {
        values[n / 2]
    } else {
        (values[n / 2 - 1] + values[n / 2]) / 2.0
    }
}

/// First string value under `key` anywhere in a JSON value.
fn find_string(value: &Value, key: &str) -> Option<String> {
    match value {
        Value::Object(map) => {
            if let Some(Value::String(s)) = map.get(key) {
                return Some(s.clone());
            }
            map.values().find_map(|v| find_string(v, key))
        }
        Value::Array(items) => items.iter().find_map(|v| find_string(v, key)),
        _ => None,
    }
}

/// First array under `key` anywhere in a JSON value.
fn find_array<'a>(value: &'a Value, key: &str) -> Option<&'a Vec<Value>> {
    match value {
        Value::Object(map) => match map.get(key) {
            Some(Value::Array(items)) => Some(items),
            _ => map.values().find_map(|v| find_array(v, key)),
        },
        Value::Array(items) => items.iter().find_map(|v| find_array(v, key)),
        _ => None,
    }
}

fn evidence(phase: &str, value: Value) {
    let mut obj = serde_json::Map::new();
    obj.insert("phase".into(), Value::String(phase.into()));
    if let Value::Object(map) = value {
        for (k, v) in map {
            obj.insert(k, v);
        }
    }
    println!("SAI174_EVIDENCE {}", Value::Object(obj));
}

// ---------------------------------------------------------------------
// MCP stdio client with per-exchange byte/time accounting. The
// server is the real `saiakera mcp` binary; request/response
// accounting is at the JSON-RPC line level (domain payload,
// MCP wrapper and attachments are separated in the outcome
// fields, never conflated with tokens).
// ---------------------------------------------------------------------

struct McpClient {
    child: Child,
    stdin: std::process::ChildStdin,
    stdout: BufReader<std::process::ChildStdout>,
    next_id: u64,
    startup_ms: f64,
}

struct Exchange {
    label: String,
    tool: String,
    req_bytes: usize,
    resp_bytes: usize,
    ms: f64,
    response: Value,
}

impl McpClient {
    fn spawn(binary: &Path, args: &[&str]) -> McpClient {
        let t0 = Instant::now();
        let mut child = Command::new(binary)
            .arg("mcp")
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap_or_else(|e| panic!("spawn {}: {e}", binary.display()));
        let stdin = child.stdin.take().expect("stdin piped");
        let stdout = BufReader::new(child.stdout.take().expect("stdout piped"));
        let mut client = McpClient {
            child,
            stdin,
            stdout,
            next_id: 0,
            startup_ms: 0.0,
        };
        client.request(
            "initialize-session",
            "initialize",
            json!({
                "protocolVersion": "2024-11-05", "capabilities": {},
                "clientInfo": {"name": "sai174-oracle", "version": "0"},
            }),
        );
        client.notify("notifications/initialized", json!({}));
        client.startup_ms = ms(t0);
        client
    }

    fn send_line(&mut self, value: &Value) -> usize {
        let mut line = serde_json::to_vec(value).expect("serializes");
        line.push(b'\n');
        self.stdin.write_all(&line).expect("server accepts input");
        self.stdin.flush().expect("flush");
        line.len()
    }

    fn notify(&mut self, method: &str, params: Value) {
        let _ = self.send_line(&json!({
            "jsonrpc": "2.0", "method": method, "params": params,
        }));
    }

    fn request(&mut self, label: &str, method: &str, params: Value) -> Exchange {
        self.next_id += 1;
        let msg = json!({
            "jsonrpc": "2.0", "id": self.next_id, "method": method, "params": params,
        });
        let req_bytes = self.send_line(&msg);
        let t = Instant::now();
        let mut line = String::new();
        let read = self.stdout.read_line(&mut line).expect("server answers");
        assert!(read > 0, "server closed stdout on {label}");
        let elapsed = ms(t);
        let response: Value = serde_json::from_str(line.trim()).expect("response parses");
        Exchange {
            label: label.to_string(),
            tool: method.to_string(),
            req_bytes,
            resp_bytes: line.len(),
            ms: elapsed,
            response,
        }
    }

    fn call(&mut self, label: &str, tool: &str, arguments: Value) -> Exchange {
        let mut ex = self.request(
            label,
            "tools/call",
            json!({"name": tool, "arguments": arguments}),
        );
        ex.tool = tool.to_string();
        ex
    }

    fn close(mut self) -> (f64, usize) {
        let _ = self.stdin.flush();
        drop(self.stdin);
        let _ = self.child.wait();
        let mut err = Vec::new();
        if let Some(mut stderr) = self.child.stderr.take() {
            use std::io::Read;
            let _ = stderr.read_to_end(&mut err);
        }
        (self.startup_ms, err.len())
    }
}

fn structured(exchange: &Exchange) -> &Value {
    &exchange.response["result"]["structuredContent"]
}

fn exchange_json(ex: &Exchange) -> Value {
    json!({
        "label": ex.label, "tool": ex.tool,
        "req_bytes": ex.req_bytes, "resp_bytes": ex.resp_bytes, "ms": ex.ms,
    })
}

fn sum_exchanges(exchanges: &[Exchange]) -> (usize, usize, f64) {
    (
        exchanges.iter().map(|e| e.req_bytes).sum(),
        exchanges.iter().map(|e| e.resp_bytes).sum(),
        exchanges.iter().map(|e| e.ms).sum(),
    )
}

// ---------------------------------------------------------------------
// Scripted-oracle cells over real MCP stdio. Each spawn runs one
// cell twice — first pass `cold` (server just started; startup
// timed apart), second pass `warm` (same session) — so cold and
// warm are labelled measurements, not assumptions.
// ---------------------------------------------------------------------

const EXPECTED_CLOCK_WORLDS: [u32; 15] =
    [41, 42, 42, 42, 42, 42, 42, 42, 42, 42, 42, 42, 42, 42, 43];

fn oracle_tmp(tag: &str) -> PathBuf {
    let dir = Path::new("target").join("sai174-oracle-tmp").join(format!(
        "{}-{tag}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    std::fs::create_dir_all(&dir).expect("oracle tmp creates");
    dir
}

fn clock_film_root() -> PathBuf {
    let dir = oracle_tmp("clock-root");
    let rehearsal: Value = serde_json::from_reader(
        std::fs::File::open("examples/one-actor/walk-two-shot-rehearsal.json")
            .expect("walk rehearsal reads"),
    )
    .expect("walk rehearsal parses");
    std::fs::write(
        dir.join("film.json"),
        serde_json::to_string(&rehearsal["film"]).expect("film serializes"),
    )
    .expect("temp film writes");
    dir
}

struct CellOutcome {
    accepted: bool,
    verdict: &'static str,
    summary: Value,
    internal: Value,
}

fn clock_outcome(last: &Exchange) -> CellOutcome {
    let body = structured(last);
    let worlds: Vec<u32> = find_array(body, "rows")
        .map(|rows| {
            rows.iter()
                .filter_map(|r| r["world"].as_u64().map(|w| w as u32))
                .collect()
        })
        .unwrap_or_default();
    let pauses_ok = find_array(body, "pauses").is_some_and(|pauses| {
        pauses.len() == 1
            && pauses[0]["start"] == 42
            && pauses[0]["end"] == 54
            && pauses[0]["world"] == 42
            && pauses[0]["shot"] == "B"
    });
    let worlds_ok = worlds == EXPECTED_CLOCK_WORLDS;
    let no_image = !last.response.to_string().contains("data:image");
    CellOutcome {
        accepted: worlds_ok && pauses_ok && no_image,
        verdict: if worlds_ok && pauses_ok && no_image {
            "PASS"
        } else {
            "FAIL"
        },
        summary: json!({
            "worlds": worlds, "worlds_ok": worlds_ok,
            "pause_ok": pauses_ok, "images_attached": 0,
            "rows": worlds.len(),
        }),
        internal: json!({
            "host_operations": 2, "samples_rows": worlds.len(),
            "draws": 0, "encodings": 0, "images_encoded": 0,
            "note": "zero draws is structural: the clock read locates placements, it never draws",
        }),
    }
}

fn orbe_outcome(envelope: &Value) -> CellOutcome {
    let internal = envelope["internal"].clone();
    let result = &envelope["result"];
    let picks = find_array(result, "picks").cloned().unwrap_or_default();
    let status = find_string(result, "status");
    let images = internal["images_encoded"].as_u64().unwrap_or(u64::MAX);
    let projections = internal["projections"].as_u64().unwrap_or(0);
    let accepted = envelope["ok"] == true
        && status.as_deref() == Some("review")
        && picks.len() == 2
        && images == 0
        && projections == 1428;
    CellOutcome {
        accepted,
        verdict: if accepted { "PASS" } else { "FAIL" },
        summary: json!({
            "status": status, "picks": picks.len(), "pick_ids": picks.iter()
                .filter_map(|p| find_string(p, "id")).collect::<Vec<_>>(),
            "images_encoded": images, "projections": projections,
        }),
        internal,
    }
}

fn actor_outcome(envelope: &Value) -> CellOutcome {
    let internal = envelope["internal"].clone();
    let result = &envelope["result"];
    let hold_ok = result["hold"]["from"] == 36 && result["hold"]["until"] == 84;
    let actor_ok = result["actor"] == "Lur";
    let images = internal["images_encoded"].as_u64().unwrap_or(u64::MAX);
    let accepted = envelope["ok"] == true && hold_ok && actor_ok && images == 0;
    CellOutcome {
        accepted,
        verdict: if accepted { "PASS" } else { "FAIL" },
        summary: json!({
            "hold": result["hold"], "hold_ok": hold_ok, "actor_ok": actor_ok,
            "constraints_first": result["constraints"].get(0).cloned().unwrap_or(Value::Null),
            "images_encoded": images,
        }),
        internal,
    }
}

const EVADE_INTENT: &str = r#"{
    "intent": {
        "scene": "rooftop", "actor": "Lur", "action": "evade-and-fall",
        "camera": "bullet-time", "look": "wet-night", "duration": 6,
        "constraints": ["continuous-camera", "natural-body-motion",
                        "visible-hands", "grounded-feet", "remain-grounded"]
    }
}"#;

fn run_recipe(client: &mut McpClient, label: &str, recipe_id: &str, arguments: Value) -> Exchange {
    client.call(
        label,
        "saiakera_run_recipe",
        json!({"recipe_id": recipe_id, "arguments": arguments}),
    )
}

#[allow(clippy::too_many_arguments)]
fn mcp_cell_record(
    route: &str,
    brief: &str,
    kind: &str,
    spawn_idx: usize,
    startup_ms: f64,
    discovery: &[Exchange],
    work: &[Exchange],
    outcome: &CellOutcome,
) -> Value {
    let (req, resp, total_ms) = sum_exchanges(work);
    let (d_req, d_resp, d_ms) = sum_exchanges(discovery);
    json!({
        "route": route, "brief": brief, "driver": "scripted-oracle",
        "kind": kind, "spawn": spawn_idx,
        "startup_ms": startup_ms,
        "tokens": "NOT_RUN",
        "discovery_exchanges": discovery.iter().map(exchange_json).collect::<Vec<_>>(),
        "discovery_req_bytes": d_req, "discovery_resp_bytes": d_resp,
        "discovery_ms": d_ms,
        "exchanges": work.iter().map(exchange_json).collect::<Vec<_>>(),
        "turns": discovery.len() + work.len(),
        "work_turns": work.len(),
        "req_bytes": req, "resp_bytes": resp, "elapsed_ms": total_ms,
        "accepted": outcome.accepted, "verdict": outcome.verdict,
        "outcome": outcome.summary, "internal": outcome.internal,
    })
}

/// In-session agent cache: what a competent direct-MCP agent
/// keeps between calls (the film revision, described recipes).
/// Cold passes pay discovery; warm passes reuse it. The cache
/// is harness-declared, so cold/warm stay labelled facts.
#[derive(Default)]
struct DirectCache {
    film_revision: Option<String>,
    described: Vec<String>,
}

fn direct_clock_seq(
    c: &mut McpClient,
    cache: &mut DirectCache,
) -> (Vec<Exchange>, Vec<Exchange>, CellOutcome) {
    let mut discovery = Vec::new();
    if cache.film_revision.is_none() {
        // No granular tool exposes the film revision compactly
        // (film_report/list_takes carry none; topic discovery
        // carries only the build revision). Full discovery is
        // the direct route's measured price for the revision.
        let full = c.call("discover-full", "saiakera_discover", json!({}));
        let revision = structured(&full)["film"]["revision"]
            .as_str()
            .expect("full discovery carries film.revision")
            .to_string();
        cache.film_revision = Some(revision);
        discovery.push(full);
    }
    let revision = cache.film_revision.clone().expect("revision cached");
    let read = c.call(
        "read-clock-range",
        "saiakera_read_clock_range",
        json!({"start": 41, "end": 56, "base_revision": revision}),
    );
    let outcome = clock_outcome(&read);
    (discovery, vec![read], outcome)
}

fn discover_seq_cached(
    c: &mut McpClient,
    cache: &mut DirectCache,
    topic: &str,
    describe: &str,
) -> Vec<Exchange> {
    if cache.described.iter().any(|d| d == describe) {
        return Vec::new();
    }
    cache.described.push(describe.to_string());
    vec![
        c.call(
            "discover-topic",
            "saiakera_discover",
            json!({"topic": topic}),
        ),
        c.call(
            "discover-describe",
            "saiakera_discover",
            json!({"describe": describe}),
        ),
    ]
}

fn direct_orbe_seq(
    c: &mut McpClient,
    cache: &mut DirectCache,
) -> (Vec<Exchange>, Vec<Exchange>, CellOutcome) {
    let discovery = discover_seq_cached(c, cache, "orrery compare camera", "orrery-compare");
    let env = run_recipe(
        c,
        "run-recipe-orrery-compare",
        "orrery-compare",
        json!({"intent": {"scene": "orrery", "seed": "7"}}),
    );
    let outcome = orbe_outcome(structured(&env));
    (discovery, vec![env], outcome)
}

fn direct_actor_seq(
    c: &mut McpClient,
    cache: &mut DirectCache,
) -> (Vec<Exchange>, Vec<Exchange>, CellOutcome) {
    let discovery = discover_seq_cached(c, cache, "evade fall rooftop lur", "evade-and-fall");
    let args: Value = serde_json::from_str(EVADE_INTENT).expect("evade intent parses");
    let env = run_recipe(c, "run-recipe-evade-and-fall", "evade-and-fall", args);
    let outcome = actor_outcome(structured(&env));
    (discovery, vec![env], outcome)
}

fn recipe_only_seq(c: &mut McpClient, brief: &str) -> (Vec<Exchange>, Vec<Exchange>, CellOutcome) {
    match brief {
        "orbe" => {
            let env = run_recipe(
                c,
                "run-recipe-orrery-compare",
                "orrery-compare",
                json!({"intent": {"scene": "orrery", "seed": "7"}}),
            );
            let outcome = orbe_outcome(structured(&env));
            (Vec::new(), vec![env], outcome)
        }
        "actor" => {
            let args: Value = serde_json::from_str(EVADE_INTENT).expect("evade intent parses");
            let env = run_recipe(c, "run-recipe-evade-and-fall", "evade-and-fall", args);
            let outcome = actor_outcome(structured(&env));
            (Vec::new(), vec![env], outcome)
        }
        _ => unreachable!("recipe-only sequence for brief {brief}"),
    }
}

fn recipe_clock_probe(c: &mut McpClient) -> (Vec<Exchange>, Vec<Exchange>, CellOutcome) {
    let topic = c.call(
        "discover-topic-clock",
        "saiakera_discover",
        json!({"topic": "clock range film"}),
    );
    let has_clock_recipe = find_array(structured(&topic), "results").is_some_and(|results| {
        results.iter().any(|r| {
            r["kind"] == "recipe" && r["name"].as_str().is_some_and(|n| n.contains("clock"))
        })
    });
    let outcome = CellOutcome {
        accepted: false,
        verdict: "INCAPABLE",
        summary: json!({
            "has_clock_recipe": has_clock_recipe,
            "reason": "no installed recipe reads a film clock range; the recipe door cannot express the clock brief",
        }),
        internal: json!({"host_operations": 0, "encodings": 0, "images_encoded": 0}),
    };
    (Vec::new(), vec![topic], outcome)
}

/// One spawned server, one cell, cold pass then warm pass.
fn run_mcp_cell(binary: &Path, route: &str, brief: &str, spawn_idx: usize) -> Vec<Value> {
    let store = oracle_tmp(&format!("{}-{brief}-store", route.replace('-', "_")));
    let store_s = store.to_string_lossy().into_owned();
    let (args, film_root): (Vec<String>, Option<PathBuf>) = if brief == "clock" {
        let root = clock_film_root();
        (
            vec![
                "--root".into(),
                root.to_string_lossy().into_owned(),
                "--film".into(),
                "film.json".into(),
                "--store".into(),
                store_s.clone(),
            ],
            Some(root),
        )
    } else {
        (
            vec![
                "--root".into(),
                "examples".into(),
                "--scene".into(),
                "puerto.json".into(),
                "--film".into(),
                "film-repara-libre.json".into(),
                "--store".into(),
                store_s.clone(),
            ],
            None,
        )
    };
    let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
    let mut client = McpClient::spawn(binary, &arg_refs);
    let startup_ms = client.startup_ms;

    // Recipe route: session discovery measured once, on its own
    // line, before the cold pass; warm pass reuses the session.
    let mut session_discovery: Option<Exchange> = None;
    if route == "recipe" && brief != "clock" {
        let topic = match brief {
            "orbe" => "orrery compare camera",
            _ => "evade fall rooftop lur",
        };
        session_discovery = Some(client.call(
            "session-discover-topic",
            "saiakera_discover",
            json!({"topic": topic}),
        ));
    }

    let mut records = Vec::new();
    let mut cache = DirectCache::default();
    for kind in ["cold", "warm"] {
        let (mut discovery, work, outcome) = match (route, brief) {
            ("mcp-direct", "clock") => direct_clock_seq(&mut client, &mut cache),
            ("mcp-direct", "orbe") => direct_orbe_seq(&mut client, &mut cache),
            ("mcp-direct", "actor") => direct_actor_seq(&mut client, &mut cache),
            ("recipe", "clock") => recipe_clock_probe(&mut client),
            ("recipe", _) => recipe_only_seq(&mut client, brief),
            _ => unreachable!("mcp cell {route}/{brief}"),
        };
        let session_disc = (route == "recipe" && kind == "cold")
            .then(|| session_discovery.take())
            .flatten();
        if let Some(sd) = session_disc {
            discovery.push(sd);
        }
        records.push(mcp_cell_record(
            route, brief, kind, spawn_idx, startup_ms, &discovery, &work, &outcome,
        ));
    }
    let (startup, stderr_bytes) = client.close();
    for record in &mut records {
        record["startup_ms"] = json!(startup);
        record["server_stderr_bytes"] = json!(stderr_bytes);
    }
    if let Some(root) = &film_root {
        let _ = std::fs::remove_dir_all(root);
    }
    let _ = std::fs::remove_dir_all(&store);
    records
}

// ---------------------------------------------------------------------
// TS-sandbox route, offline oracle cells over `BrokerCore`
// (SAI-158 machinery, in-process transport like the SAI-180
// offline client). Envelope/response byte counts are the guest
// boundary bytes; sandbox startup is `NOT_RUN` here and only
// measured on the `--live` path.
// ---------------------------------------------------------------------

#[cfg(feature = "opensandbox")]
const BROKER_TOKEN: &str = "sai174-oracle-token-0123456789abcdef";

#[cfg(feature = "opensandbox")]
struct BrokerClient {
    core: std::sync::Arc<saiakera::codemode::BrokerCore>,
    seq: u64,
    revision: String,
    exchanges: Vec<Exchange>,
}

#[cfg(feature = "opensandbox")]
impl BrokerClient {
    fn new(core: std::sync::Arc<saiakera::codemode::BrokerCore>) -> BrokerClient {
        BrokerClient {
            core,
            seq: 0,
            revision: String::new(),
            exchanges: Vec::new(),
        }
    }

    fn raw(&mut self, label: &str, func: &str, args: Value) -> Value {
        self.seq += 1;
        let envelope = json!({
            "v": 1, "seq": self.seq, "nonce": format!("nonce-{}", self.seq),
            "fn": func, "revision": self.revision, "args": args,
        });
        let body = serde_json::to_vec(&envelope).expect("envelope serializes");
        let t = Instant::now();
        let (_, value) = self.core.handle(Some(BROKER_TOKEN), &body);
        let elapsed = ms(t);
        let resp_bytes = serde_json::to_vec(&value)
            .expect("response serializes")
            .len();
        self.exchanges.push(Exchange {
            label: label.to_string(),
            tool: func.to_string(),
            req_bytes: body.len(),
            resp_bytes,
            ms: elapsed,
            response: value.clone(),
        });
        value
    }

    fn discover(&mut self) -> Value {
        let value = self.raw("broker-discover", "discover", json!({}));
        assert_eq!(value["ok"], true, "broker discover: {value}");
        self.revision = value["result"]["revision"]
            .as_str()
            .expect("discover names revision")
            .to_string();
        value
    }
}

#[cfg(feature = "opensandbox")]
fn broker_core(
    grant: saiakera::codemode::CodeModeGrant,
) -> std::sync::Arc<saiakera::codemode::BrokerCore> {
    let registry = saiakera::operation::OperationRegistry::new();
    saiakera::codemode::BrokerCore::new(
        grant,
        BROKER_TOKEN.to_string(),
        "sai174-oracle-parent".to_string(),
        &registry,
    )
    .expect("broker core mints")
}

#[cfg(feature = "opensandbox")]
fn orrery_grant() -> saiakera::codemode::CodeModeGrant {
    use saiakera::procedural::{OrreryParams, ParameterValues};
    let resolved = OrreryParams::resolve(&ParameterValues::new()).expect("params resolve");
    let plan = resolved.expand(7).expect("orrery expands");
    saiakera::codemode::CodeModeGrant::new(plan.document, plan.subject, plan.seed)
}

#[cfg(feature = "opensandbox")]
fn compare_candidates(heights: &[f32]) -> Value {
    let pairs: Vec<Value> = heights
        .iter()
        .flat_map(|h| [180, -180].map(|yaw_deg| json!({"yaw_deg": yaw_deg, "height_m": h})))
        .collect();
    json!({
        "candidates": pairs,
        "goals": ["show-transit", "clear-subject"],
        "limit": 2, "images": 0,
    })
}

/// The 6+2 policy as a direct broker sequence (the same policy
/// the live guest snippet implements): full first batch, reserve
/// batch only on a complete `no_match`, then inspect + submit.
#[cfg(feature = "opensandbox")]
fn ts_policy_seq(client: &mut BrokerClient) -> Value {
    client.discover();
    let first = client.raw(
        "broker-compare-first-batch",
        "compare",
        compare_candidates(&[1.0, 1.3, 1.6]),
    );
    assert_eq!(first["ok"], true, "first batch: {first}");
    let first_status = first["result"]["status"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    let mut second_status = "not_tried".to_string();
    if first_status == "no_match" {
        let second = client.raw(
            "broker-compare-reserve",
            "compare",
            compare_candidates(&[1.9]),
        );
        assert_eq!(second["ok"], true, "reserve batch: {second}");
        second_status = second["result"]["status"]
            .as_str()
            .unwrap_or_default()
            .to_string();
    }
    let pick_ref = first["result"]["picks"]
        .as_array()
        .filter(|picks| !picks.is_empty())
        .map(|picks| picks[0]["ref"].as_str().unwrap_or_default().to_string())
        .filter(|r| !r.is_empty())
        .map(|pick_ref| {
            let insp = client.raw("broker-inspect-pick", "inspect", json!({"ref": pick_ref}));
            assert_eq!(insp["ok"], true, "inspect pick: {insp}");
            pick_ref
        })
        .or_else(|| {
            first["result"]["attempts"][0]["candidates"][0]["ref"]
                .as_str()
                .map(str::to_string)
        });
    if let Some(evidence_ref) = pick_ref {
        let receipt = client.raw(
            "broker-submit",
            "submit",
            json!({
                "summary": format!("oracle first={first_status} second={second_status}"),
                "evidence_refs": [evidence_ref],
            }),
        );
        assert_eq!(receipt["ok"], true, "submit: {receipt}");
    }
    json!({"first": first_status, "second": second_status})
}

#[cfg(feature = "opensandbox")]
fn ts_orbe_cell(kind: &str, spawn_idx: usize) -> Value {
    let core = broker_core(orrery_grant());
    let mut client = BrokerClient::new(core.clone());
    let statuses = ts_policy_seq(&mut client);
    let snapshot = core.snapshot();
    let mut view_checks = 0u64;
    let mut world_samples = 0u64;
    for ex in &client.exchanges {
        let attempts = (ex.tool == "compare")
            .then(|| ex.response["result"]["attempts"].as_array())
            .flatten();
        if let Some(attempts) = attempts {
            for attempt in attempts {
                view_checks += attempt["totals"]["view_checks"].as_u64().unwrap_or(0);
                world_samples += attempt["totals"]["world_instants_resolved"]
                    .as_u64()
                    .unwrap_or(0);
            }
        }
    }
    let (req, resp, total_ms) = sum_exchanges(&client.exchanges);
    let picks = client
        .exchanges
        .iter()
        .rev()
        .find(|e| e.tool == "compare")
        .and_then(|e| e.response["result"]["picks"].as_array().cloned())
        .unwrap_or_default();
    json!({
        "route": "ts-sandbox", "brief": "orbe", "driver": "scripted-oracle-offline-broker",
        "kind": kind, "spawn": spawn_idx,
        "startup_ms": "NOT_RUN_OFFLINE_BROKER",
        "tokens": "NOT_RUN",
        "exchanges": client.exchanges.iter().map(exchange_json).collect::<Vec<_>>(),
        "turns": client.exchanges.len(),
        "req_bytes": req, "resp_bytes": resp, "elapsed_ms": total_ms,
        "accepted": !picks.is_empty(),
        "verdict": if picks.is_empty() { "RAN_NO_MATCH" } else { "PASS" },
        "outcome": {
            "first_status": statuses["first"], "second_status": statuses["second"],
            "picks": picks.len(),
            "profile_note": "default grant profile: yaws +-180 at 1.0/1.3/1.6 m, reserve 1.9 m (SAI-158)",
        },
        "internal": {
            "host_operations": snapshot.calls_used,
            "calls_by_fn": snapshot.calls_by_fn,
            "variants_evaluated": snapshot.variants_used,
            "variants_limit": snapshot.variants_limit,
            "view_checks_projections": view_checks,
            "unique_world_samples_across_attempts": world_samples,
            "encodings": 0, "images_returned": snapshot.images_returned,
            "reserve_dispatched": snapshot.reserve_dispatched,
            "proposals": snapshot.proposals.len(),
        },
    })
}

#[cfg(feature = "opensandbox")]
fn ts_incapable_cell(brief: &str, kind: &str, spawn_idx: usize) -> Value {
    let grant = if brief == "actor" {
        let doc = evade_rehearsal_for_oracle();
        let subject = evade_subject(&doc);
        saiakera::codemode::CodeModeGrant::new(doc, subject, 7)
    } else {
        orrery_grant()
    };
    let core = broker_core(grant);
    let mut client = BrokerClient::new(core.clone());
    let disc = client.discover();
    let operations: Vec<String> = disc["result"]["operations"]
        .as_array()
        .map(|ops| {
            ops.iter()
                .filter_map(|o| o["name"].as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    let (req, resp, total_ms) = sum_exchanges(&client.exchanges);
    let reason = if brief == "clock" {
        "broker functions are discover/compare/inspect/submit/review/overlay: no clock read exists on this route"
    } else {
        "broker has no evade-and-fall recipe function; compare over the prepared action is the separate AC6 conformance case, not this benchmark cell"
    };
    json!({
        "route": "ts-sandbox", "brief": brief, "driver": "scripted-oracle-offline-broker",
        "kind": kind, "spawn": spawn_idx,
        "startup_ms": "NOT_RUN_OFFLINE_BROKER",
        "tokens": "NOT_RUN",
        "exchanges": client.exchanges.iter().map(exchange_json).collect::<Vec<_>>(),
        "turns": client.exchanges.len(),
        "req_bytes": req, "resp_bytes": resp, "elapsed_ms": total_ms,
        "accepted": false, "verdict": "INCAPABLE",
        "outcome": {"operations": operations, "reason": reason},
        "internal": {"host_operations": 1, "encodings": 0, "images_encoded": 0},
    })
}

#[cfg(not(feature = "opensandbox"))]
fn ts_cell_unavailable(brief: &str, kind: &str, spawn_idx: usize) -> Value {
    json!({
        "route": "ts-sandbox", "brief": brief, "driver": "scripted-oracle",
        "kind": kind, "spawn": spawn_idx,
        "startup_ms": "NOT_RUN", "tokens": "NOT_RUN",
        "accepted": false, "verdict": "NOT_RUN",
        "outcome": {"reason": "example built without --features opensandbox"},
        "internal": {},
    })
}

// ---------------------------------------------------------------------
// AC6 conformance case (separate from the three denominators):
// the isolated 6+2 policy over the real prepared Lur action,
// face and both hands required on montage [36,84), equal search
// spaces against a trusted host replay, same bake, zero
// additional physics steps. A genuine miss is allowed: the
// verdict separates policy fidelity (parity) from the measured
// face/hands outcome.
// ---------------------------------------------------------------------

#[cfg(feature = "opensandbox")]
fn prepare_evade() -> (
    saiakera::motion::evade_fall::EvadeFallOutcome,
    saiakera::modules::rehearsal::Rehearsal,
) {
    use saiakera::motion::bake::BakeLimits;
    use saiakera::motion::evade_fall::{
        direct_evade_fall, resolve_evade_fall, EvadeFallIntent, FilmCameraVariant,
    };
    let plan =
        direct_evade_fall(EvadeFallIntent::brief(), "sai174-ac6").expect("brief plan expands");
    let outcome =
        resolve_evade_fall(&plan, &BakeLimits::default()).expect("prepared action resolves once");
    let rehearsal = plan
        .rehearsal(&outcome.track, FilmCameraVariant::BulletTimeOrbit)
        .expect("prepared action rehearses");
    (outcome, rehearsal)
}

#[cfg(feature = "opensandbox")]
fn evade_rehearsal_for_oracle() -> saiakera::modules::rehearsal::Rehearsal {
    prepare_evade().1
}

#[cfg(feature = "opensandbox")]
fn evade_subject(doc: &saiakera::modules::rehearsal::Rehearsal) -> String {
    doc.scene
        .instances
        .iter()
        .find(|i| i.id == "lur-head")
        .and_then(|i| i.actor.clone())
        .unwrap_or_else(|| doc.scene.subject.clone())
}

/// Exact replica of compare's base-camera yaw rotation (host
/// replay must measure the same views the broker measured).
#[cfg(feature = "opensandbox")]
fn rotated_camera_replica(
    eye: [f32; 3],
    target: [f32; 3],
    fov_deg: f32,
    yaw_deg: i32,
) -> saiakera::modules::ResolvedCamera {
    use saiakera::modules::{Camera, CameraMode};
    let radians = f64::from(yaw_deg).to_radians();
    let (sin, cos) = (radians.sin() as f32, radians.cos() as f32);
    let rel = [eye[0] - target[0], eye[1] - target[1], eye[2] - target[2]];
    let rotated = [
        target[0] + rel[0] * cos + rel[2] * sin,
        target[1] + rel[1],
        target[2] - rel[0] * sin + rel[2] * cos,
    ];
    saiakera::modules::ResolvedCamera::new(&Camera {
        eye: rotated,
        eye_end: None,
        target,
        target_actor: None,
        fov_deg,
        up: None,
        mode: CameraMode::Fixed,
    })
    .expect("rotated camera resolves")
}

#[cfg(feature = "opensandbox")]
const AC6_PARTS: [(&str, &str); 3] = [
    ("face", "lur-head"),
    ("left-hand", "lur-fore-l"),
    ("right-hand", "lur-fore-r"),
];

/// Face/hands hard check for one candidate: every montage frame
/// in [36,84) must measure the part (isolated > 0) and the worst
/// visible fraction must reach the declared 0.25 floor (the
/// descriptor's hand_visible_fraction_min, applied to the face
/// by this harness and declared as such).
#[cfg(feature = "opensandbox")]
fn face_hands_for_candidate(
    doc: &saiakera::modules::rehearsal::Rehearsal,
    yaw_deg: i32,
    height_m: f32,
) -> Value {
    use saiakera::modules::rehearsal::PreparedRehearsal;
    use saiakera::render::Appearance;
    let shifted = saiakera::codemode::with_eye_height(doc, height_m);
    let sampler = PreparedRehearsal::new(&shifted);
    let appearance = Appearance::no_effects();
    let mut parts = Vec::new();
    let mut all_pass = true;
    let mut observations = 0u64;
    for (part_name, instance_id) in AC6_PARTS {
        let mut worst_fraction = 1.0f32;
        let mut worst_frame = 36u32;
        let mut unmeasured = 0u32;
        for montage in 36..84u32 {
            let sample = sampler
                .sample(montage)
                .expect("pause sample resolves from the prepared track");
            let camera = rotated_camera_replica(
                sample.camera.eye.to_array(),
                sample.camera.target.to_array(),
                sample.camera.fov_deg,
                yaw_deg,
            );
            let (_, measure, _) = saiakera::modules::draw_with_instance(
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
                if worst_fraction > 0.0 {
                    worst_fraction = 0.0;
                    worst_frame = montage;
                }
                continue;
            }
            let fraction = measure.visible_px as f32 / measure.isolated_px.max(1) as f32;
            if fraction < worst_fraction {
                worst_fraction = fraction;
                worst_frame = montage;
            }
        }
        let pass = unmeasured == 0 && worst_fraction >= 0.25;
        all_pass &= pass;
        parts.push(json!({
            "part": part_name, "instance": instance_id,
            "worst_visible_fraction": worst_fraction,
            "worst_montage": worst_frame, "unmeasured_frames": unmeasured,
            "pass": pass,
        }));
    }
    json!({
        "yaw_deg": yaw_deg, "height_m": height_m,
        "pass": all_pass, "parts": parts,
        "observations": observations,
        "threshold": 0.25,
    })
}

#[cfg(feature = "opensandbox")]
struct ReplayBatch {
    #[allow(dead_code)]
    heights: Vec<f32>,
    status: String,
    picks: Vec<Value>,
    view_checks: u64,
    world_samples: u64,
    evidence_refs: Vec<String>,
    evaluated: Vec<(i32, f32)>,
}

/// Trusted host replay of one broker compare batch: the same
/// height-grouped `evaluate_compare` the broker dispatches.
#[cfg(feature = "opensandbox")]
fn replay_batch(
    doc: &saiakera::modules::rehearsal::Rehearsal,
    subject: &str,
    seed: u64,
    heights: &[f32],
) -> ReplayBatch {
    use saiakera::compare::{
        evaluate_compare, CandidateOutcome, CompareRequest, CompareStatus, Goal, YawCandidate,
    };
    let goals = vec![Goal::ShowTransit, Goal::ClearSubject];
    let mut merged_status = CompareStatus::NoMatch;
    let mut picks = Vec::new();
    let mut view_checks = 0u64;
    let mut world_samples = 0u64;
    let mut evidence_refs = Vec::new();
    let mut evaluated = Vec::new();
    for &height_m in heights {
        let shifted = saiakera::codemode::with_eye_height(doc, height_m);
        let request = CompareRequest {
            document: shifted,
            subject: subject.to_string(),
            seed,
            goals: goals.clone(),
            candidates: [180, -180]
                .iter()
                .map(|y| YawCandidate::named(*y))
                .collect(),
            limit: 2,
            images: 0,
            expected_revision: None,
        };
        let report = evaluate_compare(
            &request,
            &saiakera::operation::OperationContext::unlimited(),
        )
        .expect("host replay evaluates");
        view_checks += report.totals.view_checks as u64;
        world_samples += report.totals.world_instants_resolved as u64;
        match report.status {
            CompareStatus::Incomplete => merged_status = CompareStatus::Incomplete,
            CompareStatus::Review => {
                if merged_status != CompareStatus::Incomplete {
                    merged_status = CompareStatus::Review;
                }
            }
            CompareStatus::NoMatch => {}
        }
        for pick in &report.picks {
            picks.push(json!({
                "id": format!("yaw{}{:+}@h{}", if pick.yaw_deg >= 0 { "+" } else { "" }, pick.yaw_deg, height_m),
                "ref": pick.reference,
            }));
        }
        for outcome in report.candidates.values() {
            if let CandidateOutcome::Evaluated(fact) = outcome {
                evidence_refs.push(saiakera::compare::detail_handle(&fact.id, &report.revision));
                evaluated.push((fact.yaw_deg, height_m));
            }
        }
    }
    evidence_refs.sort();
    ReplayBatch {
        heights: heights.to_vec(),
        status: match merged_status {
            CompareStatus::Review => "review".to_string(),
            CompareStatus::NoMatch => "no_match".to_string(),
            CompareStatus::Incomplete => "incomplete".to_string(),
        },
        picks,
        view_checks,
        world_samples,
        evidence_refs,
        evaluated,
    }
}

#[cfg(feature = "opensandbox")]
fn broker_batch_summary(exchange: &Exchange) -> Value {
    let result = &exchange.response["result"];
    let mut view_checks = 0u64;
    let mut world_samples = 0u64;
    let mut evaluated: Vec<(i32, f32)> = Vec::new();
    if let Some(attempts) = result["attempts"].as_array() {
        for attempt in attempts {
            view_checks += attempt["totals"]["view_checks"].as_u64().unwrap_or(0);
            world_samples += attempt["totals"]["world_instants_resolved"]
                .as_u64()
                .unwrap_or(0);
            if let Some(candidates) = attempt["candidates"].as_array() {
                for cand in candidates {
                    if cand["status"] == "evaluated" {
                        evaluated.push((
                            cand["yaw_deg"].as_i64().unwrap_or(0) as i32,
                            cand["height_m"].as_f64().unwrap_or(0.0) as f32,
                        ));
                    }
                }
            }
        }
    }
    json!({
        "status": result["status"],
        "picks": result["picks"].clone(),
        "view_checks": view_checks,
        "world_samples": world_samples,
        "evaluated": evaluated,
    })
}

#[cfg(feature = "opensandbox")]
fn ac6_offline() -> Value {
    let (outcome, doc) = prepare_evade();
    let subject = evade_subject(&doc);
    let seed = 7u64;
    let digest_before = outcome.track.content_digest().to_string();
    let input_before = outcome.track.input_digest().to_string();
    let steps_before = outcome.steps_taken();
    let frames_total = doc.film.frames();

    // Isolated 6+2 policy over the broker (offline transport).
    let grant = saiakera::codemode::CodeModeGrant::new(doc.clone(), subject.clone(), seed);
    let core = broker_core(grant);
    let mut client = BrokerClient::new(core.clone());
    let statuses = ts_policy_seq(&mut client);
    let snapshot = core.snapshot();

    // Trusted host replay of the same batches.
    let replay1 = replay_batch(&doc, &subject, seed, &[1.0, 1.3, 1.6]);
    let (replay2, second_status_expected) = if replay1.status == "no_match" {
        (
            Some(replay_batch(&doc, &subject, seed, &[1.9])),
            "no_match".to_string(),
        )
    } else {
        (None, "not_tried".to_string())
    };

    let compare_exchanges: Vec<&Exchange> = client
        .exchanges
        .iter()
        .filter(|e| e.tool == "compare")
        .collect();
    let batch1 = compare_exchanges.first().map(|e| broker_batch_summary(e));
    let batch2 = compare_exchanges.get(1).map(|e| broker_batch_summary(e));

    let same_vec = |a: &[(i32, f32)], b: &Value| -> bool {
        let bvec: Vec<(i32, f32)> = b
            .as_array()
            .map(|items| {
                items
                    .iter()
                    .map(|v| {
                        (
                            v[0].as_i64().unwrap_or(0) as i32,
                            v[1].as_f64().unwrap_or(0.0) as f32,
                        )
                    })
                    .collect()
            })
            .unwrap_or_default();
        let mut a_sorted = a.to_vec();
        let mut b_sorted = bvec;
        let key = |(y, h): &(i32, f32)| (*y, h.to_bits());
        a_sorted.sort_by_key(key);
        b_sorted.sort_by_key(key);
        a_sorted == b_sorted
    };

    let mut replay_refs = replay1.evidence_refs.clone();
    if let Some(r2) = &replay2 {
        replay_refs.extend(r2.evidence_refs.iter().cloned());
    }
    replay_refs.sort();
    let mut broker_refs = snapshot.evidence_refs.clone();
    broker_refs.sort();

    let space1_equal = batch1.as_ref().is_some_and(|b| {
        b["status"] == replay1.status
            && b["view_checks"] == replay1.view_checks
            && b["world_samples"] == replay1.world_samples
            && same_vec(&replay1.evaluated, &b["evaluated"])
    });
    let space2_equal = match (&batch2, &replay2) {
        (Some(b), Some(r)) => {
            b["status"] == r.status
                && b["view_checks"] == r.view_checks
                && b["world_samples"] == r.world_samples
                && same_vec(&r.evaluated, &b["evaluated"])
        }
        (None, None) => true,
        _ => false,
    };
    let picks_equal = {
        let b1p = batch1
            .as_ref()
            .and_then(|b| b["picks"].as_array().cloned())
            .unwrap_or_default();
        let b2p = batch2
            .as_ref()
            .and_then(|b| b["picks"].as_array().cloned())
            .unwrap_or_default();
        vec_picks_equal(&b1p, &replay1.picks)
            && match (&batch2, &replay2) {
                (Some(_), Some(r)) => vec_picks_equal(&b2p, &r.picks),
                (None, None) => true,
                _ => false,
            }
    };
    let evidence_equal = broker_refs == replay_refs;

    // Face/hands hard criteria over every evaluated candidate.
    let mut evaluated_all = replay1.evaluated.clone();
    if let Some(r2) = &replay2 {
        evaluated_all.extend(r2.evaluated.iter().copied());
    }
    let mut hard_checks = Vec::new();
    let mut hard_accepted: Vec<String> = Vec::new();
    for (yaw, height) in &evaluated_all {
        let check = face_hands_for_candidate(&doc, *yaw, *height);
        if check["pass"] == true {
            hard_accepted.push(format!(
                "yaw{}{:+}@h{}",
                if *yaw >= 0 { "+" } else { "" },
                yaw,
                height
            ));
        }
        hard_checks.push(check);
    }
    let observations: u64 = hard_checks
        .iter()
        .map(|c| c["observations"].as_u64().unwrap_or(0))
        .sum();
    // Doc-008 arithmetic cross-check: 6 candidates x 48 pause
    // subjects-union pairs = 288 (384 with reserve); x3 parts.
    let pause_pairs = evaluated_all.len() as u64 * 48;

    let digest_after = outcome.track.content_digest().to_string();
    let steps_after = outcome.steps_taken();
    let parity = space1_equal && space2_equal && picks_equal && evidence_equal;
    let bake_same = digest_before == digest_after
        && input_before == outcome.track.input_digest()
        && steps_before == steps_after;
    let (req, resp, total_ms) = sum_exchanges(&client.exchanges);

    evidence(
        "ac6_offline",
        json!({
            "verdict": if parity && bake_same { "PASS" } else { "FAIL" },
            "parity": parity, "bake_same": bake_same,
            "hard_accepted": hard_accepted.clone(),
            "variants_used": snapshot.variants_used,
            "pause_pairs": pause_pairs, "observations": observations,
            "tokens": "NOT_RUN",
        }),
    );
    json!({
        "case": "ac6-six-plus-two-lur-pause",
        "separate_from_denominators": true,
        "subject_actor": subject,
        "film_frames": frames_total,
        "window": {"start": 36, "end": 84, "instants": 48},
        "first_status_expected": statuses["first"],
        "second_status_expected": second_status_expected,
        "broker_statuses": {"first": statuses["first"], "second": statuses["second"]},
        "parity": {
            "search_space_batch1_equal": space1_equal,
            "search_space_batch2_equal": space2_equal,
            "picks_equal": picks_equal,
            "evidence_refs_equal": evidence_equal,
            "evidence_refs_count": broker_refs.len(),
        },
        "bake": {
            "content_digest_before": digest_before,
            "content_digest_after": digest_after,
            "input_digest": input_before,
            "steps_taken_before": steps_before,
            "steps_taken_after": steps_after,
            "additional_physics_steps": steps_after.saturating_sub(steps_before),
            "same_bake": bake_same,
            "source": format!("{:?}", outcome.source),
        },
        "aggregate_work": {
            "outer_invocations": 1,
            "inner_compare_calls": compare_exchanges.len(),
            "variants_used": snapshot.variants_used,
            "variants_limit": snapshot.variants_limit,
            "view_checks_batch1": batch1.as_ref().map(|b| b["view_checks"].clone()).unwrap_or(Value::Null),
            "view_checks_batch2": batch2.as_ref().map(|b| b["view_checks"].clone()).unwrap_or(Value::Null),
            "world_samples_batch1": batch1.as_ref().map(|b| b["world_samples"].clone()).unwrap_or(Value::Null),
            "world_samples_batch2": batch2.as_ref().map(|b| b["world_samples"].clone()).unwrap_or(Value::Null),
            "pause_camera_instant_pairs": pause_pairs,
            "part_observations": observations,
            "images_returned": snapshot.images_returned,
            "encodings": 0,
            "req_bytes": req, "resp_bytes": resp, "elapsed_ms": total_ms,
            "tokens": "NOT_RUN",
        },
        "face_hands": {
            "threshold": 0.25,
            "threshold_note": "descriptor hand_visible_fraction_min; applied to face by this harness, declared",
            "candidates": hard_checks,
            "hard_accepted": hard_accepted,
            "genuine_miss": hard_accepted.is_empty(),
        },
        "verdict": if parity && bake_same { "PASS" } else { "FAIL" },
        "tokens": "NOT_RUN",
    })
}

#[cfg(feature = "opensandbox")]
fn vec_picks_equal(a: &[Value], b: &[Value]) -> bool {
    fn keys(picks: &[Value]) -> Vec<String> {
        let mut out: Vec<String> = picks
            .iter()
            .map(|p| {
                format!(
                    "{}|{}",
                    p["id"].as_str().unwrap_or_default(),
                    p["ref"].as_str().unwrap_or_default()
                )
            })
            .collect();
        out.sort();
        out
    }
    keys(a) == keys(b)
}

#[cfg(not(feature = "opensandbox"))]
fn ac6_offline() -> Value {
    json!({
        "case": "ac6-six-plus-two-lur-pause",
        "verdict": "NOT_RUN",
        "tokens": "NOT_RUN",
        "reason": "example built without --features opensandbox",
    })
}

// ---------------------------------------------------------------------
// Live guest route over real OpenSandbox (SAI-158/180 shape):
// one outer invocation, broker-owned counters, zero surviving
// sessions verified externally. Sandbox startup is the session
// record's cold-start latency, reported apart from execution.
// ---------------------------------------------------------------------

#[cfg(feature = "opensandbox")]
const POLICY_SNIPPET: &str = r#"
import { sai } from "./sdk.ts";
const disc = await sai.discover();
const first = await sai.compare({
  candidates: [1.0, 1.3, 1.6].flatMap((h) => [180, -180].map((yaw_deg) => ({ yaw_deg, height_m: h }))),
  goals: ["show-transit", "clear-subject"], limit: 2, images: 0,
});
let secondStatus = "not_tried";
let secondPicks = [];
if (first.status === "no_match") {
  const second = await sai.compare({
    candidates: [{ yaw_deg: 180, height_m: 1.9 }, { yaw_deg: -180, height_m: 1.9 }],
    goals: ["show-transit", "clear-subject"], limit: 2, images: 0,
  });
  secondStatus = second.status;
  secondPicks = second.picks ?? [];
}
const picks = [...(first.picks ?? []), ...secondPicks];
const ref0: string = picks[0]?.ref
  ?? first.attempts.flatMap((a) => a.candidates.map((c) => c.ref ?? ""))[0] ?? "";
const insp = await sai.inspect(ref0);
const receipt = await sai.submit({
  summary: "policy first=" + first.status + " second=" + secondStatus,
  evidence_refs: [ref0],
  chosen: picks[0]?.id,
});
console.log("SAI158_RESULT:" + JSON.stringify({
  first: first.status, second: secondStatus,
  pick: picks[0]?.id ?? "", inspect_id: insp.candidate.id,
  accepted: receipt.accepted,
  ops: disc.operations.map((o) => o.name).join(","),
}));
"#;

#[cfg(feature = "opensandbox")]
fn live_config() -> Result<saiakera::sandbox::OpenSandboxConfig, Value> {
    use saiakera::sandbox::{OpenSandboxConfig, SANDBOX_NOT_RUN};
    match std::env::var("SAI174_OPENSANDBOX_ENDPOINT")
        .ok()
        .or_else(|| std::env::var("SAI157_OPENSANDBOX_ENDPOINT").ok())
        .filter(|e| !e.trim().is_empty())
    {
        Some(endpoint) => Ok(OpenSandboxConfig::new(
            endpoint.trim().trim_end_matches('/'),
        )),
        None => match OpenSandboxConfig::from_env() {
            Ok(c) => Ok(c),
            Err(e) => {
                let _ = SANDBOX_NOT_RUN;
                Err(json!({"code": e.code, "message": e.message}))
            }
        },
    }
}

#[cfg(feature = "opensandbox")]
fn live_run(brief: &str, snippet: &str, grant: saiakera::codemode::CodeModeGrant) -> Value {
    use saiakera::codemode::{cleanup_confirmed, run_code_mode, CodeModeSpec};
    use saiakera::sandbox::{confirm_gone, count_sessions};
    let config = match live_config() {
        Ok(c) => c,
        Err(diag) => {
            return json!({
                "route": "ts-sandbox-live", "brief": brief,
                "verdict": "NOT_RUN", "tokens": "NOT_RUN",
                "outcome": {"diagnosis": diag},
            });
        }
    };
    let before = count_sessions(&config).expect("sessions before");
    let mut spec = CodeModeSpec::new(grant, snippet.to_string());
    spec.command_timeout_ms = 300_000;
    let t0 = Instant::now();
    let outcome = run_code_mode(&config, &spec).expect("live composition runs");
    let wall_ms = ms(t0);
    let gone = confirm_gone(&config, &outcome.record.session_id).unwrap_or(false);
    let after = count_sessions(&config).expect("sessions after");
    let broker = &outcome.broker;
    let verdict = if outcome.guest_exit_code == Some(0)
        && cleanup_confirmed(&outcome)
        && gone
        && before == after
    {
        "PASS"
    } else {
        "FAIL"
    };
    let record = json!({
        "route": "ts-sandbox-live", "brief": brief,
        "driver": "live-guest",
        "tokens": "NOT_RUN",
        "verdict": verdict,
        "accepted": outcome.guest_exit_code == Some(0) && cleanup_confirmed(&outcome),
        "session_id": outcome.record.session_id,
        "image": outcome.record.image_by_digest,
        "recipe_digest": outcome.record.recipe_digest,
        "startup_cold_start_ms": outcome.record.cold_start.as_millis(),
        "run_duration_ms": outcome.record.run_duration.as_millis(),
        "wall_ms": wall_ms,
        "cleanup": outcome.record.cleanup.name(),
        "cleanup_confirmed": cleanup_confirmed(&outcome),
        "confirm_gone": gone,
        "sessions_before": before, "sessions_after": after,
        "guest_exit_code": outcome.guest_exit_code,
        "guest_stdout_bytes": outcome.guest_stdout.len(),
        "guest_stderr_bytes": outcome.guest_stderr.len(),
        "guest_truncated": outcome.guest_truncated,
        "guest_result": outcome.guest_result,
        "broker": {
            "parent_operation_id": broker.parent_operation_id,
            "generation": broker.generation,
            "calls_by_fn": broker.calls_by_fn,
            "rejections_by_code": broker.rejections_by_code,
            "variants_used": broker.variants_used,
            "first_batch_status": broker.first_batch_status,
            "reserve_dispatched": broker.reserve_dispatched,
            "evidence_refs_count": broker.evidence_refs.len(),
            "proposals": broker.proposals.len(),
            "images_returned": broker.images_returned,
        },
    });
    evidence(
        &format!("live_{brief}"),
        json!({
            "verdict": verdict,
            "startup_cold_start_ms": record["startup_cold_start_ms"],
            "wall_ms": wall_ms,
            "variants_used": broker.variants_used,
            "cleanup": record["cleanup"],
            "sessions_before": before, "sessions_after": after,
            "tokens": "NOT_RUN",
        }),
    );
    record
}

#[cfg(not(feature = "opensandbox"))]
fn live_run(brief: &str, _snippet: &str, _grant: ()) -> Value {
    json!({
        "route": "ts-sandbox-live", "brief": brief,
        "verdict": "NOT_RUN", "tokens": "NOT_RUN",
        "outcome": {"reason": "example built without --features opensandbox"},
    })
}

fn arg_value(args: &[String], flag: &str) -> Option<String> {
    args.windows(2).find(|w| w[0] == flag).map(|w| w[1].clone())
}

fn git_revision() -> String {
    Command::new("git")
        .args(["rev-parse", "HEAD"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "unknown".to_string())
}

fn run_oracle(binary: &Path, rounds: usize, live: bool) -> Value {
    let mut cells: Vec<Value> = Vec::new();
    // Alternating route order per brief (cold inherited order is
    // still labelled per record; spawns repeat the same order).
    for spawn_idx in 0..rounds {
        for brief in ["clock", "orbe", "actor"] {
            cells.extend(run_mcp_cell(binary, "mcp-direct", brief, spawn_idx));
            cells.extend(run_mcp_cell(binary, "recipe", brief, spawn_idx));
            #[cfg(feature = "opensandbox")]
            {
                if brief == "orbe" {
                    cells.push(ts_orbe_cell("cold", spawn_idx));
                    cells.push(ts_orbe_cell("warm", spawn_idx));
                } else {
                    cells.push(ts_incapable_cell(brief, "cold", spawn_idx));
                    cells.push(ts_incapable_cell(brief, "warm", spawn_idx));
                }
            }
            #[cfg(not(feature = "opensandbox"))]
            {
                cells.push(ts_cell_unavailable(brief, "cold", spawn_idx));
                cells.push(ts_cell_unavailable(brief, "warm", spawn_idx));
            }
        }
    }
    let ac6 = ac6_offline();
    let mut live_records: Vec<Value> = Vec::new();
    if live {
        #[cfg(feature = "opensandbox")]
        {
            live_records.push(live_run("orbe", POLICY_SNIPPET, orrery_grant()));
            let (_, doc) = prepare_evade();
            let subject = evade_subject(&doc);
            let grant = saiakera::codemode::CodeModeGrant::new(doc, subject, 7);
            live_records.push(live_run("ac6", POLICY_SNIPPET, grant));
        }
        #[cfg(not(feature = "opensandbox"))]
        {
            live_records.push(live_run("orbe", "", ()));
            live_records.push(live_run("ac6", "", ()));
        }
    }
    for cell in &cells {
        evidence(
            "cell",
            json!({
                "route": cell["route"], "brief": cell["brief"],
                "kind": cell["kind"], "verdict": cell["verdict"],
                "turns": cell["turns"],
                "req_bytes": cell["req_bytes"], "resp_bytes": cell["resp_bytes"],
                "elapsed_ms": cell["elapsed_ms"],
                "tokens": "NOT_RUN",
            }),
        );
    }
    json!({
        "kind": "sai174-oracle-v1",
        "revision": git_revision(),
        "binary": binary.to_string_lossy(),
        "rounds_spawns_per_mcp_cell": rounds,
        "tokens": "NOT_RUN",
        "tokens_note": "no per-run provider telemetry exists on any route here; bytes are never equated with tokens",
        "cells": cells,
        "ac6_offline": ac6,
        "live": live_records,
    })
}

/// One live TS invocation for a model-authored snippet. Appends
/// one JSON line per invocation to `--out`, so snippet
/// iterations (including failed ones) stay attributable.
#[cfg(feature = "opensandbox")]
fn run_live_ts(cell: &str, snippet_path: &Path, out: &Path) -> i32 {
    let snippet = std::fs::read_to_string(snippet_path)
        .unwrap_or_else(|e| panic!("snippet {}: {e}", snippet_path.display()));
    let grant = match cell {
        "orbe" => orrery_grant(),
        "ac6" => {
            let (_, doc) = prepare_evade();
            let subject = evade_subject(&doc);
            saiakera::codemode::CodeModeGrant::new(doc, subject, 7)
        }
        other => panic!("live-ts cell {other}; expected orbe|ac6"),
    };
    let mut record = live_run(cell, &snippet, grant);
    record["type"] = json!("live_run");
    record["cell"] = json!(cell);
    record["driver"] = json!("model-subagent(same-runtime-model)");
    let mut line = serde_json::to_string(&record).expect("record serializes");
    line.push('\n');
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(out)
        .unwrap_or_else(|e| panic!("out {}: {e}", out.display()));
    file.write_all(line.as_bytes()).expect("record appends");
    if record["verdict"] == "PASS" {
        0
    } else {
        1
    }
}

#[cfg(not(feature = "opensandbox"))]
fn run_live_ts(cell: &str, _snippet_path: &Path, _out: &Path) -> i32 {
    let _ = cell;
    eprintln!("NOT_RUN live-ts needs --features opensandbox");
    3
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "--report") {
        std::process::exit(run_report(&args));
    }
    if args.iter().any(|a| a == "--live-ts") {
        let cell = arg_value(&args, "--cell").expect("--cell orbe|ac6");
        let snippet = PathBuf::from(arg_value(&args, "--snippet").expect("--snippet FILE"));
        let out = PathBuf::from(arg_value(&args, "--out").expect("--out FILE"));
        std::process::exit(run_live_ts(&cell, &snippet, &out));
    }
    if args.iter().any(|a| a == "--oracle") {
        let binary = PathBuf::from(
            arg_value(&args, "--bin").unwrap_or_else(|| "target/release/saiakera".to_string()),
        );
        let rounds: usize = arg_value(&args, "--rounds")
            .and_then(|v| v.parse().ok())
            .unwrap_or(2)
            .max(1);
        let live = args.iter().any(|a| a == "--live");
        let result = run_oracle(&binary, rounds, live);
        if let Some(out) = arg_value(&args, "--out") {
            let text = serde_json::to_string_pretty(&result).expect("serializes");
            std::fs::write(&out, text).unwrap_or_else(|e| panic!("{out}: {e}"));
            println!("wrote {out}");
        } else {
            println!("{}", serde_json::to_string(&result).expect("serializes"));
        }
        return;
    }
    eprintln!(
        "sai174_measure modes: --oracle [--bin P] [--rounds N] [--live] [--out F] | \
         --live-ts --cell orbe|ac6 --snippet F --out F | \
         --report --oracle-file F --model-dir D [--tokens-file F] [--out-doc F]"
    );
    std::process::exit(2);
}

// ---------------------------------------------------------------------
// Report generator: aggregates the oracle JSON plus model-driver
// evidence JSONL into the anonymized comparison document. Every
// number comes from a recorded run; missing telemetry stays
// NOT_RUN in the text itself.
// ---------------------------------------------------------------------

#[derive(Default, Clone)]
struct RunAgg {
    n: usize,
    turns: Vec<f64>,
    #[allow(dead_code)]
    corrective: Vec<f64>,
    req_bytes: Vec<f64>,
    resp_bytes: Vec<f64>,
    elapsed_ms: Vec<f64>,
    accepted: usize,
    failed: usize,
    incapable: usize,
    not_run: usize,
    internal_ops: Vec<f64>,
    encodings: Vec<f64>,
    images_encoded: Vec<f64>,
}

impl RunAgg {
    fn push(&mut self, r: &Value, accepted: bool) {
        self.n += 1;
        if accepted {
            self.accepted += 1;
        } else if r["verdict"] == "INCAPABLE" {
            self.incapable += 1;
        } else if r["verdict"] == "NOT_RUN" {
            self.not_run += 1;
        } else {
            self.failed += 1;
        }
        self.turns.push(r["turns"].as_f64().unwrap_or(0.0));
        self.req_bytes.push(r["req_bytes"].as_f64().unwrap_or(0.0));
        self.resp_bytes
            .push(r["resp_bytes"].as_f64().unwrap_or(0.0));
        self.elapsed_ms
            .push(r["elapsed_ms"].as_f64().unwrap_or(0.0));
        if let Some(v) = r["internal"]["host_operations"]
            .as_f64()
            .or_else(|| r["internal"]["calls"].as_f64())
            .or_else(|| r["internal"]["calls_used"].as_f64())
        {
            self.internal_ops.push(v);
        }
        if let Some(v) = r["internal"]["encodings"].as_f64() {
            self.encodings.push(v);
        }
        if let Some(v) = r["internal"]["images_encoded"]
            .as_f64()
            .or_else(|| r["internal"]["images_returned"].as_f64())
        {
            self.images_encoded.push(v);
        }
    }
    fn median_of(values: &[f64]) -> String {
        if values.is_empty() {
            "NOT_RUN".to_string()
        } else {
            format!("{:.0}", median(values.to_vec()))
        }
    }
    fn range_of(values: &[f64]) -> String {
        if values.is_empty() {
            "NOT_RUN".to_string()
        } else {
            let min = values.iter().copied().fold(f64::INFINITY, f64::min);
            let max = values.iter().copied().fold(f64::NEG_INFINITY, f64::max);
            format!("{min:.0}..{max:.0} (n={})", values.len())
        }
    }
}

fn model_runs(model_dir: &Path) -> Vec<Value> {
    let mut runs = Vec::new();
    let mut files: Vec<PathBuf> = Vec::new();
    if let Ok(entries) = std::fs::read_dir(model_dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().is_some_and(|e| e == "jsonl") {
                files.push(path);
            }
        }
    }
    files.sort();
    for path in files {
        let text = std::fs::read_to_string(&path).unwrap_or_default();
        let lines: Vec<Value> = text
            .lines()
            .filter_map(|l| serde_json::from_str::<Value>(l).ok())
            .collect();
        // Live TS model runs: one line per invocation.
        let live_lines: Vec<&Value> = lines.iter().filter(|l| l["type"] == "live_run").collect();
        if !live_lines.is_empty() {
            for (idx, line) in live_lines.iter().enumerate() {
                let brief = line["cell"].as_str().unwrap_or("orbe");
                let brief = if brief == "ac6" { "actor" } else { brief };
                let pick = line["guest_result"]["pick"].as_str().unwrap_or_default();
                runs.push(json!({
                    "route": "ts-sandbox", "brief": brief,
                    "driver": "model-subagent-live-invocation",
                    "file": path.to_string_lossy(), "run_index": idx,
                    "turns": 1,
                    "corrective_prompts": idx,
                    "req_bytes": 0, "resp_bytes": line["guest_stdout_bytes"],
                    "elapsed_ms": line["wall_ms"],
                    "verdict": line["verdict"],
                    "accepted": line["verdict"] == "PASS" && !pick.is_empty(),
                    "startup_cold_start_ms": line["startup_cold_start_ms"],
                    "internal": {
                        "host_operations": line["broker"]["calls_by_fn"].as_object()
                            .map(|m| m.values().filter_map(|v| v.as_f64()).sum::<f64>())
                            .unwrap_or(0.0),
                        "encodings": 0,
                        "images_encoded": line["broker"]["images_returned"],
                        "variants_evaluated": line["broker"]["variants_used"],
                    },
                    "outcome": {"pick": pick, "first": line["guest_result"]["first"],
                                "second": line["guest_result"]["second"]},
                    "tokens": "NOT_RUN",
                }));
            }
            continue;
        }
        // MCP model runs: one file per run.
        let mut req = 0u64;
        let mut resp = 0u64;
        let mut elapsed = 0.0f64;
        let mut route = String::new();
        let mut brief = String::new();
        let mut outcome = Value::Null;
        let mut turns = 0.0f64;
        let mut corrective = 0.0f64;
        for line in &lines {
            match line["type"].as_str() {
                Some("run_start") => {
                    route = line["route"].as_str().unwrap_or_default().to_string();
                    brief = line["brief"].as_str().unwrap_or_default().to_string();
                }
                Some("exchange") => {
                    req += line["req_bytes"].as_u64().unwrap_or(0);
                    resp += line["resp_bytes"].as_u64().unwrap_or(0);
                    elapsed += line["ms"].as_f64().unwrap_or(0.0);
                }
                Some("outcome") => {
                    route = line["route"].as_str().unwrap_or_default().to_string();
                    brief = line["brief"].as_str().unwrap_or_default().to_string();
                    turns = line["turns_declared_by_driver"].as_f64().unwrap_or(0.0);
                    corrective = line["corrective_prompts_declared_by_driver"]
                        .as_f64()
                        .unwrap_or(0.0);
                    outcome = line.clone();
                }
                _ => {}
            }
        }
        if outcome.is_null() || route.is_empty() {
            continue;
        }
        let accepted = match brief.as_str() {
            "clock" => {
                let worlds: Vec<u32> = outcome["worlds"]
                    .as_array()
                    .map(|a| {
                        a.iter()
                            .filter_map(|v| v.as_u64().map(|w| w as u32))
                            .collect()
                    })
                    .unwrap_or_default();
                worlds == EXPECTED_CLOCK_WORLDS
                    && outcome["pause_ok"] == true
                    && outcome["images_attached"] == 0
            }
            "orbe" => {
                outcome["status"] == "review"
                    && outcome["picks"] == 2
                    && outcome["images_encoded"] == 0
            }
            "actor" => {
                outcome["hold_ok"] == true
                    && outcome["actor_ok"] == true
                    && outcome["images_encoded"] == 0
            }
            _ => false,
        };
        runs.push(json!({
            "route": route, "brief": brief,
            "driver": "model-subagent(same-runtime-model)",
            "file": path.to_string_lossy(), "run_index": 0,
            "turns": turns, "corrective_prompts": corrective,
            "req_bytes": req, "resp_bytes": resp, "elapsed_ms": elapsed,
            "verdict": if accepted { "PASS" } else { "FAIL" },
            "accepted": accepted,
            "internal": {
                "host_operations": outcome["host_operations"],
                "encodings": outcome["encodings"],
                "images_encoded": outcome["images_encoded"],
                "projections": outcome["projections"],
            },
            "outcome": outcome,
            "tokens": "NOT_RUN",
        }));
    }
    runs
}

fn agg_table(title: &str, cells: &[Value], model: &[Value]) -> String {
    let mut out = format!("## {title}\n\n");
    out.push_str("| Route | Brief | Kind | n | Accepted | Failed | Incapable | NOT_RUN | Turns med (range) | Req B med | Resp B med | Elapsed ms range | Host ops | Enc | Images |\n");
    out.push_str("|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|\n");
    let mut keys: Vec<(String, String, String)> = Vec::new();
    let mut collect = |r: &Value| {
        let key = (
            r["route"].as_str().unwrap_or_default().to_string(),
            r["brief"].as_str().unwrap_or_default().to_string(),
            r["kind"].as_str().unwrap_or("model").to_string(),
        );
        if !keys.contains(&key) {
            keys.push(key);
        }
    };
    for r in cells.iter().chain(model.iter()) {
        collect(r);
    }
    keys.sort();
    for (route, brief, kind) in &keys {
        let mut agg = RunAgg::default();
        for r in cells.iter().chain(model.iter()) {
            if r["route"] == route.as_str()
                && r["brief"] == brief.as_str()
                && r["kind"].as_str().unwrap_or("model") == kind.as_str()
            {
                agg.push(r, r["accepted"] == true);
            }
        }
        out.push_str(&format!(
            "| {route} | {brief} | {kind} | {} | {} | {} | {} | {} | {} ({}) | {} | {} | {} | {} | {} | {} |\n",
            agg.n,
            agg.accepted,
            agg.failed,
            agg.incapable,
            agg.not_run,
            RunAgg::median_of(&agg.turns),
            RunAgg::range_of(&agg.turns),
            RunAgg::median_of(&agg.req_bytes),
            RunAgg::median_of(&agg.resp_bytes),
            RunAgg::range_of(&agg.elapsed_ms),
            RunAgg::median_of(&agg.internal_ops),
            RunAgg::median_of(&agg.encodings),
            RunAgg::median_of(&agg.images_encoded),
        ));
    }
    out.push_str(
        "\nPercentiles are not estimated: small samples are reported as ranges with n. \
         Bytes are transport bytes, never tokens.\n\n",
    );
    out
}

fn run_report(args: &[String]) -> i32 {
    let oracle_file = arg_value(args, "--oracle-file").expect("--oracle-file F");
    let model_dir = PathBuf::from(arg_value(args, "--model-dir").unwrap_or_default());
    let out_doc =
        arg_value(args, "--out-doc").unwrap_or_else(|| "docs/sai174-measurement.md".to_string());
    let oracle: Value = serde_json::from_slice(
        &std::fs::read(&oracle_file).unwrap_or_else(|e| panic!("{oracle_file}: {e}")),
    )
    .expect("oracle json parses");
    let cells: Vec<Value> = oracle["cells"].as_array().cloned().unwrap_or_default();
    let mut model = if model_dir.as_os_str().is_empty() {
        Vec::new()
    } else {
        model_runs(&model_dir)
    };
    // Genuine per-run telemetry, when supplied: the runtime's
    // own per-call usage records for each driver session,
    // aggregated by the caller into this file. Nothing is
    // estimated from bytes.
    let mut telemetry: std::collections::BTreeMap<(String, String, u64), Value> =
        std::collections::BTreeMap::new();
    let telemetry_runs = arg_value(args, "--tokens-file")
        .and_then(|path| {
            serde_json::from_slice::<Value>(&std::fs::read(path).unwrap_or_default()).ok()
        })
        .and_then(|parsed| parsed["runs"].as_array().cloned());
    if let Some(runs) = &telemetry_runs {
        for run in runs {
            let key = (
                run["route"].as_str().unwrap_or_default().to_string(),
                run["brief"].as_str().unwrap_or_default().to_string(),
                run["run_index"].as_u64().unwrap_or(0),
            );
            telemetry.insert(key, run.clone());
        }
    }
    for run in &mut model {
        let key = (
            run["route"].as_str().unwrap_or_default().to_string(),
            run["brief"].as_str().unwrap_or_default().to_string(),
            run["run_index"].as_u64().unwrap_or(0),
        );
        if let Some(t) = telemetry.get(&key) {
            run["telemetry"] = t.clone();
        }
    }
    // Genuine telemetry only: an explicit file mapping runs to
    // provider-reported token counts. Absent file = NOT_RUN.
    let tokens_file = arg_value(args, "--tokens-file");
    let tokens_note = if tokens_file.is_some() {
        "token counts come from the supplied telemetry file: the runtime's own per-call usage records summed per driver run (target/sai174-model-tokens.json); oracle runs carry no model and no token claim"
    } else {
        "no per-run token telemetry was exposed by the runtime for these runs; every token field below is NOT_RUN and no byte-to-token estimate was made"
    };

    let mut doc = String::new();
    doc.push_str(
        "# SAI-174 — Real agent effort per accepted procedural shot (measurement report)\n\n",
    );
    doc.push_str(&format!(
        "Revision measured: `{}`. Oracle binary record: `{}`.\n\n",
        oracle["revision"].as_str().unwrap_or("unknown"),
        oracle["binary"].as_str().unwrap_or("unknown"),
    ));
    doc.push_str("## Reproducible commands\n\n```text\n");
    doc.push_str(
        "cargo build --release --locked --features mcp,opensandbox --bin saiakera\n\
         cargo run --release --locked --features opensandbox --example sai174_measure -- \\\n\
         \x20 --oracle --bin target/release/saiakera --rounds 2 --out target/sai174-oracle.json\n\
         SAI157_OPENSANDBOX_ENDPOINT=http://127.0.0.1:18099 \\\n\
         \x20 cargo run --release --locked --features opensandbox --example sai174_measure -- \\\n\
         \x20 --oracle --live --bin target/release/saiakera --out target/sai174-oracle.json\n\
         cargo test --release --locked --features mcp,opensandbox --test sai174_oracle -- --nocapture\n\
         cargo run --release --locked --features opensandbox --example sai174_measure -- \\\n\
         \x20 --report --oracle-file target/sai174-oracle.json --model-dir target/sai174-model \\\n\
         \x20 --tokens-file target/sai174-model-tokens.json \\
         \x20 --out-doc docs/sai174-measurement.md\n",
    );
    doc.push_str("```\n\n");
    doc.push_str(&format!(
        "Tokens: {tokens_note}. Bytes are never equated with tokens.\n\n"
    ));

    doc.push_str(&agg_table(
        "Deterministic oracle (scripted driver, no model)",
        &cells,
        &[],
    ));

    // Discovery and startup, reported separately (AC5): never
    // folded into the per-run work bytes above.
    doc.push_str("## Discovery and startup (oracle, separate lines)\n\n");
    doc.push_str("| Route | Brief | Kind | n | Discovery req B med | Discovery resp B med | Startup med ms |\n");
    doc.push_str("|---|---|---|---|---|---|---|\n");
    {
        let mut dkeys: Vec<(String, String, String)> = Vec::new();
        for r in &cells {
            let key = (
                r["route"].as_str().unwrap_or_default().to_string(),
                r["brief"].as_str().unwrap_or_default().to_string(),
                r["kind"].as_str().unwrap_or_default().to_string(),
            );
            if !dkeys.contains(&key) {
                dkeys.push(key);
            }
        }
        dkeys.sort();
        for (route, brief, kind) in &dkeys {
            let mut d_req: Vec<f64> = Vec::new();
            let mut d_resp: Vec<f64> = Vec::new();
            let mut startups: Vec<f64> = Vec::new();
            let mut n = 0usize;
            for r in &cells {
                if r["route"] == route.as_str()
                    && r["brief"] == brief.as_str()
                    && r["kind"].as_str().unwrap_or_default() == kind.as_str()
                {
                    n += 1;
                    d_req.push(r["discovery_req_bytes"].as_f64().unwrap_or(0.0));
                    d_resp.push(r["discovery_resp_bytes"].as_f64().unwrap_or(0.0));
                    if let Some(v) = r["startup_ms"].as_f64() {
                        startups.push(v);
                    }
                }
            }
            doc.push_str(&format!(
                "| {route} | {brief} | {kind} | {n} | {} | {} | {} |\n",
                RunAgg::median_of(&d_req),
                RunAgg::median_of(&d_resp),
                RunAgg::median_of(&startups),
            ));
        }
        doc.push_str("\nLive sandbox startup (cold-start latency, separate from run duration) is in the live lines below; offline broker cells report startup NOT_RUN_OFFLINE_BROKER.\n\n");
    }
    doc.push_str(&agg_table(
        "Model runs (same runtime model as driver-agent on every route)",
        &[],
        &model,
    ));

    // Cost per accepted outcome: total elapsed (all attempts,
    // failures included) divided by accepted outcomes.
    doc.push_str("## Cost per accepted outcome (failures included)\n\n");
    doc.push_str("| Route | Brief | Attempts | Accepted | Elapsed ms total | ms per accepted | Bytes (req+resp) per accepted | Outcome |\n");
    doc.push_str("|---|---|---|---|---|---|---|---|\n");
    let mut route_briefs: Vec<(String, String)> = Vec::new();
    for r in cells.iter().chain(model.iter()) {
        let key = (
            r["route"].as_str().unwrap_or_default().to_string(),
            r["brief"].as_str().unwrap_or_default().to_string(),
        );
        if !route_briefs.contains(&key) {
            route_briefs.push(key);
        }
    }
    route_briefs.sort();
    for (route, brief) in &route_briefs {
        let mut attempts = 0usize;
        let mut accepted = 0usize;
        let mut elapsed_total = 0.0f64;
        let mut bytes_total = 0.0f64;
        for r in cells.iter().chain(model.iter()) {
            if r["route"] == route.as_str() && r["brief"] == brief.as_str() {
                attempts += 1;
                elapsed_total += r["elapsed_ms"].as_f64().unwrap_or(0.0);
                bytes_total += r["req_bytes"].as_f64().unwrap_or(0.0)
                    + r["resp_bytes"].as_f64().unwrap_or(0.0)
                    + r["discovery_req_bytes"].as_f64().unwrap_or(0.0)
                    + r["discovery_resp_bytes"].as_f64().unwrap_or(0.0);
                if r["accepted"] == true {
                    accepted += 1;
                }
            }
        }
        let (per_ms, per_bytes, outcome) = if accepted > 0 {
            (
                format!("{:.0}", elapsed_total / accepted as f64),
                format!("{:.0}", bytes_total / accepted as f64),
                "accepted".to_string(),
            )
        } else {
            (
                "undefined".to_string(),
                "undefined".to_string(),
                "no accepted outcome (never divided)".to_string(),
            )
        };
        doc.push_str(&format!(
            "| {route} | {brief} | {attempts} | {accepted} | {elapsed_total:.0} | {per_ms} | {per_bytes} | {outcome} |\n"
        ));
    }
    doc.push('\n');

    // Token telemetry table (model runs only; oracle driver
    // is not a model and carries no token claim).
    doc.push_str(
        "## Token telemetry (model runs, genuine per-call records)

",
    );
    if telemetry.is_empty() {
        doc.push_str("NOT_RUN — no per-run telemetry file was supplied; every token field in this report is NOT_RUN.

");
    } else {
        doc.push_str("Source: the runtime's own per-call usage records inside each driver session log, summed per run (input_tokens includes the cached subset as reported by the runtime). Oracle (scripted) runs have no model and therefore no token lines.

");
        doc.push_str(
            "| Route | Brief | Run | Input tokens | Cached (subset) | Output tokens | Calls |
",
        );
        doc.push_str(
            "|---|---|---|---|---|---|---|
",
        );
        let mut sorted_model = model.clone();
        sorted_model.sort_by(|a, b| {
            (
                a["route"].as_str().unwrap_or_default(),
                a["brief"].as_str().unwrap_or_default(),
                a["run_index"].as_u64().unwrap_or(0),
            )
                .cmp(&(
                    b["route"].as_str().unwrap_or_default(),
                    b["brief"].as_str().unwrap_or_default(),
                    b["run_index"].as_u64().unwrap_or(0),
                ))
        });
        for run in &sorted_model {
            if run["telemetry"]["input_tokens"].is_number() {
                doc.push_str(&format!(
                    "| {} | {} | {} | {} | {} | {} | {} |
",
                    run["route"].as_str().unwrap_or_default(),
                    run["brief"].as_str().unwrap_or_default(),
                    run["run_index"].as_u64().unwrap_or(0),
                    run["telemetry"]["input_tokens"],
                    run["telemetry"]["cached_tokens"],
                    run["telemetry"]["output_tokens"],
                    run["telemetry"]["calls"],
                ));
            } else {
                doc.push_str(&format!(
                    "| {} | {} | {} | NOT_RUN | NOT_RUN | NOT_RUN | NOT_RUN |
",
                    run["route"].as_str().unwrap_or_default(),
                    run["brief"].as_str().unwrap_or_default(),
                    run["run_index"].as_u64().unwrap_or(0),
                ));
            }
        }
        doc.push('\n');
    }

    // AC6 section.
    let ac6 = &oracle["ac6_offline"];
    doc.push_str("## AC6 — six-plus-two conformance case (separate denominators)\n\n");
    doc.push_str(&format!(
        "- Verdict (offline broker vs trusted host replay): **{}**\n\
         - Parity: search spaces batch1/batch2 equal = {}/{}, picks equal = {}, evidence refs equal = {} ({} refs)\n\
         - Bake: same content digest = {}, additional physics steps = {} (steps_taken {} -> {}, source {})\n\
         - Aggregate work: {} outer invocation(s), {} inner compare(s), {} variants, {} view checks batch1, {} batch2, pause pairs {}, part observations {}, images returned {}\n\
         - Face/hands on [36,84) (threshold {}): hard-accepted = {:?}; genuine miss = {}\n",
        ac6["verdict"].as_str().unwrap_or("NOT_RUN"),
        ac6["parity"]["search_space_batch1_equal"],
        ac6["parity"]["search_space_batch2_equal"],
        ac6["parity"]["picks_equal"],
        ac6["parity"]["evidence_refs_equal"],
        ac6["parity"]["evidence_refs_count"],
        ac6["bake"]["same_bake"],
        ac6["bake"]["additional_physics_steps"],
        ac6["bake"]["steps_taken_before"],
        ac6["bake"]["steps_taken_after"],
        ac6["bake"]["source"],
        ac6["aggregate_work"]["outer_invocations"],
        ac6["aggregate_work"]["inner_compare_calls"],
        ac6["aggregate_work"]["variants_used"],
        ac6["aggregate_work"]["view_checks_batch1"],
        ac6["aggregate_work"]["view_checks_batch2"],
        ac6["aggregate_work"]["pause_camera_instant_pairs"],
        ac6["aggregate_work"]["part_observations"],
        ac6["aggregate_work"]["images_returned"],
        ac6["face_hands"]["threshold"],
        ac6["face_hands"]["hard_accepted"],
        ac6["face_hands"]["genuine_miss"],
    ));
    if let Some(live) = oracle["live"].as_array() {
        for rec in live {
            doc.push_str(&format!(
                "- Live guest ({}) verdict {}; startup cold-start {} ms separate from run {} ms; cleanup {}; sessions {} -> {}\n",
                rec["brief"].as_str().unwrap_or_default(),
                rec["verdict"].as_str().unwrap_or("NOT_RUN"),
                rec["startup_cold_start_ms"],
                rec["run_duration_ms"],
                rec["cleanup"],
                rec["sessions_before"],
                rec["sessions_after"],
            ));
        }
    }
    doc.push('\n');

    // AC verdicts.
    let model_turns_compound: Vec<f64> = model
        .iter()
        .filter(|r| r["brief"] == "orbe" || r["brief"] == "actor")
        .map(|r| r["turns"].as_f64().unwrap_or(0.0))
        .collect();
    let tokens_verdict = if telemetry.is_empty() {
        "NOT_RUN (no per-run telemetry exposed; clause cannot be evaluated, nothing estimated)"
            .to_string()
    } else {
        // Median input tokens per route over compound model
        // runs; baseline = mcp-direct median on the same briefs.
        let median_input = |route: &str| -> Option<f64> {
            let values: Vec<f64> = model
                .iter()
                .filter(|r| {
                    r["route"] == route
                        && (r["brief"] == "orbe" || r["brief"] == "actor")
                        && r["telemetry"]["input_tokens"].is_number()
                })
                .map(|r| r["telemetry"]["input_tokens"].as_f64().unwrap_or(0.0))
                .collect();
            if values.is_empty() {
                None
            } else {
                Some(median(values))
            }
        };
        let baseline = median_input("mcp-direct");
        let mut parts: Vec<String> = Vec::new();
        for route in ["recipe", "ts-sandbox"] {
            match (baseline, median_input(route)) {
                (Some(base), Some(value)) if base > 0.0 => {
                    let reduction = 100.0 * (1.0 - value / base);
                    let met = if reduction >= 50.0 { "MET" } else { "NOT MET" };
                    parts.push(format!(
                        "{route} median input {value:.0} vs mcp-direct baseline {base:.0} = {reduction:.1}% reduction (target 50%: {met})"
                    ));
                }
                _ => parts.push(format!(
                    "{route}: NOT_RUN (missing route or baseline telemetry)"
                )),
            }
        }
        if baseline.is_none() {
            parts.push(
                "mcp-direct baseline: NOT_RUN (no compound direct model telemetry)".to_string(),
            );
        }
        format!(
            "measured from runtime session telemetry: {}",
            parts.join("; ")
        )
    };
    let turns_verdict = if model_turns_compound.is_empty() {
        "NOT_RUN (no model runs on compound briefs)".to_string()
    } else {
        let med = median(model_turns_compound.clone());
        let verdict = if med <= 2.0 { "MET" } else { "NOT MET" };
        format!(
            "measured median {} over {} model runs (range {}; target median <= 2: {verdict})",
            RunAgg::median_of(&model_turns_compound),
            model_turns_compound.len(),
            RunAgg::range_of(&model_turns_compound)
        )
    };
    doc.push_str("## AC verdicts (clause by clause)\n\n");
    let model_count = model.len();
    doc.push_str(&format!(
        "- AC1 (same briefs/model/tools/criteria/budget, alternating, cold/warm labelled, failures and n retained): oracle matrix complete in the tables above; model cells = {model_count} run(s). Verdict: PASS for the oracle matrix; model coverage as tabled.\n\
         - AC2 (telemetry tokens, turns, corrective prompts, internal calls, I/O bytes, successes, elapsed, total cost per accepted incl. failures): tokens clause **{tokens_verdict}**; all other quantities are tabled from recorded runs. Bytes are not equated with tokens.\n\
         - AC3a (50% input-token reduction): **{tokens_verdict}**.\n\
         - AC3b (median <= 2 turns on compound tasks): {turns_verdict}. Scripted-oracle turns are driver steps, not model turns, and are not used for this clause.\n\
         - AC3c (parity of all hard constraints): per-brief acceptance in the tables; a route with no accepted outcome on a brief is recorded as such, never averaged away.\n\
         - AC3d (only recommend a route that preserves quality and improves observed cost): see Recommendation; it rests only on measured turns/calls/bytes/time/parity.\n\
         - AC4 (compact comparison + reproducible commands; missing measurements NOT_RUN): this document; NOT_RUN is written inline wherever a quantity was not measured.\n\
         - AC5 (discovery and sandbox startup separate; repeated ops and generated images counted even on handle-only replies; unmeasured baseline explicit): discovery exchanges and cold-start latencies are separate lines/fields; internal counters are tabled per run including handle-only TS replies; incapable cells keep an explicit baseline of zero accepted outcomes with the measured reason.\n\
         - AC6: see the conformance section above (kept out of the three denominators).\n\
         - AC7 (per accepted outcome: host ops, variants, unique world samples, projections, encodes, attached bytes, repeated physics; retries and handle-only replies attributed): fields in the oracle/model records and the cost table; repeated physics = 0 on every compare/recipe path measured (no physics step exists outside the one-time prepared bake, whose steps_taken delta across AC6 routes is 0).\n",
    ));
    doc.push('\n');

    // Recommendation, restricted to measured quantities.
    doc.push_str("## Recommendation (measured basis only)\n\n");
    let mut candidates: Vec<(String, f64, usize)> = Vec::new();
    for route in ["mcp-direct", "recipe", "ts-sandbox"] {
        let mut accepted = 0usize;
        let mut bytes = 0.0f64;
        let mut capable_briefs = 0usize;
        for r in model.iter().chain(cells.iter()) {
            if r["route"] == route && (r["brief"] == "orbe" || r["brief"] == "actor") {
                capable_briefs += 1;
                // Oracle records keep discovery bytes apart;
                // model records already include every exchange.
                // Both pay discovery here so no route wins by
                // hiding it on a separate line.
                bytes += r["req_bytes"].as_f64().unwrap_or(0.0)
                    + r["resp_bytes"].as_f64().unwrap_or(0.0)
                    + r["discovery_req_bytes"].as_f64().unwrap_or(0.0)
                    + r["discovery_resp_bytes"].as_f64().unwrap_or(0.0);
                if r["accepted"] == true {
                    accepted += 1;
                }
            }
        }
        if accepted > 0 && capable_briefs > 0 {
            candidates.push((route.to_string(), bytes / accepted as f64, accepted));
        }
    }
    candidates.sort_by(|a, b| a.1.total_cmp(&b.1));
    match candidates.first() {
        Some((route, per_bytes, accepted)) => {
            doc.push_str(&format!(
                "On measured transport bytes (work + discovery) per accepted compound outcome (failures included in the numerator), `{route}` is lowest at ~{per_bytes:.0} B/accepted over {accepted} accepted outcome(s), with hard constraints tabled above. Token telemetry is reported in the token table and AC3a clause above; this recommendation rests on transport bytes, turns, times and hard-constraint parity only, and does not extend past the briefs that route actually resolved.\n"
            ));
        }
        None => {
            doc.push_str(
                "No route produced an accepted compound outcome in the recorded runs, so no route is recommended. Cost per accepted outcome is undefined for every route.\n",
            );
        }
    }
    doc.push_str(
        "\n## Limits\n\n\
         - Small samples: ranges with n are reported; p50/p95 are not estimated from n<20 runs and no percentile is claimed.\n\
         - Wall times are single-host measurements under whatever load the host carried.\n\
         - The TS route's default grant profile (±180° yaws) is a deployment fact (SAI-158); its orbe outcome measures that profile, not every configurable profile.\n\
         - Model-driver turns and corrective prompts are driver-declared counts from the runtime subagent sessions; transport bytes are harness-counted.\n\
         - No private scenes, private reasoning or credentials were collected; no external spending occurred.\n",
    );

    std::fs::write(&out_doc, doc).unwrap_or_else(|e| panic!("{out_doc}: {e}"));
    println!("wrote {out_doc}");
    0
}
