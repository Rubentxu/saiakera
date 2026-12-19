//! SAI-065 academy certification from outside the crate.
//!
//! Locks the certified state of the portable Film Academy:
//! the clean export contains every source input of the course
//! with all relative links resolving inside the export, the
//! eight compositions of lessons 02-05 compile to the same
//! typed rehearsals as the direct fixtures, the declared
//! continuity and reversible-proposal lessons produce their
//! documented verdicts, and lesson 01 keeps its F72 contract
//! through the CLI inside the exported workspace.
//!
//! Actual video renders are certified in
//! `production/certification-sai065.md` (ffprobe facts refuse
//! to be PASS without ffmpeg); this suite deliberately does
//! not render, so it stays green without ffmpeg/ffprobe.

use serde_json::Value;
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::process::Command;

const ACADEMY: &str = "docs/examples/action-cinema";
const LESSON_IDS: [&str; 9] = [
    "01-pillar-reveal",
    "02-time-study",
    "03-dojo-continuity",
    "04-station-duel",
    "05-road-chase",
    "06-narrative-continuity",
    "07-creative-proposals",
    "08-director-workflow",
    "09-final-production",
];
const COMPOSITION_LESSONS: [&str; 4] = [
    "02-time-study",
    "03-dojo-continuity",
    "04-station-duel",
    "05-road-chase",
];

fn example(relative: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join(relative)
}

fn target_dir() -> PathBuf {
    std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| example("target"))
}

/// Worktree-local scratch (inside the target dir, never /tmp).
fn scratch_dir(name: &str) -> PathBuf {
    let dir = target_dir().join(format!("saiakera-sai065-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create scratch dir");
    dir
}

fn collect_files(root: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in fs::read_dir(&dir).expect("read dir") {
            let path = entry.expect("dir entry").path();
            if path.is_dir() {
                stack.push(path);
            } else {
                out.push(path);
            }
        }
    }
    out.sort();
    out
}

