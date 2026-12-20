//! SAI-139 CLI regression, driven through the built binary
//! only: `--move` on a rig-owned instance of the SAI-107
//! walker (bone host `i-pelvis`, attachment instance
//! `i-lantern`) is refused with the pinned `rig_owned_move`
//! code before success is claimed, writes no preview and
//! leaves the source byte-identical, while free instances
//! (the `ground` root, the non-host `i-head` descendant and
//! legacy `M1`) still move observably. No video is encoded:
//! every stage is a static `modules` report.

use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn bin() -> &'static str {
    env!("CARGO_BIN_EXE_saiakera")
}

fn run(args: &[&str]) -> Output {
    Command::new(bin())
        .args(args)
        .output()
        .expect("run saiakera")
}

fn stdout_json(output: &Output) -> Value {
    let text = String::from_utf8(output.stdout.clone()).expect("stdout is utf8");
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("stdout is not JSON ({e}): {text}"))
}

fn stderr_json(output: &Output) -> Value {
    let text = String::from_utf8_lossy(&output.stderr);
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("stderr is not JSON ({e}): {text}"))
}

fn world_of(report: &Value, id: &str) -> Value {
    report["instances"]
        .as_array()
        .unwrap_or_else(|| panic!("instances array in {report}"))
        .iter()
        .find(|inst| inst["id"] == id)
        .unwrap_or_else(|| panic!("{id} resolved in {report}"))["world"]
        .clone()
}

fn x_of(report: &Value, id: &str) -> f64 {
    world_of(report, id)[0]
        .as_f64()
        .unwrap_or_else(|| panic!("{id} world x is a number"))
}

/// Scratch inside the build target (never /tmp), removed at
/// the end.
fn scratch_dir(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("target")
        .join(format!("sai139-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create scratch dir");
    dir
}

fn fixture(rel: &str) -> String {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join(rel)
        .display()
        .to_string()
}

/// AC1/AC2/AC3: rig-owned moves are refused with the pinned
/// diagnostic and no side effects; free moves land in the
/// resolved pose read back from the public report.
#[test]
fn rig_owned_move_refused_and_free_move_lands() {
    let scene = fixture("tests/fixtures/sai107/walk-scene.json");
    let source_before = std::fs::read(&scene).expect("walker fixture reads");
    let dir = scratch_dir("rig-owned-move");

    // Baseline pose (static resolve, no edit).
    let base_out = run(&["modules", &scene]);
    assert_eq!(base_out.status.code(), Some(0));
    let base = stdout_json(&base_out);
    let pelvis_base = world_of(&base, "i-pelvis");
    let ground_x_base = x_of(&base, "ground");
    let head_x_base = x_of(&base, "i-head");

    // AC1 negative: bone host. Exit 1, pinned code, actionable
    // message naming instance and bone, no report on stdout,
    // no preview written, source untouched.
    let preview = dir.join("pelvis.jpg");
    let preview_arg = preview.to_str().expect("preview path is utf8");
    let out = run(&[
        "modules",
        &scene,
        "--move=i-pelvis=1,0,0",
        "--preview",
        preview_arg,
    ]);
    assert_eq!(
        out.status.code(),
        Some(1),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(out.stdout.is_empty(), "a refusal publishes no report");
    let err = stderr_json(&out);
    assert_eq!(err["error"]["code"], "rig_owned_move", "{err}");
    assert_eq!(err["error"]["path"], "instances[1].position", "{err}");
    let message = err["error"]["message"].as_str().expect("message string");
    assert!(
        message.contains("i-pelvis") && message.contains("pelvis"),
        "diagnostic names instance and bone: {message}"
    );
    assert!(
        message.contains("no effect"),
        "diagnostic states the move would not land: {message}"
    );
    assert!(!preview.exists(), "no preview written for a refused move");
    assert_eq!(
        std::fs::read(&scene).expect("walker fixture re-reads"),
        source_before,
        "refusal leaves the source intact"
    );

    // The refusal changed no pose: a fresh baseline resolves
    // to the same pelvis world as before the refused edit.
    let again_out = run(&["modules", &scene]);
    assert_eq!(again_out.status.code(), Some(0));
    assert_eq!(world_of(&stdout_json(&again_out), "i-pelvis"), pelvis_base);

    // AC1 negative, attachment instance: same ownership.
    let out = run(&["modules", &scene, "--move=i-lantern=1,0,0"]);
    assert_eq!(
        out.status.code(),
        Some(1),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let err = stderr_json(&out);
    assert_eq!(err["error"]["code"], "rig_owned_move", "{err}");
    let message = err["error"]["message"].as_str().expect("message string");
    assert!(
        message.contains("i-lantern") && message.contains("lantern"),
        "diagnostic names instance and attachment: {message}"
    );

    // AC2 positive control: free root moves by exactly the
    // declared delta and the rig-owned pelvis does not move.
    let out = run(&["modules", &scene, "--move=ground=1,0,0"]);
    assert_eq!(
        out.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let moved = stdout_json(&out);
    assert_eq!(moved["move_applied"]["id"], "ground");
    assert_eq!(
        moved["move_applied"]["delta"],
        serde_json::json!([1.0, 0.0, 0.0])
    );
    assert!(
        (x_of(&moved, "ground") - (ground_x_base + 1.0)).abs() < 1e-6,
        "free ground world x moved by the declared delta: {moved}"
    );
    assert_eq!(world_of(&moved, "i-pelvis"), pelvis_base);

    // AC2 boundary: a non-host descendant of a bone host owns
    // its local, so the same edit lands there too.
    let out = run(&["modules", &scene, "--move=i-head=1,0,0"]);
    assert_eq!(
        out.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let moved = stdout_json(&out);
    assert!(
        (x_of(&moved, "i-head") - (head_x_base + 1.0)).abs() < 1e-6,
        "free descendant head world x moved by the declared delta: {moved}"
    );

    // AC2 legacy control: without a rig every instance is free.
    let legacy = fixture("examples/modulos.json");
    let base_out = run(&["modules", &legacy]);
    assert_eq!(base_out.status.code(), Some(0));
    let m1_x_base = x_of(&stdout_json(&base_out), "M1");
    let out = run(&["modules", &legacy, "--move=M1=1,0,0"]);
    assert_eq!(
        out.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let moved = stdout_json(&out);
    assert!(
        (x_of(&moved, "M1") - (m1_x_base + 1.0)).abs() < 1e-6,
        "legacy M1 world x moved by the declared delta: {moved}"
    );

    let _ = std::fs::remove_dir_all(&dir);
}
