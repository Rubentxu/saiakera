//! SAI-053 `init`/`demo` exercised through the real binary copied
//! alone into a clean directory: no source checkout, PATH emptied
//! where determinism matters (demo's ffmpeg probe then honestly
//! declares `not_run`).

use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn scratch_dir(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("target")
        .join(format!("saiakera-sai053-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create scratch dir");
    dir
}

/// Copy the built binary alone into `dest/bin/saiakera` and return
/// its path: the artifact under test travels without the checkout.
fn copied_binary(scratch: &Path) -> PathBuf {
    let bin_dir = scratch.join("bin");
    std::fs::create_dir_all(&bin_dir).expect("create bin dir");
    let copied = bin_dir.join("saiakera");
    std::fs::copy(env!("CARGO_BIN_EXE_saiakera"), &copied).expect("copy binary alone");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut mode = std::fs::metadata(&copied).unwrap().permissions();
        mode.set_mode(0o755);
        std::fs::set_permissions(&copied, mode).expect("chmod copied binary");
    }
    copied
}

fn run(binary: &Path, args: &[&str], cwd: &Path, path: Option<&Path>) -> Output {
    // Executing a binary right after `fs::copy` can intermittently
    // fail with ETXTBSY when the four tests copy and run in parallel
    // threads (reproduced at b0e5400, ~1 in 5 full-file runs on
    // btrfs). Retrying only that spawn error keeps every assertion
    // below intact: a binary that stays busy still panics.
    for attempt in 0..20 {
        let mut command = Command::new(binary);
        command.args(args).current_dir(cwd);
        if let Some(path) = path {
            command.env("PATH", path);
        }
        match command.output() {
            Ok(output) => return output,
            Err(error)
                if error.kind() == std::io::ErrorKind::ExecutableFileBusy && attempt < 19 =>
            {
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            Err(error) => panic!("run copied saiakera: {error}"),
        }
    }
    unreachable!("the retry loop always returns or panics")
}

fn stdout_json(output: &Output) -> Value {
    let text = String::from_utf8(output.stdout.clone()).expect("stdout is utf8");
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("stdout is not JSON ({e}): {text}"))
}

fn stderr_error(output: &Output) -> Value {
    let text = String::from_utf8_lossy(&output.stderr);
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("stderr is not JSON ({e}): {text}"))
}

fn snapshot(dir: &Path) -> BTreeMap<String, Vec<u8>> {
    let mut out = BTreeMap::new();
    for entry in std::fs::read_dir(dir).unwrap().flatten() {
        let path = entry.path();
        if path.is_file() {
            out.insert(
                entry.file_name().to_string_lossy().into_owned(),
                std::fs::read(&path).unwrap(),
            );
        }
    }
    out
}

fn entry_names(dir: &Path) -> BTreeSet<String> {
    std::fs::read_dir(dir)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect()
}

fn step<'a>(report: &'a Value, name: &str) -> &'a Value {
    report["steps"]
        .as_array()
        .unwrap_or_else(|| panic!("demo report has no steps: {report}"))
        .iter()
        .find(|s| s["name"] == name)
        .unwrap_or_else(|| panic!("no {name} step in {report}"))
}

