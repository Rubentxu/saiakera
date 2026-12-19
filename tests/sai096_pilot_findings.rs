//! SAI-096: pilot SAI-067 findings P1 and P3 through the real CLI.
//!
//! P1: `repair` over the pilot ends selects 450 cm on
//! `examples/film-repara-libre.json`; the emitted patch, written to a
//! JSON file and handed to `check-film`, must reproduce its measures
//! (exit 0). Before the fix the serialized reveal
//! (96.68780061215567) parsed back 1 ULP high and check-film exited 2
//! with `measures_match:false`.
//!
//! P3: `cinematic --help` must exit 0 with useful help instead of the
//! exit-1 usage error.

use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn example(relative: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join(relative)
}

fn target_dir() -> PathBuf {
    std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| example("target"))
}

/// Worktree-local scratch (inside the target dir, never /tmp),
/// removed by the caller.
fn scratch_dir(name: &str) -> PathBuf {
    let dir = target_dir().join(format!("saiakera-sai096-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create scratch dir");
    dir
}

fn run_cli(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_saiakera"))
        .args(args)
        .output()
        .expect("run saiakera CLI")
}

fn stdout_json(output: &Output) -> Value {
    let text = String::from_utf8_lossy(&output.stdout);
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("stdout is not JSON ({e}): {text}"))
}

#[test]
fn sai096_cinematic_help_exits_zero_with_useful_content() {
    let output = run_cli(&["cinematic", "--help"]);
    assert_eq!(
        output.status.code(),
        Some(0),
        "cinematic --help must exit 0; stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let text = String::from_utf8_lossy(&output.stdout);
    for fragment in [
        "cinematic --context",
        "cinematic --impact",
        "cinematic --propose",
        "cinematic --preview-proposal",
        "cinematic --reverse-proposal",
        "cinematic --continuity",
        "cinematic --catalog-folder",
        "cinematic --academy",
        "OUTPUT.json",
    ] {
        assert!(
            text.contains(fragment),
            "help is missing {fragment}:\n{text}"
        );
    }
    assert!(
        output.stderr.is_empty(),
        "help writes nothing to stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn sai096_repair_patch_file_passes_check_film_at_450() {
    let dir = scratch_dir("repair450");
    let film = dir.join("film.json");
    fs::copy(example("examples/film-repara-libre.json"), &film).expect("copy film fixture");
    let ends = "250,300,350,400,450,500,550,600,650,700,800";
    let film_arg = film.to_str().expect("utf8 path");

    let repair = run_cli(&["repair", film_arg, "B", ends]);
    assert_eq!(
        repair.status.code(),
        Some(0),
        "repair stderr: {}",
        String::from_utf8_lossy(&repair.stderr)
    );
    let report = stdout_json(&repair);
    assert_eq!(report["status"], "proposed");
    let patch = &report["patch"];
    assert_eq!(patch["end_cm"], 450, "the pilot ends select 450 cm");
    assert_eq!(
        patch["expected"]["reveal_min_pct"],
        serde_json::json!(96.68780061215567_f64),
        "the pilot's deterministic reveal value"
    );

    // The prescribed next step: extract `.patch` verbatim to a new file
    // and check it against the untouched film.
    let patch_file = dir.join("patch.json");
    fs::write(
        &patch_file,
        serde_json::to_string_pretty(patch).expect("serialize patch"),
    )
    .expect("write patch file");
    let patch_arg = patch_file.to_str().expect("utf8 path");

    let check = run_cli(&["check-film", film_arg, patch_arg, "B", ends]);
    assert_eq!(
        check.status.code(),
        Some(0),
        "check-film stderr: {}",
        String::from_utf8_lossy(&check.stderr)
    );
    let verdict = stdout_json(&check);
    assert_eq!(verdict["measures_match"], true, "{verdict}");
    assert_eq!(verdict["passed"], true, "{verdict}");
    assert_eq!(
        verdict["expected"]["reveal_min_pct"], verdict["actual"]["reveal_min_pct"],
        "expected and recomputed reveal coincide: {verdict}"
    );
    let _ = fs::remove_dir_all(&dir);
}
