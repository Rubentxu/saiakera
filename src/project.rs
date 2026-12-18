//! Portable project scaffolding: `init` and `demo` (SAI-053).
//!
//! Neither command existed before: the examples lived only in a
//! source checkout (`examples/*.json`), so a copied binary alone
//! could not create a usable project or run the reference shots.
//!
//! # Embedding design (declared)
//!
//! The minimal example inputs travel inside the binary with
//! `include_str!` at build time — `examples/puerto.json` (the
//! Puerto brief), `examples/near.json` (its 500 cm patch example)
//! and `examples/two-views.json` (the two-view continuity film).
//! The cost is the size of those three small JSON documents
//! (under 1 KiB together) compiled into the artifact; the gain is
//! that `init` and `demo` need no source checkout, no install
//! layout and no network. The embedded copies are parsed and
//! validated before anything is written, so a broken embedded
//! example fails as data, never as a half-created project.
//!
//! # What `init --template puerto [DIR]` writes
//!
//! A brand-new directory (default `./puerto`):
//!
//! - `puerto.json` — the embedded brief, byte for byte;
//! - `near.json` — the embedded patch example, so the documented
//!   `check puerto.json near.json` works as-is (exit 2: 500 cm
//!   still fails F72, by design);
//! - `README.md` — a quickstart naming the exact `inspect` /
//!   `plan` / `check` / `diagnose` / `lab` commands for the files
//!   just written;
//! - `.saiakera-complete` — the [`crate::publish::DirClaim`]
//!   marker, written last.
//!
//! # What `demo [DIR]` writes
//!
//! A brand-new output directory (default `./saiakera-demo`) and
//! nothing outside it:
//!
//! - the three embedded inputs (`puerto.json`, `near.json`,
//!   `two-views.json`);
//! - measured JSON reports: `puerto-inspect.json` (the `inspect`
//!   output), `puerto-plan.json` (the `plan` output) and
//!   `two-views-film.json` (the `film` report);
//! - `guide.mp4` plus `guide.manifest.json` **only when `ffmpeg`
//!   is found on PATH** (the base Puerto shot, as written, with
//!   no patch claimed). When `ffmpeg` is absent the video step
//!   is declared `not_run` with reason
//!   `ffmpeg_not_found_on_path` in the structured report and in
//!   the written `README.md`; no video file is faked;
//! - `demo-report.json` (the same report printed to stdout),
//!   `README.md` and the completion marker, last.
//!
//! # Atomicity, budget and honesty
//!
//! Both destinations are claimed with [`crate::publish::DirClaim`]:
//! an existing destination — directory or file — is rejected with
//! `destination_exists` without being touched, files inside are
//! published with [`crate::publish::publish_bytes`] (temp + hard
//! link, never partial), and any handled error before the marker
//! rolls the whole directory back. The residual kill-9 window of
//! `DirClaim` (documented in [`crate::publish`]) applies here too.
//!
//! Every measurement charges the shared
//! [`OperationContext`] (SAI-048): the inspect sweep, the plan
//! sweep, the film sweep and the guide encode all consume the one
//! context this operation received, and the token is consulted
//! before claiming, between steps and before committing. A
//! cancelled or over-budget operation therefore publishes no
//! directory and certifies no verdict; a step is only reported
//! `measured`/`encoded` after its computation returned `Ok`.
//! The two-view film declares no rules, so its step reports
//! `verdict_passed: null` — continuity geometry is measured and
//! reported, but no verdict is invented for undeclared rules.

use crate::discovery::{BUILD_REVISION, VERSION};
use crate::film::{self, Film};
use crate::guide;
use crate::operation::{OperationContext, OperationError};
use crate::planner::{Brief, Patch};
use crate::publish::{DIR_COMPLETE_MARKER, DirClaim};
use serde::Serialize;
use serde_json::{Value, json};
use std::error::Error;
use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// The only template `init` offers in this increment.
pub const PUERTO_TEMPLATE: &str = "puerto";
/// Default `init` destination when `[DIR]` is omitted.
pub const DEFAULT_INIT_DIR: &str = PUERTO_TEMPLATE;
/// Default `demo` output directory when `[DIR]` is omitted.
pub const DEFAULT_DEMO_DIR: &str = "saiakera-demo";