#[test]
fn init_from_copied_binary_creates_a_usable_project() {
    let scratch = scratch_dir("init");
    let binary = copied_binary(&scratch);
    let empty_path = scratch.join("empty-path");
    std::fs::create_dir_all(&empty_path).unwrap();
    let work = scratch.join("work");
    std::fs::create_dir_all(&work).unwrap();

    let created = run(
        &binary,
        &["init", "--template", "puerto", "proj"],
        &work,
        Some(&empty_path),
    );
    assert_eq!(
        created.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&created.stderr)
    );
    let report = stdout_json(&created);
    assert_eq!(report["schema"], "saiakera.init.v1");
    assert_eq!(report["template"], "puerto");
    let proj = work.join("proj");
    for name in [
        "puerto.json",
        "near.json",
        "README.md",
        ".saiakera-complete",
    ] {
        assert!(proj.join(name).is_file(), "{name} written by init");
    }

    // The created project works as-is with the documented commands.
    let inspect = run(
        &binary,
        &["inspect", "puerto.json"],
        &proj,
        Some(&empty_path),
    );
    assert_eq!(inspect.status.code(), Some(2), "base shot fails by design");
    let plan = run(&binary, &["plan", "puerto.json"], &proj, Some(&empty_path));
    assert_eq!(plan.status.code(), Some(0), "a passing candidate exists");
    let check = run(
        &binary,
        &["check", "puerto.json", "near.json"],
        &proj,
        Some(&empty_path),
    );
    assert_eq!(check.status.code(), Some(2), "500 cm still fails F72");
    let diagnose = run(
        &binary,
        &["diagnose", "puerto.json", "near.json"],
        &proj,
        Some(&empty_path),
    );
    assert_eq!(diagnose.status.code(), Some(2));

    // A second init to the same directory is rejected and the
    // first project stays byte-intact.
    let before = snapshot(&proj);
    let again = run(
        &binary,
        &["init", "--template", "puerto", "proj"],
        &work,
        Some(&empty_path),
    );
    assert_eq!(again.status.code(), Some(1));
    let error = stderr_error(&again);
    assert_eq!(error["error"]["code"], "destination_exists");
    assert_eq!(snapshot(&proj), before, "first project untouched");

    let _ = std::fs::remove_dir_all(&scratch);
}

#[test]
fn init_into_a_nested_new_path_and_default_directory() {
    let scratch = scratch_dir("init-nested");
    let binary = copied_binary(&scratch);
    let empty_path = scratch.join("empty-path");
    std::fs::create_dir_all(&empty_path).unwrap();
    let work = scratch.join("work");
    std::fs::create_dir_all(&work).unwrap();

    let nested = run(
        &binary,
        &["init", "--template=puerto", "a/b/c/proj"],
        &work,
        Some(&empty_path),
    );
    assert_eq!(
        nested.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&nested.stderr)
    );
    assert!(work.join("a/b/c/proj/puerto.json").is_file());
    assert!(work.join("a/b/c/proj/.saiakera-complete").is_file());

    // Without [DIR] the project lands in ./puerto.
    let defaulted = run(
        &binary,
        &["init", "--template", "puerto"],
        &work,
        Some(&empty_path),
    );
    assert_eq!(defaulted.status.code(), Some(0));
    assert!(work.join("puerto/puerto.json").is_file());

    let _ = std::fs::remove_dir_all(&scratch);
}

