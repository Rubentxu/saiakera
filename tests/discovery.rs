//! SAI-052 discovery surfaces exercised through the real binary:
//! `version`/`--version`, `capabilities` (registry parity) and
//! `doctor` (read-only, PATH-manipulated ffmpeg presence/absence).

use serde_json::Value;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn run(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_saiakera"))
        .args(args)
        .output()
        .expect("run saiakera")
}

fn run_with_path(args: &[&str], path: &Path, cwd: &Path) -> Output {
    Command::new(env!("CARGO_BIN_EXE_saiakera"))
        .args(args)
        .env("PATH", path)
        .current_dir(cwd)
        .output()
        .expect("run saiakera with a controlled PATH")
}

fn stdout_json(output: &Output) -> Value {
    let text = String::from_utf8(output.stdout.clone()).expect("stdout is utf8");
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("stdout is not JSON ({e}): {text}"))
}

/// A scratch directory inside the build target (never `/tmp`, which
/// this environment keeps full), removed by the caller.
fn scratch_dir(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("target")
        .join(format!("saiakera-discovery-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create scratch dir");
    dir
}

fn doctor_check<'a>(report: &'a Value, code: &str) -> &'a Value {
    report["checks"]
        .as_array()
        .unwrap_or_else(|| panic!("doctor report has no checks array: {report}"))
        .iter()
        .find(|c| c["code"] == code)
        .unwrap_or_else(|| panic!("no {code} check in {report}"))
}

#[test]
fn version_flag_and_subcommand_agree() {
    let flag = run(&["--version"]);
    assert!(flag.status.success(), "exit {:?}", flag.status);
    assert!(
        flag.stderr.is_empty(),
        "stderr: {}",
        String::from_utf8_lossy(&flag.stderr)
    );
    let plain = String::from_utf8(flag.stdout).expect("stdout is utf8");
    let plain = plain.trim();
    assert!(
        plain.starts_with("saiakera 0.1.0"),
        "plain --version names the package and version: {plain}"
    );
    assert_eq!(plain.lines().count(), 1, "one plain line: {plain}");

    let subcommand = run(&["version"]);
    assert!(subcommand.status.success());
    assert_eq!(
        String::from_utf8(subcommand.stdout).unwrap().trim(),
        plain,
        "version without --json matches --version"
    );

    let json_out = run(&["version", "--json"]);
    assert!(json_out.status.success(), "exit {:?}", json_out.status);
    let report = stdout_json(&json_out);
    assert_eq!(report["schema"], "saiakera.version.v1");
    assert_eq!(report["name"], "saiakera");
    assert_eq!(report["version"], env!("CARGO_PKG_VERSION"));
    let revision = report["build_revision"]
        .as_str()
        .expect("build_revision is a string");
    assert!(
        revision == "unknown"
            || (revision.len() >= 7
                && revision.len() <= 40
                && revision.chars().all(|c| c.is_ascii_hexdigit())),
        "revision is a git hash or honestly unknown: {revision}"
    );
    if revision != "unknown" {
        assert!(
            plain.contains(revision),
            "plain form carries the revision: {plain}"
        );
    }
}

