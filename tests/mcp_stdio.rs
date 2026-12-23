#![cfg(feature = "mcp")]

use serde_json::{Value, json};
use std::io::Write;
use std::process::{Command, Stdio};

fn session(input: &str, store_name: &str) -> Vec<Value> {
    let root = concat!(env!("CARGO_MANIFEST_DIR"), "/examples");
    let store = std::env::temp_dir().join(format!(
        "saiakera-mcp-it-{store_name}-{}",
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
        .expect("arrancar el servidor MCP");
    child
        .stdin
        .take()
        .expect("stdin del servidor")
        .write_all(input.as_bytes())
        .expect("escribir la sesión");
    let output = child.wait_with_output().expect("esperar al servidor");
    assert!(
        output.status.success(),
        "el servidor debe salir limpio al EOF"
    );
    let stdout = String::from_utf8(output.stdout).expect("stdout utf8");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("saiakera-mcp:"),
        "los registros van a stderr, no a stdout: {stderr}"
    );
    let _ = std::fs::remove_dir_all(&store);
    stdout
        .lines()
        .map(|line| {
            serde_json::from_str(line)
                .unwrap_or_else(|_| panic!("stdout contaminado, no es JSON-RPC: {line}"))
        })
        .collect()
}

/// SAI-143 stdio session over a temp root holding only the walk
/// film field: the binary is spoken to as a real MCP client would.
fn session_clock(input: &str, root: &std::path::Path, store: &std::path::Path) -> Vec<Value> {
    let mut child = Command::new(env!("CARGO_BIN_EXE_saiakera"))
        .args(["mcp", "--root"])
        .arg(root)
        .args(["--film", "film.json", "--store"])
        .arg(store)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("arrancar el servidor MCP");
    child
        .stdin
        .take()
        .expect("stdin del servidor")
        .write_all(input.as_bytes())
        .expect("escribir la sesión");
    let output = child.wait_with_output().expect("esperar al servidor");
    assert!(
        output.status.success(),
        "el servidor debe salir limpio al EOF"
    );
    let stdout = String::from_utf8(output.stdout).expect("stdout utf8");
    stdout
        .lines()
        .map(|line| {
            serde_json::from_str(line)
                .unwrap_or_else(|_| panic!("stdout contaminado, no es JSON-RPC: {line}"))
        })
        .collect()
}

fn by_id(responses: &[Value], id: i64) -> &Value {
    responses
        .iter()
        .find(|r| r["id"] == id)
        .unwrap_or_else(|| panic!("sin respuesta para id {id}"))
}

#[test]
fn cliente_real_negocia_diagnostica_y_cancela() {
    // Live revision of the fixed scene (SAI-048): a hardcoded string
    // went stale at SAI-047 and no gate ran this `--features mcp`
    // test, so the fixture now derives from the example itself.
    let scene_path = concat!(env!("CARGO_MANIFEST_DIR"), "/examples/puerto.json");
    let brief: saiakera::planner::Brief =
        serde_json::from_reader(std::fs::File::open(scene_path).expect("fixed scene"))
            .expect("readable fixed scene");
    let revision = brief.revision();
    let ends: Vec<u16> = (400..424).collect();
    let messages = [
        json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2024-11-05", "capabilities": {}, "clientInfo": {"name": "it", "version": "0"}}}),
        json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
        json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {}}),
        json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {"name": "saiakera_diagnose", "arguments": {"end_cm": 500, "base_revision": revision}}}),
        json!({"jsonrpc": "2.0", "id": 4, "method": "tools/call", "params": {"name": "saiakera_diagnose", "arguments": {"end_cm": 500, "base_revision": "0".repeat(64)}}}),
        json!({"jsonrpc": "2.0", "id": 5, "method": "tools/call", "params": {"name": "saiakera_accept", "arguments": {}}}),
        json!({"jsonrpc": "2.0", "id": 6, "method": "tools/call", "params": {"name": "saiakera_repair", "arguments": {"shot": "B", "candidate_ends_cm": ends}}}),
        json!({"jsonrpc": "2.0", "method": "$/cancelRequest", "params": {"requestId": 6}}),
        json!({"jsonrpc": "2.0", "id": 7, "method": "tools/call", "params": {"name": "saiakera_discover", "arguments": {}}}),
    ];
    let input = messages
        .iter()
        .map(|m| m.to_string())
        .collect::<Vec<_>>()
        .join("\n")
        + "\n";
    let responses = session(&input, "real");
    assert_eq!(
        by_id(&responses, 1)["result"]["protocolVersion"],
        "2024-11-05"
    );
    let names: Vec<&str> = by_id(&responses, 2)["result"]["tools"]
        .as_array()
        .expect("tools")
        .iter()
        .filter_map(|t| t["name"].as_str())
        .collect();
    assert!(names.contains(&"saiakera_diagnose"), "{names:?}");
    assert!(!names.contains(&"saiakera_accept"), "{names:?}");
    let diag = &by_id(&responses, 3)["result"]["structuredContent"];
    assert_eq!(diag["first_failure"]["frame"], 72);
    assert_eq!(diag["first_failure"]["reason"], "occluded");
    assert_eq!(
        by_id(&responses, 4)["error"]["data"]["code"],
        "stale_revision"
    );
    assert_eq!(
        by_id(&responses, 5)["error"]["data"]["code"],
        "operation_not_allowed"
    );
    assert!(
        responses.iter().all(|r| r["id"] != 6),
        "la petición cancelada (id 6) no debe recibir respuesta: {responses:?}"
    );
    assert_eq!(
        by_id(&responses, 7)["result"]["structuredContent"]["schema"],
        "saiakera.mcp.discover.v1"
    );
}

/// SAI-143: over real stdio, one bounded [41, 56) clock-range call
/// returns the declared freeze (world 41, thirteen 42s, then 43)
/// with no image content, rejects stale/missing-revision and
/// oversized ranges with their stable codes, never answers a
/// pipelined-cancelled range, and leaves the legacy film
/// `read_frame` JPEG delivery intact in the same session. The
/// expected worlds are the doc-006 oracle for the walk film,
/// counted from its declared mapping segments.
#[test]
fn cliente_real_lee_el_rango_de_reloj_sin_dibujar() {
    let root = std::env::temp_dir().join(format!("saiakera-mcp-clock-{}", std::process::id()));
    let store =
        std::env::temp_dir().join(format!("saiakera-mcp-clock-store-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let _ = std::fs::remove_dir_all(&store);
    std::fs::create_dir_all(&root).expect("temp root creates");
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
    let film: saiakera::film::Film =
        serde_json::from_value(rehearsal["film"].clone()).expect("film field parses");
    let revision = film.revision();

    let call = |id: i64, name: &str, arguments: Value| json!({"jsonrpc": "2.0", "id": id, "method": "tools/call", "params": {"name": name, "arguments": arguments}});
    let messages = [
        json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2024-11-05", "capabilities": {}, "clientInfo": {"name": "it", "version": "0"}}}),
        json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {}}),
        call(
            3,
            "saiakera_read_clock_range",
            json!({"start": 41, "end": 56, "base_revision": revision}),
        ),
        call(
            4,
            "saiakera_read_clock_range",
            json!({"start": 41, "end": 56, "base_revision": "0".repeat(64)}),
        ),
        call(
            5,
            "saiakera_read_clock_range",
            json!({"start": 41, "end": 56}),
        ),
        call(
            6,
            "saiakera_read_clock_range",
            json!({"start": 0, "end": 257, "base_revision": revision}),
        ),
        call(
            7,
            "saiakera_read_clock_range",
            json!({"start": 41, "end": 56, "base_revision": revision}),
        ),
        json!({"jsonrpc": "2.0", "method": "$/cancelRequest", "params": {"requestId": 7}}),
        call(
            8,
            "saiakera_read_frame",
            json!({"surface": "film", "frame": 42, "base_revision": revision}),
        ),
    ];
    let input = messages
        .iter()
        .map(|m| m.to_string())
        .collect::<Vec<_>>()
        .join("\n")
        + "\n";
    let responses = session_clock(&input, &root, &store);

    let names: Vec<&str> = by_id(&responses, 2)["result"]["tools"]
        .as_array()
        .expect("tools")
        .iter()
        .filter_map(|t| t["name"].as_str())
        .collect();
    assert!(
        names.contains(&"saiakera_read_clock_range"),
        "tool advertised: {names:?}"
    );

    let clock = &by_id(&responses, 3)["result"];
    assert_eq!(
        clock["content"][0]["type"], "text",
        "no image content is drawn: {clock}"
    );
    let structured = &clock["structuredContent"];
    assert_eq!(structured["schema"], "saiakera.film.clock-range.v1");
    assert_eq!(structured["revision"], revision);
    assert_eq!(structured["selected_take_id"], Value::Null);
    let rows = structured["rows"].as_array().expect("rows");
    assert_eq!(rows.len(), 15);
    let worlds: Vec<u64> = rows
        .iter()
        .map(|row| row["world"].as_u64().expect("world index"))
        .collect();
    assert_eq!(
        worlds,
        vec![41, 42, 42, 42, 42, 42, 42, 42, 42, 42, 42, 42, 42, 42, 43]
    );
    let montage: Vec<u64> = rows
        .iter()
        .map(|row| row["montage"].as_u64().expect("montage index"))
        .collect();
    assert_eq!(montage, (41..56).collect::<Vec<u64>>());
    let locals: Vec<u64> = rows
        .iter()
        .map(|row| row["local"].as_u64().expect("local index"))
        .collect();
    assert_eq!(locals, (5..20).collect::<Vec<u64>>());
    assert!(rows.iter().all(|row| row["shot"] == "B"));
    assert_eq!(
        structured["pauses"],
        json!([{"shot": "B", "start": 42, "end": 54, "world": 42}])
    );

    let code = |id: i64| {
        by_id(&responses, id)["error"]["data"]["code"]
            .as_str()
            .expect("code")
            .to_string()
    };
    assert_eq!(code(4), "stale_revision");
    assert_eq!(code(5), "invalid_arguments");
    assert_eq!(code(6), "frame_budget_exceeded");
    assert!(
        responses.iter().all(|r| r["id"] != 7),
        "la petición cancelada (id 7) no debe recibir respuesta: {responses:?}"
    );

    let frame = &by_id(&responses, 8)["result"];
    assert_eq!(
        frame["content"][0]["type"], "image",
        "legacy read_frame intacta"
    );
    assert_eq!(frame["content"][0]["mimeType"], "image/jpeg");
    assert_eq!(frame["structuredContent"]["world_frame"], 42);
    assert_eq!(frame["structuredContent"]["local_frame"], 6);

    let _ = std::fs::remove_dir_all(&root);
    let _ = std::fs::remove_dir_all(&store);
}

