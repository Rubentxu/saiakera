//! SAI-227: bounded Comfy catalog discovery against a pinned
//! fake server snapshot (deterministic loopback HTTP).
//!
//! The fixture is a hand-derived `/object_info` document: the
//! approved built-in workflow nodes, one custom node carrying
//! unknown custom types, and two loaders cataloging three
//! models. Negative legs pin the exact bounded refusals for a
//! stale revision, an absent endpoint, a missing catalog route,
//! an oversized catalog document and an unavailable node.
//! CLI parity drives the real binary against the same server
//! instance the SDK calls use. The real ComfyUI leg is reported
//! separately (NOT_RUN here) and never simulated as real.

use saiakera::media_comfy::{
    COMFY_BACKEND_UNAVAILABLE, COMFY_CATALOG_ENDPOINT_ABSENT, COMFY_CATALOG_OVERSIZED,
    COMFY_CATALOG_STALE, COMFY_DIAGNOSTIC_MODEL_MISSING, COMFY_DIAGNOSTIC_NODE_PACKAGE_MISSING,
    COMFY_DIAGNOSTIC_NODE_UNAVAILABLE, COMFY_NODE_UNAVAILABLE, ComfyCatalogOptions,
    ComfyCatalogSearchRequest, ComfyConfig, describe_catalog, search_catalog,
};
use serde_json::{Value, json};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::process::Command;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const MODE_NORMAL: u8 = 0;
const MODE_NO_CATALOG_ROUTE: u8 = 1;
const MODE_OVERSIZED: u8 = 2;

/// The pinned server snapshot every leg shares. Hand-derived:
/// 8 nodes (6 built-in workflow + AcmeCustomWidget + AcmeLoader)
/// and 3 models (two checkpoints, one gguf via the custom loader).
fn pinned_catalog() -> Value {
    json!({
        "CheckpointLoaderSimple": {
            "input": {"required": {"ckpt_name": [["pinned.safetensors", "other.safetensors"], {"tooltip": "m"}]}},
            "output": ["MODEL", "CLIP", "VAE"],
            "output_name": ["model", "clip", "vae"],
            "python_module": "comfy.sd",
            "category": "model/loaders",
            "display_name": "Load Checkpoint"
        },
        "KSampler": {
            "input": {"required": {"seed": ["INT", {"default": 0}], "model": ["MODEL", {}]}},
            "output": ["LATENT"],
            "python_module": "comfy.samplers",
            "category": "sampling"
        },
        "EmptyLatentImage": {
            "input": {"required": {"width": ["INT", {}], "height": ["INT", {}]}},
            "output": ["LATENT"],
            "python_module": "comfy.latent_formats",
            "category": "latent"
        },
        "CLIPTextEncode": {
            "input": {"required": {"text": ["STRING", {}], "clip": ["CLIP", {}]}},
            "output": ["CONDITIONING"],
            "python_module": "comfy.sd",
            "category": "conditioning"
        },
        "VAEDecode": {
            "input": {"required": {"samples": ["LATENT", {}], "vae": ["VAE", {}]}},
            "output": ["IMAGE"],
            "python_module": "comfy.sd",
            "category": "latent"
        },
        "SaveImage": {
            "input": {"required": {"images": ["IMAGE", {}]}},
            "output": ["IMAGE"],
            "output_node": true,
            "python_module": "comfy.nodes",
            "category": "image"
        },
        "AcmeCustomWidget": {
            "input": {
                "required": {"widget": ["ACME_WIDGET", {"default": "x"}], "count": ["INT", {"default": 1}]},
                "optional": {"gadget": ["ACME_GADGET_TYPE", {}]}
            },
            "output": ["ACME_OUTPUT"],
            "output_name": ["result"],
            "python_module": "custom_nodes.acme.widgets",
            "category": "acme",
            "description": "acme fixture node"
        },
        "AcmeLoader": {
            "input": {"required": {"unet_name": [["acme-unet.gguf"], {}]}},
            "output": ["MODEL"],
            "python_module": "custom_nodes.acme.loaders",
            "category": "acme"
        }
    })
}