const PUERTO_JSON: &str = include_str!("../examples/puerto.json");
const PUERTO_NEAR_JSON: &str = include_str!("../examples/near.json");
const TWO_VIEWS_JSON: &str = include_str!("../examples/two-views.json");

/// Stable code: the destination already exists and was not touched.
pub const DESTINATION_EXISTS: &str = "destination_exists";
/// Stable code: the requested `init` template is not offered.
pub const UNKNOWN_TEMPLATE: &str = "unknown_template";
/// Stable code: the destination argument itself is unusable.
pub const INVALID_ARGUMENT: &str = "invalid_argument";
/// Stable code: an embedded template does not meet its contract.
pub const INVALID_TEMPLATE: &str = "invalid_template";
/// Stable code: writing inside the claimed directory failed.
pub const IO_ERROR: &str = "io_error";
/// Reason declared when the demo video step cannot run.
pub const FFMPEG_NOT_FOUND: &str = "ffmpeg_not_found_on_path";

/// Error of `init`/`demo`, serialized like every sibling module
/// error: `{"error": {"code", "message", "path"}}`, exit 1.
#[derive(Debug, Clone)]
pub struct ProjectError {
    /// Stable code, readable without interpreting human text.
    pub code: &'static str,
    /// Explanation for the person reading the error.
    pub message: String,
    /// Path of the failing datum (destination), when there is one.
    pub path: Option<String>,
}

impl ProjectError {
    fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            path: None,
        }
    }
    fn at(code: &'static str, message: impl Into<String>, path: &Path) -> Self {
        Self {
            code,
            message: message.into(),
            path: Some(path.display().to_string()),
        }
    }
}

impl fmt::Display for ProjectError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.path {
            Some(p) => write!(f, "{}: {} ({})", self.code, self.message, p),
            None => write!(f, "{}: {}", self.code, self.message),
        }
    }
}
impl Error for ProjectError {}
impl Serialize for ProjectError {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        #[derive(Serialize)]
        struct Body<'a> {
            error: Detail<'a>,
        }
        #[derive(Serialize)]
        struct Detail<'a> {
            code: &'a str,
            message: &'a str,
            path: Option<&'a str>,
        }
        Body {
            error: Detail {
                code: self.code,
                message: &self.message,
                path: self.path.as_deref(),
            },
        }
        .serialize(serializer)
    }
}

impl From<OperationError> for ProjectError {
    fn from(e: OperationError) -> Self {
        Self {
            code: e.code,
            message: e.message,
            path: None,
        }
    }
}

impl From<guide::GuideError> for ProjectError {
    fn from(e: guide::GuideError) -> Self {
        Self {
            code: e.code,
            message: e.message,
            path: None,
        }
    }
}

impl From<film::FilmError> for ProjectError {
    fn from(e: film::FilmError) -> Self {
        Self {
            code: e.code,
            message: e.message,
            path: None,
        }
    }
}

fn io_project_error(e: io::Error, path: Option<&Path>) -> ProjectError {
    let code = if e.kind() == io::ErrorKind::AlreadyExists {
        DESTINATION_EXISTS
    } else {
        IO_ERROR
    };
    match path {
        Some(p) => ProjectError::at(code, e.to_string(), p),
        None => ProjectError::new(code, e.to_string()),
    }
}

/// Stable `saiakera.init.v1` report of a created project.
#[derive(Debug, Clone, Serialize)]
pub struct InitReport {
    /// Report schema identifier.
    pub schema: &'static str,
    /// Package version that created the project.
    pub version: &'static str,
    /// Build revision of the creating binary.
    pub build_revision: &'static str,
    /// Template name, as requested.
    pub template: String,
    /// Destination directory, as given.
    pub output_dir: String,
    /// Files written inside the project, marker included.
    pub files: Vec<String>,
}