/// SAI-159 AC4 over real stdio: the default server advertises
/// no job tool and refuses job calls; a separately enabled
/// invocation (`--jobs DIR`) submits, reads and cancels local
/// jobs within its grant, and a status-only grant over the
/// same store can read but neither submit nor cancel.
#[test]
fn cliente_real_usa_el_endpoint_opt_in_de_trabajos() {
    fn session_jobs(input: &str, extra: &[&str], jobs: &std::path::Path) -> Vec<Value> {
        let root = concat!(env!("CARGO_MANIFEST_DIR"), "/examples");
        let store =
            std::env::temp_dir().join(format!("saiakera-mcp-jobs-store-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&store);
        let mut argv: Vec<std::ffi::OsString> = vec![
            "mcp".into(),
            "--root".into(),
            root.into(),
            "--scene".into(),
            "puerto.json".into(),
            "--store".into(),
            store.as_os_str().into(),
            "--jobs".into(),
            jobs.as_os_str().into(),
        ];
        argv.extend(extra.iter().map(std::ffi::OsString::from));
        let mut child = Command::new(env!("CARGO_BIN_EXE_saiakera"))
            .args(&argv)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("arrancar el servidor MCP con trabajos");
        child
            .stdin
            .take()
            .expect("stdin del servidor")
            .write_all(input.as_bytes())
            .expect("escribir la sesión");
        let output = child.wait_with_output().expect("esperar al servidor");
        assert!(
            output.status.success(),
            "el servidor debe salir limpio al EOF: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let stdout = String::from_utf8(output.stdout).expect("stdout utf8");
        let responses: Vec<Value> = stdout
            .lines()
            .map(|line| {
                serde_json::from_str(line).unwrap_or_else(|_| panic!("stdout contaminado: {line}"))
            })
            .collect();
        let _ = std::fs::remove_dir_all(&store);
        responses
    }

    let submit = json!({
        "idempotency_key": "stdio-k1",
        "base_revision": "revision-puerto-v1",
        "backend": "fake-render-v1",
        "frame": 72, "count": 960, "fps": 24, "end_cm": 550,
        "quota_amount": 120, "quota_unit": "frames",
        "expires_on": "2026-12-31", "date": "2026-12-21"
    });
    let handshake = |id: i64| json!({"jsonrpc": "2.0", "id": id, "method": "initialize", "params": {"protocolVersion": "2024-11-05", "capabilities": {}, "clientInfo": {"name": "it", "version": "0"}}});

    // Read-only invocation (no --jobs): the helper above always
    // passes --jobs, so this leg spawns the plain session.
    let plain = [
        handshake(1),
        json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
        json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {}}),
        json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {"name": "saiakera_job_submit", "arguments": submit}}),
    ];
    let plain_input = plain
        .iter()
        .map(|m| m.to_string())
        .collect::<Vec<_>>()
        .join("\n")
        + "\n";
    let responses = session(&plain_input, "jobs-readonly");
    let names: Vec<&str> = by_id(&responses, 2)["result"]["tools"]
        .as_array()
        .expect("tools")
        .iter()
        .filter_map(|t| t["name"].as_str())
        .collect();
    assert!(
        !names.iter().any(|n| n.contains("job")),
        "el servidor de solo lectura no anuncia trabajos: {names:?}"
    );
    assert_eq!(
        by_id(&responses, 3)["error"]["data"]["code"],
        "operation_not_allowed",
        "el servidor de solo lectura no puede iniciar trabajos"
    );

    // Enabled endpoint over a temp store.
    let jobs = std::env::temp_dir().join(format!("saiakera-mcp-jobs-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&jobs);
    let enabled = [
        handshake(1),
        json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
        json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {}}),
        json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {"name": "saiakera_job_submit", "arguments": submit}}),
    ];
    let enabled_input = enabled
        .iter()
        .map(|m| m.to_string())
        .collect::<Vec<_>>()
        .join("\n")
        + "\n";
    let responses = session_jobs(&enabled_input, &[], &jobs);
    let names: Vec<&str> = by_id(&responses, 2)["result"]["tools"]
        .as_array()
        .expect("tools")
        .iter()
        .filter_map(|t| t["name"].as_str())
        .collect();
    for tool in [
        "saiakera_job_submit",
        "saiakera_job_status",
        "saiakera_job_cancel",
    ] {
        assert!(names.contains(&tool), "{tool} anunciado: {names:?}");
    }
    let structured = &by_id(&responses, 3)["result"]["structuredContent"];
    assert_eq!(structured["job"]["state"], "complete", "{structured}");
    let job_id = structured["job"]["job_id"]
        .as_str()
        .expect("job id")
        .to_string();
    assert!(structured["handle"]["blake3_hex"].is_string());
    assert!(structured["receipt"]["blake3_hex"].is_string());

    // Status-only grant over the same store.
    let watcher = [
        json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": "saiakera_job_status", "arguments": {"job_id": job_id}}}),
        json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {"name": "saiakera_job_cancel", "arguments": {"job_id": job_id, "reason": "nope", "date": "2026-12-21"}}}),
        json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {"name": "saiakera_job_submit", "arguments": submit}}),
    ];
    let watcher_input = watcher
        .iter()
        .map(|m| m.to_string())
        .collect::<Vec<_>>()
        .join("\n")
        + "\n";
    let responses = session_jobs(&watcher_input, &["--job-actions=status"], &jobs);
    assert_eq!(
        by_id(&responses, 1)["result"]["structuredContent"]["state"],
        "complete",
        "el grant de estado lee: {responses:?}"
    );
    assert_eq!(
        by_id(&responses, 2)["error"]["data"]["code"],
        "permiso_denegado"
    );
    assert_eq!(
        by_id(&responses, 3)["error"]["data"]["code"],
        "permiso_denegado"
    );
    let _ = std::fs::remove_dir_all(&jobs);
}