struct CatalogServer {
    endpoint: String,
    payload: Arc<Mutex<Value>>,
    mode: Arc<AtomicU8>,
}

fn respond(stream: &mut TcpStream, status: u16, body: &[u8]) {
    let reason = if status == 200 { "OK" } else { "Error" };
    let head = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(head.as_bytes());
    let _ = stream.write_all(body);
    let _ = stream.flush();
}

fn respond_json(stream: &mut TcpStream, status: u16, value: &Value) {
    respond(stream, status, &serde_json::to_vec(value).expect("json"));
}

/// Oversized leg: the head alone announces a body far over
/// the catalog bound; the client must refuse from the head.
fn respond_oversized(stream: &mut TcpStream) {
    let head = "HTTP/1.1 200 OK\r\nContent-Length: 20000000\r\nConnection: close\r\n\r\n";
    let _ = stream.write_all(head.as_bytes());
    let _ = stream.write_all(b"{}");
    let _ = stream.flush();
}

fn handle(stream: &mut TcpStream, payload: &Mutex<Value>, mode: &AtomicU8) {
    // Read the request head (GETs carry no body here).
    let mut buffer: Vec<u8> = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        if buffer.windows(4).position(|w| w == b"\r\n\r\n").is_some() {
            break;
        }
        match stream.read(&mut chunk) {
            Ok(0) | Err(_) => return,
            Ok(n) => buffer.extend_from_slice(&chunk[..n]),
        }
    }
    let head = String::from_utf8_lossy(&buffer).to_string();
    let path = head
        .lines()
        .next()
        .unwrap_or_default()
        .split_whitespace()
        .nth(1)
        .unwrap_or_default()
        .to_string();
    match path.as_str() {
        "/system_stats" => respond_json(
            stream,
            200,
            &json!({
                "system": {"os": "Linux", "comfyui_version": "0.49.3-pinned-fixture"},
                "devices": [{"name": "mock gpu"}],
            }),
        ),
        "/object_info" => match mode.load(Ordering::SeqCst) {
            MODE_OVERSIZED => respond_oversized(stream),
            MODE_NO_CATALOG_ROUTE => respond_json(stream, 404, &json!({"error": "no route"})),
            _ => {
                let document = payload.lock().expect("payload lock").clone();
                respond_json(stream, 200, &document);
            }
        },
        _ => respond_json(stream, 404, &json!({"error": "mock has no such route"})),
    }
}

fn start_server() -> CatalogServer {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind fake ComfyUI");
    let port = listener.local_addr().expect("addr").port();
    let payload = Arc::new(Mutex::new(pinned_catalog()));
    let mode = Arc::new(AtomicU8::new(MODE_NORMAL));
    let server_payload = payload.clone();
    let server_mode = mode.clone();
    std::thread::spawn(move || {
        for conn in listener.incoming() {
            let Ok(mut stream) = conn else { continue };
            let conn_payload = server_payload.clone();
            let conn_mode = server_mode.clone();
            std::thread::spawn(move || handle(&mut stream, &conn_payload, &conn_mode));
        }
    });
    CatalogServer {
        endpoint: format!("http://127.0.0.1:{port}"),
        payload,
        mode,
    }
}

fn config(endpoint: &str) -> ComfyConfig {
    ComfyConfig::with_timeouts(
        endpoint,
        Duration::from_secs(2),
        Duration::from_millis(5),
        Duration::from_secs(10),
    )
    .expect("loopback endpoint")
}

fn options() -> ComfyCatalogOptions {
    ComfyCatalogOptions {
        expected_revision: None,
        required_models: vec![
            "pinned.safetensors".to_string(),
            "absent-model.gguf".to_string(),
        ],
        required_nodes: vec!["GhostNode".to_string()],
        required_node_packages: vec!["custom_nodes.acme".to_string(), "ghost.pkg".to_string()],
        authorized: vec!["AcmeCustomWidget".to_string()],
    }
}