/// One measured (or honestly not-run) step of `demo`.
#[derive(Debug, Clone, Serialize)]
pub struct DemoStep {
    /// Step name (`puerto_inspect`, `puerto_plan`,
    /// `two_views_film`, `guide_video`).
    pub name: &'static str,
    /// `measured` or `encoded` when the step ran to completion;
    /// `not_run` when it was skipped and says why in `summary`.
    pub status: &'static str,
    /// Declared output file of the step, when it produced one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    /// Measured findings of the step, as data. Never a verdict
    /// the step did not measure.
    pub summary: Value,
}

/// Operation accounting declared by `demo`: the shared budget it
/// ran under and the frame-measures it actually charged.
#[derive(Debug, Clone, Serialize)]
pub struct OperationSummary {
    /// Total frame-measures the operation budget allowed.
    pub budget_limit: u64,
    /// Frame-measures charged across every step.
    pub frames_charged: u64,
}

/// Stable `saiakera.demo.v1` report of a demo run.
#[derive(Debug, Clone, Serialize)]
pub struct DemoReport {
    /// Report schema identifier.
    pub schema: &'static str,
    /// Package version that ran the demo.
    pub version: &'static str,
    /// Build revision of the running binary.
    pub build_revision: &'static str,
    /// Declared output directory, as given.
    pub output_dir: String,
    /// Every file the demo wrote, inside `output_dir` only.
    pub files: Vec<String>,
    /// What ran, what it measured, and what did not run.
    pub steps: Vec<DemoStep>,
    /// Shared-budget accounting of the whole run.
    pub operation: OperationSummary,
}

fn parse_puerto_brief() -> Result<Brief, ProjectError> {
    let brief: Brief = serde_json::from_str(PUERTO_JSON).map_err(|e| {
        ProjectError::new(
            INVALID_TEMPLATE,
            format!("the embedded puerto template does not parse: {e}"),
        )
    })?;
    brief.validate().map_err(|e| {
        ProjectError::new(
            INVALID_TEMPLATE,
            format!("the embedded puerto template does not validate: {e}"),
        )
    })?;
    Ok(brief)
}

fn parse_two_views_film() -> Result<Film, ProjectError> {
    let film: Film = serde_json::from_str(TWO_VIEWS_JSON).map_err(|e| {
        ProjectError::new(
            INVALID_TEMPLATE,
            format!("the embedded two-views example does not parse: {e}"),
        )
    })?;
    film.validate().map_err(ProjectError::from)?;
    Ok(film)
}

/// Claim `dest` as a new directory: parents are created as
/// needed (a nested new path is welcome), an occupied name —
/// file, directory or symlink — is rejected untouched.
fn claim_new_dir(dest: &Path) -> Result<DirClaim, ProjectError> {
    if dest.as_os_str().is_empty() {
        return Err(ProjectError::new(
            INVALID_ARGUMENT,
            "the destination directory must not be empty",
        ));
    }
    if fs::symlink_metadata(dest).is_ok() {
        return Err(ProjectError::at(
            DESTINATION_EXISTS,
            format!("the destination already exists: {}", dest.display()),
            dest,
        ));
    }
    if let Some(parent) = dest.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent).map_err(|e| io_project_error(e, Some(parent)))?;
    }
    DirClaim::claim(dest).map_err(|e| {
        if e.kind() == io::ErrorKind::AlreadyExists {
            ProjectError::at(
                DESTINATION_EXISTS,
                format!("the destination already exists: {}", dest.display()),
                dest,
            )
        } else {
            io_project_error(e, Some(dest))
        }
    })
}

fn publish_str(dir: &Path, name: &str, content: &str) -> Result<(), ProjectError> {
    let dest = dir.join(name);
    crate::publish::publish_bytes(&dest, content.as_bytes())
        .map_err(|e| io_project_error(e, Some(&dest)))
}

fn json_string<T: Serialize>(value: &T) -> Result<String, ProjectError> {
    let mut text = serde_json::to_string_pretty(value)
        .map_err(|e| ProjectError::new(IO_ERROR, format!("could not serialize a report: {e}")))?;
    text.push('\n');
    Ok(text)
}

