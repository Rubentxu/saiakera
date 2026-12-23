//! SAI-144: discover only the capabilities needed for the
//! next shot.
//!
//! Layer 1 (every build): the CLI `capabilities --topic` and
//! `--describe` forms over the shared registry stay compact,
//! resolve legacy aliases to one canonical operation and keep
//! the legacy full report compatible.
//!
//! Layer 2 (`--features mcp` only): a real stdio handshake
//! pins both directions of the signature agreement between
//! `tools/list` and the dispatcher, the compact topic and
//! describe cards under the effective grant, stale-cache
//! rejection, the film `read_frame` revision rule and the
//! zero-argument `film_report` extra-field rejection.

use serde_json::Value;
use std::process::{Command, Output};

fn run_cli(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_saiakera"))
        .args(args)
        .output()
        .expect("run saiakera CLI")
}

fn stdout_json(output: &Output) -> Value {
    let text = String::from_utf8_lossy(&output.stdout);
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("stdout is not JSON ({e}): {text}"))
}

#[test]
fn cli_topic_is_compact_and_describe_resolves_legacy_alias() {
    // AC1/AC6: the Orbe query shape stays within 2048 compact
    // bytes on the wire, at most five results, one example.
    let topic_out = run_cli(&["capabilities", "--topic", "rehearsal actor rig"]);
    assert!(topic_out.status.success(), "exit {:?}", topic_out.status);
    let wire = String::from_utf8_lossy(&topic_out.stdout);
    assert!(
        wire.trim().len() <= saiakera::discovery::TOPIC_MAX_BYTES,
        "topic wire answer is {} bytes, over the 2048 budget",
        wire.trim().len()
    );
    let topic = stdout_json(&topic_out);
    assert_eq!(topic["schema"], "saiakera.discovery.topic.v1");
    let results = topic["results"].as_array().expect("topic results");
    assert!(!results.is_empty());
    assert!(results.len() <= saiakera::discovery::TOPIC_MAX_RESULTS);
    assert_eq!(results[0]["name"], "rehearsal");
    assert!(topic["example"].as_str().is_some_and(|e| !e.is_empty()));

    // AC2: legacy `modulos` describes the one canonical
    // rehearsal operation, with stable errors from the core.
    let describe_out = run_cli(&["capabilities", "--describe", "modulos"]);
    assert!(
        describe_out.status.success(),
        "exit {:?}",
        describe_out.status
    );
    let card = stdout_json(&describe_out);
    assert_eq!(card["schema"], "saiakera.discovery.describe.v1");
    assert_eq!(card["name"], "rehearsal");
    assert!(
        card["errors"]
            .as_array()
            .expect("errors")
            .iter()
            .any(|e| e == saiakera::motion::rig::INVALID_RIG),
        "rehearsal card carries the rig error code: {}",
        card["errors"]
    );
    assert_eq!(card["limits"], saiakera::discovery::limits_value());

    // Unknown term: structured failure, hint over published
    // names only, nothing on stdout (AC6).
    let unknown = run_cli(&["capabilities", "--describe", "zzqxwobble"]);
    assert!(!unknown.status.success());
    assert!(unknown.stdout.is_empty(), "no card for an unknown term");
    let stderr = String::from_utf8_lossy(&unknown.stderr);
    assert!(
        stderr.contains(saiakera::discovery::UNKNOWN_OPERATION),
        "stderr names the stable code: {stderr}"
    );
    assert!(
        stderr.contains("rehearsal"),
        "hint names published ops: {stderr}"
    );

    // AC4: the legacy full report stays compatible and now
    // carries the discovery cache block; clock-range (SAI-143)
    // is still listed.
    let caps_out = run_cli(&["capabilities", "--json"]);
    assert!(caps_out.status.success());
    let caps = stdout_json(&caps_out);
    assert_eq!(caps["schema"], "saiakera.capabilities.v1");
    assert_eq!(
        caps["discovery"]["cache_key"],
        saiakera::discovery::discovery_cache_key(&saiakera::discovery::DiscoveryGrant::cli())
    );
    assert_eq!(caps["discovery"]["topic_max_bytes"], 2048);
    let names: Vec<&str> = caps["commands"]
        .as_array()
        .expect("commands")
        .iter()
        .filter_map(|c| c["name"].as_str())
        .collect();
    assert!(
        names.contains(&"clock-range"),
        "SAI-143 command stays: {names:?}"
    );
    assert!(names.contains(&"capabilities"));
}