#[test]
fn search_paginates_with_revision_and_separated_axes() {
    let server = start_server();
    let cfg = config(&server.endpoint);
    let opts = options();
    let first = search_catalog(
        &cfg,
        &ComfyCatalogSearchRequest {
            query: String::new(),
            kind: None,
            limit: 2,
            offset: 0,
        },
        &opts,
    )
    .expect("first page");
    assert_eq!(first.schema, "saiakera.comfy-catalog-search.v1");
    assert_eq!(first.endpoint.as_deref(), Some(server.endpoint.as_str()));
    assert_eq!(first.catalog_revision.len(), 64);
    assert_eq!(first.node_count, 8);
    assert_eq!(first.model_count, 3);
    // 8 observed nodes + 3 observed models + GhostNode +
    // absent-model.gguf declared-but-missing entries.
    assert_eq!(first.total_matches, 13, "{}", first.total_matches);
    assert_eq!(first.limit, 2);
    assert_eq!(first.next_offset, Some(2));
    // Walk every page: no entry repeats, pages tile the total.
    let mut seen: Vec<String> = Vec::new();
    let mut offset = 0usize;
    loop {
        let page = search_catalog(
            &cfg,
            &ComfyCatalogSearchRequest {
                query: String::new(),
                kind: None,
                limit: 2,
                offset,
            },
            &opts,
        )
        .expect("page walk");
        assert_eq!(
            page.catalog_revision, first.catalog_revision,
            "revision is stable"
        );
        for entry in &page.entries {
            assert!(!entry.flags.verified, "presence is never verification");
            seen.push(format!("{}:{}", entry.kind, entry.id));
        }
        match page.next_offset {
            Some(next) => offset = next,
            None => break,
        }
    }
    assert_eq!(seen.len(), 13);
    let mut deduped = seen.clone();
    deduped.sort();
    deduped.dedup();
    assert_eq!(deduped.len(), 13, "pages must not repeat entries");
    // Diagnostics: exactly the three missing requirements.
    let codes: Vec<&str> = first
        .diagnostics
        .iter()
        .map(|diagnostic| diagnostic.code.as_str())
        .collect();
    assert_eq!(
        codes,
        vec![
            COMFY_DIAGNOSTIC_MODEL_MISSING,
            COMFY_DIAGNOSTIC_NODE_UNAVAILABLE,
            COMFY_DIAGNOSTIC_NODE_PACKAGE_MISSING
        ]
    );
    // Declared-but-missing axes stay separate from observed.
    let ghost = search_catalog(
        &cfg,
        &ComfyCatalogSearchRequest {
            query: "GhostNode".to_string(),
            kind: Some("node".to_string()),
            limit: 0,
            offset: 0,
        },
        &opts,
    )
    .expect("ghost search");
    assert_eq!(ghost.total_matches, 1);
    let entry = &ghost.entries[0];
    assert!(entry.flags.declared && entry.flags.custom);
    assert!(!entry.flags.observed && !entry.flags.installed && !entry.flags.obtainable);
    assert!(!entry.flags.compatible && !entry.flags.authorized);
    let absent_model = search_catalog(
        &cfg,
        &ComfyCatalogSearchRequest {
            query: "absent-model".to_string(),
            kind: Some("model".to_string()),
            limit: 0,
            offset: 0,
        },
        &opts,
    )
    .expect("absent model search");
    assert_eq!(absent_model.total_matches, 1);
    assert!(absent_model.entries[0].flags.declared);
    assert!(!absent_model.entries[0].flags.observed);
    // Authorized is caller-granted only: the custom node is
    // authorized because the options name it, its loader is not.
    let acme = search_catalog(
        &cfg,
        &ComfyCatalogSearchRequest {
            query: "acme".to_string(),
            kind: Some("node".to_string()),
            limit: 50,
            offset: 0,
        },
        &opts,
    )
    .expect("acme search");
    let widget = acme
        .entries
        .iter()
        .find(|entry| entry.id == "AcmeCustomWidget")
        .expect("widget entry");
    assert!(widget.flags.observed && widget.flags.compatible && widget.flags.authorized);
    assert!(widget.flags.custom && !widget.flags.known);
    assert_eq!(widget.output_types, vec!["ACME_OUTPUT".to_string()]);
    let loader = acme
        .entries
        .iter()
        .find(|entry| entry.id == "AcmeLoader")
        .expect("loader entry");
    assert!(loader.flags.observed && !loader.flags.authorized);
    // Oversized page requests clamp to the bound and echo it.
    let clamped = search_catalog(
        &cfg,
        &ComfyCatalogSearchRequest {
            query: String::new(),
            kind: None,
            limit: 500,
            offset: 0,
        },
        &opts,
    )
    .expect("clamped search");
    assert_eq!(clamped.limit, 50);
    assert_eq!(clamped.entries.len(), 13);
    assert_eq!(clamped.next_offset, None);
}