fn is_executable_file(path: &Path) -> bool {
    if !path.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::metadata(path).is_ok_and(|m| m.permissions().mode() & 0o111 != 0)
    }
    #[cfg(not(unix))]
    {
        true
    }
}

/// First executable named `program` on PATH, if any. Mirrors the
/// binary's `doctor` probe so `demo` and `doctor` agree on
/// whether ffmpeg is present.
fn find_program(program: &str) -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        let candidate = dir.join(program);
        if is_executable_file(&candidate) {
            return Some(candidate);
        }
        #[cfg(windows)]
        {
            let exe = dir.join(format!("{program}.exe"));
            if is_executable_file(&exe) {
                return Some(exe);
            }
        }
    }
    None
}

fn init_readme() -> String {
    format!(
        "# Puerto rehearsal project\n\
         \n\
         Created by `saiakera init --template {PUERTO_TEMPLATE}`. The scene \
         and patch in this directory are embedded copies from the binary: \
         no source checkout is needed to rehearse them.\n\
         \n\
         Files:\n\
         \n\
         - `puerto.json` — the Puerto shot brief (base camera 200 cm; the \
         probe is still blocked, so `inspect` exits 2 by design).\n\
         - `near.json` — a patch example moving the camera to 500 cm; \
         `check` still fails it (only F72), exit 2.\n\
         - `{DIR_COMPLETE_MARKER}` — completion marker written last; its \
         presence means this directory was built completely.\n\
         \n\
         Try, from this directory:\n\
         \n\
         ```bash\n\
         saiakera inspect puerto.json           # exit 2: base shot fails F72\n\
         saiakera plan puerto.json              # exit 0: a passing candidate exists\n\
         saiakera check puerto.json near.json   # exit 2: 500 cm still fails F72\n\
         saiakera diagnose puerto.json near.json\n\
         saiakera lab puerto.json report.html\n\
         ```\n"
    )
}

fn demo_readme(guide_encoded: bool) -> String {
    let guide_line = if guide_encoded {
        "- `guide.mp4` (+ `guide.manifest.json`) — the base Puerto shot \
         encoded as written (no patch claimed). Produced because \
         `ffmpeg` was found on PATH."
    } else {
        "- Video step: **NOT_RUN** — `ffmpeg` was not found on PATH, so no \
         `guide.mp4` was produced and none is faked. The measured JSON \
         reports below are complete; install ffmpeg and run \
         `saiakera guide puerto.json guide.mp4` from this directory to \
         encode the same shot."
    };
    format!(
        "# Saiakera demo\n\
         \n\
         Generated by `saiakera demo` from examples embedded in the \
         binary; no source checkout was needed. Everything in this \
         directory was written by that one run.\n\
         \n\
         Inputs:\n\
         \n\
         - `puerto.json` — the Puerto shot brief (base camera 200 cm).\n\
         - `near.json` — patch example at 500 cm (still fails F72).\n\
         - `two-views.json` — the two-view continuity film (shots A and B).\n\
         \n\
         Measured reports:\n\
         \n\
         - `puerto-inspect.json` — `inspect` of the base shot (fails F72).\n\
         - `puerto-plan.json` — `plan` over the declared candidates.\n\
         - `two-views-film.json` — `film` report of the two-view assembly.\n\
         - `demo-report.json` — the run's own report, step by step.\n\
         \n\
         {guide_line}\n\
         \n\
         Re-run any step yourself, for example:\n\
         \n\
         ```bash\n\
         saiakera inspect puerto.json\n\
         saiakera plan puerto.json\n\
         saiakera film two-views.json\n\
         ```\n"
    )
}

