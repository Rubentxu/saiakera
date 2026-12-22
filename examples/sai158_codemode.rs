//! SAI-158 Code Mode driver: runs one model-style TypeScript
//! composition inside a real OpenSandbox guest against the host
//! broker (discover + one two-variant compare + submit), and
//! prints the host-owned outcome. The host never evaluates the
//! snippet; measured status comes from the broker snapshot.
//!
//! Requires `--features opensandbox` and a loopback OpenSandbox
//! endpoint:
//!
//! ```text
//! SAI157_OPENSANDBOX_ENDPOINT=http://127.0.0.1:18099 \
//!   cargo run --release --features opensandbox --example sai158_codemode
//! ```
//!
//! Without the feature it prints how to enable it; without the
//! endpoint it prints the adapter's precise `NOT_RUN` diagnosis.

#[cfg(feature = "opensandbox")]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    use saiakera::codemode::{run_code_mode, CodeModeGrant, CodeModeSpec};
    use saiakera::procedural::{OrreryParams, ParameterValues};
    use saiakera::sandbox::OpenSandboxConfig;

    let config = match OpenSandboxConfig::from_env() {
        Ok(c) => c,
        Err(e) => {
            println!("NOT_RUN {}: {}", e.code, e.message);
            return Ok(());
        }
    };
    let resolved = OrreryParams::resolve(&ParameterValues::new())?;
    let plan = resolved.expand(7)?;
    let grant = CodeModeGrant::new(plan.document, plan.subject, plan.seed);
    let snippet = r#"
import { sai } from "./sdk.ts";
await sai.discover();
const report = await sai.compare({
  candidates: [{ yaw_deg: 180, height_m: 1.6 }, { yaw_deg: -180, height_m: 1.6 }],
  goals: ["show-transit", "clear-subject"], limit: 2, images: 0,
});
const receipt = await sai.submit({
  summary: "example composition status=" + report.status,
  evidence_refs: report.attempts.flatMap((a) => a.candidates.map((c) => c.ref ?? "")),
});
console.log("SAI158_RESULT:" + JSON.stringify({ status: report.status, accepted: receipt.accepted }));
"#;
    let spec = CodeModeSpec::new(grant, snippet);
    let outcome = run_code_mode(&config, &spec)?;
    println!("session {}", outcome.record.session_id);
    println!("cleanup {:?}", outcome.record.cleanup);
    println!("parent {}", outcome.broker.parent_operation_id);
    println!(
        "variants {}/{} calls {:?}",
        outcome.broker.variants_used, outcome.broker.variants_limit, outcome.broker.calls_by_fn
    );
    println!("guest exit {:?}", outcome.guest_exit_code);
    println!("guest result {}", outcome.guest_result.unwrap_or_default());
    Ok(())
}

#[cfg(not(feature = "opensandbox"))]
fn main() {
    println!("SAI-158 Code Mode example needs --features opensandbox (see docs/sai158-codemode.md).");
}
