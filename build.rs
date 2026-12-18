//! Build-time revision for `version`/`doctor` (SAI-052).
//!
//! The revision is the git HEAD commit at build time when git and a
//! checkout are available; otherwise it is honestly `unknown`. The
//! build never fails because git is absent (a packaged source tarball
//! has no repository): the fallback is declared, never fabricated.

use std::process::Command;

fn git_revision() -> Option<String> {
    let output = Command::new("git")
        .args(["rev-parse", "HEAD"])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8(output.stdout).ok()?;
    let revision = text.trim();
    if revision.is_empty() || !revision.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    Some(revision.to_string())
}

fn main() {
    let revision = git_revision().unwrap_or_else(|| "unknown".to_string());
    println!("cargo:rustc-env=SAIAKERA_BUILD_REVISION={revision}");
}
