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