#[test]
fn describe_preserves_custom_types_and_model_loaders() {
    let server = start_server();
    let cfg = config(&server.endpoint);
    let opts = options();
    let card = describe_catalog(&cfg, "AcmeCustomWidget", &opts).expect("describe widget");
    assert_eq!(card.schema, "saiakera.comfy-catalog-describe.v1");
    assert_eq!(card.kind, "node");
    assert!(card.flags.custom && card.flags.observed && card.flags.authorized);
    let widget = card
        .inputs
        .iter()
        .find(|input| input.name == "widget")
        .expect("widget input");
    assert_eq!(widget.input_type, "ACME_WIDGET");
    assert_eq!(widget.section, "required");
    let gadget = card
        .inputs
        .iter()
        .find(|input| input.name == "gadget")
        .expect("gadget input");
    assert_eq!(gadget.input_type, "ACME_GADGET_TYPE");
    assert_eq!(gadget.section, "optional");
    assert_eq!(card.outputs[0].output_type, "ACME_OUTPUT");
    assert_eq!(card.outputs[0].name.as_deref(), Some("result"));
    // Diagnostics travel with the card (bounded, same set).
    assert_eq!(card.diagnostics.len(), 3);
    let model = describe_catalog(&cfg, "acme-unet.gguf", &opts).expect("describe gguf");
    assert_eq!(model.kind, "model");
    assert_eq!(model.loader_nodes, vec!["AcmeLoader".to_string()]);
    assert!(model.flags.observed && model.flags.installed && model.flags.compatible);
    assert!(!model.flags.verified && !model.flags.authorized && !model.flags.declared);
    let checkpoint = describe_catalog(&cfg, "pinned.safetensors", &opts).expect("describe ckpt");
    assert_eq!(
        checkpoint.loader_nodes,
        vec!["CheckpointLoaderSimple".to_string()]
    );
    assert!(checkpoint.flags.declared, "required_models names it");
    let loader = describe_catalog(&cfg, "CheckpointLoaderSimple", &opts).expect("describe loader");
    let ckpt = loader
        .inputs
        .iter()
        .find(|input| input.name == "ckpt_name")
        .expect("ckpt_name input");
    assert_eq!(ckpt.input_type, "list");
    assert_eq!(ckpt.values_total, 2);
    assert_eq!(ckpt.values[0], "pinned.safetensors");
    assert!(loader.flags.known && loader.flags.declared && !loader.flags.custom);
}

