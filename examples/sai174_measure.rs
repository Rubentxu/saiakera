//! SAI-174 consumer measurement harness (not a test gate):
//! deterministic output oracles first, then the same harness
//! measures the authorized model runs (`--live` for the real
//! OpenSandbox guest route; model-driver evidence JSONL files
//! are aggregated by `--report`).
//!
//! Routes, all over the same three briefs with the same hard
//! criteria (doc-007):
//!
//! - `cli` (SAI-209): the scripted agent drives the installed
//!   binary's own commands (`clock-range` for the clock brief;
//!   a measured `capabilities --route` probe for briefs whose
//!   published door is the MCP recipe tool, recorded
//!   `INCAPABLE` with that answer as evidence).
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
//! three denominators: every record carries a `cell_class`
//! (`benchmark` or `conformance-control`) and a unique
//! immutable `attempt_id`, and report aggregation excludes
//! conformance records structurally (by class and by brief),
//! never by convention.
//!
//! Tokens are never estimated from bytes: every record
//! carries `"tokens": "NOT_RUN"` unless genuine per-run
//! provider telemetry is supplied to `--report` and joined
//! by `attempt_id` only (SAI-199). There is deliberately no
//! fallback join by (route, brief, position): a positional
//! key silently collapses distinct runs onto one usage row.
//!
//! SAI-209 pilot rule (published before any pilot round runs;
//! `--oracle` prints it as the `sai209_rule` evidence line and
//! embeds it in the output JSON, and the generated report
//! repeats it verbatim — see [`sai209_rule`]):
//! same fixtures, evidence, budget and scripted driver on
//! every route; a cell earns a directional recommendation
//! only with at least three paired attempts per kind on every
//! compared route and at least one acceptance each; clock
//! acceptance costs zero rendered frames on every route; the
//! Orbe marker picks and the Lur settled beats are protected
//! cues of acceptance, not decoration; live Code Mode spend
//! stops at the first failed probe (at most three Orbe
//! attempts, one verification profile and one AC6
//! conformance run — five sessions total, 300 s per attempt).
//! Routes that cannot express a brief, or that stay below the
//! paired-attempt gate, are reported unsupported/BLOCKED for
//! that cell with their measured reason — never simulated.
//!
//! Usage:
//!
//! ```text
//! cargo build --release --locked --features mcp,opensandbox --bin saiakera
//! cargo run --release --locked --features opensandbox --example sai174_measure -- \
//!   --oracle --bin target/release/saiakera --rounds 3 --out target/sai174-oracle.json
//! SAI157_OPENSANDBOX_ENDPOINT=http://127.0.0.1:18099 \
//!   cargo run --release --locked --features opensandbox --example sai174_measure -- \
//!   --oracle --live --bin target/release/saiakera --rounds 3 --out target/sai174-oracle.json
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
    /// JSON-RPC level success (no top-level `error`).
    rpc_ok: bool,
    /// Domain/tool level failure (`result.isError`, or a broker
    /// envelope with `ok == false`). Kept separate from
    /// `rpc_ok`: transport success never implies tool success.
    tool_is_error: bool,
    response: Value,
}

/// Execution path actually taken for a (route, brief), so the
/// report distinguishes discovery-only differences (same path,
/// different discovery spend) from different execution paths.
fn execution_path(route: &str, brief: &str) -> &'static str {
    match (route, brief) {
        (_, "ac6") => "broker 6+2 compare (conformance)",
        ("cli", "clock") => "CLI clock-range invocation",
        ("cli", _) => "discovery probe (incapable)",
        ("mcp-direct", "clock") => "granular MCP clock read",
        ("recipe", "clock") | ("ts-sandbox", "clock") => "discovery probe (incapable)",
        ("mcp-direct", _) => "recipe invocation via granular MCP calls",
        ("recipe", _) => "recipe invocation",
        ("ts-sandbox-live", _) => "live-guest policy snippet",
        ("ts-sandbox", _) => "broker compare policy (offline)",
        _ => "unknown",
    }
}

fn oracle_attempt_id(route: &str, brief: &str, kind: &str, spawn_idx: usize) -> String {
    format!("oracle:{route}:{brief}:{kind}:spawn{spawn_idx}")
}

/// SAI-209 predeclared pilot rule, published (emitted as the
/// first `--oracle` evidence line and repeated in the
/// generated report) BEFORE any pilot round runs. Changing
/// any field after seeing results invalidates the pilot;
/// the report's per-cell gate reads these same values.
const SAI209_MIN_PAIRED_PER_KIND: usize = 3;
const SAI209_LIVE_MAX_ORBE_ATTEMPTS: usize = 3;
const SAI209_LIVE_MAX_SESSIONS: usize = 5;

fn sai209_rule() -> Value {
    json!({
        "schema": "sai209-pilot-rule.v1",
        "published_before_runs": true,
        "same_inputs_evidence_budget_model": "one scripted-oracle driver, the walk-rehearsal film fixture for clock, intent seed 7 for orbe, the evade-and-fall brief intent for actor; tokens NOT_RUN (no per-run provider telemetry exists for a scripted driver; bytes are never equated with tokens)",
        "acceptance": {
            "clock": "worlds for montage [41,56) equal [41,42,42,42,42,42,42,42,42,42,42,42,42,42,43], pause [42,54) at world 42 shot B, no image attached, zero rendered frames (renders == 0) on every route",
            "orbe": "ok, status review, exactly 2 picks with marker pick ids [yaw+0, yaw+135] preserved, projections == 1428, images_encoded == 0",
            "actor": "ok, actor Lur, hold [36,84), settled beats preserved (settle at 84, rest at 95), images_encoded == 0",
        },
        "paired_gate": format!("a directional per-cell recommendation requires >= {SAI209_MIN_PAIRED_PER_KIND} paired attempts per kind (same spawn rounds, same fixtures) and >= 1 acceptance on every compared route; otherwise the cell reports no directional recommendation with its reason"),
        "stop_condition": "live Code Mode spend stops at the first failed Orbe probe (no verification profile, no further sessions); no extra oracle rounds are added beyond the declared rounds to reach the gate",
        "per_attempt_limits": format!("oracle rounds are fixed at spawn time (pilot: 3); live attempts capped at {SAI209_LIVE_MAX_ORBE_ATTEMPTS} Orbe runs + 1 verification profile + 1 AC6 conformance run = {SAI209_LIVE_MAX_SESSIONS} sessions total, command timeout 300 s per live attempt; zero builds, installs or bespoke engines per attempt on the installed author path"),
        "unsupported_reporting": "a route that cannot express a brief is recorded INCAPABLE from its measured discovery answer and reported separately per cell, never ranked and never simulated",
        "eligible_cells": {
            "clock": ["cli", "mcp-direct"],
            "orbe": ["mcp-direct", "recipe"],
            "actor": ["mcp-direct", "recipe"],
            "typed_code_mode": "offline broker cells are failed-work evidence only; live sessions rank only behind a clean verification profile (SAI-203 projection verified), else BLOCKED",
        },
    })
}

/// Structural conformance test: an explicit conformance class or
/// the AC6 brief can never enter benchmark denominators, token
/// medians, cost tables or route ranking — whatever other
/// fields a record carries.
fn is_conformance(r: &Value) -> bool {
    r["cell_class"].as_str() == Some("conformance-control")
        || r["cell"].as_str() == Some("ac6")
        || r["brief"].as_str() == Some("ac6")
        || r["attempt_id"]
            .as_str()
            .is_some_and(|id| id.starts_with("conformance:"))
}

fn benchmark_only<'a>(runs: &'a [Value]) -> Vec<&'a Value> {
    runs.iter().filter(|r| !is_conformance(r)).collect()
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
        let rpc_ok = response.get("error").is_none();
        let tool_is_error = response
            .pointer("/result/isError")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        Exchange {
            label: label.to_string(),
            tool: method.to_string(),
            req_bytes,
            resp_bytes: line.len(),
            ms: elapsed,
            rpc_ok,
            tool_is_error,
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
        "rpc_ok": ex.rpc_ok, "tool_is_error": ex.tool_is_error,
        "ok": ex.rpc_ok && !ex.tool_is_error,
    })
}

fn error_counts(exchanges: &[Exchange]) -> (usize, usize) {
    (
        exchanges.iter().filter(|e| e.tool_is_error).count(),
        exchanges.iter().filter(|e| !e.rpc_ok).count(),
    )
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
    clock_outcome_body(structured(last), last.response.to_string().contains("data:image"))
}