#[test]
fn demo_from_copied_binary_writes_only_the_declared_directory() {
    let scratch = scratch_dir("demo");
    let binary = copied_binary(&scratch);
    let empty_path = scratch.join("empty-path");
    std::fs::create_dir_all(&empty_path).unwrap();
    let parent = scratch.join("parent");
    std::fs::create_dir_all(&parent).unwrap();
    std::fs::write(parent.join("keep.txt"), b"sentinel\n").unwrap();
    let before_parent = entry_names(&parent);

    // Empty PATH: ffmpeg is deterministically absent, so the
    // video step must degrade to a declared not_run, not vanish.
    let demoed = run(&binary, &["demo", "out"], &parent, Some(&empty_path));
    assert_eq!(
        demoed.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&demoed.stderr)
    );
    let report = stdout_json(&demoed);
    assert_eq!(report["schema"], "saiakera.demo.v1");
    assert_eq!(report["output_dir"], "out");

    let out = parent.join("out");
    let expected: BTreeSet<String> = [
        "puerto.json",
        "near.json",
        "two-views.json",
        "puerto-inspect.json",
        "puerto-plan.json",
        "two-views-film.json",
        "demo-report.json",
        "README.md",
        ".saiakera-complete",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    assert_eq!(entry_names(&out), expected, "exactly the declared outputs");
    assert!(
        !out.join("guide.mp4").exists(),
        "no faked video without ffmpeg"
    );

    // Nothing outside the declared directory appeared or changed.
    let mut after_parent = before_parent.clone();
    after_parent.insert("out".to_string());
    assert_eq!(entry_names(&parent), after_parent);
    assert_eq!(
        std::fs::read(parent.join("keep.txt")).unwrap(),
        b"sentinel\n"
    );

    // Steps declare what was measured — and the not-run video.
    let inspect = step(&report, "puerto_inspect");
    assert_eq!(inspect["status"], "measured");
    assert_eq!(inspect["summary"]["passed"], false);
    assert_eq!(inspect["summary"]["first_failure_frame"], 72);
    let plan = step(&report, "puerto_plan");
    assert_eq!(plan["summary"]["plan_status"], "proposed");
    assert_eq!(plan["summary"]["selected_end_cm"], 550);
    let film = step(&report, "two_views_film");
    assert_eq!(film["summary"]["shots"], 2);
    assert_eq!(film["summary"]["frames"], 120);
    assert!(film["summary"]["verdict_passed"].is_null());
    let guide = step(&report, "guide_video");
    assert_eq!(guide["status"], "not_run");
    assert_eq!(guide["summary"]["reason"], "ffmpeg_not_found_on_path");
    assert!(guide["file"].is_null());
    assert!(report["operation"]["frames_charged"].as_u64().unwrap() > 0);
    let readme = std::fs::read_to_string(out.join("README.md")).unwrap();
    assert!(
        readme.contains("NOT_RUN"),
        "README declares the skipped video"
    );

    // The demo's own outputs verify under the documented commands.
    let checks: [(&[&str], i32); 5] = [
        (&["inspect", "puerto.json"], 2),
        (&["plan", "puerto.json"], 0),
        (&["diagnose", "puerto.json", "near.json"], 2),
        (&["film", "two-views.json"], 0),
        (&["check", "puerto.json", "near.json"], 2),
    ];
    for (args, expected_code) in checks {
        let output = run(&binary, args, &out, Some(&empty_path));
        assert_eq!(
            output.status.code(),
            Some(expected_code),
            "{args:?} -> {:?}, stderr: {}",
            output.status.code(),
            String::from_utf8_lossy(&output.stderr)
        );
    }

    // Re-running demo into the same directory is rejected whole.
    let again = run(&binary, &["demo", "out"], &parent, Some(&empty_path));
    assert_eq!(again.status.code(), Some(1));
    assert_eq!(stderr_error(&again)["error"]["code"], "destination_exists");

    let _ = std::fs::remove_dir_all(&scratch);
}

#[test]
fn init_and_demo_usage_errors_are_structured_and_write_nothing() {
    let scratch = scratch_dir("usage");
    let binary = copied_binary(&scratch);
    let work = scratch.join("work");
    std::fs::create_dir_all(&work).unwrap();

    for (args, code, path) in [
        (vec!["init"], "usage_error", "init"),
        (vec!["init", "--bogus"], "usage_error", "init"),
        (vec!["init", "--template"], "usage_error", "init"),
        (
            vec!["init", "--template", "nope", "proj"],
            "unknown_template",
            "proj",
        ),
        (vec!["demo", "--bogus"], "usage_error", "demo"),
        (vec!["demo", "a", "b"], "usage_error", "demo"),
    ] {
        let output = run(&binary, &args, &work, None);
        assert_eq!(output.status.code(), Some(1), "{args:?}");
        assert!(output.stdout.is_empty(), "no JSON on stdout for {args:?}");
        let error = stderr_error(&output);
        assert_eq!(error["error"]["code"], code, "{args:?}: {error}");
        assert_eq!(error["error"]["path"], path, "{args:?}: {error}");
    }
    assert!(
        entry_names(&work).is_empty(),
        "usage errors create nothing: {:?}",
        entry_names(&work)
    );

    // Capabilities lists the new commands (registry parity is
    // pinned exhaustively in tests/discovery.rs).
    let caps = run(&binary, &["capabilities", "--json"], &work, None);
    assert_eq!(caps.status.code(), Some(0));
    let report = stdout_json(&caps);
    let names: Vec<&str> = report["commands"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|c| c["name"].as_str())
        .collect();
    for name in ["init", "demo"] {
        assert!(
            names.contains(&name),
            "capabilities lists {name}: {names:?}"
        );
    }

    let _ = std::fs::remove_dir_all(&scratch);
}