#[test]
fn stale_snapshot_is_refused_after_the_server_changes() {
    let server = start_server();
    let cfg = config(&server.endpoint);
    let before = search_catalog(
        &cfg,
        &ComfyCatalogSearchRequest::default(),
        &ComfyCatalogOptions::default(),
    )
    .expect("search before");
    // The server catalog changes under the caller.
    let mut changed = pinned_catalog();
    changed["BrandNewNode"] = json!({
        "input": {"required": {"x": ["INT", {}]}},
        "output": ["INT"],
        "python_module": "custom_nodes.new",
        "category": "new"
    });
    *server.payload.lock().expect("payload lock") = changed;
    let stale_options = ComfyCatalogOptions {
        expected_revision: Some(before.catalog_revision.clone()),
        ..Default::default()
    };
    let err = search_catalog(&cfg, &ComfyCatalogSearchRequest::default(), &stale_options)
        .expect_err("stale search refuses");
    assert_eq!(err.code, COMFY_CATALOG_STALE, "{err:?}");
    let err =
        describe_catalog(&cfg, "KSampler", &stale_options).expect_err("stale describe refuses");
    assert_eq!(err.code, COMFY_CATALOG_STALE, "{err:?}");
    let after = search_catalog(
        &cfg,
        &ComfyCatalogSearchRequest::default(),
        &ComfyCatalogOptions::default(),
    )
    .expect("fresh search");
    assert_ne!(after.catalog_revision, before.catalog_revision);
    assert_eq!(after.node_count, 9);
}

#[test]
fn absent_endpoint_and_missing_catalog_route_are_bounded() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("reserve a port");
    let port = listener.local_addr().expect("addr").port();
    drop(listener);
    let dead = format!("http://127.0.0.1:{port}");
    let err = search_catalog(
        &config(&dead),
        &ComfyCatalogSearchRequest::default(),
        &ComfyCatalogOptions::default(),
    )
    .expect_err("dead endpoint refuses");
    assert_eq!(err.code, COMFY_BACKEND_UNAVAILABLE, "{err:?}");
    let err = describe_catalog(&config(&dead), "KSampler", &ComfyCatalogOptions::default())
        .expect_err("dead endpoint describe refuses");
    assert_eq!(err.code, COMFY_BACKEND_UNAVAILABLE, "{err:?}");

    let server = start_server();
    server.mode.store(MODE_NO_CATALOG_ROUTE, Ordering::SeqCst);
    let err = search_catalog(
        &config(&server.endpoint),
        &ComfyCatalogSearchRequest::default(),
        &ComfyCatalogOptions::default(),
    )
    .expect_err("404 catalog refuses");
    assert_eq!(err.code, COMFY_CATALOG_ENDPOINT_ABSENT, "{err:?}");
}

#[test]
fn oversized_catalog_is_refused_whole() {
    let server = start_server();
    server.mode.store(MODE_OVERSIZED, Ordering::SeqCst);
    let err = search_catalog(
        &config(&server.endpoint),
        &ComfyCatalogSearchRequest::default(),
        &ComfyCatalogOptions::default(),
    )
    .expect_err("oversized catalog refuses");
    assert_eq!(err.code, COMFY_CATALOG_OVERSIZED, "{err:?}");
    let err = describe_catalog(
        &config(&server.endpoint),
        "KSampler",
        &ComfyCatalogOptions::default(),
    )
    .expect_err("oversized describe refuses");
    assert_eq!(err.code, COMFY_CATALOG_OVERSIZED, "{err:?}");
}

#[test]
fn unavailable_node_describe_is_a_bounded_refusal() {
    let server = start_server();
    let cfg = config(&server.endpoint);
    let err = describe_catalog(&cfg, "GhostNode", &options()).expect_err("declared ghost refuses");
    assert_eq!(err.code, COMFY_NODE_UNAVAILABLE, "{err:?}");
    assert!(
        err.message.contains("declared but not observed"),
        "{}",
        err.message
    );
    let err = describe_catalog(&cfg, "NeverHeardOfIt", &ComfyCatalogOptions::default())
        .expect_err("unknown node refuses");
    assert_eq!(err.code, COMFY_NODE_UNAVAILABLE, "{err:?}");
    assert!(err.message.contains("was not declared"), "{}", err.message);
    let err = describe_catalog(&cfg, "absent-model.gguf", &options())
        .expect_err("declared missing model refuses");
    assert_eq!(err.code, COMFY_NODE_UNAVAILABLE, "{err:?}");
    assert!(
        err.message.contains("declared but not observed"),
        "{}",
        err.message
    );
}