/// SAI-202 AC1/AC2/AC3 (CLI lane): the four campaign briefs
/// plus Spanish paraphrases reach their named recipe on the
/// first route action and first topic result, inside the
/// topic budgets; Road answers with the bounded honest
/// alternative; a generic walk still names no recipe.
#[test]
fn campaign_briefs_reach_named_recipe_on_first_action() {
    let cases: &[(&str, &str)] = &[
        (
            "Lur evades and falls on the rooftop with a frozen hold orbit",
            "evade-and-fall",
        ),
        (
            "Explain how a Kubernetes Service routes a request to a pod in a narrated lesson",
            "k8s-service-lesson",
        ),
        (
            "Make an orrery animatic storyboard with held-panel playback ranges",
            "orrery-animatic",
        ),
        (
            "Parallax landscape with layered mountains vegetation and foreground under a slow pan",
            "parallax-landscape",
        ),
        (
            "Esquiva y caída de Lur en la azotea con órbita en tiempo bala",
            "evade-and-fall",
        ),
        (
            "Lección narrada de Kubernetes Service: cómo llega una petición a un pod",
            "k8s-service-lesson",
        ),
        (
            "Animática del orrery con paneles mantenidos para reproducción",
            "orrery-animatic",
        ),
        (
            "Paisaje con parallax de capas: cielo, montañas, vegetación y primer plano",
            "parallax-landscape",
        ),
    ];
    for (brief, recipe_id) in cases {
        let route_out = run_cli(&["capabilities", "--route", brief]);
        assert!(route_out.status.success(), "route {brief:?} exit");
        let wire = String::from_utf8_lossy(&route_out.stdout);
        assert!(
            wire.trim().len() <= saiakera::discovery::TOPIC_MAX_BYTES,
            "route wire for {brief:?} is {} bytes, over budget",
            wire.trim().len()
        );
        let route = stdout_json(&route_out);
        assert_eq!(route["schema"], "saiakera.discovery.route.v1");
        assert_eq!(
            route["recipe_id"], *recipe_id,
            "first action reaches the named recipe for {brief:?}: {route}"
        );
        assert_eq!(
            route["decision_required"], false,
            "no question for {brief:?}"
        );
        assert!(
            route["next_action"]
                .as_str()
                .is_some_and(|next| next.contains(recipe_id)),
            "bounded next action names the door for {brief:?}: {}",
            route["next_action"]
        );

        let topic_out = run_cli(&["capabilities", "--topic", brief]);
        assert!(topic_out.status.success(), "topic {brief:?} exit");
        let wire = String::from_utf8_lossy(&topic_out.stdout);
        assert!(wire.trim().len() <= saiakera::discovery::TOPIC_MAX_BYTES);
        let topic = stdout_json(&topic_out);
        let results = topic["results"].as_array().expect("topic results");
        assert_eq!(
            results
                .first()
                .and_then(|entry| entry["recipe_id"].as_str()),
            Some(*recipe_id),
            "topic keeps the named door first for {brief:?}: {results:?}"
        );
        assert_eq!(results[0]["kind"], "recipe");
    }

    // Road (AC2): no registered road recipe; the bounded
    // honest alternative names the limitation, offers bounded
    // choices and the next usable native compose action.
    for brief in [
        "Make a road scene at dusk with a car driving past",
        "Una carretera al anochecer con un coche conduciendo",
    ] {
        let out = run_cli(&["capabilities", "--route", brief]);
        assert!(out.status.success(), "road route {brief:?} exit");
        let route = stdout_json(&out);
        assert_eq!(route["decision_required"], true, "road asks: {route}");
        assert!(
            route["limitation"]
                .as_str()
                .is_some_and(|text| text.contains("No road descriptor")),
            "road limitation: {route}"
        );
        assert!(
            route["native_route"]
                .as_str()
                .is_some_and(|text| text.contains("saiakera cinematic")),
            "road next usable action: {route}"
        );
        assert!(route.get("recipe_id").is_none(), "no road recipe: {route}");
    }

    // Preserved doors (AC3): a generic walk stays rehearsal
    // with no recipe, and the SAI-154 comparison brief keeps
    // its compare operation route.
    let walk = run_cli(&["capabilities", "--route", "the actor walks across the yard"]);
    assert!(walk.status.success());
    let walk = stdout_json(&walk);
    assert_eq!(walk["operation"], "rehearsal");
    assert!(
        walk.get("recipe_id").is_none(),
        "walk names no recipe: {walk}"
    );

    let compare = run_cli(&[
        "capabilities",
        "--route",
        "orbit around the orrery and show the transit",
    ]);
    assert!(compare.status.success());
    let compare = stdout_json(&compare);
    assert_eq!(compare["operation"], "compare");
    assert_eq!(compare["recipe_id"], "orrery-compare");
}