/// Create a usable project from `template` in the new directory
/// `dest` (see the module docs for the exact layout).
///
/// Rejects an existing destination without touching it, writes
/// nothing outside `dest`, and rolls the whole directory back on
/// any handled error — including cancellation or budget
/// exhaustion through `ctx`, consulted before claiming, between
/// writes and before committing. `init` itself measures no frame,
/// so it charges none; it certifies only that the files it lists
/// were completely written, which the completion marker attests.
pub fn init_project(
    dest: &Path,
    template: &str,
    ctx: &OperationContext,
) -> Result<InitReport, ProjectError> {
    if template != PUERTO_TEMPLATE {
        return Err(ProjectError::at(
            UNKNOWN_TEMPLATE,
            format!(
                "unknown template '{template}'; the only template offered is '{PUERTO_TEMPLATE}'"
            ),
            dest,
        ));
    }
    ctx.check()?;
    // The embedded copy must prove usable before the name is claimed.
    let _brief = parse_puerto_brief().map_err(|e| ProjectError::at(e.code, e.message, dest))?;
    let claim = claim_new_dir(dest)?;
    let dir = claim.path().to_path_buf();
    let built = (|| -> Result<Vec<String>, ProjectError> {
        publish_str(&dir, "puerto.json", PUERTO_JSON)?;
        ctx.check()?;
        publish_str(&dir, "near.json", PUERTO_NEAR_JSON)?;
        publish_str(&dir, "README.md", &init_readme())?;
        ctx.check()?;
        Ok(vec![
            "puerto.json".to_string(),
            "near.json".to_string(),
            "README.md".to_string(),
            DIR_COMPLETE_MARKER.to_string(),
        ])
    })();
    let files = match built {
        Ok(files) => files,
        Err(e) => {
            drop(claim);
            return Err(e);
        }
    };
    if let Err(e) = ctx.check() {
        drop(claim);
        return Err(e.into());
    }
    claim
        .commit(DIR_COMPLETE_MARKER)
        .map_err(|e| io_project_error(e, Some(dest)))?;
    Ok(InitReport {
        schema: "saiakera.init.v1",
        version: VERSION,
        build_revision: BUILD_REVISION,
        template: template.to_string(),
        output_dir: dest.display().to_string(),
        files,
    })
}