fn run_cli(args: &[String]) -> (bool, Value) {
    let output = Command::new(env!("CARGO_BIN_EXE_saiakera"))
        .args(args)
        .output()
        .expect("spawn saiakera");
    let text = if output.status.success() {
        String::from_utf8_lossy(&output.stdout).to_string()
    } else {
        String::from_utf8_lossy(&output.stderr).to_string()
    };
    let parsed: Value = serde_json::from_str(text.trim())
        .unwrap_or_else(|_| panic!("cli output is not JSON, status {}: {text}", output.status));
    (output.status.success(), parsed)
}

#[test]
fn cli_matches_sdk_against_the_same_pinned_snapshot() {
    let server = start_server();
    let cfg = config(&server.endpoint);
    let opts = options();
    let request = ComfyCatalogSearchRequest {
        query: "acme".to_string(),
        kind: Some("node".to_string()),
        limit: 2,
        offset: 0,
    };
    let sdk_search = search_catalog(&cfg, &request, &opts).expect("sdk search");
    let endpoint_flag = format!("--endpoint={}", server.endpoint);
    let (ok, cli_search) = run_cli(&[
        "media".to_string(),
        "catalog".to_string(),
        "search".to_string(),
        "--query=acme".to_string(),
        "--kind=node".to_string(),
        "--limit=2".to_string(),
        "--required-models=pinned.safetensors,absent-model.gguf".to_string(),
        "--required-nodes=GhostNode".to_string(),
        "--required-node-packages=custom_nodes.acme,ghost.pkg".to_string(),
        "--authorized=AcmeCustomWidget".to_string(),
        endpoint_flag.clone(),
    ]);
    assert!(ok, "cli search succeeds: {cli_search}");
    assert_eq!(
        cli_search,
        serde_json::to_value(&sdk_search).expect("sdk search value"),
        "CLI and SDK publish the identical search report"
    );
    let sdk_card = describe_catalog(&cfg, "AcmeCustomWidget", &opts).expect("sdk describe");
    let (ok, cli_card) = run_cli(&[
        "media".to_string(),
        "catalog".to_string(),
        "describe".to_string(),
        "AcmeCustomWidget".to_string(),
        "--required-models=pinned.safetensors,absent-model.gguf".to_string(),
        "--required-nodes=GhostNode".to_string(),
        "--required-node-packages=custom_nodes.acme,ghost.pkg".to_string(),
        "--authorized=AcmeCustomWidget".to_string(),
        endpoint_flag.clone(),
    ]);
    assert!(ok, "cli describe succeeds: {cli_card}");
    assert_eq!(
        cli_card,
        serde_json::to_value(&sdk_card).expect("sdk card value"),
        "CLI and SDK publish the identical describe card"
    );
    assert_eq!(cli_card["catalog_revision"], cli_search["catalog_revision"]);
    // Negative parity: the CLI surfaces the same stable codes.
    let (ok, stale) = run_cli(&[
        "media".to_string(),
        "catalog".to_string(),
        "search".to_string(),
        "--expected-revision=0000000000000000000000000000000000000000000000000000000000000000"
            .to_string(),
        endpoint_flag.clone(),
    ]);
    assert!(!ok);
    assert_eq!(stale["error"]["code"], COMFY_CATALOG_STALE, "{stale}");
    let (ok, ghost) = run_cli(&[
        "media".to_string(),
        "catalog".to_string(),
        "describe".to_string(),
        "GhostNode".to_string(),
        "--required-nodes=GhostNode".to_string(),
        endpoint_flag,
    ]);
    assert!(!ok);
    assert_eq!(ghost["error"]["code"], COMFY_NODE_UNAVAILABLE, "{ghost}");
}