#[cfg(feature = "mcp")]
mod mcp_stdio {
    use super::*;
    use serde_json::json;
    use std::io::Write;
    use std::process::Stdio;

    fn session(input: &str, store_name: &str) -> Vec<Value> {
        let root = concat!(env!("CARGO_MANIFEST_DIR"), "/examples");
        let store = std::env::temp_dir().join(format!(
            "saiakera-sai144-{store_name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&store);
        let mut child = Command::new(env!("CARGO_BIN_EXE_saiakera"))
            .args([
                "mcp",
                "--root",
                root,
                "--scene",
                "puerto.json",
                "--film",
                "film-repara-libre.json",
                "--store",
            ])
            .arg(&store)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("start MCP server");
        child
            .stdin
            .take()
            .expect("server stdin")
            .write_all(input.as_bytes())
            .expect("write session");
        let output = child.wait_with_output().expect("wait for server");
        assert!(
            output.status.success(),
            "server exits cleanly at EOF: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let _ = std::fs::remove_dir_all(&store);
        String::from_utf8(output.stdout)
            .expect("stdout utf8")
            .lines()
            .map(|line| {
                serde_json::from_str(line)
                    .unwrap_or_else(|_| panic!("stdout is not JSON-RPC: {line}"))
            })
            .collect()
    }

    fn by_id(responses: &[Value], id: i64) -> &Value {
        responses
            .iter()
            .find(|r| r["id"] == id)
            .unwrap_or_else(|| panic!("no response for id {id}: {responses:?}"))
    }

    fn call(id: i64, tool: &str, arguments: Value) -> String {
        json!({"jsonrpc": "2.0", "id": id, "method": "tools/call",
               "params": {"name": tool, "arguments": arguments}})
        .to_string()
    }

    fn structured(responses: &[Value], id: i64) -> Value {
        by_id(responses, id)["result"]["structuredContent"].clone()
    }

    fn error_code(responses: &[Value], id: i64) -> String {
        by_id(responses, id)["error"]["data"]["code"]
            .as_str()
            .expect("error code")
            .to_string()
    }

    fn film_revision() -> String {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/examples/film-repara-libre.json"
        );
        let film: saiakera::film::Film =
            serde_json::from_reader(std::fs::File::open(path).expect("film fixture"))
                .expect("film parses");
        film.revision()
    }

    #[test]
    fn stdio_topic_describe_signatures_and_revision_rules() {
        let revision = film_revision();
        let messages = [
            json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2024-11-05", "capabilities": {}, "clientInfo": {"name": "sai144", "version": "0"}}})
                .to_string(),
            json!({"jsonrpc": "2.0", "method": "notifications/initialized"}).to_string(),
            json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {}}).to_string(),
            call(3, "saiakera_discover", json!({})),
            call(4, "saiakera_discover", json!({"topic": "rehearsal actor rig"})),
            call(5, "saiakera_discover", json!({"describe": "modulos"})),
            call(6, "saiakera_discover", json!({"describe": "clock-range"})),
            call(7, "saiakera_discover", json!({"describe": "zzqxwobble"})),
            call(8, "saiakera_film_report", json!({"bogus": 1})),
            call(9, "saiakera_read_frame", json!({"surface": "film", "frame": 0})),
            call(
                10,
                "saiakera_read_frame",
                json!({"surface": "film", "frame": 0, "base_revision": "0".repeat(64)}),
            ),
            call(
                11,
                "saiakera_discover",
                json!({"expected_cache_key": "0".repeat(64)}),
            ),
        ];
        let responses = session(&messages.join("\n"), "main");

        // AC5 both directions: published schemas match the
        // dispatcher's accepted fields exactly.
        let tools = by_id(&responses, 2)["result"]["tools"]
            .as_array()
            .expect("tools list")
            .clone();
        let schema_props = |name: &str| -> Vec<String> {
            let tool = tools
                .iter()
                .find(|t| t["name"] == name)
                .unwrap_or_else(|| panic!("{name} advertised"));
            assert_eq!(
                tool["inputSchema"]["additionalProperties"], false,
                "{name} forbids extra fields"
            );
            let mut props: Vec<String> = tool["inputSchema"]["properties"]
                .as_object()
                .expect("properties")
                .keys()
                .cloned()
                .collect();
            props.sort();
            props
        };
        assert_eq!(
            schema_props("saiakera_discover"),
            ["describe", "expected_cache_key", "profile", "projection", "topic", "why"]
        );
        assert_eq!(schema_props("saiakera_film_report"), Vec::<String>::new());
        assert_eq!(
            schema_props("saiakera_read_clock_range"),
            ["base_revision", "end", "start"]
        );
        assert_eq!(
            schema_props("saiakera_read_frame"),
            ["base_revision", "end_cm", "frame", "surface"]
        );

        // Legacy full discovery is unchanged in shape and now
        // carries the cache key under the effective grant.
        let full = structured(&responses, 3);
        assert_eq!(full["schema"], "saiakera.mcp.discover.v1");
        assert!(full["schemas"].is_object());
        let cache_key = full["cache_key"].as_str().expect("cache key").to_string();

        // AC1/AC6: compact topic over stdio, same key, example.
        let topic = structured(&responses, 4);
        assert_eq!(topic["schema"], "saiakera.discovery.topic.v1");
        assert_eq!(topic["cache_key"], cache_key);
        let results = topic["results"].as_array().expect("topic results");
        assert!(results.len() <= saiakera::discovery::TOPIC_MAX_RESULTS);
        assert!(
            serde_json::to_string(&topic)
                .expect("topic serializes")
                .len()
                <= saiakera::discovery::TOPIC_MAX_BYTES
        );
        assert!(topic["example"].as_str().is_some_and(|e| !e.is_empty()));

        // AC2/AC3: describe resolves the legacy alias; under
        // the MCP grant (Brief fixed, no rig) rehearsal is
        // reported with the missing capability, never callable.
        let rehearsal = structured(&responses, 5);
        assert_eq!(rehearsal["name"], "rehearsal");
        assert_eq!(rehearsal["missing_capabilities"], json!(["rig"]));
        assert_eq!(rehearsal["callable"], false);

        // clock-range (SAI-143) describes as available under
        // the film grant, inputs matching its dispatcher.
        let clock = structured(&responses, 6);
        assert_eq!(clock["name"], "clock-range");
        assert_eq!(clock["available"], true);
        let clock_inputs: Vec<&str> = clock["inputs"]
            .as_array()
            .expect("clock inputs")
            .iter()
            .filter_map(|i| i["name"].as_str())
            .collect();
        assert_eq!(clock_inputs, ["start", "end", "base_revision"]);

        // Unknown describe: stable code, hint over published names.
        assert_eq!(error_code(&responses, 7), "unknown_operation");
        let hint = by_id(&responses, 7)["error"]["message"]
            .as_str()
            .expect("hint message");
        assert!(hint.contains("rehearsal"), "repair hint: {hint}");

        // AC5: an extra field cannot succeed for film_report.
        assert_eq!(error_code(&responses, 8), "invalid_arguments");

        // AC5: film read_frame requires its effective revision.
        assert_eq!(error_code(&responses, 9), "invalid_arguments");
        assert_eq!(error_code(&responses, 10), "stale_revision");
        let _ = revision;

        // AC4: a stale cache key is rejected, never served.
        assert_eq!(error_code(&responses, 11), "stale_discovery");

        // The captured key is accepted in a fresh session over
        // the same grant (AC6: cached under grant and build).
        let messages = [
            json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2024-11-05", "capabilities": {}, "clientInfo": {"name": "sai144", "version": "0"}}})
                .to_string(),
            json!({"jsonrpc": "2.0", "method": "notifications/initialized"}).to_string(),
            call(
                2,
                "saiakera_discover",
                json!({"topic": "clock range", "expected_cache_key": cache_key}),
            ),
            call(
                3,
                "saiakera_read_frame",
                json!({"surface": "film", "frame": 0, "base_revision": revision}),
            ),
        ];
        let second = session(&messages.join("\n"), "second");
        let topic2 = structured(&second, 2);
        assert_eq!(topic2["schema"], "saiakera.discovery.topic.v1");
        assert_eq!(topic2["results"][0]["name"], "clock-range");
        // With the effective revision the frame is delivered.
        let frame = structured(&second, 3);
        assert_eq!(frame["schema"], "saiakera.mcp.frame.v1");
        assert_eq!(frame["revision"], revision);
    }
}