/// Lexically normalized absolute-ish join (no symlink chasing):
/// `.`/`..` resolved against the accumulated components.
fn resolve_lexically(base: &Path, link: &str) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in base.components().chain(Path::new(link).components()) {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

fn markdown_links(text: &str) -> Vec<String> {
    let mut links = Vec::new();
    let mut rest = text;
    while let Some(start) = rest.find("](") {
        let after = &rest[start + 2..];
        match after.find(')') {
            Some(end) => {
                links.push(after[..end].trim().to_string());
                rest = &after[end + 1..];
            }
            None => break,
        }
    }
    links
}

#[test]
fn clean_export_contains_every_input_and_resolves_links() {
    let scratch = scratch_dir("export");
    let export = scratch.join("course");
    let count = saiakera::academy::export(&export).expect("academy exports");

    // Every course input on disk is exported byte-identical,
    // plus the manual and the completion marker.
    let source_root = example(ACADEMY);
    let source_files = collect_files(&source_root);
    assert_eq!(count, source_files.len() + 1);
    for source in &source_files {
        let relative = source.strip_prefix(example("")).expect("source-relative");
        let exported = export.join(relative);
        assert_eq!(
            fs::read(&exported).unwrap_or_else(|_| panic!("missing export {relative:?}")),
            fs::read(source).expect("read source"),
            "exported bytes differ for {relative:?}"
        );
    }
    assert_eq!(
        fs::read(export.join("docs/MANUAL.es.md")).expect("manual exports"),
        fs::read(example("docs/MANUAL.es.md")).expect("read manual")
    );
    assert!(export.join(".saiakera-complete").exists());

    // Course manifest: nine lessons, certified status, and the
    // certification/final-montage evidence present in the export.
    let course: Value =
        serde_json::from_slice(&fs::read(export.join(ACADEMY).join("course.json")).unwrap())
            .expect("course parses");
    let lessons = course["lessons"].as_array().expect("lessons array");
    assert_eq!(lessons.len(), 9);
    for (lesson, id) in lessons.iter().zip(LESSON_IDS) {
        assert_eq!(lesson["id"], id);
        let guide = lesson["guide"].as_str().expect("guide path");
        assert!(
            export.join(ACADEMY).join(guide).exists(),
            "guide {guide} missing from export"
        );
    }
    assert!(
        course["runtime_validation"]
            .as_str()
            .expect("runtime_validation")
            .starts_with("certified_sai_065"),
        "course must not claim not_run after certification"
    );
    for key in ["certification", "final_montage"] {
        let rel = course[key].as_str().expect("evidence path");
        assert!(
            export.join(ACADEMY).join(rel).exists(),
            "{key} {rel} missing from export"
        );
    }
    let montage = fs::read(export.join(ACADEMY).join("production/final-montage.mp4"))
        .expect("montage exports");
    assert_eq!(&montage[4..8], b"ftyp", "final montage is an MP4 container");

    // Every relative markdown link resolves inside the export.
    let export_root = fs::canonicalize(&export).expect("canonical export");
    for md in collect_files(&export.join(ACADEMY)) {
        if md.extension().map(|e| e != "md").unwrap_or(true) {
            continue;
        }
        let text = fs::read_to_string(&md).expect("read guide");
        for link in markdown_links(&text) {
            let target_link = link.split('#').next().unwrap_or("");
            if target_link.is_empty()
                || target_link.contains("://")
                || target_link.starts_with("mailto:")
            {
                continue;
            }
            let resolved = resolve_lexically(md.parent().expect("md parent"), target_link);
            assert!(
                resolved.exists(),
                "link {link} from {} does not resolve",
                md.display()
            );
            let canonical = fs::canonicalize(&resolved).expect("canonical link target");
            assert!(
                canonical.starts_with(&export_root),
                "link {link} from {} escapes the export",
                md.display()
            );
        }
    }

    let _ = fs::remove_dir_all(&scratch);
}

#[test]
fn eight_compositions_match_direct_fixtures() {
    use saiakera::cinematic_composition::{compose_with_context, load_catalog, load_composition};
    use saiakera::modules::rehearsal::Rehearsal;
    use saiakera::operation::OperationContext;

    let ctx = OperationContext::with_default_budget();
    let catalog =
        load_catalog(&example(&format!("{ACADEMY}/project.json")), &ctx).expect("catalog loads");
    for lesson in COMPOSITION_LESSONS {
        for variant in ["starter", "solution"] {
            let composition = load_composition(
                &example(&format!("{ACADEMY}/{lesson}/{variant}.composition.json")),
                &ctx,
            )
            .expect("composition loads");
            let compiled =
                compose_with_context(&catalog, &composition, &ctx).expect("composition compiles");
            let compiled_typed: Rehearsal =
                serde_json::from_value(compiled).expect("compiled rehearsal types");
            compiled_typed
                .validate()
                .expect("compiled rehearsal validates");

            let plain_bytes =
                fs::read(example(&format!("{ACADEMY}/{lesson}/{variant}.json"))).unwrap();
            let plain_typed: Rehearsal =
                serde_json::from_slice(&plain_bytes).expect("direct fixture types");
            assert_eq!(
                serde_json::to_value(&compiled_typed).expect("compiled value"),
                serde_json::to_value(&plain_typed).expect("plain value"),
                "{lesson}/{variant}: composition must reproduce the direct fixture"
            );
        }
    }
}

#[test]
fn continuity_and_proposals_match_lesson_expectations() {
    use saiakera::creative_proposal::{STALE_PROPOSAL, preview, propose, reverse};
    use saiakera::narrative_continuity::{Timeline, evaluate_with_context};
    use saiakera::operation::OperationContext;

    let ctx = OperationContext::with_default_budget();
    let load_timeline = |relative: &str| -> Timeline {
        let bytes = fs::read(example(relative)).expect("timeline fixture reads");
        serde_json::from_slice(&bytes).expect("timeline types")
    };

    // Lesson 06 starter: exactly the two documented conflicts.
    let starter = load_timeline(&format!("{ACADEMY}/06-narrative-continuity/starter.json"));
    let report = evaluate_with_context(&ctx, &starter, None).expect("starter continuity evaluates");
    assert!(report.has_conflict());
    let conflicts: Vec<&str> = report
        .diagnostics
        .iter()
        .filter(|d| d.status == "conflict")
        .map(|d| d.code)
        .collect();
    assert_eq!(conflicts, ["unexplained_change", "lost_object"]);

    // Solution and production timeline: declared transition, and
    // both documents are the same declared timeline.
    for relative in [
        format!("{ACADEMY}/06-narrative-continuity/solution.json"),
        format!("{ACADEMY}/production/timeline.json"),
    ] {
        let timeline = load_timeline(&relative);
        let report =
            evaluate_with_context(&ctx, &timeline, None).expect("solution continuity evaluates");
        assert!(!report.has_conflict(), "{relative} must not conflict");
        assert!(
            report
                .diagnostics
                .iter()
                .any(|d| d.field == "inventory" && d.status == "declared_transition"),
            "{relative} must declare the card transition"
        );
    }
    let solution_value: Value = serde_json::from_slice(
        &fs::read(example(&format!(
            "{ACADEMY}/06-narrative-continuity/solution.json"
        )))
        .unwrap(),
    )
    .unwrap();
    let production_value: Value = serde_json::from_slice(
        &fs::read(example(&format!("{ACADEMY}/production/timeline.json"))).unwrap(),
    )
    .unwrap();
    assert_eq!(solution_value, production_value);

    // Lesson 07: preview == solution, reverse restores starter,
    // and a stale base is refused with the documented code.
    let before: Value = serde_json::from_slice(
        &fs::read(example(&format!(
            "{ACADEMY}/03-dojo-continuity/starter.json"
        )))
        .unwrap(),
    )
    .unwrap();
    let after: Value = serde_json::from_slice(
        &fs::read(example(&format!(
            "{ACADEMY}/03-dojo-continuity/solution.json"
        )))
        .unwrap(),
    )
    .unwrap();
    let proposal = propose(
        before.clone(),
        after.clone(),
        "Preserve screen direction".into(),
    )
    .expect("proposal builds");
    let candidate = preview(&before, &proposal, None, &ctx).expect("preview runs");
    assert_eq!(candidate.candidate, after);
    let reversed = reverse(&proposal).expect("proposal reverses");
    let restored = preview(&candidate.candidate, &reversed, None, &ctx).expect("restore runs");
    assert_eq!(restored.candidate, before);
    let stale = preview(&after, &proposal, None, &ctx).expect_err("moved base must be refused");
    assert_eq!(stale.code, STALE_PROPOSAL);
}

#[test]
fn lesson01_contract_holds_inside_the_export() {
    let scratch = scratch_dir("lesson01");
    let export = scratch.join("course");
    saiakera::academy::export(&export).expect("academy exports");
    let bin = env!("CARGO_BIN_EXE_saiakera");

    let inspect = |fixture: &str| {
        Command::new(bin)
            .current_dir(&export)
            .args([
                "inspect",
                &format!("{ACADEMY}/01-pillar-reveal/{fixture}.json"),
            ])
            .output()
            .expect("run inspect")
    };

    let starter = inspect("starter");
    assert_eq!(
        starter.status.code(),
        Some(2),
        "starter must fail by design"
    );
    let starter_json: Value = serde_json::from_slice(&starter.stdout).expect("starter JSON");
    assert_eq!(starter_json["evaluation"]["passed"], false);
    assert_eq!(starter_json["evaluation"]["first_failure"][0], 72);
    assert_eq!(starter_json["evaluation"]["first_failure"][1], "occluded");
    assert!(
        starter_json["evaluation"]["reveal_min_pct"]
            .as_f64()
            .unwrap()
            < 90.0
    );

    let solution = inspect("solution");
    assert_eq!(solution.status.code(), Some(0), "solution must pass");
    let solution_json: Value = serde_json::from_slice(&solution.stdout).expect("solution JSON");
    assert_eq!(solution_json["evaluation"]["passed"], true);
    assert_eq!(solution_json["evaluation"]["failed_frames"], 0);
    assert!(
        solution_json["evaluation"]["reveal_min_pct"]
            .as_f64()
            .unwrap()
            > 90.0
    );

    let _ = fs::remove_dir_all(&scratch);
}