/// SAI-156 over real stdio with an interactive client: topic
/// search, targeted describe and the fixed recipe invocation
/// share one registry; a reviewed Orbe comparison runs in
/// one outer call after discovery (SDK plan wire and
/// reference intent forms, zero encoded images, compact
/// domain JSON within its cap, internal counters kept apart
/// from the MCP exchange); a still/detail is then requested
/// by its opaque reference without redrawing; foreign,
/// stale, unexpected-field, program-text and oversized
/// requests are domain refusals with safe next actions and
/// no project paths; the read-only surface still cannot
/// commit or approve. The full 17-view sweep runs only in
/// release (the debug lane uses a four-view axis over the
/// same plan, so the lane stays fast).
#[test]
fn cliente_real_corre_receta_revisada_e_inspecciona_sin_redibujar() {
    use std::io::{BufRead, BufReader, Write as _};

    let root = concat!(env!("CARGO_MANIFEST_DIR"), "/examples");
    let store = std::env::temp_dir().join(format!("saiakera-mcp-recipe-{}", std::process::id()));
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
        .expect("arrancar el servidor MCP");
    struct Client {
        stdin: std::process::ChildStdin,
        stdout: BufReader<std::process::ChildStdout>,
        next_id: i64,
    }
    impl Client {
        fn request(&mut self, method: &str, params: Value) -> Value {
            self.next_id += 1;
            let message =
                json!({"jsonrpc": "2.0", "id": self.next_id, "method": method, "params": params});
            writeln!(self.stdin, "{message}").expect("escribir el mensaje");
            self.stdin.flush().expect("flush");
            let mut line = String::new();
            self.stdout.read_line(&mut line).expect("leer la respuesta");
            serde_json::from_str(&line).unwrap_or_else(|_| panic!("respuesta no JSON-RPC: {line}"))
        }
        fn call(&mut self, name: &str, arguments: Value) -> Value {
            self.request("tools/call", json!({"name": name, "arguments": arguments}))
        }
        fn notify(&mut self, method: &str) {
            writeln!(
                self.stdin,
                "{}",
                json!({"jsonrpc": "2.0", "method": method})
            )
            .unwrap();
            self.stdin.flush().unwrap();
        }
    }
    let mut client = Client {
        stdin: child.stdin.take().expect("stdin del servidor"),
        stdout: BufReader::new(child.stdout.take().expect("stdout del servidor")),
        next_id: 0,
    };

    let hello = client.request(
        "initialize",
        json!({"protocolVersion": "2024-11-05", "capabilities": {}, "clientInfo": {"name": "it", "version": "0"}}),
    );
    assert_eq!(hello["result"]["protocolVersion"], "2024-11-05");
    client.notify("notifications/initialized");

    // AC7: the fourteen baseline tools keep their prefix and
    // the one recipe door appends with its output schema.
    let listed = client.request("tools/list", json!({}));
    let tools = listed["result"]["tools"].as_array().expect("tools");
    let names: Vec<&str> = tools.iter().filter_map(|t| t["name"].as_str()).collect();
    let baseline14 = [
        "saiakera_discover",
        "saiakera_diagnose",
        "saiakera_film_report",
        "saiakera_repair",
        "saiakera_check_film",
        "saiakera_list_takes",
        "saiakera_open_take",
        "saiakera_read_frame",
        "saiakera_read_clock_range",
        "saiakera_cinematic_context",
        "saiakera_cinematic_impact",
        "saiakera_cinematic_continuity",
        "saiakera_cinematic_compose_preview",
        "saiakera_cinematic_preview_proposal",
    ];
    assert_eq!(
        &names[..14],
        baseline14.as_slice(),
        "baseline prefix: {names:?}"
    );
    assert_eq!(names[14], "saiakera_run_recipe");
    assert_eq!(names.len(), 15, "no tool per recipe or format: {names:?}");
    let door = tools
        .iter()
        .find(|t| t["name"] == "saiakera_run_recipe")
        .unwrap();
    assert_eq!(door["annotations"]["readOnlyHint"], true);
    assert_eq!(
        door["inputSchema"]["properties"]["recipe_id"]["enum"],
        json!([
            "orrery-compare",
            "orrery-review",
            "orrery-inspect",
            "evade-and-fall",
            "station-concept-sheet",
            "pose-2d-character",
            "hold-drawings",
            "orrery-animatic",
            "parallax-landscape",
            "orrery-comic-pages",
            "finish-visibility",
            "k8s-service-lesson",
            "toon-ink"
        ])
    );
    assert!(
        door["outputSchema"].is_object(),
        "structured output schema published"
    );

    // AC1/AC6: topic, describe and full discovery name the
    // same registry entries the invocation accepts.
    let topic = client.call(
        "saiakera_discover",
        json!({"topic": "orrery compare camera"}),
    );
    let topic = &topic["result"]["structuredContent"];
    assert!(
        serde_json::to_string(topic).expect("serializes").len() <= 2048,
        "topic stays compact"
    );
    let topic_results = topic["results"].as_array().expect("topic results");
    assert!(
        topic_results
            .iter()
            .any(|r| r["name"] == "orrery-compare" && r["kind"] == "recipe"),
        "topic names the recipe door: {topic_results:?}"
    );
    assert!(
        topic_results
            .iter()
            .any(|r| r["name"] == "compare" && r["recipe_id"] == "orrery-compare"),
        "compare entry binds its door: {topic_results:?}"
    );
    let described = client.call("saiakera_discover", json!({"describe": "orrery-compare"}));
    let described = &described["result"]["structuredContent"];
    assert_eq!(described["kind"], "recipe");
    assert_eq!(described["descriptor"], "orrery");
    assert_eq!(described["operation"], "compare");
    let full = client.call("saiakera_discover", json!({}));
    let full = &full["result"]["structuredContent"];
    let recipe_ids: Vec<&str> = full["recipes"]
        .as_array()
        .expect("recipes")
        .iter()
        .filter_map(|r| r["id"].as_str())
        .collect();
    assert_eq!(
        recipe_ids,
        [
            "orrery-compare",
            "orrery-review",
            "orrery-inspect",
            "evade-and-fall",
            "station-concept-sheet",
            "pose-2d-character",
            "hold-drawings",
            "orrery-animatic",
            "parallax-landscape",
            "orrery-comic-pages",
            "finish-visibility",
            "k8s-service-lesson",
            "toon-ink"
        ]
    );

    // SAI-191 discovery side (before the `recipe` closure
    // borrows the client): topic and describe resolve the
    // evade-and-fall id with its own rooftop scope.
    let topic = client.call(
        "saiakera_discover",
        json!({"topic": "evade fall rooftop lur"}),
    );
    let topic = &topic["result"]["structuredContent"];
    assert!(
        serde_json::to_string(topic).expect("serializes").len() <= 2048,
        "topic stays compact"
    );
    assert!(
        topic["results"]
            .as_array()
            .expect("topic results")
            .iter()
            .any(|r| r["name"] == "evade-and-fall"
                && r["kind"] == "recipe"
                && r["descriptor"] == "rooftop"),
        "topic names the evade door"
    );
    let described = client.call("saiakera_discover", json!({"describe": "evade-and-fall"}));
    let described = &described["result"]["structuredContent"];
    assert_eq!(described["kind"], "recipe");
    assert_eq!(described["recipe_id"], "evade-and-fall");
    assert_eq!(described["descriptor"], "rooftop");
    assert_eq!(described["limits"]["recipe_evade_compact_max_bytes"], 2048);
    let described_revision = described["revision"]
        .as_str()
        .expect("revision")
        .to_string();

    let mut recipe = |id: &str, arguments: Value| {
        client.call(
            "saiakera_run_recipe",
            json!({"recipe_id": id, "arguments": arguments}),
        )
    };
    let envelope = |response: &Value| -> (bool, Value) {
        let result = &response["result"];
        (
            result["isError"].as_bool().expect("isError flag"),
            result["structuredContent"].clone(),
        )
    };

    // AC2/AC6 (wire form): the installed SDK plan wire over
    // a four-view axis gives the same pick and revision the
    // intent form binds to.
    let resolved =
        saiakera::procedural::OrreryParams::resolve(&saiakera::procedural::ParameterValues::new())
            .expect("default parameters resolve");
    let plan = resolved.expand(7).expect("reference plan expands");
    let wire = json!({
        "version": plan.version, "recipe": plan.recipe, "root": plan.root,
        "subject": plan.subject, "seed": plan.seed.to_string(), "style": plan.style,
        "anchor": plan.anchor, "camera": plan.camera, "goals": plan.goals,
        "freeze": {"from": plan.freeze.from, "until": plan.freeze.until},
        "frames": plan.frames, "fps": plan.fps,
        "parameters": plan.resolved_parameters.iter().map(|p| json!({
            "name": p.name, "value": p.value, "unit": p.unit,
        })).collect::<Vec<_>>(),
    });
    let narrow_axis = json!({"first_deg": -150, "last_deg": 180, "step_deg": 90});
    let wired = recipe(
        "orrery-compare",
        json!({"orrery_plan": wire, "yaw_axis": narrow_axis.clone()}),
    );
    assert_eq!(
        wired["result"]["content"][0]["type"], "text",
        "no image content"
    );
    let (is_error, env) = envelope(&wired);
    assert!(!is_error, "wire compare ok: {env}");
    assert_eq!(env["result"]["picks"][0]["id"], "yaw+30");
    let wired_revision = env["result"]["revision"]
        .as_str()
        .expect("revision")
        .to_string();

    // AC2/AC6 (intent form): omitted fields read the SDK
    // plan defaults. Release runs the full published sweep
    // against the doc-006 oracle; debug runs the same plan
    // over the four-view axis so the lane stays fast.
    let intent_arguments = if cfg!(debug_assertions) {
        json!({"intent": {"scene": "orrery", "seed": "7"}, "yaw_axis": narrow_axis})
    } else {
        json!({"intent": {"scene": "orrery", "seed": "7"}})
    };
    let compared = recipe("orrery-compare", intent_arguments);
    assert_eq!(
        compared["result"]["content"][0]["type"], "text",
        "zero images encoded"
    );
    let text = compared["result"]["content"][0]["text"]
        .as_str()
        .expect("text fallback");
    assert!(
        text.len() <= 2048 + 16,
        "bounded text fallback: {} bytes",
        text.len()
    );
    assert!(
        text.contains("orrery-compare"),
        "fallback derives from the same envelope"
    );
    let (is_error, env) = envelope(&compared);
    assert!(!is_error, "compare ok: {env}");
    assert_eq!(env["recipe_id"], "orrery-compare");
    let result = &env["result"];
    assert_eq!(
        result["revision"], wired_revision,
        "intent and wire bind one revision"
    );
    let compact_len = serde_json::to_string(result).expect("serializes").len();
    assert!(
        compact_len <= 2048,
        "compact domain JSON {compact_len} bytes over cap"
    );
    assert_eq!(env["internal"]["images_encoded"], 0);
    assert_eq!(env["internal"]["encodings"], 0);
    assert_eq!(
        env["internal"]["samples"], result["totals"]["view_checks"],
        "internal samples counted apart from the exchange"
    );
    assert!(
        env["exchange"]["request_bytes"]
            .as_u64()
            .is_some_and(|n| n > 0)
    );
    assert!(
        env["exchange"]["response_bytes"]
            .as_u64()
            .is_some_and(|n| n > 0)
    );
    assert_eq!(
        result["candidates"].as_object().expect("candidates").len(),
        result["totals"]["candidates_requested"]
            .as_u64()
            .expect("requested") as usize
    );
    if cfg!(debug_assertions) {
        assert_eq!(result["totals"]["candidates_requested"], 4);
        assert_eq!(result["picks"][0]["id"], "yaw+30");
    } else {
        // doc-006 oracle through the SDK facade facts.
        assert_eq!(result["status"], "review");
        assert_eq!(result["totals"]["candidates_requested"], 17);
        assert_eq!(result["totals"]["view_checks"], 1428);
        assert_eq!(result["totals"]["world_instants_resolved"], 48);
        let picks: Vec<&str> = result["picks"]
            .as_array()
            .expect("picks")
            .iter()
            .filter_map(|p| p["id"].as_str())
            .collect();
        assert_eq!(picks, ["yaw+0", "yaw+135"], "SDK-equivalent picks");
        assert_eq!(
            result["candidates"]["yaw+0"],
            json!([19, 0.1606, 11, 84, ["show-transit"], true])
        );
        assert_eq!(
            result["candidates"]["yaw+135"][2], 0,
            "zero occluded at +135"
        );
        assert_eq!(result["candidates"]["yaw+135"][4], json!(["clear-subject"]));
    }
    let pick_ref = result["picks"][0]["ref"]
        .as_str()
        .expect("pick ref")
        .to_string();
    let pick_id = result["picks"][0]["id"]
        .as_str()
        .expect("pick id")
        .to_string();

    // AC3/AC5: detail by opaque reference, pure read.
    for _ in 0..2 {
        let inspected = recipe("orrery-inspect", json!({"ref": pick_ref}));
        let (is_error, env) = envelope(&inspected);
        assert!(!is_error, "inspect ok: {env}");
        assert_eq!(env["result"]["id"], pick_id);
        assert_eq!(
            env["result"]["frames"].as_array().expect("frames").len(),
            84
        );
        assert_eq!(env["internal"]["redrawn"], false);
        assert_eq!(
            env["internal"]["samples"], 0,
            "a detail fetch draws nothing"
        );
        assert_eq!(env["internal"]["encodings"], 0);
    }
    let stale_ref = format!("sai-compare-detail/v1:{pick_id}:{}", "0".repeat(64));
    let stale = recipe("orrery-inspect", json!({"ref": stale_ref}));
    assert!(
        stale.get("error").is_none(),
        "domain refusal is not a protocol error"
    );
    let (is_error, env) = envelope(&stale);
    assert!(is_error);
    assert_eq!(env["error"]["code"], "stale_detail_reference");
    assert!(
        env["error"]["next_action"]
            .as_str()
            .is_some_and(|s| !s.is_empty())
    );
    let foreign = recipe("orrery-inspect", json!({"ref": "not-a-reference"}));
    let (_, env) = envelope(&foreign);
    assert_eq!(env["error"]["code"], "foreign_reference");

    // AC6/AC3: program text, unexpected fields and unknown
    // recipes refuse as domain results without project paths.
    let scripted = recipe(
        "orrery-compare",
        json!({"intent": {"scene": "orrery", "seed": "7"}, "script": "evil()"}),
    );
    let (is_error, env) = envelope(&scripted);
    assert!(is_error);
    assert_eq!(env["error"]["code"], "program_text_not_allowed");
    let unexpected = recipe(
        "orrery-review",
        json!({"intent": {"scene": "orrery", "seed": "7"}, "bogus": 1}),
    );
    let (_, env) = envelope(&unexpected);
    assert_eq!(env["error"]["code"], "invalid_arguments");
    let unknown = recipe("orrery-bogus", json!({}));
    let (_, env) = envelope(&unknown);
    assert_eq!(env["error"]["code"], "unknown_recipe");
    let refusal_text = format!(
        "{} {}",
        env["error"]["message"], env["error"]["next_action"]
    );
    assert!(
        !refusal_text.contains("/examples") && !refusal_text.contains(root),
        "safe recovery without project paths: {refusal_text}"
    );

    // AC3: review references, then a still by reference.
    let reviewed = recipe(
        "orrery-review",
        json!({"intent": {"scene": "orrery", "seed": "7"}}),
    );
    let (is_error, env) = envelope(&reviewed);
    assert!(!is_error, "review ok: {env}");
    let review_result = &env["result"];
    assert_eq!(review_result["stills"].as_array().expect("stills").len(), 8);
    assert_eq!(review_result["events"].as_array().expect("events").len(), 8);
    assert_eq!(review_result["coverage"]["covers_all_frames"], false);
    assert_eq!(review_result["counters"]["bytes_attached"], 0);
    assert_eq!(env["internal"]["images_encoded"], 0);
    assert!(
        serde_json::to_string(review_result)
            .expect("serializes")
            .len()
            <= 4096,
        "compact review within its cap"
    );
    let still = &review_result["stills"][0];
    let still_ref = still["ref"].as_str().expect("still ref").to_string();
    let still_montage = still["montage"].clone();
    let inspected = recipe("orrery-inspect", json!({"ref": still_ref}));
    let (is_error, env) = envelope(&inspected);
    assert!(!is_error, "still inspect ok: {env}");
    assert_eq!(env["result"]["still"]["ref"], still_ref);
    assert_eq!(env["result"]["fact"]["montage"], still_montage);
    assert_eq!(env["internal"]["redrawn"], false);
    assert_eq!(env["internal"]["encodings"], 0, "inspect never re-encodes");
    let stale_still = format!("sai-review-still/v1:{}:{}", still_montage, "0".repeat(64));
    let stale = recipe("orrery-inspect", json!({"ref": stale_still}));
    let (is_error, env) = envelope(&stale);
    assert!(is_error);
    assert_eq!(env["error"]["code"], "stale_review_reference");

    // AC3: an oversized explicit preview is denied whole.
    let frames: Vec<u32> = (0..64).collect();
    let oversized = recipe(
        "orrery-review",
        json!({"intent": {"scene": "orrery", "seed": "7"}, "frames": frames}),
    );
    let (is_error, env) = envelope(&oversized);
    assert!(is_error, "oversized preview denied: {env}");
    assert_eq!(env["error"]["code"], "result_too_large");

    // SAI-191 AC1/AC2: the evade-and-fall descriptor joins
    // the same door (topic/describe above). The brief
    // invocation returns the descriptor facts and declared
    // tolerances as compact domain JSON with zero encoded
    // images, while program text, unexpected fields and a
    // stale expected revision refuse in the domain channel.
    // The SAI-156 recipes above stay unchanged.
    let evaded = recipe(
        "evade-and-fall",
        json!({"intent": {
            "scene": "rooftop", "actor": "Lur", "action": "evade-and-fall",
            "camera": "bullet-time", "look": "wet-night", "duration": 6,
            "constraints": [
                "continuous-camera", "natural-body-motion", "visible-hands",
                "grounded-feet", "remain-grounded",
            ],
        }}),
    );
    assert_eq!(
        evaded["result"]["content"][0]["type"], "text",
        "no image content"
    );
    let (is_error, env) = envelope(&evaded);
    assert!(!is_error, "evade brief ok: {env}");
    assert_eq!(env["recipe_id"], "evade-and-fall");
    assert_eq!(env["internal"]["images_encoded"], 0);
    assert_eq!(env["internal"]["encodings"], 0);
    let result = &env["result"];
    let compact_len = serde_json::to_string(result).expect("serializes").len();
    assert!(
        compact_len <= 2048,
        "compact domain JSON {compact_len} bytes over cap"
    );
    assert_eq!(result["schema"], "saiakera.evade-fall.v1");
    assert_eq!(result["recipe"], "evade-and-fall");
    assert_eq!(result["environment"], "urban-rooftop");
    assert_eq!(result["hold"], json!({"from": 36, "until": 84}));
    assert_eq!(result["constraints"][0], "continuous-camera");
    assert_eq!(result["tolerances"]["support_gap_m"], 0.02);
    assert_eq!(result["tolerances"]["hand_visible_fraction_min"], 0.25);
    assert_eq!(
        result["capabilities"]["skin_deformation"],
        "unsupported_rigid_part_pose_mapping_only"
    );
    assert_eq!(result["capabilities"]["planar_mapping"], "absent");
    assert_eq!(result["intent"]["outfit"], "long-jacket");
    assert_eq!(result["intent"]["impact_world_frame"], 48);

    let scripted = recipe(
        "evade-and-fall",
        json!({"intent": {"scene": "rooftop"}, "script": "evil()"}),
    );
    let (is_error, env) = envelope(&scripted);
    assert!(is_error);
    assert_eq!(env["error"]["code"], "program_text_not_allowed");
    let unexpected = recipe(
        "evade-and-fall",
        json!({"intent": {"scene": "rooftop"}, "bogus": 1}),
    );
    let (_, env) = envelope(&unexpected);
    assert_eq!(env["error"]["code"], "invalid_arguments");
    let stale = recipe(
        "evade-and-fall",
        json!({"intent": {"scene": "rooftop"}, "expected_revision": "stale-revision"}),
    );
    let (_, env) = envelope(&stale);
    assert_eq!(env["error"]["code"], "stale_revision");
    assert!(
        !format!(
            "{} {}",
            env["error"]["message"], env["error"]["next_action"]
        )
        .contains(root),
        "safe recovery without project paths"
    );
    let fresh = recipe(
        "evade-and-fall",
        json!({"intent": {"scene": "rooftop"}, "expected_revision": described_revision}),
    );
    let (is_error, env) = envelope(&fresh);
    assert!(!is_error, "the describe revision is fresh: {env}");

    // SAI-181: the station concept sheet joins the same
    // door. Six concepts, three picks, image-free
    // thumbnails, zero encodings; a tiny envelope is an
    // honest no_match envelope (failed rule, no winner),
    // while stale source and excess thumbnails refuse in
    // the domain channel with typed codes.
    let sheet = recipe("station-concept-sheet", json!({"seed": 7, "thumbnails": 3}));
    let (is_error, env) = envelope(&sheet);
    assert!(!is_error, "concept sheet ok: {env}");
    assert_eq!(env["recipe_id"], "station-concept-sheet");
    assert_eq!(env["internal"]["encodings"], 0);
    assert_eq!(env["internal"]["variants"], 6);
    let result = &env["result"];
    let compact_len = serde_json::to_string(result).expect("serializes").len();
    assert!(
        compact_len <= 8192,
        "compact domain JSON {compact_len} bytes over cap"
    );
    assert_eq!(result["schema"], "saiakera.concept-sheet.v1");
    assert_eq!(result["status"], "selected");
    assert_eq!(result["total_concepts"], 6);
    assert_eq!(
        result["candidates"].as_array().expect("candidates").len(),
        6
    );
    assert_eq!(result["picks"].as_array().expect("picks").len(), 3);
    assert!(
        result["picks"][0]["reasons"]
            .as_array()
            .expect("reasons")
            .len()
            <= 3
    );
    assert_eq!(result["thumbnails"].as_array().expect("thumbs").len(), 3);
    assert_eq!(result["thumbnails"][0]["encoded"], false);
    assert_eq!(result["counters"]["charged_variants"], 6);
    assert_eq!(result["counters"]["encodings"], 0);

    let no_match = recipe(
        "station-concept-sheet",
        json!({"seed": 7, "thumbnails": 3, "frame_max_size_m": [10.0, 2.0, 2.0]}),
    );
    let (is_error, env) = envelope(&no_match);
    assert!(!is_error, "no_match is an envelope, not an error: {env}");
    assert_eq!(env["result"]["status"], "no_match");
    assert_eq!(env["result"]["failed_rule"], "fits-frame-envelope");
    assert_eq!(env["result"]["picks"].as_array().expect("picks").len(), 0);
    assert_eq!(
        env["result"]["thumbnails"]
            .as_array()
            .expect("thumbs")
            .len(),
        0
    );

    let stale_sheet = recipe(
        "station-concept-sheet",
        json!({"expected_revision": "stale-revision"}),
    );
    let (is_error, env) = envelope(&stale_sheet);
    assert!(is_error);
    assert_eq!(env["error"]["code"], "stale_source");
    let many_thumbs = recipe("station-concept-sheet", json!({"thumbnails": 4}));
    let (_, env) = envelope(&many_thumbs);
    assert_eq!(env["error"]["code"], "invalid_thumbnails");
    let imaged = recipe("station-concept-sheet", json!({"images": 1}));
    let (_, env) = envelope(&imaged);
    assert_eq!(env["error"]["code"], "images_not_supported");

    // SAI-183: the 2D character pose joins the same door.
    // One whole-character call poses the evasive beat and
    // swaps the expression as data; the projected
    // semantic hand anchors travel compact with zero
    // encodings and do not move when the face changes.
    // Per-joint arguments, unknown beats and nonzero
    // images refuse in the domain channel.
    let posed = recipe(
        "pose-2d-character",
        json!({"beat": "evasive", "expression_id": "smile"}),
    );
    let (is_error, env) = envelope(&posed);
    assert!(!is_error, "pose ok: {env}");
    assert_eq!(env["recipe_id"], "pose-2d-character");
    assert_eq!(env["internal"]["encodings"], 0);
    assert_eq!(env["internal"]["images_encoded"], 0);
    let result = &env["result"];
    let compact_len = serde_json::to_string(result).expect("serializes").len();
    assert!(
        compact_len <= 8192,
        "compact domain JSON {compact_len} bytes over cap"
    );
    assert_eq!(result["schema"], "saiakera.character2d.v1");
    assert_eq!(result["actor_id"], "Mira");
    assert_eq!(result["beat"], "evasive");
    assert_eq!(result["expression"], "smile");
    assert_eq!(result["contact"], "not_inferred_3d");
    assert_eq!(result["counters"]["encodings"], 0);
    assert_eq!(result["counters"]["parts"], 17);
    let anchors = result["hand_anchors"].clone();
    let anchor_rows = anchors.as_array().expect("anchors travel");
    assert_eq!(anchor_rows.len(), 2);
    assert_eq!(anchor_rows[0]["anchor_id"], "leftHand");
    assert_eq!(anchor_rows[0]["part_id"], "hand-l");
    assert_eq!(anchor_rows[1]["anchor_id"], "rightHand");
    assert_eq!(anchor_rows[1]["part_id"], "hand-r");

    let swapped = recipe(
        "pose-2d-character",
        json!({"beat": "evasive", "expression_id": "neutral"}),
    );
    let (is_error, env) = envelope(&swapped);
    assert!(!is_error, "swap ok: {env}");
    assert_eq!(env["result"]["hand_anchors"], anchors);
    assert_eq!(env["result"]["parts"], result["parts"]);

    let jointed = recipe(
        "pose-2d-character",
        json!({"joint": "elbow-l", "angle_deg": 40}),
    );
    let (is_error, env) = envelope(&jointed);
    assert!(is_error);
    assert_eq!(env["error"]["code"], "invalid_arguments");
    let bad_beat = recipe("pose-2d-character", json!({"beat": "somersault"}));
    let (_, env) = envelope(&bad_beat);
    assert_eq!(env["error"]["code"], "unknown_beat");
    let imaged = recipe("pose-2d-character", json!({"images": 1}));
    let (_, env) = envelope(&imaged);
    assert_eq!(env["error"]["code"], "images_not_supported");

    // SAI-184: the twos-and-threes drawing holds join
    // the same door. One typed call samples F27 —
    // drawing-13 on threes with the pivot squash
    // applied — compact with zero encodings, host
    // launches and remote opens; a per-frame host
    // argument, out-of-range frames and nonzero images
    // refuse in the domain channel.
    let held = recipe("hold-drawings", json!({"frame": 27}));
    let (is_error, env) = envelope(&held);
    assert!(!is_error, "holds ok: {env}");
    assert_eq!(env["recipe_id"], "hold-drawings");
    assert_eq!(env["internal"]["encodings"], 0);
    assert_eq!(env["internal"]["host_launches"], 0);
    assert_eq!(env["internal"]["remote_resources_opened"], 0);
    let result = &env["result"];
    let compact_len = serde_json::to_string(result).expect("serializes").len();
    assert!(
        compact_len <= 8192,
        "compact domain JSON {compact_len} bytes over cap"
    );
    assert_eq!(result["schema"], "saiakera.drawing-holds.v1");
    assert_eq!(result["frame"], 27);
    assert_eq!(result["drawing_id"], "drawing-13");
    assert_eq!(result["drawing_index"], 13);
    assert_eq!(result["exposure"]["hold_frames"], 3);
    assert_eq!(result["squash"]["applied"], true);
    assert_eq!(result["counters"]["unique_drawings"], 20);
    assert_eq!(result["counters"]["outputs"], 48);
    assert_eq!(result["counters"]["host_launches"], 0);
    assert_eq!(result["schedule"].as_array().expect("schedule").len(), 20);

    let hosted = recipe(
        "hold-drawings",
        json!({"frame": 27, "host": "launch-per-frame"}),
    );
    let (is_error, env) = envelope(&hosted);
    assert!(is_error);
    assert_eq!(env["error"]["code"], "invalid_arguments");
    let out_of_range = recipe("hold-drawings", json!({"frame": 48}));
    let (_, env) = envelope(&out_of_range);
    assert_eq!(env["error"]["code"], "frame_out_of_range");
    let imaged = recipe("hold-drawings", json!({"images": 1}));
    let (_, env) = envelope(&imaged);
    assert_eq!(env["error"]["code"], "images_not_supported");

    // SAI-185: the four-layer parallax landscape
    // joins the same door. One typed call at frame
    // 24, pan +60 returns the exact shifts and the
    // anchored subject compact with zero encodings;
    // a vegetation-scoped reseed regenerates only
    // that layer's fingerprint; cone, pan, shape
    // and image refusals stay in the domain channel.
    let panned = recipe("parallax-landscape", json!({"frame": 24, "pan_x_px": 60}));
    let (is_error, env) = envelope(&panned);
    assert!(!is_error, "parallax ok: {env}");
    assert_eq!(env["recipe_id"], "parallax-landscape");
    assert_eq!(env["internal"]["encodings"], 0);
    assert_eq!(env["internal"]["images_encoded"], 0);
    let result = env["result"].clone();
    let compact_len = serde_json::to_string(&result).expect("serializes").len();
    assert!(
        compact_len <= 8192,
        "compact domain JSON {compact_len} bytes over cap"
    );
    assert_eq!(result["schema"], "saiakera.parallax.v1");
    assert_eq!(result["frame"], 24);
    assert_eq!(result["counters"]["encodings"], 0);
    assert_eq!(result["counters"]["layers"], 4);
    assert_eq!(result["plate"]["depth_claim"], "flat_plane_only");
    assert_eq!(result["plate"]["unseen_sides_claimed"], false);
    assert_eq!(result["plate"]["volumetric_depth_claimed"], false);
    assert_eq!(
        result["occlusion_order"],
        json!([
            "sky",
            "mountains",
            "vegetation",
            "walker",
            "foreground",
            "label:title",
            "label:subject-note"
        ])
    );
    let layer_rows = result["layers"].as_array().expect("layer rows travel");
    let shifts: Vec<f64> = layer_rows
        .iter()
        .map(|row| row["shift_px"][0].as_f64().expect("shift travels"))
        .collect();
    assert_eq!(shifts, [-6.0, -18.0, -36.0, -72.0]);
    let fingerprints: Vec<String> = layer_rows
        .iter()
        .map(|row| {
            row["fingerprint"]
                .as_str()
                .expect("fingerprint travels")
                .to_string()
        })
        .collect();
    let labels = result["screen_labels"].clone();

    let reseeded = recipe(
        "parallax-landscape",
        json!({"frame": 24, "pan_x_px": 60, "vegetation_seed": 99}),
    );
    let (is_error, env) = envelope(&reseeded);
    assert!(!is_error, "reseeded parallax ok: {env}");
    let reseeded_result = &env["result"];
    assert_eq!(
        reseeded_result["reuse"]["regenerated_layers"],
        json!(["vegetation"])
    );
    assert_eq!(
        reseeded_result["reuse"]["reused_layers"],
        json!(["sky", "mountains", "foreground"])
    );
    let reseeded_fingerprints: Vec<String> = reseeded_result["layers"]
        .as_array()
        .expect("layer rows travel")
        .iter()
        .map(|row| {
            row["fingerprint"]
                .as_str()
                .expect("fingerprint")
                .to_string()
        })
        .collect();
    assert_eq!(reseeded_fingerprints[0], fingerprints[0], "sky reused");
    assert_eq!(
        reseeded_fingerprints[1], fingerprints[1],
        "mountains reused"
    );
    assert_ne!(
        reseeded_fingerprints[2], fingerprints[2],
        "vegetation regenerated"
    );
    assert_eq!(
        reseeded_fingerprints[3], fingerprints[3],
        "foreground reused"
    );

    let labels_again = recipe(
        "parallax-landscape",
        json!({"frame": 47, "pan_x_px": -180, "pan_y_px": 45}),
    );
    let (is_error, env) = envelope(&labels_again);
    assert!(!is_error, "opposite pan ok: {env}");
    assert_eq!(env["result"]["screen_labels"], labels);

    let coned = recipe("parallax-landscape", json!({"plate_yaw_deg": 30}));
    let (is_error, env) = envelope(&coned);
    assert!(is_error);
    assert_eq!(env["error"]["code"], "view_outside_cone");
    let badly_panned = recipe("parallax-landscape", json!({"pan_x_px": 999}));
    let (is_error, env) = envelope(&badly_panned);
    assert!(is_error);
    assert_eq!(env["error"]["code"], "invalid_pan");
    let elemented = recipe("parallax-landscape", json!({"tree": 3}));
    let (is_error, env) = envelope(&elemented);
    assert!(is_error);
    assert_eq!(env["error"]["code"], "invalid_arguments");
    let imaged = recipe("parallax-landscape", json!({"images": 1}));
    let (_, env) = envelope(&imaged);
    assert_eq!(env["error"]["code"], "images_not_supported");

    // SAI-192: the published finish-visibility door runs
    // the same evaluation as the CLI/SDK surface. A front
    // rail is a finish-only failure at index 0 with both
    // evidence keys traveling; a rear rail passes. Domain
    // refusals keep the finish module's stable codes.
    let front = recipe("finish-visibility", json!({"finish_placements": ["front"]}));
    let (is_error, env) = envelope(&front);
    assert!(!is_error, "finish front ok: {env}");
    assert_eq!(env["recipe_id"], "finish-visibility");
    assert_eq!(env["internal"]["encodings"], 0);
    assert_eq!(env["internal"]["images_encoded"], 0);
    let result = env["result"].clone();
    assert_eq!(result["schema"], "saiakera.finish-visibility.v1");
    assert_eq!(result["baseline_verdict"], "pass");
    assert_eq!(result["finish_verdict"], "fail");
    assert_eq!(result["director_summary"]["finish_only_failure"], true);
    assert_eq!(result["director_summary"]["first_divergent_index"], 0);
    assert_eq!(result["baseline_keys"][0]["representation"], "baseline");
    assert_eq!(result["finish_keys"][0]["representation"], "finish");
    assert_eq!(
        result["baseline_keys"][0]["asset_digest"]
            .as_str()
            .unwrap()
            .len(),
        64
    );
    let rear = recipe("finish-visibility", json!({"finish_placements": ["rear"]}));
    let (is_error, env) = envelope(&rear);
    assert!(!is_error, "finish rear ok: {env}");
    assert_eq!(env["result"]["finish_verdict"], "pass");
    assert_eq!(env["result"]["first_divergent_index"], Value::Null);
    let unattributed = recipe(
        "finish-visibility",
        json!({"finish_placements": ["rear"], "revision": ""}),
    );
    let (is_error, env) = envelope(&unattributed);
    assert!(is_error);
    assert_eq!(env["error"]["code"], "incomplete_finish_attribution");
    let empty_series = recipe("finish-visibility", json!({"finish_placements": []}));
    let (is_error, env) = envelope(&empty_series);
    assert!(is_error);
    assert_eq!(env["error"]["code"], "incomplete_frame_coverage");
    let imaged = recipe("finish-visibility", json!({"images": 1}));
    let (_, env) = envelope(&imaged);
    assert_eq!(env["error"]["code"], "images_not_supported");

    // AC4: no commit or approval through either door.
    let committing = recipe("accept", json!({}));
    let (is_error, env) = envelope(&committing);
    assert!(is_error);
    assert_eq!(env["error"]["code"], "unknown_recipe");
    let accepted = client.call("saiakera_accept", json!({}));
    assert_eq!(accepted["error"]["data"]["code"], "operation_not_allowed");

    drop(client);
    let output = child.wait_with_output().expect("esperar al servidor");
    assert!(output.status.success(), "el servidor sale limpio al EOF");
    let _ = std::fs::remove_dir_all(&store);
}