/// Build the demo contents inside the already-claimed `dir` and
/// return the report (its `demo-report.json` copy is published
/// here, last among the files). Any error propagates so the
/// caller can roll the claimed directory back whole.
fn build_demo(
    dir: &Path,
    dest_as_given: &Path,
    brief: &Brief,
    film: &Film,
    ffmpeg_present: bool,
    ctx: &OperationContext,
) -> Result<DemoReport, ProjectError> {
    publish_str(dir, "puerto.json", PUERTO_JSON)?;
    publish_str(dir, "near.json", PUERTO_NEAR_JSON)?;
    publish_str(dir, "two-views.json", TWO_VIEWS_JSON)?;
    let mut files: Vec<String> = vec![
        "puerto.json".to_string(),
        "near.json".to_string(),
        "two-views.json".to_string(),
    ];
    let mut steps: Vec<DemoStep> = Vec::new();

    // Puerto inspect: the base shot measurement, under the budget.
    let evaluation = brief.evaluate_with_ctx(brief.camera_end_cm, ctx)?;
    let inspect_doc = json!({
        "base_revision": brief.revision(),
        "evaluation": evaluation,
    });
    publish_str(dir, "puerto-inspect.json", &json_string(&inspect_doc)?)?;
    files.push("puerto-inspect.json".to_string());
    steps.push(DemoStep {
        name: "puerto_inspect",
        status: "measured",
        file: Some("puerto-inspect.json".to_string()),
        summary: json!({
            "passed": evaluation.passed,
            "failed_frames": evaluation.failed_frames,
            "first_failure_frame": evaluation.first_failure.map(|(f, _)| f),
            "first_failure_reason": evaluation.first_failure.map(|(_, r)| r),
        }),
    });

    // Puerto plan: candidates measured, decision over them.
    let plan = brief.plan_with_ctx(None, ctx)?;
    publish_str(dir, "puerto-plan.json", &json_string(&plan)?)?;
    files.push("puerto-plan.json".to_string());
    let selected_end_cm = match &plan.patch {
        Some(Patch::SetCameraEnd { end_cm, .. }) => Some(*end_cm),
        _ => None,
    };
    steps.push(DemoStep {
        name: "puerto_plan",
        status: "measured",
        file: Some("puerto-plan.json".to_string()),
        summary: json!({
            "plan_status": plan.status,
            "selected_end_cm": selected_end_cm,
        }),
    });

    // Two-view continuity: the assembly report. The example
    // declares no rules, so there is no verdict to report and
    // none is invented: `verdict_passed` stays null.
    let film_report = film.report_with_ctx(ctx)?;
    publish_str(dir, "two-views-film.json", &json_string(&film_report)?)?;
    files.push("two-views-film.json".to_string());
    steps.push(DemoStep {
        name: "two_views_film",
        status: "measured",
        file: Some("two-views-film.json".to_string()),
        summary: json!({
            "shots": film_report.shots.len(),
            "frames": film_report.frames,
            "cuts": film_report.cuts.len(),
            "verdict_passed": film_report.verdict.as_ref().map(|v| v.passed),
        }),
    });

    // Guide video: encoded only when ffmpeg is really there.
    // Absent ffmpeg is a declared NOT_RUN with the measured
    // reports kept — never an error, never a faked file. Present
    // but failing ffmpeg aborts the run (and rolls back) instead
    // of being silently downgraded.
    let guide_encoded = if ffmpeg_present {
        let source = dir.join("puerto.json");
        let guide_dest = dir.join("guide.mp4");
        let source_str = source.to_str().ok_or_else(|| {
            ProjectError::at(
                INVALID_ARGUMENT,
                "the demo directory path is not valid UTF-8",
                dest_as_given,
            )
        })?;
        let dest_str = guide_dest.to_str().ok_or_else(|| {
            ProjectError::at(
                INVALID_ARGUMENT,
                "the demo directory path is not valid UTF-8",
                dest_as_given,
            )
        })?;
        guide::run_with_ctx(source_str, dest_str, None, ctx)?;
        files.push("guide.mp4".to_string());
        files.push("guide.manifest.json".to_string());
        steps.push(DemoStep {
            name: "guide_video",
            status: "encoded",
            file: Some("guide.mp4".to_string()),
            summary: json!({ "ffmpeg": "found_on_path" }),
        });
        true
    } else {
        steps.push(DemoStep {
            name: "guide_video",
            status: "not_run",
            file: None,
            summary: json!({ "reason": FFMPEG_NOT_FOUND }),
        });
        false
    };

    publish_str(dir, "README.md", &demo_readme(guide_encoded))?;
    files.push("README.md".to_string());
    files.push("demo-report.json".to_string());
    files.push(DIR_COMPLETE_MARKER.to_string());
    let report = DemoReport {
        schema: "saiakera.demo.v1",
        version: VERSION,
        build_revision: BUILD_REVISION,
        output_dir: dest_as_given.display().to_string(),
        files,
        steps,
        operation: OperationSummary {
            budget_limit: ctx.limit(),
            frames_charged: ctx.used(),
        },
    };
    publish_str(dir, "demo-report.json", &json_string(&report)?)?;
    Ok(report)
}