#[test]
fn version_rejects_unknown_options() {
    let output = run(&["version", "--bogus"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(
        output.stdout.is_empty(),
        "no JSON on stdout for a usage error"
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    let error: Value = serde_json::from_str(&stderr).expect("structured error on stderr");
    assert_eq!(error["error"]["code"], "usage_error");
    assert_eq!(error["error"]["path"], "version");
}

#[test]
fn capabilities_match_the_registry_exactly() {
    let output = run(&["capabilities", "--json"]);
    assert!(output.status.success(), "exit {:?}", output.status);
    let report = stdout_json(&output);
    assert_eq!(report["schema"], "saiakera.capabilities.v1");
    assert_eq!(report["version"], env!("CARGO_PKG_VERSION"));

    let commands = report["commands"].as_array().expect("commands array");
    let reported: Vec<&str> = commands.iter().filter_map(|c| c["name"].as_str()).collect();
    assert_eq!(
        reported,
        saiakera::discovery::command_names(),
        "every dispatchable command appears exactly once, in registry order"
    );
    let unique: HashSet<&str> = reported.iter().copied().collect();
    assert_eq!(unique.len(), reported.len(), "no command appears twice");
    for name in ["version", "capabilities", "doctor"] {
        assert!(unique.contains(name), "{name} is dispatchable and reported");
    }
    for (entry, spec) in commands.iter().zip(saiakera::discovery::COMMANDS.iter()) {
        assert_eq!(entry["name"], spec.name);
        assert_eq!(entry["summary"], spec.summary);
        let aliases: Vec<&str> = entry["aliases"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|a| a.as_str())
            .collect();
        assert_eq!(aliases, spec.aliases.to_vec(), "aliases of {}", spec.name);
        let subs: Vec<&str> = entry["subcommands"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|s| s["name"].as_str())
            .collect();
        let expected: Vec<&str> = spec.subcommands.iter().map(|s| s.name).collect();
        assert_eq!(subs, expected, "suboperations of {}", spec.name);
    }

    // MCP tools are listed iff the feature compiled this binary.
    let enabled = cfg!(feature = "mcp");
    assert_eq!(report["mcp"]["available"], enabled);
    let tools: Vec<&str> = report["mcp"]["tools"]
        .as_array()
        .expect("tools array")
        .iter()
        .filter_map(|t| t["name"].as_str())
        .collect();
    if enabled {
        assert_eq!(tools, saiakera::discovery::mcp_tool_names());
    } else {
        assert!(
            tools.is_empty(),
            "no MCP tools without the feature: {tools:?}"
        );
    }
}

#[test]
fn capabilities_plain_lists_the_same_surface() {
    let output = run(&["capabilities"]);
    assert!(output.status.success());
    let text = String::from_utf8(output.stdout).expect("stdout is utf8");
    for name in saiakera::discovery::command_names() {
        assert!(
            text.contains(name),
            "plain capabilities lists {name}:\n{text}"
        );
    }
    if cfg!(feature = "mcp") {
        for tool in saiakera::discovery::mcp_tool_names() {
            assert!(
                text.contains(tool),
                "plain capabilities lists MCP tool {tool}"
            );
        }
    }
}

#[test]
fn doctor_without_ffmpeg_on_path_warns_and_writes_nothing() {
    let empty_path = scratch_dir("empty-path");
    let work = scratch_dir("doctor-work");
    let output = run_with_path(&["doctor", "--json"], &empty_path, &work);
    // Findings are data: the report is emitted, so exit is 0 even
    // though the optional ffmpeg/ffprobe checks only WARN.
    assert_eq!(
        output.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report = stdout_json(&output);
    assert_eq!(report["schema"], "saiakera.doctor.v1");
    assert_eq!(report["version"], env!("CARGO_PKG_VERSION"));

    let binary = doctor_check(&report, "binary_version");
    assert_eq!(binary["status"], "pass");
    assert_eq!(binary["required"], true);

    for code in ["ffmpeg", "ffprobe"] {
        let check = doctor_check(&report, code);
        assert_eq!(
            check["status"], "warn",
            "{code} absent from an empty PATH warns: {check}"
        );
        assert_eq!(check["required"], false, "{code} is optional: {check}");
        assert!(
            check["version"].is_null(),
            "{code} carries no version: {check}"
        );
    }
    assert_ne!(
        report["overall"], "fail",
        "a missing optional dependency never fails the report: {report}"
    );

    let disk = doctor_check(&report, "disk_space");
    assert!(
        disk["status"].is_string(),
        "disk check reports a status: {disk}"
    );
    let mcp = doctor_check(&report, "mcp_configuration");
    assert_eq!(mcp["feature_enabled"], cfg!(feature = "mcp"));

    let created: Vec<_> = std::fs::read_dir(&work).expect("read work dir").collect();
    assert!(
        created.is_empty(),
        "doctor has no side effects, created: {created:?}"
    );
    let _ = std::fs::remove_dir_all(&empty_path);
    let _ = std::fs::remove_dir_all(&work);
}

#[cfg(unix)]
#[test]
fn doctor_with_ffmpeg_on_path_reports_their_versions() {
    use std::os::unix::fs::PermissionsExt;
    let stub_dir = scratch_dir("stub-bin");
    for (program, banner) in [
        ("ffmpeg", "ffmpeg version 9.9.9-stub Copyright (c) test"),
        ("ffprobe", "ffprobe version 9.9.9-stub Copyright (c) test"),
    ] {
        let script = stub_dir.join(program);
        std::fs::write(&script, format!("#!/bin/sh\necho '{banner}' >&2\n")).expect("write stub");
        let mut mode = std::fs::metadata(&script).unwrap().permissions();
        mode.set_mode(0o755);
        std::fs::set_permissions(&script, mode).expect("chmod stub");
    }
    let work = scratch_dir("doctor-stub-work");
    let output = run_with_path(&["doctor", "--json"], &stub_dir, &work);
    assert_eq!(
        output.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report = stdout_json(&output);
    for code in ["ffmpeg", "ffprobe"] {
        let check = doctor_check(&report, code);
        assert_eq!(
            check["status"], "pass",
            "{code} stub on PATH passes: {check}"
        );
        assert!(
            check["version"]
                .as_str()
                .unwrap_or("")
                .contains("9.9.9-stub"),
            "{code} reports the version line its -version printed: {check}"
        );
    }
    let created: Vec<_> = std::fs::read_dir(&work).expect("read work dir").collect();
    assert!(
        created.is_empty(),
        "doctor writes nothing even with stubs: {created:?}"
    );
    let _ = std::fs::remove_dir_all(&stub_dir);
    let _ = std::fs::remove_dir_all(&work);
}

#[test]
fn doctor_plain_and_usage_error() {
    let plain = run(&["doctor"]);
    assert_eq!(plain.status.code(), Some(0));
    let text = String::from_utf8(plain.stdout).expect("stdout is utf8");
    for code in [
        "binary_version",
        "ffmpeg",
        "ffprobe",
        "mcp_configuration",
        "disk_space",
    ] {
        assert!(text.contains(code), "plain doctor reports {code}:\n{text}");
    }
    assert!(
        text.contains("overall:"),
        "plain doctor closes with the overall verdict:\n{text}"
    );

    let bogus = run(&["doctor", "--bogus"]);
    assert_eq!(bogus.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&bogus.stderr);
    let error: Value = serde_json::from_str(&stderr).expect("structured error on stderr");
    assert_eq!(error["error"]["code"], "usage_error");
    assert_eq!(error["error"]["path"], "doctor");
}