/// SAI-201 AC1 over real stdio, starting with no revision: one
/// bounded film projection (compact domain JSON within the
/// 2048-byte topic cap, no full discovery sweep) binds the
/// effective revision and selected take, and one clock-range
/// call then returns the same 15 rows and pauses as the CLI
/// `clock-range` over the same film file. Stale cache keys,
/// unknown projections and stale revisions keep their stable
/// codes; nothing is framed or drawn.
#[test]
fn cliente_real_lee_el_reloj_desde_la_proyeccion_acotada() {
    use std::io::{BufRead, BufReader, Write as _};

    let root = std::env::temp_dir().join(format!("saiakera-mcp-proj-{}", std::process::id()));
    let store =
        std::env::temp_dir().join(format!("saiakera-mcp-proj-store-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let _ = std::fs::remove_dir_all(&store);
    std::fs::create_dir_all(&root).expect("temp root creates");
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
    let film: saiakera::film::Film =
        serde_json::from_value(rehearsal["film"].clone()).expect("film field parses");
    let library_revision = film.revision();

    let mut child = Command::new(env!("CARGO_BIN_EXE_saiakera"))
        .args(["mcp", "--root"])
        .arg(&root)
        .args(["--film", "film.json", "--store"])
        .arg(&store)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("arrancar el servidor MCP");
    struct Client {
        stdin: std::process::ChildStdin,
        stdout: BufReader<std::process::ChildStdout>,
        next_id: i64,
    }
    impl Client {
        /// Returns (wire bytes of the JSON-RPC line, parsed response).
        fn request(&mut self, method: &str, params: Value) -> (usize, Value) {
            self.next_id += 1;
            let message =
                json!({"jsonrpc": "2.0", "id": self.next_id, "method": method, "params": params});
            writeln!(self.stdin, "{message}").expect("escribir el mensaje");
            self.stdin.flush().expect("flush");
            let mut line = String::new();
            self.stdout.read_line(&mut line).expect("leer la respuesta");
            let value: Value = serde_json::from_str(&line)
                .unwrap_or_else(|_| panic!("respuesta no JSON-RPC: {line}"));
            (line.trim_end().len(), value)
        }
        fn call(&mut self, name: &str, arguments: Value) -> (usize, Value) {
            self.request("tools/call", json!({"name": name, "arguments": arguments}))
        }
        fn notify(&mut self, method: &str) {
            writeln!(
                self.stdin,
                "{}",
                json!({"jsonrpc": "2.0", "method": method})
            )
            .unwrap();
            self.stdin.flush().unwrap();
        }
    }
    let mut client = Client {
        stdin: child.stdin.take().expect("stdin del servidor"),
        stdout: BufReader::new(child.stdout.take().expect("stdout del servidor")),
        next_id: 0,
    };
    let hello = client.request(
        "initialize",
        json!({"protocolVersion": "2024-11-05", "capabilities": {}, "clientInfo": {"name": "it", "version": "0"}}),
    );
    assert_eq!(hello.1["result"]["protocolVersion"], "2024-11-05");
    client.notify("notifications/initialized");

    // Business call 1: the bounded film projection. Compact
    // and wire lengths are measured separately (AC1).
    let (wire, projection) = client.call("saiakera_discover", json!({"projection": "film"}));
    let projection = &projection["result"]["structuredContent"];
    let compact = serde_json::to_string(projection).expect("serializes").len();
    assert!(
        compact <= 2048,
        "projection compact {compact} over the topic cap: {projection}"
    );
    assert!(
        wire < 8192,
        "projection wire {wire} must stay far below the full sweep"
    );
    assert_eq!(projection["schema"], "saiakera.discovery.projection.v1");
    assert_eq!(projection["projection"], "film");
    assert_eq!(projection["film"], "walk-two-shot");
    let revision = projection["revision"]
        .as_str()
        .expect("revision")
        .to_string();
    assert_eq!(revision, library_revision);
    assert_eq!(projection["base_revision"], library_revision);
    assert_eq!(projection["selected_take_id"], Value::Null);
    assert_eq!(projection["jobs"]["enabled"], false);
    // Stale references keep their stable codes (AC2):
    // a foreign cache key and an unknown projection are
    // refused before any projection is served.
    let (_, stale) = client.call(
        "saiakera_discover",
        json!({"projection": "film", "expected_cache_key": "0".repeat(64)}),
    );
    assert_eq!(stale["error"]["data"]["code"], "stale_discovery");
    let (_, unknown) = client.call("saiakera_discover", json!({"projection": "scene"}));
    assert_eq!(unknown["error"]["data"]["code"], "invalid_arguments");

    // The compact topic binds the same revision on its
    // clock-range entry (AC1, topic surface of the grant).
    let (_, topic) = client.call("saiakera_discover", json!({"topic": "clock range montage"}));
    let topic = &topic["result"]["structuredContent"];
    assert!(
        serde_json::to_string(topic).expect("serializes").len() <= 2048,
        "topic stays compact"
    );
    let clock_entry = topic["results"]
        .as_array()
        .expect("topic results")
        .iter()
        .find(|entry| entry["name"] == "clock-range")
        .expect("clock-range shortlisted");
    assert_eq!(clock_entry["film_revision"], revision);
    assert_eq!(clock_entry["selected_take_id"], Value::Null);

    // Business call 2: the clock range bound by the
    // projection revision -- no frame, no rasterization.
    let (_, clock) = client.call(
        "saiakera_read_clock_range",
        json!({"start": 41, "end": 56, "base_revision": revision}),
    );
    let clock = &clock["result"];
    assert_eq!(
        clock["content"][0]["type"], "text",
        "no image drawn: {clock}"
    );
    let structured = &clock["structuredContent"];
    assert_eq!(structured["revision"], revision);
    let rows = structured["rows"].as_array().expect("rows");
    assert_eq!(rows.len(), 15);
    let worlds: Vec<u64> = rows
        .iter()
        .map(|row| row["world"].as_u64().expect("world index"))
        .collect();
    assert_eq!(
        worlds,
        vec![41, 42, 42, 42, 42, 42, 42, 42, 42, 42, 42, 42, 42, 42, 43]
    );
    assert_eq!(
        structured["pauses"],
        json!([{"shot": "B", "start": 42, "end": 54, "world": 42}])
    );
    assert!(
        serde_json::to_string(structured).expect("serializes").len() <= 2048,
        "clock compact within the topic cap"
    );

    // Same 15 rows as the CLI over the same film file.
    let cli = Command::new(env!("CARGO_BIN_EXE_saiakera"))
        .args(["clock-range"])
        .arg(root.join("film.json"))
        .args(["41", "56"])
        .output()
        .expect("CLI clock-range runs");
    assert!(cli.status.success(), "CLI clock-range succeeds");
    let cli_value: Value = serde_json::from_slice(&cli.stdout).expect("CLI clock-range parses");
    assert_eq!(cli_value["rows"], structured["rows"]);
    assert_eq!(cli_value["pauses"], structured["pauses"]);
    assert_eq!(cli_value["revision"], structured["revision"]);

    // A stale revision is still refused with its stable code.
    let (_, stale_clock) = client.call(
        "saiakera_read_clock_range",
        json!({"start": 41, "end": 56, "base_revision": "0".repeat(64)}),
    );
    assert_eq!(stale_clock["error"]["data"]["code"], "stale_revision");

    drop(client);
    let output = child.wait_with_output().expect("esperar al servidor");
    assert!(output.status.success(), "el servidor sale limpio al EOF");
    let _ = std::fs::remove_dir_all(&root);
    let _ = std::fs::remove_dir_all(&store);
}

/// SAI-201 AC2 over real stdio in three grant configurations
/// (no jobs endpoint, status-only, full grant): `tools/list`,
/// the full discovery `tools` inventory, the published
/// `jobs` block and describe/topic availability all reconcile
/// with the grant. Denied actions are named explicitly and
/// still refused at dispatch with their existing codes.
#[test]
fn cliente_real_reconcilia_trabajos_con_el_grant() {
    fn session_cfg(
        input: &str,
        tag: &str,
        jobs: Option<&std::path::Path>,
        extra: &[&str],
    ) -> Vec<Value> {
        let root = concat!(env!("CARGO_MANIFEST_DIR"), "/examples");
        let store =
            std::env::temp_dir().join(format!("saiakera-mcp-jobs201-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&store);
        let mut argv: Vec<std::ffi::OsString> = vec![
            "mcp".into(),
            "--root".into(),
            root.into(),
            "--scene".into(),
            "puerto.json".into(),
            "--film".into(),
            "film-repara-libre.json".into(),
            "--store".into(),
            store.as_os_str().into(),
        ];
        if let Some(dir) = jobs {
            argv.push("--jobs".into());
            argv.push(dir.as_os_str().into());
        }
        argv.extend(extra.iter().map(std::ffi::OsString::from));
        let mut child = Command::new(env!("CARGO_BIN_EXE_saiakera"))
            .args(&argv)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("arrancar el servidor MCP");
        child
            .stdin
            .take()
            .expect("stdin del servidor")
            .write_all(input.as_bytes())
            .expect("escribir la sesión");
        let output = child.wait_with_output().expect("esperar al servidor");
        assert!(output.status.success(), "el servidor sale limpio al EOF");
        let stdout = String::from_utf8(output.stdout).expect("stdout utf8");
        let responses: Vec<Value> = stdout
            .lines()
            .map(|line| {
                serde_json::from_str(line).unwrap_or_else(|_| panic!("stdout contaminado: {line}"))
            })
            .collect();
        let _ = std::fs::remove_dir_all(&store);
        responses
    }
    fn listed(responses: &[Value], id: i64) -> Vec<String> {
        by_id(responses, id)["result"]["tools"]
            .as_array()
            .expect("tools")
            .iter()
            .filter_map(|t| t["name"].as_str().map(str::to_string))
            .collect()
    }
    fn discovered_tools(responses: &[Value], id: i64) -> Vec<String> {
        by_id(responses, id)["result"]["structuredContent"]["tools"]
            .as_array()
            .expect("discovered tools")
            .iter()
            .filter_map(|t| t.as_str().map(str::to_string))
            .collect()
    }
    let handshake = |id: i64| json!({"jsonrpc": "2.0", "id": id, "method": "initialize", "params": {"protocolVersion": "2024-11-05", "capabilities": {}, "clientInfo": {"name": "it", "version": "0"}}});
    let list_and_discover = |next: &[Value]| -> String {
        let mut messages = vec![
            handshake(1),
            json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
            json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {}}),
            json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {"name": "saiakera_discover", "arguments": {}}}),
        ];
        messages.extend(next.iter().cloned());
        messages
            .iter()
            .map(|m| m.to_string())
            .collect::<Vec<_>>()
            .join("\n")
            + "\n"
    };
    let submit = json!({
        "idempotency_key": "stdio-201-k1",
        "base_revision": "revision-puerto-v1",
        "backend": "fake-render-v1",
        "frame": 72, "count": 960, "fps": 24, "end_cm": 550,
        "quota_amount": 120, "quota_unit": "frames",
        "expires_on": "2026-12-31", "date": "2026-12-21"
    });
    let describe = |id: i64, name: &str| json!({"jsonrpc": "2.0", "id": id, "method": "tools/call", "params": {"name": "saiakera_discover", "arguments": {"describe": name}}});
    // Without jobs: no job tool anywhere, every denial named.
    let input = list_and_discover(&[
        describe(4, "job-submit"),
        json!({"jsonrpc": "2.0", "id": 5, "method": "tools/call", "params": {"name": "saiakera_job_submit", "arguments": submit}}),
    ]);
    let responses = session_cfg(&input, "readonly", None, &[]);
    let names = listed(&responses, 2);
    assert!(
        !names.iter().any(|n| n.contains("job")),
        "readonly lists no jobs: {names:?}"
    );
    assert_eq!(discovered_tools(&responses, 3), names);
    let jobs = &by_id(&responses, 3)["result"]["structuredContent"]["jobs"];
    assert_eq!(jobs["enabled"], false);
    assert_eq!(jobs["callable_tools"], json!([]));
    assert_eq!(
        jobs["denied_tools"],
        json!([
            "saiakera_job_submit",
            "saiakera_job_status",
            "saiakera_job_cancel"
        ])
    );
    let described = &by_id(&responses, 4)["result"]["structuredContent"];
    assert_eq!(described["callable"], false);
    assert!(
        described["unavailable_reason"]
            .as_str()
            .is_some_and(|r| r.contains("--jobs")),
        "endpoint named: {described}"
    );
    assert_eq!(
        by_id(&responses, 5)["error"]["data"]["code"],
        "operation_not_allowed"
    );

    // Full grant: all three advertised in both inventories,
    // nothing denied, and a job submitted for the next leg.
    let jobs_dir =
        std::env::temp_dir().join(format!("saiakera-mcp-jobs201-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&jobs_dir);
    let input = list_and_discover(&[
        describe(4, "job-submit"),
        json!({"jsonrpc": "2.0", "id": 5, "method": "tools/call", "params": {"name": "saiakera_job_submit", "arguments": submit}}),
    ]);
    let responses = session_cfg(&input, "full", Some(&jobs_dir), &[]);
    let names = listed(&responses, 2);
    for tool in [
        "saiakera_job_submit",
        "saiakera_job_status",
        "saiakera_job_cancel",
    ] {
        assert!(names.iter().any(|n| n == tool), "{tool} listed: {names:?}");
    }
    assert_eq!(discovered_tools(&responses, 3), names);
    let jobs = &by_id(&responses, 3)["result"]["structuredContent"]["jobs"];
    assert_eq!(jobs["enabled"], true);
    assert_eq!(jobs["denied_tools"], json!([]));
    assert_eq!(
        by_id(&responses, 4)["result"]["structuredContent"]["callable"],
        true
    );
    let job_id = by_id(&responses, 5)["result"]["structuredContent"]["job"]["job_id"]
        .as_str()
        .expect("job id")
        .to_string();

    // Status-only over the same store: status alone is
    // listed and callable; submit and cancel are omitted
    // from both inventories, named denied in discovery,
    // reported unavailable in describe/topic, and still
    // refused at dispatch (existing denial checks).
    let input = list_and_discover(&[
        describe(4, "job-status"),
        describe(5, "job-cancel"),
        json!({"jsonrpc": "2.0", "id": 6, "method": "tools/call", "params": {"name": "saiakera_discover", "arguments": {"topic": "job cancel stop"}}}),
        json!({"jsonrpc": "2.0", "id": 7, "method": "tools/call", "params": {"name": "saiakera_job_status", "arguments": {"job_id": job_id}}}),
        json!({"jsonrpc": "2.0", "id": 8, "method": "tools/call", "params": {"name": "saiakera_job_submit", "arguments": submit}}),
        json!({"jsonrpc": "2.0", "id": 9, "method": "tools/call", "params": {"name": "saiakera_job_cancel", "arguments": {"job_id": job_id, "reason": "nope", "date": "2026-12-21"}}}),
    ]);
    let responses = session_cfg(&input, "status", Some(&jobs_dir), &["--job-actions=status"]);
    let names = listed(&responses, 2);
    let job_names: Vec<&str> = names
        .iter()
        .map(String::as_str)
        .filter(|n| n.contains("job"))
        .collect();
    assert_eq!(
        job_names,
        ["saiakera_job_status"],
        "only status listed: {names:?}"
    );
    assert_eq!(discovered_tools(&responses, 3), names);
    let jobs = &by_id(&responses, 3)["result"]["structuredContent"]["jobs"];
    assert_eq!(jobs["enabled"], true);
    assert_eq!(jobs["submit"], false);
    assert_eq!(jobs["status"], true);
    assert_eq!(jobs["cancel"], false);
    assert_eq!(jobs["callable_tools"], json!(["saiakera_job_status"]));
    assert_eq!(
        jobs["denied_tools"],
        json!(["saiakera_job_submit", "saiakera_job_cancel"])
    );
    assert_eq!(
        by_id(&responses, 4)["result"]["structuredContent"]["callable"],
        true
    );
    let cancelled = &by_id(&responses, 5)["result"]["structuredContent"];
    assert_eq!(cancelled["callable"], false);
    assert!(
        cancelled["unavailable_reason"]
            .as_str()
            .is_some_and(|r| r.contains("denies")),
        "denied action named: {cancelled}"
    );
    let topic = &by_id(&responses, 6)["result"]["structuredContent"];
    let cancel_entry = topic["results"]
        .as_array()
        .expect("topic results")
        .iter()
        .find(|entry| entry["name"] == "job-cancel")
        .expect("job-cancel shortlisted");
    assert_eq!(
        cancel_entry["available"], false,
        "topic agrees: {cancel_entry}"
    );
    assert_eq!(
        by_id(&responses, 7)["result"]["structuredContent"]["state"],
        "complete"
    );
    for id in [8, 9] {
        assert_eq!(
            by_id(&responses, id)["error"]["data"]["code"],
            "permiso_denegado",
            "denied actions stay refused at dispatch"
        );
    }
    let _ = std::fs::remove_dir_all(&jobs_dir);
}