/// Run the Puerto and two-view examples into the new output
/// directory `dest`, writing ONLY inside it (see the module docs
/// for the exact layout and the ffmpeg `not_run` degradation).
///
/// An existing destination is rejected untouched. Every
/// measurement charges `ctx`; cancellation or budget exhaustion
/// aborts before the completion marker, rolls the directory
/// back and certifies nothing. Findings (the base shot failing
/// F72, the plan's selection) are report data, not errors.
pub fn run_demo(dest: &Path, ctx: &OperationContext) -> Result<DemoReport, ProjectError> {
    ctx.check()?;
    let brief = parse_puerto_brief().map_err(|e| ProjectError::at(e.code, e.message, dest))?;
    let film = parse_two_views_film().map_err(|e| ProjectError::at(e.code, e.message, dest))?;
    let ffmpeg_present = find_program("ffmpeg").is_some();
    let claim = claim_new_dir(dest)?;
    let dir = claim.path().to_path_buf();
    let built = build_demo(&dir, dest, &brief, &film, ffmpeg_present, ctx);
    let report = match built {
        Ok(report) => report,
        Err(e) => {
            drop(claim);
            return Err(e);
        }
    };
    if let Err(e) = ctx.check() {
        drop(claim);
        return Err(e.into());
    }
    claim
        .commit(DIR_COMPLETE_MARKER)
        .map_err(|e| io_project_error(e, Some(dest)))?;
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::operation::{OPERATION_BUDGET_EXCEEDED, OPERATION_CANCELLED};
    use std::collections::BTreeMap;
    use std::sync::atomic::{AtomicU32, Ordering};

    static SEQ: AtomicU32 = AtomicU32::new(0);

    fn tmpdir(name: &str) -> PathBuf {
        let n = SEQ.fetch_add(1, Ordering::SeqCst);
        let dir =
            std::env::temp_dir().join(format!("sai053-project-{name}-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn snapshot(dir: &Path) -> BTreeMap<String, Vec<u8>> {
        let mut out = BTreeMap::new();
        for entry in fs::read_dir(dir).unwrap().flatten() {
            let path = entry.path();
            if path.is_file() {
                out.insert(
                    entry.file_name().to_string_lossy().into_owned(),
                    fs::read(&path).unwrap(),
                );
            }
        }
        out
    }

    /// The embedded copies stay valid as the checked-out examples
    /// evolve: brief, patch and film all parse and validate.
    #[test]
    fn embedded_templates_parse_and_validate() {
        parse_puerto_brief().unwrap();
        parse_two_views_film().unwrap();
        let patch: Patch = serde_json::from_str(PUERTO_NEAR_JSON).unwrap();
        assert!(matches!(patch, Patch::SetCameraEnd { .. }));
    }

    #[test]
    fn init_creates_the_declared_project() {
        let root = tmpdir("init");
        let dest = root.join("proj");
        let ctx = OperationContext::with_default_budget();
        let report = init_project(&dest, PUERTO_TEMPLATE, &ctx).unwrap();
        assert_eq!(report.schema, "saiakera.init.v1");
        assert_eq!(
            fs::read(dest.join("puerto.json")).unwrap(),
            PUERTO_JSON.as_bytes()
        );
        assert_eq!(
            fs::read(dest.join("near.json")).unwrap(),
            PUERTO_NEAR_JSON.as_bytes()
        );
        assert!(dest.join("README.md").is_file());
        assert!(dest.join(DIR_COMPLETE_MARKER).is_file());
        assert_eq!(report.files.len(), snapshot(&dest).len());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn second_init_is_rejected_without_touching_the_first_project() {
        let root = tmpdir("init-twice");
        let dest = root.join("proj");
        let ctx = OperationContext::with_default_budget();
        init_project(&dest, PUERTO_TEMPLATE, &ctx).unwrap();
        let before = snapshot(&dest);
        let err = init_project(&dest, PUERTO_TEMPLATE, &ctx).unwrap_err();
        assert_eq!(err.code, DESTINATION_EXISTS);
        assert_eq!(snapshot(&dest), before, "first project byte-intact");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn init_rejects_an_existing_file_without_touching_it() {
        let root = tmpdir("init-file");
        let dest = root.join("proj");
        fs::write(&dest, b"keep me\n").unwrap();
        let ctx = OperationContext::with_default_budget();
        let err = init_project(&dest, PUERTO_TEMPLATE, &ctx).unwrap_err();
        assert_eq!(err.code, DESTINATION_EXISTS);
        assert_eq!(fs::read(&dest).unwrap(), b"keep me\n");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn init_creates_a_nested_new_path() {
        let root = tmpdir("init-nested");
        let dest = root.join("a").join("b").join("proj");
        let ctx = OperationContext::with_default_budget();
        init_project(&dest, PUERTO_TEMPLATE, &ctx).unwrap();
        assert!(dest.join("puerto.json").is_file());
        assert!(dest.join(DIR_COMPLETE_MARKER).is_file());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn init_unknown_template_creates_nothing() {
        let root = tmpdir("init-unknown");
        let dest = root.join("proj");
        let ctx = OperationContext::with_default_budget();
        let err = init_project(&dest, "nope", &ctx).unwrap_err();
        assert_eq!(err.code, UNKNOWN_TEMPLATE);
        assert!(!dest.exists());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn cancelled_init_publishes_nothing() {
        let root = tmpdir("init-cancelled");
        let dest = root.join("proj");
        let ctx = OperationContext::with_default_budget();
        ctx.token().cancel();
        let err = init_project(&dest, PUERTO_TEMPLATE, &ctx).unwrap_err();
        assert_eq!(err.code, OPERATION_CANCELLED);
        assert!(!dest.exists(), "no partial project appears");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn tiny_budget_demo_rolls_back_the_whole_directory() {
        let root = tmpdir("demo-budget");
        let dest = root.join("out");
        let ctx = OperationContext::new(1);
        let err = run_demo(&dest, &ctx).unwrap_err();
        assert_eq!(err.code, OPERATION_BUDGET_EXCEEDED);
        assert!(!dest.exists(), "aborted demo leaves no directory behind");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn cancelled_demo_publishes_nothing() {
        let root = tmpdir("demo-cancelled");
        let dest = root.join("out");
        let ctx = OperationContext::with_default_budget();
        ctx.token().cancel();
        let err = run_demo(&dest, &ctx).unwrap_err();
        assert_eq!(err.code, OPERATION_CANCELLED);
        assert!(!dest.exists());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn demo_produces_measured_outputs_and_an_honest_guide_step() {
        let root = tmpdir("demo");
        let dest = root.join("out");
        let ctx = OperationContext::with_default_budget();
        let report = run_demo(&dest, &ctx).unwrap();
        assert_eq!(report.schema, "saiakera.demo.v1");
        for name in [
            "puerto.json",
            "near.json",
            "two-views.json",
            "puerto-inspect.json",
            "puerto-plan.json",
            "two-views-film.json",
            "demo-report.json",
            "README.md",
            DIR_COMPLETE_MARKER,
        ] {
            assert!(dest.join(name).is_file(), "{name} was written");
        }
        // The written report is the returned report.
        let written: Value =
            serde_json::from_str(&fs::read_to_string(dest.join("demo-report.json")).unwrap())
                .unwrap();
        let written_files: Vec<&str> = written["files"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|f| f.as_str())
            .collect();
        assert_eq!(written_files, report.files);
        assert_eq!(written["steps"].as_array().unwrap().len(), 4);

        let inspect_step = &report.steps[0];
        assert_eq!(inspect_step.name, "puerto_inspect");
        assert_eq!(inspect_step.status, "measured");
        assert_eq!(inspect_step.summary["passed"], false);
        assert_eq!(inspect_step.summary["first_failure_frame"], 72);

        let plan_step = &report.steps[1];
        assert_eq!(plan_step.name, "puerto_plan");
        assert_eq!(plan_step.summary["plan_status"], "proposed");
        assert_eq!(plan_step.summary["selected_end_cm"], 550);

        let film_step = &report.steps[2];
        assert_eq!(film_step.name, "two_views_film");
        assert_eq!(film_step.summary["shots"], 2);
        assert_eq!(film_step.summary["frames"], 120);
        assert!(
            film_step.summary["verdict_passed"].is_null(),
            "no rules declared, no verdict invented: {}",
            film_step.summary
        );

        let guide_step = &report.steps[3];
        assert_eq!(guide_step.name, "guide_video");
        if guide_step.status == "encoded" {
            assert!(dest.join("guide.mp4").is_file());
            assert!(dest.join("guide.manifest.json").is_file());
        } else {
            assert_eq!(guide_step.status, "not_run");
            assert_eq!(guide_step.summary["reason"], FFMPEG_NOT_FOUND);
            assert!(!dest.join("guide.mp4").exists(), "no faked video");
            let readme = fs::read_to_string(dest.join("README.md")).unwrap();
            assert!(readme.contains("NOT_RUN"), "README declares NOT_RUN");
        }
        // The shared budget was really charged and is declared.
        assert_eq!(report.operation.budget_limit, 120_000);
        assert!(report.operation.frames_charged > 0);
        assert_eq!(report.operation.frames_charged, ctx.used());
        // Nothing outside the output directory was created.
        let root_entries: Vec<String> = fs::read_dir(&root)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(root_entries, ["out"]);

        let _ = fs::remove_dir_all(&root);
    }
}