/// Shared clock gate (SAI-209): MCP `structuredContent` and CLI
/// stdout are different envelopes over the same
/// `saiakera.film.clock-range.v1` body, so acceptance reads the
/// body identically on both routes. `has_image` is the caller's
/// attached-image check over its whole response.
fn clock_outcome_body(body: &Value, has_image: bool) -> CellOutcome {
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
    let no_image = !has_image;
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
    let pick_ids: Vec<String> = picks
        .iter()
        .filter_map(|p| find_string(p, "id"))
        .collect();
    // SAI-209 protected cue: the marker picks of the seed-7
    // orrery plan (yaw+0 show-transit, yaw+135 clear-subject)
    // must survive at the published sweep — a review with two
    // different picks is not the same accepted shot.
    let marker_ok = pick_ids == ["yaw+0", "yaw+135"];
    let accepted = envelope["ok"] == true
        && status.as_deref() == Some("review")
        && picks.len() == 2
        && marker_ok
        && images == 0
        && projections == 1428;
    CellOutcome {
        accepted,
        verdict: if accepted { "PASS" } else { "FAIL" },
        summary: json!({
            "status": status, "picks": picks.len(), "pick_ids": pick_ids,
            "marker_pick_ids_ok": marker_ok,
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
    // SAI-209 protected cue: the settled action must survive —
    // the evade beats settle at frame 84 and rest at 95, so a
    // plan that merely holds [36,84) without settling is not
    // the same accepted Lur action.
    let beats = result["beats"].clone();
    let has_beat = |name: &str, frame: u64| {
        beats
            .as_array()
            .is_some_and(|bs| bs.iter().any(|b| b[0] == name && b[1] == frame))
    };
    let settled_ok = has_beat("settle", 84) && has_beat("rest", 95);
    let images = internal["images_encoded"].as_u64().unwrap_or(u64::MAX);
    let accepted =
        envelope["ok"] == true && hold_ok && actor_ok && settled_ok && images == 0;
    CellOutcome {
        accepted,
        verdict: if accepted { "PASS" } else { "FAIL" },
        summary: json!({
            "hold": result["hold"], "hold_ok": hold_ok, "actor_ok": actor_ok,
            "beats": beats, "settled_ok": settled_ok,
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

/// Agent glue lines per (route, brief): non-blank lines of the
/// route-specific sequence functions in this file (shared
/// transport — `McpClient`, `BrokerClient`, process runners —
/// excluded), counted at the pilot revision. The installed
/// author path itself ships zero bespoke engines and zero
/// installs; this counts only the harness sequences that
/// drive each installed door.
fn glue_lines(route: &str, brief: &str) -> usize {
    match (route, brief) {
        ("cli", "clock") => 31,
        ("cli", _) => 48,
        ("mcp-direct", "clock") => 27,
        ("mcp-direct", "orbe") => 14,
        ("mcp-direct", "actor") => 10,
        ("recipe", "clock") => 22,
        ("recipe", _) => 21,
        ("ts-sandbox", "orbe") => 53,
        ("ts-sandbox", _) => 50,
        _ => 0,
    }
}

/// Time to first useful answer (SAI-209): elapsed wall time
/// from route start until the first work exchange completes —
/// setup (process start) + discovery + first work exchange.
/// An incapable probe's useful answer is its verdict, so its
/// TTFU is the full probe time.
fn ttfu_ms(startup_ms: f64, discovery: &[Exchange], work: &[Exchange]) -> f64 {
    startup_ms
        + discovery.iter().map(|e| e.ms).sum::<f64>()
        + work.first().map(|e| e.ms).unwrap_or(0.0)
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
    let (tool_errors, rpc_errors) = error_counts(work);
    let (d_tool_errors, d_rpc_errors) = error_counts(discovery);
    json!({
        "route": route, "brief": brief, "driver": "scripted-oracle",
        "attempt_id": oracle_attempt_id(route, brief, kind, spawn_idx),
        "cell_class": "benchmark",
        "execution_path": execution_path(route, brief),
        "tool_errors": tool_errors + d_tool_errors,
        "rpc_errors": rpc_errors + d_rpc_errors,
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
        "setup_ms": startup_ms,
        "ttfu_ms": ttfu_ms(startup_ms, discovery, work),
        "glue_lines": glue_lines(route, brief),
        "retries": 0,
        "environments": 0,
        "renders": outcome.internal["images_encoded"].as_u64().unwrap_or(0),
        "builds_per_attempt": 0,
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
// CLI route (SAI-209): the scripted agent drives the installed
// binary's own commands. Each invocation is a fresh process, so
// startup is inside its wall time; cold passes pay one measured
// `capabilities --route` discovery, warm passes reuse it. The
// clock brief runs the real `clock-range` door over the same
// film fixture as MCP; briefs whose published door is the MCP
// recipe tool are probed, never forced through a bespoke CLI
// engine (there is none on the installed path).
// ---------------------------------------------------------------------

struct CliRun {
    exchange: Exchange,
    stdout: String,
    exit_code: i32,
}

fn run_cli(binary: &Path, label: &str, tool: &str, args: &[&str]) -> CliRun {
    let t = Instant::now();
    let output = Command::new(binary)
        .args(args)
        .stdin(Stdio::null())
        .output()
        .unwrap_or_else(|e| panic!("run {} {}: {e}", binary.display(), args.join(" ")));
    let elapsed = ms(t);
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    let parsed: Value = serde_json::from_str(stdout.trim()).unwrap_or(Value::Null);
    let exit_code = output.status.code().unwrap_or(-1);
    CliRun {
        exchange: Exchange {
            label: label.to_string(),
            tool: tool.to_string(),
            req_bytes: args.iter().map(|a| a.len() + 1).sum(),
            resp_bytes: output.stdout.len() + output.stderr.len(),
            ms: elapsed,
            rpc_ok: true,
            tool_is_error: exit_code != 0,
            response: parsed,
        },
        stdout,
        exit_code,
    }
}

fn cli_clock_seq(
    binary: &Path,
    film_path: &Path,
    discovered: &mut bool,
) -> (Vec<Exchange>, Vec<Exchange>, CellOutcome) {
    let mut discovery = Vec::new();
    if !*discovered {
        let disc = run_cli(
            binary,
            "cli-discover-route-clock",
            "capabilities --route",
            &["capabilities", "--route", "clock range film"],
        );
        *discovered = true;
        discovery.push(disc.exchange);
    }
    let film = film_path.to_string_lossy().into_owned();
    let work_run = run_cli(
        binary,
        "cli-clock-range",
        "clock-range",
        &["clock-range", &film, "41", "56"],
    );
    let has_image = work_run.stdout.contains("data:image");
    let mut outcome = clock_outcome_body(&work_run.exchange.response, has_image);
    if work_run.exit_code != 0 {
        outcome.accepted = false;
        outcome.verdict = "FAIL";
    }
    (discovery, vec![work_run.exchange], outcome)
}

fn cli_incapable_probe(binary: &Path, brief: &str) -> (Vec<Exchange>, Vec<Exchange>, CellOutcome) {
    let text = if brief == "orbe" {
        "orrery compare camera"
    } else {
        "evade fall rooftop lur"
    };
    let probe = run_cli(
        binary,
        "cli-discover-routeprobe",
        "capabilities --route",
        &["capabilities", "--route", text],
    );
    let body = &probe.exchange.response;
    let next_action = find_string(body, "next_action").unwrap_or_default();
    let recipe_id = find_string(body, "recipe_id").unwrap_or_default();
    // The published next action names either the MCP recipe
    // door (`saiakera_run_recipe {…}`) or the typed SDK form
    // (`sai.direct(…)`); neither is a CLI invocation. Measured
    // from the answer text, never assumed.
    let door_is_mcp = next_action.contains("saiakera_run_recipe")
        || next_action.contains("sai.direct");
    let outcome = if probe.exit_code == 0 && door_is_mcp {
        CellOutcome {
            accepted: false,
            verdict: "INCAPABLE",
            summary: json!({
                "recipe_id": recipe_id,
                "next_action": next_action,
                "door_is_mcp_recipe": true,
                "reason": "the published route for this brief names the MCP recipe door (saiakera_run_recipe); no CLI invocation expands the intent on the installed path",
            }),
            internal: json!({"host_operations": 0, "encodings": 0, "images_encoded": 0}),
        }
    } else {
        CellOutcome {
            accepted: false,
            verdict: "FAIL",
            summary: json!({
                "recipe_id": recipe_id,
                "next_action": next_action,
                "exit_code": probe.exit_code,
                "reason": "route probe did not publish an MCP-recipe door; recorded FAIL rather than assumed incapable",
            }),
            internal: json!({"host_operations": 0, "encodings": 0, "images_encoded": 0}),
        }
    };
    (Vec::new(), vec![probe.exchange], outcome)
}

#[allow(clippy::too_many_arguments)]
fn cli_cell_record(
    brief: &str,
    kind: &str,
    spawn_idx: usize,
    discovery: &[Exchange],
    work: &[Exchange],
    outcome: &CellOutcome,
) -> Value {
    let (req, resp, total_ms) = sum_exchanges(work);
    let (d_req, d_resp, d_ms) = sum_exchanges(discovery);
    let (tool_errors, rpc_errors) = error_counts(work);
    let (d_tool_errors, d_rpc_errors) = error_counts(discovery);
    json!({
        "route": "cli", "brief": brief, "driver": "scripted-cli-oracle",
        "attempt_id": oracle_attempt_id("cli", brief, kind, spawn_idx),
        "cell_class": "benchmark",
        "execution_path": execution_path("cli", brief),
        "tool_errors": tool_errors + d_tool_errors,
        "rpc_errors": rpc_errors + d_rpc_errors,
        "kind": kind, "spawn": spawn_idx,
        "startup_ms": work.first().map(|e| e.ms).unwrap_or(0.0),
        "tokens": "NOT_RUN",
        "discovery_exchanges": discovery.iter().map(exchange_json).collect::<Vec<_>>(),
        "discovery_req_bytes": d_req, "discovery_resp_bytes": d_resp,
        "discovery_ms": d_ms,
        "exchanges": work.iter().map(exchange_json).collect::<Vec<_>>(),
        "turns": discovery.len() + work.len(),
        "work_turns": work.len(),
        "req_bytes": req, "resp_bytes": resp, "elapsed_ms": total_ms,
        "setup_ms": work.first().map(|e| e.ms).unwrap_or(0.0),
        "ttfu_ms": ttfu_ms(0.0, discovery, work),
        "glue_lines": glue_lines("cli", brief),
        "retries": 0,
        "environments": 0,
        "renders": outcome.internal["images_encoded"].as_u64().unwrap_or(0),
        "builds_per_attempt": 0,
        "accepted": outcome.accepted, "verdict": outcome.verdict,
        "outcome": outcome.summary, "internal": outcome.internal,
    })
}

/// One CLI cell: cold pass (discovery paid) then warm pass
/// (discovery reused), mirroring the MCP cell labelling.
fn run_cli_cell(binary: &Path, brief: &str, spawn_idx: usize) -> Vec<Value> {
    let film_root = (brief == "clock").then(clock_film_root);
    let film_path = film_root.as_ref().map(|r| r.join("film.json"));
    let mut discovered = false;
    let mut records = Vec::new();
    for kind in ["cold", "warm"] {
        let (discovery, work, outcome) = if brief == "clock" {
            cli_clock_seq(binary, film_path.as_ref().expect("clock film"), &mut discovered)
        } else {
            cli_incapable_probe(binary, brief)
        };
        records.push(cli_cell_record(brief, kind, spawn_idx, &discovery, &work, &outcome));
    }
    if let Some(root) = &film_root {
        let _ = std::fs::remove_dir_all(root);
    }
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
        // Broker envelopes are not JSON-RPC: transport always
        // succeeded here; a domain failure is `ok == false`.
        let tool_is_error = value.get("ok").and_then(Value::as_bool) == Some(false);
        self.exchanges.push(Exchange {
            label: label.to_string(),
            tool: func.to_string(),
            req_bytes: body.len(),
            resp_bytes,
            ms: elapsed,
            rpc_ok: true,
            tool_is_error,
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
    let (tool_errors, rpc_errors) = error_counts(&client.exchanges);
    let mut ttfu_acc = 0.0f64;
    let mut ttfu = total_ms;
    for ex in &client.exchanges {
        ttfu_acc += ex.ms;
        if ex.tool == "compare" {
            ttfu = ttfu_acc;
            break;
        }
    }
    json!({
        "route": "ts-sandbox", "brief": "orbe", "driver": "scripted-oracle-offline-broker",
        "attempt_id": oracle_attempt_id("ts-sandbox", "orbe", kind, spawn_idx),
        "cell_class": "benchmark",
        "execution_path": execution_path("ts-sandbox", "orbe"),
        "tool_errors": tool_errors, "rpc_errors": rpc_errors,
        "kind": kind, "spawn": spawn_idx,
        "startup_ms": "NOT_RUN_OFFLINE_BROKER",
        "tokens": "NOT_RUN",
        "exchanges": client.exchanges.iter().map(exchange_json).collect::<Vec<_>>(),
        "turns": client.exchanges.len(),
        "req_bytes": req, "resp_bytes": resp, "elapsed_ms": total_ms,
        "setup_ms": "NOT_RUN_OFFLINE_BROKER",
        "ttfu_ms": ttfu,
        "glue_lines": glue_lines("ts-sandbox", "orbe"),
        "retries": 0,
        "environments": 0,
        "renders": snapshot.images_returned,
        "builds_per_attempt": 0,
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
    let (tool_errors, rpc_errors) = error_counts(&client.exchanges);
    json!({
        "route": "ts-sandbox", "brief": brief, "driver": "scripted-oracle-offline-broker",
        "attempt_id": oracle_attempt_id("ts-sandbox", brief, kind, spawn_idx),
        "cell_class": "benchmark",
        "execution_path": execution_path("ts-sandbox", brief),
        "tool_errors": tool_errors, "rpc_errors": rpc_errors,
        "kind": kind, "spawn": spawn_idx,
        "startup_ms": "NOT_RUN_OFFLINE_BROKER",
        "tokens": "NOT_RUN",
        "exchanges": client.exchanges.iter().map(exchange_json).collect::<Vec<_>>(),
        "turns": client.exchanges.len(),
        "req_bytes": req, "resp_bytes": resp, "elapsed_ms": total_ms,
        "setup_ms": "NOT_RUN_OFFLINE_BROKER",
        "ttfu_ms": total_ms,
        "glue_lines": glue_lines("ts-sandbox", brief),
        "retries": 0,
        "environments": 0,
        "renders": 0,
        "builds_per_attempt": 0,
        "accepted": false, "verdict": "INCAPABLE",
        "outcome": {"operations": operations, "reason": reason},
        "internal": {"host_operations": 1, "encodings": 0, "images_encoded": 0},
    })
}

#[cfg(not(feature = "opensandbox"))]
fn ts_cell_unavailable(brief: &str, kind: &str, spawn_idx: usize) -> Value {
    json!({
        "route": "ts-sandbox", "brief": brief, "driver": "scripted-oracle",
        "attempt_id": oracle_attempt_id("ts-sandbox", brief, kind, spawn_idx),
        "cell_class": "benchmark",
        "execution_path": execution_path("ts-sandbox", brief),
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
        "attempt_id": "conformance:ac6-six-plus-two-offline",
        "cell_class": "conformance-control",
        "execution_path": execution_path("ts-sandbox", "ac6"),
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
        "attempt_id": "conformance:ac6-six-plus-two-offline",
        "cell_class": "conformance-control",
        "execution_path": execution_path("ts-sandbox", "ac6"),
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
                "cell": brief,
                "cell_class": if brief == "ac6" { "conformance-control" } else { "benchmark" },
                "execution_path": execution_path("ts-sandbox-live", brief),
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
        "attempt_id": format!("live:{brief}:{}", outcome.record.session_id),
        "cell": brief,
        "cell_class": if brief == "ac6" { "conformance-control" } else { "benchmark" },
        "execution_path": execution_path("ts-sandbox-live", brief),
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
        "glue_lines": snippet.lines().filter(|l| !l.trim().is_empty()).count(),
        "environments": 1,
        "retries": 0,
        "ttfu_ms": wall_ms,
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
        "cell": brief,
        "cell_class": if brief == "ac6" { "conformance-control" } else { "benchmark" },
        "execution_path": execution_path("ts-sandbox-live", brief),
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

/// SAI-209 live gate: one disposable-host verification
/// profile (the SAI-158/203 shape — inert tail session under
/// the broker-only stance, strict read-back, confirmed
/// cleanup), then the isolated-route projection computed
/// under a grant carrying that evidence. Only a `verified`
/// projection makes later live attempts rankable; anything
/// else stays BLOCKED with the measured state recorded.
#[cfg(feature = "opensandbox")]
fn live_verify_profile() -> Value {
    use saiakera::codemode::{
        isolated_verification, verify_code_mode_profile, DEFAULT_BROKER_TARGET_IP,
    };
    use saiakera::sandbox::{confirm_gone, count_sessions};
    let config = match live_config() {
        Ok(c) => c,
        Err(diag) => return json!({"verdict": "NOT_RUN", "diagnosis": diag}),
    };
    let before = count_sessions(&config).unwrap_or(usize::MAX);
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("ephemeral port");
    let port = listener.local_addr().expect("addr").port();
    drop(listener);
    match verify_code_mode_profile(&config, DEFAULT_BROKER_TARGET_IP, port) {
        Ok(profile) => {
            let gone = confirm_gone(&config, &profile.session_id).unwrap_or(false);
            let after = count_sessions(&config).unwrap_or(usize::MAX);
            let mut grant = saiakera::discovery::DiscoveryGrant::cli();
            grant.isolated_endpoint = Some(config.endpoint.clone());
            grant.isolated_verification = Some(isolated_verification(&profile));
            let projection = saiakera::discovery::isolated_route_projection(&grant);
            let verified = projection["state"] == "verified" && projection["callable"] == true;
            let verdict = if gone && before == after && verified {
                "PASS"
            } else {
                "FAIL"
            };
            evidence(
                "sai209_verification",
                json!({
                    "verdict": verdict, "session_id": profile.session_id,
                    "projection_state": projection["state"],
                    "callable": projection["callable"],
                    "sessions_before": before, "sessions_after": after,
                    "tokens": "NOT_RUN",
                }),
            );
            json!({
                "verdict": verdict,
                "session_id": profile.session_id,
                "endpoint": profile.endpoint,
                "image_by_digest": profile.image_by_digest,
                "recipe_digest": profile.recipe_digest,
                "policy_mode": profile.policy_mode,
                "enforcement_mode": profile.enforcement_mode,
                "backend_type": profile.backend_type,
                "confirm_gone": gone,
                "sessions_before": before, "sessions_after": after,
                "projection": projection,
            })
        }
        Err(e) => json!({"verdict": "FAIL", "code": e.code, "message": e.message}),
    }
}

fn run_oracle(binary: &Path, rounds: usize, live: bool) -> Value {
    // SAI-209 first check: the rule is published (evidence line
    // + output field) before a single pilot round runs.
    evidence("sai209_rule", sai209_rule());
    let mut cells: Vec<Value> = Vec::new();
    // Alternating route order per brief (cold inherited order is
    // still labelled per record; spawns repeat the same order).
    for spawn_idx in 0..rounds {
        for brief in ["clock", "orbe", "actor"] {
            cells.extend(run_cli_cell(binary, brief, spawn_idx));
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
    let mut sai209_verification = Value::Null;
    if live {
        #[cfg(feature = "opensandbox")]
        {
            // SAI-209 stop condition: the first live Orbe probe
            // gates all further live spend. On failure the
            // pilot records the probe and stops — no
            // verification profile, no extra sessions.
            let probe = live_run("orbe", POLICY_SNIPPET, orrery_grant());
            let probe_pass = probe["verdict"] == "PASS" && probe["accepted"] == true;
            live_records.push(probe);
            if probe_pass {
                sai209_verification = live_verify_profile();
                for _ in 1..SAI209_LIVE_MAX_ORBE_ATTEMPTS {
                    live_records.push(live_run("orbe", POLICY_SNIPPET, orrery_grant()));
                }
                let (_, doc) = prepare_evade();
                let subject = evade_subject(&doc);
                let grant = saiakera::codemode::CodeModeGrant::new(doc, subject, 7);
                live_records.push(live_run("ac6", POLICY_SNIPPET, grant));
            } else {
                evidence(
                    "sai209_live_stop",
                    json!({
                        "verdict": "STOP",
                        "reason": "first live Orbe probe did not pass; per the published stop condition no verification profile or further live session was constructed",
                        "live_sessions_constructed": 1,
                        "tokens": "NOT_RUN",
                    }),
                );
            }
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
                "attempt_id": cell["attempt_id"], "cell_class": cell["cell_class"],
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
        "sai209_rule": sai209_rule(),
        "sai209_verification": sai209_verification,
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
    let mut ordinals: std::collections::HashMap<(String, String), u64> =
        std::collections::HashMap::new();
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
        // Live TS model runs: one line per invocation. The AC6
        // cell stays brief "ac6" with class conformance-control:
        // it is never remapped onto the actor benchmark brief
        // (SAI-199: that remap let a conformance control win as
        // an actor attempt).
        let live_lines: Vec<&Value> = lines.iter().filter(|l| l["type"] == "live_run").collect();
        if !live_lines.is_empty() {
            for (idx, line) in live_lines.iter().enumerate() {
                let cell = line["cell"].as_str().unwrap_or("orbe").to_string();
                let brief = cell.clone();
                let pick = line["guest_result"]["pick"].as_str().unwrap_or_default();
                let attempt_id = line["attempt_id"].clone();
                let cell_class = if cell == "ac6" {
                    "conformance-control"
                } else {
                    line["cell_class"].as_str().unwrap_or("benchmark")
                };
                let exec_path = line["execution_path"]
                    .as_str()
                    .map(str::to_string)
                    .unwrap_or_else(|| execution_path("ts-sandbox", &brief).to_string());
                runs.push(json!({
                    "route": "ts-sandbox", "brief": brief, "cell": cell,
                    "cell_class": cell_class,
                    "attempt_id": attempt_id,
                    "execution_path": exec_path,
                    "driver": "model-subagent-live-invocation",
                    "source_file": path.to_string_lossy(), "run_index": idx,
                    "turns": 1,
                    "corrective_prompts": idx,
                    "retries": Value::Null,
                    "tool_errors": Value::Null, "rpc_errors": Value::Null,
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
        let mut retries = Value::Null;
        let mut attempt_id = Value::Null;
        let mut cell_class = "benchmark".to_string();
        let mut tool_errors: Option<u64> = None;
        let mut rpc_errors: Option<u64> = None;
        for line in &lines {
            match line["type"].as_str() {
                Some("run_start") => {
                    route = line["route"].as_str().unwrap_or_default().to_string();
                    brief = line["brief"].as_str().unwrap_or_default().to_string();
                    if line["attempt_id"].is_string() {
                        attempt_id = line["attempt_id"].clone();
                    }
                    if let Some(c) = line["cell_class"].as_str() {
                        cell_class = c.to_string();
                    }
                }
                Some("exchange") => {
                    req += line["req_bytes"].as_u64().unwrap_or(0);
                    resp += line["resp_bytes"].as_u64().unwrap_or(0);
                    elapsed += line["ms"].as_f64().unwrap_or(0.0);
                    if line["tool_is_error"].is_boolean() {
                        let n = tool_errors.get_or_insert(0);
                        if line["tool_is_error"] == true {
                            *n += 1;
                        }
                    }
                    if line["rpc_ok"].is_boolean() {
                        let n = rpc_errors.get_or_insert(0);
                        if line["rpc_ok"] == false {
                            *n += 1;
                        }
                    }
                }
                Some("outcome") => {
                    route = line["route"].as_str().unwrap_or_default().to_string();
                    brief = line["brief"].as_str().unwrap_or_default().to_string();
                    if line["attempt_id"].is_string() {
                        attempt_id = line["attempt_id"].clone();
                    }
                    if let Some(c) = line["cell_class"].as_str() {
                        cell_class = c.to_string();
                    }
                    turns = line["turns_declared_by_driver"].as_f64().unwrap_or(0.0);
                    corrective = line["corrective_prompts_declared_by_driver"]
                        .as_f64()
                        .unwrap_or(0.0);
                    if line["retries_declared_by_driver"].is_number() {
                        retries = line["retries_declared_by_driver"].clone();
                    }
                    outcome = line.clone();
                }
                _ => {}
            }
        }
        if brief == "ac6"
            || attempt_id
                .as_str()
                .is_some_and(|id| id.starts_with("conformance:"))
        {
            cell_class = "conformance-control".to_string();
        }
        // Display ordinal only (sorted file order per route+brief);
        // never a join key (SAI-199 removed the positional join).
        let ordinal_key = (route.clone(), brief.clone());
        let run_index = {
            let n = ordinals.entry(ordinal_key).or_insert(0);
            let v = *n;
            *n += 1;
            v
        };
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
        let exec_path = execution_path(&route, &brief);
        runs.push(json!({
            "route": route, "brief": brief, "cell": brief,
            "cell_class": cell_class,
            "attempt_id": attempt_id,
            "execution_path": exec_path,
            "tool_errors": tool_errors.map(Value::from).unwrap_or(Value::Null),
            "rpc_errors": rpc_errors.map(Value::from).unwrap_or(Value::Null),
            "retries": retries,
            "driver": "model-subagent(same-runtime-model)",
            "source_file": path.to_string_lossy(), "run_index": run_index,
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

/// Outcome of joining per-run telemetry onto model attempts by
/// `attempt_id` only (SAI-199 AC1). Every loss mode is counted,
/// never silently resolved by picking a winner.
#[derive(Default, Debug, PartialEq)]
struct JoinHealth {
    joined: usize,
    missing_telemetry: usize,
    missing_attempt_id: usize,
    duplicate_model_ids: usize,
    duplicate_telemetry_ids: usize,
    legacy_telemetry_rows: usize,
    orphan_telemetry_rows: usize,
}

/// Attach genuine telemetry to each model run by its unique
/// immutable `attempt_id`. Missing IDs, missing telemetry and
/// duplicate IDs on either side are detected and left unjoined
/// (`join_status` on the run); telemetry rows without an
/// `attempt_id` are legacy orphans and are never joined by a
/// positional (route, brief, index) fallback — that fallback is
/// what collapsed two distinct runs (111 and 999 input tokens)
/// onto a single usage row.
fn join_telemetry(model: &mut [Value], telemetry_runs: &[Value]) -> JoinHealth {
    let mut health = JoinHealth::default();
    let mut by_id: std::collections::HashMap<String, Value> = std::collections::HashMap::new();
    let mut ambiguous: std::collections::HashSet<String> = std::collections::HashSet::new();
    for row in telemetry_runs {
        match row["attempt_id"].as_str() {
            Some(id) if !id.is_empty() => {
                if by_id.contains_key(id) {
                    ambiguous.insert(id.to_string());
                } else {
                    by_id.insert(id.to_string(), row.clone());
                }
            }
            _ => health.legacy_telemetry_rows += 1,
        }
    }
    health.duplicate_telemetry_ids = ambiguous.len();
    for id in &ambiguous {
        by_id.remove(id);
    }
    let mut model_ids: std::collections::HashMap<String, usize> =
        std::collections::HashMap::new();
    for run in model.iter() {
        if let Some(id) = run["attempt_id"].as_str().filter(|s| !s.is_empty()) {
            *model_ids.entry(id.to_string()).or_insert(0) += 1;
        }
    }
    let dup_model: std::collections::HashSet<String> = model_ids
        .iter()
        .filter(|(_, n)| **n > 1)
        .map(|(id, _)| id.clone())
        .collect();
    health.duplicate_model_ids = dup_model.len();
    let mut matched: std::collections::HashSet<String> = std::collections::HashSet::new();
    for run in model.iter_mut() {
        let id = run["attempt_id"].as_str().filter(|s| !s.is_empty()).map(str::to_string);
        match id {
            None => {
                run["join_status"] = json!("legacy-unjoinable (no attempt_id)");
                health.missing_attempt_id += 1;
            }
            Some(id) if dup_model.contains(&id) || ambiguous.contains(&id) => {
                run["join_status"] = json!("ambiguous-duplicate");
            }
            Some(id) => {
                if let Some(t) = by_id.get(&id) {
                    run["telemetry"] = t.clone();
                    run["join_status"] = json!("joined");
                    matched.insert(id);
                    health.joined += 1;
                } else {
                    run["join_status"] = json!("missing-telemetry");
                    health.missing_telemetry += 1;
                }
            }
        }
    }
    health.orphan_telemetry_rows = by_id.keys().filter(|id| !matched.contains(*id)).count();
    health
}

/// Route recommendation over model benchmark attempts only
/// (SAI-199 AC3): briefs resolved by any route form the matched
/// set; a route missing attempts or acceptances on a matched
/// brief is blocked with its reason recorded; bytes per accepted
/// is computed per route over the matched briefs only, failures
/// included in the numerator. Oracles and conformance controls
/// never reach this function (callers pass benchmark model runs).
#[derive(Debug, PartialEq)]
struct Recommendation {
    winner: Option<String>,
    per_accepted_bytes: f64,
    accepted: usize,
    matched_briefs: Vec<String>,
    blocked: Vec<String>,
    single_candidate: bool,
    discovery_only_difference: bool,
}

fn bytes_of(r: &Value) -> f64 {
    r["req_bytes"].as_f64().unwrap_or(0.0)
        + r["resp_bytes"].as_f64().unwrap_or(0.0)
        + r["discovery_req_bytes"].as_f64().unwrap_or(0.0)
        + r["discovery_resp_bytes"].as_f64().unwrap_or(0.0)
}

fn recommend(model_benchmark: &[Value]) -> Recommendation {
    let briefs = ["clock", "orbe", "actor"];
    let matched: Vec<String> = briefs
        .iter()
        .filter(|b| {
            model_benchmark
                .iter()
                .any(|r| r["brief"] == **b && r["accepted"] == true)
        })
        .map(|b| (*b).to_string())
        .collect();
    let mut routes: Vec<String> = Vec::new();
    for r in model_benchmark {
        let route = r["route"].as_str().unwrap_or_default().to_string();
        if !route.is_empty() && !routes.contains(&route) {
            routes.push(route);
        }
    }
    routes.sort();
    let mut blocked: Vec<String> = Vec::new();
    let mut candidates: Vec<(String, f64, usize)> = Vec::new();
    for route in &routes {
        let mut ok = true;
        for brief in &matched {
            let attempts: Vec<&Value> = model_benchmark
                .iter()
                .filter(|r| r["route"] == route.as_str() && r["brief"] == brief.as_str())
                .collect();
            if attempts.is_empty() {
                blocked.push(format!("{route}: no model attempt on resolved brief {brief}"));
                ok = false;
            } else if !attempts.iter().any(|r| r["accepted"] == true) {
                blocked.push(format!("{route}: no accepted outcome on resolved brief {brief}"));
                ok = false;
            }
        }
        if ok && !matched.is_empty() {
            let mut bytes = 0.0f64;
            let mut accepted = 0usize;
            for r in model_benchmark
                .iter()
                .filter(|r| r["route"] == route.as_str() && matched.contains(&r["brief"].as_str().unwrap_or_default().to_string()))
            {
                bytes += bytes_of(r);
                if r["accepted"] == true {
                    accepted += 1;
                }
            }
            if accepted > 0 {
                candidates.push((route.clone(), bytes / accepted as f64, accepted));
            }
        }
    }
    candidates.sort_by(|a, b| a.1.total_cmp(&b.1));
    let discovery_only = candidates.len() >= 2 && {
        let paths = |route: &str| -> Vec<String> {
            let mut v: Vec<String> = matched
                .iter()
                .filter_map(|b| {
                    model_benchmark
                        .iter()
                        .find(|r| r["route"] == route && r["brief"] == b.as_str())
                        .and_then(|r| r["execution_path"].as_str().map(str::to_string))
                })
                .collect();
            v.sort();
            v
        };
        paths(&candidates[0].0) == paths(&candidates[1].0)
    };
    match candidates.first() {
        Some((route, per, accepted)) => Recommendation {
            winner: Some(route.clone()),
            per_accepted_bytes: *per,
            accepted: *accepted,
            matched_briefs: matched,
            blocked,
            single_candidate: candidates.len() == 1,
            discovery_only_difference: discovery_only,
        },
        None => Recommendation {
            winner: None,
            per_accepted_bytes: f64::NAN,
            accepted: 0,
            matched_briefs: matched,
            blocked,
            single_candidate: false,
            discovery_only_difference: false,
        },
    }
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

/// Per-cell directional gate (SAI-209, pure): a brief earns a
/// recommendation only when every compared route carries at
/// least [`SAI209_MIN_PAIRED_PER_KIND`] attempts per kind on
/// that brief (cold and warm are separate pairings) and at
/// least one acceptance. The winner is the lowest total
/// transport bytes (work + discovery, failures included in
/// the numerator) per accepted outcome. Anything short of
/// the gate is reported with its reason, never ranked.
#[derive(Debug, PartialEq)]
struct CellDirection {
    winner: Option<String>,
    paired_per_kind: usize,
    blocked: Vec<String>,
    per_accepted_bytes: Vec<(String, f64)>,
}

fn cell_direction(cells: &[Value], brief: &str, routes: &[&str]) -> CellDirection {
    let mut blocked: Vec<String> = Vec::new();
    let mut paired = usize::MAX;
    let mut per_accepted: Vec<(String, f64)> = Vec::new();
    for route in routes {
        let mine: Vec<&Value> = cells
            .iter()
            .filter(|r| r["route"] == *route && r["brief"] == brief)
            .collect();
        let accepted = mine.iter().filter(|r| r["accepted"] == true).count();
        for kind in ["cold", "warm"] {
            let n = mine.iter().filter(|r| r["kind"] == kind).count();
            paired = paired.min(n);
            if n < SAI209_MIN_PAIRED_PER_KIND {
                blocked.push(format!(
                    "{route}/{brief}/{kind}: {n} paired attempt(s) < {SAI209_MIN_PAIRED_PER_KIND}"
                ));
            }
        }
        if accepted == 0 {
            blocked.push(format!("{route}/{brief}: no accepted outcome"));
        } else {
            let total: f64 = mine.iter().map(|r| bytes_of(r)).sum();
            per_accepted.push((route.to_string(), total / accepted as f64));
        }
    }
    if routes.is_empty() {
        paired = 0;
    }
    let gate_met = blocked.is_empty() && per_accepted.len() == routes.len();
    let winner = if gate_met {
        per_accepted
            .iter()
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(route, _)| route.clone())
    } else {
        None
    };
    CellDirection {
        winner,
        paired_per_kind: if paired == usize::MAX { 0 } else { paired },
        blocked,
        per_accepted_bytes: per_accepted,
    }
}

/// SAI-209 pilot section of the generated report: the
/// predeclared rule, the retained prior result, per-cell
/// effort medians with the AC2 counters, cache splits, the
/// gated per-cell recommendations, and the typed Code Mode
/// live verdict. Every number comes from the oracle JSON;
/// cells below the paired gate state their reason instead of
/// a ranking.
fn sai209_section(oracle: &Value, bench: &[Value]) -> String {
    let rule = oracle["sai209_rule"].as_object().map_or_else(sai209_rule, |_| {
        oracle["sai209_rule"].clone()
    });
    let mut out = String::new();
    out.push_str("## SAI-209 lowest-effort route pilot (paired oracle, scripted driver)\n\n");
    out.push_str(&format!(
        "Predeclared rule (published in the example output before any pilot round): acceptance — clock: {}; orbe: {}; actor: {}. Paired gate: {}. Stop condition: {}. Per-attempt limits: {}. Unsupported paths are recorded INCAPABLE from measured discovery and reported separately per cell, never ranked or simulated. Eligible compared cells: clock = CLI vs MCP direct; orbe/actor = MCP direct vs MCP recipe; typed Code Mode ranks only behind a clean verification profile (else BLOCKED). Driver/model: one scripted-oracle driver on every route; tokens NOT_RUN (no per-run provider telemetry exists for a scripted driver; bytes are never equated with tokens). Zero bespoke engines, installs or per-attempt builds on the installed author path (builds_per_attempt = 0 on every record).\n\n",
        rule["acceptance"]["clock"].as_str().unwrap_or("NOT_RUN"),
        rule["acceptance"]["orbe"].as_str().unwrap_or("NOT_RUN"),
        rule["acceptance"]["actor"].as_str().unwrap_or("NOT_RUN"),
        rule["paired_gate"].as_str().unwrap_or("NOT_RUN"),
        rule["stop_condition"].as_str().unwrap_or("NOT_RUN"),
        rule["per_attempt_limits"].as_str().unwrap_or("NOT_RUN"),
    ));

    out.push_str(
        "Prior result retained (SAI-174, n=2 per kind, revision recorded in the header of the previous regeneration): cost per accepted outcome was mcp-direct actor 11938 B, clock 365085 B, orbe 11568 B; recipe actor 6018 B, orbe 6506 B, clock undefined (no accepted outcome); ts-sandbox undefined on every brief. Those numbers are not pooled or recomputed here. The SAI-209 delta is minimal and additive: a CLI route on the same fixtures, three paired rounds, live Code Mode attempts behind the stop condition, and the TTFU/glue/environment counters below.\n\n",
    );

    // Effort table: medians with ranges in the existing
    // tables; here medians per (route, brief, kind) plus the
    // AC2 counters summed per cell.
    out.push_str("Effort per cell (oracle; medians over the cell's attempts, counters summed):\n\n");
    out.push_str("| Route | Brief | Kind | n | Accepted | Failed | Incapable | Turns med | Bytes tot med | TTFU med ms | Setup med ms | Glue lines | Retries | Environments | Renders |\n");
    out.push_str("|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|\n");
    let mut keys: Vec<(String, String, String)> = Vec::new();
    for r in bench {
        let key = (
            r["route"].as_str().unwrap_or_default().to_string(),
            r["brief"].as_str().unwrap_or_default().to_string(),
            r["kind"].as_str().unwrap_or_default().to_string(),
        );
        if !keys.contains(&key) {
            keys.push(key);
        }
    }
    keys.sort();
    let med_or = |values: &[f64]| -> String {
        if values.is_empty() {
            "NOT_RUN".to_string()
        } else {
            format!("{:.0}", median(values.to_vec()))
        }
    };
    for (route, brief, kind) in &keys {
        let mine: Vec<&Value> = bench
            .iter()
            .filter(|r| {
                r["route"] == route.as_str()
                    && r["brief"] == brief.as_str()
                    && r["kind"].as_str().unwrap_or_default() == kind.as_str()
            })
            .collect();
        let accepted = mine.iter().filter(|r| r["accepted"] == true).count();
        let incapable = mine.iter().filter(|r| r["verdict"] == "INCAPABLE").count();
        let failed = mine
            .iter()
            .filter(|r| r["accepted"] != true && r["verdict"] != "INCAPABLE" && r["verdict"] != "NOT_RUN")
            .count();
        let turns: Vec<f64> = mine.iter().map(|r| r["turns"].as_f64().unwrap_or(0.0)).collect();
        let bytes: Vec<f64> = mine.iter().map(|r| bytes_of(r)).collect();
        let ttfu: Vec<f64> = mine
            .iter()
            .filter_map(|r| r["ttfu_ms"].as_f64())
            .collect();
        let setup: Vec<f64> = mine
            .iter()
            .filter_map(|r| r["startup_ms"].as_f64())
            .collect();
        let setup_s = if setup.is_empty() {
            if route == "ts-sandbox" {
                "NOT_RUN_OFFLINE_BROKER".to_string()
            } else {
                "NOT_RUN".to_string()
            }
        } else {
            med_or(&setup)
        };
        let glue = mine
            .first()
            .and_then(|r| r["glue_lines"].as_u64())
            .unwrap_or(0);
        let retries: u64 = mine.iter().map(|r| r["retries"].as_u64().unwrap_or(0)).sum();
        let envs: u64 = mine
            .iter()
            .map(|r| r["environments"].as_u64().unwrap_or(0))
            .sum();
        let renders: u64 = mine.iter().map(|r| r["renders"].as_u64().unwrap_or(0)).sum();
        out.push_str(&format!(
            "| {route} | {brief} | {kind} | {} | {accepted} | {failed} | {incapable} | {} | {} | {} | {setup_s} | {glue} | {retries} | {envs} | {renders} |\n",
            mine.len(),
            med_or(&turns),
            med_or(&bytes),
            med_or(&ttfu),
        ));
    }
    out.push('\n');

    // Cache splits: cold pays discovery, warm reuses the
    // harness-declared in-session cache (labelled, never assumed).
    out.push_str("Cache splits (discovery response bytes, median; cold pays, warm reuses):\n\n");
    for (route, brief) in [
        ("cli", "clock"),
        ("mcp-direct", "clock"),
        ("mcp-direct", "orbe"),
        ("mcp-direct", "actor"),
        ("recipe", "orbe"),
        ("recipe", "actor"),
    ] {
        let disc_med = |kind: &str| -> String {
            let values: Vec<f64> = bench
                .iter()
                .filter(|r| {
                    r["route"] == route && r["brief"] == brief && r["kind"] == kind
                })
                .map(|r| r["discovery_resp_bytes"].as_f64().unwrap_or(0.0))
                .collect();
            if values.is_empty() {
                "NOT_RUN".to_string()
            } else {
                format!("{:.0}", median(values))
            }
        };
        out.push_str(&format!(
            "- {route}/{brief}: cold {} B, warm {} B\n",
            disc_med("cold"),
            disc_med("warm")
        ));
    }
    out.push('\n');

    // Per-cell directional recommendations behind the gate.
    out.push_str("Per-cell directional recommendation (gate: >= 3 paired attempts per kind and >= 1 acceptance on every compared route; winner = lowest total bytes per accepted outcome, failures included):\n\n");
    for (brief, routes) in [
        ("clock", vec!["cli", "mcp-direct"]),
        ("orbe", vec!["mcp-direct", "recipe"]),
        ("actor", vec!["mcp-direct", "recipe"]),
    ] {
        let dir = cell_direction(bench, brief, &routes);
        match &dir.winner {
            Some(winner) => {
                let per = dir
                    .per_accepted_bytes
                    .iter()
                    .map(|(r, b)| format!("{r} ~{b:.0} B/accepted"))
                    .collect::<Vec<_>>()
                    .join(", ");
                out.push_str(&format!(
                    "- `{brief}`: lowest effort `{winner}` ({per}; paired n={} per kind).\n",
                    dir.paired_per_kind
                ));
            }
            None => {
                out.push_str(&format!(
                    "- `{brief}`: no directional recommendation — {}\n",
                    dir.blocked.join("; ")
                ));
            }
        }
    }
    out.push('\n');

    // Typed Code Mode: offline broker cells are in the effort
    // table above (failed work where they did not accept);
    // live sessions rank only behind a verified projection.
    let live: Vec<Value> = oracle["live"].as_array().cloned().unwrap_or_default();
    let live_orbe: Vec<&Value> = live.iter().filter(|r| r["brief"] == "orbe").collect();
    let live_accepted = live_orbe
        .iter()
        .filter(|r| {
            r["verdict"] == "PASS"
                && r["guest_result"]["pick"]
                    .as_str()
                    .is_some_and(|p| !p.is_empty())
        })
        .count();
    let verification = &oracle["sai209_verification"];
    let verified = verification["verdict"] == "PASS"
        && verification["projection"]["state"] == "verified";
    out.push_str("Typed Code Mode (live disposable host):\n\n");
    out.push_str(&format!(
        "- Live Orbe attempts: {} session(s), {} accepted (guest pick retained, cleanup confirmed); verification profile verdict {} (projection state {}, callable {}).\n",
        live_orbe.len(),
        live_accepted,
        verification["verdict"].as_str().unwrap_or("NOT_RUN"),
        verification["projection"]["state"].as_str().unwrap_or("NOT_RUN"),
        verification["projection"]["callable"],
    ));
    if verified && live_orbe.len() >= SAI209_LIVE_MAX_ORBE_ATTEMPTS && live_accepted >= 1 {
        let walls: Vec<f64> = live_orbe
            .iter()
            .filter_map(|r| r["wall_ms"].as_f64())
            .collect();
        out.push_str(&format!(
            "- Rankable: {} live attempts behind a verified projection; wall med {} ms. Offline broker Orbe cells remain failed-work evidence in the effort table and are never pooled with live attempts.\n",
            live_orbe.len(),
            med_or(&walls),
        ));
    } else {
        out.push_str("- BLOCKED for ranking: the live cell did not reach (probe pass + verified projection + >= 3 attempts with an acceptance); reasons are in the attempt and verification records above. No Code Mode route recommendation is made for any brief.\n");
    }
    out.push('\n');

    // AC3 protected-cue checks over accepted oracle records.
    let cue = |brief: &str, field: &str| -> String {
        let accepted: Vec<&Value> = bench
            .iter()
            .filter(|r| r["brief"] == brief && r["accepted"] == true)
            .collect();
        if accepted.is_empty() {
            return "NOT_RUN (no accepted record)".to_string();
        }
        let ok = accepted
            .iter()
            .all(|r| r["outcome"][field].as_bool() == Some(true));
        if ok { "PASS".to_string() } else { "FAIL".to_string() }
    };
    let clock_renders: Vec<u64> = bench
        .iter()
        .filter(|r| r["brief"] == "clock" && r["accepted"] == true)
        .map(|r| r["renders"].as_u64().unwrap_or(u64::MAX))
        .collect();
    let clock_zero = if clock_renders.is_empty() {
        "NOT_RUN (no accepted record)".to_string()
    } else if clock_renders.iter().all(|&v| v == 0) {
        "PASS".to_string()
    } else {
        "FAIL".to_string()
    };
    out.push_str("SAI-209 AC verdicts:\n\n");
    out.push_str(&format!(
        "- AC1 (only applicable routes, same inputs/evidence/budget/driver; unsupported separate; >=3 paired before direction): per-cell lines above; unsupported reported per brief in the effort table (INCAPABLE) and the Code Mode block. Verdict: PASS for the gated cells as tabled.\n\
         - AC2 (median/range, acceptance rate, failed work, real usage, cache splits; setup, TTFU, calls, retries, glue, builds, environments, renders, interventions): effort + cache tables above (ranges in the deterministic-oracle table); usage tokens NOT_RUN (no telemetry for a scripted driver, nothing estimated); retries/interventions 0 on fixed sequences; builds 0 per attempt. Verdict: PASS with the tokens sub-clause NOT_RUN.\n\
         - AC3 (clock zero frames; Orbe marker preserved; Lur settled action; no ranking without comparable evidence; prior result kept, minimal delta): clock renders zero = {clock_zero}; orbe marker_pick_ids_ok on accepted = {}; lur settled_ok on accepted = {}. Verdict: PASS where tabled PASS, else the per-cell BLOCKED lines above stand.\n\n",
        cue("orbe", "marker_pick_ids_ok"),
        cue("actor", "settled_ok"),
    ));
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
    // aggregated by the caller into this file and joined by
    // unique immutable `attempt_id` only (SAI-199 AC1). The
    // previous (route, brief, run_index) key collapsed distinct
    // MCP runs onto one row because every MCP run carried index
    // 0; it is removed, with no fallback. Nothing is estimated
    // from bytes.
    let telemetry_runs: Vec<Value> = arg_value(args, "--tokens-file")
        .and_then(|path| {
            serde_json::from_slice::<Value>(&std::fs::read(path).unwrap_or_default()).ok()
        })
        .and_then(|parsed| parsed["runs"].as_array().cloned())
        .unwrap_or_default();
    let join_health = join_telemetry(&mut model, &telemetry_runs);
    let telemetry_joined = join_health.joined > 0;
    // Benchmark model attempts only below: conformance controls
    // (AC6, by class or brief) and oracle cells never enter
    // model denominators, token medians, cost or ranking.
    let model_bench: Vec<Value> = benchmark_only(&model).into_iter().cloned().collect();
    let conformance_excluded = model.len() - model_bench.len();
    let oracle_bench: Vec<Value> = benchmark_only(&cells).into_iter().cloned().collect();
    // Genuine telemetry only: an explicit file mapping runs to
    // provider-reported token counts, joined by `attempt_id`.
    // Absent or unjoinable file = NOT_RUN.
    let tokens_note = if telemetry_joined {
        "token counts come from the supplied telemetry file: the runtime's own per-call usage records summed per driver run and joined by attempt_id (target/sai174-model-tokens.json); oracle runs carry no model and no token claim"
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
         \x20 --oracle --bin target/release/saiakera --rounds 3 --out target/sai174-oracle.json\n\
         SAI157_OPENSANDBOX_ENDPOINT=http://127.0.0.1:18099 \\\n\
         \x20 cargo run --release --locked --features opensandbox --example sai174_measure -- \\\n\
         \x20 --oracle --live --bin target/release/saiakera --rounds 3 --out target/sai174-oracle.json\n\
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
        &oracle_bench,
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
        &model_bench,
    ));
    if model.is_empty() {
        doc.push_str(
            "Model evidence: NOT_RUN — no driver JSONL was found in the model directory for this regeneration. Historical SAI-174 model numbers are not reproduced here because the raw evidence files are not in this repository checkout; no model run was invented for this report.\n\n",
        );
    }

    // Predeclared observable acceptance gates (SAI-199 AC4).
    doc.push_str("## Acceptance gates (predeclared, observable)\n\n");
    doc.push_str("- `clock` (non-visual): accepted iff read worlds for montage [41,56) equal [41,42,42,42,42,42,42,42,42,42,42,42,42,42,43], the single pause is [42,54) at world 42 shot B, and no image is attached (`images_attached == 0`). Protected cue: the world/pause sequence itself. Renders on this brief: 0 by gate.\n");
    doc.push_str("- `orbe` (visual): accepted iff status is `review`, exactly 2 picks are returned with marker pick ids [yaw+0, yaw+135] preserved (SAI-209) and `images_encoded == 0`. Protected cue recorded per run: internal `projections` (oracle gate value 1428 = 17 views x 84) and `marker_pick_ids_ok`. Guarantee not observed on benchmark routes: face/hands visibility on [36,84) — measured only by the separate AC6 conformance case; recorded here as an unobserved guarantee alongside cost.\n");
    doc.push_str("- `actor` (visual): accepted iff hold is [36,84), actor is Lur, settled beats preserved (settle at 84, rest at 95; SAI-209) and `images_encoded == 0`. Protected cue recorded per run: `constraints[0]` in the outcome (first declared constraint) and `settled_ok`. Guarantee not observed on benchmark routes: face/hands visibility on [36,84) — AC6 conformance only; recorded here as an unobserved guarantee alongside cost.\n");
    doc.push_str("- `ac6` conformance (not a benchmark brief): 6+2 policy parity vs trusted host replay; never an acceptance counted for any route above.\n\n");

    // Cost per accepted outcome: total elapsed (all attempts,
    // failures included in the numerator) divided by accepted
    // outcomes, per (route, brief, source). Oracle and model
    // attempts are never pooled (different drivers/models is a
    // different case), and conformance controls are excluded
    // structurally (SAI-199 AC2/AC3). Undefined at zero.
    doc.push_str("## Cost per accepted outcome (failures included)\n\n");
    doc.push_str("| Route | Brief | Source | Attempts | Accepted | Elapsed ms total | ms per accepted | Bytes (req+resp+discovery) per accepted | Outcome |\n");
    doc.push_str("|---|---|---|---|---|---|---|---|---|\n");
    let mut route_brief_sources: Vec<(String, String, String)> = Vec::new();
    for (source, runs) in [("oracle", &oracle_bench), ("model", &model_bench)] {
        for r in runs {
            let key = (
                r["route"].as_str().unwrap_or_default().to_string(),
                r["brief"].as_str().unwrap_or_default().to_string(),
                source.to_string(),
            );
            if !route_brief_sources.contains(&key) {
                route_brief_sources.push(key);
            }
        }
    }
    route_brief_sources.sort();
    for (route, brief, source) in &route_brief_sources {
        let runs: &[Value] = if source == "oracle" {
            &oracle_bench
        } else {
            &model_bench
        };
        let mut attempts = 0usize;
        let mut accepted = 0usize;
        let mut elapsed_total = 0.0f64;
        let mut bytes_total = 0.0f64;
        for r in runs {
            if r["route"] == route.as_str() && r["brief"] == brief.as_str() {
                attempts += 1;
                elapsed_total += r["elapsed_ms"].as_f64().unwrap_or(0.0);
                bytes_total += bytes_of(r);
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
            "| {route} | {brief} | {source} | {attempts} | {accepted} | {elapsed_total:.0} | {per_ms} | {per_bytes} | {outcome} |\n"
        ));
    }
    doc.push_str("\nSources are never pooled: oracle rows are scripted-driver measurements and model rows are same-runtime-model attempts; conformance (AC6) attempts appear nowhere in this table.\n\n");

    // Token telemetry table (model runs only; oracle driver
    // is not a model and carries no token claim).
    doc.push_str(
        "## Token telemetry (model runs, genuine per-call records)

",
    );
    if !telemetry_joined {
        doc.push_str("NOT_RUN — no per-run telemetry was joined by `attempt_id`; every token field in this report is NOT_RUN. Legacy telemetry rows without an `attempt_id` are never joined positionally (see join health below).

");
    } else {
        doc.push_str("Source: the runtime's own per-call usage records inside each driver session log, summed per run and joined by `attempt_id` only (input_tokens includes the cached subset as reported by the runtime; uncached is the computed difference, labelled as such). Oracle (scripted) runs have no model and therefore no token lines. No euro estimate is made: no price table with a date was supplied.\n\n");
        doc.push_str(
            "| Route | Brief | Attempt | Input tokens (total) | Cached (subset) | Uncached (computed) | Output tokens | Calls | Tool errors | Retries | Corrections |\n",
        );
        doc.push_str(
            "|---|---|---|---|---|---|---|---|---|---|---|\n",
        );
        let mut sorted_model = model_bench.clone();
        sorted_model.sort_by(|a, b| {
            (
                a["route"].as_str().unwrap_or_default(),
                a["brief"].as_str().unwrap_or_default(),
                a["attempt_id"].as_str().unwrap_or_default(),
                a["run_index"].as_u64().unwrap_or(0),
            )
                .cmp(&(
                    b["route"].as_str().unwrap_or_default(),
                    b["brief"].as_str().unwrap_or_default(),
                    b["attempt_id"].as_str().unwrap_or_default(),
                    b["run_index"].as_u64().unwrap_or(0),
                ))
        });
        let num_or_not_run = |v: &Value| -> String {
            if v.is_number() {
                v.to_string()
            } else {
                "NOT_RUN".to_string()
            }
        };
        for run in &sorted_model {
            let attempt = run["attempt_id"]
                .as_str()
                .map(str::to_string)
                .unwrap_or_else(|| format!("legacy#{}", run["run_index"].as_u64().unwrap_or(0)));
            if run["telemetry"]["input_tokens"].is_number() {
                let input = run["telemetry"]["input_tokens"].as_f64().unwrap_or(0.0);
                let cached = run["telemetry"]["cached_tokens"].as_f64().unwrap_or(0.0);
                let uncached = if run["telemetry"]["cached_tokens"].is_number() {
                    format!("{:.0}", input - cached)
                } else {
                    "NOT_RUN".to_string()
                };
                doc.push_str(&format!(
                    "| {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} |\n",
                    run["route"].as_str().unwrap_or_default(),
                    run["brief"].as_str().unwrap_or_default(),
                    attempt,
                    run["telemetry"]["input_tokens"],
                    num_or_not_run(&run["telemetry"]["cached_tokens"]),
                    uncached,
                    num_or_not_run(&run["telemetry"]["output_tokens"]),
                    num_or_not_run(&run["telemetry"]["calls"]),
                    num_or_not_run(&run["tool_errors"]),
                    num_or_not_run(&run["retries"]),
                    num_or_not_run(&run["corrective_prompts"]),
                ));
            } else {
                doc.push_str(&format!(
                    "| {} | {} | {} | NOT_RUN | NOT_RUN | NOT_RUN | NOT_RUN | NOT_RUN | {} | {} | {} |\n",
                    run["route"].as_str().unwrap_or_default(),
                    run["brief"].as_str().unwrap_or_default(),
                    attempt,
                    num_or_not_run(&run["tool_errors"]),
                    num_or_not_run(&run["retries"]),
                    num_or_not_run(&run["corrective_prompts"]),
                ));
            }
        }
        doc.push('\n');
    }

    // Attempt join health and denominator segregation (SAI-199).
    doc.push_str("## Attempt join and denominator segregation (SAI-199)\n\n");
    doc.push_str(&format!(
        "- Join by `attempt_id` only: joined = {} run(s); missing telemetry = {}; runs without `attempt_id` (legacy, unjoinable) = {}; duplicate model `attempt_id` values = {}; duplicate telemetry `attempt_id` values (ambiguous, unjoined) = {}; legacy telemetry rows without `attempt_id` (never joined) = {}; orphan telemetry rows = {}.\n",
        join_health.joined,
        join_health.missing_telemetry,
        join_health.missing_attempt_id,
        join_health.duplicate_model_ids,
        join_health.duplicate_telemetry_ids,
        join_health.legacy_telemetry_rows,
        join_health.orphan_telemetry_rows,
    ));
    doc.push_str(&format!(
        "- Conformance attempts excluded from every benchmark denominator, token median, cost row and ranking: {} model-file attempt(s) in this regeneration (AC6 offline case and any live AC6 lines are segregated by `cell_class`/`brief`, structurally, not by convention). Oracle attempts never add model successes and never enter route ranking.\n",
        conformance_excluded,
    ));
    doc.push_str("- Historical evidence without `attempt_id` is preserved raw in the tables above with NOT_RUN tokens; it is re-joined only if a safe `attempt_id` mapping is supplied. No positional fallback join is performed.\n\n");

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
    let model_turns_compound: Vec<f64> = model_bench
        .iter()
        .filter(|r| r["brief"] == "orbe" || r["brief"] == "actor")
        .map(|r| r["turns"].as_f64().unwrap_or(0.0))
        .collect();
    let tokens_verdict = if !telemetry_joined {
        "NOT_RUN (no per-run telemetry exposed; clause cannot be evaluated, nothing estimated)"
            .to_string()
    } else {
        // Median input tokens per route over compound model
        // runs; baseline = mcp-direct median on the same briefs.
        let median_input = |route: &str| -> Option<f64> {
            let values: Vec<f64> = model_bench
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
    let model_count = model_bench.len();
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

    // Recommendation, restricted to measured quantities over
    // model benchmark attempts only, on matched briefs only
    // (SAI-199 AC3). Oracle successes and AC6 conformance
    // attempts can never enter this ranking.
    doc.push_str("## Recommendation (measured basis only)\n\n");
    let rec = recommend(&model_bench);
    match &rec.winner {
        Some(route) => {
            let paths_note = if rec.discovery_only_difference {
                " The leading routes share the same execution path on every matched brief, so the measured difference between them is discovery-only (discovery spend), not a different execution path."
            } else if rec.single_candidate && !rec.blocked.is_empty() {
                " Only one route is fully comparable on the matched briefs (see blocked routes below), so this is a single-candidate statement, not a win over a matched rival."
            } else if rec.single_candidate {
                " Only one route has model benchmark attempts on the matched briefs, so this is a single-candidate statement, not a win over a matched rival."
            } else {
                ""
            };
            doc.push_str(&format!(
                "On measured transport bytes (work + discovery) per accepted outcome over the matched briefs [{}] (failures included in the numerator; model attempts only), `{route}` is lowest at ~{:.0} B/accepted over {} accepted outcome(s), with hard constraints tabled above.{paths_note} Token telemetry is reported in the token table and AC3a clause above; this recommendation rests on transport bytes, turns, times and hard-constraint parity only, and does not extend past the matched briefs.\n",
                rec.matched_briefs.join(", "),
                rec.per_accepted_bytes,
                rec.accepted,
            ));
        }
        None => {
            doc.push_str("BLOCKED — no route recommendation: ");
            if rec.matched_briefs.is_empty() {
                doc.push_str("no model benchmark attempt was accepted on any brief, so cost per accepted outcome is undefined for every route.\n");
            } else {
                doc.push_str(&format!(
                    "no route is fully comparable on the matched briefs [{}] (missing attempts or missing acceptances block cross-case ranking).\n",
                    rec.matched_briefs.join(", ")
                ));
            }
        }
    }
    if !rec.blocked.is_empty() {
        doc.push_str("\nBlocked routes (never silently dropped):\n\n");
        for reason in &rec.blocked {
            doc.push_str(&format!("- {reason}\n"));
        }
        doc.push('\n');
    }
    doc.push_str(&sai209_section(&oracle, &oracle_bench));
    doc.push_str(
        "\n## Limits\n\n\
         - Small samples: ranges with n are reported; p50/p95 are not estimated from n<20 runs and no percentile is claimed.\n\
         - Wall times are single-host measurements under whatever load the host carried.\n\
         - The TS route's default grant profile (±180° yaws) is a deployment fact (SAI-158); its orbe outcome measures that profile, not every configurable profile.\n\
         - Model-driver turns and corrective prompts are driver-declared counts from the runtime subagent sessions; transport bytes are harness-counted.\n\
         - SAI-209 pilot rows are scripted-oracle attempts (fixed sequences, retries/interventions 0 by construction), not model effort; token usage stays NOT_RUN and no model recommendation is implied.\n\
         - The Orbe marker pick ids and Lur settled beats are deterministic-fixture cues (seed 7 / brief intent); they verify the same accepted shot was measured, not a new visual-quality claim. Face/hands visibility remains unobserved on benchmark routes (AC6 only).\n\
         - No private scenes, private reasoning or credentials were collected; no external spending occurred.\n",
    );

    std::fs::write(&out_doc, doc).unwrap_or_else(|e| panic!("{out_doc}: {e}"));
    println!("wrote {out_doc}");
    0
}

#[cfg(test)]
mod sai199_tests {
    use super::*;

    fn model_run(route: &str, brief: &str, attempt: Option<&str>, accepted: bool, bytes: f64) -> Value {
        let mut run = json!({
            "route": route, "brief": brief, "accepted": accepted,
            "req_bytes": bytes, "resp_bytes": 0,
            "execution_path": execution_path(route, brief),
        });
        if let Some(id) = attempt {
            run["attempt_id"] = json!(id);
        }
        run
    }

    #[test]
    fn join_recovers_111_and_999_exactly() {
        let mut model = vec![
            model_run("recipe", "actor", Some("model:a"), true, 100.0),
            model_run("recipe", "actor", Some("model:b"), true, 100.0),
        ];
        let telemetry = vec![
            json!({"attempt_id": "model:a", "input_tokens": 111, "cached_tokens": 11, "output_tokens": 5, "calls": 2}),
            json!({"attempt_id": "model:b", "input_tokens": 999, "cached_tokens": 99, "output_tokens": 7, "calls": 3}),
        ];
        let health = join_telemetry(&mut model, &telemetry);
        assert_eq!(health.joined, 2);
        assert_eq!(model[0]["telemetry"]["input_tokens"], 111);
        assert_eq!(model[1]["telemetry"]["input_tokens"], 999);
        assert_eq!(model[0]["join_status"], "joined");
        assert_eq!(model[1]["join_status"], "joined");
    }

    #[test]
    fn join_never_falls_back_to_positional_key() {
        let mut model = vec![
            model_run("recipe", "actor", None, true, 100.0),
            model_run("recipe", "actor", None, true, 100.0),
        ];
        model[0]["run_index"] = json!(0);
        model[1]["run_index"] = json!(0);
        let telemetry = vec![
            json!({"route": "recipe", "brief": "actor", "run_index": 0, "input_tokens": 111}),
            json!({"route": "recipe", "brief": "actor", "run_index": 1, "input_tokens": 999}),
        ];
        let health = join_telemetry(&mut model, &telemetry);
        assert_eq!(health.joined, 0);
        assert_eq!(health.missing_attempt_id, 2);
        assert_eq!(health.legacy_telemetry_rows, 2);
        assert!(model.iter().all(|r| r["telemetry"].is_null()));
    }

    #[test]
    fn join_detects_duplicate_and_missing_usage() {
        let mut model = vec![
            model_run("recipe", "actor", Some("model:dup"), true, 1.0),
            model_run("recipe", "actor", Some("model:dup"), true, 1.0),
            model_run("recipe", "actor", Some("model:tele-dup"), true, 1.0),
            model_run("recipe", "actor", Some("model:absent"), true, 1.0),
        ];
        let telemetry = vec![
            json!({"attempt_id": "model:dup", "input_tokens": 111}),
            json!({"attempt_id": "model:tele-dup", "input_tokens": 111}),
            json!({"attempt_id": "model:tele-dup", "input_tokens": 999}),
            json!({"attempt_id": "model:orphan", "input_tokens": 555}),
        ];
        let health = join_telemetry(&mut model, &telemetry);
        assert_eq!(health.joined, 0);
        assert_eq!(health.duplicate_model_ids, 1);
        assert_eq!(health.duplicate_telemetry_ids, 1);
        assert_eq!(health.missing_telemetry, 1);
        // Orphans: the never-matched "model:orphan" row plus the
        // "model:dup" row whose model side was ambiguous.
        assert_eq!(health.orphan_telemetry_rows, 2);
        assert!(model.iter().all(|r| r["telemetry"].is_null()));
    }

    #[test]
    fn ac6_records_are_conformance_whatever_their_fields_say() {
        let by_brief = json!({"route": "ts-sandbox", "brief": "ac6", "accepted": true});
        let by_cell = json!({"route": "ts-sandbox", "brief": "actor", "cell": "ac6", "accepted": true});
        let by_class = json!({"route": "ts-sandbox", "brief": "actor", "cell_class": "conformance-control", "accepted": true});
        let by_id = json!({"route": "ts-sandbox", "brief": "actor", "attempt_id": "conformance:ctl", "accepted": true});
        let bench = json!({"route": "recipe", "brief": "actor", "attempt_id": "model:a", "accepted": true});
        for r in [&by_brief, &by_cell, &by_class, &by_id] {
            assert!(is_conformance(r), "{r}");
        }
        assert!(!is_conformance(&bench));
        let all = [by_brief, by_cell, by_class, by_id, bench];
        let kept = benchmark_only(&all);
        assert_eq!(kept.len(), 1);
    }

    #[test]
    fn recommend_blocks_when_a_resolved_brief_is_missing() {
        let model = vec![
            model_run("route-x", "orbe", Some("model:x1"), true, 100.0),
            model_run("route-y", "actor", Some("model:y1"), true, 100.0),
        ];
        let rec = recommend(&model);
        assert_eq!(rec.winner, None);
        assert_eq!(rec.matched_briefs, vec!["orbe", "actor"]);
        assert!(rec.blocked.iter().any(|b| b.contains("route-x")));
        assert!(rec.blocked.iter().any(|b| b.contains("route-y")));
    }

    #[test]
    fn recommend_ranks_only_matched_model_briefs() {
        let model = vec![
            model_run("route-x", "orbe", Some("model:x1"), true, 100.0),
            model_run("route-x", "actor", Some("model:x2"), true, 100.0),
            model_run("route-x", "clock", Some("model:x3"), true, 100.0),
            model_run("route-y", "orbe", Some("model:y1"), true, 900.0),
            model_run("route-y", "actor", Some("model:y2"), false, 50.0),
            model_run("route-y", "clock", Some("model:y3"), true, 900.0),
        ];
        let rec = recommend(&model);
        assert_eq!(rec.winner.as_deref(), Some("route-x"));
        assert!(rec.single_candidate, "route-y is blocked on actor: {rec:?}");
        assert_eq!(rec.accepted, 3);
        assert!(rec.blocked.iter().any(|b| b.contains("route-y")));
    }

    #[test]
    fn ac6_win_cannot_rank_as_actor() {
        // The pre-fix leak: an AC6 live PASS remapped to brief
        // actor with tiny bytes. Structurally segregated now.
        let mut model = vec![
            model_run("recipe", "actor", Some("model:a"), true, 1000.0),
            model_run("ts-sandbox", "ac6", Some("conformance:live"), true, 10.0),
        ];
        model[1]["cell"] = json!("ac6");
        model[1]["cell_class"] = json!("conformance-control");
        let bench: Vec<Value> = benchmark_only(&model).into_iter().cloned().collect();
        assert_eq!(bench.len(), 1);
        let rec = recommend(&bench);
        assert_eq!(rec.winner.as_deref(), Some("recipe"));
        assert_eq!(rec.matched_briefs, vec!["actor"]);
    }

    fn oracle_cell(
        route: &str,
        brief: &str,
        kind: &str,
        spawn: usize,
        accepted: bool,
        bytes: f64,
    ) -> Value {
        json!({
            "route": route, "brief": brief, "kind": kind, "spawn": spawn,
            "accepted": accepted, "req_bytes": bytes, "resp_bytes": 0,
            "discovery_req_bytes": 0, "discovery_resp_bytes": 0,
            "execution_path": execution_path(route, brief),
        })
    }

    #[test]
    fn sai209_direction_blocks_below_three_paired() {
        let mut cells = Vec::new();
        for spawn in 0..2 {
            for kind in ["cold", "warm"] {
                cells.push(oracle_cell("cli", "clock", kind, spawn, true, 100.0));
                cells.push(oracle_cell("mcp-direct", "clock", kind, spawn, true, 900.0));
            }
        }
        let dir = cell_direction(&cells, "clock", &["cli", "mcp-direct"]);
        assert_eq!(dir.winner, None);
        assert_eq!(dir.paired_per_kind, 2);
        assert!(dir.blocked.iter().any(|b| b.contains("cli/clock/cold")));
    }

    #[test]
    fn sai209_direction_ranks_lowest_bytes_per_accepted_at_three_paired() {
        let mut cells = Vec::new();
        for spawn in 0..3 {
            for kind in ["cold", "warm"] {
                cells.push(oracle_cell("cli", "clock", kind, spawn, true, 100.0));
                cells.push(oracle_cell("mcp-direct", "clock", kind, spawn, true, 900.0));
            }
        }
        let dir = cell_direction(&cells, "clock", &["cli", "mcp-direct"]);
        assert_eq!(dir.winner.as_deref(), Some("cli"));
        assert_eq!(dir.paired_per_kind, 3);
        assert!(dir.blocked.is_empty(), "{dir:?}");
    }

    #[test]
    fn sai209_direction_blocks_when_a_route_never_accepts() {
        let mut cells = Vec::new();
        for spawn in 0..3 {
            for kind in ["cold", "warm"] {
                cells.push(oracle_cell("mcp-direct", "orbe", kind, spawn, true, 100.0));
                cells.push(oracle_cell("recipe", "orbe", kind, spawn, false, 50.0));
            }
        }
        let dir = cell_direction(&cells, "orbe", &["mcp-direct", "recipe"]);
        assert_eq!(dir.winner, None);
        assert!(dir.blocked.iter().any(|b| b.contains("recipe/orbe: no accepted")));
    }

    #[test]
    fn sai209_cli_clock_body_passes_the_shared_gate_with_zero_frames() {
        // CLI stdout shape (bare clock-range body, no MCP
        // envelope) must pass the same gate as MCP: hand-derived
        // worlds, the single pause, internal draws zero.
        let worlds: Vec<Value> = EXPECTED_CLOCK_WORLDS
            .iter()
            .map(|w| json!({"world": w}))
            .collect();
        let body = json!({
            "rows": worlds,
            "pauses": [{"start": 42, "end": 54, "world": 42, "shot": "B"}],
        });
        let outcome = clock_outcome_body(&body, false);
        assert!(outcome.accepted, "summary: {}", outcome.summary);
        assert_eq!(outcome.internal["draws"], 0);
        assert_eq!(outcome.internal["images_encoded"], 0);
    }

    #[test]
    fn sai209_rule_publishes_gate_stop_and_limits() {
        let rule = sai209_rule();
        assert_eq!(rule["schema"], "sai209-pilot-rule.v1");
        assert_eq!(rule["published_before_runs"], true);
        assert!(rule["paired_gate"]
            .as_str()
            .is_some_and(|s| s.contains(">= 3 paired")));
        assert!(rule["stop_condition"]
            .as_str()
            .is_some_and(|s| s.contains("stops at the first failed")));
        assert!(rule["per_attempt_limits"]
            .as_str()
            .is_some_and(|s| s.contains("300 s")));
    }
}
