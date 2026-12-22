//! Runnable consumer for the SAI-157 OpenSandbox adapter.
//!
//! ```text
//! SAI157_OPENSANDBOX_ENDPOINT=http://127.0.0.1:18099 \
//!   cargo run --features opensandbox --example sai157_opensandbox
//! ```
//!
//! Without the endpoint it prints the `NOT_RUN` diagnosis and
//! exits 0 — offline native recipes are unaffected. With a live
//! disposable server it runs one pinned recipe as a non-root guest
//! under deny-all egress and prints the session record as JSON.

use saiakera::sandbox::{
    run_pinned_recipe, NetworkStance, OpenSandboxConfig, PinnedRecipe, DEFAULT_MAX_OUTPUT_BYTES,
};
use std::collections::BTreeMap;

fn main() {
    let config = match OpenSandboxConfig::from_env() {
        Ok(c) => c,
        Err(e) => {
            println!(
                "{{\"verdict\":\"NOT_RUN\",\"code\":\"{}\",\"message\":{}}}",
                e.code,
                serde_json::to_string(&e.message).unwrap()
            );
            return;
        }
    };
    let recipe = PinnedRecipe {
        image_by_digest: "docker.io/library/python@sha256:c0f2c86bffc717a7b42cb53ff6022ff5f51f25f355ef496fca4b06b316e78fcd".into(),
        argv: vec![
            "python3".into(),
            "-c".into(),
            "import os, socket; print(f\"uid={os.getuid()} host={socket.gethostname()}\")".into(),
        ],
        cpu: "500m".into(),
        memory: "512Mi".into(),
        storage: None,
        timeout_secs: 300,
        command_timeout_ms: 60_000,
        uid: 10001,
        gid: 10001,
        network: NetworkStance::DenyAll,
        env: BTreeMap::new(),
        max_output_bytes: DEFAULT_MAX_OUTPUT_BYTES,
    };
    let digest = recipe.selection_digest();
    match run_pinned_recipe(&config, &recipe, &digest) {
        Ok(outcome) => {
            println!(
                "{}",
                serde_json::json!({
                    "verdict": "RAN",
                    "session_id": outcome.record.session_id,
                    "recipe_digest": digest,
                    "server_version": outcome.record.server_version,
                    "backend": outcome.record.isolation.backend_type,
                    "policy_mode": outcome.record.isolation.policy_mode,
                    "enforcement_mode": outcome.record.isolation.enforcement_mode,
                    "transport": outcome.record.transport.name(),
                    "cold_start_ms": outcome.record.cold_start.as_millis(),
                    "run_duration_ms": outcome.record.run_duration.as_millis(),
                    "cleanup": outcome.record.cleanup.name(),
                    "exit_code": outcome.execution.exit_code,
                    "stdout": outcome.execution.stdout,
                    "stderr": outcome.execution.stderr,
                })
            );
        }
        Err(e) => {
            println!(
                "{{\"verdict\":\"ERROR\",\"code\":\"{}\",\"message\":{}}}",
                e.code,
                serde_json::to_string(&e.message).unwrap()
            );
            std::process::exit(1);
        }
    }
}
