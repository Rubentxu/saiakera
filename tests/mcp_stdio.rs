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
