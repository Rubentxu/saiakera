// Thin binary (SAI-044): domain modules live once in the library (`src/lib.rs`) and are consumed here as the `saiakera` crate. Only CLI wiring (flags, bounded readers, director-note types) and its wiring tests remain in this file. `publish` is not linked: the binary does not name it.
// Only the CLI wiring remains in this file (flags, bounded readers, director-note types) and its wiring tests. `publish` is not linked: the binary does not name it.
use planner::{Brief, MeasureCache, Patch};
use saiakera::authorization;
use saiakera::budget;
use saiakera::diagnose;
use saiakera::discovery;
use saiakera::film;
use saiakera::guide;
use saiakera::lab;
use saiakera::lesson;
#[cfg(feature = "mcp")]
use saiakera::mcp;
use saiakera::modules;
use saiakera::narration;
use saiakera::operation::{OperationContext, OperationError};
use saiakera::package;
use saiakera::planner;
use saiakera::processing;
use saiakera::project;
use saiakera::received;
use saiakera::render;
use saiakera::request;
use saiakera::scene;
use saiakera::sound;
use saiakera::style;
use saiakera::takes;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::BTreeSet;
use std::error::Error;
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// `tools` provider-lock adapter (SAI-223): argument parsing and plain
/// output only; the domain stays in `saiakera::project`/`saiakera::guide`.
mod tools_cli;

fn emit(value: impl serde::Serialize) -> Result<(), Box<dyn Error>> {
    serde_json::to_writer_pretty(io::stdout().lock(), &value)?;
    println!();
    Ok(())
}

/// Maximum bytes of a JSON or text input file the CLI reads before deserializing (SAI-039 AC1). 16 MiB sits well above any current legitimate declaration (the largest example, `el-paso-ensayo.json`, is ~16 KiB) and bounds the memory a hostile input can force before touching the contract.
/// above any current legitimate declaration (the largest example,
/// SAI-064: the value itself lives in the shared discovery
/// registry, so the CLI reader and the MCP reader enforce the
/// same cap by construction.
const MAX_INPUT_BYTES: u64 = discovery::MAX_INPUT_BYTES;

/// Stable code ("input" kind): the input exceeds [`MAX_INPUT_BYTES`] and is rejected before deserializing.
const INPUT_TOO_LARGE: &str = "input_too_large";
/// Stable code ("input" kind): the file cannot be read or does not meet the declared JSON contract.
const INVALID_INPUT: &str = "invalid_input";
/// Stable code ("budget" kind): the operation would require more samples than the explicit budget [`MAX_SAMPLES`].
const SAMPLE_BUDGET_EXCEEDED: &str = "sample_budget_exceeded";
/// Stable code ("constraints" kind): the input reads and fits the budget, but breaks a declared constraint.
const CONSTRAINT_VIOLATION: &str = "constraint_violation";
/// Stable code for usage errors of the discovery commands (SAI-052: `version`, `capabilities`, `doctor`): serialized like every `InputError` as `{"error": {"code", "message", "path"}}` on stderr, exit 1.
const USAGE_ERROR: &str = "usage_error";

/// Explicit sample budget of the v1 shot (SAI-039 AC2): frames × candidates. It is the product of the maxima `Brief::validate` already enforced separately (240 frames and 24 candidates), made explicit as a single budget: no valid input so far exceeds it (5760 samples), so no legitimate verdict changes; what changes is that the excess is named and rejected before evaluating.
const MAX_SAMPLES: u64 = 240 * 24;

/// CLI input error with stable code (SAI-039 AC3), with the same serialized shape as module errors: `{"error": {"code", "message", "path"}}` to stderr, exit 1.
/// `{"error": {"code", "message", "path"}}` por stderr, salida 1.
#[derive(Debug, Clone)]
struct InputError {
    /// Stable code, readable without interpreting human text.
    code: &'static str,
    /// Explanation for the person reading the error.
    message: String,
    /// Path of the failing datum (file or JSON field).
    path: Option<String>,
}
impl InputError {
    fn with_path(code: &'static str, message: String, path: impl Into<String>) -> Self {
        Self {
            code,
            message,
            path: Some(path.into()),
        }
    }
}
impl std::fmt::Display for InputError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.path {
            Some(p) => write!(f, "{}: {} ({})", self.code, self.message, p),
            None => write!(f, "{}: {}", self.code, self.message),
        }
    }
}
impl Error for InputError {}
impl Serialize for InputError {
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

/// Reads a file bounded to `max_bytes`: reads at most one byte past the limit and, if there is more, rejects with [`INPUT_TOO_LARGE`] without having deserialized anything (SAI-039 AC1). A read failure is named [`INVALID_INPUT`], never as budget.
// never as budget (SAI-039 AC1). A read failure is named [`INVALID_INPUT`], never as budget.
fn read_bytes_bounded(ruta: &Path, max_bytes: u64) -> Result<Vec<u8>, InputError> {
    let en_fichero =
        |mensaje: String| InputError::with_path(INVALID_INPUT, mensaje, ruta.display().to_string());
    let mut fichero = fs::File::open(ruta)
        .map_err(|e| en_fichero(format!("No se puede leer {}: {e}", ruta.display())))?;
    let mut bytes = Vec::new();
    Read::take(&mut fichero, max_bytes.saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(|e| en_fichero(format!("No se puede leer {}: {e}", ruta.display())))?;
    if bytes.len() as u64 > max_bytes {
        return Err(InputError::with_path(
            INPUT_TOO_LARGE,
            format!(
                "{} exceeds the input maximum of {max_bytes} bytes",
                ruta.display()
            ),
            ruta.display().to_string(),
        ));
    }
    Ok(bytes)
}

/// Reads an input file with the general cap [`MAX_INPUT_BYTES`].
fn read_bytes(ruta: &Path) -> Result<Vec<u8>, InputError> {
    read_bytes_bounded(ruta, MAX_INPUT_BYTES)
}

/// Reads and deserializes a JSON already bounded by [`read_bytes_bounded`]: size is checked before parsing, so an oversized file is rejected as [`INPUT_TOO_LARGE`] even if its content also was not valid JSON.
/// content also was not valid JSON.
fn read_json_bounded<T: serde::de::DeserializeOwned>(
    ruta: &Path,
    max_bytes: u64,
) -> Result<T, InputError> {
    let bytes = read_bytes_bounded(ruta, max_bytes)?;
    serde_json::from_slice(&bytes).map_err(|e| {
        InputError::with_path(
            INVALID_INPUT,
            format!("{} no cumple el contrato: {e}", ruta.display()),
            ruta.display().to_string(),
        )
    })
}

/// Reads and deserializes a JSON with the general cap [`MAX_INPUT_BYTES`].
fn read_json<T: serde::de::DeserializeOwned>(ruta: &Path) -> Result<T, InputError> {
    read_json_bounded(ruta, MAX_INPUT_BYTES)
}

/// Explicit sample budget of a v1 shot (SAI-039 AC2): `frames × candidates` may not exceed [`MAX_SAMPLES`]. It is checked before the concrete constraints, so a compute excess is named as budget and not as constraint; within budget, `validate` still names the broken constraints.
/// `frames × candidatas` no puede superar [`MAX_SAMPLES`]. Se
/// checked before the concrete constraints, so a compute excess is
/// named as budget and not as constraint; within budget, `validate`
/// still names the broken constraints.
fn budget_samples_check(b: &Brief) -> Result<(), InputError> {
    let samples = u64::from(b.frames) * b.candidate_ends_cm.len() as u64;
    if samples > MAX_SAMPLES {
        return Err(InputError::with_path(
            SAMPLE_BUDGET_EXCEEDED,
            format!(
                "the operation requires {samples} samples ({} frames × {} candidates) \
                 and the explicit budget is {MAX_SAMPLES}",
                b.frames,
                b.candidate_ends_cm.len()
            ),
            "$.candidate_ends_cm",
        ));
    }
    Ok(())
}

/// Loads a v1 shot bounded (SAI-039): bytes before deserializing, sample budget before evaluating and constraints with their stable code [`CONSTRAINT_VIOLATION`] instead of the loose message.
/// stable code [`CONSTRAINT_VIOLATION`] instead of the loose message.
/// Fresh shared operation context for one CLI command (SAI-048):
/// the default cumulative budget and a token nobody cancels in this
/// increment (no shell signal handler is wired; see the help text).
/// Every covered long operation of the command charges this one
/// context, so multi-part commands accumulate against a single budget.
fn operation_ctx() -> OperationContext {
    OperationContext::with_default_budget()
}

fn load_brief(ruta: &Path) -> Result<Brief, Box<dyn Error>> {
    let b: Brief = read_json(ruta)?;
    budget_samples_check(&b)?;
    b.validate()
        .map_err(|e| InputError::with_path(CONSTRAINT_VIOLATION, e, ruta.display().to_string()))?;
    Ok(b)
}

/// Measure-cache directory when `--cache` goes without a value.
const DEFAULT_CACHE_DIR: &str = ".saiakera-cache";

/// Take-store directory when `--store` goes without a value.
const DEFAULT_STORE_DIR: &str = ".saiakera-takes";

/// Separates `--cache` / `--cache=DIR` from the positionals of `inspect`, `plan` and `check`. Without the option there is no cache (`None`) and output is the usual one; with it, evaluation reuses measures already published in that directory.
/// publicadas en ese directorio.
fn split_cache(args: &[String]) -> Result<(Option<PathBuf>, Vec<String>), Box<dyn Error>> {
    let mut cache: Option<PathBuf> = None;
    let mut positional: Vec<String> = Vec::new();
    for arg in args {
        let dir = if arg == "--cache" {
            Some(PathBuf::from(DEFAULT_CACHE_DIR))
        } else if let Some(value) = arg.strip_prefix("--cache=") {
            if value.is_empty() {
                return Err("Falta el directorio en --cache=DIR".into());
            }
            Some(PathBuf::from(value))
        } else {
            positional.push(arg.clone());
            continue;
        };
        if cache.is_some() {
            return Err("Option --cache may only appear once".into());
        }
        cache = dir;
    }
    Ok((cache, positional))
}

/// Separates `--store` / `--store=DIR` from the positionals of `accept`, `takes`, `open-take` and `select`. Without the option the store is `.saiakera-takes` in the current directory; the original is never written, acceptance lives only in that local store.
/// written, acceptance lives only in that local store.
fn split_store(args: &[String]) -> Result<(PathBuf, Vec<String>), Box<dyn Error>> {
    let mut store: Option<PathBuf> = None;
    let mut positional: Vec<String> = Vec::new();
    for arg in args {
        let dir = if arg == "--store" {
            Some(PathBuf::from(DEFAULT_STORE_DIR))
        } else if let Some(value) = arg.strip_prefix("--store=") {
            if value.is_empty() {
                return Err("Falta el directorio en --store=DIR".into());
            }
            Some(PathBuf::from(value))
        } else {
            positional.push(arg.clone());
            continue;
        };
        if store.is_some() {
            return Err("Option --store may only appear once".into());
        }
        store = dir;
    }
    Ok((
        store.unwrap_or_else(|| PathBuf::from(DEFAULT_STORE_DIR)),
        positional,
    ))
}

/// Flags of the `package` command (SAI-028), already separated from positionals. `--take`, `--original` and `--patch` are mutually exclusive; `--validate` carries its own directory and admits no creation flags.
/// `--validate` carries its own directory and admits neither suboperation nor the other creation flags.
struct PackageFlags {
    store: PathBuf,
    take_id_flag: Option<String>,
    original: bool,
    patch: Option<PathBuf>,
    expected_revision: Option<String>,
    sound: bool,
    marks: Option<PathBuf>,
    validate: Option<PathBuf>,
    positional: Vec<String>,
}

fn split_package(args: &[String]) -> Result<PackageFlags, Box<dyn Error>> {
    let mut flags = PackageFlags {
        store: PathBuf::from(DEFAULT_STORE_DIR),
        take_id_flag: None,
        original: false,
        patch: None,
        expected_revision: None,
        sound: false,
        marks: None,
        validate: None,
        positional: Vec::new(),
    };
    let mut store_seen = false;
    let mut i = 0;
    while i < args.len() {
        let arg = &args[i];
        let mut take_value = |name: &str| -> Result<String, Box<dyn Error>> {
            if let Some(value) = arg.strip_prefix(&format!("{name}=")) {
                if value.is_empty() {
                    return Err(format!("Falta el valor en {name}=VALOR").into());
                }
                return Ok(value.to_string());
            }
            i += 1;
            args.get(i)
                .cloned()
                .ok_or_else(|| format!("Falta el valor de {name}").into())
        };
        match arg.as_str() {
            "--original" => flags.original = true,
            "--sonido" => flags.sound = true,
            _ if arg == "--store" || arg.starts_with("--store=") => {
                if store_seen {
                    return Err("Option --store may only appear once".into());
                }
                store_seen = true;
                if arg == "--store" {
                    flags.store = PathBuf::from(DEFAULT_STORE_DIR);
                } else {
                    flags.store = PathBuf::from(take_value("--store")?);
                }
            }
            _ if arg == "--toma" || arg.starts_with("--toma=") => {
                if flags.take_id_flag.is_some() {
                    return Err("Option --toma may only appear once".into());
                }
                flags.take_id_flag = Some(take_value("--toma")?);
            }
            _ if arg == "--patch" || arg.starts_with("--patch=") => {
                if flags.patch.is_some() {
                    return Err("Option --patch may only appear once".into());
                }
                flags.patch = Some(PathBuf::from(take_value("--patch")?));
            }
            _ if arg == "--expected-revision" || arg.starts_with("--expected-revision=") => {
                if flags.expected_revision.is_some() {
                    return Err("Option --expected-revision may only appear once".into());
                }
                flags.expected_revision = Some(take_value("--expected-revision")?);
            }
            _ if arg == "--marcas" || arg.starts_with("--marcas=") => {
                if flags.marks.is_some() {
                    return Err("Option --marcas may only appear once".into());
                }
                flags.marks = Some(PathBuf::from(take_value("--marcas")?));
            }
            _ if arg == "--validate" || arg.starts_with("--validate=") => {
                if flags.validate.is_some() {
                    return Err("Option --validate may only appear once".into());
                }
                flags.validate = Some(PathBuf::from(take_value("--validate")?));
            }
            _ if arg.starts_with("--") => {
                return Err(format!("Unrecognized option: {arg}. Try saiakera help").into());
            }
            _ => flags.positional.push(arg.clone()),
        }
        i += 1;
    }
    Ok(flags)
}

/// Separates `--sound`/`--sonido` and `--marks`/`--marcas` / `--marks=PATH`/`--marcas=RUTA` from the positionals of `sound`/`sonido` and `guide` (SAI-015). Without `--sound`, `guide` publishes no track and its output is the usual one with no audio; `--marks` requires `--sound` in `guide` and rules alone in `sound`.
/// `--sound` in `guide` and rules alone in `sound`.
type SoundSplit = (bool, Option<PathBuf>, Vec<String>);

fn split_sound(args: &[String], allow_sonido: bool) -> Result<SoundSplit, Box<dyn Error>> {
    let mut sonido_flag = false;
    let mut marks: Option<PathBuf> = None;
    let mut positional: Vec<String> = Vec::new();
    let mut index = 0;
    while index < args.len() {
        let arg = &args[index];
        if arg == "--sonido" {
            if !allow_sonido {
                return Err("Option --sonido does not apply to this command".into());
            }
            if sonido_flag {
                return Err("Option --sonido may only appear once".into());
            }
            sonido_flag = true;
        } else if arg == "--marcas" {
            if marks.is_some() {
                return Err("Option --marcas may only appear once".into());
            }
            index += 1;
            let value = args
                .get(index)
                .ok_or("Falta la ruta en --marcas".to_string())?;
            marks = Some(PathBuf::from(value));
        } else if let Some(value) = arg.strip_prefix("--marcas=") {
            if marks.is_some() {
                return Err("Option --marcas may only appear once".into());
            }
            if value.is_empty() {
                return Err("Falta la ruta en --marcas=RUTA".into());
            }
            marks = Some(PathBuf::from(value));
        } else if arg.starts_with("--") {
            return Err(format!("Unrecognized option: {arg}").into());
        } else {
            positional.push(arg.clone());
        }
        index += 1;
    }
    Ok((sonido_flag, marks, positional))
}

/// Flags of `narration mix` (SAI-190), already separated from its
/// five positionals (FILM CUES VOICE GUIDE DEST.mp4). Gains are
/// integer permille; the channel policy name is validated by the
/// narration module so its error keeps the typed code.
struct NarrationMixSplit {
    guide_only: bool,
    voice_gain: Option<u32>,
    pulse_gain: Option<u32>,
    channel_policy: Option<String>,
    positional: Vec<String>,
}

fn split_narration_mix(args: &[String]) -> Result<NarrationMixSplit, Box<dyn Error>> {
    let mut split = NarrationMixSplit {
        guide_only: false,
        voice_gain: None,
        pulse_gain: None,
        channel_policy: None,
        positional: Vec::new(),
    };
    let mut index = 0;
    while index < args.len() {
        let arg = &args[index];
        // Value of a `--flag=VALUE` / `--flag VALUE` pair, consuming
        // the next argument in the separated form.
        macro_rules! flag_value {
            ($name:expr) => {{
                if index + 1 >= args.len() && !arg.contains('=') {
                    return Err(format!("Missing value for {}", $name).into());
                }
                match arg.strip_prefix(&format!("{}=", $name)) {
                    Some(value) if !value.is_empty() => value.to_string(),
                    Some(_) => return Err(format!("Missing value in {}=VALUE", $name).into()),
                    None => {
                        index += 1;
                        args[index].clone()
                    }
                }
            }};
        }
        if arg == "--guide-only" {
            if split.guide_only {
                return Err("Option --guide-only may only appear once".into());
            }
            split.guide_only = true;
        } else if arg == "--voice-gain" || arg.starts_with("--voice-gain=") {
            if split.voice_gain.is_some() {
                return Err("Option --voice-gain may only appear once".into());
            }
            let raw = flag_value!("--voice-gain");
            split.voice_gain = Some(
                raw.parse::<u32>()
                    .map_err(|_| format!("--voice-gain expects an integer permille, got {raw}"))?,
            );
        } else if arg == "--pulse-gain" || arg.starts_with("--pulse-gain=") {
            if split.pulse_gain.is_some() {
                return Err("Option --pulse-gain may only appear once".into());
            }
            let raw = flag_value!("--pulse-gain");
            split.pulse_gain = Some(
                raw.parse::<u32>()
                    .map_err(|_| format!("--pulse-gain expects an integer permille, got {raw}"))?,
            );
        } else if arg == "--channel-policy" || arg.starts_with("--channel-policy=") {
            if split.channel_policy.is_some() {
                return Err("Option --channel-policy may only appear once".into());
            }
            split.channel_policy = Some(flag_value!("--channel-policy"));
        } else if arg.starts_with("--") {
            return Err(format!("Unrecognized option: {arg}").into());
        } else {
            split.positional.push(arg.clone());
        }
        index += 1;
    }
    Ok(split)
}

/// Declared intention of a director's note (SAI-020).
///
/// The note arrives as typed data, never as executable instructions: free text is kept only as provenance and the only intention the recipe interprets today is revealing by the declared frame at the latest, within the rules' clock.
/// the only intention the recipe interprets today is revealing by
#[derive(Clone, Copy, Debug, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum NoteIntent {
    /// Reveal by `required_reveal_frame` or earlier, without shifting that frame nor touching locked shots.
    RevealByFrame,
}

fn default_max_attempts() -> usize {
    3
}

/// Director's note transformed into constraint data (SAI-020).
///
/// Transforming the note is typing it and checking its permissions before searching: existing target shot distinct from locked ones, ends within the authorized lane (1..=24, up to 900 cm) and, if a clock is declared, the same as the rules'. Literal text is never executed nor compiles scene code.
/// never executed nor compiles scene code.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DirectorNote {
    pub version: u8,
    /// Literal text of the note, kept only as provenance.
    pub text: String,
    /// Shot the sole authorized property may be proposed on.
    pub target_shot: String,
    /// Shots the direction declares untouchable in this note.
    #[serde(default)]
    pub locked_shots: Vec<String>,
    pub intent: NoteIntent,
    /// Limit frame of the reveal, on the rules' clock.
    pub required_reveal_frame: u32,
    /// Clock declared by the note; if it is not the rules', the note is rejected instead of converting the instant silently.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clock: Option<film::Clock>,
    /// Camera ends authorized for proposals.
    pub candidate_ends_cm: Vec<u16>,
    /// Attempt budget of the loop; `--budget` overwrites it.
    #[serde(default = "default_max_attempts")]
    pub max_attempts: usize,
}

/// Recorded proposal of an external agent, as it remained in a session. In SAI-020's local replay these files are fixtures fabricated by whoever implements the recipe: they reproduce the format, not any model's comprehension.
/// the format, not any model's comprehension.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RecordedProposal {
    pub end_cm: u16,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub rationale: String,
}

/// Recorded responses the local replay consumes with no network.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RecordedProposals {
    pub version: u8,
    /// Declared provenance of the responses (fixture, real session…).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub source: String,
    #[serde(default)]
    pub proposals: Vec<RecordedProposal>,
}

/// Editorial-decision request: the note asks to move the locked reveal instant. No patch is emitted and the film stays intact (decision-004's permission decision: if permission is missing, return options and leave the original intact).
#[derive(Clone, Debug, Serialize, JsonSchema)]
pub struct EditorialDecision {
    /// Frame demanded by the note, on the rules' clock.
    pub requested_frame: u32,
    /// Frame locked by the rules, on the same clock.
    pub held_frame: u32,
    pub clock: film::Clock,
    pub target_shot: String,
    pub locked_shots: Vec<String>,
    pub message: String,
}

/// One attempt of the note→options loop, with the engine's verdict.
#[derive(Clone, Debug, Serialize, JsonSchema)]
pub struct NoteAttempt {
    pub n: usize,
    pub end_cm: u16,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub rationale: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub visibility_passed: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reveal_min_pct: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub eligible: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub discard_code: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub discard_detail: Option<String>,
    /// Whether this end had already been tried in an earlier attempt.
    pub repeated: bool,
    /// Whether it improves on the best previous attempt (visibility, reveal, failures).
    pub improved: bool,
    /// Whether independent checking reproduced the eligible candidate.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub check_passed: Option<bool>,
}

/// Presented option, already verified by the independent route.
#[derive(Clone, Debug, Serialize, JsonSchema)]
pub struct NoteOption {
    /// `minimal_change`, `max_visibility_margin` or both if they coincide.
    pub role: String,
    pub end_cm: u16,
    pub check: film::CheckReport,
}

/// Report of transforming a note into bounded alternatives (SAI-020).
#[derive(Clone, Debug, Serialize, JsonSchema)]
pub struct NoteReport {
    pub schema: &'static str,
    pub film: String,
    /// Real revision of the film the proposals are valid over.
    pub base_revision: String,
    pub note: DirectorNote,
    pub target_shot: String,
    pub locked_shots: Vec<String>,
    /// Sole property the search may propose, as in `repair`.
    pub authorized_properties: Vec<&'static str>,
    pub budget: usize,
    /// `options_ready`, `candidate_verified`, `no_options`, `editorial_decision_required`, `repeated_proposal`, `budget_exhausted` or `no_eligible_proposal`.
    /// `editorial_decision_required`, `repeated_proposal`,
    /// `budget_exhausted` o `no_eligible_proposal`.
    pub outcome: &'static str,
    /// Readable explanation of the result, including the reason when there are no options: what was tried and why each thing was discarded.
    pub outcome_detail: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub editorial_decision: Option<EditorialDecision>,
    /// State of the underlying `repair` search, if it ran.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub repair_status: Option<&'static str>,
    /// Assembly instants queried from the agent side: the first failure, both sides of the incoming cut and the demanded instant inside the target shot. The engine evaluates the full assembly in `repair` and `check-film`; the query stays bounded to this.
    /// inside the target shot. The engine evaluates the full assembly
    pub consulted_instants: Vec<u32>,
    pub attempts: Vec<NoteAttempt>,
    pub options: Vec<NoteOption>,
    /// Shots kept as is: the note never writes the film.
    pub preserved_shots: Vec<String>,
}

impl NoteReport {
    fn passed(&self) -> bool {
        matches!(self.outcome, "options_ready" | "candidate_verified")
    }
}

/// Separates `--recorded` / `--recorded=FILE` and `--budget` / `--budget=N` from `note`'s positionals, like `--store` in takes. Without `--recorded` there are no external proposals to replay: the search is limited to verified `repair` options.
/// Result of separating `note`'s options: recorded responses, budget and positionals (film, note).
type NoteFlags = (Option<PathBuf>, Option<usize>, Vec<String>);

fn split_note_flags(args: &[String]) -> Result<NoteFlags, Box<dyn Error>> {
    let mut recorded: Option<PathBuf> = None;
    let mut budget: Option<usize> = None;
    let mut positional: Vec<String> = Vec::new();
    let mut i = 0;
    while i < args.len() {
        let arg = &args[i];
        let inline = |prefix: &str| arg.strip_prefix(prefix).filter(|v| !v.is_empty());
        if arg == "--recorded" || arg.starts_with("--recorded=") {
            if recorded.is_some() {
                return Err("Option --recorded may only appear once".into());
            }
            if arg == "--recorded" {
                i += 1;
                let value = args
                    .get(i)
                    .ok_or("Falta el fichero de respuestas en --recorded")?;
                recorded = Some(PathBuf::from(value));
            } else {
                let value = inline("--recorded=")
                    .ok_or("Falta el fichero de respuestas en --recorded=FICHERO")?;
                recorded = Some(PathBuf::from(value));
            }
        } else if arg == "--budget" || arg.starts_with("--budget=") {
            if budget.is_some() {
                return Err("Option --budget may only appear once".into());
            }
            let value: String = if arg == "--budget" {
                i += 1;
                args.get(i)
                    .ok_or("Missing the attempt count in --budget")?
                    .clone()
            } else {
                inline("--budget=")
                    .ok_or("Missing the attempt count in --budget=N")?
                    .to_string()
            };
            budget = Some(
                value
                    .parse::<usize>()
                    .map_err(|_| format!("--budget debe ser un entero positivo, no `{value}`"))?,
            );
        } else {
            positional.push(arg.clone());
        }
        i += 1;
    }
    Ok((recorded, budget, positional))
}

/// Flags of the `glb` command (SAI-026/027), already separated from positionals. `--at`/`--clip` ask for the posed measure (SAI-027): they do not change behavior without `--at`, which stays SAI-026's rest measure.
struct GlbFlags {
    view: scene::SubjectView,
    /// Pose instant in seconds; without `--at` there is no sampling.
    at: Option<f32>,
    /// Explicitly requested clip; without `--clip` [`resolve_glb_clip`] resolves it.
    /// [`resolve_glb_clip`].
    clip: Option<usize>,
    positional: Vec<String>,
}

/// Separates `--view`/`--vista` / `--view=detailed|simplified`/`--vista=detallada|simplificada`, `--at` / `--at=SECONDS` and `--clip` / `--clip=N` from `glb`'s positionals (SAI-026). Without the option the view is detailed: it is a GLB subject's natural view (measures the declared resource, not its fallback box); simplified recovers the box without reading the `.glb`. A box subject measures equally in both.
/// `glb` (SAI-026). Without the option the view is detailed: it is
/// `.glb`. Un sujeto caja mide igual en ambas.
///
/// SAI-027: `--at` samples the articulated pose and requires the detailed view (`--view=simplified` with `--at` is rejected, never mixed silently); `--clip` only takes effect with `--at`. The instant must be finite and non-negative.
/// instante debe ser finito y no negativo.
fn split_glb_flags(args: &[String]) -> Result<GlbFlags, Box<dyn Error>> {
    let mut flags = GlbFlags {
        view: scene::SubjectView::Detailed,
        at: None,
        clip: None,
        positional: Vec::new(),
    };
    let mut view_seen = false;
    let mut i = 0;
    while i < args.len() {
        let arg = &args[i];
        // Value of a valued flag: `--name=VALUE` or the next argument. Empty or absent is a usage error.
        let mut take_value = |name: &str| -> Result<String, Box<dyn Error>> {
            if let Some(value) = arg.strip_prefix(&format!("{name}=")) {
                if value.is_empty() {
                    return Err(format!("Falta el valor en {name}=VALOR").into());
                }
                return Ok(value.to_string());
            }
            i += 1;
            args.get(i)
                .cloned()
                .ok_or_else(|| format!("Falta el valor de {name}").into())
        };
        match arg.as_str() {
            _ if arg == "--vista" || arg.starts_with("--vista=") => {
                if view_seen {
                    return Err("Option --vista may only appear once".into());
                }
                view_seen = true;
                let value = take_value("--vista")?;
                flags.view = match value.as_str() {
                    "detallada" | "detailed" => scene::SubjectView::Detailed,
                    "simplificada" | "simplified" => scene::SubjectView::Simplified,
                    _ => {
                        return Err(format!(
                            "--vista debe ser detallada o simplificada, no `{value}`"
                        )
                        .into());
                    }
                };
            }
            _ if arg == "--at" || arg.starts_with("--at=") => {
                if flags.at.is_some() {
                    return Err("Option --at may only appear once".into());
                }
                let value = take_value("--at")?;
                let seconds: f32 = value
                    .parse()
                    .map_err(|_| format!("--at must be a number of seconds, not `{value}`"))?;
                if !seconds.is_finite() || seconds < 0.0 {
                    return Err(format!(
                        "--at debe ser un instante finito no negativo, no `{value}`"
                    )
                    .into());
                }
                flags.at = Some(seconds);
            }
            _ if arg == "--clip" || arg.starts_with("--clip=") => {
                if flags.clip.is_some() {
                    return Err("Option --clip may only appear once".into());
                }
                let value = take_value("--clip")?;
                flags.clip = Some(value.parse::<usize>().map_err(|_| {
                    format!("--clip must be a non-negative integer index, not `{value}`")
                })?);
            }
            _ if arg.starts_with("--") => {
                return Err(format!("Unrecognized option: {arg}. Try saiakera help").into());
            }
            _ => flags.positional.push(arg.clone()),
        }
        i += 1;
    }
    if flags.clip.is_some() && flags.at.is_none() {
        return Err(
            "--clip solo tiene efecto con --at; sin --at el comando mide en reposo como hasta ahora"
                .into(),
        );
    }
    if flags.at.is_some() && flags.view == scene::SubjectView::Simplified {
        return Err(
            "--vista=simplificada no muestrea pose; pide --vista=detallada (o sin --vista) con --at"
                .into(),
        );
    }
    Ok(flags)
}

/// Clip sampled without explicit `--clip` (SAI-027): at `t == 0` rest (`None`, the only instant a clipless resource certifies); at `t > 0` the first declared clip (index 0). If the resource declares no clips, [`scene::glb::GlbGeometry::pose_at`] names it as error; if several, the default is always the first and `--clip=N` chooses another.
fn resolve_glb_clip(time: f32, clip: Option<usize>) -> Option<usize> {
    match clip {
        Some(explicito) => Some(explicito),
        None => {
            if time == 0.0 {
                None
            } else {
                Some(0)
            }
        }
    }
}

/// Reads a subject declaration and validates it (SAI-026). A read or contract rejection names no resource: the declaration is not yet a subject to talk about.
fn read_subject_declaration(declaration: &Path) -> Result<scene::Subject, Box<dyn Error>> {
    let bytes = read_bytes(declaration)?;
    let subject: scene::Subject = serde_json::from_slice(&bytes).map_err(|e| {
        InputError::with_path(
            INVALID_INPUT,
            format!("The subject declaration does not meet the contract: {e}"),
            declaration.display().to_string(),
        )
    })?;
    subject.validate()?;
    Ok(subject)
}

/// Reads the bytes of the `.glb` declared by a GLB subject. The declared path resolves RELATIVE to the declaration file's directory (an absolute path is used as is). Only called with a GLB subject: a read failure is a `GlbError` naming the subject.
/// declaration (an absolute path is used as is). Only called
fn read_glb_resource(
    subject: &scene::Subject,
    declaration: &Path,
) -> Result<Vec<u8>, Box<dyn Error>> {
    let path = match &subject.shape {
        scene::SubjectShape::Glb { path, .. } => path,
        scene::SubjectShape::Box { .. } => {
            unreachable!("read_glb_resource solo se llama con un sujeto GLB")
        }
    };
    let declared = Path::new(path);
    let resolved = if declared.is_absolute() {
        declared.to_path_buf()
    } else {
        match declaration.parent() {
            Some(dir) => dir.join(declared),
            None => declared.to_path_buf(),
        }
    };
    // SAI-039 AC1: the resource is read bounded to the GLB importer's own byte budget, before parsing anything; the excess is named with the existing budget code.
    // // names it with the existing budget code.
    let max_bytes = scene::glb::GlbBudget::default().max_bytes as u64;
    match read_bytes_bounded(&resolved, max_bytes) {
        Ok(bytes) => Ok(bytes),
        Err(e) if e.code == INPUT_TOO_LARGE => Err(scene::glb::GlbError::new(
            subject.id.clone(),
            scene::glb::GLB_OVER_BUDGET,
            format!(
                "el recurso local {} supera el presupuesto de {max_bytes} bytes",
                resolved.display()
            ),
        )
        .into()),
        Err(e) => Err(scene::glb::GlbError::new(
            subject.id.clone(),
            scene::glb::GLB_IO,
            format!(
                "no se puede leer el recurso local {} (declarado {path:?} junto a {}): {}",
                resolved.display(),
                declaration.display(),
                e.message
            ),
        )
        .into()),
    }
}

/// Reads a subject declaration, validates it and measures it in the requested view (SAI-026). The declared `.glb` path resolves RELATIVE to the declaration file's directory (an absolute path is used as is); in the simplified view the resource's disk is not touched. Any rejection is a located `GlbError` naming the subject and producing no measure.
/// RELATIVE to the declaration file's directory (an absolute path
fn run_glb(
    declaration: &Path,
    view: scene::SubjectView,
) -> Result<scene::SubjectMeasure, Box<dyn Error>> {
    let subject = read_subject_declaration(declaration)?;
    if view == scene::SubjectView::Simplified {
        return Ok(subject.measure(scene::SubjectView::Simplified)?);
    }
    match &subject.shape {
        scene::SubjectShape::Box { .. } => Ok(subject.measure(scene::SubjectView::Detailed)?),
        scene::SubjectShape::Glb { .. } => {
            let glb_bytes = read_glb_resource(&subject, declaration)?;
            // `measure_with_glb` keeps the declared path in the resource and in the hash: the measure depends on content and declared name, not on the machine path.
            // // and of the declared name, not of the machine path.
            Ok(subject.measure_with_glb(&glb_bytes, &scene::glb::GlbBudget::default())?)
        }
    }
}

/// Reads a GLB subject declaration, validates it and measures its articulated pose at the requested instant (SAI-027). The clip is resolved by [`resolve_glb_clip`] unless explicitly requested. Any sampling rejection (unsupported channel, clipless instant, nonexistent index, corrupt or absent resource) is the API's located `GlbError` and produces no measure: the caller emits nothing to stdout in that case.
/// [`resolve_glb_clip`] unless explicitly requested. Any
/// nonexistent index, corrupt or absent resource) is the located `GlbError`
/// emite nada por stdout en ese caso.
fn run_glb_at(
    declaration: &Path,
    time: f32,
    clip: Option<usize>,
) -> Result<scene::glb::PosedSubjectMeasure, Box<dyn Error>> {
    let subject = read_subject_declaration(declaration)?;
    let resolved = resolve_glb_clip(time, clip);
    let budget = scene::glb::GlbBudget::default();
    match &subject.shape {
        // The API answers `subject_invalid` without touching bytes: a box subject has no resource to sample.
        scene::SubjectShape::Box { .. } => {
            match subject.measure_with_glb_at_time(&[], &budget, resolved, time) {
                Ok(_) => Err(scene::glb::GlbError::new(
                    subject.id.clone(),
                    scene::glb::SUBJECT_INVALID,
                    "measure_with_glb_at_time sobre un sujeto caja: sobran los bytes del recurso",
                )
                .into()),
                Err(e) => Err(e.into()),
            }
        }
        scene::SubjectShape::Glb { .. } => {
            let glb_bytes = read_glb_resource(&subject, declaration)?;
            Ok(subject.measure_with_glb_at_time(&glb_bytes, &budget, resolved, time)?)
        }
    }
}

/// JSON shape of the posed measure `glb --at` publishes to stdout (SAI-027): the subject measure plus the sampled clip and instant, the marker (last joint of the first skin, or null if the resource has no skin) and all joint positions, all in the subject's world.
fn glb_pose_json(posed: &scene::glb::PosedSubjectMeasure) -> serde_json::Value {
    json!({
        "measure": posed.measure,
        "clip": posed.clip,
        "time": posed.time,
        "marker": posed.marker.map(|p| p.to_array()),
        "joint_positions": posed
            .joint_positions
            .iter()
            .map(|p| p.to_array())
            .collect::<Vec<[f32; 3]>>(),
    })
}

/// Default cut of the `blind` command (SAI-017): El paso's F576 boundary (last included frame, F575). Another rehearsal requires an explicit aligned `--cut`; a misaligned cut is rejected by the API (`cut_not_aligned`).
const BLIND_DEFAULT_CUT: u32 = 576;

/// Formats seconds since Unix epoch as UTC ISO-8601 instant `YYYY-MM-DDTHH:MM:SSZ`, fixed width: lexical comparison of these texts is chronological comparison, which is what the blind protocol needs (saved ≤ delivered).
/// ISO-8601 `AAAA-MM-DDTHH:MM:SSZ`, de ancho fijo: the comparison
/// lexical comparison of these texts is chronological comparison, which is
fn format_utc_instant(segundos: u64) -> String {
    let dias = (segundos / 86_400) as i64;
    let resto = segundos % 86_400;
    let (hora, minuto, segundo) = (resto / 3600, (resto % 3600) / 60, resto % 60);
    // Civil from days (Hinnant's algorithm, epoch 1970-01-01).
    let z = dias + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let anio_en_era = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let dia = doy - (153 * mp + 2) / 5 + 1;
    let mes = if mp < 10 { mp + 3 } else { mp - 9 };
    let anio = if mes <= 2 {
        anio_en_era + 1
    } else {
        anio_en_era
    };
    format!("{anio:04}-{mes:02}-{dia:02}T{hora:02}:{minuto:02}:{segundo:02}Z")
}

/// Real UTC time for the clock the CLI injects into the blind API. The `blind` module never reads the system clock: this is the only point where the wall becomes a comparable text.
fn now_utc_iso8601() -> String {
    let segundos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    format_utc_instant(segundos)
}

/// Flags of the `blind` command (SAI-017), already separated from positionals. The first positional is the suboperation (`build`, `rest`, `response`, `deliver`, `compare`); `--validate` carries its own directory and admits neither suboperation nor other flags, as in `package`.
/// (`build`, `resto`, `respuesta`, `entregar`, `compare`);
/// suboperation nor other flags, as in `package`.
struct BlindFlags {
    cut: Option<u32>,
    view: Option<render::AppearanceView>,
    instant: Option<String>,
    provenance_kind: Option<String>,
    provenance_desc: Option<String>,
    validate: Option<PathBuf>,
    positional: Vec<String>,
}

fn split_blind(args: &[String]) -> Result<BlindFlags, Box<dyn Error>> {
    let mut flags = BlindFlags {
        cut: None,
        view: None,
        instant: None,
        provenance_kind: None,
        provenance_desc: None,
        validate: None,
        positional: Vec::new(),
    };
    let mut i = 0;
    while i < args.len() {
        let arg = &args[i];
        let mut take_value = |name: &str| -> Result<String, Box<dyn Error>> {
            if let Some(value) = arg.strip_prefix(&format!("{name}=")) {
                if value.is_empty() {
                    return Err(format!("Falta el valor en {name}=VALOR").into());
                }
                return Ok(value.to_string());
            }
            i += 1;
            args.get(i)
                .cloned()
                .ok_or_else(|| format!("Falta el valor de {name}").into())
        };
        match arg.as_str() {
            _ if arg == "--corte" || arg.starts_with("--corte=") => {
                if flags.cut.is_some() {
                    return Err("Option --corte may only appear once".into());
                }
                let valor = take_value("--corte")?;
                flags.cut =
                    Some(valor.parse::<u32>().map_err(|_| {
                        format!("--corte debe ser un fotograma entero, no `{valor}`")
                    })?);
            }
            _ if arg == "--vista" || arg.starts_with("--vista=") => {
                if flags.view.is_some() {
                    return Err("Option --vista may only appear once".into());
                }
                let valor = take_value("--vista")?;
                flags.view = Some(match valor.as_str() {
                    "neutra" => render::AppearanceView::Neutral,
                    "noche-azul" => render::AppearanceView::BlueNight,
                    "wet-night" => render::AppearanceView::WetNight,
                    _ => {
                        return Err(format!(
                            "--vista debe ser neutra, noche-azul o wet-night, no `{valor}`"
                        )
                        .into());
                    }
                });
            }
            _ if arg == "--instante" || arg.starts_with("--instante=") => {
                if flags.instant.is_some() {
                    return Err("Option --instante may only appear once".into());
                }
                flags.instant = Some(take_value("--instante")?);
            }
            _ if arg == "--procedencia-kind" || arg.starts_with("--procedencia-kind=") => {
                if flags.provenance_kind.is_some() {
                    return Err("Option --procedencia-kind may only appear once".into());
                }
                flags.provenance_kind = Some(take_value("--procedencia-kind")?);
            }
            _ if arg == "--procedencia-desc" || arg.starts_with("--procedencia-desc=") => {
                if flags.provenance_desc.is_some() {
                    return Err("Option --procedencia-desc may only appear once".into());
                }
                flags.provenance_desc = Some(take_value("--procedencia-desc")?);
            }
            _ if arg == "--validate" || arg.starts_with("--validate=") => {
                if flags.validate.is_some() {
                    return Err("Option --validate may only appear once".into());
                }
                flags.validate = Some(PathBuf::from(take_value("--validate")?));
            }
            _ if arg.starts_with("--") => {
                return Err(format!("Unrecognized option: {arg}. Try saiakera help").into());
            }
            _ => flags.positional.push(arg.clone()),
        }
        i += 1;
    }
    Ok(flags)
}

/// Declared provenance of a blind record. By default nobody declares themselves human silently: kind is `sintetico` (synthetic) and the description says so; `humano` (human) only enters if the operator passes it explicitly with `--provenance-kind=humano`. The API validates kind and label (`invalid_provenance`).
/// description says so; `humano` only enters if the operator passes
/// it explicitly with `--provenance-kind=humano`. The API validates
/// clase y etiqueta (`invalid_provenance`).
fn blind_provenance(flags: &BlindFlags) -> modules::blind::Provenance {
    let kind = flags
        .provenance_kind
        .clone()
        .unwrap_or_else(|| "sintetico".to_string());
    let description = flags.provenance_desc.clone().unwrap_or_else(|| {
        if kind == "humano" {
            "humano declarado por el operador via CLI ciego".to_string()
        } else {
            "sintetico por defecto de la CLI ciego (demo)".to_string()
        }
    });
    modules::blind::Provenance { kind, description }
}

/// Encoding appearance of the blind package: the usual effects-free neutral, or modules' default blue night (seed 0, instant 0, fog 0.35, simplified water).
/// (semilla 0, instante 0, niebla 0.35, agua simplificada).
fn blind_appearance(flags: &BlindFlags) -> Result<render::Appearance, Box<dyn Error>> {
    let apariencia = match flags.view {
        Some(render::AppearanceView::BlueNight) => render::Appearance::night(0, 0.0, 0.35),
        // Wet night (SAI-170): the descriptor's portable form
        // at the blind defaults (seed 0, instant 0, fog 0.55).
        Some(render::AppearanceView::WetNight) => render::Appearance::wet_night(0, 0.0, 0.55),
        _ => render::Appearance::no_effects(),
    };
    apariencia.validate()?;
    Ok(apariencia)
}

/// Reads the rehearsal document of `build`/`rest`; its contract is validated by the API at build (`invalid_scene` and kin).
fn load_rehearsal(ruta: &str) -> Result<modules::rehearsal::Rehearsal, Box<dyn Error>> {
    let bytes = read_bytes(Path::new(ruta))?;
    let ensayo: modules::rehearsal::Rehearsal = serde_json::from_slice(&bytes).map_err(|e| {
        InputError::with_path(
            INVALID_INPUT,
            format!("El ensayo {ruta} no cumple el contrato: {e}"),
            ruta.to_string(),
        )
    })?;
    Ok(ensayo)
}

/// Reads the free text of `response`/`compare` from a file.
fn read_blind_text(ruta: &str, que: &str) -> Result<String, Box<dyn Error>> {
    let bytes = read_bytes(Path::new(ruta))?;
    let text = String::from_utf8(bytes).map_err(|e| {
        InputError::with_path(
            INVALID_INPUT,
            format!("{que} {ruta} no es texto UTF-8: {e}"),
            ruta.to_string(),
        )
    })?;
    Ok(text)
}

fn clock_name(clock: film::Clock) -> &'static str {
    match clock {
        film::Clock::World => "world",
        film::Clock::Montage => "montage",
    }
}

/// Instant demanded by the note in assembly frames, if it falls inside the target shot under the rules' clock.
fn required_montage_frame(
    target: &film::Shot,
    rules: &film::FilmRules,
    required: u32,
) -> Option<u32> {
    match rules.clock {
        film::Clock::World => {
            let frames = target.end - target.start;
            (target.world_origin..target.world_origin + frames)
                .contains(&required)
                .then(|| target.start + (required - target.world_origin))
        }
        film::Clock::Montage => (target.start..target.end)
            .contains(&required)
            .then_some(required),
    }
}

/// Does the note demand moving the locked reveal instant? Only the target shot's camera is authorized property: moving `show_from` is an editorial decision, never a correction.
fn editorial_decision(note: &DirectorNote, rules: &film::FilmRules) -> Option<EditorialDecision> {
    if note.required_reveal_frame == rules.show_from {
        return None;
    }
    Some(EditorialDecision {
        requested_frame: note.required_reveal_frame,
        held_frame: rules.show_from,
        clock: rules.clock,
        target_shot: note.target_shot.clone(),
        locked_shots: note.locked_shots.clone(),
        message: format!(
            "the note demands revealing at {} ({}) but the rules lock the reveal at {} ({}); \
             moving that instant requires an editorial decision and no patch is emitted",
            note.required_reveal_frame,
            clock_name(rules.clock),
            rules.show_from,
            clock_name(rules.clock),
        ),
    })
}

/// Improvement key between attempts: visibility first, then minimum reveal and, at the end, fewer failed frames.
fn improvement_key(c: &film::RepairCandidate) -> (bool, i64, i64) {
    (
        c.visibility_passed.unwrap_or(false),
        (c.reveal_min_pct.unwrap_or(-1.0) * 1000.0) as i64,
        -i64::from(c.failed_frames.unwrap_or(u32::MAX)),
    )
}

/// Verifies an eligible candidate by `check-film`'s independent route, building its expected patch from the search.
fn verify_candidate(
    f: &film::Film,
    repair: &film::RepairReport,
    candidate: &film::RepairCandidate,
    authorized_ends_cm: &[u16],
    ctx: &OperationContext,
) -> Result<film::CheckReport, Box<dyn Error>> {
    let patch = film::FilmPatch::SetCameraEnd {
        shot: repair.target_shot.clone(),
        base_revision: repair.base_revision.clone(),
        end_cm: candidate.end_cm,
        expected: film::ExpectedMeasures {
            visibility_passed: true,
            failed_frames: candidate
                .failed_frames
                .ok_or("candidata elegible sin recuento de fallos")?,
            reveal_min_pct: candidate
                .reveal_min_pct
                .ok_or("eligible candidate with no measured reveal")?,
            hidden_max_pct: candidate
                .hidden_max_pct
                .ok_or("candidata elegible sin ventana oculta medida")?,
            continuity_verdict: candidate.continuity_verdict.clone(),
            continuity_certified: candidate.continuity_certified,
        },
    };
    Ok(f.check_film_patch_with_ctx(&patch, &repair.target_shot, authorized_ends_cm, ctx)?)
}

/// Transforms a note into data, checks its permissions and orchestrates existing capabilities (`repair` and `check-film`) without ever writing the film. With recorded responses it consumes a local file's proposals one by one, within budget; it invokes no agent nor network.
/// never the film. With recorded responses it consumes
/// no invoca agente ni red alguna.
fn run_note(
    pelicula: &str,
    nota_path: &str,
    recorded_path: Option<&std::path::Path>,
    budget_override: Option<usize>,
) -> Result<NoteReport, Box<dyn Error>> {
    // SAI-048: one shared context for the whole note operation —
    // its repair and every verification charge against it.
    let ctx = operation_ctx();
    let f = film::load(pelicula)?;
    let note: DirectorNote =
        serde_json::from_slice(&read_bytes(Path::new(nota_path))?).map_err(|e| {
            InputError::with_path(
                INVALID_INPUT,
                format!("La nota no cumple el contrato: {e}"),
                nota_path.to_string(),
            )
        })?;
    if note.version != 1 {
        return Err("La nota debe declarar version 1".into());
    }
    let target_idx = f
        .shots
        .iter()
        .position(|s| s.id == note.target_shot)
        .ok_or_else(|| {
            format!(
                "$.target_shot: shot {} does not exist in the film",
                note.target_shot
            )
        })?;
    let mut locked_sorted = note.locked_shots.clone();
    locked_sorted.sort();
    locked_sorted.dedup();
    if locked_sorted.len() != note.locked_shots.len() {
        return Err("$.locked_shots: hay planos bloqueados repetidos".into());
    }
    for locked in &note.locked_shots {
        if locked == &note.target_shot {
            return Err(format!(
                "$.locked_shots: el plano destino {locked} no puede estar bloqueado"
            )
            .into());
        }
        if !f.shots.iter().any(|s| s.id == *locked) {
            return Err(format!("$.locked_shots: shot {locked} does not exist in the film").into());
        }
    }
    if note.candidate_ends_cm.is_empty() || note.candidate_ends_cm.len() > 24 {
        return Err("Between 1 and 24 authorized camera ends".into());
    }
    if note.candidate_ends_cm.iter().any(|&v| v > 900) {
        return Err("Authorized ends are in a 0 to 900 cm lane".into());
    }
    let budget = budget_override.unwrap_or(note.max_attempts);
    if !(1..=24).contains(&budget) {
        return Err(
            format!("El presupuesto de intentos debe estar entre 1 y 24, no {budget}").into(),
        );
    }
    let base_revision = f.revision();
    let preserved_shots: Vec<String> = f.shots.iter().map(|s| s.id.to_string()).collect();
    let target = &f.shots[target_idx];
    let cut_instants: Vec<u32> = if target_idx > 0 {
        vec![target.start - 1, target.start]
    } else {
        Vec::new()
    };
    let mut report = NoteReport {
        schema: "saiakera.note.v1",
        film: f.film.to_string(),
        base_revision,
        note: note.clone(),
        target_shot: note.target_shot.clone(),
        locked_shots: note.locked_shots.clone(),
        authorized_properties: vec![film::AUTHORIZED_PROPERTY],
        budget,
        outcome: "",
        outcome_detail: String::new(),
        editorial_decision: None,
        repair_status: None,
        consulted_instants: cut_instants.clone(),
        attempts: Vec::new(),
        options: Vec::new(),
        preserved_shots,
    };
    let Some(rules) = &f.rules else {
        report.outcome = "no_options";
        report.outcome_detail =
            "sin reglas declaradas: no hay evidencia de visibilidad para verificar ninguna \
             candidata; se conservan todos los planos"
                .to_string();
        return Ok(report);
    };
    if let Some(clock) = note.clock
        && clock != rules.clock
    {
        return Err(format!(
            "La nota expresa el instante en el reloj {} pero las reglas usan {}; \
             no se convierte en silencio",
            clock_name(clock),
            clock_name(rules.clock),
        )
        .into());
    }
    if let Some(decision) = editorial_decision(&note, rules) {
        let mut consulted = cut_instants.clone();
        if let Some(m) = required_montage_frame(target, rules, note.required_reveal_frame) {
            consulted.push(m);
        }
        consulted.sort();
        consulted.dedup();
        report.consulted_instants = consulted;
        report.outcome_detail = decision.message.clone();
        report.editorial_decision = Some(decision);
        report.outcome = "editorial_decision_required";
        return Ok(report);
    }
    let repair = f.repair_with_ctx(&note.target_shot, &note.candidate_ends_cm, &ctx)?;
    report.repair_status = Some(repair.status);
    let mut consulted = cut_instants.clone();
    if let Some(m) = repair.diagnosis.montage_frame {
        consulted.push(m);
    }
    if let Some(m) = required_montage_frame(target, rules, note.required_reveal_frame) {
        consulted.push(m);
    }
    consulted.sort();
    consulted.dedup();
    report.consulted_instants = consulted;
    let current = target.camera_end_cm;
    let eligible: Vec<&film::RepairCandidate> =
        repair.candidates.iter().filter(|c| c.eligible).collect();
    // At most two options, verified: the one that changes the declared end least and the one with the greatest visibility margin (greatest margin in frames, which `repair` does not measure).
    let minimal = eligible
        .iter()
        .min_by_key(|c| (c.end_cm.abs_diff(current), c.end_cm));
    let max_margin = eligible.iter().max_by(|a, b| {
        a.reveal_min_pct
            .unwrap_or(-1.0)
            .total_cmp(&b.reveal_min_pct.unwrap_or(-1.0))
            .then_with(|| a.end_cm.abs_diff(current).cmp(&b.end_cm.abs_diff(current)))
            .then_with(|| a.end_cm.cmp(&b.end_cm))
    });
    let mut chosen: Vec<(&'static str, &film::RepairCandidate)> = Vec::new();
    match (minimal, max_margin) {
        (Some(min_c), Some(max_c)) if min_c.end_cm == max_c.end_cm => {
            chosen.push(("minimal_change_and_max_visibility_margin", min_c));
        }
        (Some(min_c), Some(max_c)) => {
            chosen.push(("minimal_change", min_c));
            chosen.push(("max_visibility_margin", max_c));
        }
        _ => {}
    }
    for (role, candidate) in chosen {
        let check = verify_candidate(&f, &repair, candidate, &note.candidate_ends_cm, &ctx)?;
        report.options.push(NoteOption {
            role: role.to_string(),
            end_cm: candidate.end_cm,
            check,
        });
    }
    if let Some(path) = recorded_path {
        let recorded: RecordedProposals =
            serde_json::from_slice(&read_bytes(path)?).map_err(|e| {
                InputError::with_path(
                    INVALID_INPUT,
                    format!("Las respuestas registradas no cumplen el contrato: {e}"),
                    path.display().to_string(),
                )
            })?;
        if recorded.version != 1 {
            return Err("Las respuestas registradas deben declarar version 1".into());
        }
        if recorded.proposals.is_empty() {
            return Err("Las respuestas registradas no contienen propuestas".into());
        }
        let mut seen: BTreeSet<u16> = BTreeSet::new();
        let mut best: Option<(bool, i64, i64)> = None;
        let mut outcome: Option<(&'static str, String)> = None;
        for (idx, proposal) in recorded.proposals.iter().take(budget).enumerate() {
            let repeated = !seen.insert(proposal.end_cm);
            let candidate = repair
                .candidates
                .iter()
                .find(|c| c.end_cm == proposal.end_cm);
            let key = candidate.map(improvement_key);
            let improved = match (candidate, best) {
                (Some(_), None) => true,
                (Some(_), Some(b)) => key.is_some_and(|k| k > b),
                (None, _) => false,
            };
            if improved {
                best = key;
            }
            let mut attempt = NoteAttempt {
                n: idx + 1,
                end_cm: proposal.end_cm,
                rationale: proposal.rationale.clone(),
                visibility_passed: candidate.and_then(|c| c.visibility_passed),
                reveal_min_pct: candidate.and_then(|c| c.reveal_min_pct),
                eligible: candidate.map(|c| c.eligible),
                discard_code: match candidate {
                    Some(c) => c.discard_code.map(str::to_string),
                    None => Some("end_not_authorized".to_string()),
                },
                discard_detail: match candidate {
                    Some(c) => c.discard_detail.clone(),
                    None => Some(format!(
                        "end {} cm is not among those authorized by the note",
                        proposal.end_cm
                    )),
                },
                repeated,
                improved,
                check_passed: None,
            };
            if repeated {
                report.attempts.push(attempt);
                outcome = Some((
                    "repeated_proposal",
                    format!(
                        "the {} cm proposal repeats an end already tried on the same \
                         revision, with no new information; the loop stops at attempt {} \
                         and the original is kept",
                        proposal.end_cm,
                        idx + 1
                    ),
                ));
                break;
            }
            if let Some(c) = candidate.filter(|c| c.eligible) {
                let check = verify_candidate(&f, &repair, c, &note.candidate_ends_cm, &ctx)?;
                attempt.check_passed = Some(check.passed);
                let passed = check.passed;
                report.attempts.push(attempt);
                outcome = Some(if passed {
                    (
                        "candidate_verified",
                        format!(
                            "la propuesta registrada de {} cm se reproduce en check-film \
                             (medidas, visibilidad y corte certificado)",
                            proposal.end_cm
                        ),
                    )
                } else {
                    (
                        "no_eligible_proposal",
                        format!(
                            "la propuesta elegible de {} cm no reprodujo las medidas \
                             esperadas en check-film",
                            proposal.end_cm
                        ),
                    )
                });
                break;
            }
            report.attempts.push(attempt);
        }
        let (outcome_name, detail) = match outcome {
            Some(o) => o,
            None if report.attempts.len() >= budget => (
                "budget_exhausted",
                format!(
                    "budget of {budget} attempts exhausted with no verified candidate; \
                     the search is deterministic over the revision and insisting further \
                     adds no new information"
                ),
            ),
            None => (
                "no_eligible_proposal",
                format!(
                    "las respuestas registradas se agotaron tras {} intento(s) sin \
                     candidata verificada",
                    report.attempts.len()
                ),
            ),
        };
        report.outcome = outcome_name;
        report.outcome_detail = detail;
        return Ok(report);
    }
    let verified = !report.options.is_empty() && report.options.iter().all(|o| o.check.passed);
    if verified {
        report.outcome = "options_ready";
        report.outcome_detail = format!(
            "{} option(s) verified with check-film over revision {}; the film \
             is not written",
            report.options.len(),
            report.base_revision
        );
    } else if report.options.is_empty() {
        let discards: Vec<String> = repair
            .candidates
            .iter()
            .filter_map(|c| {
                c.discard_code
                    .map(|code| format!("{} cm: {code}", c.end_cm))
            })
            .collect();
        report.outcome = "no_options";
        report.outcome_detail = format!(
            "no authorized candidate meets both the reveal at {} and the certified \
             cut ({})",
            note.required_reveal_frame,
            discards.join("; ")
        );
    } else {
        report.outcome = "no_options";
        report.outcome_detail = "the search options were not reproduced by check-film".to_string();
    }
    Ok(report)
}

fn split_style(args: &[String]) -> Result<(Option<u32>, Vec<String>), Box<dyn Error>> {
    let mut cut: Option<u32> = None;
    let mut positional: Vec<String> = Vec::new();
    let mut i = 0;
    while i < args.len() {
        let arg = &args[i];
        if arg == "--corte" || arg.starts_with("--corte=") {
            if cut.is_some() {
                return Err("Option --corte may only appear once".into());
            }
            let valor: String = if arg == "--corte" {
                i += 1;
                args.get(i).ok_or("Falta el valor en --corte=N")?.clone()
            } else {
                let valor = arg.strip_prefix("--corte=").unwrap_or("");
                if valor.is_empty() {
                    return Err("Falta el valor en --corte=N".into());
                }
                valor.to_string()
            };
            cut = Some(
                valor
                    .parse::<u32>()
                    .map_err(|_| format!("--corte debe ser un fotograma entero, no `{valor}`"))?,
            );
        } else if arg.starts_with("--") {
            return Err(format!("Unrecognized option: {arg}. Try saiakera help").into());
        } else {
            positional.push(arg.clone());
        }
        i += 1;
    }
    Ok((cut, positional))
}

/// `peticion` (SAI-031). Without the option the CLI's real UTC date rules;
/// the preparation API never reads the system clock.
fn split_request(args: &[String]) -> Result<(Option<String>, Vec<String>), Box<dyn Error>> {
    let mut date: Option<String> = None;
    let mut positional: Vec<String> = Vec::new();
    let mut i = 0;
    while i < args.len() {
        let arg = &args[i];
        if arg == "--fecha" || arg.starts_with("--fecha=") {
            if date.is_some() {
                return Err("Option --fecha may only appear once".into());
            }
            let valor: String = if arg == "--fecha" {
                i += 1;
                args.get(i)
                    .ok_or("Falta el valor en --fecha=AAAA-MM-DD")?
                    .clone()
            } else {
                let valor = arg.strip_prefix("--fecha=").unwrap_or("");
                if valor.is_empty() {
                    return Err("Falta el valor en --fecha=AAAA-MM-DD".into());
                }
                valor.to_string()
            };
            date = Some(valor);
        } else if arg.starts_with("--") {
            return Err(format!("Unrecognized option: {arg}. Try saiakera help").into());
        } else {
            positional.push(arg.clone());
        }
        i += 1;
    }
    Ok((date, positional))
}

/// real UTC date of the CLI; the comparison API never reads the clock.
type BudgetSplit = (Option<String>, bool, Vec<String>);

fn split_budget(args: &[String]) -> Result<BudgetSplit, Box<dyn Error>> {
    let mut date: Option<String> = None;
    let mut simulada = false;
    let mut positional: Vec<String> = Vec::new();
    let mut i = 0;
    while i < args.len() {
        let arg = &args[i];
        if arg == "--simulada" {
            if simulada {
                return Err("Option --simulada may only appear once".into());
            }
            simulada = true;
        } else if arg == "--fecha" || arg.starts_with("--fecha=") {
            if date.is_some() {
                return Err("Option --fecha may only appear once".into());
            }
            let valor: String = if arg == "--fecha" {
                i += 1;
                args.get(i)
                    .ok_or("Falta el valor en --fecha=AAAA-MM-DD")?
                    .clone()
            } else {
                let valor = arg.strip_prefix("--fecha=").unwrap_or("");
                if valor.is_empty() {
                    return Err("Falta el valor en --fecha=AAAA-MM-DD".into());
                }
                valor.to_string()
            };
            date = Some(valor);
        } else if arg.starts_with("--") {
            return Err(format!("Unrecognized option: {arg}. Try saiakera help").into());
        } else {
            positional.push(arg.clone());
        }
        i += 1;
    }
    Ok((date, simulada, positional))
}

/// positionals. The first positional is the suboperation
/// (`abrir`, `autorizar`, `enviar`, `conciliar`, `cancelar` o
struct AuthorizationFlags {
    limit: Option<budget::Amount>,
    date: Option<String>,
    client: String,
    provider: Option<String>,
    reason: Option<String>,
    result: Option<String>,
    response: Option<String>,
    positional: Vec<String>,
}

/// ledger. With no colon, non-numeric amount or empty unit it is invalid usage (1), never a bare silent number.
fn parse_authorization_limit(text: &str) -> Result<budget::Amount, Box<dyn Error>> {
    let (cantidad, unidad) = text.split_once(':').ok_or_else(|| {
        format!("El tope «{text}» no tiene la forma CANTIDAD:UNIDAD (p. ej. 20:creditos)")
    })?;
    let cantidad: u64 = cantidad
        .trim()
        .parse()
        .map_err(|_| format!("La cantidad del tope «{text}» no es un entero no negativo"))?;
    if unidad.is_empty() || unidad.chars().any(|c| c.is_whitespace()) {
        return Err(format!("The limit unit «{text}» is empty or contains spaces").into());
    }
    Ok(budget::Amount {
        amount_value: cantidad,
        unit: unidad.to_string(),
    })
}

fn split_authorization(args: &[String]) -> Result<AuthorizationFlags, Box<dyn Error>> {
    let mut flags = AuthorizationFlags {
        limit: None,
        date: None,
        client: "cli".to_string(),
        provider: None,
        reason: None,
        result: None,
        response: None,
        positional: Vec::new(),
    };
    let mut i = 0;
    while i < args.len() {
        let arg = &args[i];
        let name = [
            "--tope",
            "--fecha",
            "--cliente",
            "--proveedor",
            "--motivo",
            "--resultado",
            "--respuesta",
        ]
        .iter()
        .find(|op| arg == **op || arg.starts_with(&format!("{op}=")));
        let Some(name) = name else {
            if arg.starts_with("--") {
                return Err(format!("Unrecognized option: {arg}. Try saiakera help").into());
            }
            flags.positional.push(arg.clone());
            i += 1;
            continue;
        };
        let valor: String = if arg == *name {
            i += 1;
            let valor = args
                .get(i)
                .ok_or_else(|| format!("Falta el valor en {name}=..."))?;
            valor.clone()
        } else {
            let valor = arg.strip_prefix(&format!("{name}=")).unwrap_or("");
            if valor.is_empty() {
                return Err(format!("Falta el valor en {name}=...").into());
            }
            valor.to_string()
        };
        let destino = match *name {
            "--tope" => {
                if flags.limit.is_some() {
                    return Err("Option --tope may only appear once".into());
                }
                flags.limit = Some(parse_authorization_limit(&valor)?);
                i += 1;
                continue;
            }
            "--fecha" => &mut flags.date,
            "--cliente" => {
                flags.client = valor;
                i += 1;
                continue;
            }
            "--proveedor" => &mut flags.provider,
            "--motivo" => &mut flags.reason,
            "--resultado" => &mut flags.result,
            _ => &mut flags.response,
        };
        if destino.is_some() {
            return Err(format!("Option {name} may only appear once").into());
        }
        *destino = Some(valor);
        i += 1;
    }
    Ok(flags)
}

/// no CLI process keeps the double's state between calls.
fn programmed_provider(name: &str) -> Result<authorization::ProgrammedResponse, Box<dyn Error>> {
    match name {
        "ok" => Ok(authorization::ProgrammedResponse::Success),
        "timeout" => Ok(authorization::ProgrammedResponse::TimeoutAfterSend),
        "rechazo" => Ok(authorization::ProgrammedResponse::RejectionBeforeAcceptance),
        other => Err(format!("--proveedor={other} no vale: usa ok, timeout o rechazo").into()),
    }
}

/// Late response `conciliar` applies. The fake double does not persist across CLI processes, so without `--respuesta` it is re-derived
fn authorization_response_cli(
    operacion_id: &str,
    response: Option<&str>,
    result: Option<&str>,
) -> Result<authorization::ProviderResponse, Box<dyn Error>> {
    let result = match result.unwrap_or("confirmada") {
        "confirmada" => authorization::ProviderOutcome::Confirmed,
        "rechazada" => authorization::ProviderOutcome::Rejected,
        other => {
            return Err(format!("--resultado={other} no vale: usa confirmada o rechazada").into());
        }
    };
    Ok(authorization::ProviderResponse {
        response_id: response
            .map(str::to_string)
            .unwrap_or_else(|| format!("fake-{operacion_id}-1")),
        operation_id: operacion_id.to_string(),
        outcome: result,
    })
}

/// Authorization codes that are simulator results (0 with report: the attempt was recorded or the state is the declared one), not execution errors. The rest —invalid usage or input, nonexistent operation, unreadable ledger— exits as 1
fn authorization_is_outcome(codigo: &str) -> bool {
    matches!(
        codigo,
        authorization::INSUFFICIENT_FUNDS
            | authorization::PERMISSION_DENIED
            | authorization::VALIDITY_EXPIRED
            | authorization::UNCERTAIN_STATE
            | authorization::OPERATION_ALREADY_CONFIRMED
            | authorization::STATE_NOT_SENDABLE
    )
}

/// Opens the authorization store of `directory`. With `--tope` it declares it (and must match the ledger if it exists, as the API demands); without it the existing ledger's limit is read, and if there is no ledger yet it must be declared in `abrir`.
fn open_authorization(
    directory: &Path,
    limit: Option<&budget::Amount>,
) -> Result<authorization::AuthorizationStore, Box<dyn Error>> {
    let limit = match limit {
        Some(limit) => limit.clone(),
        None => {
            let ruta = directory.join(authorization::STATE_FILE);
            if !ruta.exists() {
                return Err(authorization::AuthorizationError {
                    code: authorization::INVALID_ARGUMENT,
                    message: format!(
                        "There is no authorization ledger at «{}»: create it with \
                         `autorizacion abrir DIR --tope=CANT:UNIDAD`",
                        directory.display()
                    ),
                    path: Some(ruta.display().to_string()),
                }
                .into());
            }
            let libro_bytes = read_bytes_bounded(&ruta, MAX_INPUT_BYTES).map_err(|e| {
                authorization::AuthorizationError {
                    code: if e.code == INPUT_TOO_LARGE {
                        INPUT_TOO_LARGE
                    } else {
                        authorization::INVALID_STORE
                    },
                    message: e.message,
                    path: Some(ruta.display().to_string()),
                }
            })?;
            let libro_texto =
                String::from_utf8(libro_bytes).map_err(|e| authorization::AuthorizationError {
                    code: authorization::INVALID_STORE,
                    message: format!("El libro local no es texto UTF-8: {e}"),
                    path: Some(ruta.display().to_string()),
                })?;
            let libro: authorization::SimulatedLedger = serde_json::from_str(&libro_texto)
                .map_err(|e| authorization::AuthorizationError {
                    code: authorization::INVALID_STORE,
                    message: format!("El libro local no cumple el contrato: {e}"),
                    path: Some(ruta.display().to_string()),
                })?;
            libro.cap
        }
    };
    Ok(authorization::AuthorizationStore::open(
        directory.to_path_buf(),
        limit,
    )?)
}

/// Publishes to stdout the public report (no secrets: the destination account travels only as opaque hash) with the extra fields of the executed or denied suboperation.
fn emit_authorization(
    almacen: &authorization::AuthorizationStore,
    extras: serde_json::Value,
) -> Result<(), Box<dyn Error>> {
    let mut valor = serde_json::to_value(almacen.public_report()?)?;
    if let (serde_json::Value::Object(mapa), serde_json::Value::Object(extras)) =
        (&mut valor, extras)
    {
        for (clave, extra) in extras {
            mapa.insert(clave, extra);
        }
    }
    emit(&valor)
}

/// Operator declaration schema for `tramite ejecutar` (SAI-036): a single document with the already-typed inputs of `peticion`, `presupuesto` and `autorizacion` plus declared materials, guide and `recibida` provenance. Relative paths resolve against the declaration's directory (as in `entorno` and `montaje`).
/// (como `entorno` y `montaje`).
const PROCESSING_DECLARATION_SCHEMA: &str = "saiakera.tramite-declaracion.v1";

/// Maximum polling queries per `tramite ejecutar` call (SAI-036): a `pendiente:N` beyond this limit stays in `consultando_pendiente`, never in a faked success.
const TRAMITE_MAX_CONSULTAS: u32 = 10;

/// Declared guide of the processing: the clip and, if it exists, its public manifest. `received::GuideRef` is not a JSON document (it is a pair of module paths), so the declaration carries its own shape and the CLI translates it.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct DeclaredGuideRef {
    clip: PathBuf,
    #[serde(default)]
    manifest: Option<PathBuf>,
}

/// same caveat as the guide: `received::DeclaredProvenance` is not a JSON document and the CLI translates this declared shape.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct DeclaredProvenanceDecl {
    origin: String,
    declared_by: String,
}

/// Operator declaration of a processing (SAI-036). It gathers, inventing no new semantics, `peticion`'s catalog and request, `presupuesto`'s offer and comparison, materials with their style classification, the exact amount to reserve, the destination account as opaque identifier (the report only publishes its `opaca:<8hex>` hash), the validity window, send permission, the declared-credentials flag (never its value), the guide and the reception destination with its provenance. `cliente_id` is optional and defaults to `cli`, as in `autorizacion`.
/// `peticion`, la oferta y the comparison de `presupuesto`, los
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ProcessingDeclaration {
    schema: String,
    #[serde(default, rename = "cliente_id", alias = "client_id")]
    client_id: Option<String>,
    #[serde(rename = "catalogo", alias = "catalog")]
    catalog: request::ProviderCatalog,
    #[serde(rename = "solicitud", alias = "request")]
    request: request::Request,
    #[serde(rename = "oferta", alias = "offer")]
    offer: budget::BudgetOffer,
    #[serde(rename = "comparacion", alias = "comparison")]
    comparison: budget::ComparisonRequest,
    base_revision: String,
    #[serde(rename = "materiales", alias = "materials")]
    materials: Vec<processing::DeclaredMaterial>,
    #[serde(rename = "importe", alias = "amount")]
    amount: budget::Amount,
    #[serde(rename = "cuenta_destino_id", alias = "destination_account_id")]
    destination_account_id: String,
    #[serde(rename = "vigencia", alias = "validity")]
    validity: authorization::Validity,
    #[serde(rename = "permiso_envio", alias = "send_permission")]
    send_permission: bool,
    #[serde(rename = "credenciales_declaradas", alias = "credentials_declared")]
    credentials_declared: bool,
    #[serde(rename = "guia", alias = "guide")]
    guide: DeclaredGuideRef,
    #[serde(rename = "destino_recibida", alias = "received_destination")]
    received_destination: PathBuf,
    #[serde(rename = "procedencia", alias = "provenance")]
    provenance: DeclaredProvenanceDecl,
}

/// Resolves a declaration path against its directory: an absolute path is used as is and a relative one hangs from the declaration file's directory, as in `entorno`.
fn processing_resolved_path(base: &Path, ruta: &Path) -> PathBuf {
    if ruta.is_absolute() {
        ruta.to_path_buf()
    } else {
        base.join(ruta)
    }
}

/// Reads the `tramite ejecutar` declaration and checks its schema, with the structured `ProcessingError` (1) if the file cannot be read or does not meet the contract.
fn read_processing_declaration(
    ruta: &Path,
) -> Result<ProcessingDeclaration, processing::ProcessingError> {
    let bytes =
        read_bytes_bounded(ruta, MAX_INPUT_BYTES).map_err(|e| processing::ProcessingError {
            code: if e.code == INPUT_TOO_LARGE {
                INPUT_TOO_LARGE
            } else {
                processing::INVALID_ARGUMENT
            },
            message: e.message,
            path: Some(ruta.display().to_string()),
        })?;
    let text = String::from_utf8(bytes).map_err(|e| processing::ProcessingError {
        code: processing::INVALID_ARGUMENT,
        message: format!(
            "Processing declaration {} is not UTF-8 text: {e}",
            ruta.display()
        ),
        path: Some(ruta.display().to_string()),
    })?;
    let declaration: ProcessingDeclaration =
        serde_json::from_str(&text).map_err(|e| processing::ProcessingError {
            code: processing::INVALID_ARGUMENT,
            message: format!(
                "Processing declaration {} does not meet the contract: {e}",
                ruta.display()
            ),
            path: Some(ruta.display().to_string()),
        })?;
    if declaration.schema != PROCESSING_DECLARATION_SCHEMA {
        return Err(processing::ProcessingError {
            code: processing::INVALID_ARGUMENT,
            message: format!(
                "The declaration schema is «{}», not «{PROCESSING_DECLARATION_SCHEMA}»",
                declaration.schema
            ),
            path: Some(ruta.display().to_string()),
        });
    }
    Ok(declaration)
}

/// Translates the declaration into the processing inputs: the CLI-injected date (`--fecha` or real UTC) rules the API's three date fields and the guide/destination relative paths resolve against the declaration's directory.
fn processing_inputs(
    declaration: ProcessingDeclaration,
    base: &Path,
    date: &str,
) -> processing::ProcessingInputs {
    processing::ProcessingInputs {
        client_id: declaration.client_id.unwrap_or_else(|| "cli".to_string()),
        date: date.to_string(),
        catalog: declaration.catalog,
        request: declaration.request,
        reference_date: date.to_string(),
        offer: declaration.offer,
        comparison: declaration.comparison,
        evaluation_date: date.to_string(),
        base_revision: declaration.base_revision,
        materials: declaration.materials,
        amount: declaration.amount,
        destination_account_id: declaration.destination_account_id,
        validity: declaration.validity,
        send_permission: declaration.send_permission,
        declared_credentials: declaration.credentials_declared,
        guide: received::GuideRef {
            clip: processing_resolved_path(base, &declaration.guide.clip),
            manifest: declaration
                .guide
                .manifest
                .as_ref()
                .map(|ruta| processing_resolved_path(base, ruta)),
        },
        received_destination: processing_resolved_path(base, &declaration.received_destination),
        provenance: received::DeclaredProvenance {
            origin: declaration.provenance.origin,
            declared_by: declaration.provenance.declared_by,
        },
    }
}

/// positionals. The first positional is the suboperation
struct ProcessingFlags {
    date: Option<String>,
    provider: Option<String>,
    limit: Option<budget::Amount>,
    result: Option<PathBuf>,
    reconcile: bool,
    positional: Vec<String>,
}

fn split_processing(args: &[String]) -> Result<ProcessingFlags, Box<dyn Error>> {
    let mut flags = ProcessingFlags {
        date: None,
        provider: None,
        limit: None,
        result: None,
        reconcile: false,
        positional: Vec::new(),
    };
    let mut i = 0;
    while i < args.len() {
        let arg = &args[i];
        if arg == "--conciliar" {
            if flags.reconcile {
                return Err("Option --conciliar may only appear once".into());
            }
            flags.reconcile = true;
            i += 1;
            continue;
        }
        let name = ["--fecha", "--proveedor", "--tope", "--resultado"]
            .iter()
            .find(|op| arg == **op || arg.starts_with(&format!("{op}=")));
        let Some(name) = name else {
            if arg.starts_with("--") {
                return Err(format!("Unrecognized option: {arg}. Try saiakera help").into());
            }
            flags.positional.push(arg.clone());
            i += 1;
            continue;
        };
        let valor: String = if arg == *name {
            i += 1;
            let valor = args
                .get(i)
                .ok_or_else(|| format!("Falta el valor en {name}=..."))?;
            valor.clone()
        } else {
            let valor = arg.strip_prefix(&format!("{name}=")).unwrap_or("");
            if valor.is_empty() {
                return Err(format!("Falta el valor en {name}=...").into());
            }
            valor.to_string()
        };
        match *name {
            "--tope" => {
                if flags.limit.is_some() {
                    return Err("Option --tope may only appear once".into());
                }
                flags.limit = Some(parse_authorization_limit(&valor)?);
            }
            "--fecha" => {
                if flags.date.is_some() {
                    return Err("Option --fecha may only appear once".into());
                }
                flags.date = Some(valor);
            }
            "--proveedor" => {
                if flags.provider.is_some() {
                    return Err("Option --proveedor may only appear once".into());
                }
                flags.provider = Some(valor);
            }
            _ => {
                if flags.result.is_some() {
                    return Err("Option --resultado may only appear once".into());
                }
                flags.result = Some(PathBuf::from(valor));
            }
        }
        i += 1;
    }
    Ok(flags)
}

/// no CLI process keeps its memory between calls (like the `autorizacion` double). `pendiente` with no N means 2 queries until the result; `pendiente:N` asks for N.
fn programmed_processing_provider(
    name: &str,
) -> Result<processing::ProgrammedTransportResponse, Box<dyn Error>> {
    match name {
        "ok" => Ok(processing::ProgrammedTransportResponse::ImmediateSuccess),
        "timeout" => Ok(processing::ProgrammedTransportResponse::TimeoutAfterAcceptance),
        "rechazo" | "rejected" => Ok(processing::ProgrammedTransportResponse::PriorRejection),
        "pendiente" | "pending" => Ok(processing::ProgrammedTransportResponse::Pending {
            queries_until_ready: 2,
        }),
        other => match other
            .strip_prefix("pendiente:")
            .or_else(|| other.strip_prefix("pending:"))
        {
            Some(n) => n
                .parse::<u32>()
                .map(
                    |queries_until_ready| processing::ProgrammedTransportResponse::Pending {
                        queries_until_ready,
                    },
                )
                .map_err(|_| {
                    format!("--proveedor={other} no vale: N debe ser un entero de consultas").into()
                }),
            None => Err(format!(
                "--proveedor={other} no vale: usa ok, timeout, rechazo|rejected o pendiente|pending[:N]"
            )
            .into()),
        },
    }
}

/// Flags admitted per `tramite` suboperation: `estado` only reads persisted state and admits no flag; `ejecutar` admits all of its own.
fn validate_processing_flags(sub: &str, flags: &ProcessingFlags) -> Result<(), Box<dyn Error>> {
    if sub == "estado" {
        for (name, presente) in [
            ("--fecha", flags.date.is_some()),
            ("--proveedor", flags.provider.is_some()),
            ("--tope", flags.limit.is_some()),
            ("--resultado", flags.result.is_some()),
            ("--conciliar", flags.reconcile),
        ] {
            if presente {
                return Err(format!(
                    "Option {name} does not apply to processing state. Try saiakera help"
                )
                .into());
            }
        }
    }
    Ok(())
}

/// positionals. Each suboperation admits only its own ([`validate_received_flags`]), like `--validate` in `ciego`.
struct ReceivedFlags {
    provenance_origin: Option<String>,
    provenance_by: Option<String>,
    guide_manifest: Option<PathBuf>,
    annotation: Option<PathBuf>,
    class: Option<String>,
    text: Option<String>,
    reason: Option<String>,
    positional: Vec<String>,
}

fn split_received(args: &[String]) -> Result<ReceivedFlags, Box<dyn Error>> {
    let mut flags = ReceivedFlags {
        provenance_origin: None,
        provenance_by: None,
        guide_manifest: None,
        annotation: None,
        class: None,
        text: None,
        reason: None,
        positional: Vec::new(),
    };
    let mut i = 0;
    while i < args.len() {
        let arg = &args[i];
        let mut take_value = |name: &str| -> Result<String, Box<dyn Error>> {
            if let Some(value) = arg.strip_prefix(&format!("{name}=")) {
                if value.is_empty() {
                    return Err(format!("Falta el valor en {name}=VALOR").into());
                }
                return Ok(value.to_string());
            }
            i += 1;
            args.get(i)
                .cloned()
                .ok_or_else(|| format!("Falta el valor de {name}").into())
        };
        match arg.as_str() {
            _ if arg == "--procedencia-origen" || arg.starts_with("--procedencia-origen=") => {
                if flags.provenance_origin.is_some() {
                    return Err("Option --procedencia-origen may only appear once".into());
                }
                flags.provenance_origin = Some(take_value("--procedencia-origen")?);
            }
            _ if arg == "--procedencia-declara" || arg.starts_with("--procedencia-declara=") => {
                if flags.provenance_by.is_some() {
                    return Err("Option --procedencia-declara may only appear once".into());
                }
                flags.provenance_by = Some(take_value("--procedencia-declara")?);
            }
            _ if arg == "--guia-manifiesto" || arg.starts_with("--guia-manifiesto=") => {
                if flags.guide_manifest.is_some() {
                    return Err("Option --guia-manifiesto may only appear once".into());
                }
                flags.guide_manifest = Some(PathBuf::from(take_value("--guia-manifiesto")?));
            }
            _ if arg == "--anotacion" || arg.starts_with("--anotacion=") => {
                if flags.annotation.is_some() {
                    return Err("Option --anotacion may only appear once".into());
                }
                flags.annotation = Some(PathBuf::from(take_value("--anotacion")?));
            }
            _ if arg == "--clase" || arg.starts_with("--clase=") => {
                if flags.class.is_some() {
                    return Err("Option --clase may only appear once".into());
                }
                flags.class = Some(take_value("--clase")?);
            }
            _ if arg == "--texto" || arg.starts_with("--texto=") => {
                if flags.text.is_some() {
                    return Err("Option --texto may only appear once".into());
                }
                flags.text = Some(take_value("--texto")?);
            }
            _ if arg == "--motivo" || arg.starts_with("--motivo=") => {
                if flags.reason.is_some() {
                    return Err("Option --motivo may only appear once".into());
                }
                flags.reason = Some(take_value("--motivo")?);
            }
            _ if arg.starts_with("--") => {
                return Err(format!("Unrecognized option: {arg}. Try saiakera help").into());
            }
            _ => flags.positional.push(arg.clone()),
        }
        i += 1;
    }
    Ok(flags)
}

/// operador; `--procedencia-origen` y `--procedencia-declara`
fn received_provenance(flags: &ReceivedFlags) -> received::DeclaredProvenance {
    received::DeclaredProvenance {
        origin: flags
            .provenance_origin
            .clone()
            .unwrap_or_else(|| "sin-origen-declarado (defecto de la CLI recibida)".to_string()),
        declared_by: flags
            .provenance_by
            .clone()
            .unwrap_or_else(|| "operador via CLI recibida".to_string()),
    }
}

/// Reference to the `recibida` guide: the requested MP4 and its public manifest, explicit with `--guide-manifest` or the sibling `<guia>.manifest.json` that `guide` publishes if it exists.
fn received_guide(clip: &str, manifiesto: Option<&PathBuf>) -> received::GuideRef {
    let clip = PathBuf::from(clip);
    let manifest = manifiesto.cloned().or_else(|| {
        let sibling = match clip.file_stem() {
            Some(stem) => clip.with_file_name(format!("{}.manifest.json", stem.to_string_lossy())),
            None => clip.with_extension("manifest.json"),
        };
        sibling.exists().then_some(sibling)
    });
    received::GuideRef { clip, manifest }
}

/// Flags admitted per `recibida` suboperation: foreign ones are rejected as in `ciego --validate`, and `clasificar` requires `--clase` (the module validates taxonomy). Other defaults resolve at dispatch.
fn validate_received_flags(sub: &str, flags: &ReceivedFlags) -> Result<(), Box<dyn Error>> {
    let sobra = |name: &str| -> Box<dyn Error> {
        format!("Option {name} does not apply to received {sub}. Try saiakera help").into()
    };
    match sub {
        "importar" => {
            if flags.annotation.is_some() {
                return Err(sobra("--anotacion"));
            }
            if flags.class.is_some() {
                return Err(sobra("--clase"));
            }
            if flags.text.is_some() {
                return Err(sobra("--texto"));
            }
            if flags.reason.is_some() {
                return Err(sobra("--motivo"));
            }
        }
        "compare" => {
            if flags.provenance_origin.is_some() {
                return Err(sobra("--procedencia-origen"));
            }
            if flags.provenance_by.is_some() {
                return Err(sobra("--procedencia-declara"));
            }
            if flags.class.is_some() {
                return Err(sobra("--clase"));
            }
            if flags.text.is_some() {
                return Err(sobra("--texto"));
            }
            if flags.reason.is_some() {
                return Err(sobra("--motivo"));
            }
        }
        "clasificar" => {
            if flags.provenance_origin.is_some() {
                return Err(sobra("--procedencia-origen"));
            }
            if flags.provenance_by.is_some() {
                return Err(sobra("--procedencia-declara"));
            }
            if flags.annotation.is_some() {
                return Err(sobra("--anotacion"));
            }
            if flags.reason.is_some() {
                return Err(sobra("--motivo"));
            }
            if flags.class.is_none() {
                return Err("recibida clasificar exige --clase=CLASE. Prueba saiakera help".into());
            }
        }
        "rechazar" => {
            if flags.provenance_origin.is_some() {
                return Err(sobra("--procedencia-origen"));
            }
            if flags.provenance_by.is_some() {
                return Err(sobra("--procedencia-declara"));
            }
            if flags.annotation.is_some() {
                return Err(sobra("--anotacion"));
            }
            if flags.class.is_some() {
                return Err(sobra("--clase"));
            }
            if flags.text.is_some() {
                return Err(sobra("--texto"));
            }
        }
        "visor" => {
            if flags.provenance_origin.is_some() {
                return Err(sobra("--procedencia-origen"));
            }
            if flags.provenance_by.is_some() {
                return Err(sobra("--procedencia-declara"));
            }
            if flags.annotation.is_some() {
                return Err(sobra("--anotacion"));
            }
            if flags.class.is_some() {
                return Err(sobra("--clase"));
            }
            if flags.text.is_some() {
                return Err(sobra("--texto"));
            }
            if flags.reason.is_some() {
                return Err(sobra("--motivo"));
            }
        }
        "previo" => {
            if flags.provenance_origin.is_some() {
                return Err(sobra("--procedencia-origen"));
            }
            if flags.provenance_by.is_some() {
                return Err(sobra("--procedencia-declara"));
            }
            if flags.guide_manifest.is_some() {
                return Err(sobra("--guia-manifiesto"));
            }
            if flags.annotation.is_some() {
                return Err(sobra("--anotacion"));
            }
            if flags.class.is_some() {
                return Err(sobra("--clase"));
            }
            if flags.text.is_some() {
                return Err(sobra("--texto"));
            }
            if flags.reason.is_some() {
                return Err(sobra("--motivo"));
            }
        }
        _ => {
            return Err(format!("Unknown received suboperation: {sub}. Try saiakera help").into());
        }
    }
    Ok(())
}

/// Operator declaration schema for `montaje build`.
const ASSEMBLY_DECLARATION_SCHEMA: &str = "saiakera.montaje-declaracion.v1";

/// Declaration of an initial assembly (SAI-035): the assembly's identifier, rate and geometry, its segments in order with each approved source and, if any, the sidecar sound with its marks. Intervals are not declared: they come from counting each source's decoded frames, in order, as `build_manifest` demands; declaring durations would declare the container's `nb_frames`, not measure.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct AssemblyDeclaration {
    schema: String,
    id: String,
    fps_num: u32,
    fps_den: u32,
    width: u32,
    height: u32,
    segments: Vec<AssemblyDeclarationSegment>,
    #[serde(default)]
    sound: Option<AssemblyDeclarationSound>,
}

/// Una fuente declarada, por clase. `guia` y `local` apuntan a un
/// approved clip (`path`; the guide also declares its `identity`); `recibida` points at the record directory (`record`), from which verified identity and hash come, never declared by hand.
/// salen identidad y huella verificadas, nunca declaradas a mano.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct AssemblyDeclarationSegment {
    shot: String,
    kind: String,
    #[serde(default)]
    path: Option<String>,
    #[serde(default)]
    identity: Option<String>,
    #[serde(default)]
    record: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct AssemblyDeclarationSound {
    path: String,
    #[serde(default)]
    marks: Vec<u32>,
}

/// positionals. Each suboperation admits only its own ([`validate_assembly_flags`]), as in `recibida`.
struct AssemblyFlags {
    kind: Option<String>,
    identity: Option<String>,
    normalize: Option<String>,
    declared_by: Option<String>,
    reason: Option<String>,
    positional: Vec<String>,
}

fn split_assembly(args: &[String]) -> Result<AssemblyFlags, Box<dyn Error>> {
    let mut flags = AssemblyFlags {
        kind: None,
        identity: None,
        normalize: None,
        declared_by: None,
        reason: None,
        positional: Vec::new(),
    };
    let mut i = 0;
    while i < args.len() {
        let arg = &args[i];
        let mut take_value = |name: &str| -> Result<String, Box<dyn Error>> {
            if let Some(value) = arg.strip_prefix(&format!("{name}=")) {
                if value.is_empty() {
                    return Err(format!("Falta el valor en {name}=VALOR").into());
                }
                return Ok(value.to_string());
            }
            i += 1;
            args.get(i)
                .cloned()
                .ok_or_else(|| format!("Falta el valor de {name}").into())
        };
        match arg.as_str() {
            _ if arg == "--kind" || arg.starts_with("--kind=") => {
                if flags.kind.is_some() {
                    return Err("Option --kind may only appear once".into());
                }
                flags.kind = Some(take_value("--kind")?);
            }
            _ if arg == "--identity" || arg.starts_with("--identity=") => {
                if flags.identity.is_some() {
                    return Err("Option --identity may only appear once".into());
                }
                flags.identity = Some(take_value("--identity")?);
            }
            _ if arg == "--normalizar" || arg.starts_with("--normalizar=") => {
                if flags.normalize.is_some() {
                    return Err("Option --normalizar may only appear once".into());
                }
                flags.normalize = Some(take_value("--normalizar")?);
            }
            _ if arg == "--declared-by" || arg.starts_with("--declared-by=") => {
                if flags.declared_by.is_some() {
                    return Err("Option --declared-by may only appear once".into());
                }
                flags.declared_by = Some(take_value("--declared-by")?);
            }
            _ if arg == "--motivo" || arg.starts_with("--motivo=") => {
                if flags.reason.is_some() {
                    return Err("Option --motivo may only appear once".into());
                }
                flags.reason = Some(take_value("--motivo")?);
            }
            _ if arg.starts_with("--") => {
                return Err(format!("Unrecognized option: {arg}. Try saiakera help").into());
            }
            _ => flags.positional.push(arg.clone()),
        }
        i += 1;
    }
    Ok(flags)
}

/// Flags admitted per `montaje` suboperation: foreign ones are rejected as in `recibida`. Only `sustituir` admits flags: `--kind` chooses what FUENTE (source) is (local clip by default, guide clip with `--identity`, or `recibida` record directory), and the normalization decision arrives complete or not at all: `--normalizar` requires `--declared-by` and `--motivo`, and neither makes sense without it.
/// `--normalizar` exige `--declared-by` y `--motivo`, y ninguno de
fn validate_assembly_flags(sub: &str, flags: &AssemblyFlags) -> Result<(), Box<dyn Error>> {
    let sobra = |name: &str| -> Box<dyn Error> {
        format!("Option {name} does not apply to assembly {sub}. Try saiakera help").into()
    };
    match sub {
        "build" | "revertir" | "uniones" | "exportar" => {
            if flags.kind.is_some() {
                return Err(sobra("--kind"));
            }
            if flags.identity.is_some() {
                return Err(sobra("--identity"));
            }
            if flags.normalize.is_some() {
                return Err(sobra("--normalizar"));
            }
            if flags.declared_by.is_some() {
                return Err(sobra("--declared-by"));
            }
            if flags.reason.is_some() {
                return Err(sobra("--motivo"));
            }
        }
        "sustituir" => {
            match flags.kind.as_deref() {
                None | Some("local") => {
                    if flags.identity.is_some() {
                        return Err("Option --identity only applies with --kind=guia in \
                             assembly substitute. Try saiakera help"
                            .into());
                    }
                }
                Some("guia" | "guide") => {
                    if flags.identity.is_none() {
                        return Err("montaje sustituir con --kind=guia exige --identity=ID. \
                             Prueba saiakera help"
                            .into());
                    }
                }
                Some("recibida" | "received") => {
                    if flags.identity.is_some() {
                        return Err("Option --identity does not apply with --kind=recibida: \
                             identity comes from the record. Try saiakera help"
                            .into());
                    }
                }
                Some(otra) => {
                    return Err(format!(
                        "--kind debe ser local, guia o recibida, no `{otra}`. \
                         Prueba saiakera help"
                    )
                    .into());
                }
            }
            if flags.normalize.is_some() {
                if flags.declared_by.is_none() {
                    return Err("montaje sustituir con --normalizar exige \
                         --declared-by=QUIEN. Prueba saiakera help"
                        .into());
                }
                if flags.reason.is_none() {
                    return Err("montaje sustituir con --normalizar exige --motivo=TEXTO. \
                         Prueba saiakera help"
                        .into());
                }
            } else {
                if flags.declared_by.is_some() {
                    return Err(sobra("--declared-by"));
                }
                if flags.reason.is_some() {
                    return Err(sobra("--motivo"));
                }
            }
        }
        _ => {
            return Err(format!("Unknown assembly suboperation: {sub}. Try saiakera help").into());
        }
    }
    Ok(())
}

/// The `--normalize` flags (comma-separated list) as the module's triple: resample the rate, scale/crop the geometry, adjust the duration. An unknown or empty name is rejected naming it: an incomplete decision is not guessed.
fn assembly_normalization_flags(valor: &str) -> Result<(bool, bool, bool), Box<dyn Error>> {
    let mut flags = (false, false, false);
    for token in valor.split(',') {
        match token.trim() {
            "remuestrear_tasa" | "resample_rate" => flags.0 = true,
            "escalar_recortar_geometria" | "scale_crop_geometry" => flags.1 = true,
            "ajustar_duracion" | "adjust_duration" => flags.2 = true,
            other => {
                return Err(format!(
                    "Unknown normalization flag: `{other}`. Valid: \
                     remuestrear_tasa, escalar_recortar_geometria, ajustar_duracion. \
                     Prueba saiakera help"
                )
                .into());
            }
        }
    }
    Ok(flags)
}

/// Reads the `montaje build` operator declaration and checks its schema before measuring anything.
fn read_assembly_declaration(ruta: &Path) -> Result<AssemblyDeclaration, Box<dyn Error>> {
    let bytes = read_bytes(ruta)?;
    let declaration: AssemblyDeclaration = serde_json::from_slice(&bytes).map_err(|e| {
        InputError::with_path(
            INVALID_INPUT,
            format!(
                "Declaration {} does not meet the contract: {e}",
                ruta.display()
            ),
            ruta.display().to_string(),
        )
    })?;
    if declaration.schema != ASSEMBLY_DECLARATION_SCHEMA {
        return Err(format!(
            "Declaration {} declares schema {:?}, not {ASSEMBLY_DECLARATION_SCHEMA:?}",
            ruta.display(),
            declaration.schema
        )
        .into());
    }
    Ok(declaration)
}

/// path against the declaration's directory (as `glb`): the declaration and its clips may live together and the command run from another directory. Fields foreign to the kind are rejected instead of silently ignored.
fn assembly_declared_source(
    base: &Path,
    seg: &AssemblyDeclarationSegment,
) -> Result<modules::assembly::ApprovedSource, Box<dyn Error>> {
    let exige_sin = |field: Option<&str>, name: &str, kind: &str| -> Result<(), Box<dyn Error>> {
        if field.is_some() {
            return Err(format!(
                "Segment {} ({kind}) does not admit `{name}` in the declaration",
                seg.shot
            )
            .into());
        }
        Ok(())
    };
    let exige_path = |path: &Option<String>| -> Result<String, Box<dyn Error>> {
        path.clone().ok_or_else(|| {
            format!("Segment {} requires `path` in the declaration", seg.shot).into()
        })
    };
    match seg.kind.as_str() {
        "local" => {
            exige_sin(seg.identity.as_deref(), "identity", "local")?;
            exige_sin(seg.record.as_deref(), "record", "local")?;
            Ok(modules::assembly::ApprovedSource::local_clip(
                base.join(exige_path(&seg.path)?),
            ))
        }
        "guia" => {
            exige_sin(seg.record.as_deref(), "record", "guia")?;
            let identity = seg.identity.clone().ok_or_else(|| -> Box<dyn Error> {
                format!(
                    "Segment {} (guia) requires `identity` in the declaration",
                    seg.shot
                )
                .into()
            })?;
            Ok(modules::assembly::ApprovedSource::guide_clip(
                base.join(exige_path(&seg.path)?),
                identity,
            )?)
        }
        "recibida" => {
            exige_sin(seg.path.as_deref(), "path", "recibida")?;
            exige_sin(seg.identity.as_deref(), "identity", "recibida")?;
            let record = seg.record.clone().ok_or_else(|| -> Box<dyn Error> {
                format!(
                    "Segment {} (recibida) requires `record` in the declaration",
                    seg.shot
                )
                .into()
            })?;
            Ok(modules::assembly::ApprovedSource::from_received_record(
                &base.join(record),
            )?)
        }
        otra => Err(format!(
            "El segmento {} declara la clase `{otra}`; vale guia, local o recibida",
            seg.shot
        )
        .into()),
    }
}

/// (local, or guide with `--kind=guia --identity=ID`) or the `recibida` record directory per `--kind` (local by default; `validate_assembly_flags` already required `--identity` with `guia` and rejected foreign combinations).
fn assembly_substitute_source(
    fuente: &str,
    flags: &AssemblyFlags,
) -> Result<modules::assembly::ApprovedSource, Box<dyn Error>> {
    match flags.kind.as_deref() {
        None | Some("local") => Ok(modules::assembly::ApprovedSource::local_clip(fuente)),
        Some("guia" | "guide") => {
            let identity = flags
                .identity
                .as_deref()
                .ok_or("montaje sustituir con --kind=guia exige --identity=ID")?;
            Ok(modules::assembly::ApprovedSource::guide_clip(
                fuente, identity,
            )?)
        }
        Some("recibida" | "received") => Ok(
            modules::assembly::ApprovedSource::from_received_record(Path::new(fuente))?,
        ),
        Some(otra) => Err(format!("--kind debe ser local, guia o recibida, no `{otra}`").into()),
    }
}

/// Operator declaration schema for `entorno componer`.
const ENVIRONMENT_DECLARATION_SCHEMA: &str = "saiakera.entorno-declaracion.v1";

/// Declared source of a composition (SAI-030): clip, provenance and optional license/permission as material data. Without `license` (or with local-only permission) local composition may exist marked internal, but external export is refused: no CLI default authorizes silently and `permite_uso_externo` only counts explicit in this declaration.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct EnvironmentSourceDeclaration {
    path: String,
    origin: String,
    declared_by: String,
    #[serde(default)]
    license: Option<modules::environment::License>,
}

/// Nearest-time correspondence proposal: the CLI generates the table with `TemporalCorrespondence::nearest` and passes it declared to the module, which validates it like a hand-written table. With no correspondence (declared or proposed) at different rates the module rejects: nothing is resampled silently.
/// a mano. Sin correspondencia (declarada o propuesta) ante tasas
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct EnvironmentNearestDeclaration {
    declared_by: String,
    reason: String,
    output_frames: u32,
}

/// Operator declaration of an environment composition (SAI-030): the registered source with provenance and license, mask and background provided by file, optional output rate and, only if needed, the explicit temporal correspondence —declared table or nearest-time proposal, never both—. Relative paths resolve against the declaration's directory (as `montaje` and `glb`).
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct EnvironmentDeclaration {
    schema: String,
    source: EnvironmentSourceDeclaration,
    mask: String,
    background: String,
    #[serde(default)]
    output_fps_num: Option<u32>,
    #[serde(default)]
    output_fps_den: Option<u32>,
    #[serde(default)]
    correspondence: Option<modules::environment::TemporalCorrespondence>,
    #[serde(default)]
    correspondence_nearest: Option<EnvironmentNearestDeclaration>,
}

/// posicionales. Solo `componer` admite `--fps`
struct EnvironmentFlags {
    fps: Option<(u32, u32)>,
    positional: Vec<String>,
}

fn environment_parse_fps(valor: &str) -> Result<(u32, u32), Box<dyn Error>> {
    let (num, den) = valor
        .split_once('/')
        .ok_or_else(|| format!("--fps debe tener la forma NUM/DEN, no `{valor}`"))?;
    let num: u32 = num
        .trim()
        .parse()
        .map_err(|_| format!("--fps debe ser NUM/DEN con enteros positivos, no `{valor}`"))?;
    let den: u32 = den
        .trim()
        .parse()
        .map_err(|_| format!("--fps debe ser NUM/DEN con enteros positivos, no `{valor}`"))?;
    if num == 0 || den == 0 {
        return Err(format!("--fps debe ser una tasa positiva NUM/DEN, no `{valor}`").into());
    }
    Ok((num, den))
}

fn split_environment(args: &[String]) -> Result<EnvironmentFlags, Box<dyn Error>> {
    let mut flags = EnvironmentFlags {
        fps: None,
        positional: Vec::new(),
    };
    let mut i = 0;
    while i < args.len() {
        let arg = &args[i];
        let mut take_value = |name: &str| -> Result<String, Box<dyn Error>> {
            if let Some(value) = arg.strip_prefix(&format!("{name}=")) {
                if value.is_empty() {
                    return Err(format!("Falta el valor en {name}=VALOR").into());
                }
                return Ok(value.to_string());
            }
            i += 1;
            args.get(i)
                .cloned()
                .ok_or_else(|| format!("Falta el valor de {name}").into())
        };
        match arg.as_str() {
            _ if arg == "--fps" || arg.starts_with("--fps=") => {
                if flags.fps.is_some() {
                    return Err("Option --fps may only appear once".into());
                }
                flags.fps = Some(environment_parse_fps(&take_value("--fps")?)?);
            }
            _ if arg.starts_with("--") => {
                return Err(format!("Unrecognized option: {arg}. Try saiakera help").into());
            }
            _ => flags.positional.push(arg.clone()),
        }
        i += 1;
    }
    Ok(flags)
}

/// Flags admitted per `entorno` suboperation: only `componer` admits `--fps` (output rate); in `exportar` it is surplus.
fn validate_environment_flags(sub: &str, flags: &EnvironmentFlags) -> Result<(), Box<dyn Error>> {
    match sub {
        "componer" => Ok(()),
        "exportar" => {
            if flags.fps.is_some() {
                return Err("Option --fps does not apply to environment export. \
                     Prueba saiakera help"
                    .into());
            }
            Ok(())
        }
        _ => Err(format!("Unknown environment suboperation: {sub}. Try saiakera help").into()),
    }
}

/// Reads the `entorno componer` operator declaration and checks its schema before measuring anything.
fn read_environment_declaration(ruta: &Path) -> Result<EnvironmentDeclaration, Box<dyn Error>> {
    let bytes = read_bytes(ruta)?;
    let declaration: EnvironmentDeclaration = serde_json::from_slice(&bytes).map_err(|e| {
        InputError::with_path(
            INVALID_INPUT,
            format!(
                "Declaration {} does not meet the contract: {e}",
                ruta.display()
            ),
            ruta.display().to_string(),
        )
    })?;
    if declaration.schema != ENVIRONMENT_DECLARATION_SCHEMA {
        return Err(format!(
            "Declaration {} declares schema {:?}, not {ENVIRONMENT_DECLARATION_SCHEMA:?}",
            ruta.display(),
            declaration.schema
        )
        .into());
    }
    Ok(declaration)
}

/// The declaration's registered material, resolving the clip path against the declaration's directory. Non-empty provenance/license validation is the module's.
fn environment_material(
    base: &Path,
    fuente: &EnvironmentSourceDeclaration,
) -> Result<modules::environment::Material, Box<dyn Error>> {
    Ok(modules::environment::Material::new(
        base.join(&fuente.path),
        modules::environment::Provenance {
            origin: fuente.origin.clone(),
            declared_by: fuente.declared_by.clone(),
        },
        fuente.license.clone(),
    )?)
}

/// Composition output rate: `--fps` rules; without it, the one declared in `output_fps_num`/`output_fps_den` (both or neither); without either, the source's measured rate. A single declared component or a null rate is rejected naming it.
/// declarada en `output_fps_num`/`output_fps_den` (ambos o
fn environment_output_fps(
    declaration: &EnvironmentDeclaration,
    bandera: Option<(u32, u32)>,
    fuente: (u32, u32),
) -> Result<(u32, u32), Box<dyn Error>> {
    if let Some(fps) = bandera {
        return Ok(fps);
    }
    match (declaration.output_fps_num, declaration.output_fps_den) {
        (Some(num), Some(den)) => {
            if num == 0 || den == 0 {
                return Err("La tasa de salida declarada debe ser positiva \
                     (output_fps_num/output_fps_den)"
                    .into());
            }
            Ok((num, den))
        }
        (None, None) => {
            if fuente.0 == 0 || fuente.1 == 0 {
                return Err("Sin --fps ni tasa declarada hace falta medir la fuente".into());
            }
            Ok(fuente)
        }
        _ => Err(
            "The declaration brings only one of output_fps_num/output_fps_den: \
             declare both or neither. Try saiakera help"
                .into(),
        ),
    }
}

/// Rate and counted frames of a clip to propose the nearest-time table: the external probe counts by decoding (`nb_read_frames` under `-count_frames`), never the container-declared `nb_frames`. The module validates the proposed table against its own counts before composing.
fn environment_measure_for_nearest(ruta: &Path) -> Result<((u32, u32), u32), Box<dyn Error>> {
    let out = std::process::Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-select_streams",
            "v:0",
            "-count_frames",
            "-show_entries",
            "stream=avg_frame_rate,r_frame_rate,nb_read_frames",
            "-of",
            "json",
        ])
        .arg(ruta)
        .output()
        .map_err(|e| {
            format!(
                "No se puede lanzar la sonda externa sobre {}: {e}",
                ruta.display()
            )
        })?;
    if !out.status.success() {
        return Err(format!(
            "The external probe could not measure {} for the nearest-time correspondence",
            ruta.display()
        )
        .into());
    }
    let value: serde_json::Value = serde_json::from_slice(&out.stdout).map_err(|e| {
        format!(
            "The probe returned an unreadable measure over {}: {e}",
            ruta.display()
        )
    })?;
    let stream = value
        .get("streams")
        .and_then(serde_json::Value::as_array)
        .and_then(|v| v.first())
        .cloned()
        .unwrap_or(serde_json::Value::Null);
    let rate_text = ["avg_frame_rate", "r_frame_rate"]
        .iter()
        .find_map(|key| stream.get(*key).and_then(serde_json::Value::as_str))
        .unwrap_or("");
    let rate = rate_text
        .split_once('/')
        .and_then(|(num, den)| {
            let num: u32 = num.trim().parse().ok()?;
            let den: u32 = den.trim().parse().ok()?;
            (num > 0 && den > 0).then_some((num, den))
        })
        .ok_or_else(|| {
            format!(
                "{} no declara una tasa de fotogramas utilizable para la correspondencia",
                ruta.display()
            )
        })?;
    let frames = stream
        .get("nb_read_frames")
        .and_then(|v| {
            v.as_u64()
                .and_then(|n| u32::try_from(n).ok())
                .or_else(|| v.as_str().and_then(|t| t.trim().parse().ok()))
        })
        .filter(|n| *n > 0)
        .ok_or_else(|| {
            format!(
                "{} no declara fotogramas contados utilizables para la correspondencia",
                ruta.display()
            )
        })?;
    Ok((rate, frames))
}

/// The correspondence to pass to the module: the declared table as is, or the generated nearest-time proposal with its declarer and reason (fine validation stays the module's). Both forms at once are rejected; neither returns `None` and at different rates the module will demand its own.
#[allow(clippy::too_many_arguments)]
fn environment_correspondence(
    declaration: &EnvironmentDeclaration,
    salida: (u32, u32),
    fuente: &Path,
    mascara: &Path,
    fondo: &Path,
) -> Result<Option<modules::environment::TemporalCorrespondence>, Box<dyn Error>> {
    if declaration.correspondence.is_some() && declaration.correspondence_nearest.is_some() {
        return Err(
            "The declaration brings correspondence and correspondence_nearest \
             at once: declare only one correspondence form"
                .into(),
        );
    }
    if let Some(tabla) = &declaration.correspondence {
        return Ok(Some(tabla.clone()));
    }
    if let Some(nearest) = &declaration.correspondence_nearest {
        let (tasa_fuente, frames_fuente) = environment_measure_for_nearest(fuente)?;
        let (tasa_mascara, frames_mascara) = environment_measure_for_nearest(mascara)?;
        let (tasa_fondo, frames_fondo) = environment_measure_for_nearest(fondo)?;
        let tabla = modules::environment::TemporalCorrespondence::nearest(
            nearest.declared_by.clone(),
            nearest.reason.clone(),
            salida.0,
            salida.1,
            nearest.output_frames,
            tasa_fuente.0,
            tasa_fuente.1,
            frames_fuente,
            tasa_mascara.0,
            tasa_mascara.1,
            frames_mascara,
            tasa_fondo.0,
            tasa_fondo.1,
            frames_fondo,
        )?;
        return Ok(Some(tabla));
    }
    Ok(None)
}

/// Rebuilds the composition report from its sidecar JSON (`<compuesto>.entorno.json`) for `exportar`: the schema must be composition's and each field is read with its type, inventing none. The composite's path is remade next to the report from `output_file_name` —the report stores no machine paths—, and authorization is decided again by the module from the registered license, not from this file.
/// informe desde `output_file_name` —el informe no guarda rutas
fn environment_load_report(
    ruta: &Path,
) -> Result<modules::environment::CompositionReport, Box<dyn Error>> {
    use modules::environment as ent;
    let bytes = read_bytes(ruta)?;
    let value: serde_json::Value = serde_json::from_slice(&bytes).map_err(|e| {
        InputError::with_path(
            INVALID_INPUT,
            format!("Report {} is not valid JSON: {e}", ruta.display()),
            ruta.display().to_string(),
        )
    })?;
    let objeto = value.as_object().ok_or_else(|| -> Box<dyn Error> {
        format!("Report {} is not a composition JSON object", ruta.display()).into()
    })?;
    let text = |field: &str| -> Result<String, Box<dyn Error>> {
        objeto
            .get(field)
            .and_then(serde_json::Value::as_str)
            .map(str::to_string)
            .ok_or_else(|| {
                format!(
                    "El informe {} no declara `{field}` como texto",
                    ruta.display()
                )
                .into()
            })
    };
    let entero = |field: &str| -> Result<u32, Box<dyn Error>> {
        objeto
            .get(field)
            .and_then(serde_json::Value::as_u64)
            .and_then(|n| u32::try_from(n).ok())
            .ok_or_else(|| {
                format!(
                    "El informe {} no declara `{field}` como entero",
                    ruta.display()
                )
                .into()
            })
    };
    let logico = |field: &str| -> Result<bool, Box<dyn Error>> {
        objeto
            .get(field)
            .and_then(serde_json::Value::as_bool)
            .ok_or_else(|| {
                format!(
                    "Report {} does not declare `{field}` as logical",
                    ruta.display()
                )
                .into()
            })
    };
    let extrae = |field: &str| -> Result<serde_json::Value, Box<dyn Error>> {
        objeto
            .get(field)
            .cloned()
            .ok_or_else(|| format!("El informe {} no declara `{field}`", ruta.display()).into())
    };
    if text("schema")? != ent::COMPOSITION_SCHEMA {
        return Err(format!(
            "Report {} is not a {} composition report",
            ruta.display(),
            ent::COMPOSITION_SCHEMA
        )
        .into());
    }
    if text("classification")? != ent::LOCAL_CLASSIFICATION {
        return Err(format!(
            "Report {} does not declare the internal composition classification",
            ruta.display()
        )
        .into());
    }
    let output_file_name = text("output_file_name")?;
    let base = ruta
        .parent()
        .map_or_else(|| Path::new(".").to_path_buf(), Path::to_path_buf);
    let output_path = base.join(&output_file_name);
    Ok(ent::CompositionReport {
        schema: ent::COMPOSITION_SCHEMA,
        classification: ent::LOCAL_CLASSIFICATION,
        external_export_authorized: logico("external_export_authorized")?,
        source: serde_json::from_value(extrae("source")?).map_err(|e| {
            format!(
                "El field `source` del informe {} no cumple su contrato: {e}",
                ruta.display()
            )
        })?,
        source_blake3_before: text("source_blake3_before")?,
        source_blake3_after: text("source_blake3_after")?,
        original_intact: logico("original_intact")?,
        mask: serde_json::from_value(extrae("mask")?).map_err(|e| {
            format!(
                "El field `mask` del informe {} no cumple su contrato: {e}",
                ruta.display()
            )
        })?,
        background: serde_json::from_value(extrae("background")?).map_err(|e| {
            format!(
                "El field `background` del informe {} no cumple su contrato: {e}",
                ruta.display()
            )
        })?,
        width: entero("width")?,
        height: entero("height")?,
        output_fps_num: entero("output_fps_num")?,
        output_fps_den: entero("output_fps_den")?,
        output_codec_name: text("output_codec_name")?,
        output_file_name,
        output_blake3: text("output_blake3")?,
        sidecar_file_name: text("sidecar_file_name")?,
        correspondence: serde_json::from_value(extrae("correspondence")?).map_err(|e| {
            format!(
                "El field `correspondence` del informe {} no cumple su contrato: {e}",
                ruta.display()
            )
        })?,
        verification: serde_json::from_value(extrae("verification")?).map_err(|e| {
            format!(
                "El field `verification` del informe {} no cumple su contrato: {e}",
                ruta.display()
            )
        })?,
        output_path,
    })
}

/// catalog when `peticion` goes without `--fecha`: the CLI injects the wall once, like the blind package's clock.
fn today_utc_yyyy_mm_dd() -> String {
    now_utc_iso8601()[..10].to_string()
}

/// Structured usage error for the discovery commands (SAI-052),
/// in the sibling `{"error": {"code", "message", "path"}}` shape.
fn usage_error(message: String, path: &str) -> Box<dyn Error> {
    Box::new(InputError {
        code: USAGE_ERROR,
        message,
        path: Some(path.to_string()),
    })
}

/// Parses the only option the discovery commands admit: `[--json]`.
fn parse_json_flag(rest: &[String], command: &str) -> Result<bool, Box<dyn Error>> {
    match rest {
        [] => Ok(false),
        [only] if only == "--json" => Ok(true),
        _ => Err(usage_error(
            format!("{command} accepts only [--json]; try saiakera help"),
            command,
        )),
    }
}

/// Parses `init --template NAME [DIR]` (SAI-053): `--template`
/// accepts both `--template NAME` and `--template=NAME` and is
/// required; `[--json]` is admitted because the report is always
/// JSON. The default destination is the template name itself.
fn parse_init_args(rest: &[String]) -> Result<(String, PathBuf), Box<dyn Error>> {
    let mut template: Option<String> = None;
    let mut positional: Vec<String> = Vec::new();
    let mut i = 0;
    while i < rest.len() {
        let arg = &rest[i];
        if arg == "--json" {
            i += 1;
        } else if arg == "--template" {
            let value = rest
                .get(i + 1)
                .filter(|v| !v.starts_with("--"))
                .ok_or_else(|| {
                    usage_error(
                        "init --template requires a template name (puerto); try saiakera help"
                            .to_string(),
                        "init",
                    )
                })?;
            if template.is_some() {
                return Err(usage_error(
                    "init admits a single --template; try saiakera help".to_string(),
                    "init",
                ));
            }
            template = Some(value.clone());
            i += 2;
        } else if let Some(value) = arg.strip_prefix("--template=") {
            if value.is_empty() || template.is_some() {
                return Err(usage_error(
                    "init admits a single non-empty --template=NAME; try saiakera help".to_string(),
                    "init",
                ));
            }
            template = Some(value.to_string());
            i += 1;
        } else if arg.starts_with("--") {
            return Err(usage_error(
                format!("init does not admit {arg}; try saiakera help"),
                "init",
            ));
        } else {
            positional.push(arg.clone());
            i += 1;
        }
    }
    let template = template.ok_or_else(|| {
        usage_error(
            "init requires --template puerto; try saiakera help".to_string(),
            "init",
        )
    })?;
    if positional.len() > 1 {
        return Err(usage_error(
            "init admits at most one destination directory; try saiakera help".to_string(),
            "init",
        ));
    }
    let dest = positional
        .into_iter()
        .next()
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(project::DEFAULT_INIT_DIR));
    Ok((template, dest))
}

/// Parses `demo [DIR]` (SAI-053): one optional output directory
/// (default `./saiakera-demo`) and `[--json]`, as the report is
/// always JSON.
fn parse_demo_args(rest: &[String]) -> Result<PathBuf, Box<dyn Error>> {
    let mut positional: Vec<String> = Vec::new();
    for arg in rest {
        if arg == "--json" {
            continue;
        }
        if arg.starts_with("--") {
            return Err(usage_error(
                format!("demo does not admit {arg}; try saiakera help"),
                "demo",
            ));
        }
        positional.push(arg.clone());
    }
    if positional.len() > 1 {
        return Err(usage_error(
            "demo admits at most one output directory; try saiakera help".to_string(),
            "demo",
        ));
    }
    Ok(positional
        .into_iter()
        .next()
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(project::DEFAULT_DEMO_DIR)))
}

/// Maps a portable-project error onto the CLI's structured
/// `InputError` shape, preserving its stable code verbatim.
fn project_cli_error(e: project::ProjectError) -> Box<dyn Error> {
    Box::new(InputError {
        code: e.code,
        message: e.message,
        path: e.path,
    })
}

/// Free-disk thresholds of the `doctor` disk check (SAI-052):
/// below the fail bound the check FAILs, below the warn bound it
/// WARNs; both bounds travel in the report.
const DISK_FREE_FAIL_BELOW_BYTES: u64 = 10 * 1024 * 1024;
const DISK_FREE_WARN_BELOW_BYTES: u64 = 100 * 1024 * 1024;

/// Outcome of probing an external program for `doctor`, kept
/// injectable so the report builder is testable without a host PATH.
#[derive(Debug, Clone, PartialEq)]
enum ProgramProbe {
    /// Not found on PATH.
    Absent,
    /// Ran; `Some` carries the first version line when one was
    /// printed (ffmpeg prints it to stderr, ffprobe to stdout).
    Present(Option<String>),
    /// Resolved but rejected by the bounded SAI-211 probe
    /// (failed exit, mismatched identity, missing/malformed/
    /// truncated/excessive output, or timeout): the stable
    /// reason travels with the rejection and no version is
    /// trusted.
    Rejected {
        reason: &'static str,
        detail: String,
    },
}

/// Host facts `doctor` reports on, collected read-only.
#[derive(Debug, Clone)]
struct DoctorFacts {
    ffmpeg: ProgramProbe,
    ffprobe: ProgramProbe,
    disk_free_bytes: Option<u64>,
    mcp_feature_enabled: bool,
    mcp_tools: Vec<String>,
    mcp_consistent: bool,
    /// Guide capability facts, only for `doctor --for`.
    guide: Option<GuideDoctorFacts>,
    /// Lesson encode readiness assessment (SAI-213), only
    /// for `doctor --for lesson.encode`: the exact value
    /// `discovery::lesson_encode_doctor_value` produces.
    lesson: Option<serde_json::Value>,
}

/// Parsed `doctor` request (SAI-211, SAI-213): the v1
/// `[--json]` form, the guide-target form and the
/// `lesson.encode` readiness form. `--verify` is explicit
/// and requires a guide `--for`; `--font` is accepted only
/// with `--for lesson.encode`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct DoctorRequest {
    as_json: bool,
    for_target: Option<String>,
    for_lesson_encode: bool,
    font: Option<String>,
    verify: bool,
}

/// Guide encoder facts for one `doctor --for` operation,
/// resolved once from the same trusted ffmpeg identity the
/// plain ffmpeg check used.
#[derive(Debug, Clone)]
struct GuideDoctorFacts {
    target: String,
    listed: bool,
    reason: Option<&'static str>,
    detail: String,
    provider_path: Option<String>,
    version_line: Option<String>,
    verification: Option<GuideVerificationFacts>,
}

/// Verification facts of `doctor --for ... --verify`: the
/// tiny synthetic guide encode/inspect outcome. A listing
/// alone never fills this with a pass.
#[derive(Debug, Clone)]
struct GuideVerificationFacts {
    passed: bool,
    reason: Option<&'static str>,
    detail: String,
    verifier: Option<String>,
    independent: bool,
    format_name: Option<String>,
    codec_name: Option<String>,
    pixel_format: Option<String>,
    width: Option<u32>,
    height: Option<u32>,
    expected_frames: u64,
    frames_decoded: Option<u64>,
}

fn doctor_check(
    code: &str,
    status: &str,
    required: bool,
    message: &str,
) -> serde_json::Map<String, serde_json::Value> {
    let mut check = serde_json::Map::new();
    check.insert("code".to_string(), json!(code));
    check.insert("status".to_string(), json!(status));
    check.insert("required".to_string(), json!(required));
    check.insert("message".to_string(), json!(message));
    check
}

fn doctor_program_check(code: &str, display: &str, probe: &ProgramProbe) -> serde_json::Value {
    // SAI-211: every v1 field is preserved (code, status,
    // required, message, version); the stable rejection
    // reason is additive (`reason`, null only on a pass).
    let (status, message, version, reason) = match probe {
        ProgramProbe::Present(Some(version)) => (
            "pass",
            format!("{display} found on PATH"),
            Some(version.clone()),
            None,
        ),
        ProgramProbe::Present(None) => (
            "warn",
            format!("{display} found on PATH but -version produced no version line"),
            None,
            Some(saiakera::headless_encode::PROVIDER_OUTPUT_MISSING),
        ),
        ProgramProbe::Absent => (
            "warn",
            format!(
                "{display} not found on PATH; optional for most commands (only guide, sound, received, package, environment and film export shell out to it)"
            ),
            None,
            Some(saiakera::headless_encode::PROVIDER_NOT_FOUND),
        ),
        ProgramProbe::Rejected { reason, detail } => (
            "warn",
            format!(
                "[{reason}] {display} probe rejected: {detail}; optional for most commands (only guide, sound, received, package, environment and film export shell out to it)"
            ),
            None,
            Some(*reason),
        ),
    };
    let mut check = doctor_check(code, status, false, &message);
    check.insert("version".to_string(), json!(version));
    check.insert("reason".to_string(), json!(reason));
    serde_json::Value::Object(check)
}

/// The `guide.verification` object of a `doctor --for`
/// report (SAI-211). Without `--verify` it is an explicit
/// not-requested record, never a pass; with it, encoding
/// and the independent-verification verdict stay separate
/// fields, so a missing ffprobe warns only about the
/// independent leg while the encode itself can still pass
/// through the ffmpeg decoder.
fn guide_verification_value(verification: Option<&GuideVerificationFacts>) -> serde_json::Value {
    match verification {
        None => json!({
            "requested": false,
            "status": serde_json::Value::Null,
            "reason": serde_json::Value::Null,
            "verifier": serde_json::Value::Null,
            "independent": false,
            "independent_verification": {
                "status": serde_json::Value::Null,
                "reason": serde_json::Value::Null,
            },
        }),
        Some(v) => {
            let independent_passed = v.independent && v.passed;
            json!({
                "requested": true,
                "status": if v.passed { "pass" } else { "warn" },
                "reason": v.reason,
                "detail": v.detail,
                "verifier": v.verifier,
                "independent": v.independent,
                "independent_verification": {
                    "status": if independent_passed { "pass" } else { "warn" },
                    "reason": if independent_passed {
                        serde_json::Value::Null
                    } else if !v.independent {
                        json!(saiakera::headless_encode::VERIFIER_UNAVAILABLE)
                    } else {
                        json!(v.reason)
                    },
                },
                "format": v.format_name,
                "codec": v.codec_name,
                "pixel_format": v.pixel_format,
                "width": v.width,
                "height": v.height,
                "expected_frames": v.expected_frames,
                "frames_decoded": v.frames_decoded,
            })
        }
    }
}

/// The additive `guide` object of a `doctor --for` report
/// (SAI-211): the requested MP4 target, its exact encoder,
/// the (never muxed) native sibling WAV capability and the
/// verification leg. The v1 fields around it do not change.
fn guide_value(guide: &GuideDoctorFacts) -> serde_json::Value {
    let encoding_status = if guide.reason.is_none() {
        "pass"
    } else {
        "warn"
    };
    json!({
        "target": guide.target,
        "format": "mp4",
        "encoder": saiakera::headless_encode::GUIDE_ENCODER,
        "muxed_track": false,
        "encoding": {
            "status": encoding_status,
            "reason": guide.reason,
            "detail": guide.detail,
            "listed": guide.listed,
            "provider_path": guide.provider_path,
            "version": guide.version_line,
        },
        "verification": guide_verification_value(guide.verification.as_ref()),
        "sibling_wav": {
            "status": "pass",
            "muxed": false,
            "format": "wav_pcm_s16le",
            "sample_rate": saiakera::sound::SAMPLE_RATE,
            "channels": saiakera::sound::CHANNELS,
            "bits_per_sample": saiakera::sound::BITS_PER_SAMPLE,
            "available_without_ffmpeg": true,
            "reason": serde_json::Value::Null,
        },
    })
}

/// Builds the stable `doctor --json` report (`saiakera.doctor.v1`)
/// from collected facts. Pure: the same facts always yield the same
/// report, which is what makes the optional/required distinction
/// testable. ffmpeg/ffprobe absence is WARN with `required: false`
/// and can never fail the report on its own; only a required check
/// (the running binary itself) or a genuinely inconsistent MCP
/// registry or a disk below the fail bound yields FAIL. Findings
/// are data: emitting this report is exit 0 (usage errors exit 1).
fn build_doctor_report(facts: &DoctorFacts) -> serde_json::Value {
    let mut binary = doctor_check(
        "binary_version",
        "pass",
        true,
        &format!(
            "{} {} (build revision {})",
            discovery::PACKAGE_NAME,
            discovery::VERSION,
            discovery::BUILD_REVISION
        ),
    );
    binary.insert("version".to_string(), json!(discovery::VERSION));
    binary.insert(
        "build_revision".to_string(),
        json!(discovery::BUILD_REVISION),
    );
    let ffmpeg = doctor_program_check("ffmpeg", "ffmpeg", &facts.ffmpeg);
    let ffprobe = doctor_program_check("ffprobe", "ffprobe", &facts.ffprobe);
    let mut mcp = if !facts.mcp_feature_enabled {
        let mut check = doctor_check(
            "mcp_configuration",
            "pass",
            false,
            "MCP surface not compiled in (build without --features mcp); the CLI is unaffected",
        );
        check.insert("feature_enabled".to_string(), json!(false));
        check.insert("tools".to_string(), json!([] as [&str; 0]));
        serde_json::Value::Object(check)
    } else if facts.mcp_consistent {
        let mut check = doctor_check(
            "mcp_configuration",
            "pass",
            false,
            &format!(
                "MCP tool registry matches the shared discovery registry ({} tools)",
                facts.mcp_tools.len()
            ),
        );
        check.insert("feature_enabled".to_string(), json!(true));
        check.insert("tools".to_string(), json!(facts.mcp_tools));
        serde_json::Value::Object(check)
    } else {
        let mut check = doctor_check(
            "mcp_configuration",
            "fail",
            false,
            "MCP tool registry does not match the shared discovery registry",
        );
        check.insert("feature_enabled".to_string(), json!(true));
        check.insert("tools".to_string(), json!(facts.mcp_tools));
        serde_json::Value::Object(check)
    };
    // SAI-064: the check also publishes the shared limits and
    // how many advertised tools are read-only, both derived
    // from the one registry (never a second catalog).
    if let serde_json::Value::Object(map) = &mut mcp {
        map.insert("limits".to_string(), discovery::limits_value());
        let read_only_tools = discovery::MCP_TOOLS
            .iter()
            .filter(|tool| tool.read_only && facts.mcp_tools.iter().any(|name| name == tool.name))
            .count();
        map.insert("read_only_tools".to_string(), json!(read_only_tools));
    }
    let disk = match facts.disk_free_bytes {
        Some(free) if free < DISK_FREE_FAIL_BELOW_BYTES => {
            let mut check = doctor_check(
                "disk_space",
                "fail",
                false,
                &format!(
                    "only {free} free bytes at the current directory; commands that write outputs may fail"
                ),
            );
            check.insert("free_bytes".to_string(), json!(free));
            serde_json::Value::Object(check)
        }
        Some(free) if free < DISK_FREE_WARN_BELOW_BYTES => {
            let mut check = doctor_check(
                "disk_space",
                "warn",
                false,
                &format!("{free} free bytes at the current directory is below the comfort bound"),
            );
            check.insert("free_bytes".to_string(), json!(free));
            serde_json::Value::Object(check)
        }
        Some(free) => {
            let mut check = doctor_check(
                "disk_space",
                "pass",
                false,
                &format!("{free} free bytes at the current directory"),
            );
            check.insert("free_bytes".to_string(), json!(free));
            serde_json::Value::Object(check)
        }
        None => {
            let mut check = doctor_check(
                "disk_space",
                "warn",
                false,
                "could not determine free disk space (df unavailable or unparsable on this host)",
            );
            check.insert("free_bytes".to_string(), serde_json::Value::Null);
            serde_json::Value::Object(check)
        }
    };
    let mut checks = vec![
        serde_json::Value::Object(binary),
        ffmpeg,
        ffprobe,
        mcp,
        disk,
    ];
    // SAI-211: the guide rows are appended after the v1
    // rows, which keep their codes, order and fields. The
    // encoder row is present for every `--for` request; the
    // verification row only for an explicit `--verify`.
    if let Some(guide) = &facts.guide {
        let encoder_status = if guide.reason.is_none() {
            "pass"
        } else {
            "warn"
        };
        let encoder_message = if guide.reason.is_none() {
            format!(
                "ffmpeg provides the exact {} encoder for {} (successful -version and exact -encoders listing under one resolved identity)",
                saiakera::headless_encode::GUIDE_ENCODER,
                guide.target
            )
        } else {
            format!(
                "[{}] guide encoder probe rejected for {}: {}",
                guide.reason.unwrap_or("encoder_not_listed"),
                guide.target,
                guide.detail
            )
        };
        let mut encoder_check =
            doctor_check("guide_encoder", encoder_status, false, &encoder_message);
        encoder_check.insert("version".to_string(), json!(guide.version_line));
        encoder_check.insert(
            "encoder".to_string(),
            json!(saiakera::headless_encode::GUIDE_ENCODER),
        );
        encoder_check.insert("listed".to_string(), json!(guide.listed));
        encoder_check.insert("reason".to_string(), json!(guide.reason));
        encoder_check.insert("provider_path".to_string(), json!(guide.provider_path));
        checks.push(serde_json::Value::Object(encoder_check));
        if let Some(v) = &guide.verification {
            let status = if v.passed { "pass" } else { "warn" };
            let message = if v.passed {
                format!(
                    "synthetic guide verified by {} ({}): mp4, {}, {} decoded frames",
                    v.verifier.as_deref().unwrap_or("verifier"),
                    if v.independent {
                        "independent"
                    } else {
                        "encoder decode"
                    },
                    v.pixel_format.as_deref().unwrap_or("unknown pixel format"),
                    v.frames_decoded.unwrap_or_default()
                )
            } else {
                format!(
                    "[{}] synthetic guide verification failed: {}",
                    v.reason.unwrap_or("verification_failed"),
                    v.detail
                )
            };
            let mut check = doctor_check("guide_verification", status, false, &message);
            check.insert("reason".to_string(), json!(v.reason));
            check.insert("verifier".to_string(), json!(v.verifier));
            check.insert("independent".to_string(), json!(v.independent));
            check.insert("format".to_string(), json!(v.format_name));
            check.insert("codec".to_string(), json!(v.codec_name));
            check.insert("pixel_format".to_string(), json!(v.pixel_format));
            check.insert("width".to_string(), json!(v.width));
            check.insert("height".to_string(), json!(v.height));
            check.insert("expected_frames".to_string(), json!(v.expected_frames));
            check.insert("frames_decoded".to_string(), json!(v.frames_decoded));
            checks.push(serde_json::Value::Object(check));
        }
    }
    // SAI-213: the lesson rows follow the guide rows (the
    // two `--for` targets are mutually exclusive); they are
    // the exact checks of the additive `lesson` object
    // inserted below, never a second assessment.
    if let Some(lesson) = &facts.lesson
        && let Some(rows) = lesson["checks"].as_array()
    {
        for row in rows {
            checks.push(row.clone());
        }
    }
    let overall = if checks.iter().any(|c| c["status"] == "fail") {
        "fail"
    } else if checks.iter().any(|c| c["status"] == "warn") {
        "warn"
    } else {
        "pass"
    };
    let mut report = json!({
        "schema": "saiakera.doctor.v1",
        "name": discovery::PACKAGE_NAME,
        "version": discovery::VERSION,
        "build_revision": discovery::BUILD_REVISION,
        "overall": overall,
        "mcp_feature_enabled": discovery::MCP_FEATURE_ENABLED,
        "checks": checks,
    });
    if let (Some(guide), Some(map)) = (&facts.guide, report.as_object_mut()) {
        map.insert("guide".to_string(), guide_value(guide));
    }
    if let (Some(lesson), Some(map)) = (&facts.lesson, report.as_object_mut()) {
        map.insert("lesson".to_string(), lesson.clone());
    }
    report
}

/// Maps the shared bounded probe facts (SAI-211) onto the
/// doctor outcome: a verified provider is present with its
/// version line, a missing one is absent, and every other
/// rejection keeps its stable reason with no trusted
/// version. A printed version from a process that exited
/// non-zero never reaches `Present`.
fn program_probe_from_facts(facts: &saiakera::headless_encode::ProviderFacts) -> ProgramProbe {
    if let Some(provider) = &facts.resolved {
        return ProgramProbe::Present(Some(provider.version_line().to_string()));
    }
    match facts.reason {
        Some(saiakera::headless_encode::PROVIDER_NOT_FOUND) => ProgramProbe::Absent,
        Some(reason) => ProgramProbe::Rejected {
            reason,
            detail: facts.detail.clone(),
        },
        None => ProgramProbe::Absent,
    }
}

/// Parses `doctor [--json] [--for GUIDE.mp4 [--verify] |
/// --for lesson.encode [--font=PATH]]` (SAI-211, SAI-213).
/// `--for` accepts both `--for VALUE` and `--for=VALUE`; an
/// MP4 target names a guide the operator is asking about
/// (it is never opened, rendered or written by `doctor`),
/// and the exact `lesson.encode` operation key asks the
/// ordered build/font/encoder readiness question. `--font`
/// (both spellings) is accepted only with `lesson.encode`
/// and names the local font file to classify; `doctor`
/// never searches for or downloads a font. `--verify`
/// without a guide `--for`, `--font` without
/// `lesson.encode`, a non-MP4/non-operation target,
/// duplicates and unknown options are usage errors
/// (exit 1, structured, path `doctor`).
fn parse_doctor_args(rest: &[String]) -> Result<DoctorRequest, Box<dyn Error>> {
    fn usage(message: String) -> Box<dyn Error> {
        usage_error(message, "doctor")
    }
    fn check_guide_target(value: &str) -> Result<String, Box<dyn Error>> {
        let path = Path::new(value);
        let is_mp4 = path
            .extension()
            .is_some_and(|ext| ext.to_string_lossy().eq_ignore_ascii_case("mp4"))
            && path.file_stem().is_some_and(|stem| !stem.is_empty());
        if value.is_empty() || value.starts_with("--") || !is_mp4 {
            return Err(usage(format!(
                "doctor --for requires an MP4 guide target such as guide.mp4 or the lesson.encode operation; got `{value}`; try saiakera help"
            )));
        }
        Ok(value.to_string())
    }
    fn check_font_target(value: &str) -> Result<String, Box<dyn Error>> {
        if value.is_empty() || value.starts_with("--") {
            return Err(usage(format!(
                "doctor --font requires a local font file path such as ./LiberationSans-Regular.ttf; got `{value}`; try saiakera help"
            )));
        }
        Ok(value.to_string())
    }
    fn has_for_target(request: &DoctorRequest) -> bool {
        request.for_target.is_some() || request.for_lesson_encode
    }
    fn apply_for_target(request: &mut DoctorRequest, value: &str) -> Result<(), Box<dyn Error>> {
        if value == discovery::LESSON_ENCODE_OPERATION {
            request.for_lesson_encode = true;
            Ok(())
        } else {
            request.for_target = Some(check_guide_target(value)?);
            Ok(())
        }
    }
    let mut request = DoctorRequest::default();
    let mut i = 0;
    while i < rest.len() {
        let arg = rest[i].as_str();
        if arg == "--json" {
            if request.as_json {
                return Err(usage(
                    "doctor accepts a single --json; try saiakera help".to_string(),
                ));
            }
            request.as_json = true;
        } else if arg == "--verify" {
            if request.verify {
                return Err(usage(
                    "doctor accepts a single --verify; try saiakera help".to_string(),
                ));
            }
            request.verify = true;
        } else if arg == "--font" {
            if request.font.is_some() {
                return Err(usage(
                    "doctor accepts a single --font target; try saiakera help".to_string(),
                ));
            }
            let value = rest.get(i + 1).map(String::as_str).unwrap_or("");
            request.font = Some(check_font_target(value)?);
            i += 1;
        } else if let Some(value) = arg.strip_prefix("--font=") {
            if request.font.is_some() {
                return Err(usage(
                    "doctor accepts a single --font target; try saiakera help".to_string(),
                ));
            }
            request.font = Some(check_font_target(value)?);
        } else if arg == "--for" {
            if has_for_target(&request) {
                return Err(usage(
                    "doctor accepts a single --for target; try saiakera help".to_string(),
                ));
            }
            let value = rest.get(i + 1).map(String::as_str).unwrap_or("");
            apply_for_target(&mut request, value)?;
            i += 1;
        } else if let Some(value) = arg.strip_prefix("--for=") {
            if has_for_target(&request) {
                return Err(usage(
                    "doctor accepts a single --for target; try saiakera help".to_string(),
                ));
            }
            apply_for_target(&mut request, value)?;
        } else {
            return Err(usage(format!(
                "doctor accepts only [--json] [--for GUIDE.mp4 [--verify] | --for lesson.encode [--font=PATH]]; got `{arg}`; try saiakera help"
            )));
        }
        i += 1;
    }
    if request.verify && request.for_lesson_encode {
        return Err(usage(
            "doctor --verify requires --for GUIDE.mp4: verification encodes a tiny synthetic guide for that target and does not combine with --for lesson.encode; try saiakera help"
                .to_string(),
        ));
    }
    if request.verify && request.for_target.is_none() {
        return Err(usage(
            "doctor --verify requires --for GUIDE.mp4: verification encodes a tiny synthetic guide for that target; try saiakera help"
                .to_string(),
        ));
    }
    if request.font.is_some() && !request.for_lesson_encode {
        return Err(usage(
            "doctor --font is only accepted with --for lesson.encode: it classifies the local font file the lesson encode would use and downloads nothing; try saiakera help"
                .to_string(),
        ));
    }
    Ok(request)
}

#[cfg(unix)]
fn disk_free_bytes(path: &Path) -> Option<u64> {
    let out = std::process::Command::new("df")
        .args(["-P", "-k", path.to_str()?])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let available_kib: u64 = text
        .lines()
        .nth(1)?
        .split_whitespace()
        .nth(3)?
        .parse()
        .ok()?;
    available_kib.checked_mul(1024)
}

#[cfg(not(unix))]
fn disk_free_bytes(_path: &Path) -> Option<u64> {
    None
}

/// Private temporary directory for the synthetic
/// verification guide (SAI-211): created owner-only where
/// the platform supports modes, and removed on drop, so
/// the synthetic movie is deleted on every exit path of
/// `doctor --verify`, failure included.
struct PrivateTempDir(PathBuf);
impl Drop for PrivateTempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn make_private_temp_dir() -> std::io::Result<PrivateTempDir> {
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let mut last_error: Option<std::io::Error> = None;
    for _attempt in 0..16 {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or_default();
        let dir = std::env::temp_dir().join(format!(
            "saiakera-doctor-verify-{}-{nanos}-{}",
            std::process::id(),
            SEQ.fetch_add(1, std::sync::atomic::Ordering::SeqCst)
        ));
        let created = {
            #[cfg(unix)]
            {
                use std::os::unix::fs::DirBuilderExt;
                fs::DirBuilder::new().mode(0o700).create(&dir)
            }
            #[cfg(not(unix))]
            {
                fs::create_dir(&dir)
            }
        };
        match created {
            Ok(()) => return Ok(PrivateTempDir(dir)),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                last_error = Some(e);
                continue;
            }
            Err(e) => return Err(e),
        }
    }
    Err(last_error.unwrap_or_else(|| {
        std::io::Error::new(std::io::ErrorKind::AlreadyExists, "no unique temp dir name")
    }))
}

/// Runs the explicit `--verify` leg (SAI-211): encodes the
/// tiny synthetic guide with the already-resolved encoder
/// identity into a private temporary directory, inspects
/// it with the selected verifier (the trusted ffprobe when
/// one verified, otherwise the ffmpeg decoder itself) and
/// removes the directory on every exit. A listing alone
/// can never produce a pass here.
fn run_synthetic_verification(
    encoder: &saiakera::headless_encode::ResolvedProvider,
    ffprobe: Option<&saiakera::headless_encode::ResolvedProvider>,
) -> GuideVerificationFacts {
    use saiakera::headless_encode as he;
    let dir = match make_private_temp_dir() {
        Ok(dir) => dir,
        Err(e) => {
            return GuideVerificationFacts {
                passed: false,
                reason: Some(he::PROVIDER_UNUSABLE),
                detail: format!(
                    "could not create private temporary storage for the synthetic guide: {e}"
                ),
                verifier: None,
                independent: false,
                format_name: None,
                codec_name: None,
                pixel_format: None,
                width: None,
                height: None,
                expected_frames: he::SYNTHETIC_GUIDE_FRAMES,
                frames_decoded: None,
            };
        }
    };
    let movie = dir.0.join("guide.mp4");
    let outcome = he::verify_synthetic_guide(encoder, ffprobe, &movie);
    // `dir` drops here: the synthetic guide is removed on
    // pass, on failure and on every other exit alike.
    GuideVerificationFacts {
        passed: outcome.passed,
        reason: outcome.reason,
        detail: outcome.detail,
        verifier: outcome.verifier,
        independent: outcome.independent,
        format_name: outcome.format_name,
        codec_name: outcome.codec_name,
        pixel_format: outcome.pixel_format,
        width: outcome.width,
        height: outcome.height,
        expected_frames: outcome.expected_frames,
        frames_decoded: outcome.frames_decoded,
    }
}

/// Classifies the explicitly supplied doctor font
/// (SAI-213): no `--font`, or a path that cannot be read,
/// is `Missing`; readable bytes go through the same
/// `lesson::font_state` the encode preflight uses, so
/// broken bytes stay `Unusable` and only a real parse is
/// `Usable`. Without the rasterizer feature no bytes can
/// be classified — the build leg fails first and the font
/// leg stays `not_checked` — so that leg's state is
/// `Missing` by construction, never a guessed parse.
#[cfg(feature = "vector-render")]
fn doctor_lesson_font_state(font: Option<&str>) -> discovery::LessonFontState {
    let Some(path) = font else {
        return discovery::LessonFontState::Missing;
    };
    match fs::read(path) {
        Err(_) => discovery::LessonFontState::Missing,
        Ok(bytes) => {
            let mut fonts = saiakera::vector::render::FontSet::new();
            fonts.add_bytes(lesson::FONT_ID, bytes);
            lesson::font_state(&fonts)
        }
    }
}

#[cfg(not(feature = "vector-render"))]
fn doctor_lesson_font_state(_font: Option<&str>) -> discovery::LessonFontState {
    discovery::LessonFontState::Missing
}

/// Read-only host facts for `doctor`: bounded PATH probes
/// (SAI-211: successful exit plus matching identity, one
/// resolution per provider per operation), one `df` query,
/// and the MCP registry consistency the binary was built
/// with. With `--for`, the guide encoder listing reuses
/// the ffmpeg identity resolved for the plain check; only
/// an explicit `--verify` additionally encodes (and
/// removes) a tiny synthetic guide.
fn collect_doctor_facts_for(request: &DoctorRequest) -> DoctorFacts {
    use saiakera::headless_encode as he;
    let ffmpeg_facts = he::probe_provider_facts(he::FFMPEG_PROGRAM);
    let ffprobe_facts = he::probe_provider_facts(he::FFPROBE_PROGRAM);
    // SAI-213: the lesson assessment reuses the one ffmpeg
    // resolution above for its encoder leg (exact libx264),
    // reached only past a capable build and a usable font;
    // it renders nothing and writes nothing.
    let lesson = if request.for_lesson_encode {
        let font_state = doctor_lesson_font_state(request.font.as_deref());
        let encoder_listed = discovery::VECTOR_RENDER_FEATURE_ENABLED
            && font_state == discovery::LessonFontState::Usable
            && match &ffmpeg_facts.resolved {
                Some(provider) => he::probe_encoder_listing(provider, he::GUIDE_ENCODER).is_ok(),
                None => false,
            };
        Some(discovery::lesson_encode_doctor_value(
            discovery::VECTOR_RENDER_FEATURE_ENABLED,
            font_state,
            encoder_listed,
        ))
    } else {
        None
    };
    let guide = request.for_target.as_ref().map(|target| {
        let (listed, reason, detail, provider_path, version_line, encoder_provider) =
            match &ffmpeg_facts.resolved {
                Some(provider) => {
                    let path = provider.path().display().to_string();
                    let version = provider.version_line().to_string();
                    match he::probe_encoder_listing(provider, he::GUIDE_ENCODER) {
                        Ok(()) => (
                            true,
                            None,
                            format!(
                                "ffmpeg at {} provides the exact encoder {}",
                                path, he::GUIDE_ENCODER
                            ),
                            Some(path),
                            Some(version),
                            Some(provider.clone()),
                        ),
                        Err(rejection) => (
                            false,
                            Some(rejection.reason),
                            rejection.detail.clone(),
                            Some(path),
                            Some(version),
                            None,
                        ),
                    }
                }
                None => (
                    false,
                    ffmpeg_facts.reason.or(Some(he::PROVIDER_NOT_FOUND)),
                    ffmpeg_facts.detail.clone(),
                    None,
                    None,
                    None,
                ),
            };
        let verification = if request.verify {
            match &encoder_provider {
                Some(provider) => Some(run_synthetic_verification(
                    provider,
                    ffprobe_facts.resolved.as_ref(),
                )),
                None => Some(GuideVerificationFacts {
                    passed: false,
                    reason,
                    detail: format!(
                        "not verified: the guide encoder probe already failed, so no synthetic guide was encoded; {}",
                        detail
                    ),
                    verifier: None,
                    independent: false,
                    format_name: None,
                    codec_name: None,
                    pixel_format: None,
                    width: None,
                    height: None,
                    expected_frames: he::SYNTHETIC_GUIDE_FRAMES,
                    frames_decoded: None,
                }),
            }
        } else {
            None
        };
        GuideDoctorFacts {
            target: target.clone(),
            listed,
            reason,
            detail,
            provider_path,
            version_line,
            verification,
        }
    });
    #[cfg(feature = "mcp")]
    let (mcp_tools, mcp_consistent) = {
        let tools = mcp::tool_names();
        let unique: BTreeSet<&str> = tools.iter().copied().collect();
        let consistent = tools == discovery::mcp_tool_names()
            && unique.len() == tools.len()
            && discovery::MCP_TOOLS.iter().all(|tool| tool.read_only);
        (
            tools
                .iter()
                .map(|name| name.to_string())
                .collect::<Vec<_>>(),
            consistent,
        )
    };
    #[cfg(not(feature = "mcp"))]
    let (mcp_tools, mcp_consistent) = (Vec::new(), true);
    DoctorFacts {
        ffmpeg: program_probe_from_facts(&ffmpeg_facts),
        ffprobe: program_probe_from_facts(&ffprobe_facts),
        disk_free_bytes: disk_free_bytes(Path::new(".")),
        mcp_feature_enabled: discovery::MCP_FEATURE_ENABLED,
        mcp_tools,
        mcp_consistent,
        guide,
        lesson,
    }
}

fn print_doctor_plain(report: &serde_json::Value) {
    if let Some(checks) = report["checks"].as_array() {
        for check in checks {
            let status = check["status"].as_str().unwrap_or("?");
            let code = check["code"].as_str().unwrap_or("?");
            let message = check["message"].as_str().unwrap_or("");
            // Stable reasons travel in plain text too
            // (SAI-213 lesson rows carry theirs outside the
            // message); rows whose message already names the
            // reason are printed unchanged.
            let reason = check["reason"]
                .as_str()
                .filter(|reason| !message.contains(reason));
            match reason {
                Some(reason) => println!(
                    "{} {code} [{reason}]: {message}",
                    status.to_ascii_uppercase()
                ),
                None => println!("{} {code}: {message}", status.to_ascii_uppercase()),
            }
        }
    }
    // SAI-213: the first lesson failure's remedy is the one
    // action plain mode names after the rows.
    if let Some(next_action) = report["lesson"]["next_action"].as_str() {
        println!("next_action: {next_action}");
    }
    println!("overall: {}", report["overall"].as_str().unwrap_or("?"));
}

fn print_capabilities_plain() {
    for spec in discovery::COMMANDS {
        let mut line = spec.name.to_string();
        if !spec.aliases.is_empty() {
            line.push_str(&format!(" (aliases: {})", spec.aliases.join(", ")));
        }
        if !spec.subcommands.is_empty() {
            let subs: Vec<String> = spec
                .subcommands
                .iter()
                .map(|sub| {
                    if sub.aliases.is_empty() {
                        sub.name.to_string()
                    } else {
                        format!("{}|{}", sub.name, sub.aliases.join("|"))
                    }
                })
                .collect();
            line.push_str(&format!(" [{}]", subs.join(", ")));
        }
        println!("{line}: {}", spec.summary);
    }
    println!(
        "cinematic operations: {}",
        discovery::CINEMATIC_OPERATIONS
            .iter()
            .map(|op| op.name)
            .collect::<Vec<_>>()
            .join(", ")
    );
    let value = discovery::capabilities_value();
    let tools: Vec<&str> = value["mcp"]["tools"]
        .as_array()
        .map(|tools| tools.iter().filter_map(|t| t["name"].as_str()).collect())
        .unwrap_or_default();
    if value["mcp"]["available"].as_bool() == Some(true) {
        println!("mcp tools (--features mcp): {}", tools.join(", "));
    } else {
        println!("mcp tools: none (built without --features mcp)");
    }
}

const HELP_TEXT: &str = r#"saiakera version [--json] | --version | capabilities [--json] [--topic QUERY] [--describe NAME] [--route BRIEF] | doctor [--json] [--for GUIDE.mp4 [--verify] | --for lesson.encode [--font=PATH]] | tools plan --for guide.mp4 [--project DIR] [--json] | tools adopt --for guide.mp4 --ffmpeg PATH [--ffprobe PATH] [--project DIR] [--origin=system|user-local|managed [--artifact-digest=HEX]] | tools sync --locked --offline [--for guide.mp4] [--project DIR] [--cache DIR] | tools install --for guide.mp4 --catalog PATH [--from SOURCE] [--cache DIR] [--project DIR] [--maintenance-grant] [--plan] [--json] | tools outdated --catalog PATH [--from SOURCE] [--cache DIR] [--project DIR]... [--json] | tools update ffmpeg --plan --catalog PATH [--from SOURCE] [--cache DIR] [--project DIR]... [--json] | tools update ffmpeg --apply --plan-digest=HEX --maintenance-grant --catalog PATH [--from SOURCE] [--cache DIR] [--project DIR]... [--json] | tools update ffmpeg --rollback [--to=HEX] --maintenance-grant [--cache DIR] [--project DIR]... [--json] | tools remove ffmpeg --plan [--bundle=HEX|--version=VER] [--cache DIR] [--project DIR]... [--job-store DIR]... [--json] | tools remove ffmpeg --apply --bundle=HEX|--version=VER --plan-digest=HEX --maintenance-grant [--cache DIR] [--project DIR]... [--job-store DIR]... [--json] | tools gc [--dry-run] [--cache DIR] [--project DIR]... [--job-store DIR]... [--json] | tools gc --apply --plan-digest=HEX --maintenance-grant [--cache DIR] [--project DIR]... [--job-store DIR]... [--json] | init --template puerto [DIR] | demo [DIR] | cinematic --academy DIR | cinematic PROJECT COMPOSITION OUTPUT | cinematic --context PROJECT COMPOSITION | cinematic --impact PROJECT COMPOSITION TARGET [--scope=project|instances:ID,...|shots:ID,...] [--max-depth=N] [--max-nodes=N] | cinematic --catalog-folder DIR COMPOSITION OUTPUT | cinematic --continuity TIMELINE | cinematic --propose BEFORE AFTER INTENT | cinematic --preview-proposal CURRENT PROPOSAL | cinematic --reverse-proposal PROPOSAL | schema | mcp --root DIR [--scene REL] [--film REL] [--catalog REL [--composition REL]] [--timeline REL] [--provenance REL [--provenance-receipt REL]]... [--store DIR] (only with --features mcp; local MCP surface over stdio with reviewed shot recipes via saiakera_run_recipe) | inspect SCENE [--cache[=DIR]] | plan SCENE [--cache[=DIR]] | check SCENE PATCH [--cache[=DIR]] | diagnose SCENE [PATCH] [F] | compare REQUEST.json | compare - | review REQUEST.json | review - | storyboard REQUEST.json [OUTPUT.html] | storyboard - [OUTPUT.html] | animatic REQUEST.json [OUTPUT.mp4] | animatic - [OUTPUT.mp4] | comic REQUEST.json [OUTPUT.html] | comic - [OUTPUT.html] | finish REQUEST.json | finish - | conditioning REHEARSAL.json [--candidate --shot=ID --frame=N --store=DIR | --promote=CANDIDATE_ID --store=DIR --expected-revision=HEX] | provenance ARTIFACT.png [--summary] [--receipt=FILE] [--runtime-lock=FILE] [--provision-receipt=FILE] [--model-digest=HEX|unknown] [--visual=not_evaluated|incomplete|evaluated] [--visual-detail=TEXT] [--visual-evaluator=TEXT] | still SCENE F [PATCH] | rgb SCENE [PATCH] | lab SCENE REPORT.html | lab --compare BEFORE.json AFTER.json REPORT.html | lab --director FILM REPORT.html | lab --director --compare BEFORE.json AFTER.json REPORT.html | film SCENE | frame SCENE F | clock-range FILM START END | repair FILM SHOT ENDS | check-film FILM PATCH SHOT ENDS | accept FILM PATCH SHOT ENDS [--store[=DIR]] | takes FILM [--store[=DIR]] | open-take FILM TAKE [--store[=DIR]] | select FILM TAKE|--original [--store[=DIR]] | guide SCENE DEST.mp4 [PATCH] [--sound|--sonido] [--marks=PATH|--marcas=RUTA] | sound FILM DEST.wav [--marks=PATH|--marcas=RUTA] (legacy: sonido) | narration mix FILM CUES.json VOICE.wav|- GUIDE.mp4 DEST.mp4 [--guide-only] [--voice-gain=N] [--pulse-gain=N] [--channel-policy=mono-duplicate|stereo-passthrough] | narration correct MUXED.mp4 OLD.vtt CORRECTIONS.json NEW.vtt (legacy: corregir) lesson plan BRIEF.json [--font=PATH] | lesson cues BRIEF.json DEST.json | lesson encode BRIEF.json DEST.mp4 --font=PATH --store=DIR --expires=YYYY-MM-DD [--date=YYYY-MM-DD] [--client=ID] [--cap=AMOUNT:UNIT] | lesson verify BRIEF.json MOVIE.mp4 | | modules SCENE [--preview PATH] [--move ID=DX,DY,DZ] [--view=neutral|blue-night|--vista=neutra|noche-azul] [--fog=0..1|--niebla=0..1] [--amber=R,G,B|--ambar=R,G,B] [--seed=N|--semilla=N] [--instant=S|--instante=S] [--simple-water|--agua-simple] [--legibility|--legibilidad] [--frame=N|--fotograma=N] [--rehearsal DEST.mp4|--ensayo DESTINO.mp4] (legacy: modulos) | note FILM NOTE [--recorded=R] [--budget=N] | glb SUBJECT.json [--view=detailed|simplified|--vista=detallada|simplificada] [--at=SECONDS [--clip=N]] | blind build REHEARSAL.json DEST [--cut=N|--corte=N] [--view=neutral|blue-night|--vista=neutra|noche-azul] | blind rest REHEARSAL.json CUSTODY.mp4 [--cut=N|--corte=N] [--view=neutral|blue-night|--vista=neutra|noche-azul] | blind response PACKAGE TEXT.txt [--instant=TEXT|--instante=TEXTO] [--provenance-kind=human|synthetic|--procedencia-kind=humano|sintetico] [--provenance-desc=TEXT|--procedencia-desc=TEXTO] | blind deliver PACKAGE CUSTODY.mp4 | blind compare PACKAGE TEXT.txt [--instant=TEXT|--instante=TEXTO] [--provenance-kind=human|synthetic] [--provenance-desc=TEXT] | blind --validate PACKAGE (legacy: ciego; suboperations resto|rest, respuesta|response, entregar|deliver) | style preview REHEARSAL DECLARATION REPORT.html [--cut=N|--corte=N] | style attach REHEARSAL DECLARATION MANIFEST.json [--cut=N|--corte=N] | style compare BEFORE.json AFTER.json (legacy: estilo) | request CATALOG.json REQUEST.json [--date=YYYY-MM-DD|--fecha=AAAA-MM-DD] (legacy: peticion) | received import GUIDE.mp4 RECEIVED.mp4 RECORD_DIR [--provenance-origin=TEXT|--procedencia-origen=TEXTO] [--provenance-declares=TEXT|--procedencia-declara=TEXTO] [--guide-manifest=PATH|--guia-manifiesto=RUTA] | received compare GUIDE.mp4 RECORD_DIR|RECEIVED.mp4 [--annotation=FILE|--anotacion=FICHERO] [--guide-manifest=PATH] | received classify RECORD_DIR GUIDE.mp4 --class=CLASS|--clase=CLASE [--text=TEXT|--texto=TEXTO] [--guide-manifest=PATH] | received reject RECORD_DIR GUIDE.mp4 [--reason=TEXT|--motivo=TEXTO] [--guide-manifest=PATH] | received viewer RECORD_DIR GUIDE.mp4 REPORT.html [--guide-manifest=PATH] | received previous RECORD_DIR (legacy: recibida; suboperations importar|import, clasificar|classify, rechazar|reject, visor|viewer, previo|previous) | assembly build DECLARATION.json MANIFEST.json | assembly substitute MANIFEST.json SHOT SOURCE NEW.json [--kind=local|guide|received|--kind=local|guia|recibida [--identity=ID]] [--normalize=resample_rate,scale_crop_geometry,adjust_duration|--normalizar=remuestrear_tasa,escalar_recortar_geometria,ajustar_duracion --declared-by=WHO --reason=TEXT|--motivo=TEXTO] | assembly revert MANIFEST.json NEW.json | assembly junctions MANIFEST.json EXPORTED.mp4 SHOT | assembly export MANIFEST.json DEST.mp4 (legacy: montaje; suboperations sustituir|substitute, revertir|revert, uniones|junctions, exportar|export) | budget OFFER.json REQUEST.json [--date=YYYY-MM-DD|--fecha=AAAA-MM-DD] | budget --simulated REQUEST.json|--simulada REQUEST.json [--date=YYYY-MM-DD] (legacy: presupuesto) | authorization open DIR --limit=AMOUNT:UNIT|--tope=CANT:UNIDAD | authorization authorize DIR INTENTION.json | authorization send DIR OPERATION [--provider=ok|timeout|rejected|--proveedor=ok|timeout|rechazo] | authorization reconcile DIR OPERATION [--result=confirmed|rejected|--resultado=confirmada|rechazada] [--response=ID|--respuesta=ID] | authorization cancel DIR OPERATION --reason=CODE|--motivo=CODIGO | authorization state DIR [--limit=AMOUNT:UNIT] [--date=YYYY-MM-DD] [--client=ID|--cliente=ID] (legacy: autorizacion; suboperations abrir|open, autorizar|authorize, enviar|send, conciliar|reconcile, cancelar|cancel, estado|state) | processing execute PROCESSING_DIR LEDGER_DIR DECLARATION.json --result=RESULT.mp4|--resultado=RESULTADO.mp4 [--provider=ok|timeout|rejected|pending[:N]|--proveedor=ok|timeout|rechazo|pendiente[:N]] [--reconcile|--conciliar] [--limit=AMOUNT:UNIT|--tope=CANT:UNIDAD] [--date=YYYY-MM-DD|--fecha=AAAA-MM-DD] | processing state PROCESSING_DIR (legacy: tramite; suboperations ejecutar|execute, estado|state) | environment compose DECLARATION.json DEST.mp4 [--fps=NUM/DEN] | environment export REPORT.json DEST.mp4 (legacy: entorno; suboperations componer|compose, exportar|export) | job submit DIR --backend=NAME --base-revision=R --idempotency-key=K --frame=N --count=N --fps=N --end-cm=N [--seed=N] --quota=AMOUNT:UNIT --expires=YYYY-MM-DD [--date=YYYY-MM-DD] [--client=ID] [--cap=AMOUNT:UNIT] [--run] | job run DIR JOB [--date=YYYY-MM-DD] [--client=ID] [--cap=AMOUNT:UNIT] | job status DIR JOB [--client=ID] [--cap=AMOUNT:UNIT] | job cancel DIR JOB --reason=CODE [--date=YYYY-MM-DD] [--client=ID] [--cap=AMOUNT:UNIT] (legacy: trabajo; suboperations enviar|submit, ejecutar|run, estado|status, cancelar|cancel) | media doctor [--endpoint=URL] [--timeout-ms=N] | media image STORE --prompt=TEXT [--negative=TEXT] [--model=NAME] [--seed=N] [--steps=N] [--cfg=N] [--width=N] [--height=N] [--workflow=FILE] --idempotency-key=K --expires=YYYY-MM-DD [--endpoint=URL] [--quota=AMOUNT:UNIT] [--date=YYYY-MM-DD] [--client=ID] [--cap=AMOUNT:UNIT] [--timeout-ms=N] [--poll-ms=N] [--poll-timeout-ms=N] | media catalog search [--query=TEXT] [--kind=node|model] [--limit=N] [--offset=N] [--expected-revision=HEX] [--required-models=A,B] [--required-nodes=A,B] [--required-node-packages=A,B] [--authorized=A,B] [--endpoint=URL] [--timeout-ms=N] | media catalog describe ID [--expected-revision=HEX] [--required-models=A,B] [--required-nodes=A,B] [--required-node-packages=A,B] [--authorized=A,B] [--endpoint=URL] [--timeout-ms=N] | media prompt validate FILE|- [--expected-revision=HEX] [--endpoint=URL] [--timeout-ms=N] | media blueprint import FILE|- [--kind=api|visual] [--catalog=FILE|none] [--expected-revision=HEX] [--endpoint=URL] [--timeout-ms=N] | media blueprint compose LEFT.json RIGHT.json --names=left,right [--connect=FROMFRAG:FROMPORT>TOFRAG:TONODE.TOINPUT,...] [--catalog=FILE|none] [--expected-revision=HEX] [--endpoint=URL] [--timeout-ms=N] | media deps plan WORKFLOW.json... [--pins=PACK@VERSION,...] [--requirements=REQ,...] [--catalog=FILE|none] [--comfy-cli=PATH] [--uv=PATH] [--workspace=PATH] [--mode=remote|local|cache] [--active-env=DIR] [--model-dir=DIR] [--platform=TEXT] [--python=VER] [--torch=VER] [--timeout-ms=N] | media deps lock WORKFLOW.json... --plan-digest=HEX [--pins=PACK@VERSION,...] [--requirements=REQ,...] [--catalog=FILE|none] [--comfy-cli=PATH] [--uv=PATH] [--workspace=PATH] [--mode=remote|local|cache] [--active-env=DIR] [--model-dir=DIR] [--platform=TEXT] [--python=VER] [--torch=VER] [--timeout-ms=N] | media recipe describe [--recipe=ID] [--catalog=FILE|none] [--model=NAME] [--authorized=A,B] [--endpoint=URL] [--timeout-ms=N] | media recipe plan --prompt=TEXT --model=NAME [--recipe=ID] [--negative=TEXT] [--seed=N] [--steps=N] [--cfg=N] [--width=N] [--height=N] [--catalog=FILE|none] [--expected-revision=HEX] [--authorized=A,B] [--runtime-lock-digest=HEX] [--endpoint=URL] [--timeout-ms=N] | media recipe run PLAN.json STORE --idempotency-key=K --expires=YYYY-MM-DD [--catalog=FILE|none] [--authorized=A,B] [--endpoint=URL] [--quota=AMOUNT:UNIT] [--date=YYYY-MM-DD] [--client=ID] [--cap=AMOUNT:UNIT] [--timeout-ms=N] [--poll-ms=N] [--poll-timeout-ms=N] | media install plan [--cache=DIR] [--comfy-cli=PATH] [--uv=PATH] [--download-budget=N] [--disk-budget=N] [--timeout-ms=N] | media install apply --plan-digest=HEX --maintenance-grant [--cache=DIR] [--comfy-cli=PATH] [--uv=PATH] [--download-budget=N] [--disk-budget=N] [--timeout-ms=N] [--date=YYYY-MM-DD] | media install status [--cache=DIR] | media install rollback [--to=HEX] --maintenance-grant [--cache=DIR] [--date=YYYY-MM-DD] | media update plan [--cache=DIR] [--comfy-cli=PATH] [--uv=PATH] [--download-budget=N] [--disk-budget=N] | media update apply --plan-digest=HEX --maintenance-grant [--cache=DIR] [--comfy-cli=PATH] [--uv=PATH] [--download-budget=N] [--disk-budget=N] [--model-profile=ID --model-workspace=DIR] [--timeout-ms=N] [--date=YYYY-MM-DD] | media update rollback [--to=HEX] --maintenance-grant [--cache=DIR] [--model-profile=ID --model-workspace=DIR] [--date=YYYY-MM-DD] | media update reconcile --maintenance-grant [--cache=DIR] [--date=YYYY-MM-DD] | media models plan --cache=DIR --file=NAME --role=ROLE --blake3=HEX [--size=N] --license=TEXT [--license-accepted] --source-file=PATH|--source=URL --download-budget=N | media models download --plan-digest=HEX --maintenance-grant --cache=DIR --file=NAME --role=ROLE --blake3=HEX [--size=N] --license=TEXT --license-accepted --source-file=PATH|--source=URL --download-budget=N [--date=YYYY-MM-DD] | media models register-external --path=FILE --role=ROLE --license=TEXT --license-accepted [--blake3=HEX] --maintenance-grant [--cache=DIR] [--date=YYYY-MM-DD] | media models bind --profile=ID --blake3=HEX [--role=ROLE] --maintenance-grant [--cache=DIR] | media models unbind --profile=ID --blake3=HEX --maintenance-grant [--cache=DIR] | media models map --profile=ID --workspace=DIR --maintenance-grant [--cache=DIR] | media models status [--cache=DIR] | media models gc --dry-run [--cache=DIR] [--projects=DIR,...] [--job-stores=DIR,...] [--date=YYYY-MM-DD] | media models gc --apply --plan-digest=HEX --maintenance-grant [--cache=DIR] [--projects=DIR,...] [--job-stores=DIR,...] [--date=YYYY-MM-DD] | media profiles resolve --profile-file=FILE [--cache=DIR] [--runtime-lock=FILE] [--catalog=FILE|none] | media profiles save --profile-file=FILE --maintenance-grant [--cache=DIR] [--date=YYYY-MM-DD] | media profiles rollback --profile=ID --to=VERSION --maintenance-grant [--cache=DIR] [--date=YYYY-MM-DD] | media profiles active --profile=ID [--cache=DIR] | media package validate DIR | media package preview DIR [--catalog=FILE|none]
clock-range FILM START END reads the clock of the montage range [START, END) of a Film document in one call and publishes saiakera.film.clock-range.v1 (0 success; 1 incorrect usage or invalid range —with its stable code in the error JSON—): ordered rows with montage, shot, local and world indices plus the declared pauses intersecting the range, under the film's revision. It only locates frames on the film clock: no view is built, measured or drawn, so no raster or encoder runs. The range must be non-empty, ordered, inside the assembly and span at most 256 frames (published as clock_range_max_frames in capabilities); repeated sampled frames under a nonzero rate are not pauses — only a declared zero-rate segment is. Its MCP mirror saiakera_read_clock_range resolves the effectively selected take (original or ruling take) once and requires that effective revision as base_revision; the legacy frame command and the read_frame image tool are unchanged.
--cache enables the local measure cache in inspect, plan and check; with no value it uses .saiakera-cache in the current directory, and with no option there is no cache. diagnose and film do not admit it in this increment.
--store fixes the local take store of accept, takes, open-take and select; with no value it uses .saiakera-takes in the current directory. accept makes an already check-film-verified proposal durable (0 if saved or already saved, 1 if rejected without touching the store); the original document is never written. open-take returns 0 only if the saved check reproduces, and 2 if it no longer does.
note FILM NOTE [--recorded=R] [--budget=N] transforms a director's note into data and returns bounded options verified with check-film (0 if there are options or a recorded proposal passes, 2 if there are no options, if the note demands moving the locked instant —it asks for an editorial decision without emitting a patch— or if the loop stops by repetition or budget, 1 if the note or the responses do not meet the contract). --recorded replays recorded proposals from a local file, with no network nor agent; the film is never written.
sound FILM DEST.wav [--marks=PATH] publishes a guide WAV track PCM s16le at 48 kHz stereo with a 20 ms pulse at each mark; without --marks the marks are the cuts (shot starts except the first) and with --marks the assembly-clock frames of a JSON [576, 720] or {"marks": [576, 720]} rule, validated against the duration. Each frame's onset is exact round-half-even (no floats nor accumulation) of frame*48000*inverse rate: at 24 fps, F576→1152000 and F720→1440000. guide admits [--sound] [--marks=PATH] and also publishes <guide>.sound.wav next to the MP4, never muxed inside (an AAC would shift the onset); without --sound the guide is the usual one, with no audio nor track, and --marks without --sound is rejected.
narration mix FILM CUES.json VOICE GUIDE.mp4 DEST.mp4 mixes one authorized local PCM voice asset (48 kHz s16le WAV; `-` with --guide-only for the pulses-only guide mix) and the SAI-015 timing pulses at every cue start over the existing cut, publishes DEST.mp4 with the guide video stream copied and the mix as AAC plus the `<dest>.mixed.wav` and `<dest>.vtt` sidecars, and returns saiakera.narration.v1 with drift, coverage and bounded references: cues resolve from absolute montage frames with the sound round-half-even rule (at 24 fps F36/F84/F96 start at samples 72000/168000/192000), so a world hold or a cut cannot shift speech or subtitles; gains are declared permille, clipping saturates and is counted, and the muxed artifact is probed for its AAC priming and decoded back, every cue pulse checked within one video frame at the film rate (24 fps and 30000/1001 exercised). Zero-length, overlapping or out-of-range cues, and oversized or malformed voices, are rejected before anything is published; a cancelled operation retains the prior valid output. narration correct MUXED.mp4 OLD.vtt CORRECTIONS.json NEW.vtt rewrites only the named cue texts with identical timings (saiakera.narration-correct.v1): the subtitle stays external, so the muxed video and audio streams are reused byte-for-byte (equal digests in the report). No TTS provider, cloud upload or new player is involved.
lesson plan BRIEF.json [--font=PATH] plans the 60 s / 24 fps Kubernetes Service lesson from one typed brief (saiakera.k8s-service-lesson.v1): six beats over 1,440 frames, one traced request to one eligible Pod with alternatives shown separately (never a fan-out, never a guaranteed round-robin order), an inert highlighted code excerpt, resolved cue endpoints and per-cue safe-area verdicts — with zero encoded images. lesson cues BRIEF.json DEST.json exports the portable saiakera.narration-cues.v1 manifest (usable without any editor or LMS). lesson encode BRIEF.json DEST.mp4 --font=PATH --store=DIR --expires=YYYY-MM-DD submits and executes an explicit local job (vector-render feature only; without it the answer is the typed device_unavailable refusal), rasterizing every frame through the vector plan into the discovered ffmpeg and publishing DEST.mp4 plus DEST.mp4.cues.json; a missing encoder fails the job with encoder_unavailable and publishes no video. The job identity binds the validated brief (traced Pod and cue texts), recipe revision, font bytes, profile and clock beside the --client owner and --date evaluation clock, so a changed Pod, cue or font is a new job and a completed movie replays only with its own cues. lesson verify BRIEF.json MOVIE.mp4 validates the brief before probing or decoding anything, probes dimensions and the 24 fps rate, then streams the movie frame by frame in bounded memory (one frame in flight under a total deadline, extra output rejected early) checking the exact frame count and the measured content against the brief — lesson background, per-beat signatures (fills, selector/trace/alternative arrows, code panel), the selected traced Pod, cue boundaries at 1199/1200/1439 and caption ink in every beat including the final frame; structural and measured checks are reported apart, human readability is not assessed, and each failure names its own code (verify_dimension_mismatch, verify_rate_mismatch, verify_frame_count_mismatch, verify_truncated_stream, verify_deadline_exceeded, verify_decoder_failed, verify_unrelated_movie, verify_beat_order_mismatch, verify_selected_target_mismatch, verify_missing_caption), so six flat colors at a supported size are unrelated content, never an ordered lesson.
lab --compare BEFORE.json AFTER.json REPORT.html compares two revisions of the same assembly, writes the sheet to a new destination (never overwrites an existing one) and publishes the comparison's JSON report to stdout; it returns 0 if the sheet was generated, even if the compared revisions have failures, and 1 if usage is incorrect, an input is missing or the destination already exists. Without --compare, lab SCENE REPORT.html keeps its usual behavior.
lab --director FILM REPORT.html writes the Director View (SAI-079) of one film revision to a new destination and publishes its JSON report to stdout; lab --director --compare BEFORE.json AFTER.json REPORT.html writes the two-take Director View with affected-shot impact. The sheet shows shots, declared subjects with their SAI-077 verdicts, the first failure, measured occlusions and a bounded contact sheet whose frames synchronize RGB, top-view and actor-mask images of the same montage frame with the frame/time overlay burned into each image; declared subjects this surface cannot measure stay unknown, never pass. Sampling charges the shared operation budget and embedded frames are capped. The two-take sheet also embeds a bounded alternatives index (saiakera.director-alternatives.v1): one keyboard selection names the same review frame in both candidates with their native verdicts, and a side without a retained measure is reported as not measured, never as zero; when the browser exposes WebMCP (navigator.modelContext) the page registers only saiakera_inspect_alternative and saiakera_select_review_frame against the loaded report, and without it the offline comparison is unchanged (SAI-160); it returns 0 if the sheet was generated, even when verdicts fail, and 1 on usage, input, budget or destination errors.
package FILM SHOT DEST [--take ID|--toma ID | --original] [--store[=DIR]] [--expected-revision=R] [--sound|--sonido] [--marks=PATH|--marcas=RUTA] | package FILM SHOT DEST ENDS --patch PATCH [--expected-revision=R] | package --validate DIR [--expected-revision=R]
package writes a new local package (never overwrites an existing destination) with the effective assembly's guide, three real key images of the shot interval, the measurements and a versioned manifest (saiakera.package.v1) with film, revision, shot, take, rate, interval, camera, use permissions, provenance with no machine paths and the Blake3 hash of each file; audio goes as a channel (guide.sound.wav) only with --sound, and the maps channel declares absent with reason, never silently. Reproducible key images (first, critical, last) always fall inside the interval and carry their frame, shot and world coordinates. A package is declared only from the original (ensayo), from an accepted store take (aprobada) or from an unaccepted patch checked in memory (ensayo): an unaccepted proposal is never declared approved. With --expected-revision, a mismatch with the packaged assembly's revision aborts before creating anything or delivering (stale_revision). package --validate moves nowhere and reads the manifest as found: it checks contained relative paths and hashes, the key images inside the interval and, only if the expected revision is provided, freshness; without it, freshness stays declared unverified. Without --store it uses .saiakera-takes; --original and --take are mutually exclusive. Scope by artifact (SAI-125): package and package --validate check only this Film package — the guide, key images and measurements of the named shot and the manifest hashes/interval — and both reports carry that scope in their `scope` field ("Film evidence only"). That success does not resolve or certify a modules Assembly scene, an articulated rig/clip, or a rehearsal MP4/manifest; use modules for the articulated rehearsal. Neither result validates the other, and neither is director approval.
modules SCENE [--preview PATH] [--frame=N] measures one modules Assembly scene: the resolved pose at the sampled world frame (--frame; the static pose without it), the actor-union visibility measurement of its declared subject and, with --preview, a rendered still. The report's measurement is technical evidence for that scene only, never director approval. modules REHEARSAL --rehearsal DEST.mp4 instead consumes a rehearsal document (scene + film + one camera per shot — a bare scene is rejected), checks pre-codec cut continuity and key samples before encoding, and publishes the MP4 with its own manifest (saiakera.ensayo-manifest.v1), which seals a finish receipt (saiakera.finish-receipt.v1: requested look vs effective pass applied at encode, artifact digest and evidence scope; legacy manifests without it read as no receipt and decoded-interval credit is verified separately, GPU look pass NOT_RUN); its report carries the scope ("Rehearsal technical evidence only"), and passed/warnings judge that technical continuity alone. Three verdicts stay independent (SAI-206): static visibility (measurement.passed, scene/base camera at the static pose), required cut continuity (ensayo.required_cut_passed; the v1 ensayo.passed is its alias) and film coverage (ensayo.film_coverage). Exit policy: still-only exits 0/2 by static visibility; movie mode exits 0/2 by required cut continuity alone — moving only the base camera keeps the same result for an identical movie, and a reversed required cut exits 2 naming both cut frames (F..→F.. in ensayo.avisos/cortes); probe or input failures exit 1 with nothing published. Migration: measurement.passed was mixed with the cut verdict in movie mode before SAI-206; read exit_passed (or required_cut_passed in movie mode) for the exit signal — still-only consumers are unaffected. Pixel provenance: measurement counts come from the static preview draw; cortes[].samples counts come from each shot camera's pre-codec draw at that sampled boundary frame; film_coverage.sampled_ranges are the only frames measured for continuity and unobserved_ranges were encoded without a cut sample, never measured. Scope by artifact (SAI-125): modules checks only the Assembly scene or rehearsal document it was given. It does not check Film packages, check-film patches or Puerto briefs: inspect/plan/check own briefs, film/frame/repair/check-film own Film documents, and package owns Film packages. Hint — Assembly versus Rehearsal: `assembly` (montaje) is a different artifact, the edited-source manifest and export record; it neither renders the rehearsal nor seals the Film package, and the rehearsal MP4 does not validate an assembly manifest.
glb SUBJECT.json [--view=detailed|simplified] [--at=SECONDS [--clip=N]] measures a declared subject (box or self-contained local GLB) and publishes its measure to stdout (0 if the measure is emitted; 1 if usage, declaration or resource are invalid, with an error naming the subject and no partial measure). Without --view the measure is the detailed one, the natural one of a GLB subject (it imports the resource with the default budget, bounded before measuring); --view=simplified measures the fallback box without reading the .glb, with the same pose and a single primitive. A box subject measures equally in both views. The .glb path declared in the JSON resolves relative to the declaration file's directory (an absolute path is used as is): declaration and resource may live together in the same directory and the command run from another. The detailed measure keeps the declared path and identifies the resource by its content blake3 hash: replacing the bytes under the same name changes the hash. With --at=SECONDS (or --at SECONDS) the command samples the articulated pose of a GLB subject and publishes the posed measure to stdout as JSON with measure, clip, time, marker and joint_positions fields (0 if emitted; 1 with the structured GlbError and empty stdout if sampling is rejected, with no partial measure): LINEAR and STEP subset over translation/rotation/scale, declared tolerance 1e-4 m; CUBICSPLINE, the weights path, a duplicated channel or an animated Matrix node fail when sampling that clip, naming resource and channel. Without --clip, --at=0 certifies the rest pose (null clip) and --at greater than 0 samples the first declared clip (index 0), with an error if the resource declares no clips; --clip=N asks for that index and fails if it does not exist. --view=simplified admits no --at and --clip without --at is also rejected; without --at the behavior is the usual SAI-026 one. The resource's rasterized silhouette stays out of this command (NOT_RUN).
blind runs the blind protocol (SAI-017) over the modules::blind API and publishes the JSON report to stdout (0 success; 1 incorrect usage, invalid input or protocol error —with its stable response_required, response_exists, revelation_already_delivered, cut_not_aligned, destination_exists… codes in the error JSON—; 2 only in --validate with valid:false). build REHEARSAL DEST writes a blind package with the first projection [0, cut), neutral questions and neutral manifest; the cut must fall on a shot boundary. rest REHEARSAL CUSTODY generates the rest of the montage in the operator's custody, outside the package. response PACKAGE TEXT writes the viewer's free response before delivering the rest; a second write or one after delivery is rejected. deliver PACKAGE CUSTODY copies the rest into the package only with a saved prior response. compare PACKAGE TEXT writes the before/after hypothesis only after delivery. --validate PACKAGE admits no suboperation nor flags and checks integrity and seal order. --view chooses the encoding appearance (neutral by default, no effects; blue-night with modules' defaults). Provenance defaults to synthetic with a CLI demo description: nobody declares themselves human silently, human only if --provenance-kind=human is explicitly passed. The real blind session is later run by a context-free person over the verified package; this command does not act as viewer.
style assigns declared visual appearance without advancing the reveal (SAI-029) and publishes the JSON report to stdout (0 success; 1 incorrect usage, invalid declaration or anti-spoiler guard —with its stable code in the error JSON—). The declaration (saiakera.estilo.v1) carries a catalogue of local images with relative path, declared provenance, role (style|scene|subject), declared instant in the world clock of the rehearsal and an appearance recipe (base, anchors, fog density, seed); inputs must already exist when previewing or attaching. preview\|attach REHEARSAL DECLARATION REPORT.html\|MANIFEST.json [--cut=N|--corte=N] renders/attaches with the selected image, anchor, fog, seed and instant, publishing the report or the style manifest (both saiakera.estilo-*.v1) to new destinations only. compare BEFORE.json AFTER.json declares the pair (before, after) of two style reports of the same rehearsal and publishes the comparison JSON (saiakera.estilo-comparacion.v1) to stdout: identity (ids, frames, pose, state, coverage and blocker) and the declared appearance difference in light (seed, instant, fog and amber), with the anti-spoiler guard as check: a pixel difference is never a geometric verdict. The before report must be style-free (no declared appearance, no fog, no amber) and the after one must declare a recipe; a declared appearance already in the before is rejected —it is no longer the base— and every field mismatch is named in the error. Roles are declared data: nothing is inferred from file names and the declared instant is never edited in silence.
request CATALOG.json REQUEST.json [--date=YYYY-MM-DD] prepares locally (SAI-031) the plan of a request against the declared catalogue and publishes the RequestPlan JSON to stdout: 0 if the plan is emitted, including incompatible and unverified verdicts as result —they are plan data, not execution errors—; 1 if usage or input are invalid (unreadable files, broken JSON, catalogue or request not meeting the contract, invalid date). The plan declares the catalog, request and budget checks as data (no silent conversion of a mismatch into a zero budget), names the material that would be needed outside catalogue or budget and puts the request in the queue as data, with no network, provider calls nor public sending. --date (default: today's UTC date) is the only date injected; legacy: peticion.
received imports the guide into the local store (SAI-034) and publishes the JSON report to stdout (0 success; 1 incorrect usage, invalid input or invalid guide —with its stable code in the error JSON—; 2 only in compare when the guide and the received take differ beyond the declared tolerance). import GUIDE.mp4 RECEIVED.mp4 RECORD_DIR [--provenance-origin=TEXT|--procedencia-origen=TEXTO] [--provenance-declares=TEXT|--procedencia-declara=TEXTO] [--guide-manifest=PATH|--guia-manifiesto=RUTA] copies the received MP4 by content (never moves or overwrites the guide), measures it by decoding and writes its immutable record in RECORD_DIR (index.json, never overwritten): identity and hashes of both files, measured rate/geometry, declared provenance and the record's own hash, so any later change is detected. compare GUIDE.mp4 RECORD_DIR|RECEIVED.mp4 [--annotation=FILE] [--guide-manifest=PATH] compares the guide with the recorded copy (48x27 hash and MAE distance, declared threshold) and publishes saiakera.recibida-comparacion.v1 with per-frame identical/different, counts and MAE percentiles; a guide manifest, if provided, contrasts the declared cuts and frame count. classify RECORD_DIR GUIDE.mp4 --class=CLASS [--text=TEXT] [--guide-manifest=PATH] registers the human classification (temporal_offset|subject_absent|subject_duplicated|different_camera|other; legacy: desfase_temporal|sujeto_ausente|sujeto_duplicado|camara_distinta|otro) in its own file, never overwriting the record. reject RECORD_DIR GUIDE.mp4 [--reason=TEXT] [--guide-manifest=PATH] rejects with an explicit reason on record. viewer RECORD_DIR GUIDE.mp4 REPORT.html writes the visual sheet (first failure per shot, the two sides of each cut and the classification, with the guide's frames as images) to a new destination and returns 2 if the record is already rejected. previous RECORD_DIR publishes the acceptance history of a take (pending|accepted|rejected) with the reason of each state change. Legacy spelling suboperations: importar|import, clasificar|classify, rechazar|reject, visor|viewer, previo|previous (legacy: recibida).
budget evaluates a budget offer against a request locally (SAI-032) and publishes the JSON report to stdout (0 success, including insufficient verdicts as result; 1 incorrect usage or invalid input). With --simulated|--simulada it evaluates a request against a simulated offer. --date (default: today's UTC date) is the only date injected. Legacy spelling: presupuesto.
assembly substitutes a shot of an assembly and exports honestly (SAI-035) and publishes JSON reports to stdout (0 success; 1 incorrect usage, invalid declaration or broken contract —with their stable codes in the error JSON—). build DECLARATION.json MANIFEST.json measures each declared source (decoding) and publishes the initial versioned manifest (saiakera.montaje.v1) to a new destination. substitute MANIFEST.json SHOT SOURCE.json NEW.json [--kind=local|guide|received [--identity=ID] | --kind=local|guia|recibida] [--normalize=resample_rate,scale_crop_geometry,adjust_duration --declared-by=WHO --reason=TEXT | --normalizar=remuestrear_tasa,escalar_recortar_geometria,ajustar_duracion --declared-by=QUIEN --motivo=TEXTO] publishes a new manifest version pointing SHOT at the approved source (with a received take, the record rules: identity, directory and hash are verified by measuring): with no incompatibilities the source enters as is; with a rate, geometry or duration incompatibility it requires the declared normalization decision covering each one, with numbers. revert MANIFEST.json NEW.json publishes a new version restoring the previous manifest's sources, verifying its hash and touching nothing. junctions MANIFEST.json EXPORTED.mp4 SHOT reviews both cuts of SHOT comparing neighboring frames with received's method. export MANIFEST.json DEST.mp4 exports to a new MP4, reusing the stream when the source is already compatible (rate, geometry, duration and H.264 codec) and re-encoding when there is registered normalization or the codec is not copyable, with the reason in the per-segment report (saiakera.montaje-export.v1) published next to the video (<dest>.montaje-export.json); the sidecar track, if the assembly declares one, is copied as <dest>.sound.wav with its onsets verified at their exact samples, never muxed into the MP4. No destination is ever overwritten and no source is opened for writing. Legacy spellings: montaje, sustituir|substitute, revertir|revert, uniones|junctions, exportar|export, --normalizar|--normalize with values remuestrear_tasa|resample_rate, escalar_recortar_geometria|scale_crop_geometry, ajustar_duracion|adjust_duration.
authorization manages a local spending authorization (SAI-033) and publishes JSON reports to stdout (0 success; 1 incorrect usage, invalid input or rejected operation —with its stable code in the error JSON—). open DIR --limit=AMOUNT:UNIT creates the store and declares the initial limit (for example 20:credits); the directory is only created new. authorize DIR INTENTION.json registers a spending intention with its typed amount and destination account, leaving it pending. send DIR OPERATION [--provider=ok|timeout|rejected] simulates the provider response (ok|timeout|rejected; legacy: rechazo) and records it; with no --provider the simulated response is timeout (no sending, no real provider), and an operation already answered is not sent again. reconcile DIR OPERATION [--response=ID] contrasts the stored provider response with the one reported (default: the same): confirmed|rejected (legacy: confirmada|rechazada) updates the state, and a mismatch stays pending with a discrepancy record. cancel DIR OPERATION --reason=CODE records a cancellation with reason (legacy: --motivo=CODIGO). state DIR [--limit=AMOUNT:UNIT] [--date=YYYY-MM-DD] [--client=ID] publishes the store's current state: ledger with committed and pending amounts, operations with dates, and declared limit and validity. Amounts are exact integers with declared unit, never floats converted in silence. Legacy spellings: autorizacion, abrir|open, autorizar|authorize, enviar|send, conciliar|reconcile, cancelar|cancel, estado|state, --tope|--limit, --proveedor|--provider, --resultado|--result, --respuesta|--response, --cliente|--client, --fecha|--date.
processing executes a declared processing (SAI-036) and publishes JSON reports to stdout (0 success; 1 incorrect usage, invalid declaration or broken contract —with their stable codes in the error JSON—). execute PROCESSING_DIR LEDGER_DIR DECLARATION.json --result=RESULT.mp4 [--provider=ok|timeout|rejected|pending[:N]] [--reconcile] [--limit=AMOUNT:UNIT] [--date=YYYY-MM-DD] is the only operation that closes a sending: it requests authorization over the declared catalog and request, sends with the programmed provider response (ok|timeout|rejected|pending[:N]; legacy: rechazo|pendiente[:N]; bare pending|pendiente means 2 queries; default pending:1; no real provider), reconciles when --reconcile|--conciliar is declared (default: no reconcile, and the pending operation stays declared in the ledger), and a retry of the same intent from another directory never sends again while the common ledger holds the operation uncertain or confirmed: it reports that same state until explicit reconciliation (SAI-128) and, only with a confirmed payment and a registered license/permission, copies the material to the result destination with its hash verified. Without authorization, license or result --result|--resultado, nothing is sent and the result file is not created. state PROCESSING_DIR publishes the processing's current state: ledger, operations and payments (credits_in_cents, no floats), materials with provenance and license and the declared permission. --limit|--tope and --date|--fecha are the authorized limit and the only date injected (default: today's UTC today). Legacy spellings: tramite, ejecutar|execute, estado|state, --proveedor|--provider, --conciliar|--reconcile, --resultado|--result.
environment replaces the environment keeping the interior (SAI-030) and publishes JSON reports to stdout (0 success; 1 incorrect usage, invalid declaration or broken contract —with their stable codes in the error JSON—). compose DECLARATION.json DEST.mp4 [--fps=NUM/DEN] composes locally keeping the source's opaque interior (gray >=128) over a new background: the declaration fixes source (with provenance and optional license), mask, background, output rate and, when rates differ, the explicit temporal correspondence table (who declares it and why); without that table a different rate is rejected naming each rate, and a mask of another duration, geometry or shifted in time is rejected naming the measured values. It publishes the composite losslessly (libx264rgb, qp 0) and its sidecar report <dest>.entorno.json citing provenance, license, applied correspondence and region verification (exact interior before compression and after decoding, exterior faithful to the background), classified composicion_local_interna: the interior is exact by construction and the source, mask and background are never opened for writing nor changed. export REPORT.json DEST.mp4 reads a composition's sidecar report and, only if the registered license authorizes external use, copies the verified composite to a new destination citing provenance and license in its <dest>.entorno-export.json report; without authorization it creates neither the clip nor its report. Video-only scope: the mask is provided by the operator (gray ≥128 is kept interior), with no automatic segmentation nor biometrics, and no audio track is read nor kept (NOT_RUN audio). No source is opened for writing and no destination is overwritten. Legacy spellings: entorno, componer|compose, exportar|export.
version [--json] | --version prints the package version and build revision (saiakera.version.v1 with --json; one plain line otherwise; the revision is the git HEAD captured at build time, or unknown when built without a checkout). capabilities [--json] lists every dispatchable CLI command -- canonical English name, legacy Spanish aliases and suboperations -- derived from the shared command registry (saiakera.discovery in the library), plus the MCP tools only when built with --features mcp (saiakera.capabilities.v1); no separate catalog is maintained. capabilities also publishes the cinematic operations registry and the shared limits object (SAI-064), the same limits saiakera_discover publishes over MCP; --route and --describe answers carry the one isolated-route projection (SAI-203: saiakera.isolated-route.v1 -- not_compiled, compiled, configured, authorized or verified, callable only at verified; below verified an isolated brief selects the portable direct route and constructs no sandbox environment, and with no endpoint configured or verified offline the live leg stays NOT_RUN); doctor's mcp_configuration check derives from the same registry and fails only if it stops matching. doctor [--json] runs read-only checks with stable codes -- binary_version (required), ffmpeg, ffprobe, mcp_configuration and disk_space, each pass|warn|fail with a required flag -- probes PATH with -version and df, and writes nothing; ffmpeg/ffprobe are optional for most commands, so their absence is warn (required: false), never a report failure. Findings are data: an emitted doctor report is exit 0 even with warn/fail checks; usage errors are exit 1 with the structured {code, message, path} error on stderr. SAI-211 bounded probes: a provider passes only when its -version run exits successfully within the deadline and bounded output and its first complete line is that program's own version line; printed plausibility from a failed process, missing/malformed/truncated/excessive output and timeouts are warn with a stable reason (provider_exit_failed, provider_identity_mismatch, provider_output_missing, provider_output_malformed, provider_output_truncated, provider_output_excessive, provider_timeout, provider_not_found), never a pass, and the v1 fields (schema, name, version, build_revision, overall, checks with code/status/required/message/version) are preserved. doctor --for GUIDE.mp4 [--json] adds guide_encoder (the exact libx264 name must appear as an encoder name in the -encoders listing under one resolved ffmpeg identity; descriptions and longer names such as libx264rgb do not count) and an additive guide object (encoding, verification, sibling_wav) without rendering, network or writes; the sibling WAV is the native PCM track and is never reported as a track muxed into the MP4 (muxed_track: false). With explicit --verify it encodes a tiny synthetic guide (64x64, 12 frames, libx264/yuv420p MP4) in private temporary storage, inspects container format, pixel profile and decoded frame count with the selected verifier (ffprobe when trusted, otherwise the ffmpeg decoder, reported as not independent) and removes the synthetic file on every exit; a listing alone never passes verification. With only ffprobe absent, encoding and independent verification are reported separately (independent_verification warns verifier_unavailable); with FFmpeg absent the report still describes the working plan/clock and the native PCM WAV capability. doctor --for lesson.encode [--font=PATH] [--json] adds the ordered lesson readiness assessment (saiakera.lesson-doctor.v1) as the additive lesson object plus the lesson_build_support, lesson_font and lesson_encoder rows, without rendering, network or writes: build support (device_unavailable) is named before the font leg (the explicitly supplied --font file is classified missing_font when absent and font_unusable when its bytes do not parse; with no --font the font is missing_font, and fonts are never searched for or downloaded) and before the exact libx264 encoder leg (encoder_unavailable), later legs report not_checked, next_action repeats the first failure's exact local remedy, and portable plan/cues stay available in every build.
init --template puerto [DIR] creates a usable project in a NEW directory (default ./puerto) from the puerto example embedded in the binary, so no source checkout is needed: puerto.json, the near.json patch example, a README quickstart and the .saiakera-complete marker written last (saiakera.init.v1). demo [DIR] runs the embedded Puerto and two-view examples into a NEW output directory (default ./saiakera-demo) and nothing outside it: the three inputs, the measured puerto-inspect.json / puerto-plan.json / two-views-film.json reports, demo-report.json (saiakera.demo.v1), a README and the marker; the guide video (guide.mp4 + manifest, the base shot as written) is encoded only when ffmpeg is found on PATH, otherwise the step is declared not_run with reason ffmpeg_not_found_on_path and no video is faked. An existing destination is rejected untouched (destination_exists); both commands publish through the atomic directory claim, so a handled error — cancellation or budget exhaustion included — rolls the whole directory back and certifies nothing. Emitted init/demo reports are exit 0, findings included as data; usage, input and destination errors are exit 1 with the structured {code, message, path} error on stderr.
tools (SAI-214) pins the external guide provider pair per project without ever owning the binaries. `tools plan --for guide.mp4 [--project DIR] [--json]` is read-only and offline: it reports the requested profile (data-only `saiakera.tools.json` in the project, or the fixed guide default libx264/fast/crf 17/yuv420p/mp4), every ffmpeg pair candidate on PATH as compatible or rejected with ownership, size, license, origin and impact, and the lock state; execution directives, URLs, local paths and credentials in `saiakera.tools.json` are rejected with stable reasons and nothing they name is executed, ambiguous compatible pairs are reported and never chosen silently, and incompatible requested profiles are rejected rather than substituted. `tools adopt --for guide.mp4 --ffmpeg PATH [--ffprobe PATH] [--project DIR] [--origin=system|user-local|managed [--artifact-digest=HEX]]` explicitly pins the named pair into `saiakera.tools.lock.json` (platform, version lines, sizes, Blake3 digests, provenance; no host paths or credentials), marking observed-only system/user providers non-restorable without a trusted artifact digest; external binaries are probed and hashed, never modified. `tools sync --locked --offline [--for guide.mp4] [--project DIR]` validates the locked pair verbatim on PATH without resolving another version or using the network, with distinct codes/next actions for missing, changed and wrong-platform binaries, and never writes project files. When a guide's project lock names a pair, the guide encodes only through that pair matched by digest in any PATH order (its manifest and report carry the `saiakera.provider-resolution.v1` receipt; the pair digest is the jobs backend binding via `provider_bound_backend_name`), and stops with the exact locked mismatch otherwise. `tools install --for guide.mp4 --catalog PATH [--from SOURCE] [--cache DIR] [--project DIR] [--maintenance-grant] [--plan] [--json]` (SAI-215) is the only maintenance surface: under an explicit maintenance grant it verifies a catalog-approved FFmpeg/FFprobe bundle (local directory, local `.tar`, `file://`, or loopback `http://` fixture source) end to end — authenticated metadata digest, bundle digest, component digests, archive-entry safety, expiry/revocation, platform and license policy — shows origin/version/license/size/affected operations/recovery before activation (`--plan` shows it and writes nothing), stages privately in the per-user cache (never shell/sudo/global PATH/external providers), runs the real profile probe on the staged pair, and commits version directory, active selection and project lock in recoverable order, so a crash keeps one working selection and no partial executable. A `managed` lock then resolves and syncs (`tools sync --locked --offline --cache DIR`) verbatim from that cache with zero requests; a missing cache fails explicitly with `managed_cache_missing`. Doctor, recipes, MCP and guest surfaces hold no maintenance grant and can never trigger an install. `tools outdated --catalog PATH [--from SOURCE] [--cache DIR] [--project DIR]... [--json]` and `tools update ffmpeg --plan --catalog PATH ...` (SAI-216) are read-only checks over the managed store: they verify the catalog candidate like an install, inventory the current cached pair and the candidate through the shared capability cache, and show current/candidate version, source, download size, trust changes and gained/lost operations per affected registered project (a project whose managed lock names another bundle), plus the `plan_digest` an apply must present; checking never updates a lock, the active selection or a binary and renders zero world samples. `tools update ffmpeg --apply --plan-digest=HEX --maintenance-grant --catalog PATH ...` requires the maintenance grant and that exact reviewed digest over unchanged inputs (candidate, catalog, active selection, project locks, date): it refuses a stale plan (`managed_plan_stale`), a lost required capability (`managed_capability_lost`, for example a newer build without `libx264rgb` while the rgb-master profile needs it), a non-newer candidate (`managed_downgrade_unsupported`) and revoked content, then reuses the private staging and probes every promised profile (guide default, rgb-master, narration AAC) on the staged pair before switching version directory, active selection and each named project's lock, recording a history receipt (`saiakera.managed-update-receipt.v1`) in the cache that subsequent jobs bind to through their provider pair digest; jobs already bound to the previous pair keep resolving it because old version directories are never deleted. `tools update ffmpeg --rollback [--to=HEX] --maintenance-grant [--cache DIR] [--project DIR]... [--json]` restores the prior authorized lock and artifact fully offline (zero requests) from a cached version, refusing a revoked or expired rollback target with an actionable explanation and leaving the active selection untouched; a crash or a concurrent activation keeps one working selection and a re-run completes the switch. `tools remove ffmpeg --plan [--bundle=HEX|--version=VER] [--cache DIR] [--project DIR]... [--job-store DIR]... [--json]` and `tools gc [--dry-run] [--cache DIR] [--project DIR]... [--job-store DIR]... [--json]` (SAI-217) are the read-only retirement plans over the same private store: they list every cached version as retained or removable with reasons (active selection, rollback target, project pin, active or stale job lease, unknown ownership, unreachable reference, unverified contents, path outside the managed root), affected operations, pinning projects, live job leases and expected recoverable bytes, plus the `plan_digest` an apply must present. `tools remove ffmpeg --apply --bundle=HEX|--version=VER --plan-digest=HEX --maintenance-grant ...` removes only the selected unused version; `tools gc --apply --plan-digest=HEX --maintenance-grant ...` removes every version still removable at the recheck. Both require the maintenance grant and that exact reviewed digest, recheck all references under the managed cache lock (a concurrent maintenance holder, a newly acquired job lease, a moved pin or any changed input refuses with `managed_plan_stale`, `managed_install_in_progress` or `managed_version_retained`, removing nothing), reject symlinked or substituted contents and paths outside the managed root, delete only regular allowlisted files inside the version directory, record a `remove` history receipt per version and report actual bytes reclaimed with the active selection preserved; repeating a completed removal reports `already_removed`, and a removed version is restored by reinstalling its approved bundle with `tools install`. Retirement never touches system or PATH providers.

resources and cancellation (SAI-048): JSON/text inputs are bounded to 16 MiB and GLB resources to the importer's 64 MiB budget before parsing (the SAI-039 codes input_too_large, invalid_input, sample_budget_exceeded and constraint_violation are unchanged; a v1 brief beyond 5760 samples is sample_budget_exceeded). The covered long operations — inspect, plan, check, diagnose, still or rgb with a patch, film, repair, check-film, note (one context for its repair and every verification), guide encoding and the MCP measuring tools — charge every measured frame to one shared per-operation budget (default 120000 frame-measures) and consult a cooperative cancellation token at each frame boundary; an abort exits 1 with the structured operation_cancelled or operation_budget_exceeded code, publishes nothing and certifies nothing. MCP stdio messages are bounded to 1048576 bytes excluding the newline (message_too_large, rejected before dispatch; saiakera_discover publishes the limits). No shell signal handler is wired and no new crate was added: killing the process still publishes nothing, because publication follows computation through temp-and-link. Not yet under the shared budget: lab's internal sweep, takes accept and open-take rechecks, and the modules, package, received, style, blind, assembly, environment, sound and processing paths, which keep their per-input caps; MCP cancellation arriving mid-computation is not interrupted (single-threaded ordered loop; pre-dispatch cancellation is honored). init and demo (SAI-053) run under the same shared context: demo charges its inspect, plan and film sweeps and its guide encode to it and declares the charged frames in its report; init consults the token between writes; an abort in either rolls the claimed directory back whole and certifies nothing.
job manages local render jobs (SAI-159) over a persistent store directory and publishes JSON reports to stdout (0 success; 1 incorrect usage, invalid intention or rejected operation —with its stable JobError code in the error JSON—; never 2). submit binds base revision, backend, input digest and quota to one stable job id and reserves the quota once; replaying the same intention returns the existing job, and a changed input under the same idempotency key conflicts. With --run it also renders locally to completion (fake-render-v1 deterministic, or cpu-render-v1 drawing the one declared view) and returns the job view with its artifact handle and publication receipt; without it the job stays accepted until job run DIR JOB executes or resumes it. status publishes the saiakera.jobs-report.v1 view (accepted, running, unknown, cancelled, failed or complete). cancel records an explicit cancellation: repeated cancellation is a safe no-op, a completed job keeps its artifact, and a grant held for status alone can never cancel. --client names the owning principal (default local-owner) and only its jobs are visible; --cap declares the store quota cap AMOUNT:UNIT (default 1000000000:frames) and must match an existing store; --date|--fecha injects the evaluation date (default real UTC at this boundary). No provider, network or paid call exists on the local backend paths; the comfy-image-v1 backend (SAI-225, see `media`) is the one exception and talks only to the adopted loopback endpoint. Legacy spellings: trabajo, enviar|submit, ejecutar|run, estado|status, cancelar|cancel, --motivo|--reason, --fecha|--date, --cliente|--client.
media (SAI-225) adopts an existing local ComfyUI endpoint read-only (loopback HTTP only; --endpoint, else SAIAKERA_COMFY_ENDPOINT, else http://127.0.0.1:8188) and renders one headless image through the existing job store: media doctor probes with GETs only and reports available/unavailable/incompatible as data (exit 0), so a missing ComfyUI never affects the base installation. media image submits and executes with the store's quota, idempotency and grants (no new scheduler), publishing the verified artifact with its jobs receipt plus comfy evidence (server version, prompt id, workflow digest, duration); a disconnect after submit reconciles by deterministic client id instead of resending, and cancelling the job (job cancel) abandons polling locally without ever calling the server's global interrupt. media catalog search returns one bounded page (limit clamped to 50) and media catalog describe one resource card, both under the canonical catalog revision (blake3 of the sorted server document; a mismatched --expected-revision is comfy_catalog_stale): declared, observed, installed, obtainable, compatible, verified (always false from presence alone) and authorized stay separate, missing model/node/node-package requirements are bounded diagnostics, unknown custom types are preserved verbatim, and an oversized or absent catalog endpoint is a bounded refusal. media prompt validate (SAI-228) validates one composed graph file (or stdin with -) against the authoritative catalog revision without executing anything, emitting bounded diagnostics plus the declared node-package/model requirements beside the workflow digest (graph seeds stay exact u64; job submission keeps its v1 seed cap), and media image --workflow=- reads the graph from stdin. media blueprint import (SAI-229) imports one API prompt or visual workflow document separately (--kind=api|visual, auto-detected from the document shape when omitted) into a blueprint record that preserves the source verbatim beside the compiled API graph, expands supported subgraphs, and refuses unsupported frontend-only behavior (muted or bypassed nodes, App Mode bindings, group nodes, unbound subgraph ports) with bounded actionable diagnostics instead of dropping fields; media blueprint compose rewires two imported fragments through explicit named ports under stable remapped ids, retaining both sources and the dependency manifest. The catalog snapshot comes from --catalog=FILE (a served /object_info document), --catalog=none (snapshot-less, requirements stay unknown), or a live fetch from the adopted endpoint; nothing is submitted or executed by import or compose. media deps plan (SAI-230) delegates node mapping to comfy-cli node deps-in-workflow when the pinned tool is present (otherwise the plan degrades honestly), compares the declared requirements against the catalog with dynamic requirements marked unknown, attributes incompatible exact node pins as conflicts with separate profiles proposed instead of a silent choice, and digests the declared active environment before and after without mutating it; media deps lock captures the aggregate runtime lock for a reviewed plan digest by resolving with upstream uv in staging and referencing the native uv.lock by exact-byte digest beside wheel identities/hashes, node pack versions, model digests or unknowns, Python/Torch/platform provenance and license status — it never invents or rewrites a uv.lock, and storage/activation stay out of scope. media recipe (SAI-231) runs versioned recipes over that capability without conflating the two: media recipe describe publishes the typed descriptor (inputs, outputs, template digest, declared requirements in the shared graph-requirements shape, recipe-declared paid node classes) with readiness (ready/blocked/unknown, missing models, nodes and unauthorized paid nodes kept separate) without installing or running anything; media recipe plan compiles one typed request (short semantic --prompt, --model, seed/steps/cfg/size, explicit --authorized, optional --runtime-lock-digest) into a declarative plan bound by its plan digest beside the bound workflow and the catalog revision it was authored against, refusing a missing model, an invalid bound graph, a stale expected revision or an unauthorized paid node before compiling; media recipe run re-validates the plan before any effect (digest, recipe version, bound-workflow identity, run-time paid authorizations, catalog-revision staleness, model presence, graph validity — a refusal writes no store and submits nothing) and otherwise executes it through the same job store as media image. The same describe/plan operation publishes through the SDK and MCP discovery (comfy_recipe_describe/comfy_recipe_plan fields); execution stays on the CLI/SDK job transports. media install (SAI-232) provisions that server privately and headlessly from a pinned plan: media install plan is read-only and offline, observing the pinned comfy-cli 1.33.0 (version plus install help) and uv, and digesting the approved minimal profile (ComfyUI v0.49.3 commit plus the SD1.5 checkpoint), the download/disk budgets and the target store; media install apply requires --maintenance-grant and that exact reviewed plan digest, then drives comfy install --fast-deps (the uv route) against an explicit private workspace under a sanitized environment — no active global venv, global Python or implicit recent workspace, no drivers or elevation — stages in the private store, probes the staged tree through the same doctor/catalog door, and commits version directory, active selection and history in crash-recoverable order, refusing over-budget or mis-versioned stages with the active runtime unchanged; media install status reports the retained generations read-only (an empty store is a report, so the CPU baseline stays usable without Python) and media install rollback restores a retained generation fully offline under the same grant. Install apply/rollback stay on this CLI maintenance surface; MCP and SDK publish plan/status read-only. media update (SAI-234) manages a ComfyUI runtime update over that same store: media update plan is read-only (the nested install plan plus the current generation's exact environment references under one reviewed digest), media update reconcile --maintenance-grant clears stale stages and completes a crash-lost history receipt before any retry without ever guessing an activation, media update apply --plan-digest=HEX --maintenance-grant reconciles first, stages the candidate separately, verifies the staged catalog and portrait-recipe smoke plus the capability diff (a lost required capability, a failed smoke or a failed stage never activates and keeps the known-good runtime), and only then activates through the shared version/active/history commit with the previous generation retained for bound jobs, and media update rollback [--to=HEX] --maintenance-grant restores a retained generation fully offline reporting its exact environment references (commit, Python, torch, toolchain, catalog revision, checkpoint digests) from its own manifest — never a Manager snapshot — with no global interrupt and no mutation outside the private store; optional --model-profile/--model-workspace rewrites the workspace extra_model_paths.yaml at the same verified shared blobs. Update apply/rollback/reconcile stay on this CLI maintenance surface; MCP publishes the update plan read-only. media models (SAI-233) shares verified model artifacts across compatible runtime profiles in that private store: one immutable Blake3-pinned blob under models/shared/<role>/<blake3>/<filename> is referenced by every bound profile through a generated extra_model_paths.yaml (never copied per profile), user-owned external models are registered read-only in place (hashed, never moved or deleted) and referenced by directory, downloads are bounded and resumable from a retained partial and publish atomically only after size+digest verification with the declared license acceptance recorded (CreativeML OpenRAIL-M for the SD1.5 checkpoint) and no credentials in reports, and media models gc --dry-run classifies models retained by profile bindings, project pin files (saiakera-models.json), live ComfyUI job leases and external ownership before an apply under grant+digest deletes only the removable remainder. media profiles (SAI-235) pin one reusable creative profile: model roles with exact artifact digests and licenses, custom node-pack pins, Python requirements and recipe dependencies resolved offline against that shared store and the exact SAI-230 platform lock reference — missing or incompatible resources are reported per entry (ready/blocked/degraded), nothing is installed automatically and no weights are loaded in Rust; save retains immutable revisions under a maintenance grant and rollback restores a retained revision fully offline. media package (SAI-240) publishes one reusable creative package for a clean agent consumer: bounded directory discovery plus offline validation and preview (SAI-231 compile, execution not_run, runtime not_observed) over a typed manifest binding recipe, blueprint, model lock by digest, lock references and a license inventory — installing only through the typed SAI-232/SAI-230 plan routes, never scripts.
"#;

/// The `schema` report (SAI-064): the shared discovery schema
/// map plus this binary's director-note types, which live only
/// here. Every shared key is byte-identical to what the MCP
/// surface publishes from the same registry map.
fn schema_value() -> serde_json::Value {
    let mut schemas = discovery::schema_values();
    for (name, value) in [
        (
            "director_note",
            serde_json::to_value(schemars::schema_for!(DirectorNote))
                .expect("a generated schema serializes"),
        ),
        (
            "recorded_proposals",
            serde_json::to_value(schemars::schema_for!(RecordedProposals))
                .expect("a generated schema serializes"),
        ),
        (
            "note_report",
            serde_json::to_value(schemars::schema_for!(NoteReport))
                .expect("a generated schema serializes"),
        ),
    ] {
        schemas.insert(name.to_string(), value);
    }
    serde_json::Value::Object(schemas)
}

/// Structured value of a cinematic core error (SAI-064), or
/// `None` for any other error. The cinematic adapter returns
/// these types boxed, so the CLI renders the same
/// `{"error": {"code", "message"}}` shape (and the same stable
/// codes) the MCP surface returns for the same failure.
fn cinematic_error_value(error: &(dyn Error + 'static)) -> Option<serde_json::Value> {
    macro_rules! downcast {
        ($ty:ty) => {
            error.downcast_ref::<$ty>().map(|err| json!(err))
        };
    }
    downcast!(saiakera::cinematic_composition::CompositionError)
        .or_else(|| downcast!(saiakera::cinematic_context::ContextError))
        .or_else(|| downcast!(saiakera::narrative_continuity::ContinuityError))
        .or_else(|| downcast!(saiakera::creative_proposal::ProposalError))
}

/// Parses a `job` amount flag (`AMOUNT:UNIT`); a bare number or
/// an empty unit is usage (1), never a silent number.
fn job_amount(text: &str, flag: &str) -> Result<budget::Amount, Box<dyn Error>> {
    let (amount, unit) = text.split_once(':').ok_or_else(|| {
        usage_error(
            format!("{flag} «{text}» is not AMOUNT:UNIT (for example 120:frames)"),
            "job",
        )
    })?;
    let amount_value: u64 = amount.trim().parse().map_err(|_| {
        usage_error(
            format!("{flag} «{text}» is not a non-negative integer amount"),
            "job",
        )
    })?;
    if unit.is_empty() || unit.chars().any(|c| c.is_whitespace()) {
        return Err(usage_error(
            format!("{flag} «{text}» has an empty unit or one with spaces"),
            "job",
        ));
    }
    Ok(budget::Amount {
        amount_value,
        unit: unit.to_string(),
    })
}

/// SAI-159: local render jobs over `saiakera::jobs`. Subcommands:
/// `submit DIR --backend=NAME --base-revision=R --idempotency-key=K
/// --frame=N --count=N --fps=N --end-cm=N --quota=AMOUNT:UNIT
/// --expires=YYYY-MM-DD [--date=YYYY-MM-DD] [--client=ID]
/// [--cap=AMOUNT:UNIT] [--run]` (legacy: enviar DIR ...);
/// `run DIR JOB [--date=..] [--client=..] [--cap=..]` resumes one
/// job (legacy: ejecutar); `status DIR JOB [--client=..]
/// [--cap=..]` (legacy: estado); `cancel DIR JOB --reason=CODE
/// [--date=..] [--client=..] [--cap=..]` (legacy: cancelar).
/// The store project identity binds to the canonical jobs
/// directory; `--cap` defaults to the jobs default cap and must
/// match an existing store. Reports go to stdout (0 success;
/// 1 usage, input or rejected operation with the structured
/// JobError; never 2). The evaluation date defaults to real UTC
/// at this host boundary; the library API never reads the clock.
#[allow(clippy::too_many_lines)]
/// `lesson` (SAI-189): plan, cue export, explicit local-job
/// encode and independent decode verification of the narrated
/// Kubernetes Service lesson. `plan`/`cues`/`verify` need no
/// rasterizer; `encode` re-plans through the caller's font
/// file and refuses typed `device_unavailable` without the
/// `vector-render` feature, and `encoder_unavailable` (never
/// a complete-looking video) when ffmpeg lacks libx264.
fn run_lesson(args: &[String]) -> Result<bool, Box<dyn Error>> {
    const USAGE: &str = "Usage: lesson plan BRIEF.json [--font=PATH] | lesson cues BRIEF.json DEST.json | lesson encode BRIEF.json DEST.mp4 --font=PATH --store=DIR --expires=YYYY-MM-DD [--date=YYYY-MM-DD] [--client=ID] [--cap=AMOUNT:UNIT] | lesson verify BRIEF.json MOVIE.mp4. Try saiakera help";
    let usage = || usage_error(USAGE.to_string(), "lesson");
    let Some(sub) = args.get(1) else {
        return Err(usage());
    };
    let mut positional: Vec<String> = Vec::new();
    let mut font: Option<String> = None;
    let mut store_dir: Option<String> = None;
    let mut expires: Option<String> = None;
    let mut date: Option<String> = None;
    let mut client: Option<String> = None;
    let mut cap: Option<saiakera::budget::Amount> = None;
    for arg in &args[2..] {
        if let Some(value) = arg.strip_prefix("--font=") {
            font = Some(value.to_string());
        } else if let Some(value) = arg.strip_prefix("--store=") {
            store_dir = Some(value.to_string());
        } else if let Some(value) = arg.strip_prefix("--expires=") {
            expires = Some(value.to_string());
        // SAI-197 (AC3): the installed command normalizes the
        // documented English --date/--client to --fecha/--cliente
        // before dispatch, so lesson must accept both spellings
        // or its documented flags are a usage error.
        } else if let Some(value) = arg
            .strip_prefix("--date=")
            .or_else(|| arg.strip_prefix("--fecha="))
        {
            date = Some(value.to_string());
        } else if let Some(value) = arg
            .strip_prefix("--client=")
            .or_else(|| arg.strip_prefix("--cliente="))
        {
            client = Some(value.to_string());
        } else if let Some(value) = arg.strip_prefix("--cap=") {
            let (amount, unit) = value.split_once(':').ok_or_else(usage)?;
            let amount: u64 = amount.parse().map_err(|_| usage())?;
            cap = Some(saiakera::budget::Amount {
                amount_value: amount,
                unit: unit.to_string(),
            });
        } else if arg.starts_with("--") {
            return Err(usage());
        } else {
            positional.push(arg.clone());
        }
    }
    let read_brief = |path: &str| -> Result<lesson::LessonBrief, Box<dyn Error>> {
        let bytes = fs::read(path).map_err(|e| format!("cannot read {path}: {e}"))?;
        if bytes.len() as u64 > saiakera::discovery::MAX_INPUT_BYTES {
            return Err(Box::new(lesson::LessonError {
                code: saiakera::film::INPUT_TOO_LARGE,
                message: format!("{} exceeds the input maximum", path),
                field: Some(path.to_string()),
            }));
        }
        let brief: lesson::LessonBrief = serde_json::from_slice(&bytes)
            .map_err(|e| format!("{path} is not a lesson brief: {e}"))?;
        Ok(brief)
    };
    match sub.as_str() {
        "plan" => {
            if positional.len() != 1 {
                return Err(usage());
            }
            let brief = read_brief(&positional[0])?;
            #[cfg(feature = "vector-render")]
            let plan = match &font {
                Some(font_path) => {
                    let fonts = lesson_font_set(font_path)?;
                    let label = Path::new(font_path)
                        .file_name()
                        .map(|name| format!("font:{}", name.to_string_lossy()))
                        .unwrap_or_else(|| "font".to_string());
                    lesson::direct_lesson_named(brief, &fonts, &label)?
                }
                None => lesson::direct_lesson_declared(brief)?,
            };
            #[cfg(not(feature = "vector-render"))]
            let plan = {
                if font.is_some() {
                    // A font file without the rasterizer feature
                    // cannot shape through real glyphs: the
                    // explicit absence is the typed refusal.
                    return Err(Box::new(lesson::LessonError {
                        code: saiakera::vector::DEVICE_UNAVAILABLE,
                        message: "planning through a font file needs the vector-render feature; omit --font for the declared measurer".into(),
                        field: Some("font".into()),
                    }));
                }
                lesson::direct_lesson_declared(brief)?
            };
            emit(lesson::lesson_report(&plan))?;
            Ok(true)
        }
        "cues" => {
            if positional.len() != 2 {
                return Err(usage());
            }
            let brief = read_brief(&positional[0])?;
            let plan = lesson::direct_lesson_declared(brief)?;
            let manifest = lesson::export_cue_manifest(&plan);
            saiakera::publish::publish_bytes(Path::new(&positional[1]), manifest.as_bytes())?;
            emit(json!({
                "schema": saiakera::narration::CUES_SCHEMA,
                "film": lesson::FILM_ID,
                "cues": plan.cues.len(),
                "dest": positional[1],
                "portable": true,
            }))?;
            Ok(true)
        }
        "encode" => {
            if positional.len() != 2 {
                return Err(usage());
            }
            #[cfg(feature = "vector-render")]
            {
                let brief = read_brief(&positional[0])?;
                let font_path = font.ok_or_else(usage)?;
                let store = store_dir.ok_or_else(usage)?;
                let expires_on = expires.ok_or_else(usage)?;
                let on = date.unwrap_or_else(|| expires_on.clone());
                let owner = client.unwrap_or_else(|| "director".to_string());
                let cap = cap.unwrap_or(saiakera::budget::Amount {
                    amount_value: 100_000,
                    unit: "frame".into(),
                });
                let fonts = lesson_font_set(&font_path)?;
                let mut backend = lesson::LessonBackend::new(&brief, fonts)?;
                let rasterized = backend.frames_rasterized();
                let intention = backend.intention(
                    "k8s-service-lesson",
                    owner.clone(),
                    lesson::source_revision(),
                    expires_on,
                );
                let store =
                    saiakera::jobs::JobStore::open(Path::new(&store), "k8s-service-lesson", cap)?;
                let grant = saiakera::jobs::JobGrant::owner(owner);
                let submitted = store.submit(&intention, &grant, &on)?;
                let ctx = operation_ctx();
                let mut hook = |_: saiakera::jobs::ExecPoint| Ok(());
                let done = store.execute(
                    &submitted.view.job_id,
                    &grant,
                    &mut backend,
                    &ctx,
                    &on,
                    &mut hook,
                )?;
                // SAI-197: publish the picture/cues pair only
                // when the receipt is this execution's own and
                // the executed job is the submitted material
                // (backend-bound fingerprint). A stale or
                // foreign completion publishes nothing.
                saiakera::jobs::verify_receipt(&done.receipt, &done.handle)?;
                if done.view.job_id != submitted.view.job_id
                    || done.view.backend != submitted.view.backend
                {
                    return Err(Box::new(saiakera::jobs::JobError {
                        code: saiakera::jobs::RECEIPT_MISMATCH,
                        message: "the executed job does not correspond to the submitted lesson material; refusing to publish a mismatched picture/cues pair".into(),
                        path: Some("job_id".into()),
                    }));
                }
                let opened = store.open_artifact(&done.handle, &grant, &on)?;
                let bytes = fs::read(&opened)?;
                saiakera::publish::publish_bytes(Path::new(&positional[1]), &bytes)?;
                let plan = lesson::direct_lesson_declared(brief)?;
                let cues_dest = format!("{}.cues.json", positional[1]);
                saiakera::publish::publish_bytes(
                    Path::new(&cues_dest),
                    lesson::export_cue_manifest(&plan).as_bytes(),
                )?;
                emit(json!({
                    "schema": "saiakera.k8s-service-lesson-encode.v1",
                    "job_id": done.view.job_id,
                    "material_fingerprint": backend.material_fingerprint(),
                    "state": done.view.state.name(),
                    "frames_rasterized": rasterized.load(std::sync::atomic::Ordering::SeqCst),
                    "frames_encoded": lesson::FRAMES,
                    "dest": positional[1],
                    "cues_dest": cues_dest,
                }))?;
                Ok(true)
            }
            #[cfg(not(feature = "vector-render"))]
            {
                let _ = (&store_dir, &expires, &date, &client, &cap);
                lesson::require_device()?;
                unreachable!("require_device refuses without the feature")
            }
        }
        "verify" => {
            if positional.len() != 2 {
                return Err(usage());
            }
            // SAI-198: verification validates the brief before
            // probing or decoding, probes dimensions/rate,
            // then streams frames in bounded memory checking
            // measured content against the brief (see
            // `lesson::verify_movie`). The movie is never
            // collected in memory here.
            let brief = read_brief(&positional[0])?;
            let report =
                lesson::verify_movie(&brief, Path::new(&positional[1]), lesson::VERIFY_DEADLINE)?;
            let passed = report.passed;
            emit(report)?;
            Ok(passed)
        }
        _ => Err(usage()),
    }
}

#[cfg(feature = "vector-render")]
fn lesson_font_set(path: &str) -> Result<saiakera::vector::render::FontSet, Box<dyn Error>> {
    let bytes = fs::read(path).map_err(|e| format!("cannot read font {path}: {e}"))?;
    let mut fonts = saiakera::vector::render::FontSet::new();
    fonts.add_bytes(lesson::FONT_ID, bytes);
    Ok(fonts)
}

/// SAI-225: headless ComfyUI images over `saiakera::media_comfy`
/// and the existing job store. `doctor` probes the adopted
/// loopback endpoint read-only (findings are data, exit 0);
/// `image` submits and executes one image intention with the
/// store's quota, idempotency and grants, publishing the
/// verified artifact, its jobs receipt and comfy evidence.
/// SAI-227 adds `catalog search|describe`: the same adopted
/// endpoint's node/model catalog as one bounded page or one
/// card under its catalog revision, read-only. SAI-228 adds
/// `prompt validate`: one composed graph validated against
/// that authoritative revision without executing anything,
/// and `--workflow=-` stdin graphs for `image`. SAI-229 adds
/// `blueprint import|compose`: API/visual documents imported
/// separately with sources preserved and supported subgraphs
/// expanded, and two fragments composed through explicit
/// named ports under stable remapped ids. SAI-230 adds
/// `deps plan|lock`: node mapping delegated to comfy-cli
/// `deps-in-workflow` (compared with the catalog) and
/// Python resolution delegated to `uv`, captured as an
/// aggregate runtime lock referencing the native lock by
/// digest; incompatible pins refuse as attributed
/// conflicts and no active environment is mutated.
/// SAI-231 adds `recipe describe|plan|run`: a versioned
/// media recipe over the same capability — typed descriptor
/// with readiness, a declarative digest-bound plan compiled
/// from typed inputs, and gated execution through the same
/// job store (stale, model-missing and paid-unauthorized
/// plans refuse before the store is touched).
/// The store project identity derives from the canonical
/// directory exactly as in `run_job`, so `job status` and
/// `job cancel` see media jobs too. Reports go to stdout
/// (0 success; 1 usage or rejected operation with the stable
/// error code; never 2, except doctor findings which are 0).
fn media_config_from(
    endpoint: Option<String>,
    timeout_ms: Option<u64>,
    poll_ms: Option<u64>,
    poll_timeout_ms: Option<u64>,
) -> Result<saiakera::media_comfy::ComfyConfig, Box<dyn Error>> {
    let endpoint = match endpoint {
        Some(text) => text,
        None => match std::env::var(saiakera::media_comfy::ENDPOINT_ENV) {
            Ok(text) if !text.trim().is_empty() => text.trim().to_string(),
            _ => saiakera::media_comfy::DEFAULT_ENDPOINT.to_string(),
        },
    };
    Ok(saiakera::media_comfy::ComfyConfig::with_timeouts(
        &endpoint,
        Duration::from_millis(timeout_ms.unwrap_or(10_000)),
        Duration::from_millis(poll_ms.unwrap_or(250)),
        Duration::from_millis(poll_timeout_ms.unwrap_or(900_000)),
    )?)
}

/// SAI-229 blueprint snapshot resolution: `--catalog=FILE`
/// builds one from the served `/object_info` text in that
/// file (document order included), `--catalog=none` imports
/// snapshot-less (requirements stay `unknown`), and no flag
/// fetches one live from the adopted endpoint (GET probes
/// only, exactly like `media prompt validate`).
fn media_blueprint_snapshot(
    catalog: Option<String>,
    config: &saiakera::media_comfy::ComfyConfig,
) -> Result<Option<saiakera::media_comfy::ComfyCatalogSnapshot>, Box<dyn Error>> {
    match catalog {
        Some(text) if text == "none" => Ok(None),
        Some(path) => {
            let text = fs::read_to_string(&path).map_err(|e| {
                usage_error(
                    format!("media blueprint --catalog {path} cannot be read: {e}"),
                    "media",
                )
            })?;
            Ok(Some(
                saiakera::media_comfy::ComfyCatalogSnapshot::from_object_info_text(&text)?,
            ))
        }
        None => Ok(Some(saiakera::media_comfy::fetch_catalog_snapshot(config)?)),
    }
}

/// SAI-231 recipe snapshot resolution: `--catalog=FILE`
/// builds one from the served `/object_info` text in that
/// file, `--catalog=none` stays snapshot-less (readiness and
/// requirements stay `unknown`), and no flag fetches one live
/// from the adopted endpoint (GET probes only, exactly like
/// `media blueprint`).
fn media_recipe_snapshot(
    catalog: Option<String>,
    config: &saiakera::media_comfy::ComfyConfig,
) -> Result<Option<saiakera::media_comfy::ComfyCatalogSnapshot>, Box<dyn Error>> {
    match catalog {
        Some(text) if text == "none" => Ok(None),
        Some(path) => {
            let text = fs::read_to_string(&path).map_err(|e| {
                usage_error(
                    format!("media recipe --catalog {path} cannot be read: {e}"),
                    "media",
                )
            })?;
            Ok(Some(
                saiakera::media_comfy::ComfyCatalogSnapshot::from_object_info_text(&text)?,
            ))
        }
        None => Ok(Some(saiakera::media_comfy::fetch_catalog_snapshot(config)?)),
    }
}

/// SAI-231: the descriptor one `--recipe=ID` names (default
/// the shipped portrait recipe); an unknown id is the stable
/// `comfy_recipe_unknown` refusal, never a silent substitution.
fn media_recipe_by_id(
    id: Option<String>,
) -> Result<saiakera::media_recipe::MediaRecipeDescriptor, Box<dyn Error>> {
    let id = id.unwrap_or_else(|| saiakera::media_recipe::PORTRAIT_RECIPE_ID.to_string());
    saiakera::media_recipe::recipe_by_id(&id).ok_or_else(|| {
        Box::new(saiakera::jobs::JobError {
            code: saiakera::media_recipe::COMFY_RECIPE_UNKNOWN,
            message: format!(
                "recipe \"{id}\" is not shipped by this build; shipped recipes: {}",
                saiakera::media_recipe::media_recipes()
                    .iter()
                    .map(|recipe| recipe.recipe_id.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            path: Some("recipe".to_string()),
        }) as Box<dyn Error>
    })
}

/// SAI-230: declared requirements for one `media deps`
/// workflow file. The SAI-229 blueprint import derives
/// them (with the snapshot when `--catalog` was given);
/// when import refuses the document (for example
/// frontend-only behavior deps mapping does not need),
/// the raw node types are carried as `unknown`
/// requirements and the refusal is named — never
/// upgraded to observed.
fn media_deps_requirements(
    path: &Path,
    snapshot: Option<&saiakera::media_comfy::ComfyCatalogSnapshot>,
) -> Result<saiakera::media_comfy::ComfyGraphRequirements, Box<dyn Error>> {
    let bytes = fs::read(path).map_err(|e| {
        usage_error(
            format!("media deps workflow {} cannot be read: {e}", path.display()),
            "media",
        )
    })?;
    if bytes.len() > 4 * 1024 * 1024 {
        return Err(usage_error(
            format!(
                "media deps workflow {} is {} bytes, over the 4 MiB bound",
                path.display(),
                bytes.len()
            ),
            "media",
        ));
    }
    let doc: serde_json::Value = serde_json::from_slice(&bytes).map_err(|e| {
        usage_error(
            format!("media deps workflow {} is not JSON: {e}", path.display()),
            "media",
        )
    })?;
    let imported = if doc.get("nodes").is_some() {
        saiakera::media_comfy::import_visual_workflow(&doc, snapshot, None)
    } else {
        saiakera::media_comfy::import_api_prompt(&doc, snapshot, None)
    };
    match imported {
        Ok(blueprint) => Ok(blueprint.requirements),
        Err(error) => {
            let code = error.code().to_string();
            let mut nodes = Vec::new();
            if let Some(list) = doc.get("nodes").and_then(serde_json::Value::as_array) {
                for (index, node) in list.iter().enumerate() {
                    if let Some(class_type) = node.get("type").and_then(serde_json::Value::as_str)
                        && !class_type.is_empty()
                    {
                        let node_id = match node.get("id") {
                            Some(serde_json::Value::String(text)) => text.clone(),
                            Some(serde_json::Value::Number(number)) => number.to_string(),
                            _ => index.to_string(),
                        };
                        nodes.push(saiakera::media_comfy::ComfyGraphNodeRequirement {
                            node_id,
                            class_type: class_type.to_string(),
                            python_module: None,
                            status: "unknown".to_string(),
                        });
                    }
                }
            } else if let Some(map) = doc.as_object() {
                for (node_id, node) in map {
                    if let Some(class_type) =
                        node.get("class_type").and_then(serde_json::Value::as_str)
                        && !class_type.is_empty()
                    {
                        nodes.push(saiakera::media_comfy::ComfyGraphNodeRequirement {
                            node_id: node_id.clone(),
                            class_type: class_type.to_string(),
                            python_module: None,
                            status: "unknown".to_string(),
                        });
                    }
                }
            }
            Ok(saiakera::media_comfy::ComfyGraphRequirements {
                schema: saiakera::media_comfy::COMFY_GRAPH_REQUIREMENTS_SCHEMA.to_string(),
                catalog_revision: snapshot
                    .map(|s| s.revision().to_string())
                    .unwrap_or_default(),
                nodes,
                node_packages: Vec::new(),
                models: vec![saiakera::media_comfy::ComfyGraphModelRequirement {
                    name: None,
                    status: "unknown".to_string(),
                    detail: format!(
                        "model requirements unresolved: blueprint import refused ({code})"
                    ),
                }],
                unresolved: vec![format!(
                    "blueprint import refused ({code}); raw node types only, statuses unknown"
                )],
            })
        }
    }
}

fn run_media(args: &[String]) -> Result<bool, Box<dyn Error>> {
    use saiakera::media_comfy::{ComfyImageMaterial, ImageParams};
    const USAGE: &str = "Usage: media doctor [--endpoint=URL] [--timeout-ms=N] | media image STORE --prompt=TEXT [--negative=TEXT] [--model=NAME] [--seed=N] [--steps=N] [--cfg=N] [--width=N] [--height=N] [--workflow=FILE|-] --idempotency-key=K --expires=YYYY-MM-DD [--endpoint=URL] [--quota=AMOUNT:UNIT] [--date=YYYY-MM-DD] [--client=ID] [--cap=AMOUNT:UNIT] [--timeout-ms=N] [--poll-ms=N] [--poll-timeout-ms=N] | media catalog search [--query=TEXT] [--kind=node|model] [--limit=N] [--offset=N] [--expected-revision=HEX] [--required-models=A,B] [--required-nodes=A,B] [--required-node-packages=A,B] [--authorized=A,B] [--endpoint=URL] [--timeout-ms=N] | media catalog describe ID [--expected-revision=HEX] [--required-models=A,B] [--required-nodes=A,B] [--required-node-packages=A,B] [--authorized=A,B] [--endpoint=URL] [--timeout-ms=N] | media prompt validate FILE|- [--expected-revision=HEX] [--endpoint=URL] [--timeout-ms=N] | media blueprint import FILE|- [--kind=api|visual] [--catalog=FILE|none] [--expected-revision=HEX] [--endpoint=URL] [--timeout-ms=N] | media blueprint compose LEFT.json RIGHT.json --names=left,right [--connect=FROMFRAG:FROMPORT>TOFRAG:TONODE.TOINPUT,...] [--catalog=FILE|none] [--expected-revision=HEX] [--endpoint=URL] [--timeout-ms=N] | media deps plan WORKFLOW.json... [--pins=PACK@VERSION,...] [--requirements=REQ,...] [--catalog=FILE|none] [--comfy-cli=PATH] [--uv=PATH] [--workspace=PATH] [--mode=remote|local|cache] [--active-env=DIR] [--model-dir=DIR] [--platform=TEXT] [--python=VER] [--torch=VER] [--timeout-ms=N] | media deps lock WORKFLOW.json... --plan-digest=HEX [--pins=PACK@VERSION,...] [--requirements=REQ,...] [--catalog=FILE|none] [--comfy-cli=PATH] [--uv=PATH] [--workspace=PATH] [--mode=remote|local|cache] [--active-env=DIR] [--model-dir=DIR] [--platform=TEXT] [--python=VER] [--torch=VER] [--timeout-ms=N] | media recipe describe [--recipe=ID] [--catalog=FILE|none] [--model=NAME] [--authorized=A,B] [--endpoint=URL] [--timeout-ms=N] | media recipe plan --prompt=TEXT --model=NAME [--recipe=ID] [--negative=TEXT] [--seed=N] [--steps=N] [--cfg=N] [--width=N] [--height=N] [--catalog=FILE|none] [--expected-revision=HEX] [--authorized=A,B] [--runtime-lock-digest=HEX] [--endpoint=URL] [--timeout-ms=N] | media recipe run PLAN.json STORE --idempotency-key=K --expires=YYYY-MM-DD [--catalog=FILE|none] [--authorized=A,B] [--endpoint=URL] [--quota=AMOUNT:UNIT] [--date=YYYY-MM-DD] [--client=ID] [--cap=AMOUNT:UNIT] [--timeout-ms=N] [--poll-ms=N] [--poll-timeout-ms=N] | media install plan [--cache=DIR] [--comfy-cli=PATH] [--uv=PATH] [--download-budget=N] [--disk-budget=N] [--timeout-ms=N] | media install apply --plan-digest=HEX --maintenance-grant [--cache=DIR] [--comfy-cli=PATH] [--uv=PATH] [--download-budget=N] [--disk-budget=N] [--timeout-ms=N] [--date=YYYY-MM-DD] | media install status [--cache=DIR] | media install rollback [--to=HEX] --maintenance-grant [--cache=DIR] [--date=YYYY-MM-DD] | media update plan [--cache=DIR] [--comfy-cli=PATH] [--uv=PATH] [--download-budget=N] [--disk-budget=N] | media update apply --plan-digest=HEX --maintenance-grant [--cache=DIR] [--comfy-cli=PATH] [--uv=PATH] [--download-budget=N] [--disk-budget=N] [--model-profile=ID --model-workspace=DIR] [--timeout-ms=N] [--date=YYYY-MM-DD] | media update rollback [--to=HEX] --maintenance-grant [--cache=DIR] [--model-profile=ID --model-workspace=DIR] [--date=YYYY-MM-DD] | media update reconcile --maintenance-grant [--cache=DIR] [--date=YYYY-MM-DD] | media models plan --cache=DIR --file=NAME --role=ROLE --blake3=HEX [--size=N] --license=TEXT [--license-accepted] --source-file=PATH|--source=URL --download-budget=N | media models download --plan-digest=HEX --maintenance-grant --cache=DIR --file=NAME --role=ROLE --blake3=HEX [--size=N] --license=TEXT --license-accepted --source-file=PATH|--source=URL --download-budget=N [--date=YYYY-MM-DD] | media models register-external --path=FILE --role=ROLE --license=TEXT --license-accepted [--blake3=HEX] --maintenance-grant [--cache=DIR] [--date=YYYY-MM-DD] | media models bind --profile=ID --blake3=HEX [--role=ROLE] --maintenance-grant [--cache=DIR] | media models unbind --profile=ID --blake3=HEX --maintenance-grant [--cache=DIR] | media models map --profile=ID --workspace=DIR --maintenance-grant [--cache=DIR] | media models status [--cache=DIR] | media models gc --dry-run [--cache=DIR] [--projects=DIR,...] [--job-stores=DIR,...] [--date=YYYY-MM-DD] | media models gc --apply --plan-digest=HEX --maintenance-grant [--cache=DIR] [--projects=DIR,...] [--job-stores=DIR,...] [--date=YYYY-MM-DD] | media profiles resolve --profile-file=FILE [--cache=DIR] [--runtime-lock=FILE] [--catalog=FILE|none] | media profiles save --profile-file=FILE --maintenance-grant [--cache=DIR] [--date=YYYY-MM-DD] | media profiles rollback --profile=ID --to=VERSION --maintenance-grant [--cache=DIR] [--date=YYYY-MM-DD] | media profiles active --profile=ID [--cache=DIR] | media package validate DIR | media package preview DIR [--catalog=FILE|none]. Try saiakera help";
    let first = args.first().map(String::as_str).unwrap_or_default();
    let (sub, rest): (String, &[String]) = if first == "catalog"
        || first == "prompt"
        || first == "blueprint"
        || first == "deps"
        || first == "install"
        || first == "models"
        || first == "profiles"
        || first == "recipe"
        || first == "package"
        || first == "update"
    {
        let nested = args.get(1).map(String::as_str).unwrap_or_default();
        (format!("{first} {nested}"), &args[args.len().min(2)..])
    } else {
        (first.to_string(), &args[args.len().min(1)..])
    };
    let sub = sub.as_str();
    let mut positional: Vec<String> = Vec::new();
    let mut flags: std::collections::HashMap<String, String> = std::collections::HashMap::new();
    let mut i = 0;
    while i < rest.len() {
        let arg = &rest[i];
        let (name, inline) = match arg.split_once('=') {
            Some((n, v)) if n.starts_with("--") => (n.to_string(), Some(v.to_string())),
            _ => (arg.clone(), None),
        };
        let known = matches!(
            name.as_str(),
            "--prompt"
                | "--negative"
                | "--model"
                | "--seed"
                | "--steps"
                | "--cfg"
                | "--width"
                | "--height"
                | "--workflow"
                | "--endpoint"
                | "--idempotency-key"
                | "--expires"
                | "--quota"
                | "--cap"
                | "--fecha"
                | "--date"
                | "--cliente"
                | "--client"
                | "--timeout-ms"
                | "--poll-ms"
                | "--poll-timeout-ms"
                | "--query"
                | "--kind"
                | "--limit"
                | "--tope"
                | "--offset"
                | "--expected-revision"
                | "--required-models"
                | "--required-nodes"
                | "--required-node-packages"
                | "--authorized"
                | "--catalog"
                | "--names"
                | "--connect"
                | "--pins"
                | "--requirements"
                | "--comfy-cli"
                | "--uv"
                | "--workspace"
                | "--mode"
                | "--active-env"
                | "--model-dir"
                | "--platform"
                | "--python"
                | "--torch"
                | "--plan-digest"
                | "--recipe"
                | "--runtime-lock-digest"
                | "--maintenance-grant"
                | "--cache"
                | "--download-budget"
                | "--disk-budget"
                | "--to"
                | "--file"
                | "--role"
                | "--blake3"
                | "--size"
                | "--license"
                | "--license-accepted"
                | "--source"
                | "--source-file"
                | "--profile"
                | "--path"
                | "--projects"
                | "--job-stores"
                | "--dry-run"
                | "--apply"
                | "--profile-file"
                | "--runtime-lock"
        );
        if name.starts_with("--") {
            if !known {
                return Err(usage_error(
                    format!("media {sub} does not admit {name}; try saiakera help"),
                    "media",
                ));
            }
            let value = if matches!(
                name.as_str(),
                "--maintenance-grant" | "--license-accepted" | "--dry-run" | "--apply"
            ) && inline.is_none()
            {
                "true".to_string()
            } else {
                match inline {
                    Some(v) => v,
                    None => {
                        i += 1;
                        rest.get(i).cloned().unwrap_or_default()
                    }
                }
            };
            if value.is_empty() || flags.insert(name.clone(), value).is_some() {
                return Err(usage_error(USAGE.to_string(), "media"));
            }
        } else {
            positional.push(arg.clone());
        }
        i += 1;
    }
    let get =
        |names: &[&str]| -> Option<String> { names.iter().find_map(|n| flags.get(*n).cloned()) };
    let usage = || usage_error(USAGE.to_string(), "media");
    let parse_u64 = |flag: &str| -> Result<Option<u64>, Box<dyn Error>> {
        match get(&[flag]) {
            None => Ok(None),
            Some(text) => text
                .trim()
                .parse()
                .map(Some)
                .map_err(|_| usage_error(format!("media {sub} {flag} is invalid"), "media")),
        }
    };
    let config = media_config_from(
        get(&["--endpoint"]),
        parse_u64("--timeout-ms")?,
        parse_u64("--poll-ms")?,
        parse_u64("--poll-timeout-ms")?,
    )?;
    match sub {
        "doctor" => {
            if !positional.is_empty() {
                return Err(usage());
            }
            emit(saiakera::media_comfy::doctor(&config))?;
            Ok(true)
        }
        "image" => {
            if positional.len() != 1 {
                return Err(usage());
            }
            let prompt = get(&["--prompt"]).ok_or_else(|| {
                usage_error("media image requires --prompt=TEXT".to_string(), "media")
            })?;
            let key = get(&["--idempotency-key"]).ok_or_else(|| {
                usage_error(
                    "media image requires --idempotency-key=K".to_string(),
                    "media",
                )
            })?;
            let expires = get(&["--expires"]).ok_or_else(|| {
                usage_error(
                    "media image requires --expires=YYYY-MM-DD".to_string(),
                    "media",
                )
            })?;
            let parse_or = |flag: &str, default: u64| -> Result<u64, Box<dyn Error>> {
                Ok(parse_u64(flag)?.unwrap_or(default))
            };
            // SAI-245: refuse the exact bound, not the u32 edge —
            // 65536 must meet the same seed diagnostic as 2^53+1
            // and u64::MAX, before the workflow is even read.
            let seed_value = parse_or("--seed", 42)?;
            if seed_value > u64::from(u16::MAX) {
                return Err(usage_error(
                    "media image --seed must fit 0..=65535 (v1 generative seed field)".to_string(),
                    "media",
                ));
            }
            let seed = u32::try_from(seed_value).expect("seed bounded to 0..=65535 above");
            let to_u16 = |value: u64, flag: &str| -> Result<u16, Box<dyn Error>> {
                u16::try_from(value)
                    .map_err(|_| usage_error(format!("media {flag} is out of range"), "media"))
            };
            let params = ImageParams {
                seed,
                steps: u32::try_from(parse_or("--steps", 20)?).map_err(|_| {
                    usage_error("media image --steps is out of range".to_string(), "media")
                })?,
                width: to_u16(parse_or("--width", 512)?, "--width")?,
                height: to_u16(parse_or("--height", 512)?, "--height")?,
            };
            let cfg: f64 = match get(&["--cfg"]) {
                None => 7.0,
                Some(text) => text.trim().parse().map_err(|_| {
                    usage_error("media image --cfg is invalid".to_string(), "media")
                })?,
            };
            let workflow = match get(&["--workflow"]) {
                None => saiakera::media_comfy::builtin_workflow(),
                // SAI-228: `--workflow=-` reads the bounded
                // graph document from stdin (the `compare -`
                // pattern), so a composed graph submits
                // without a scratch file.
                Some(path) if path == "-" => {
                    saiakera::media_comfy::load_workflow_reader(std::io::stdin())?
                }
                Some(path) => saiakera::media_comfy::load_workflow_file(Path::new(&path))?,
            };
            let material = ComfyImageMaterial {
                workflow,
                prompt,
                negative_prompt: get(&["--negative"]).unwrap_or_default(),
                model: get(&["--model"]).unwrap_or_default(),
                cfg,
            };
            let cap = match get(&["--cap"]) {
                Some(text) => job_amount(&text, "--cap")?,
                None => saiakera::jobs::default_cap(),
            };
            let quota = match get(&["--quota"]) {
                Some(text) => job_amount(&text, "--quota")?,
                None => budget::Amount {
                    amount_value: 1,
                    unit: cap.unit.clone(),
                },
            };
            let path = Path::new(&positional[0]);
            fs::create_dir_all(path)?;
            let canonical = fs::canonicalize(path)?;
            let project = format!(
                "project-{}",
                &blake3::hash(canonical.to_string_lossy().as_bytes())
                    .to_hex()
                    .as_str()[..32]
            );
            let store = saiakera::jobs::JobStore::open(path, project, cap)?;
            let client_id =
                get(&["--cliente", "--client"]).unwrap_or_else(|| "local-owner".to_string());
            let date = get(&["--fecha", "--date"]).unwrap_or_else(today_utc_yyyy_mm_dd);
            let grant = saiakera::jobs::JobGrant::owner(client_id);
            let ctx = OperationContext::with_default_budget();
            let mut hook = |_: saiakera::jobs::ExecPoint| Ok(());
            let outcome = saiakera::media_comfy::submit_and_execute(
                &store, &grant, &date, &material, params, quota, &expires, &key, config, &ctx,
                &mut hook,
            )?;
            emit(json!({
                "job": outcome.executed.view,
                "receipt": outcome.executed.receipt,
                "handle": outcome.executed.handle,
                "rendered": outcome.executed.rendered,
                "created": outcome.created,
                "comfy": outcome.evidence,
            }))?;
            Ok(true)
        }
        "prompt validate" => {
            // SAI-228: one bounded graph document (file or
            // stdin `-`) validated against the adopted
            // endpoint's authoritative catalog revision. The
            // report is data (exit 0, `valid` flag inside,
            // like the doctor); a stale revision, an absent
            // or oversized catalog and a malformed document
            // are structured errors. Nothing is submitted.
            let forbidden = [
                "--prompt",
                "--negative",
                "--model",
                "--seed",
                "--steps",
                "--cfg",
                "--width",
                "--height",
                "--workflow",
                "--idempotency-key",
                "--expires",
                "--quota",
                "--cap",
                "--poll-ms",
                "--poll-timeout-ms",
                "--query",
                "--kind",
                "--limit",
                "--tope",
                "--offset",
                "--required-models",
                "--required-nodes",
                "--required-node-packages",
                "--authorized",
            ];
            if positional.len() != 1 || forbidden.iter().any(|flag| flags.contains_key(*flag)) {
                return Err(usage());
            }
            let graph = if positional[0] == "-" {
                saiakera::media_comfy::load_workflow_reader(std::io::stdin())?
            } else {
                saiakera::media_comfy::load_workflow_file(Path::new(&positional[0]))?
            };
            let expected = flags.get("--expected-revision").cloned();
            emit(saiakera::media_comfy::validate_prompt_catalog(
                &config,
                &graph,
                expected.as_deref(),
            )?)?;
            Ok(true)
        }
        "blueprint import" | "blueprint compose" => {
            // SAI-229: import one API/visual document (file or
            // stdin `-`) into a preserved-source blueprint, or
            // compose two imported blueprint files through
            // explicit named ports. Refusals are structured
            // blueprint diagnostics on stderr (exit 1); success
            // is the record as data on stdout. Nothing submits.
            let forbidden = [
                "--prompt",
                "--negative",
                "--model",
                "--seed",
                "--steps",
                "--cfg",
                "--width",
                "--height",
                "--workflow",
                "--idempotency-key",
                "--expires",
                "--quota",
                "--cap",
                "--poll-ms",
                "--poll-timeout-ms",
                "--query",
                "--limit",
                "--tope",
                "--offset",
                "--required-models",
                "--required-nodes",
                "--required-node-packages",
                "--authorized",
                "--fecha",
                "--date",
                "--cliente",
                "--client",
            ];
            if forbidden.iter().any(|flag| flags.contains_key(*flag)) {
                return Err(usage());
            }
            let expected = flags.get("--expected-revision").cloned();
            let snapshot = media_blueprint_snapshot(flags.get("--catalog").cloned(), &config)?;
            let load_doc = |path: &str| -> Result<serde_json::Value, Box<dyn Error>> {
                if path == "-" {
                    Ok(saiakera::media_comfy::load_workflow_reader(
                        std::io::stdin(),
                    )?)
                } else {
                    Ok(saiakera::media_comfy::load_workflow_file(Path::new(path))?)
                }
            };
            if sub == "blueprint import" {
                if positional.len() != 1
                    || flags.contains_key("--names")
                    || flags.contains_key("--connect")
                {
                    return Err(usage());
                }
                let doc = load_doc(&positional[0])?;
                let visual = match flags.get("--kind").map(String::as_str) {
                    Some("api") => false,
                    Some("visual") => true,
                    Some(other) => {
                        return Err(usage_error(
                            format!(
                                "media blueprint import --kind={other} is invalid (expected api or visual)"
                            ),
                            "media",
                        ));
                    }
                    None => doc
                        .get("nodes")
                        .and_then(serde_json::Value::as_array)
                        .is_some(),
                };
                let blueprint = if visual {
                    saiakera::media_comfy::import_visual_workflow(
                        &doc,
                        snapshot.as_ref(),
                        expected.as_deref(),
                    )?
                } else {
                    saiakera::media_comfy::import_api_prompt(
                        &doc,
                        snapshot.as_ref(),
                        expected.as_deref(),
                    )?
                };
                emit(blueprint)?;
            } else {
                if positional.len() != 2 || flags.contains_key("--kind") {
                    return Err(usage());
                }
                let names_text = flags.get("--names").ok_or_else(|| {
                    usage_error(
                        "media blueprint compose requires --names=left,right".to_string(),
                        "media",
                    )
                })?;
                let names: Vec<&str> = names_text.split(',').collect();
                if names.len() != 2 || names.iter().any(|name| name.is_empty()) {
                    return Err(usage_error(
                        "media blueprint compose --names must spell exactly two fragment names"
                            .to_string(),
                        "media",
                    ));
                }
                let mut connections: Vec<saiakera::media_comfy::ComfyBlueprintConnection> =
                    Vec::new();
                if let Some(list) = flags.get("--connect") {
                    for entry in list.split(',').filter(|entry| !entry.is_empty()) {
                        let parse_fail = || {
                            usage_error(
                                format!(
                                    "media blueprint compose --connect entry {entry:?} is not FROMFRAG:FROMPORT>TOFRAG:TONODE.TOINPUT"
                                ),
                                "media",
                            )
                        };
                        let (from, to) = entry.split_once('>').ok_or_else(parse_fail)?;
                        let (from_fragment, from_port) =
                            from.split_once(':').ok_or_else(parse_fail)?;
                        let (to_fragment, target) = to.split_once(':').ok_or_else(parse_fail)?;
                        let (to_node_id, to_input) =
                            target.rsplit_once('.').ok_or_else(parse_fail)?;
                        connections.push(saiakera::media_comfy::ComfyBlueprintConnection {
                            from_fragment: from_fragment.to_string(),
                            from_port: from_port.to_string(),
                            to_fragment: to_fragment.to_string(),
                            to_node_id: to_node_id.to_string(),
                            to_input: to_input.to_string(),
                        });
                    }
                }
                let mut blueprints: Vec<saiakera::media_comfy::ComfyBlueprint> = Vec::new();
                for path in &positional {
                    let doc = load_doc(path)?;
                    if doc.get("schema").and_then(serde_json::Value::as_str)
                        != Some(saiakera::media_comfy::COMFY_BLUEPRINT_SCHEMA)
                    {
                        return Err(Box::new(saiakera::media_comfy::ComfyBlueprintError {
                            diagnostics: vec![saiakera::media_comfy::ComfyBlueprintDiagnostic {
                                code: saiakera::media_comfy::COMFY_BLUEPRINT_INVALID_SOURCE
                                    .to_string(),
                                severity: "error".to_string(),
                                node_id: None,
                                field: Some("schema".to_string()),
                                message: format!(
                                    "{path} is not a saiakera.comfy-blueprint.v1 record; import it first with media blueprint import"
                                ),
                            }],
                        }));
                    }
                    blueprints.push(serde_json::from_value(doc).map_err(|e| {
                        usage_error(
                            format!("media blueprint compose {path} does not decode: {e}"),
                            "media",
                        )
                    })?);
                }
                let composed = saiakera::media_comfy::compose_blueprints(
                    names[0],
                    &blueprints[0],
                    names[1],
                    &blueprints[1],
                    &connections,
                    snapshot.as_ref(),
                    expected.as_deref(),
                )?;
                emit(composed)?;
            }
            Ok(true)
        }
        "deps plan" | "deps lock" => {
            // SAI-230: delegate node mapping to comfy-cli
            // `deps-in-workflow` and Python resolution to
            // `uv`. `plan` is data (ready/conflict/
            // degraded, exit 0); `lock` discharges a
            // reviewed plan digest or refuses with its
            // stable code (exit 1). No catalog flag means
            // no catalog comparison (unlike blueprint's
            // live fetch): dependency planning is a local
            // tooling surface and must not need a server.
            let forbidden = [
                "--prompt",
                "--negative",
                "--model",
                "--seed",
                "--steps",
                "--cfg",
                "--width",
                "--height",
                "--workflow",
                "--idempotency-key",
                "--expires",
                "--quota",
                "--cap",
                "--poll-ms",
                "--poll-timeout-ms",
                "--query",
                "--limit",
                "--tope",
                "--offset",
                "--required-models",
                "--required-nodes",
                "--required-node-packages",
                "--authorized",
                "--expected-revision",
                "--kind",
                "--names",
                "--connect",
                "--endpoint",
                "--fecha",
                "--date",
                "--cliente",
                "--client",
            ];
            if forbidden.iter().any(|flag| flags.contains_key(*flag)) {
                return Err(usage());
            }
            if positional.is_empty() {
                return Err(usage());
            }
            if sub == "deps plan" && flags.contains_key("--plan-digest") {
                return Err(usage());
            }
            let snapshot = match flags.get("--catalog") {
                None => None,
                Some(text) if text == "none" => None,
                Some(path) => {
                    let text = fs::read_to_string(path).map_err(|e| {
                        usage_error(
                            format!("media deps --catalog {path} cannot be read: {e}"),
                            "media",
                        )
                    })?;
                    Some(saiakera::media_comfy::ComfyCatalogSnapshot::from_object_info_text(&text)?)
                }
            };
            let csv_list = |flag: &str| -> Vec<String> {
                match flags.get(flag) {
                    None => Vec::new(),
                    Some(text) => text
                        .split(',')
                        .map(str::trim)
                        .filter(|entry| !entry.is_empty())
                        .map(str::to_string)
                        .collect(),
                }
            };
            let mut pins: Vec<saiakera::media_deps::NodePackPin> = Vec::new();
            for entry in csv_list("--pins") {
                let Some((pack, version)) = entry.rsplit_once('@') else {
                    return Err(usage_error(
                        format!("media deps --pins entry {entry:?} is not PACK@VERSION"),
                        "media",
                    ));
                };
                if pack.trim().is_empty() || version.trim().is_empty() {
                    return Err(usage_error(
                        format!("media deps --pins entry {entry:?} is not PACK@VERSION"),
                        "media",
                    ));
                }
                pins.push(saiakera::media_deps::NodePackPin {
                    pack: pack.trim().to_string(),
                    version: version.trim().to_string(),
                });
            }
            let mut sources: Vec<saiakera::media_deps::WorkflowDepSource> = Vec::new();
            let mut seen_profiles: std::collections::BTreeSet<String> =
                std::collections::BTreeSet::new();
            for path_text in &positional {
                let path = Path::new(path_text);
                let profile_id = path
                    .file_stem()
                    .map(|stem| stem.to_string_lossy().into_owned())
                    .unwrap_or_default();
                if profile_id.is_empty() || !seen_profiles.insert(profile_id.clone()) {
                    return Err(usage_error(
                        format!(
                            "media deps workflow {path_text:?} does not name a unique profile id (file stem)"
                        ),
                        "media",
                    ));
                }
                let requirements = media_deps_requirements(path, snapshot.as_ref())?;
                sources.push(saiakera::media_deps::WorkflowDepSource {
                    profile_id,
                    workflow_path: path.to_path_buf(),
                    requirements: Some(requirements),
                    node_pins: pins.clone(),
                    python_requirements: Vec::new(),
                });
            }
            let mut toolchain = saiakera::media_deps::DepsToolchain::from_path_dirs(&[]);
            if let Some(path) = flags.get("--comfy-cli") {
                toolchain.comfy_cli = Some(PathBuf::from(path));
            }
            if let Some(path) = flags.get("--uv") {
                toolchain.uv = Some(PathBuf::from(path));
            }
            if let Some(path) = flags.get("--workspace") {
                toolchain.workspace = Some(PathBuf::from(path));
            }
            if let Some(mode) = flags.get("--mode") {
                toolchain.mode = mode.clone();
            }
            if let Some(ms) = parse_u64("--timeout-ms")? {
                if ms == 0 {
                    return Err(usage_error(
                        "media deps --timeout-ms must be positive".to_string(),
                        "media",
                    ));
                }
                toolchain.timeout = Duration::from_millis(ms.min(600_000));
            }
            let request = saiakera::media_deps::ComfyDepsRequest {
                sources,
                python_requirements: csv_list("--requirements"),
                active_env_dir: flags.get("--active-env").map(PathBuf::from),
                model_dir: flags.get("--model-dir").map(PathBuf::from),
                platform: flags.get("--platform").cloned().unwrap_or_default(),
                python_version: flags.get("--python").cloned(),
                torch_version: flags.get("--torch").cloned(),
            };
            let plan =
                saiakera::media_deps::plan_comfy_deps(&request, &toolchain, snapshot.as_ref())?;
            if sub == "deps plan" {
                emit(plan)?;
            } else {
                let expected = flags.get("--plan-digest").ok_or_else(|| {
                    usage_error(
                        "media deps lock requires --plan-digest=HEX".to_string(),
                        "media",
                    )
                })?;
                if plan.plan_digest != *expected {
                    return Err(Box::new(saiakera::jobs::JobError {
                        code: saiakera::media_deps::COMFY_DEPS_STALE_PLAN,
                        message: format!(
                            "plan digest {expected} does not match the current plan {}; re-run media deps plan and review the new digest before capturing",
                            plan.plan_digest
                        ),
                        path: None,
                    }));
                }
                let lock = saiakera::media_deps::capture_runtime_lock(
                    &request,
                    &toolchain,
                    snapshot.as_ref(),
                    &plan,
                )?;
                emit(lock)?;
            }
            Ok(true)
        }
        "package validate" | "package preview" => {
            // SAI-240: one reusable creative package for a
            // clean agent consumer. `validate` runs the
            // offline digest/license/binding checks over one
            // package directory (bounded walk, script keys
            // refused, no embedded assets, runtime honestly
            // not_observed); `preview` additionally compiles
            // the package's typed preview request through
            // SAI-231 (execution not_run). Neither probes a
            // server, installs anything or runs a script:
            // provisioning stays the typed `media install`
            // (SAI-232) / `media deps lock` (SAI-230) routes.
            if positional.len() != 1 {
                return Err(usage());
            }
            let dir = Path::new(&positional[0]);
            if sub == "package validate" {
                if !flags.is_empty() {
                    return Err(usage());
                }
                emit(saiakera::media_package::validate_package_dir(dir)?)?;
            } else {
                if flags.keys().any(|flag| flag.as_str() != "--catalog") {
                    return Err(usage());
                }
                let snapshot = match flags.get("--catalog").map(String::as_str) {
                    None | Some("none") => None,
                    Some(path) => {
                        let text = fs::read_to_string(path).map_err(|e| {
                            usage_error(
                                format!("media package preview --catalog {path} cannot be read: {e}"),
                                "media",
                            )
                        })?;
                        Some(
                            saiakera::media_comfy::ComfyCatalogSnapshot::from_object_info_text(
                                &text,
                            )?,
                        )
                    }
                };
                emit(saiakera::media_package::compile_package_preview(
                    dir,
                    snapshot.as_ref(),
                )?)?;
            }
            Ok(true)
        }
        "recipe describe" | "recipe plan" | "recipe run" => {
            // SAI-231: versioned media recipes over the
            // comfy-image capability. `describe` publishes the
            // typed descriptor with readiness (data, exit 0);
            // `plan` compiles one typed request into the
            // declarative digest-bound plan (data, exit 0;
            // refusals are structured errors, exit 1); `run`
            // re-validates the plan file before opening the
            // job store, so a stale, unauthorized or
            // model-missing refusal writes nothing and submits
            // nothing. The MCP surface publishes describe/plan
            // read-only; this CLI branch is the execution leg.
            let job_flags = [
                "--idempotency-key",
                "--expires",
                "--quota",
                "--cap",
                "--fecha",
                "--date",
                "--cliente",
                "--client",
                "--poll-ms",
                "--poll-timeout-ms",
            ];
            let authoring_flags = [
                "--seed",
                "--steps",
                "--cfg",
                "--width",
                "--height",
                "--workflow",
                "--query",
                "--kind",
                "--limit",
                "--tope",
                "--offset",
                "--required-models",
                "--required-nodes",
                "--required-node-packages",
                "--names",
                "--connect",
                "--pins",
                "--requirements",
                "--comfy-cli",
                "--uv",
                "--workspace",
                "--mode",
                "--active-env",
                "--model-dir",
                "--platform",
                "--python",
                "--torch",
                "--plan-digest",
            ];
            let csv_list = |flag: &str| -> Vec<String> {
                match flags.get(flag) {
                    None => Vec::new(),
                    Some(text) => text
                        .split(',')
                        .map(str::trim)
                        .filter(|entry| !entry.is_empty())
                        .map(str::to_string)
                        .collect(),
                }
            };
            if sub == "recipe describe" {
                let forbidden: Vec<&str> = job_flags
                    .iter()
                    .copied()
                    .chain(authoring_flags)
                    .chain([
                        "--prompt",
                        "--negative",
                        "--expected-revision",
                        "--runtime-lock-digest",
                    ])
                    .collect();
                if !positional.is_empty() || forbidden.iter().any(|flag| flags.contains_key(*flag))
                {
                    return Err(usage());
                }
                let descriptor = media_recipe_by_id(get(&["--recipe"]))?;
                let snapshot = media_recipe_snapshot(flags.get("--catalog").cloned(), &config)?;
                let authorized = csv_list("--authorized");
                emit(saiakera::media_recipe::describe_recipe(
                    &descriptor,
                    snapshot.as_ref(),
                    flags.get("--model").map(String::as_str),
                    &authorized,
                ))?;
            } else if sub == "recipe plan" {
                let forbidden: Vec<&str> = job_flags
                    .iter()
                    .copied()
                    .chain(authoring_flags.iter().copied().filter(|flag| {
                        !matches!(
                            *flag,
                            "--seed" | "--steps" | "--cfg" | "--width" | "--height"
                        )
                    }))
                    .collect();
                if !positional.is_empty() || forbidden.iter().any(|flag| flags.contains_key(*flag))
                {
                    return Err(usage());
                }
                let prompt = get(&["--prompt"]).ok_or_else(|| {
                    usage_error(
                        "media recipe plan requires --prompt=TEXT".to_string(),
                        "media",
                    )
                })?;
                let model = get(&["--model"]).ok_or_else(|| {
                    usage_error(
                        "media recipe plan requires --model=NAME".to_string(),
                        "media",
                    )
                })?;
                let parse_or = |flag: &str, default: u64| -> Result<u64, Box<dyn Error>> {
                    Ok(parse_u64(flag)?.unwrap_or(default))
                };
                let to_u16 = |value: u64, flag: &str| -> Result<u16, Box<dyn Error>> {
                    u16::try_from(value).map_err(|_| {
                        usage_error(format!("media recipe plan {flag} is out of range"), "media")
                    })
                };
                let cfg: f64 = match get(&["--cfg"]) {
                    None => 7.0,
                    Some(text) => text.trim().parse().map_err(|_| {
                        usage_error("media recipe plan --cfg is invalid".to_string(), "media")
                    })?,
                };
                // SAI-245: same exact bound as `media image` —
                // refused at parse, before any compilation.
                let recipe_seed_value = parse_or("--seed", 42)?;
                if recipe_seed_value > u64::from(u16::MAX) {
                    return Err(usage_error(
                        "media recipe plan --seed must fit 0..=65535 (v1 generative seed field)"
                            .to_string(),
                        "media",
                    ));
                }
                let request = saiakera::media_recipe::ComfyRecipeRequest {
                    prompt,
                    negative_prompt: get(&["--negative"]).unwrap_or_default(),
                    model,
                    seed: u32::try_from(recipe_seed_value).expect("seed bounded to 0..=65535 above"),
                    steps: u32::try_from(parse_or("--steps", 20)?).map_err(|_| {
                        usage_error(
                            "media recipe plan --steps is out of range".to_string(),
                            "media",
                        )
                    })?,
                    cfg,
                    width: to_u16(parse_or("--width", 512)?, "--width")?,
                    height: to_u16(parse_or("--height", 512)?, "--height")?,
                    authorized: csv_list("--authorized"),
                    runtime_lock_digest: flags.get("--runtime-lock-digest").cloned(),
                };
                let descriptor = media_recipe_by_id(get(&["--recipe"]))?;
                let snapshot = media_recipe_snapshot(flags.get("--catalog").cloned(), &config)?;
                let expected = flags.get("--expected-revision").cloned();
                emit(saiakera::media_recipe::compile_recipe_plan(
                    &descriptor,
                    &request,
                    snapshot.as_ref(),
                    expected.as_deref(),
                )?)?;
            } else {
                let forbidden: Vec<&str> = authoring_flags
                    .iter()
                    .copied()
                    .chain([
                        "--prompt",
                        "--negative",
                        "--model",
                        "--expected-revision",
                        "--required-models",
                        "--required-nodes",
                        "--required-node-packages",
                        "--runtime-lock-digest",
                        "--recipe",
                    ])
                    .collect();
                if positional.len() != 2 || forbidden.iter().any(|flag| flags.contains_key(*flag)) {
                    return Err(usage());
                }
                let key = get(&["--idempotency-key"]).ok_or_else(|| {
                    usage_error(
                        "media recipe run requires --idempotency-key=K".to_string(),
                        "media",
                    )
                })?;
                let expires = get(&["--expires"]).ok_or_else(|| {
                    usage_error(
                        "media recipe run requires --expires=YYYY-MM-DD".to_string(),
                        "media",
                    )
                })?;
                let plan_bytes = fs::read(&positional[0]).map_err(|e| {
                    usage_error(
                        format!(
                            "media recipe run plan {} cannot be read: {e}",
                            positional[0]
                        ),
                        "media",
                    )
                })?;
                if plan_bytes.len() > 4 * 1024 * 1024 {
                    return Err(usage_error(
                        format!(
                            "media recipe run plan {} is {} bytes, over the 4 MiB bound",
                            positional[0],
                            plan_bytes.len()
                        ),
                        "media",
                    ));
                }
                let plan: saiakera::media_recipe::ComfyRecipePlan =
                    serde_json::from_slice(&plan_bytes).map_err(|e| {
                        usage_error(
                            format!(
                                "media recipe run plan {} does not decode as saiakera.comfy-recipe-plan.v1: {e}",
                                positional[0]
                            ),
                            "media",
                        )
                    })?;
                let descriptor = saiakera::media_recipe::recipe_by_id(&plan.recipe_id)
                    .ok_or_else(|| {
                        Box::new(saiakera::jobs::JobError {
                            code: saiakera::media_recipe::COMFY_RECIPE_UNKNOWN,
                            message: format!(
                                "plan recipe \"{}\" is not shipped by this build; shipped recipes: {}",
                                plan.recipe_id,
                                saiakera::media_recipe::media_recipes()
                                    .iter()
                                    .map(|recipe| recipe.recipe_id.as_str())
                                    .collect::<Vec<_>>()
                                    .join(", ")
                            ),
                            path: Some("recipe_id".to_string()),
                        }) as Box<dyn Error>
                    })?;
                let snapshot = media_recipe_snapshot(flags.get("--catalog").cloned(), &config)?;
                let authorized = csv_list("--authorized");
                // Pre-effect gate: stale, paid-unauthorized,
                // model-missing and invalid plans refuse here,
                // before the store directory is even created.
                saiakera::media_recipe::validate_recipe_plan(
                    &plan,
                    &descriptor,
                    snapshot.as_ref(),
                    &authorized,
                )?;
                let cap = match get(&["--cap"]) {
                    Some(text) => job_amount(&text, "--cap")?,
                    None => saiakera::jobs::default_cap(),
                };
                let quota = match get(&["--quota"]) {
                    Some(text) => job_amount(&text, "--quota")?,
                    None => budget::Amount {
                        amount_value: 1,
                        unit: cap.unit.clone(),
                    },
                };
                let path = Path::new(&positional[1]);
                fs::create_dir_all(path)?;
                let canonical = fs::canonicalize(path)?;
                let project = format!(
                    "project-{}",
                    &blake3::hash(canonical.to_string_lossy().as_bytes())
                        .to_hex()
                        .as_str()[..32]
                );
                let store = saiakera::jobs::JobStore::open(path, project, cap)?;
                let client_id =
                    get(&["--cliente", "--client"]).unwrap_or_else(|| "local-owner".to_string());
                let date = get(&["--fecha", "--date"]).unwrap_or_else(today_utc_yyyy_mm_dd);
                let grant = saiakera::jobs::JobGrant::owner(client_id);
                let ctx = OperationContext::with_default_budget();
                let mut hook = |_: saiakera::jobs::ExecPoint| Ok(());
                let outcome = saiakera::media_recipe::execute_recipe_plan(
                    &plan,
                    &descriptor,
                    snapshot.as_ref(),
                    &authorized,
                    &store,
                    &grant,
                    &date,
                    quota,
                    &expires,
                    &key,
                    config,
                    &ctx,
                    &mut hook,
                )?;
                emit(json!({
                    "recipe": {
                        "schema": saiakera::media_recipe::COMFY_RECIPE_PLAN_SCHEMA,
                        "recipe_id": outcome.recipe_id,
                        "recipe_version": outcome.recipe_version,
                        "capability": outcome.capability,
                        "plan_digest": outcome.plan_digest,
                    },
                    "job": outcome.outcome.executed.view,
                    "receipt": outcome.outcome.executed.receipt,
                    "handle": outcome.outcome.executed.handle,
                    "rendered": outcome.outcome.executed.rendered,
                    "created": outcome.outcome.created,
                    "comfy": outcome.outcome.evidence,
                }))?;
            }
            Ok(true)
        }
        "install plan" | "install apply" | "install status" | "install rollback"
        | "update plan" | "update apply" | "update rollback" | "update reconcile" => {
            // SAI-232: private headless ComfyUI from a
            // pinned plan. plan/status are read-only; apply
            // and rollback are maintenance (explicit grant,
            // reviewed digest) over the store only.
            // SAI-234: managed update over the same store —
            // plan/reconcile gates, staged smoke + capability
            // diff before atomic activation, exact-reference
            // rollback; apply/rollback/reconcile stay on this
            // grant-bound maintenance surface.
            if !positional.is_empty() {
                return Err(usage());
            }
            let mut toolchain = saiakera::media_install::ComfyInstallToolchain::from_path_dirs(&[]);
            if let Some(path) = get(&["--comfy-cli"]) {
                toolchain.comfy_cli = Some(PathBuf::from(path));
            }
            if let Some(path) = get(&["--uv"]) {
                toolchain.uv = Some(PathBuf::from(path));
            }
            let cache_dir =
                saiakera::media_install::comfy_cache_root(flags.get("--cache").map(Path::new));
            let mut request = saiakera::media_install::minimal_install_request(cache_dir.clone());
            if let Some(value) = parse_u64("--download-budget")? {
                request.download_budget_bytes = value;
            }
            if let Some(value) = parse_u64("--disk-budget")? {
                request.disk_budget_bytes = value;
            }
            let grant = if flags
                .get("--maintenance-grant")
                .is_some_and(|value| value == "true" || value == "yes")
            {
                saiakera::jobs::MaintenanceGrant::owner("local-owner")
            } else {
                saiakera::jobs::MaintenanceGrant::read_only("guest")
            };
            let date = get(&["--fecha", "--date"]).unwrap_or_else(today_utc_yyyy_mm_dd);
            let mapping_owned: Option<(String, PathBuf)> =
                match (get(&["--model-profile"]), get(&["--model-workspace"])) {
                    (Some(profile), Some(workspace)) => Some((
                        profile,
                        PathBuf::from(workspace).join("extra_model_paths.yaml"),
                    )),
                    (None, None) => None,
                    _ => {
                        return Err(usage_error(
                            "--model-profile and --model-workspace must be given together".to_string(),
                            "media",
                        ));
                    }
                };
            let mapping_ref = mapping_owned
                .as_ref()
                .map(|(profile, output)| (profile.as_str(), output.as_path()));
            match sub {
                "install plan" => {
                    emit(saiakera::media_install::plan_comfy_install(
                        &request, &toolchain,
                    )?)?;
                }
                "install status" => {
                    emit(saiakera::media_install::comfy_install_status(&cache_dir)?)?;
                }
                "install apply" => {
                    let digest = get(&["--plan-digest"]).ok_or_else(|| {
                        usage_error(
                            "media install apply requires --plan-digest=HEX".to_string(),
                            "media",
                        )
                    })?;
                    let plan = saiakera::media_install::plan_comfy_install(&request, &toolchain)?;
                    let provisioner = match parse_u64("--timeout-ms")? {
                        Some(ms) => saiakera::media_install::ComfyCliProvisioner::with_timeouts(
                            toolchain.comfy_cli.clone().unwrap_or_default(),
                            toolchain.uv.clone().unwrap_or_default(),
                            Duration::from_millis(ms.max(1_000)),
                            saiakera::media_install::DEFAULT_PROBE_TIMEOUT,
                        ),
                        None => saiakera::media_install::ComfyCliProvisioner::new(
                            toolchain.comfy_cli.clone().unwrap_or_default(),
                            toolchain.uv.clone().unwrap_or_default(),
                        ),
                    };
                    emit(saiakera::media_install::install_comfy_runtime(
                        &request,
                        &toolchain,
                        &plan,
                        &digest,
                        &grant,
                        &date,
                        &provisioner,
                    )?)?;
                }
                "update plan" => {
                    emit(saiakera::media_update::plan_comfy_update(
                        &request, &toolchain,
                    )?)?;
                }
                "update reconcile" => {
                    emit(saiakera::media_install::reconcile_comfy_store(
                        &cache_dir, &grant, &date,
                    )?)?;
                }
                "update apply" => {
                    let digest = get(&["--plan-digest"]).ok_or_else(|| {
                        usage_error(
                            "media update apply requires --plan-digest=HEX".to_string(),
                            "media",
                        )
                    })?;
                    let provisioner = match parse_u64("--timeout-ms")? {
                        Some(ms) => saiakera::media_install::ComfyCliProvisioner::with_timeouts(
                            toolchain.comfy_cli.clone().unwrap_or_default(),
                            toolchain.uv.clone().unwrap_or_default(),
                            Duration::from_millis(ms.max(1_000)),
                            saiakera::media_install::DEFAULT_PROBE_TIMEOUT,
                        ),
                        None => saiakera::media_install::ComfyCliProvisioner::new(
                            toolchain.comfy_cli.clone().unwrap_or_default(),
                            toolchain.uv.clone().unwrap_or_default(),
                        ),
                    };
                    let smoke = saiakera::media_update::CatalogRecipeSmoke::portrait();
                    emit(saiakera::media_update::apply_comfy_update(
                        &request,
                        &toolchain,
                        &digest,
                        &grant,
                        &date,
                        &provisioner,
                        &smoke,
                        mapping_ref,
                    )?)?;
                }
                "update rollback" => {
                    emit(saiakera::media_update::rollback_comfy_update(
                        &cache_dir,
                        flags.get("--to").map(String::as_str),
                        &grant,
                        &date,
                        mapping_ref,
                    )?)?;
                }
                _ => {
                    emit(saiakera::media_install::rollback_comfy_install(
                        &cache_dir,
                        flags.get("--to").map(String::as_str),
                        &grant,
                        &date,
                    )?)?;
                }
            }
            Ok(true)
        }
        "profiles resolve" | "profiles save" | "profiles rollback"
        | "profiles active" => {
            // SAI-235: pinned creative model profiles.
            // resolve is read-only and offline (manifest
            // file + private store + optional captured
            // runtime lock file + optional catalog file;
            // no live fetch, no installs, no weight
            // loading); save/rollback are maintenance
            // operations over immutable retained revisions.
            if !positional.is_empty() {
                return Err(usage());
            }
            let cache_dir =
                saiakera::media_install::comfy_cache_root(flags.get("--cache").map(Path::new));
            let grant = if flags
                .get("--maintenance-grant")
                .is_some_and(|value| value == "true" || value == "yes")
            {
                saiakera::jobs::MaintenanceGrant::owner("local-owner")
            } else {
                saiakera::jobs::MaintenanceGrant::read_only("guest")
            };
            let date = get(&["--fecha", "--date"]).unwrap_or_else(today_utc_yyyy_mm_dd);
            let required = |flag: &str| -> Result<String, Box<dyn Error>> {
                get(&[flag]).ok_or_else(|| {
                    usage_error(
                        format!("media {sub} requires {flag}; try saiakera help"),
                        "media",
                    )
                })
            };
            let read_profile_file = |flag: &str| -> Result<saiakera::media_models::CreativeModelProfile, Box<dyn Error>> {
                let path = required(flag)?;
                let bytes = fs::read(&path).map_err(|e| {
                    usage_error(
                        format!("media {sub} cannot read {flag}={path}: {e}"),
                        "media",
                    )
                })?;
                Ok(saiakera::media_models::parse_creative_profile(&bytes)?)
            };
            match sub {
                "profiles resolve" => {
                    let profile = read_profile_file("--profile-file")?;
                    let platform_lock = match get(&["--runtime-lock"]) {
                        Some(path) => {
                            let text = fs::read_to_string(&path).map_err(|e| {
                                usage_error(
                                    format!("media profiles resolve cannot read --runtime-lock={path}: {e}"),
                                    "media",
                                )
                            })?;
                            Some(serde_json::from_str::<saiakera::media_deps::ComfyRuntimeLock>(&text)?)
                        }
                        None => None,
                    };
                    let catalog = match get(&["--catalog"]) {
                        Some(text) if text == "none" => None,
                        Some(path) => {
                            let text = fs::read_to_string(&path).map_err(|e| {
                                usage_error(
                                    format!("media profiles resolve cannot read --catalog={path}: {e}"),
                                    "media",
                                )
                            })?;
                            Some(saiakera::media_comfy::ComfyCatalogSnapshot::from_object_info_text(&text)?)
                        }
                        // Offline by contract: no flag means
                        // snapshot-less, never a live fetch.
                        None => None,
                    };
                    emit(saiakera::media_models::resolve_creative_profile(
                        &saiakera::media_models::CreativeProfileResolveRequest {
                            profile,
                            cache_dir: cache_dir.clone(),
                            platform_lock,
                            catalog,
                        },
                    )?)?;
                }
                "profiles save" => {
                    let profile = read_profile_file("--profile-file")?;
                    emit(saiakera::media_models::save_creative_profile(
                        &cache_dir,
                        &profile,
                        &grant,
                        &date,
                    )?)?;
                }
                "profiles rollback" => {
                    emit(saiakera::media_models::rollback_creative_profile(
                        &cache_dir,
                        &required("--profile")?,
                        &required("--to")?,
                        &grant,
                        &date,
                    )?)?;
                }
                _ => {
                    match saiakera::media_models::active_creative_profile(
                        &cache_dir,
                        &required("--profile")?,
                    )? {
                        Some(profile) => emit(profile)?,
                        None => emit(serde_json::json!({
                            "schema": saiakera::media_models::MODEL_CREATIVE_PROFILE_SCHEMA,
                            "profile": null,
                            "detail": "no active creative profile revision is retained for this id",
                        }))?,
                    }
                }
            }
            Ok(true)
        }
        "models plan" | "models download" | "models register-external"
        | "models bind" | "models unbind" | "models map" | "models status"
        | "models gc" => {
            // SAI-233: shared verified model store. plan/status/gc
            // --dry-run are read-only; download, register-external,
            // bind/unbind, map and gc --apply are maintenance
            // operations over the private store only (explicit
            // grant; reviewed plan digest where a plan exists).
            if !positional.is_empty() {
                return Err(usage());
            }
            let cache_dir =
                saiakera::media_install::comfy_cache_root(flags.get("--cache").map(Path::new));
            let grant = if flags
                .get("--maintenance-grant")
                .is_some_and(|value| value == "true" || value == "yes")
            {
                saiakera::jobs::MaintenanceGrant::owner("local-owner")
            } else {
                saiakera::jobs::MaintenanceGrant::read_only("guest")
            };
            let date = get(&["--fecha", "--date"]).unwrap_or_else(today_utc_yyyy_mm_dd);
            let required = |flag: &str| -> Result<String, Box<dyn Error>> {
                get(&[flag]).ok_or_else(|| {
                    usage_error(
                        format!("media {sub} requires {flag}; try saiakera help"),
                        "media",
                    )
                })
            };
            let csv_paths = |flag: &str| -> Vec<PathBuf> {
                flags
                    .get(flag)
                    .map(|value| {
                        value
                            .split(',')
                            .filter(|part| !part.is_empty())
                            .map(PathBuf::from)
                            .collect()
                    })
                    .unwrap_or_default()
            };
            let accepted = flags
                .get("--license-accepted")
                .is_some_and(|value| value == "true" || value == "yes");
            match sub {
                "models status" => {
                    emit(saiakera::media_models::model_store_status(&cache_dir)?)?;
                }
                "models plan" | "models download" => {
                    let (source_kind, source_location) =
                        match (get(&["--source-file"]), get(&["--source"])) {
                            (Some(path), None) => {
                                (saiakera::media_models::MODEL_SOURCE_LOCAL_FILE.to_string(), path)
                            }
                            (None, Some(url)) => (
                                saiakera::media_models::MODEL_SOURCE_LOOPBACK_HTTP.to_string(),
                                url,
                            ),
                            _ => {
                                return Err(usage_error(
                                    format!(
                                        "media {sub} requires exactly one of --source-file=PATH or --source=URL"
                                    ),
                                    "media",
                                ))
                            }
                        };
                    let size = parse_u64("--size")?;
                    let budget = match parse_u64("--download-budget")? {
                        Some(value) => value,
                        None => size.ok_or_else(|| {
                            usage_error(
                                format!(
                                    "media {sub} requires --download-budget=N or a pinned --size=N to derive it"
                                ),
                                "media",
                            )
                        })?,
                    };
                    let model = saiakera::media_models::ModelDescriptor {
                        filename: required("--file")?,
                        role: required("--role")?,
                        expected_blake3: required("--blake3")?,
                        expected_size_bytes: size,
                        license: required("--license")?,
                        license_accepted: accepted,
                        source: saiakera::media_models::ModelSource {
                            kind: source_kind,
                            location: source_location,
                        },
                    };
                    let request = saiakera::media_models::ModelDownloadRequest {
                        cache_dir: cache_dir.clone(),
                        model,
                        download_budget_bytes: budget,
                        interrupt_after_bytes: None,
                    };
                    if sub == "models plan" {
                        emit(saiakera::media_models::plan_model_download(&request)?)?;
                    } else {
                        let digest = get(&["--plan-digest"]).ok_or_else(|| {
                            usage_error(
                                "media models download requires --plan-digest=HEX".to_string(),
                                "media",
                            )
                        })?;
                        emit(saiakera::media_models::download_model(
                            &request,
                            &digest,
                            &grant,
                            &date,
                        )?)?;
                    }
                }
                "models register-external" => {
                    let request = saiakera::media_models::ExternalModelRequest {
                        cache_dir: cache_dir.clone(),
                        path: PathBuf::from(required("--path")?),
                        role: required("--role")?,
                        license: required("--license")?,
                        license_accepted: accepted,
                        expected_blake3: get(&["--blake3"]),
                    };
                    emit(saiakera::media_models::register_external_model(
                        &request,
                        &grant,
                        &date,
                    )?)?;
                }
                "models bind" => {
                    emit(saiakera::media_models::bind_model_to_profile(
                        &cache_dir,
                        &required("--profile")?,
                        &required("--blake3")?,
                        get(&["--role"]).as_deref(),
                        &grant,
                    )?)?;
                }
                "models unbind" => {
                    emit(saiakera::media_models::unbind_model_from_profile(
                        &cache_dir,
                        &required("--profile")?,
                        &required("--blake3")?,
                        &grant,
                    )?)?;
                }
                "models map" => {
                    let workspace = PathBuf::from(required("--workspace")?);
                    let output = workspace.join("extra_model_paths.yaml");
                    emit(saiakera::media_models::write_extra_model_paths(
                        &cache_dir,
                        &required("--profile")?,
                        &output,
                        &grant,
                    )?)?;
                }
                "models gc" => {
                    let request = saiakera::media_models::ModelGcRequest {
                        cache_dir: cache_dir.clone(),
                        projects: csv_paths("--projects"),
                        job_stores: csv_paths("--job-stores"),
                        today: date.clone(),
                    };
                    let dry_run = flags
                        .get("--dry-run")
                        .is_some_and(|value| value == "true" || value == "yes");
                    let apply = flags
                        .get("--apply")
                        .is_some_and(|value| value == "true" || value == "yes");
                    match (dry_run, apply) {
                        (true, false) => {
                            emit(saiakera::media_models::plan_model_gc(&request)?)?;
                        }
                        (false, true) => {
                            let digest = get(&["--plan-digest"]).ok_or_else(|| {
                                usage_error(
                                    "media models gc --apply requires --plan-digest=HEX"
                                        .to_string(),
                                    "media",
                                )
                            })?;
                            emit(saiakera::media_models::apply_model_gc(
                                &request,
                                &digest,
                                &grant,
                            )?)?;
                        }
                        _ => {
                            return Err(usage_error(
                                "media models gc requires exactly one of --dry-run or --apply --plan-digest=HEX --maintenance-grant"
                                    .to_string(),
                                "media",
                            ))
                        }
                    }
                }
                _ => return Err(usage()),
            }
            Ok(true)
        }
        "catalog search" | "catalog describe" => {
            // SAI-227: one bounded page or one card over the
            // adopted endpoint, through the same pure snapshot
            // projection the SDK and MCP surfaces share.
            let image_only = [
                "--prompt",
                "--negative",
                "--model",
                "--seed",
                "--steps",
                "--cfg",
                "--width",
                "--height",
                "--workflow",
                "--idempotency-key",
                "--expires",
                "--quota",
                "--cap",
                "--poll-ms",
                "--poll-timeout-ms",
            ];
            if image_only.iter().any(|flag| flags.contains_key(*flag)) {
                return Err(usage());
            }
            let csv_list = |flag: &str| -> Vec<String> {
                match flags.get(flag) {
                    None => Vec::new(),
                    Some(text) => text
                        .split(',')
                        .map(str::trim)
                        .filter(|entry| !entry.is_empty())
                        .map(str::to_string)
                        .collect(),
                }
            };
            let options = saiakera::media_comfy::ComfyCatalogOptions {
                expected_revision: flags.get("--expected-revision").cloned(),
                required_models: csv_list("--required-models"),
                required_nodes: csv_list("--required-nodes"),
                required_node_packages: csv_list("--required-node-packages"),
                authorized: csv_list("--authorized"),
            };
            if sub == "catalog search" {
                if !positional.is_empty() {
                    return Err(usage());
                }
                let to_usize = |flag: &str| -> Result<usize, Box<dyn Error>> {
                    match parse_u64(flag)? {
                        None => Ok(0),
                        Some(value) => usize::try_from(value).map_err(|_| {
                            usage_error(
                                format!("media catalog search {flag} is out of range"),
                                "media",
                            )
                        }),
                    }
                };
                // `--limit` is normalized to its internal legacy
                // spelling `--tope` before dispatch (SAI-045
                // selector); accept the normalized form here.
                let limit = match flags.get("--limit").or_else(|| flags.get("--tope")) {
                    None => 0,
                    Some(text) => text.trim().parse::<usize>().map_err(|_| {
                        usage_error(
                            "media catalog search --limit is invalid".to_string(),
                            "media",
                        )
                    })?,
                };
                let request = saiakera::media_comfy::ComfyCatalogSearchRequest {
                    query: flags.get("--query").cloned().unwrap_or_default(),
                    kind: flags.get("--kind").cloned(),
                    limit,
                    offset: to_usize("--offset")?,
                };
                emit(saiakera::media_comfy::search_catalog(
                    &config, &request, &options,
                )?)?;
            } else {
                if positional.len() != 1
                    || flags.contains_key("--query")
                    || flags.contains_key("--kind")
                    || flags.contains_key("--limit")
                    || flags.contains_key("--offset")
                {
                    return Err(usage());
                }
                emit(saiakera::media_comfy::describe_catalog(
                    &config,
                    &positional[0],
                    &options,
                )?)?;
            }
            Ok(true)
        }
        _ => Err(usage()),
    }
}

fn run_job(args: &[String]) -> Result<bool, Box<dyn Error>> {
    use saiakera::jobs::{self, JobGrant, JobIntention, RenderInput};
    const USAGE: &str = "Usage: job submit DIR --backend=NAME --base-revision=R --idempotency-key=K --frame=N --count=N --fps=N --end-cm=N [--seed=N] --quota=AMOUNT:UNIT --expires=YYYY-MM-DD [--date=YYYY-MM-DD] [--client=ID] [--cap=AMOUNT:UNIT] [--run] | job run DIR JOB [--date=YYYY-MM-DD] [--client=ID] [--cap=AMOUNT:UNIT] | job status DIR JOB [--client=ID] [--cap=AMOUNT:UNIT] | job cancel DIR JOB --reason=CODE [--date=YYYY-MM-DD] [--client=ID] [--cap=AMOUNT:UNIT] (legacy: trabajo; suboperations enviar|submit, ejecutar|run, estado|status, cancelar|cancel). Comfy backend (SAI-225): --backend=comfy-image-v1+... requires --comfy-prompt=TEXT [--comfy-model=NAME] [--comfy-negative=TEXT] [--comfy-cfg=N] [--comfy-workflow=FILE] [--comfy-endpoint=URL]; job run resumes it with --comfy-endpoint. Try saiakera help";
    let sub = args.first().map(String::as_str).unwrap_or_default();
    let rest = &args[args.len().min(1)..];
    let mut positional: Vec<String> = Vec::new();
    let mut flags: std::collections::HashMap<String, String> = std::collections::HashMap::new();
    let mut run_now = false;
    let mut i = 0;
    while i < rest.len() {
        let arg = &rest[i];
        if arg == "--run" {
            if run_now {
                return Err(usage_error(USAGE.to_string(), "job"));
            }
            run_now = true;
            i += 1;
            continue;
        }
        let (name, inline) = match arg.split_once('=') {
            Some((n, v)) if n.starts_with("--") => (n.to_string(), Some(v.to_string())),
            _ => (arg.clone(), None),
        };
        let known = matches!(
            name.as_str(),
            "--backend"
                | "--base-revision"
                | "--idempotency-key"
                | "--frame"
                | "--count"
                | "--fps"
                | "--end-cm"
                | "--seed"
                | "--quota"
                | "--expires"
                | "--cap"
                | "--fecha"
                | "--date"
                | "--cliente"
                | "--client"
                | "--motivo"
                | "--reason"
                | "--comfy-endpoint"
                | "--comfy-workflow"
                | "--comfy-prompt"
                | "--comfy-negative"
                | "--comfy-model"
                | "--comfy-cfg"
                | "--timeout-ms"
                | "--poll-ms"
                | "--poll-timeout-ms"
        );
        if name.starts_with("--") {
            if !known {
                return Err(usage_error(
                    format!("job {sub} does not admit {name}; try saiakera help"),
                    "job",
                ));
            }
            let value = match inline {
                Some(v) => v,
                None => {
                    i += 1;
                    rest.get(i).cloned().unwrap_or_default()
                }
            };
            if value.is_empty() || flags.insert(name.clone(), value).is_some() {
                return Err(usage_error(USAGE.to_string(), "job"));
            }
        } else {
            positional.push(arg.clone());
        }
        i += 1;
    }
    let get =
        |names: &[&str]| -> Option<String> { names.iter().find_map(|n| flags.get(*n).cloned()) };
    let client = get(&["--cliente", "--client"]).unwrap_or_else(|| "local-owner".to_string());
    let date = get(&["--fecha", "--date"]).unwrap_or_else(today_utc_yyyy_mm_dd);
    let grant = JobGrant::owner(client.clone());
    let open_store = |dir: &str| -> Result<saiakera::jobs::JobStore, Box<dyn Error>> {
        let cap = match get(&["--cap"]) {
            Some(text) => job_amount(&text, "--cap")?,
            None => jobs::default_cap(),
        };
        let path = Path::new(dir);
        fs::create_dir_all(path)?;
        let canonical = fs::canonicalize(path)?;
        let project = format!(
            "project-{}",
            &blake3::hash(canonical.to_string_lossy().as_bytes())
                .to_hex()
                .as_str()[..32]
        );
        Ok(jobs::JobStore::open(path, project, cap)?)
    };
    let usage = || usage_error(USAGE.to_string(), "job");
    let number = |flag: &str, names: &[&str]| -> Result<String, Box<dyn Error>> {
        get(names).ok_or_else(|| usage_error(format!("job {sub} requires {flag}"), "job"))
    };
    let parse_ms = |flag: &str| -> Result<Option<u64>, Box<dyn Error>> {
        match get(&[flag]) {
            None => Ok(None),
            Some(text) => text
                .trim()
                .parse()
                .map(Some)
                .map_err(|_| usage_error(format!("job {sub} {flag} is invalid"), "job")),
        }
    };
    match sub {
        "submit" | "enviar" => {
            if positional.len() != 1 {
                return Err(usage());
            }
            let backend = number("--backend", &["--backend"])?;
            let base_revision = number("--base-revision", &["--base-revision"])?;
            let key = number("--idempotency-key", &["--idempotency-key"])?;
            let expires = number("--expires", &["--expires"])?;
            let parse_u32 = |names: &[&str]| -> Result<u32, Box<dyn Error>> {
                number(names[0], names)?
                    .trim()
                    .parse()
                    .map_err(|_| usage_error(format!("{sub} numeric flag is invalid"), "job"))
            };
            let parse_u16 = |names: &[&str]| -> Result<u16, Box<dyn Error>> {
                number(names[0], names)?
                    .trim()
                    .parse()
                    .map_err(|_| usage_error(format!("{sub} numeric flag is invalid"), "job"))
            };
            // SAI-252: the generative seed is its own optional
            // field, separate from the cinematic frame. Refused
            // whole at parse (exact u64 domain, v1 bound) before
            // any store or server contact; omitted stays omitted
            // (cinematic route, or legacy media reading).
            let seed = match get(&["--seed"]) {
                None => None,
                Some(text) => {
                    let value: u64 = text.trim().parse().map_err(|_| {
                        usage_error("job submit --seed is invalid".to_string(), "job")
                    })?;
                    if value > u64::from(u16::MAX) {
                        return Err(usage_error(
                            "job submit --seed must fit 0..=65535 (v1 generative seed field)"
                                .to_string(),
                            "job",
                        ));
                    }
                    Some(jobs::ExecutableSeed(value))
                }
            };
            let input = RenderInput {
                frame: parse_u32(&["--frame"])?,
                count: parse_u32(&["--count"])?,
                fps: parse_u16(&["--fps"])?,
                end_cm: parse_u16(&["--end-cm"])?,
                seed,
            };
            let quota = job_amount(&number("--quota", &["--quota"])?, "--quota")?;
            let store = open_store(&positional[0])?;
            // SAI-225: the comfy backend binds prompt material through
            // `media_comfy` (fingerprints + sidecar); since SAI-252
            // the shared input carries the seed in its own field
            // (frame stays cinematic) and steps/width/height as
            // count/fps/end_cm. A submit without --seed keeps the
            // legacy media reading (seed <- frame) in `from_input`.
            if saiakera::media_comfy::is_comfy_backend(&backend) {
                let prompt = get(&["--comfy-prompt"]).ok_or_else(|| {
                    usage_error(
                        "job submit with a comfy backend requires --comfy-prompt=TEXT".to_string(),
                        "job",
                    )
                })?;
                let cfg: f64 = match get(&["--comfy-cfg"]) {
                    None => 7.0,
                    Some(text) => text.trim().parse().map_err(|_| {
                        usage_error("job --comfy-cfg is invalid".to_string(), "job")
                    })?,
                };
                let workflow = match get(&["--comfy-workflow"]) {
                    None => saiakera::media_comfy::builtin_workflow(),
                    Some(path) => saiakera::media_comfy::load_workflow_file(Path::new(&path))?,
                };
                let material = saiakera::media_comfy::ComfyImageMaterial {
                    workflow,
                    prompt,
                    negative_prompt: get(&["--comfy-negative"]).unwrap_or_default(),
                    model: get(&["--comfy-model"]).unwrap_or_default(),
                    cfg,
                };
                let params = saiakera::media_comfy::ImageParams::from_input(&input)?;
                let config = media_config_from(
                    get(&["--comfy-endpoint"]),
                    parse_ms("--timeout-ms")?,
                    parse_ms("--poll-ms")?,
                    parse_ms("--poll-timeout-ms")?,
                )?;
                if !run_now {
                    let submitted = saiakera::media_comfy::submit_intention(
                        &store, &grant, &date, &material, params, quota, &expires, &key, &config,
                    )?;
                    emit(json!({"job": submitted.view, "created": submitted.created}))?;
                    return Ok(true);
                }
                let ctx = OperationContext::with_default_budget();
                let mut hook = |_: jobs::ExecPoint| Ok(());
                let outcome = saiakera::media_comfy::submit_and_execute(
                    &store, &grant, &date, &material, params, quota, &expires, &key, config, &ctx,
                    &mut hook,
                )?;
                emit(json!({
                    "job": outcome.executed.view,
                    "receipt": outcome.executed.receipt,
                    "handle": outcome.executed.handle,
                    "rendered": outcome.executed.rendered,
                    "created": outcome.created,
                    "comfy": outcome.evidence,
                }))?;
                return Ok(true);
            }
            if [
                "--comfy-prompt",
                "--comfy-negative",
                "--comfy-model",
                "--comfy-cfg",
                "--comfy-workflow",
                "--comfy-endpoint",
            ]
            .iter()
            .any(|f| flags.contains_key(*f))
            {
                return Err(usage_error(
                    "job --comfy-* flags require a comfy-image-v1 backend".to_string(),
                    "job",
                ));
            }
            let intention = JobIntention {
                project_id: store.project_id().to_string(),
                owner: client.clone(),
                idempotency_key: key,
                base_revision,
                backend: backend.clone(),
                input_digest: jobs::input_digest(&input),
                input,
                quota,
                expires_on: expires,
            };
            let submitted = store.submit(&intention, &grant, &date)?;
            if !run_now {
                emit(json!({"job": submitted.view, "created": submitted.created}))?;
                return Ok(true);
            }
            let job_id = submitted.view.job_id.clone();
            let mut backend = jobs::backend_by_name(&backend)?;
            let ctx = OperationContext::with_default_budget();
            let mut hook = |_: jobs::ExecPoint| Ok(());
            let done = store.execute(&job_id, &grant, &mut *backend, &ctx, &date, &mut hook)?;
            emit(json!({
                "job": done.view,
                "receipt": done.receipt,
                "handle": done.handle,
                "rendered": done.rendered,
            }))?;
            Ok(true)
        }
        "run" | "ejecutar" => {
            if positional.len() != 2 || run_now {
                return Err(usage());
            }
            let store = open_store(&positional[0])?;
            let view = store.status(&positional[1], &grant)?;
            if saiakera::media_comfy::is_comfy_backend(&view.backend) {
                if [
                    "--comfy-prompt",
                    "--comfy-negative",
                    "--comfy-model",
                    "--comfy-cfg",
                    "--comfy-workflow",
                ]
                .iter()
                .any(|f| flags.contains_key(*f))
                {
                    return Err(usage_error(
                        "job run resumes comfy jobs from their sidecar; prompt flags belong to job submit/media image".to_string(),
                        "job",
                    ));
                }
                let config = media_config_from(
                    get(&["--comfy-endpoint"]),
                    parse_ms("--timeout-ms")?,
                    parse_ms("--poll-ms")?,
                    parse_ms("--poll-timeout-ms")?,
                )?;
                let ctx = OperationContext::with_default_budget();
                let mut hook = |_: jobs::ExecPoint| Ok(());
                let outcome = saiakera::media_comfy::resume_execute(
                    &store,
                    &positional[1],
                    &grant,
                    &date,
                    config,
                    &ctx,
                    &mut hook,
                )?;
                emit(json!({
                    "job": outcome.executed.view,
                    "receipt": outcome.executed.receipt,
                    "handle": outcome.executed.handle,
                    "rendered": outcome.executed.rendered,
                    "comfy": outcome.evidence,
                }))?;
                return Ok(true);
            }
            let mut backend = jobs::backend_by_name(&view.backend)?;
            let ctx = OperationContext::with_default_budget();
            let mut hook = |_: jobs::ExecPoint| Ok(());
            let done = store.execute(
                &positional[1],
                &grant,
                &mut *backend,
                &ctx,
                &date,
                &mut hook,
            )?;
            emit(json!({
                "job": done.view,
                "receipt": done.receipt,
                "handle": done.handle,
                "rendered": done.rendered,
            }))?;
            Ok(true)
        }
        "status" | "estado" => {
            if positional.len() != 2 || run_now {
                return Err(usage());
            }
            let store = open_store(&positional[0])?;
            let view = store.status(&positional[1], &grant)?;
            emit(view)?;
            Ok(true)
        }
        "cancel" | "cancelar" => {
            if positional.len() != 2 || run_now {
                return Err(usage());
            }
            let reason = number("--reason", &["--motivo", "--reason"])?;
            let store = open_store(&positional[0])?;
            let cancelled = store.cancel(&positional[1], &grant, &date, &reason)?;
            emit(json!({"job": cancelled.view, "applied": cancelled.applied}))?;
            Ok(true)
        }
        _ => Err(usage()),
    }
}

fn run() -> Result<bool, Box<dyn Error>> {
    let raw_args: Vec<_> = std::env::args().skip(1).collect();
    // English-first CLI (SAI-045): legacy Spanish flag spellings remain canonical
    // internally; English flags/values are normalized to them before dispatch.
    let flag_aliases: [(&str, &str); 24] = [
        ("--sound", "--sonido"),
        ("--marks", "--marcas"),
        ("--take", "--toma"),
        ("--cut", "--corte"),
        ("--view", "--vista"),
        ("--instant", "--instante"),
        ("--provenance-kind", "--procedencia-kind"),
        ("--provenance-desc", "--procedencia-desc"),
        ("--provenance-origin", "--procedencia-origen"),
        ("--provenance-declares", "--procedencia-declara"),
        ("--guide-manifest", "--guia-manifiesto"),
        ("--annotation", "--anotacion"),
        ("--class", "--clase"),
        ("--text", "--texto"),
        ("--reason", "--motivo"),
        ("--limit", "--tope"),
        ("--date", "--fecha"),
        ("--provider", "--proveedor"),
        ("--result", "--resultado"),
        ("--response", "--respuesta"),
        ("--client", "--cliente"),
        ("--reconcile", "--conciliar"),
        ("--simulated", "--simulada"),
        ("--normalize", "--normalizar"),
    ];
    let args: Vec<String> = raw_args
        .iter()
        .map(|arg| {
            let normalized = flag_aliases.iter().fold(arg.clone(), |acc, (en, es)| {
                if acc == *en {
                    (*es).to_string()
                } else if let Some(rest) = acc.strip_prefix(&format!("{en}=")) {
                    format!("{es}={rest}")
                } else {
                    acc
                }
            });
            let value_aliases: [(&str, &str, &str); 11] = [
                ("--proveedor", "rejected", "rechazo"),
                ("--resultado", "confirmed", "confirmada"),
                ("--resultado", "rejected", "rechazada"),
                ("--clase", "temporal_offset", "desfase_temporal"),
                ("--clase", "subject_absent", "sujeto_ausente"),
                ("--clase", "subject_duplicated", "sujeto_duplicado"),
                ("--clase", "different_camera", "camara_distinta"),
                ("--clase", "other", "other"),
                ("--vista", "neutral", "neutra"),
                ("--vista", "blue-night", "noche-azul"),
                ("--proveedor", "pending", "pendiente"),
            ];
            let normalized = value_aliases
                .iter()
                .fold(normalized, |acc, (flag, en, es)| {
                    if acc == format!("{flag}={en}") {
                        format!("{flag}={es}")
                    } else {
                        acc
                    }
                });
            // SAI-128: the exact-match aliases above cannot carry
            // a numeric suffix, so `--provider=pending:N` (the
            // spelling help documents) is translated by prefix.
            match normalized.strip_prefix("--proveedor=pending:") {
                Some(n) => format!("--proveedor=pendiente:{n}"),
                None => normalized,
            }
        })
        .collect();
    let raw_command = args.first().map_or("help", String::as_str);
    // SAI-052 registry seam: canonicalize the invoked name (legacy
    // Spanish aliases and flag forms included) through the shared
    // discovery registry before dispatching. Unknown names fall
    // through untouched, preserving the existing error paths.
    let command: &str = match discovery::canonical_command(raw_command) {
        Some(canonical) => canonical,
        None => raw_command,
    };
    if command == "cinematic" {
        let arguments: Vec<std::ffi::OsString> = raw_args[1..]
            .iter()
            .map(|arg| std::ffi::OsString::from(arg.as_str()))
            .collect();
        return saiakera::cinematic_project::run(&arguments);
    }
    if command == "version" {
        if parse_json_flag(&args[1..], "version")? {
            emit(discovery::version_value())?;
        } else {
            println!("{}", discovery::plain_version());
        }
        return Ok(true);
    }
    if command == "capabilities" {
        // SAI-144: compact discovery over the same registry --
        // [--topic QUERY] shortlists at most five operations in
        // at most 2048 bytes, [--describe NAME] publishes one
        // operation's card; neither form changes the legacy
        // [--json] report or the plain listing. SAI-154 adds
        // [--route BRIEF]: one short creative brief routed to
        // its authoring lens with one bounded next action.
        let mut topic: Option<String> = None;
        let mut describe: Option<String> = None;
        let mut route: Option<String> = None;
        let mut as_json = false;
        let mut index = 1;
        while index < args.len() {
            let arg = &args[index];
            let (flag, inline) = match arg.split_once('=') {
                Some((name, value)) if name.starts_with("--") => (name, Some(value.to_string())),
                _ => (arg.as_str(), None),
            };
            match flag {
                "--json" if inline.is_none() && !as_json => as_json = true,
                "--topic" if topic.is_none() => {
                    let value = match inline {
                        Some(value) => value,
                        None => {
                            index += 1;
                            args.get(index).cloned().unwrap_or_default()
                        }
                    };
                    if value.is_empty() {
                        return Err(usage_error(
                            "capabilities --topic requires a query".into(),
                            "capabilities",
                        ));
                    }
                    topic = Some(value);
                }
                "--describe" if describe.is_none() => {
                    let value = match inline {
                        Some(value) => value,
                        None => {
                            index += 1;
                            args.get(index).cloned().unwrap_or_default()
                        }
                    };
                    if value.is_empty() {
                        return Err(usage_error(
                            "capabilities --describe requires an operation name".into(),
                            "capabilities",
                        ));
                    }
                    describe = Some(value);
                }
                "--route" if route.is_none() => {
                    let value = match inline {
                        Some(value) => value,
                        None => {
                            index += 1;
                            args.get(index).cloned().unwrap_or_default()
                        }
                    };
                    if value.is_empty() {
                        return Err(usage_error(
                            "capabilities --route requires a brief".into(),
                            "capabilities",
                        ));
                    }
                    route = Some(value);
                }
                _ => {
                    return Err(usage_error(
                        "capabilities accepts only [--json] [--topic QUERY] [--describe NAME] [--route BRIEF]; try saiakera help"
                            .to_string(),
                        "capabilities",
                    ));
                }
            }
            index += 1;
        }
        let grant = discovery::DiscoveryGrant::cli();
        if let Some(query) = &topic {
            // Compact single-line JSON: the 2048-byte budget is
            // spent on results, not on pretty-printing.
            println!(
                "{}",
                serde_json::to_string(&discovery::topic_value(query, &grant))?
            );
        } else if let Some(brief) = &route {
            // SAI-154: compact single-line JSON, like --topic;
            // the route answer itself carries the byte budget.
            println!(
                "{}",
                serde_json::to_string(&discovery::route_value(brief, &grant))?
            );
        } else if let Some(name) = &describe {
            match discovery::describe_operation(name, &grant) {
                Ok(card) => emit(&card)?,
                Err(error) => {
                    return Err(usage_error(
                        match &error.hint {
                            Some(hint) => format!("{}: {}; {hint}", error.code, error.message),
                            None => format!("{}: {}", error.code, error.message),
                        },
                        "capabilities",
                    ));
                }
            }
        } else if as_json {
            emit(discovery::capabilities_value())?;
        } else {
            print_capabilities_plain();
        }
        return Ok(true);
    }
    if command == "doctor" {
        let request = parse_doctor_args(&args[1..])?;
        let as_json = request.as_json;
        let report = build_doctor_report(&collect_doctor_facts_for(&request));
        if as_json {
            emit(&report)?;
        } else {
            print_doctor_plain(&report);
        }
        // Findings are data: an emitted doctor report is exit 0
        // even when a check WARNs or FAILs (usage errors exit 1).
        return Ok(true);
    }
    if command == "tools" {
        // SAI-214: provider plan/adopt/sync for the guide
        // pair. The name is not in the discovery registry
        // yet (that surface is owned elsewhere); unknown
        // names fall through untouched above, so raw `tools`
        // dispatches here while the registry is unchanged.
        return tools_cli::run_tools(&args[1..]);
    }
    if command == "init" {
        // SAI-053: create a usable project from an embedded template
        // in a NEW directory (default ./puerto). The report is always
        // JSON; creating the project is 0, usage/input/destination
        // errors are 1 with the structured code on stderr.
        let (template, dest) = parse_init_args(&args[1..])?;
        let report =
            project::init_project(&dest, &template, &operation_ctx()).map_err(project_cli_error)?;
        emit(&report)?;
        return Ok(true);
    }
    if command == "demo" {
        // SAI-053: run the embedded Puerto and two-view examples,
        // writing only into the declared NEW output directory
        // (default ./saiakera-demo). Measured findings are report
        // data (0); without ffmpeg on PATH the guide-video step is
        // declared not_run in the report, never faked; usage,
        // input, destination and operation-abort errors are 1.
        let dest = parse_demo_args(&args[1..])?;
        let report = project::run_demo(&dest, &operation_ctx()).map_err(project_cli_error)?;
        emit(&report)?;
        return Ok(true);
    }
    if command == "schema" {
        emit(schema_value())?;
        return Ok(true);
    }
    if command == "mcp" {
        // SAI-021: local MCP surface over stdio, only with --features mcp; without the feature the command is rejected and the v1 CLI does not change.
        #[cfg(feature = "mcp")]
        {
            let config = mcp::Config::parse(&args[1..])?;
            mcp::run_stdio(&config)?;
            return Ok(true);
        }
        #[cfg(not(feature = "mcp"))]
        {
            return Err(
                "El comando mcp requiere compilar con --features mcp (SAI-021); sin la feature la CLI habitual no cambia"
                    .into(),
            );
        }
    }
    if matches!(command, "help" | "--help" | "-h") {
        print!("{HELP_TEXT}");
        return Ok(true);
    }
    if command == "film" {
        if args.len() != 2 {
            return Err("Incorrect command or argument count. Try saiakera help".into());
        }
        let f = film::load(&args[1])?;
        emit(&f.report_with_ctx(&operation_ctx())?)?;
        return Ok(true);
    }
    if command == "guide" {
        let (sound, marks, pos) = split_sound(&args[1..], true)?;
        if !(2..=3).contains(&pos.len()) {
            return Err("Incorrect command or argument count. Try saiakera help".into());
        }
        if marks.is_some() && !sound {
            return Err(
                "--marcas only takes effect with --sonido in guide; without --sonido the guide carries no track"
                    .into(),
            );
        }
        let request = sound.then_some(guide::SoundRequest { marks });
        let report = match &request {
            Some(request) => guide::run_with_sound_ctx(
                &pos[0],
                &pos[1],
                pos.get(2).map(String::as_str),
                Some(request),
                &operation_ctx(),
            )?,
            None => guide::run_with_ctx(
                &pos[0],
                &pos[1],
                pos.get(2).map(String::as_str),
                &operation_ctx(),
            )?,
        };
        emit(&report)?;
        return Ok(true);
    }
    if matches!(command, "sonido" | "sound") {
        let (_, marks, pos) = split_sound(&args[1..], false)?;
        if pos.len() != 2 {
            return Err("Incorrect command or argument count. Try saiakera help".into());
        }
        let report = sound::run(&pos[0], &pos[1], marks.as_deref())?;
        emit(&report)?;
        return Ok(true);
    }
    if command == "narration" {
        // SAI-190 family: `mix` over an existing cut and text-only
        // subtitle `correct` (legacy: corregir). Both publish JSON
        // reports and never overwrite a destination.
        let sub = args.get(1).map(String::as_str).unwrap_or("");
        match sub {
            "mix" => {
                let split = split_narration_mix(&args[2..])?;
                if split.positional.len() != 5 {
                    return Err("Incorrect command or argument count. Try saiakera help".into());
                }
                let voice_arg = &split.positional[2];
                let voice_path = if voice_arg == "-" {
                    None
                } else {
                    Some(PathBuf::from(voice_arg))
                };
                if split.guide_only && voice_path.is_some() {
                    return Err(
                        "--guide-only takes voice - (no voice asset); a voice file belongs to the full mix"
                            .into(),
                    );
                }
                let mut options = narration::MixOptions::default();
                if let Some(gain) = split.voice_gain {
                    options.voice_gain_permille = gain;
                }
                if let Some(gain) = split.pulse_gain {
                    options.pulse_gain_permille = gain;
                }
                if let Some(policy) = &split.channel_policy {
                    options.channel_policy = narration::ChannelPolicy::parse(policy)?;
                }
                let ctx = operation_ctx();
                let report = narration::run(
                    &split.positional[0],
                    Path::new(&split.positional[1]),
                    voice_path.as_deref(),
                    Path::new(&split.positional[3]),
                    Path::new(&split.positional[4]),
                    &narration::RunParams {
                        options: &options,
                        ffmpeg: Path::new("ffmpeg"),
                        ffprobe: Path::new("ffprobe"),
                        ctx: &ctx,
                    },
                )?;
                emit(&report)?;
                return Ok(true);
            }
            "correct" | "corregir" => {
                let pos: Vec<&String> = args[2..]
                    .iter()
                    .filter(|arg| !arg.starts_with("--"))
                    .collect();
                if pos.len() != args[2..].len() || pos.len() != 4 {
                    return Err("Incorrect command or argument count. Try saiakera help".into());
                }
                let report = narration::correct_subtitles(
                    Path::new(pos[0]),
                    Path::new(pos[1]),
                    Path::new(pos[2]),
                    Path::new(pos[3]),
                    &operation_ctx(),
                )?;
                emit(&report)?;
                return Ok(true);
            }
            _ => {
                return Err("Incorrect command or argument count. Try saiakera help".into());
            }
        }
    }
    if command == "lesson" {
        return run_lesson(&args);
    }
    if matches!(command, "modulos" | "modules") {
        let opts = modules::parse(&args[1..])?;
        let report = modules::run(&opts)?;
        emit(&report)?;
        // SAI-206 exit policy: still-only follows static visibility;
        // movie mode follows required cut continuity alone (the base
        // camera behind the static preview cannot move it).
        return Ok(report.exit_passed);
    }
    if command == "frame" {
        if args.len() != 3 {
            return Err("Incorrect command or argument count. Try saiakera help".into());
        }
        let frame = film::parse_frame(&args[2])?;
        let f = film::load(&args[1])?;
        emit(&f.query(frame)?)?;
        return Ok(true);
    }
    if command == "clock-range" {
        if args.len() != 4 {
            return Err("Incorrect command or argument count. Try saiakera help".into());
        }
        let start = film::parse_frame(&args[2])?;
        let end = film::parse_frame(&args[3])?;
        let f = film::load(&args[1])?;
        let clock = f.clock_range_with_ctx(film::FrameInterval { start, end }, &operation_ctx())?;
        let mut out = json!({
            "schema": "saiakera.film.clock-range.v1",
            "film": f.film,
            "revision": f.revision(),
            "selected_take_id": serde_json::Value::Null,
        });
        if let serde_json::Value::Object(map) = &mut out
            && let serde_json::Value::Object(clock_map) = serde_json::to_value(&clock)?
        {
            map.extend(clock_map);
        }
        emit(&out)?;
        return Ok(true);
    }
    if command == "repair" {
        if args.len() != 4 {
            return Err("Incorrect command or argument count. Try saiakera help".into());
        }
        let f = film::load(&args[1])?;
        let ends = film::parse_candidate_ends(&args[3])?;
        let report = f.repair_with_ctx(&args[2], &ends, &operation_ctx())?;
        emit(&report)?;
        return Ok(report.status != "conflict");
    }
    if command == "check-film" {
        if args.len() != 5 {
            return Err("Incorrect command or argument count. Try saiakera help".into());
        }
        let f = film::load(&args[1])?;
        let patch = film::load_patch(&args[2])?;
        let ends = film::parse_candidate_ends(&args[4])?;
        let report = f.check_film_patch_with_ctx(&patch, &args[3], &ends, &operation_ctx())?;
        emit(&report)?;
        return Ok(report.passed);
    }
    if matches!(command, "accept" | "takes" | "open-take" | "select") {
        let (store, pos) = split_store(&args[1..])?;
        let (pelicula, resto) = pos
            .split_first()
            .ok_or("Incorrect command or argument count. Try saiakera help")?;
        let f = film::load(pelicula)?;
        match (command, resto.len()) {
            ("accept", 3) => {
                let patch = film::load_patch(&resto[0])?;
                let ends = film::parse_candidate_ends(&resto[2])?;
                let report = takes::accept(&f, &patch, &resto[1], &ends, &store)?;
                emit(&report)?;
                return Ok(report.selected);
            }
            ("takes", 0) => {
                emit(&takes::list(&f, &store)?)?;
                return Ok(true);
            }
            ("open-take", 1) => {
                let report = takes::open_take(&f, &resto[0], &store)?;
                let reproduced = report.check_matches
                    && report
                        .check_recomputed
                        .as_ref()
                        .is_some_and(|c| c.get("passed").and_then(|p| p.as_bool()) == Some(true));
                emit(&report)?;
                return Ok(reproduced);
            }
            ("select", 1) => {
                let target = if resto[0] == "--original" {
                    None
                } else {
                    Some(resto[0].as_str())
                };
                emit(&takes::select(&f, target, &store)?)?;
                return Ok(true);
            }
            _ => {
                return Err("Incorrect command or argument count. Try saiakera help".into());
            }
        }
    }
    if command == "diagnose" {
        // `diagnose` stays cold in this increment (its report declares no counters); asking for it would lie silently.
        if args[1..]
            .iter()
            .any(|a| a == "--cache" || a.starts_with("--cache="))
        {
            return Err(
                "diagnose does not admit --cache in this increment; the cache is in inspect, plan and check"
                    .into(),
            );
        }
        let opts = diagnose::parse(&args[1..])?;
        let report = diagnose::run_with_ctx(&opts, &operation_ctx())?;
        println!("{}", serde_json::to_string(&report)?);
        return Ok(report.passed);
    }
    if command == "compare" {
        // SAI-152: one intent-aware compare per invocation. The wire
        // request (document or installed orrery plan, goals, yaw
        // axis, limit) arrives as a JSON file or on stdin with `-`;
        // the report is one JSON line on stdout. Review, no-match
        // and incomplete are values (exit 0); typed request errors
        // keep their stable codes (exit 1).
        if args.len() != 2 {
            return Err("Usage: compare REQUEST.json | compare -".into());
        }
        let wire: saiakera::compare::CompareWireRequest = if args[1] == "-" {
            use std::io::Read as _;
            let mut bytes = Vec::new();
            std::io::stdin()
                .take(MAX_INPUT_BYTES + 1)
                .read_to_end(&mut bytes)?;
            if bytes.len() as u64 > MAX_INPUT_BYTES {
                return Err(Box::new(InputError::with_path(
                    INPUT_TOO_LARGE,
                    "the compare request exceeds the input cap".to_string(),
                    "-",
                )));
            }
            serde_json::from_slice(&bytes).map_err(|e| {
                InputError::with_path(
                    INVALID_INPUT,
                    format!("compare request does not match the contract: {e}"),
                    "-",
                )
            })?
        } else {
            read_json(Path::new(&args[1]))?
        };
        let request = wire.into_request()?;
        let report = saiakera::compare::evaluate_compare(&request, &operation_ctx())?;
        println!("{}", serde_json::to_string(&report)?);
        return Ok(true);
    }
    if command == "review" {
        // SAI-153: one decisive-review preview per invocation. The wire
        // request (document or installed orrery plan, explicit frames or
        // default selection, limit, images, look) arrives as a JSON file
        // or on stdin with `-`; the report is one JSON line on stdout.
        // References travel by default, encoded stills omit their payload,
        // and typed request errors keep their stable codes (exit 1).
        if args.len() != 2 {
            return Err("Usage: review REQUEST.json | review -".into());
        }
        let wire: saiakera::review::ReviewWireRequest = if args[1] == "-" {
            use std::io::Read as _;
            let mut bytes = Vec::new();
            std::io::stdin()
                .take(MAX_INPUT_BYTES + 1)
                .read_to_end(&mut bytes)?;
            if bytes.len() as u64 > MAX_INPUT_BYTES {
                return Err(Box::new(InputError::with_path(
                    INPUT_TOO_LARGE,
                    "the review request exceeds the input cap".to_string(),
                    "-",
                )));
            }
            serde_json::from_slice(&bytes).map_err(|e| {
                InputError::with_path(
                    INVALID_INPUT,
                    format!("review request does not match the contract: {e}"),
                    "-",
                )
            })?
        } else {
            read_json(Path::new(&args[1]))?
        };
        let request = wire.into_request()?;
        let report = saiakera::review::preview_review(&request, &operation_ctx())?;
        println!("{}", serde_json::to_string(&report)?);
        return Ok(true);
    }
    if command == "storyboard" {
        // SAI-177: one editable eight-panel storyboard per
        // invocation. Without an output argument the board
        // manifest (zero encodes) or, when caption edits are
        // named, the edited board view is one JSON line on
        // stdout. With OUTPUT.html the plan must name the
        // sheet operation: panels materialize through their
        // review references and the printable page is written
        // to the new destination (existing files protected);
        // the summary JSON line reports revisions, digests
        // and rasterization counters. Typed refusals keep
        // their stable codes (exit 1).
        if args.len() != 2 && args.len() != 3 {
            return Err(
                "Usage: storyboard REQUEST.json [OUTPUT.html] | storyboard - [OUTPUT.html]".into(),
            );
        }
        let wire: saiakera::storyboard::StoryboardWireRequest = if args[1] == "-" {
            use std::io::Read as _;
            let mut bytes = Vec::new();
            std::io::stdin()
                .take(MAX_INPUT_BYTES + 1)
                .read_to_end(&mut bytes)?;
            if bytes.len() as u64 > MAX_INPUT_BYTES {
                return Err(Box::new(InputError::with_path(
                    INPUT_TOO_LARGE,
                    "the storyboard request exceeds the input cap".to_string(),
                    "-",
                )));
            }
            serde_json::from_slice(&bytes).map_err(|e| {
                InputError::with_path(
                    INVALID_INPUT,
                    format!("storyboard request does not match the contract: {e}"),
                    "-",
                )
            })?
        } else {
            read_json(Path::new(&args[1]))?
        };
        let (request, plan) = wire.into_native()?;
        let wants_sheet = args.len() == 3;
        if wants_sheet && plan.operation != saiakera::storyboard::OP_SHEET {
            return Err(Box::new(saiakera::storyboard::StoryboardError {
                code: saiakera::storyboard::INVALID_OPERATION,
                message: "an OUTPUT.html argument requires operation \"sheet\"".to_string(),
                path: Some("operation".to_string()),
                next_action: Some(
                    "name operation \"sheet\" alongside the output path, or omit the path for the manifest"
                        .to_string(),
                ),
            }));
        }
        if !wants_sheet && plan.operation == saiakera::storyboard::OP_SHEET {
            return Err(Box::new(saiakera::storyboard::StoryboardError {
                code: saiakera::storyboard::INVALID_OPERATION,
                message: "operation \"sheet\" requires an OUTPUT.html argument".to_string(),
                path: Some("operation".to_string()),
                next_action: Some(
                    "name the output page path, or omit operation for the manifest".to_string(),
                ),
            }));
        }
        let ctx = operation_ctx();
        let mut session = saiakera::storyboard::StoryboardSession::new();
        let manifest = session.build_manifest(&request, &ctx)?;
        saiakera::storyboard::apply_plan(&mut session, &plan, &ctx)?;
        if wants_sheet {
            use std::io::Write as _;
            let html = session.export_sheet()?;
            let mut file = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&args[2])
                .map_err(|e| format!("cannot create {}: {e}", args[2]))?;
            file.write_all(html.as_bytes())?;
            let summary = session.sheet_summary(Some(args[2].clone()))?;
            println!("{}", serde_json::to_string(&summary)?);
            return Ok(true);
        }
        if plan.edits.is_empty() && !plan.undo_last {
            println!("{}", serde_json::to_string(&manifest)?);
        } else {
            println!("{}", serde_json::to_string(&session.view()?)?);
        }
        return Ok(true);
    }
    if command == "animatic" {
        // SAI-182: publish the validated range manifest of
        // one storyboard, or encode its held materialized
        // stills as a labelled animatic movie. Without an
        // output argument the manifest (zero encodes, zero
        // draws) is one JSON line on stdout. With
        // OUTPUT.mp4 the timeline validates first, every
        // panel materializes once through its review
        // reference, and the held stills encode with zero
        // new scene renders; the report JSON line discloses
        // retained frames and never certifies continuous
        // action. Existing destinations are protected.
        if args.len() != 2 && args.len() != 3 {
            return Err(
                "Usage: animatic REQUEST.json [OUTPUT.mp4] | animatic - [OUTPUT.mp4]".into(),
            );
        }
        let wire: saiakera::animatic::AnimaticWireRequest = if args[1] == "-" {
            use std::io::Read as _;
            let mut bytes = Vec::new();
            std::io::stdin()
                .take(MAX_INPUT_BYTES + 1)
                .read_to_end(&mut bytes)?;
            if bytes.len() as u64 > MAX_INPUT_BYTES {
                return Err(Box::new(InputError::with_path(
                    INPUT_TOO_LARGE,
                    "the animatic request exceeds the input cap".to_string(),
                    "-",
                )));
            }
            serde_json::from_slice(&bytes).map_err(|e| {
                InputError::with_path(
                    INVALID_INPUT,
                    format!("animatic request does not match the contract: {e}"),
                    "-",
                )
            })?
        } else {
            read_json(Path::new(&args[1]))?
        };
        let (request, plan) = wire.into_native()?;
        let source_rate = request.document.film.rate();
        let ctx = operation_ctx();
        let mut board = saiakera::storyboard::StoryboardSession::new();
        board.build_manifest(&request, &ctx)?;
        let mut session = saiakera::animatic::AnimaticSession::new();
        let manifest =
            saiakera::animatic::prepare_animatic(&mut session, &board, &plan, source_rate)?.clone();
        if args.len() == 2 {
            println!("{}", serde_json::to_string(&manifest)?);
            return Ok(true);
        }
        for panel in &manifest.ranges {
            board.materialize(panel.panel_index, &ctx)?;
        }
        let profile = saiakera::animatic::AnimaticProfile::board_surface(manifest.output_rate);
        let report = session.encode(&board, &profile, &ctx, &mut |_| {})?;
        let movie = session
            .last_complete()
            .map(|done| done.bytes.clone())
            .expect("encode just completed");
        use std::io::Write as _;
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&args[2])
            .map_err(|e| format!("cannot create {}: {e}", args[2]))?;
        file.write_all(&movie)?;
        println!("{}", serde_json::to_string(&report)?);
        return Ok(true);
    }
    if command == "comic" {
        // SAI-188: lay out two comic pages over one
        // storyboard. Without an output argument the
        // bounded layout (zero encodes, zero draws) is one
        // JSON line. With OUTPUT.html the operation must
        // name the export: panels materialize through
        // their review references and the self-contained
        // pages are written to the new destination
        // (existing files protected); the summary JSON
        // line reports revisions and draw counters. Typed
        // refusals keep their stable codes (exit 1).
        if args.len() != 2 && args.len() != 3 {
            return Err("Usage: comic REQUEST.json [OUTPUT.html] | comic - [OUTPUT.html]".into());
        }
        let wire: saiakera::comic::ComicWireRequest = if args[1] == "-" {
            use std::io::Read as _;
            let mut bytes = Vec::new();
            std::io::stdin()
                .take(MAX_INPUT_BYTES + 1)
                .read_to_end(&mut bytes)?;
            if bytes.len() as u64 > MAX_INPUT_BYTES {
                return Err(Box::new(InputError::with_path(
                    INPUT_TOO_LARGE,
                    "the comic request exceeds the input cap".to_string(),
                    "-",
                )));
            }
            serde_json::from_slice(&bytes).map_err(|e| {
                InputError::with_path(
                    INVALID_INPUT,
                    format!("comic request does not match the contract: {e}"),
                    "-",
                )
            })?
        } else {
            read_json(Path::new(&args[1]))?
        };
        let (request, comic_request, operation, balloon_edits, undo_last) = wire.into_native()?;
        let wants_export = args.len() == 3;
        if wants_export && operation != saiakera::comic::OP_EXPORT {
            return Err(Box::new(saiakera::comic::ComicError {
                code: saiakera::comic::INVALID_OPERATION,
                message: "an OUTPUT.html argument requires operation \"export\"".to_string(),
                page_ref: None,
                panel_ref: None,
                next_action: Some(
                    "name operation \"export\" alongside the output path, or omit the path for the layout"
                        .to_string(),
                ),
            }));
        }
        if !wants_export && operation == saiakera::comic::OP_EXPORT {
            return Err(Box::new(saiakera::comic::ComicError {
                code: saiakera::comic::INVALID_OPERATION,
                message: "operation \"export\" requires an OUTPUT.html argument".to_string(),
                page_ref: None,
                panel_ref: None,
                next_action: Some(
                    "name the output page path, or omit operation for the layout".to_string(),
                ),
            }));
        }
        let ctx = operation_ctx();
        let mut board = saiakera::storyboard::StoryboardSession::new();
        board.build_manifest(&request, &ctx)?;
        let view = board.view()?;
        let mut session = saiakera::comic::ComicSession::new();
        session.build(&view, &comic_request)?;
        saiakera::comic::apply_balloon_edits(&mut session, &balloon_edits, undo_last)?;
        let layout = session.layout()?.clone();
        if wants_export {
            let mut stills: std::collections::BTreeMap<usize, Vec<u8>> =
                std::collections::BTreeMap::new();
            for panel in &layout.reading_order {
                board.materialize(*panel, &ctx)?;
                stills.insert(*panel, board.encoded_still_bytes(*panel)?.to_vec());
            }
            let html = saiakera::comic::export_pages_html(&layout, &stills, 1.0);
            use std::io::Write as _;
            let mut file = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&args[2])
                .map_err(|e| format!("cannot create {}: {e}", args[2]))?;
            file.write_all(html.as_bytes())?;
            println!(
                "{}",
                serde_json::json!({
                    "schema": layout.schema,
                    "source_revision": layout.source_revision,
                    "comic_revision": layout.comic_revision,
                    "edit_count": layout.edit_count,
                    "pages": layout.pages.len(),
                    "panels": layout.counters.panels_placed,
                    "balloons_placed": layout.counters.balloons_placed,
                    "balloons_overflow": layout.counters.balloons_overflow,
                    "transcript_entries": layout.transcript.len(),
                    "pose_renders": layout.counters.pose_renders,
                    "still_renders": layout.counters.still_renders,
                    "rasterizations": board.rasterizations(),
                    "approves_take": layout.approves_take,
                    "certifies_source_shot": layout.certifies_source_shot,
                    "output": args[2],
                })
            );
            return Ok(true);
        }
        println!("{}", serde_json::to_string(&layout)?);
        return Ok(true);
    }
    if command == "finish" {
        // SAI-192: publish the SAI-171 finish-visibility
        // evidence over the shared typed request. Without
        // an output argument the bounded report (verdicts,
        // counts, full evidence keys, Director summary) is
        // one JSON line on stdout; finish refusals keep
        // their stable codes (exit 1, structured error).
        if args.len() != 2 {
            return Err("Usage: finish REQUEST.json | finish -".into());
        }
        let wire: saiakera::finish_publication::FinishVisibilityRequest = if args[1] == "-" {
            use std::io::Read as _;
            let mut bytes = Vec::new();
            std::io::stdin()
                .take(MAX_INPUT_BYTES + 1)
                .read_to_end(&mut bytes)?;
            if bytes.len() as u64 > MAX_INPUT_BYTES {
                return Err(Box::new(InputError::with_path(
                    INPUT_TOO_LARGE,
                    "the finish request exceeds the input cap".to_string(),
                    "-",
                )));
            }
            serde_json::from_slice(&bytes).map_err(|e| {
                InputError::with_path(
                    INVALID_INPUT,
                    format!("finish request does not match the contract: {e}"),
                    "-",
                )
            })?
        } else {
            read_json(Path::new(&args[1]))?
        };
        let report = saiakera::finish_publication::evaluate(&wire)?;
        println!("{}", serde_json::to_string(&report)?);
        return Ok(true);
    }
    if command == "conditioning" {
        // SAI-238: rehearsal conditioning exchange. Bare
        // `conditioning REHEARSAL.json` prints the typed
        // conditioning pack. `--candidate` conditions one
        // frame and stores its sealed candidate through
        // the deterministic MOCK executor (its receipt
        // names that backend; no ComfyUI, Python or model
        // ran). `--promote` is the Director step: it
        // approves the named candidate against the
        // expected revision and refuses stale, wrong-clock
        // or dimension-mismatched candidates untouched.
        use saiakera::rehearsal_exchange as exchange;
        if args.len() < 2 {
            return Err(
                "Usage: conditioning REHEARSAL.json [--candidate --shot=ID --frame=N --store=DIR | --promote=CANDIDATE_ID --store=DIR --expected-revision=HEX]"
                    .into(),
            );
        }
        let doc: saiakera::modules::rehearsal::Rehearsal =
            read_json(Path::new(&args[1]))?;
        let (mut want_candidate, mut shot, mut frame, mut store, mut promote, mut expected) =
            (false, None, None, None, None, None);
        for flag in &args[2..] {
            if flag == "--candidate" {
                want_candidate = true;
            } else if let Some(v) = flag.strip_prefix("--shot=") {
                shot = Some(v.to_string());
            } else if let Some(v) = flag.strip_prefix("--frame=") {
                frame = Some(v.parse::<u32>().map_err(|_| {
                    format!("conditioning --frame is not a frame number: {v}")
                })?);
            } else if let Some(v) = flag.strip_prefix("--store=") {
                store = Some(PathBuf::from(v));
            } else if let Some(v) = flag.strip_prefix("--promote=") {
                promote = Some(v.to_string());
            } else if let Some(v) = flag.strip_prefix("--expected-revision=") {
                expected = Some(v.to_string());
            } else {
                return Err(format!("conditioning flag is not recognized: {flag}").into());
            }
        }
        if want_candidate && promote.is_some() {
            return Err(
                "conditioning --candidate and --promote are exclusive: production never approves"
                    .into(),
            );
        }
        let pack = exchange::export_conditioning_pack(&doc)?;
        if let Some(candidate_id) = &promote {
            let store = store.ok_or("conditioning --promote requires --store=DIR")?;
            let expected = expected
                .ok_or("conditioning --promote requires --expected-revision=HEX")?;
            let receipt = exchange::promote_candidate(&store, &pack, candidate_id, &expected)?;
            println!("{}", serde_json::to_string(&receipt)?);
            return Ok(true);
        }
        if want_candidate {
            let shot = shot.ok_or("conditioning --candidate requires --shot=ID")?;
            let frame = frame.ok_or("conditioning --candidate requires --frame=N")?;
            let store = store.ok_or("conditioning --candidate requires --store=DIR")?;
            let sample = exchange::condition_sample(&doc, frame)?;
            if sample.shot != shot {
                return Err(format!(
                    "conditioning --shot={shot} does not match frame {frame}, which belongs to shot {}",
                    sample.shot
                )
                .into());
            }
            let request = exchange::conditioned_request(&pack, &sample)?;
            let candidate = exchange::produce_candidate(
                &pack,
                &request,
                &exchange::DeterministicFakeExecutor,
            )?;
            exchange::store_candidate(&store, &candidate)?;
            println!("{}", serde_json::to_string(&candidate)?);
            return Ok(true);
        }
        println!("{}", serde_json::to_string(&pack)?);
        return Ok(true);
    }
    if command == "provenance" {
        // SAI-239: media provenance inspection. Prints the
        // typed report over one artifact plus the
        // independent receipts supplied beside it; every
        // field is attributed declared/measured/
        // observed_historical/unknown (SAI-246: lock/provision
        // model digests stay historical unless
        // --installed-model supplies bytes to rehash;
        // SAI-254: lock environment values observed at
        // capture stay historical likewise),
        // embedded PNG metadata is recovered when present,
        // and the report never approves cinematographically
        // (approval remains the Director promotion above).
        use saiakera::media_provenance as provenance;
        if args.len() < 2 {
            return Err(
                "Usage: provenance ARTIFACT.png [--summary] [--receipt=FILE] [--runtime-lock=FILE] [--provision-receipt=FILE] [--model-digest=HEX|unknown] [--installed-model=FILE] [--visual=not_evaluated|incomplete|evaluated] [--visual-detail=TEXT] [--visual-evaluator=TEXT]"
                    .into(),
            );
        }
        let mut summary_only = false;
        let artifact = PathBuf::from(&args[1]);
        let (mut receipt_path, mut lock_path, mut provision_path, mut model_digest) =
            (None, None, None, None);
        let mut installed_model_path: Option<PathBuf> = None;
        let mut visual = provenance::VisualEvaluationInput::default();
        for flag in &args[2..] {
            if flag == "--summary" {
                summary_only = true;
            } else if let Some(v) = flag.strip_prefix("--receipt=") {
                receipt_path = Some(PathBuf::from(v));
            } else if let Some(v) = flag.strip_prefix("--runtime-lock=") {
                lock_path = Some(PathBuf::from(v));
            } else if let Some(v) = flag.strip_prefix("--provision-receipt=") {
                provision_path = Some(PathBuf::from(v));
            } else if let Some(v) = flag.strip_prefix("--model-digest=") {
                model_digest = Some(v.to_string());
            } else if let Some(v) = flag.strip_prefix("--installed-model=") {
                installed_model_path = Some(PathBuf::from(v));
            } else if let Some(v) = flag.strip_prefix("--visual=") {
                visual.status = provenance::VisualEvaluationInput::parse_status(v)?;
            } else if let Some(v) = flag.strip_prefix("--visual-detail=") {
                visual.detail = Some(v.to_string());
            } else if let Some(v) = flag.strip_prefix("--visual-evaluator=") {
                visual.evaluator = Some(v.to_string());
            } else {
                return Err(format!("provenance flag is not recognized: {flag}").into());
            }
        }
        let mut inputs = provenance::InspectionInputs {
            model_digest_override: model_digest,
            installed_model_path,
            visual,
            ..provenance::InspectionInputs::default()
        };
        if let Some(path) = &receipt_path {
            inputs.receipt = Some(provenance::load_generation_receipt(path)?);
        }
        if let Some(path) = &lock_path {
            inputs.runtime_lock = Some(provenance::load_runtime_lock(path)?);
        }
        if let Some(path) = &provision_path {
            inputs.provision_receipt = Some(provenance::load_provision_receipt(path)?);
        }
        let report = provenance::inspect_artifact(&artifact, &inputs)?;
        // SAI-247: --summary publishes the same bounded
        // projection the granted MCP/Code Mode/SDK surfaces
        // publish, so one artifact attributes identically
        // everywhere; the default stays the full report.
        if summary_only {
            println!(
                "{}",
                serde_json::to_string(&report.surface_summary().bounded_value())?
            );
        } else {
            println!("{}", serde_json::to_string(&report)?);
        }
        return Ok(true);
    }
    if command == "package" {
        // SAI-028: local rehearsal package with versioned manifest. Create returns 0 with the package sealed; validate returns 0 only if the package is intact and the revision, if requested, matches (with no expected revision, declared `unverified`).
        let flags = split_package(&args[1..])?;
        let modes = u8::from(flags.take_id_flag.is_some())
            + u8::from(flags.original)
            + u8::from(flags.patch.is_some());
        if modes > 1 {
            return Err(
                "--toma, --original y --patch son excluyentes: elige un solo origen".into(),
            );
        }
        if let Some(dir) = &flags.validate {
            if !flags.positional.is_empty() || modes > 0 || flags.sound || flags.marks.is_some() {
                return Err(
                    "package --validate DIR no admite posicionales ni --toma/--original/--patch/--sonido/--marcas"
                        .into(),
                );
            }
            let report = package::run_validate(dir, flags.expected_revision.as_deref())?;
            let valid = report.valid;
            emit(&report)?;
            return Ok(valid);
        }
        if flags.marks.is_some() && !flags.sound {
            return Err(
                "--marcas solo tiene efecto con --sonido en package; sin --sonido el paquete no lleva pista"
                    .into(),
            );
        }
        let source = if let Some(id) = &flags.take_id_flag {
            package::SourceKind::Take(id.clone())
        } else if flags.original {
            package::SourceKind::Original
        } else if let Some(patch_path) = &flags.patch {
            let fines = flags
                .positional
                .get(3)
                .ok_or("package --patch PARCHE exige PELICULA PLANO DESTINO FINES")?;
            package::SourceKind::Patch {
                patch_path: patch_path.clone(),
                authorized_ends_cm: film::parse_candidate_ends(fines)?,
            }
        } else {
            package::SourceKind::Auto
        };
        let (pelicula, plano, destino) = match (flags.patch.is_some(), flags.positional.len()) {
            (false, 3) => (
                flags.positional[0].clone(),
                flags.positional[1].clone(),
                flags.positional[2].clone(),
            ),
            (true, 4) => (
                flags.positional[0].clone(),
                flags.positional[1].clone(),
                flags.positional[2].clone(),
            ),
            _ => {
                return Err("Incorrect command or argument count. Try saiakera help".into());
            }
        };
        let opts = package::CreateOptions {
            film_path: pelicula,
            shot: plano,
            dest: PathBuf::from(destino),
            source,
            store: flags.store.clone(),
            expected_revision: flags.expected_revision.clone(),
            sound: flags.sound.then_some(guide::SoundRequest {
                marks: flags.marks.clone(),
            }),
        };
        emit(&package::run_create(&opts)?)?;
        return Ok(true);
    }
    if command == "note" {
        let (recorded, budget, pos) = split_note_flags(&args[1..])?;
        if pos.len() != 2 {
            return Err("Incorrect command or argument count. Try saiakera help".into());
        }
        let report = run_note(&pos[0], &pos[1], recorded.as_deref(), budget)?;
        let passed = report.passed();
        emit(&report)?;
        return Ok(passed);
    }
    if command == "glb" {
        // SAI-026: measure a declared subject (box or local GLB). The measure goes to stdout; any rejection names the subject and exits 1 with no partial measure. SAI-027: with `--at` the articulated pose is sampled and the posed measure published; without `--at` behavior is SAI-026's intact.
        let flags = split_glb_flags(&args[1..])?;
        if flags.positional.len() != 1 {
            return Err("Incorrect command or argument count. Try saiakera help".into());
        }
        if let Some(time) = flags.at {
            let posed = run_glb_at(Path::new(&flags.positional[0]), time, flags.clip)?;
            emit(glb_pose_json(&posed))?;
        } else {
            let measure = run_glb(Path::new(&flags.positional[0]), flags.view)?;
            emit(&measure)?;
        }
        return Ok(true);
    }
    if matches!(command, "ciego" | "blind") {
        // SAI-017: blind package and capture protocol. The CLI only dispatches to the `modules::blind` API injecting real UTC time as clock; the report goes to stdout (0 success) and protocol errors keep their stable code in the error JSON (1). `--validate` returns 0 if the package is valid and 2 if not (`valid:false`).
        let flags = split_blind(&args[1..])?;
        if let Some(dir) = &flags.validate {
            if !flags.positional.is_empty()
                || flags.cut.is_some()
                || flags.view.is_some()
                || flags.instant.is_some()
                || flags.provenance_kind.is_some()
                || flags.provenance_desc.is_some()
            {
                return Err(
                    "ciego --validate PACKAGE admits no suboperation nor --corte/--vista/--instante/--procedencia-*"
                        .into(),
                );
            }
            let report = modules::blind::validate_package(dir)?;
            let valid = report.valid;
            emit(&report)?;
            return Ok(valid);
        }
        let cut = flags.cut.unwrap_or(BLIND_DEFAULT_CUT);
        let apariencia = blind_appearance(&flags)?;
        let provenance = blind_provenance(&flags);
        let reloj = || now_utc_iso8601();
        let pos = &flags.positional;
        match pos.first().map(String::as_str) {
            Some("build") if pos.len() == 3 => {
                let doc = load_rehearsal(&pos[1])?;
                let report = modules::blind::build(&doc, Path::new(&pos[2]), cut, &apariencia)?;
                emit(&report)?;
                return Ok(true);
            }
            Some("resto" | "rest") if pos.len() == 3 => {
                let doc = load_rehearsal(&pos[1])?;
                let report = modules::blind::generate_revelation(
                    &doc,
                    Path::new(&pos[2]),
                    cut,
                    &apariencia,
                )?;
                emit(&report)?;
                return Ok(true);
            }
            Some("respuesta" | "response") if pos.len() == 3 => {
                let text = read_blind_text(&pos[2], "la respuesta")?;
                let report = modules::blind::save_response(
                    Path::new(&pos[1]),
                    &text,
                    flags.instant.as_deref(),
                    &provenance,
                    &reloj,
                )?;
                emit(&report)?;
                return Ok(true);
            }
            Some("entregar" | "deliver") if pos.len() == 3 => {
                let report = modules::blind::deliver_revelation(
                    Path::new(&pos[1]),
                    Path::new(&pos[2]),
                    &reloj,
                )?;
                emit(&report)?;
                return Ok(true);
            }
            Some("compare") if pos.len() == 3 => {
                let text = read_blind_text(&pos[2], "the comparison")?;
                let report = modules::blind::save_comparison(
                    Path::new(&pos[1]),
                    &text,
                    flags.instant.as_deref(),
                    &provenance,
                    &reloj,
                )?;
                emit(&report)?;
                return Ok(true);
            }
            _ => {
                return Err(
                    "Uso de ciego: build ENSAYO DESTINO | resto ENSAYO CUSTODIA.mp4 | \
                     respuesta PAQUETE TEXTO.txt | entregar PAQUETE CUSTODIA.mp4 | \
                     compare PAQUETE TEXTO.txt | --validate PAQUETE. Prueba saiakera help"
                        .into(),
                );
            }
        }
    }
    if matches!(command, "estilo" | "style") {
        // SAI-029: declared visual appearance without advancing the reveal. `preview` writes the side-by-side sheet without attaching anything; `attach` materializes the manifest (the guard rejects without publishing); `compare` marks only the takes and junctions affected when substituting. The JSON report goes to stdout (0 success; 1 usage, contract or guard).
        let (cut, pos) = split_style(&args[1..])?;
        let cut = cut.unwrap_or(BLIND_DEFAULT_CUT);
        match pos.first().map(String::as_str) {
            Some("preview") if pos.len() == 4 => {
                let doc = load_rehearsal(&pos[1])?;
                let (decl, dir) = style::load_declaration(Path::new(&pos[2]))?;
                let report = style::write_preview(&doc, &decl, &dir, cut, Path::new(&pos[3]))?;
                emit(&report)?;
                return Ok(true);
            }
            Some("attach") if pos.len() == 4 => {
                let doc = load_rehearsal(&pos[1])?;
                let (decl, dir) = style::load_declaration(Path::new(&pos[2]))?;
                let manifiesto = style::attach(&doc, &decl, &dir, cut, Path::new(&pos[3]))?;
                emit(&manifiesto)?;
                return Ok(true);
            }
            Some("compare") if pos.len() == 3 => {
                let antes = style::load_manifest(Path::new(&pos[1]))?;
                let despues = style::load_manifest(Path::new(&pos[2]))?;
                emit(&style::compare(&antes, &despues)?)?;
                return Ok(true);
            }
            _ => {
                return Err("Uso de estilo: preview ENSAYO DECLARACION INFORME.html | \
                     attach ENSAYO DECLARACION MANIFIESTO.json | \
                     compare ANTES.json DESPUES.json [--corte=N]. Prueba saiakera help"
                    .into());
            }
        }
    }
    if matches!(command, "peticion" | "request") {
        // SAI-031: local preparation of a request against a declared catalog. The plan goes to stdout and emitting it is success (0), including incompatible and unverified verdicts, which are plan data; 1 only if usage or input are invalid. There is never network: the plan declares zero loads and zero generations.
        let (date, pos) = split_request(&args[1..])?;
        if pos.len() != 2 {
            return Err("Incorrect command or argument count. Try saiakera help".into());
        }
        let catalog: request::ProviderCatalog = read_json(Path::new(&pos[0]))?;
        let request: request::Request = read_json(Path::new(&pos[1]))?;
        let fecha_referencia = date.unwrap_or_else(today_utc_yyyy_mm_dd);
        let plan = request::prepare(&catalog, &request, &fecha_referencia)?;
        emit(&plan)?;
        return Ok(true);
    }
    if matches!(command, "presupuesto" | "budget") {
        // SAI-032: local comparison of imported or simulated budgets over the `budget` API. The report goes to stdout and emitting it is success (0), including an offer invalid by identity or expiry, an unquoted line and a limit excess, which are report data and not execution errors; 1 only if usage or input are invalid, with the structured BudgetError (code and path) in the error JSON. There is never network nor accounts: the offer is read from a local file or is the packaged simulated one with --simulated, and the API never reads the clock (the CLI injects the date). All report amounts are quotations ("cotizacion" nature), never charges.
        let (date, simulada, pos) = split_budget(&args[1..])?;
        let (offer, solicitud_ruta) = match (simulada, pos.len()) {
            (true, 1) => (budget::simulated_offer()?, pos[0].clone()),
            (false, 2) => (budget::load_offer(Path::new(&pos[0]))?, pos[1].clone()),
            _ => {
                return Err("Incorrect command or argument count. Try saiakera help".into());
            }
        };
        let solicitud_bytes = read_bytes_bounded(Path::new(&solicitud_ruta), MAX_INPUT_BYTES)
            .map_err(|e| budget::BudgetError {
                code: if e.code == INPUT_TOO_LARGE {
                    INPUT_TOO_LARGE
                } else {
                    budget::INVALID_ARGUMENT
                },
                message: e.message,
                path: Some(solicitud_ruta.clone()),
            })?;
        let request: budget::ComparisonRequest =
            serde_json::from_slice(&solicitud_bytes).map_err(|e| budget::BudgetError {
                code: budget::INVALID_ARGUMENT,
                message: format!("La solicitud {solicitud_ruta} no cumple el contrato: {e}"),
                path: None,
            })?;
        let fecha_referencia = date.unwrap_or_else(today_utc_yyyy_mm_dd);
        let informe = budget::compare(&offer, &request, &fecha_referencia)?;
        emit(&informe)?;
        return Ok(true);
    }
    if matches!(command, "autorizacion" | "authorization") {
        // SAI-033: persistent local simulator of authorization, reserve, sending to the fake double, reconciliation and cancellation over the `authorization` API. WITHOUT real sending nor network: the provider is in-process `FakeProvider` and its response is programmed by --provider. The public report goes to stdout with no secrets (the destination account travels only as opaque hash, free reasons do not leave): 0 if the operation executes —including denials fondos_insuficientes, permiso_denegado, vigencia_expirada, estado_incierto, operacion_ya_confirmada and estado_no_enviable, which are results with their code in the report—; 1 if usage or input are invalid, with the structured AuthorizationError (code, message, path) in the error JSON; never 2. The evaluation date is injected by the CLI (--date or real UTC); the API never reads the clock.
        let flags = split_authorization(&args[1..])?;
        let pos = &flags.positional;
        let uso = "Uso de autorizacion: abrir DIR --tope=CANT:UNIDAD | \
             autorizar DIR INTENCION.json | \
             enviar DIR OPERACION [--proveedor=ok|timeout|rechazo] | \
             conciliar DIR OPERACION [--resultado=confirmada|rechazada] [--respuesta=ID] | \
             cancelar DIR OPERACION --motivo=CODIGO | estado DIR \
             [--tope=CANT:UNIDAD] [--fecha=AAAA-MM-DD] [--cliente=ID]. \
             Prueba saiakera help";
        let Some(subop) = pos.first().map(String::as_str) else {
            return Err(uso.into());
        };
        let prohibidas = |nombres: &[&str]| -> Result<(), Box<dyn Error>> {
            for (opcion, presente) in [
                ("--proveedor", flags.provider.is_some()),
                ("--motivo", flags.reason.is_some()),
                ("--resultado", flags.result.is_some()),
                ("--respuesta", flags.response.is_some()),
            ] {
                if presente && nombres.contains(&opcion) {
                    return Err(format!("{opcion} no aplica a `autorizacion {subop}`").into());
                }
            }
            Ok(())
        };
        let date = flags.date.clone().unwrap_or_else(today_utc_yyyy_mm_dd);
        let client = flags.client.as_str();
        match subop {
            "abrir" | "open" => {
                prohibidas(&["--proveedor", "--motivo", "--resultado", "--respuesta"])?;
                if pos.len() != 2 || flags.limit.is_none() {
                    return Err(uso.into());
                }
                let almacen = open_authorization(Path::new(&pos[1]), flags.limit.as_ref())?;
                emit_authorization(&almacen, json!({"suboperacion": "abrir", "codigo": "ok"}))?;
            }
            "autorizar" | "authorize" => {
                prohibidas(&["--proveedor", "--motivo", "--resultado", "--respuesta"])?;
                if pos.len() != 3 {
                    return Err(uso.into());
                }
                let almacen = open_authorization(Path::new(&pos[1]), flags.limit.as_ref())?;
                let intencion_bytes = read_bytes_bounded(Path::new(&pos[2]), MAX_INPUT_BYTES)
                    .map_err(|e| authorization::AuthorizationError {
                        code: if e.code == INPUT_TOO_LARGE {
                            INPUT_TOO_LARGE
                        } else {
                            authorization::INVALID_ARGUMENT
                        },
                        message: e.message,
                        path: Some(pos[2].clone()),
                    })?;
                let intention: authorization::IntentionIdentity =
                    serde_json::from_slice(&intencion_bytes).map_err(|e| {
                        authorization::AuthorizationError {
                            code: authorization::INVALID_ARGUMENT,
                            message: format!(
                                "Intention {} does not meet the contract: {e}",
                                pos[2]
                            ),
                            path: Some(pos[2].clone()),
                        }
                    })?;
                match almacen.authorize(client, &intention, &date) {
                    Ok(result) => {
                        emit_authorization(
                            &almacen,
                            json!({
                                "suboperacion": "autorizar",
                                "codigo": "ok",
                                "operacion_id": result.operation.operation_id,
                                "estado": result.operation.state.name(),
                                "creada": result.created,
                            }),
                        )?;
                    }
                    Err(e) if authorization_is_outcome(e.code) => {
                        emit_authorization(
                            &almacen,
                            json!({"suboperacion": "autorizar", "codigo": e.code, "mensaje": e.message}),
                        )?;
                    }
                    Err(e) => return Err(Box::new(e)),
                }
            }
            "enviar" | "send" => {
                prohibidas(&["--motivo", "--resultado", "--respuesta"])?;
                if pos.len() != 3 {
                    return Err(uso.into());
                }
                let almacen = open_authorization(Path::new(&pos[1]), flags.limit.as_ref())?;
                let mut provider = authorization::FakeProvider::new();
                provider.schedule(programmed_provider(
                    flags.provider.as_deref().unwrap_or("ok"),
                )?);
                match almacen.send(client, &pos[2], &date, &mut provider) {
                    Ok(result) => {
                        let (estado, envio) = match &result {
                            authorization::SendOutcome::Confirmed(_) => {
                                ("confirmada", "confirmada")
                            }
                            authorization::SendOutcome::Uncertain(op) => {
                                (op.state.name(), "incierta")
                            }
                            authorization::SendOutcome::RejectedBeforeAcceptance(op) => {
                                (op.state.name(), "rechazada_antes_de_aceptar")
                            }
                            authorization::SendOutcome::AlreadyConfirmed(_) => {
                                ("confirmada", "ya_confirmada")
                            }
                        };
                        emit_authorization(
                            &almacen,
                            json!({
                                "suboperacion": "enviar",
                                "codigo": "ok",
                                "operacion_id": pos[2],
                                "estado": estado,
                                "envio": envio,
                                "proveedor_llamadas": provider.calls(),
                                "proveedor_envios": provider.sends().len(),
                            }),
                        )?;
                    }
                    Err(e) if authorization_is_outcome(e.code) => {
                        emit_authorization(
                            &almacen,
                            json!({
                                "suboperacion": "enviar",
                                "codigo": e.code,
                                "mensaje": e.message,
                                "operacion_id": pos[2],
                                "proveedor_llamadas": provider.calls(),
                                "proveedor_envios": provider.sends().len(),
                            }),
                        )?;
                    }
                    Err(e) => return Err(Box::new(e)),
                }
            }
            "conciliar" | "reconcile" => {
                prohibidas(&["--proveedor", "--motivo"])?;
                if pos.len() != 3 {
                    return Err(uso.into());
                }
                let almacen = open_authorization(Path::new(&pos[1]), flags.limit.as_ref())?;
                let response = authorization_response_cli(
                    &pos[2],
                    flags.response.as_deref(),
                    flags.result.as_deref(),
                )?;
                match almacen.reconcile(client, &pos[2], &response, &date) {
                    Ok(result) => {
                        emit_authorization(
                            &almacen,
                            json!({
                                "suboperacion": "conciliar",
                                "codigo": "ok",
                                "operacion_id": pos[2],
                                "estado": result.operation.state.name(),
                                "aplicada": result.applied,
                                "motivo": result.reason,
                            }),
                        )?;
                    }
                    Err(e) if authorization_is_outcome(e.code) => {
                        emit_authorization(
                            &almacen,
                            json!({"suboperacion": "conciliar", "codigo": e.code, "mensaje": e.message, "operacion_id": pos[2]}),
                        )?;
                    }
                    Err(e) => return Err(Box::new(e)),
                }
            }
            "cancelar" | "cancel" => {
                prohibidas(&["--proveedor", "--resultado", "--respuesta"])?;
                if pos.len() != 3 {
                    return Err(uso.into());
                }
                let Some(reason) = flags.reason.as_deref() else {
                    return Err(format!("cancel requires an explicit --motivo=CODE: {uso}").into());
                };
                let almacen = open_authorization(Path::new(&pos[1]), flags.limit.as_ref())?;
                match almacen.cancel(client, &pos[2], &date, reason) {
                    Ok(result) => {
                        emit_authorization(
                            &almacen,
                            json!({
                                "suboperacion": "cancelar",
                                "codigo": "ok",
                                "operacion_id": pos[2],
                                "estado": result.operation.state.name(),
                                "aplicada": result.applied,
                            }),
                        )?;
                    }
                    Err(e) if authorization_is_outcome(e.code) => {
                        emit_authorization(
                            &almacen,
                            json!({"suboperacion": "cancelar", "codigo": e.code, "mensaje": e.message, "operacion_id": pos[2]}),
                        )?;
                    }
                    Err(e) => return Err(Box::new(e)),
                }
            }
            "estado" | "state" => {
                prohibidas(&["--proveedor", "--motivo", "--resultado", "--respuesta"])?;
                if pos.len() != 2 {
                    return Err(uso.into());
                }
                let almacen = open_authorization(Path::new(&pos[1]), flags.limit.as_ref())?;
                emit_authorization(&almacen, json!({"suboperacion": "estado", "codigo": "ok"}))?;
            }
            _ => return Err(uso.into()),
        }
        return Ok(true);
    }
    if matches!(command, "tramite" | "processing") {
        // SAI-036: full processing of an authorized generation over the `processing` API, with `TransportSimulator` as sole adapter. WITHOUT network nor real sending in any case: the simulator's response is programmed per process with --provider and the material it delivers is declared with --result. The processing report goes to stdout: 0 if the run executes —including named stoppages (preparation, budget, guardian, authorization, sending firewall, prior rejection and fall after sending), which are report data with their phase and stopped reason, like `authorization` denials—; 1 if usage or input are invalid (unreadable or out-of-contract declaration, unknown --provider, limit-less ledger, existing processing), with the structured ProcessingError (code, message, path) in the stderr error JSON; never 2. `ejecutar` runs in a single process (preparation → budget → authorization over LEDGER_DIR's ledger → sending → query → reception → comparison) because declared inputs and simulator memory live only in process: after a restart, `estado` publishes the persisted report without ever resending.
        let flags = split_processing(&args[1..])?;
        let pos = &flags.positional;
        let uso = "Uso de tramite: ejecutar TRAMITE_DIR LIBRO_DIR DECLARACION.json \
             --resultado=RESULTADO.mp4 [--proveedor=ok|timeout|rechazo|pendiente[:N]] \
             [--conciliar] [--tope=CANT:UNIDAD] [--fecha=AAAA-MM-DD] | \
             estado TRAMITE_DIR. Prueba saiakera help";
        let Some(subop) = pos.first().map(String::as_str) else {
            return Err(uso.into());
        };
        if !matches!(subop, "ejecutar" | "execute" | "estado" | "state") {
            return Err(uso.into());
        }
        validate_processing_flags(subop, &flags)?;
        match subop {
            "ejecutar" | "execute" => {
                if pos.len() != 4 {
                    return Err(uso.into());
                }
                let Some(result) = flags.result.as_ref() else {
                    return Err(format!(
                        "tramite ejecutar exige --resultado=RESULTADO.mp4 (el material \
                         que el simulador entrega al consultar): {uso}"
                    )
                    .into());
                };
                let almacen = open_authorization(Path::new(&pos[2]), flags.limit.as_ref())?;
                let declaracion_ruta = Path::new(&pos[3]);
                let base = declaracion_ruta
                    .parent()
                    .unwrap_or_else(|| Path::new("."))
                    .to_path_buf();
                let declaration = read_processing_declaration(declaracion_ruta)?;
                let date = flags.date.clone().unwrap_or_else(today_utc_yyyy_mm_dd);
                let entradas = processing_inputs(declaration, &base, &date);
                let mut simulador = processing::TransportSimulator::new();
                // SAI-128: the documented default is pending:1
                // (help, both languages); bare pending|pendiente
                // means 2 queries in programmed_processing_provider.
                simulador.schedule(programmed_processing_provider(
                    flags.provider.as_deref().unwrap_or("pendiente:1"),
                )?);
                simulador.next_send_result(result.clone());
                let mut tramite = processing::Processing::new(Path::new(&pos[1]), entradas)?;
                let mut informe =
                    tramite.run_full(&almacen, &mut simulador, TRAMITE_MAX_CONSULTAS)?;
                if flags.reconcile && informe.phase == processing::PHASE_SENT_UNCERTAIN {
                    match tramite.reconcile_explicitly(&almacen, &mut simulador) {
                        Ok(_) => {
                            informe = tramite.receive_and_compare()?;
                        }
                        Err(e) if e.code == authorization::UNCERTAIN_STATE => {
                            informe = tramite.report();
                        }
                        Err(e) => return Err(Box::new(e)),
                    }
                }
                emit(&informe)?;
            }
            "estado" | "state" => {
                if pos.len() != 2 {
                    return Err(uso.into());
                }
                let tramite = processing::Processing::open(Path::new(&pos[1]))?;
                emit(tramite.report())?;
            }
            _ => return Err(uso.into()),
        }
        return Ok(true);
    }
    if command == "job" {
        return run_job(&args[1..]);
    }
    if command == "media" {
        return run_media(&args[1..]);
    }
    if matches!(command, "recibida" | "received") {
        // SAI-034: received take compared with the guide. The JSON report goes to stdout and emitting it is success (0), including a located first deviation or the `pendiente_inspeccion` state without annotation, which are report results and never an inherited approval; 1 if usage or input are invalid, with the module's stable code in the error JSON; never 2.
        let flags = split_received(&args[1..])?;
        let pos = &flags.positional;
        let usage = "Uso de recibida: importar GUIA.mp4 RECIBIDA.mp4 REGISTRO_DIR \
             [--procedencia-origen=TEXTO] [--procedencia-declara=TEXTO] \
             [--guia-manifiesto=RUTA] | compare GUIA.mp4 REGISTRO_DIR|RECIBIDA.mp4 \
             [--anotacion=FICHERO] [--guia-manifiesto=RUTA] | \
             clasificar REGISTRO_DIR GUIA.mp4 --clase=CLASE [--texto=TEXTO] \
             [--guia-manifiesto=RUTA] | rechazar REGISTRO_DIR GUIA.mp4 \
             [--motivo=TEXTO] [--guia-manifiesto=RUTA] | \
             visor REGISTRO_DIR GUIA.mp4 INFORME.html [--guia-manifiesto=RUTA] | \
             previo REGISTRO_DIR. Prueba saiakera help";
        let Some(sub) = pos.first().map(String::as_str) else {
            return Err(usage.into());
        };
        let sub = match sub {
            "import" => "importar",
            "classify" => "clasificar",
            "reject" => "rechazar",
            "viewer" => "visor",
            "previous" => "previo",
            other => other,
        };
        if !matches!(
            sub,
            "importar" | "compare" | "clasificar" | "rechazar" | "visor" | "previo"
        ) {
            return Err(usage.into());
        }
        validate_received_flags(sub, &flags)?;
        match (sub, pos.len()) {
            ("importar", 4) => {
                let guide = received_guide(&pos[1], flags.guide_manifest.as_ref());
                let provenance = received_provenance(&flags);
                let report = received::import_received(
                    Path::new(&pos[2]),
                    Path::new(&pos[3]),
                    &provenance,
                    &guide,
                )?;
                emit(&report)?;
                return Ok(true);
            }
            ("compare", 3) => {
                let guide = received_guide(&pos[1], flags.guide_manifest.as_ref());
                let annotation = match &flags.annotation {
                    Some(ruta) => Some(received::load_annotation(ruta)?),
                    None => None,
                };
                let destino = Path::new(&pos[2]);
                let report = if destino.is_dir() {
                    received::compare_record(destino, &guide, annotation.as_ref())?
                } else {
                    received::compare_clips(&guide, destino, annotation.as_ref())?
                };
                emit(&report)?;
                return Ok(true);
            }
            ("clasificar", 3) => {
                let guide = received_guide(&pos[2], flags.guide_manifest.as_ref());
                let class = flags
                    .class
                    .as_deref()
                    .ok_or("recibida clasificar exige --clase=CLASE")?;
                let kind = received::DeviationKind::parse(class)?;
                let record = Path::new(&pos[1]);
                let report = received::compare_record(record, &guide, None)?;
                let out =
                    received::classify(record, &report, kind, flags.text.as_deref().unwrap_or(""))?;
                emit(&out)?;
                return Ok(true);
            }
            ("rechazar", 3) => {
                let guide = received_guide(&pos[2], flags.guide_manifest.as_ref());
                let reason = flags
                    .reason
                    .as_deref()
                    .unwrap_or("rechazo registrado via CLI recibida");
                let record = Path::new(&pos[1]);
                let report = received::compare_record(record, &guide, None)?;
                let out = received::reject(record, &report, reason)?;
                emit(&out)?;
                return Ok(true);
            }
            ("visor", 4) => {
                let guide = received_guide(&pos[2], flags.guide_manifest.as_ref());
                let record = Path::new(&pos[1]);
                let report = received::compare_record(record, &guide, None)?;
                let previous = received::previous_take(record)?;
                let out = received::write_viewer(
                    Path::new(&pos[3]),
                    &guide.clip,
                    &record.join(received::CLIP_NAME),
                    &report,
                    &previous,
                )?;
                emit(&out)?;
                return Ok(true);
            }
            ("previo", 2) => {
                emit(&received::previous_take(Path::new(&pos[1]))?)?;
                return Ok(true);
            }
            _ => return Err(usage.into()),
        }
    }
    if matches!(command, "montaje" | "assembly") {
        // `modules::montaje`. El informe JSON va a stdout y emitirlo
        // revertir y exportar exigen destino nuevo y ninguna fuente
        let flags = split_assembly(&args[1..])?;
        let pos = &flags.positional;
        let usage = "Uso de montaje: build DECLARACION.json MANIFIESTO.json | \
             sustituir MANIFIESTO.json PLANO FUENTE NUEVO.json \
             [--kind=local|guia|recibida [--identity=ID]] \
             [--normalizar=remuestrear_tasa,escalar_recortar_geometria,ajustar_duracion \
             --declared-by=QUIEN --motivo=TEXTO] | \
             revertir MANIFIESTO.json NUEVO.json | \
             uniones MANIFIESTO.json EXPORTADO.mp4 PLANO | \
             exportar MANIFIESTO.json DESTINO.mp4. Prueba saiakera help";
        let Some(sub) = pos.first().map(String::as_str) else {
            return Err(usage.into());
        };
        let sub = match sub {
            "substitute" => "sustituir",
            "revert" => "revertir",
            "junctions" => "uniones",
            "export" => "exportar",
            other => other,
        };
        if !matches!(
            sub,
            "build" | "sustituir" | "revertir" | "uniones" | "exportar"
        ) {
            return Err(usage.into());
        }
        validate_assembly_flags(sub, &flags)?;
        match (sub, pos.len()) {
            ("build", 3) => {
                let ruta = Path::new(&pos[1]);
                let declaration = read_assembly_declaration(ruta)?;
                let base = ruta
                    .parent()
                    .map_or_else(|| Path::new(".").to_path_buf(), Path::to_path_buf);
                let mut specs = Vec::with_capacity(declaration.segments.len());
                for seg in &declaration.segments {
                    let candidata = assembly_declared_source(&base, seg)?;
                    let medida = modules::assembly::measure_approved_source(&candidata)?;
                    specs.push((seg.shot.clone(), medida));
                }
                let total: u32 = specs
                    .iter()
                    .map(|(_, medida)| medida.measured.frames_counted)
                    .sum();
                let sonido = match &declaration.sound {
                    Some(s) => Some(modules::assembly::sound_ref(
                        &base.join(&s.path),
                        declaration.fps_num,
                        declaration.fps_den,
                        total,
                        &s.marks,
                    )?),
                    None => None,
                };
                let manifiesto = modules::assembly::build_manifest(
                    declaration.id,
                    declaration.fps_num,
                    declaration.fps_den,
                    declaration.width,
                    declaration.height,
                    specs,
                    sonido,
                )?;
                let destino = Path::new(&pos[2]);
                let huella = modules::assembly::write_manifest(&manifiesto, destino)?;
                emit(json!({
                    "operation": "build",
                    "manifest": destino.display().to_string(),
                    "manifest_blake3": huella,
                    "id": manifiesto.id,
                    "revision": manifiesto.revision,
                    "total_frames": manifiesto.total_frames,
                    "segments": manifiesto
                        .segments
                        .iter()
                        .map(|s| json!({
                            "shot": s.shot,
                            "start": s.start,
                            "end": s.end,
                            "frames": s.frames,
                            "identity": s.source.identity,
                            "blake3": s.source.blake3,
                        }))
                        .collect::<Vec<_>>(),
                }))?;
                return Ok(true);
            }
            ("sustituir", 5) => {
                let candidata = assembly_substitute_source(&pos[3], &flags)?;
                let decision = match &flags.normalize {
                    Some(valor) => {
                        let (remuestrear, geometria, duracion) =
                            assembly_normalization_flags(valor)?;
                        Some(modules::assembly::NormalizationDecision {
                            declared_by: flags.declared_by.clone().unwrap_or_default(),
                            reason: flags.reason.clone().unwrap_or_default(),
                            resample_rate: remuestrear,
                            scale_crop_geometry: geometria,
                            adjust_duration: duracion,
                        })
                    }
                    None => None,
                };
                let report = modules::assembly::substitute(
                    Path::new(&pos[1]),
                    &pos[2],
                    &candidata,
                    decision.as_ref(),
                    Path::new(&pos[4]),
                )?;
                emit(&report)?;
                return Ok(true);
            }
            ("revertir", 3) => {
                let report = modules::assembly::revert(Path::new(&pos[1]), Path::new(&pos[2]))?;
                emit(&report)?;
                return Ok(true);
            }
            ("uniones", 4) => {
                let manifiesto = modules::assembly::load_manifest(Path::new(&pos[1]))?;
                let junctions =
                    modules::assembly::review_junctions(Path::new(&pos[2]), &manifiesto, &pos[3])?;
                emit(json!({
                    "operation": "uniones",
                    "schema": modules::assembly::SCHEMA,
                    "shot": pos[3],
                    "exported": Path::new(&pos[2]).display().to_string(),
                    "junctions": junctions,
                }))?;
                return Ok(true);
            }
            ("exportar", 3) => {
                let manifiesto = modules::assembly::load_manifest(Path::new(&pos[1]))?;
                let report = modules::assembly::export_montage(
                    &manifiesto,
                    Path::new(&pos[1]),
                    Path::new(&pos[2]),
                )?;
                emit(&report)?;
                return Ok(true);
            }
            _ => return Err(usage.into()),
        }
    }
    if matches!(command, "entorno" | "environment") {
        // (`mask_duration_mismatch`, `mask_geometry_mismatch`,
        // `mask_misaligned`, `temporal_correspondence_required`,
        // `invalid_correspondence`, `destination_exists`,
        let flags = split_environment(&args[1..])?;
        let pos = &flags.positional;
        let usage = "Uso de entorno: componer DECLARACION.json DESTINO.mp4 \
             [--fps=NUM/DEN] | exportar INFORME.json DESTINO.mp4. \
             Prueba saiakera help";
        let Some(sub) = pos.first().map(String::as_str) else {
            return Err(usage.into());
        };
        let sub = match sub {
            "compose" => "componer",
            "export" => "exportar",
            other => other,
        };
        if !matches!(sub, "componer" | "exportar") {
            return Err(usage.into());
        }
        validate_environment_flags(sub, &flags)?;
        match (sub, pos.len()) {
            ("componer", 3) => {
                let ruta = Path::new(&pos[1]);
                let declaration = read_environment_declaration(ruta)?;
                let base = ruta
                    .parent()
                    .map_or_else(|| Path::new(".").to_path_buf(), Path::to_path_buf);
                let material = environment_material(&base, &declaration.source)?;
                let mascara = base.join(&declaration.mask);
                let fondo = base.join(&declaration.background);
                let necesita_medida = flags.fps.is_none()
                    && declaration.output_fps_num.is_none()
                    && declaration.output_fps_den.is_none();
                let fps_fuente = if necesita_medida {
                    let medida = modules::environment::measure_material(&material)?;
                    (medida.fps_num, medida.fps_den)
                } else {
                    (0, 0)
                };
                let salida = environment_output_fps(&declaration, flags.fps, fps_fuente)?;
                let correspondencia = environment_correspondence(
                    &declaration,
                    salida,
                    &material.path,
                    &mascara,
                    &fondo,
                )?;
                let report = modules::environment::compose(
                    &material,
                    &mascara,
                    &fondo,
                    Path::new(&pos[2]),
                    salida.0,
                    salida.1,
                    correspondencia.as_ref(),
                )?;
                emit(&report)?;
                return Ok(true);
            }
            ("exportar", 3) => {
                let informe = environment_load_report(Path::new(&pos[1]))?;
                let report =
                    modules::environment::export_for_external_use(&informe, Path::new(&pos[2]))?;
                emit(&report)?;
                return Ok(true);
            }
            _ => return Err(usage.into()),
        }
    }
    if matches!(command, "inspect" | "plan" | "check") {
        let (cache_dir, pos) = split_cache(&args[1..])?;
        let b = load_brief(Path::new(pos.first().ok_or("Falta la escena")?))?;
        let cache = cache_dir.map(MeasureCache::open);
        match (command, pos.len()) {
            ("inspect", 1) => {
                let ctx = operation_ctx();
                let result = match &cache {
                    Some(c) => b.evaluate_cached_with_ctx(b.camera_end_cm, c, &ctx)?,
                    None => b.evaluate_with_ctx(b.camera_end_cm, &ctx)?,
                };
                emit(json!({"base_revision":b.revision(),"evaluation":result}))?;
                return Ok(result.passed);
            }
            ("plan", 1) => {
                let plan = b.plan_with_ctx(cache.as_ref(), &operation_ctx())?;
                emit(&plan)?;
                return Ok(plan.status != "unsatisfied");
            }
            ("check", 2) => {
                let p: Patch = read_json(Path::new(&pos[1]))?;
                let result = match b.check_with_ctx(&p, cache.as_ref(), &operation_ctx()) {
                    Ok(Ok(result)) => result,
                    Ok(Err(message)) => return Err(message.into()),
                    Err(op) => return Err(Box::new(op)),
                };
                emit(&result)?;
                return Ok(result.passed);
            }
            _ => {
                return Err("Incorrect command or argument count. Try saiakera help".into());
            }
        }
    }
    if command == "lab" && args.get(1).map(String::as_str) == Some("--compare") {
        let opts = lab::parse_compare(&args[1..])?;
        let report = lab::run_compare(&opts)?;
        emit(&report)?;
        return Ok(true);
    }
    if command == "lab" && args.get(1).map(String::as_str) == Some("--director") {
        let opts = lab::parse_director(&args[1..])?;
        let report = lab::run_director(&opts)?;
        emit(&report)?;
        return Ok(true);
    }
    let b = load_brief(Path::new(args.get(1).ok_or("Falta la escena")?))?;
    match (command, args.len()) {
        ("still", 3 | 4) => {
            let frame = args[2].parse::<u16>()?;
            if frame >= b.frames {
                return Err("Fotograma fuera del plano".into());
            }
            let end = if let Some(path) = args.get(3) {
                let p: Patch = read_json(Path::new(path))?;
                match b.check_with_ctx(&p, None, &operation_ctx()) {
                    Ok(Ok(evaluation)) => evaluation.end_cm,
                    Ok(Err(message)) => return Err(message.into()),
                    Err(op) => return Err(Box::new(op)),
                }
            } else {
                b.camera_end_cm
            };
            io::stdout()
                .lock()
                .write_all(&render::jpeg(&b.view(frame, end))?)?;
        }
        ("rgb", 2 | 3) => {
            let end = if let Some(path) = args.get(2) {
                let p: Patch = read_json(Path::new(path))?;
                let e = match b.check_with_ctx(&p, None, &operation_ctx()) {
                    Ok(Ok(evaluation)) => evaluation,
                    Ok(Err(message)) => return Err(message.into()),
                    Err(op) => return Err(Box::new(op)),
                };
                if !e.passed {
                    return Err("El parche incumple las reglas".into());
                }
                e.end_cm
            } else {
                b.camera_end_cm
            };
            let mut out = io::stdout().lock();
            for f in 0..b.frames {
                out.write_all(&render::rgb(&b.view(f, end)))?;
            }
        }
        ("lab", 3) => lab::write(&b, &args[2])?,
        _ => return Err("Incorrect command or argument count. Try saiakera help".into()),
    }
    Ok(true)
}

fn main() -> std::process::ExitCode {
    match run() {
        Ok(true) => std::process::ExitCode::SUCCESS,
        Ok(false) => std::process::ExitCode::from(2),
        Err(e) => {
            // SAI-064: cinematic core errors render with their
            // stable codes here, the same shape the MCP surface
            // returns for the same failure.
            if let Some(value) = cinematic_error_value(&*e) {
                eprintln!("{value}");
                return std::process::ExitCode::FAILURE;
            }
            // SAI-159: job errors carry the same structured
            // shape ({"error": {"code", "message", "path"}}).
            // SAI-238: exchange refusals keep the same
            // structured shape with their stable codes.
            if let Some(j) = e.downcast_ref::<saiakera::rehearsal_exchange::ExchangeError>() {
                eprintln!("{}", json!(j));
                return std::process::ExitCode::FAILURE;
            }
            if let Some(j) = e.downcast_ref::<saiakera::jobs::JobError>() {
                eprintln!("{}", json!(j));
                return std::process::ExitCode::FAILURE;
            }
            // SAI-229: blueprint refusals carry every bounded
            // diagnostic in the same structured shape.
            if let Some(b) = e.downcast_ref::<saiakera::media_comfy::ComfyBlueprintError>() {
                eprintln!("{}", json!(b));
                return std::process::ExitCode::FAILURE;
            }
            // SAI-190: narration errors carry the same structured shape.
            if let Some(n) = e.downcast_ref::<narration::NarrationError>() {
                eprintln!("{}", json!(n));
                return std::process::ExitCode::FAILURE;
            }
            // SAI-192: finish errors carry the same structured shape.
            if let Some(f) = e.downcast_ref::<saiakera::finish::FinishError>() {
                eprintln!("{}", json!(f));
                return std::process::ExitCode::FAILURE;
            }
            // SAI-189: lesson and encode errors carry the same shape.
            if let Some(l) = e.downcast_ref::<lesson::LessonError>() {
                eprintln!("{}", json!(l));
                return std::process::ExitCode::FAILURE;
            }
            if let Some(enc) = e.downcast_ref::<saiakera::headless_encode::EncodeError>() {
                eprintln!("{}", json!(enc));
                return std::process::ExitCode::FAILURE;
            }
            let value = match e.downcast_ref::<diagnose::DiagnoseError>() {
                Some(d) => json!(d),
                None => match e.downcast_ref::<film::FilmError>() {
                    Some(f) => json!(f),
                    None => match e.downcast_ref::<modules::SceneError>() {
                        Some(m) => json!(m),
                        None => match e.downcast_ref::<guide::GuideError>() {
                            Some(g) => json!(g),
                            None => match e.downcast_ref::<sound::SoundError>() {
                                Some(s) => json!(s),
                                None => match e.downcast_ref::<takes::TakesError>() {
                                    Some(t) => json!(t),
                                    None => match e.downcast_ref::<package::PackageError>() {
                                        Some(p) => json!(p),
                                        None => {
                                            match e.downcast_ref::<modules::blind::BlindError>() {
                                                Some(c) => json!(c),
                                                None => {
                                                    match e.downcast_ref::<scene::glb::GlbError>() {
                                                        Some(g) => {
                                                            json!({"error": {"subject": g.subject, "code": g.code, "message": g.message}})
                                                        }
                                                        None => match e
                                                            .downcast_ref::<style::StyleError>()
                                                        {
                                                            Some(s) => json!(s),
                                                            None => match e
                                                                .downcast_ref::<request::RequestError>()
                                                            {
                                                                Some(p) => json!(p),
                                                                None => match e
                                                                    .downcast_ref::<received::ReceivedError>()
                                                                {
                                                                    Some(r) => json!(r),
                                                                    None => match e
                                                                        .downcast_ref::<budget::BudgetError>()
                                                                    {
                                                                        Some(p) => json!(p),
                                                                        None => match e
                                                                            .downcast_ref::<modules::assembly::AssemblyError>()
                                                                        {
                                                                            Some(m) => json!(m),
                                                                            None => {
                                                                                match e.downcast_ref::<authorization::AuthorizationError>() {
Some(a) => json!({"code": a.code, "message": a.message, "path": a.path}),
None => match e.downcast_ref::<processing::ProcessingError>() {
Some(t) => json!(t),
None => match e.downcast_ref::<modules::environment::EnvironmentError>() {
Some(en) => json!(en),
None => match e.downcast_ref::<InputError>() {
Some(en) => json!(en),
None => match e.downcast_ref::<saiakera::compare::CompareError>() {
Some(c) => json!(c),
None => match e.downcast_ref::<OperationError>() {
Some(op) => json!(op),
None => json!({"error": e.to_string()}),
},
},
},
},
},
}
                                                                            }
                                                                        },
                                                                    },
                                                                },
                                                            },
                                                        },
                                                    }
                                                }
                                            }
                                        }
                                    },
                                },
                            },
                        },
                    },
                },
            };
            eprintln!("{}", value);
            std::process::ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod note_tests {
    use super::*;

    fn example(name: &str) -> String {
        format!("{}/examples/{name}", env!("CARGO_MANIFEST_DIR"))
    }

    fn temp_file(name: &str, content: &str) -> PathBuf {
        let path =
            std::env::temp_dir().join(format!("saiakera-sai020-{name}-{}", std::process::id()));
        fs::write(&path, content).expect("escribir fixture temporal");
        path
    }

    fn note_json(required: u32) -> String {
        serde_json::json!({
            "version": 1,
            "text": "descubre la sonda antes sin tocar A",
            "target_shot": "B",
            "locked_shots": ["A"],
            "intent": "reveal_by_frame",
            "required_reveal_frame": required,
            "clock": "world",
            "candidate_ends_cm": [400, 500, 550, 900],
            "max_attempts": 3
        })
        .to_string()
    }

    #[test]
    fn mover_f72_exige_decision_editorial() {
        let film: film::Film =
            serde_json::from_str(&fs::read_to_string(example("film-repara.json")).unwrap())
                .unwrap();
        let rules = film.rules.clone().expect("reglas declaradas");
        let note = note_json(72);
        let note: DirectorNote = serde_json::from_str(&note).unwrap();
        assert!(editorial_decision(&note, &rules).is_none());
        let note71: DirectorNote = serde_json::from_str(&note_json(71)).unwrap();
        let decision = editorial_decision(&note71, &rules).expect("F71 mueve el instante");
        assert_eq!(decision.held_frame, 72);
        assert_eq!(decision.requested_frame, 71);
    }

    #[test]
    fn nota_sin_mover_f72_pide_decision_editorial_sin_parche() {
        let nota = temp_file("f71", &note_json(71));
        let report = run_note(
            &example("film-repara.json"),
            nota.to_str().unwrap(),
            None,
            None,
        )
        .unwrap();
        assert_eq!(report.outcome, "editorial_decision_required");
        assert!(!report.passed());
        assert!(report.options.is_empty());
        assert!(report.attempts.is_empty());
        assert_eq!(report.editorial_decision.expect("decision").held_frame, 72);
        assert_eq!(report.preserved_shots, ["A", "B"]);
    }

    #[test]
    fn nota_permitida_libre_devuelve_dos_opciones_verificadas() {
        let report = run_note(
            &example("film-repara-libre.json"),
            &example("nota-descubre-b.json"),
            None,
            None,
        )
        .unwrap();
        assert_eq!(report.outcome, "options_ready");
        assert!(report.passed());
        let roles: Vec<(&str, u16)> = report
            .options
            .iter()
            .map(|o| (o.role.as_str(), o.end_cm))
            .collect();
        assert_eq!(
            roles,
            [("minimal_change", 500), ("max_visibility_margin", 900)]
        );
        assert!(report.options.iter().all(|o| o.check.passed));
        assert_eq!(report.consulted_instants, [59, 60, 102]);
        assert_eq!(
            report.base_revision,
            film::load(&example("film-repara-libre.json"))
                .unwrap()
                .revision()
        );
    }

    #[test]
    fn propuesta_repetida_y_presupuesto_agotado_terminan_explicables() {
        let repetidas = run_note(
            &example("film-repara-libre.json"),
            &example("nota-descubre-b.json"),
            Some(std::path::Path::new(&example("respuestas-repetidas.json"))),
            None,
        )
        .unwrap();
        assert_eq!(repetidas.outcome, "repeated_proposal");
        assert_eq!(repetidas.attempts.len(), 2);
        assert!(repetidas.attempts[1].repeated);
        assert!(!repetidas.attempts[1].improved);

        let agotada = run_note(
            &example("film-repara.json"),
            &example("nota-descubre-b.json"),
            Some(std::path::Path::new(&example("respuestas-agotada.json"))),
            Some(2),
        )
        .unwrap();
        assert_eq!(agotada.outcome, "budget_exhausted");
        assert_eq!(agotada.attempts.len(), 2);
        assert!(agotada.options.is_empty());
    }

    #[test]
    fn registered_proposal_verified_in_two_attempts() {
        let report = run_note(
            &example("film-repara-libre.json"),
            &example("nota-descubre-b.json"),
            Some(std::path::Path::new(&example("respuestas-b-libre.json"))),
            None,
        )
        .unwrap();
        assert_eq!(report.outcome, "candidate_verified");
        assert_eq!(report.attempts.len(), 2);
        assert_eq!(report.attempts[1].check_passed, Some(true));
        assert!(report.attempts[1].improved);
    }

    #[test]
    fn unauthorized_end_is_discarded_without_verification() {
        let registradas = temp_file(
            "no-autorizado",
            r#"{"version":1,"proposals":[{"end_cm":123,"rationale":"final inventado"}]}"#,
        );
        let report = run_note(
            &example("film-repara-libre.json"),
            &example("nota-descubre-b.json"),
            Some(registradas.as_path()),
            None,
        )
        .unwrap();
        assert_eq!(report.outcome, "no_eligible_proposal");
        assert_eq!(
            report.attempts[0].discard_code.as_deref(),
            Some("end_not_authorized")
        );
        assert_eq!(report.attempts[0].check_passed, None);
    }
}

#[cfg(test)]
mod sound_wiring_tests {
    use super::split_sound;
    use std::path::PathBuf;

    fn args(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn split_sound_separates_flags_and_positionals() {
        let (sound, marks, pos) = split_sound(
            &args(&["escena.json", "guia.mp4", "--sonido", "--marcas=m.json"]),
            true,
        )
        .unwrap();
        assert!(sound);
        assert_eq!(marks, Some(PathBuf::from("m.json")));
        assert_eq!(pos, args(&["escena.json", "guia.mp4"]));
        let (sound, marks, pos) = split_sound(
            &args(&["--marcas", "m.json", "pelicula.json", "pista.wav"]),
            false,
        )
        .unwrap();
        assert!(!sound);
        assert_eq!(marks, Some(PathBuf::from("m.json")));
        assert_eq!(pos, args(&["pelicula.json", "pista.wav"]));
        let (sound, marks, pos) =
            split_sound(&args(&["escena.json", "guia.mp4", "parche.json"]), true).unwrap();
        assert!(!sound);
        assert_eq!(marks, None);
        assert_eq!(pos, args(&["escena.json", "guia.mp4", "parche.json"]));
        assert!(split_sound(&args(&["--sonido"]), false).is_err());
        assert!(split_sound(&args(&["--sonido", "--sonido"]), true).is_err());
        assert!(split_sound(&args(&["--marcas"]), true).is_err());
        assert!(split_sound(&args(&["--marcas="]), true).is_err());
        assert!(split_sound(&args(&["--otra"]), true).is_err());
    }
}

#[cfg(test)]
mod glb_wiring_tests {
    use super::{glb_pose_json, resolve_glb_clip, run_glb, run_glb_at, split_glb_flags};
    use std::path::PathBuf;

    fn args(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    /// desconocidas.
    #[test]
    fn split_glb_separates_view_and_positionals() {
        let flags = split_glb_flags(&args(&["sujeto.json"])).unwrap();
        assert_eq!(flags.view, super::scene::SubjectView::Detailed);
        assert_eq!(flags.at, None);
        assert_eq!(flags.clip, None);
        assert_eq!(flags.positional, args(&["sujeto.json"]));
        let flags = split_glb_flags(&args(&["sujeto.json", "--vista=simplificada"])).unwrap();
        assert_eq!(flags.view, super::scene::SubjectView::Simplified);
        assert_eq!(flags.positional, args(&["sujeto.json"]));
        let flags = split_glb_flags(&args(&["--vista", "detallada", "sujeto.json"])).unwrap();
        assert_eq!(flags.view, super::scene::SubjectView::Detailed);
        assert!(split_glb_flags(&args(&["--vista="])).is_err());
        assert!(split_glb_flags(&args(&["--vista"])).is_err());
        assert!(split_glb_flags(&args(&["--vista=otra"])).is_err());
        assert!(split_glb_flags(&args(&["--vista=detallada", "--vista=simplificada"])).is_err());
        assert!(split_glb_flags(&args(&["--otra"])).is_err());
    }

    #[test]
    fn split_glb_separates_at_and_clip_and_rejects_defects() {
        let flags = split_glb_flags(&args(&["sujeto.json", "--at=1.5"])).unwrap();
        assert_eq!(flags.at, Some(1.5));
        assert_eq!(flags.clip, None);
        let flags = split_glb_flags(&args(&["--at", "2", "--clip", "0", "sujeto.json"])).unwrap();
        assert_eq!(flags.at, Some(2.0));
        assert_eq!(flags.clip, Some(0));
        assert_eq!(flags.positional, args(&["sujeto.json"]));
        let flags = split_glb_flags(&args(&["sujeto.json", "--at=0", "--clip=3"])).unwrap();
        assert_eq!(flags.clip, Some(3));
        assert!(split_glb_flags(&args(&["sujeto.json", "--vista=detallada", "--at=1"])).is_ok());
        assert!(split_glb_flags(&args(&["--at="])).is_err());
        assert!(split_glb_flags(&args(&["--at"])).is_err());
        assert!(split_glb_flags(&args(&["--at=abc"])).is_err());
        assert!(split_glb_flags(&args(&["--at=-1"])).is_err());
        assert!(split_glb_flags(&args(&["--at", "-1"])).is_err());
        assert!(split_glb_flags(&args(&["--at=inf"])).is_err());
        assert!(split_glb_flags(&args(&["--at=NaN"])).is_err());
        assert!(split_glb_flags(&args(&["--at=1", "--at=2"])).is_err());
        assert!(split_glb_flags(&args(&["--at=1", "--clip="])).is_err());
        assert!(split_glb_flags(&args(&["--at=1", "--clip"])).is_err());
        assert!(split_glb_flags(&args(&["--at=1", "--clip=-1"])).is_err());
        assert!(split_glb_flags(&args(&["--at=1", "--clip=1.5"])).is_err());
        assert!(split_glb_flags(&args(&["--at=1", "--clip=0", "--clip=1"])).is_err());
        assert!(split_glb_flags(&args(&["sujeto.json", "--clip=0"])).is_err());
        assert!(
            split_glb_flags(&args(&["sujeto.json", "--at=1", "--vista=simplificada"])).is_err()
        );
        assert!(
            split_glb_flags(&args(&["sujeto.json", "--vista=simplificada", "--at=1"])).is_err()
        );
        assert_eq!(resolve_glb_clip(0.0, None), None);
        assert_eq!(resolve_glb_clip(1.0, None), Some(0));
        assert_eq!(resolve_glb_clip(0.0, Some(3)), Some(3));
        assert_eq!(resolve_glb_clip(2.0, Some(3)), Some(3));
    }

    fn glb_cart(cabina_alta: f32) -> Vec<u8> {
        super::scene::glb::write_test_glb(
            &[
                ([-2.0, 0.0, -1.0], [2.0, 0.6, 1.0]),
                ([-1.0, 0.6, -0.8], [1.0, cabina_alta, 0.8]),
            ],
            &[[0.0; 3], [0.0; 3]],
            &|_| {},
        )
    }

    const CARRO_JSON: &str = r#"{
      "id": "carro",
      "shape": { "glb": { "path": "carro.glb", "fallback_size": [2.4, 1.4, 1.6] } },
      "position": [-11, 0, 0],
      "anchor": "bottom"
    }"#;

    #[test]
    fn run_glb_resolves_next_to_the_declaration_and_localizes_errors() {
        let dir = std::env::temp_dir().join(format!("saiakera-sai026-glb-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let glb = dir.join("carro.glb");
        let decl = dir.join("sujeto.json");
        std::fs::write(&glb, glb_cart(1.0)).unwrap();
        std::fs::write(&decl, CARRO_JSON).unwrap();

        let detallada = run_glb(&decl, super::scene::SubjectView::Detailed).unwrap();
        assert_eq!(detallada.id, "carro");
        assert_eq!(detallada.primitives.len(), 2);
        let recurso = detallada
            .resource
            .as_ref()
            .expect("vista detallada con recurso");
        assert_eq!(recurso.path, "carro.glb");
        for (got, want) in detallada.world_min.iter().zip([-12.2, 0.0, -0.8]) {
            assert!((got - want).abs() < 1e-4, "world_min {got} lejos de {want}");
        }
        for (got, want) in detallada.world_max.iter().zip([-9.8, 1.4, 0.8]) {
            assert!((got - want).abs() < 1e-4, "world_max {got} lejos de {want}");
        }

        let simple = run_glb(&decl, super::scene::SubjectView::Simplified).unwrap();
        assert_eq!(simple.position, detallada.position);
        assert_eq!(simple.rotation, detallada.rotation);
        assert_eq!(simple.primitives.len(), 1);
        assert!(simple.resource.is_none());

        // Mismo name, bytes nuevos: otra huella.
        std::fs::write(&glb, glb_cart(1.6)).unwrap();
        let variante = run_glb(&decl, super::scene::SubjectView::Detailed).unwrap();
        assert_ne!(variante.fingerprint, detallada.fingerprint);
        assert_ne!(variante.resource.expect("recurso").hash, recurso.hash);

        std::fs::write(&glb, b"basura no glb").unwrap();
        let err = run_glb(&decl, super::scene::SubjectView::Detailed).unwrap_err();
        let text = err.to_string();
        assert!(text.contains("carro"), "{text}");
        assert!(text.contains("glb_corrupt"), "{text}");
        assert!(run_glb(&decl, super::scene::SubjectView::Simplified).is_ok());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn run_glb_box_subject_in_both_views() {
        let dir = std::env::temp_dir().join(format!("saiakera-sai026-box-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let decl: PathBuf = dir.join("caja.json");
        std::fs::write(
            &decl,
            r#"{ "id": "carro", "shape": { "box": { "size": [2.4, 1.4, 1.6] } },
                 "position": [-11, 0, 0], "anchor": "bottom" }"#,
        )
        .unwrap();
        for view in [
            super::scene::SubjectView::Detailed,
            super::scene::SubjectView::Simplified,
        ] {
            let m = run_glb(&decl, view).unwrap();
            assert_eq!(m.primitives.len(), 1);
            assert!(m.resource.is_none());
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    const BRAZO_HOMBRO: [(f32, f32); 3] = [(0.0, 0.0), (1.0, 0.0), (2.0, 90.0)];
    const BRAZO_CODO: [(f32, f32); 3] = [(0.0, 0.0), (1.0, 90.0), (2.0, 90.0)];

    fn glb_arm(interpolation: &str) -> Vec<u8> {
        super::scene::glb::write_test_glb_arm(
            &BRAZO_HOMBRO,
            &BRAZO_CODO,
            interpolation,
            false,
            1.0,
            None,
        )
    }

    /// t=1, y (-1, 1.05, 0) en t=2.
    const BRAZO_JSON: &str = r#"{
      "id": "brazo",
      "shape": { "glb": { "path": "brazo.glb", "fallback_size": [2.0, 0.1, 0.1] } },
      "position": [0, 0, 0],
      "anchor": "bottom"
    }"#;

    fn near(atributo: [f32; 3], esperado: [f32; 3], que: &str) {
        for eje in 0..3 {
            assert!(
                (atributo[eje] - esperado[eje]).abs() < 1e-4,
                "{que}: eje {eje} {} lejos de {}",
                atributo[eje],
                esperado[eje]
            );
        }
    }

    #[test]
    fn run_glb_at_samples_the_arm_and_localizes_errors() {
        let dir = std::env::temp_dir().join(format!("saiakera-sai027-glb-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let glb = dir.join("brazo.glb");
        let decl = dir.join("sujeto.json");
        std::fs::write(&glb, glb_arm("LINEAR")).unwrap();
        std::fs::write(&decl, BRAZO_JSON).unwrap();

        let m0 = run_glb_at(&decl, 0.0, None).unwrap();
        assert_eq!(m0.clip, None);
        assert_eq!(m0.time, 0.0);
        near(
            m0.marker.expect("marcador con piel").to_array(),
            [0.0, 0.05, 0.0],
            "marcador t=0",
        );
        assert_eq!(m0.joint_positions.len(), 2);
        near(
            m0.joint_positions[0].to_array(),
            [-1.0, 0.05, 0.0],
            "hombro mundo t=0",
        );
        let m0_clip = run_glb_at(&decl, 0.0, Some(0)).unwrap();
        assert_eq!(m0_clip.clip, Some(0));
        assert_eq!(m0_clip.marker, m0.marker);
        assert_ne!(m0_clip.measure.fingerprint, m0.measure.fingerprint);

        let m1 = run_glb_at(&decl, 1.0, None).unwrap();
        assert_eq!(m1.clip, Some(0));
        near(
            m1.marker.expect("marcador t=1").to_array(),
            [0.0, 0.05, 0.0],
            "marcador t=1",
        );
        assert!(
            m1.measure.world_max[1] > m0.measure.world_max[1] + 0.5,
            "the envelope did not rise mid-clip"
        );
        let m2 = run_glb_at(&decl, 2.0, None).unwrap();
        near(
            m2.marker.expect("marcador t=2").to_array(),
            [-1.0, 1.05, 0.0],
            "marcador t=2",
        );

        let _ = run_glb_at(&decl, 2.0, None).unwrap();
        let _ = run_glb_at(&decl, 0.0, None).unwrap();
        let otra_vez = run_glb_at(&decl, 1.0, None).unwrap();
        assert_eq!(otra_vez.measure.fingerprint, m1.measure.fingerprint);
        assert_eq!(otra_vez.marker, m1.marker);
        assert_eq!(otra_vez.joint_positions, m1.joint_positions);
        assert_ne!(m0.measure.fingerprint, m1.measure.fingerprint);
        assert_ne!(m1.measure.fingerprint, m2.measure.fingerprint);

        // La forma JSON conserva medida, clip, instante, marcador y
        let valor = glb_pose_json(&m2);
        assert_eq!(valor["clip"], 0);
        assert_eq!(valor["time"], 2.0);
        assert_eq!(valor["measure"]["id"], "brazo");
        assert_eq!(valor["measure"]["fingerprint"], m2.measure.fingerprint);
        let marcador = valor["marker"].as_array().expect("marcador JSON");
        assert_eq!(marcador.len(), 3);

        let err = run_glb_at(&decl, 1.0, Some(9)).unwrap_err();
        let text = err.to_string();
        assert!(text.contains("brazo"), "{text}");
        assert!(text.contains("glb_unsupported"), "{text}");
        assert!(text.contains("clip 9"), "{text}");
        assert!(text.contains("brazo.glb"), "{text}");

        // CUBICSPLINE: carga en reposo, pero muestrear falla nombrando
        // recurso y canal exacto.
        std::fs::write(&glb, glb_arm("CUBICSPLINE")).unwrap();
        let err = run_glb_at(&decl, 1.0, Some(0)).unwrap_err();
        let text = err.to_string();
        assert!(text.contains("brazo"), "{text}");
        assert!(text.contains("CUBICSPLINE"), "{text}");
        assert!(text.contains("animations[0].channels[0]"), "{text}");
        assert!(text.contains("brazo.glb"), "{text}");
        assert!(text.contains("hash"), "{text}");
        assert!(run_glb(&decl, super::scene::SubjectView::Detailed).is_ok());

        std::fs::write(&glb, b"basura no glb").unwrap();
        let err = run_glb_at(&decl, 0.0, None).unwrap_err();
        assert!(err.to_string().contains("glb_corrupt"), "{err}");
        std::fs::remove_file(&glb).unwrap();
        let err = run_glb_at(&decl, 1.0, None).unwrap_err();
        assert!(err.to_string().contains("glb_io"), "{err}");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn run_glb_at_without_clip_only_certifies_t0_and_box_fails() {
        let dir = std::env::temp_dir().join(format!("saiakera-sai027-box-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        std::fs::write(dir.join("carro.glb"), glb_cart(1.0)).unwrap();
        let decl_carro = dir.join("carro.json");
        std::fs::write(&decl_carro, CARRO_JSON).unwrap();
        let m0 = run_glb_at(&decl_carro, 0.0, None).unwrap();
        assert_eq!(m0.clip, None);
        assert!(m0.marker.is_none());
        assert!(m0.joint_positions.is_empty());
        let err = run_glb_at(&decl_carro, 1.0, None).unwrap_err();
        let text = err.to_string();
        assert!(text.contains("declares no clip 0"), "{text}");
        assert!(text.contains("0 clips"), "{text}");

        let decl_caja = dir.join("caja.json");
        std::fs::write(
            &decl_caja,
            r#"{ "id": "caja", "shape": { "box": { "size": [1.0, 1.0, 1.0] } },
                 "position": [0, 0, 0] }"#,
        )
        .unwrap();
        let err = run_glb_at(&decl_caja, 0.0, None).unwrap_err();
        let text = err.to_string();
        assert!(text.contains("caja"), "{text}");
        assert!(text.contains("subject_invalid"), "{text}");

        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod ciego_wiring_tests {
    use super::*;

    fn args(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn utc_instant_format_knows_the_civil_calendar() {
        assert_eq!(format_utc_instant(0), "1970-01-01T00:00:00Z");
        assert_eq!(format_utc_instant(1_704_067_200), "2024-01-01T00:00:00Z");
        assert_eq!(format_utc_instant(1_709_210_096), "2024-02-29T12:34:56Z");
        assert_eq!(format_utc_instant(1_893_456_000), "2030-01-01T00:00:00Z");
        assert!(format_utc_instant(1_704_067_200) <= format_utc_instant(1_704_067_201));
        assert!(now_utc_iso8601().ends_with('Z'));
    }

    #[test]
    fn split_blind_separates_flags_and_defaults() {
        let flags = split_blind(&args(&["build", "ensayo.json", "paquete"])).unwrap();
        assert_eq!(flags.positional, args(&["build", "ensayo.json", "paquete"]));
        assert_eq!(flags.cut, None);
        let provenance = blind_provenance(&flags);
        assert_eq!(provenance.kind, "sintetico");
        assert!(provenance.description.contains("demo"));

        let flags = split_blind(&args(&[
            "respuesta",
            "paquete",
            "texto.txt",
            "--instante=minuto 0:12",
            "--procedencia-kind",
            "humano",
        ]))
        .unwrap();
        assert_eq!(flags.instant.as_deref(), Some("minuto 0:12"));
        let provenance = blind_provenance(&flags);
        assert_eq!(provenance.kind, "humano");

        let flags = split_blind(&args(&["--validate", "paquete"])).unwrap();
        assert_eq!(flags.validate, Some(PathBuf::from("paquete")));
        assert!(flags.positional.is_empty());

        let flags = split_blind(&args(&["build", "e.json", "p", "--corte=4"])).unwrap();
        assert_eq!(flags.cut, Some(4));
        assert!(split_blind(&args(&["--corte="])).is_err());
        assert!(split_blind(&args(&["--corte", "x"])).is_err());
        assert!(split_blind(&args(&["--vista=otra"])).is_err());
        assert!(split_blind(&args(&["--corte=4", "--corte=8"])).is_err());
        assert!(split_blind(&args(&["--otra"])).is_err());
    }
}

#[cfg(test)]
mod estilo_wiring_tests {
    use super::split_style;

    fn args(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn split_style_separates_cut_and_positionals() {
        let (cut, pos) = split_style(&args(&["preview", "e.json", "d.json", "p.html"])).unwrap();
        assert_eq!(cut, None);
        assert_eq!(pos, args(&["preview", "e.json", "d.json", "p.html"]));

        let (cut, pos) =
            split_style(&args(&["preview", "e.json", "--corte=576", "d.json"])).unwrap();
        assert_eq!(cut, Some(576));
        assert_eq!(pos, args(&["preview", "e.json", "d.json"]));

        let (cut, _) = split_style(&args(&["--corte", "8", "compare", "a", "b"])).unwrap();
        assert_eq!(cut, Some(8));
        assert!(split_style(&args(&["--corte="])).is_err());
        assert!(split_style(&args(&["--corte", "x"])).is_err());
        assert!(split_style(&args(&["--corte=4", "--corte=8"])).is_err());
        assert!(split_style(&args(&["--otra"])).is_err());
    }
}

#[cfg(test)]
mod peticion_tests {
    // `tests/peticion_local.rs` incluidos por ruta mientras
    use super::request::{
        self, AspectReference, Control, DeclaredDuration, FractionPolicy, Mode, MotionReference,
        Rate, Request, Resolution, Verdict, prepare, reference_catalog,
    };
    use super::style::Role;
    use std::collections::BTreeSet;
    use std::path::{Path, PathBuf};

    fn args(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    fn rate25() -> Rate {
        Rate {
            numerator: 25,
            denominator: 1,
        }
    }

    fn duration(frames: u64, rate: Rate) -> DeclaredDuration {
        DeclaredDuration { frames, rate }
    }

    fn ref_mov(id: &str, frames: u64) -> MotionReference {
        MotionReference {
            id: id.to_string(),
            duration: duration(frames, rate25()),
        }
    }

    fn base(mode: Mode, frames: u64) -> Request {
        Request {
            mode,
            source: duration(frames, rate25()),
            target_resolution: Resolution {
                width: 1280,
                height: 720,
            },
            motion_references: Vec::new(),
            aspect_references: Vec::new(),
            initial_frame: None,
            final_frame: None,
            required_controls: Vec::new(),
            fraction_policy: FractionPolicy::Keep,
        }
    }

    fn loss_names(plan: &request::RequestPlan) -> Vec<&str> {
        plan.control_losses
            .iter()
            .map(|p| p.name.as_str())
            .collect()
    }

    #[test]
    fn split_request_separates_date_and_positionals() {
        let (date, pos) = super::split_request(&args(&["c.json", "s.json"])).unwrap();
        assert_eq!(date, None);
        assert_eq!(pos, args(&["c.json", "s.json"]));

        let (date, pos) =
            super::split_request(&args(&["c.json", "--fecha=2026-12-18", "s.json"])).unwrap();
        assert_eq!(date.as_deref(), Some("2026-12-18"));
        assert_eq!(pos, args(&["c.json", "s.json"]));

        let (date, _) =
            super::split_request(&args(&["--fecha", "2026-12-18", "c.json", "s.json"])).unwrap();
        assert_eq!(date.as_deref(), Some("2026-12-18"));
        assert!(super::split_request(&args(&["--fecha="])).is_err());
        assert!(
            super::split_request(&args(&["--fecha=2026-01-01", "--fecha=2026-01-02"])).is_err()
        );
        assert!(super::split_request(&args(&["--otra"])).is_err());
    }

    #[test]
    fn happy_plan_separated_roles_and_declared_losses() {
        let catalog = reference_catalog().expect("valid reference catalogue");
        let mut request = base(Mode::Reference, 200);
        request.motion_references = vec![ref_mov("guia-plano-1", 200)];
        request.aspect_references = vec![
            AspectReference {
                id: "atmosphere".to_string(),
                role: Role::Style,
            },
            AspectReference {
                id: "sujeto-1".to_string(),
                role: Role::Subject,
            },
        ];
        request.initial_frame = Some("F0000".to_string());
        request.required_controls = vec![Control::Camera];

        let plan = prepare(&catalog, &request, "2026-12-18").expect("local preparation");
        assert_eq!(plan.verdict, Verdict::Compatible);
        assert_eq!(plan.verdict.name(), "compatible");
        assert_eq!(plan.schema, request::SCHEMA);
        assert_eq!(plan.catalog_id, "happywan-ref-2026-12");
        assert_eq!(plan.catalog_date, "2026-12-18");
        assert_eq!(plan.mode, Mode::Reference);
        assert_eq!(plan.resulting_frames, 200);
        assert_eq!(plan.resulting_seconds.numerator, 8);
        assert_eq!(plan.resulting_seconds.denominator, 1);
        assert_eq!(plan.target_resolution.width, 1280);

        // Roles en campos separados: movimiento ≠ aspecto ≠ fotogramas.
        assert_eq!(plan.motion_references.len(), 1);
        assert_eq!(plan.motion_references[0].id, "guia-plano-1");
        assert_eq!(plan.aspect_references.len(), 2);
        assert_eq!(plan.aspect_references[0].role, Role::Style);
        assert_eq!(plan.aspect_references[1].role, Role::Subject);
        assert_eq!(plan.initial_frame.as_deref(), Some("F0000"));
        assert_eq!(plan.final_frame, None);

        let perdidas = loss_names(&plan);
        assert!(perdidas.contains(&"aspecto"), "{perdidas:?}");
        assert!(perdidas.contains(&"duracion_fuente"), "{perdidas:?}");
        assert!(!perdidas.contains(&"camara"), "{perdidas:?}");

        assert_eq!(plan.budget.motion_references, 1);
        assert_eq!(plan.budget.aspect_references, 2);
        assert_eq!(plan.budget.requests_in_division, 1);
        assert_eq!(plan.effects.uploads, 0);
        assert_eq!(plan.effects.generations, 0);

        let json = serde_json::to_string(&plan).expect("serializar el plan");
        assert!(json.contains("\"compatible\""), "{json}");
        assert!(json.contains("\"estilo\""), "{json}");
        let relectura: request::RequestPlan = serde_json::from_str(&json).expect("releer el plan");
        assert_eq!(relectura.verdict, Verdict::Compatible);
    }

    #[test]
    fn thirteen_references_are_rejected_and_a_split_is_offered() {
        let catalog = reference_catalog().expect("valid reference catalogue");
        let mut request = base(Mode::Reference, 100);
        request.motion_references = (1..=13)
            .map(|i| ref_mov(&format!("guia-{i:02}"), 100))
            .collect();

        let plan = prepare(&catalog, &request, "2026-12-18").expect("local preparation");
        assert_eq!(plan.verdict, Verdict::Incompatible);
        assert!(
            plan.reasons
                .iter()
                .any(|m| m.contains("13 independent motion references")
                    && m.contains("maximum of mode referencia is 3")),
            "{:?}",
            plan.reasons
        );
        let division = plan.division.as_ref().expect("offered division");
        let tamanos: Vec<usize> = division
            .requests
            .iter()
            .map(|g| g.motion_references.len())
            .collect();
        assert_eq!(tamanos, vec![3, 3, 3, 3, 1]);
        assert_eq!(plan.budget.requests_in_division, 5);
        let todas: Vec<&str> = division
            .requests
            .iter()
            .flat_map(|g| g.motion_references.iter().map(String::as_str))
            .collect();
        assert_eq!(todas.len(), 13);
        assert_eq!(todas[0], "guia-01");
        assert_eq!(todas[12], "guia-13");
    }

    #[test]
    fn single_40s_guide_fits_and_the_61s_one_does_not() {
        let catalog = reference_catalog().expect("valid reference catalogue");
        let mut request = base(Mode::Reference, 1000);
        request.motion_references = vec![ref_mov("guia-40s", 1000)];
        request.required_controls = vec![Control::Camera, Control::Motion];

        let plan = prepare(&catalog, &request, "2026-12-18").expect("local preparation");
        assert_eq!(plan.verdict, Verdict::Compatible, "{:?}", plan.reasons);
        assert_eq!(plan.resulting_seconds.numerator, 40);
        assert_eq!(plan.motion_references.len(), 1);

        let mut larga = request.clone();
        larga.motion_references = vec![ref_mov("guia-61s", 1525)];
        let plan_larga = prepare(&catalog, &larga, "2026-12-18").expect("local preparation");
        assert_eq!(plan_larga.verdict, Verdict::Incompatible);
        assert!(
            plan_larga
                .reasons
                .iter()
                .any(|m| m.contains("guia-61s") && m.contains("exceeds the per-reference maximum")),
            "{:?}",
            plan_larga.reasons
        );
    }

    #[test]
    fn fractional_declares_trim_extension_and_rejection() {
        let catalog = reference_catalog().expect("valid reference catalogue");
        let rate = Rate {
            numerator: 24000,
            denominator: 1001,
        };
        // 240 fotogramas a 24000/1001 fps = 1001/100 s = 10,01 s.
        let mut request = base(Mode::Reference, 240);
        request.source = duration(240, rate);
        request.motion_references = vec![MotionReference {
            id: "guia-fraccionaria".to_string(),
            duration: duration(240, rate),
        }];

        request.fraction_policy = FractionPolicy::TrimToInteger;
        let recorte = prepare(&catalog, &request, "2026-12-18").expect("local preparation");
        assert_eq!(
            recorte.verdict,
            Verdict::Compatible,
            "{:?}",
            recorte.reasons
        );
        let ajuste = &recorte.fraction_adjustment;
        assert!(!ajuste.was_already_integer);
        assert_eq!(ajuste.frames_before, 240);
        assert_eq!(ajuste.frames_after, 239);
        assert_eq!(ajuste.frame_difference, -1);
        assert_eq!(ajuste.seconds_before.numerator, 1001);
        assert_eq!(ajuste.seconds_before.denominator, 100);
        assert_eq!(ajuste.seconds_after.numerator, 239239);
        assert_eq!(ajuste.seconds_after.denominator, 24000);
        assert!(ajuste.description.contains("239"), "{}", ajuste.description);

        request.fraction_policy = FractionPolicy::ExtendWithMargin { margin_frames: 5 };
        let ampliado = prepare(&catalog, &request, "2026-12-18").expect("local preparation");
        assert_eq!(
            ampliado.verdict,
            Verdict::Compatible,
            "{:?}",
            ampliado.reasons
        );
        assert_eq!(ampliado.fraction_adjustment.frames_after, 269);
        assert_eq!(ampliado.fraction_adjustment.frame_difference, 29);

        request.fraction_policy = FractionPolicy::RejectIfFractional;
        let rechazado = prepare(&catalog, &request, "2026-12-18").expect("local preparation");
        assert_eq!(rechazado.verdict, Verdict::Incompatible);
        assert!(
            rechazado
                .reasons
                .iter()
                .any(|m| m.contains("reject_if_fractional")),
            "{:?}",
            rechazado.reasons
        );

        request.fraction_policy = FractionPolicy::Keep;
        let conservado = prepare(&catalog, &request, "2026-12-18").expect("local preparation");
        assert_eq!(conservado.verdict, Verdict::Incompatible);
        assert!(
            conservado
                .reasons
                .iter()
                .any(|m| m.contains("no silent adjustment")),
            "{:?}",
            conservado.reasons
        );
    }

    #[test]
    fn edition_keeps_the_exact_duration() {
        let catalog = reference_catalog().expect("valid reference catalogue");
        let rate = Rate {
            numerator: 24000,
            denominator: 1001,
        };
        let mut request = base(Mode::Editing, 240);
        request.source = duration(240, rate);
        request.fraction_policy = FractionPolicy::TrimToInteger;
        request.required_controls = vec![Control::SourceDuration];

        let plan = prepare(&catalog, &request, "2026-12-18").expect("local preparation");
        assert_eq!(plan.verdict, Verdict::Compatible, "{:?}", plan.reasons);
        assert_eq!(plan.fraction_adjustment.frames_before, 240);
        assert_eq!(plan.fraction_adjustment.frames_after, 240);
        assert_eq!(plan.fraction_adjustment.frame_difference, 0);
        assert_eq!(plan.resulting_seconds, plan.source_seconds);
        assert_eq!(plan.resulting_seconds.numerator, 1001);
        assert_eq!(plan.resulting_seconds.denominator, 100);
        assert_eq!(plan.fraction_adjustment.policy, FractionPolicy::Keep);
        assert!(
            loss_names(&plan).contains(&"politica_fraccionario"),
            "{:?}",
            loss_names(&plan)
        );
    }

    #[test]
    fn unknown_catalog_and_unsupported_control_never_announce_compatibility() {
        let catalog = reference_catalog().expect("valid reference catalogue");
        let mut request = base(Mode::Reference, 200);
        request.motion_references = vec![ref_mov("guia-1", 200)];

        let mut desconocido = catalog.clone();
        desconocido.id = "catalogo-inventado-2099".to_string();
        let plan = prepare(&desconocido, &request, "2026-12-18").expect("local preparation");
        assert_eq!(plan.verdict, Verdict::Unverified);
        assert_eq!(plan.catalog_state, request::CatalogState::Unknown);
        assert!(
            plan.reasons.iter().any(|m| m.contains("Unknown catalog")),
            "{:?}",
            plan.reasons
        );

        let plan_fuera = prepare(&catalog, &request, "2027-01-15").expect("local preparation");
        assert_eq!(plan_fuera.verdict, Verdict::Unverified);
        assert_eq!(
            plan_fuera.catalog_state,
            request::CatalogState::OutsideValidity
        );
        assert!(
            plan_fuera
                .reasons
                .iter()
                .any(|m| m.contains("outside validity")),
            "{:?}",
            plan_fuera.reasons
        );

        let mut text = base(Mode::TextToVideo, 125);
        text.required_controls = vec![Control::Camera];
        let plan_texto = prepare(&catalog, &text, "2026-12-18").expect("local preparation");
        assert_eq!(plan_texto.verdict, Verdict::Incompatible);
        assert!(
            plan_texto
                .reasons
                .iter()
                .any(|m| m.contains("\"camara\"") && m.contains("has no support")),
            "{:?}",
            plan_texto.reasons
        );
        assert!(loss_names(&plan_texto).contains(&"camara"));

        let mut imagen = base(Mode::ImageToVideo, 125);
        imagen.initial_frame = Some("F0000".to_string());
        imagen.final_frame = Some("F0124".to_string());
        let plan_imagen = prepare(&catalog, &imagen, "2026-12-18").expect("local preparation");
        assert_eq!(plan_imagen.verdict, Verdict::Incompatible);
        assert!(
            plan_imagen
                .reasons
                .iter()
                .any(|m| m.contains("final frame")),
            "{:?}",
            plan_imagen.reasons
        );
        assert!(loss_names(&plan_imagen).contains(&"fotograma_final"));
    }

    #[test]
    fn the_catalog_is_replaceable_data_without_touching_code() {
        let mut catalog = reference_catalog().expect("valid reference catalogue");
        for limite in catalog.modes.iter_mut() {
            if limite.mode == Mode::Reference {
                limite.max_motion_references = 13;
            }
        }
        let mut request = base(Mode::Reference, 100);
        request.motion_references = (1..=13)
            .map(|i| ref_mov(&format!("guia-{i:02}"), 100))
            .collect();
        let plan = prepare(&catalog, &request, "2026-12-18").expect("local preparation");
        assert_eq!(plan.verdict, Verdict::Compatible, "{:?}", plan.reasons);
        assert!(plan.division.is_none());
    }

    fn tree(base_dir: &Path, actual: &Path, salida: &mut BTreeSet<PathBuf>) {
        if let Ok(entradas) = std::fs::read_dir(actual) {
            for entrada in entradas.flatten() {
                let ruta = entrada.path();
                salida.insert(ruta.strip_prefix(base_dir).unwrap_or(&ruta).to_path_buf());
                if ruta.is_dir() {
                    tree(base_dir, &ruta, salida);
                }
            }
        }
    }

    #[test]
    fn zero_loads_zero_generations_by_construction() {
        let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let fuente = std::fs::read_to_string(manifest_dir.join("src/request.rs"))
            .expect("read the module under test");
        for forbidden in [
            "std::net",
            "TcpStream",
            "UdpSocket",
            "reqwest",
            "ureq",
            "std::process",
            "process::Command",
            "fs::write",
            "File::create",
            "OpenOptions",
        ] {
            assert!(
                !fuente.contains(forbidden),
                "the module must not reference {forbidden}"
            );
        }
        let manifiesto = std::fs::read_to_string(manifest_dir.join("Cargo.toml"))
            .expect("leer el manifiesto del paquete");
        for forbidden in ["reqwest", "ureq", "hyper", "tokio"] {
            assert!(
                !manifiesto.contains(forbidden),
                "sin dependencia de red: {forbidden}"
            );
        }

        let intercambio =
            std::env::temp_dir().join(format!("sai031-sin-efectos-{}", std::process::id()));
        std::fs::create_dir_all(&intercambio).expect("create the observation directory");
        let antes: BTreeSet<PathBuf> = {
            let mut conjunto = BTreeSet::new();
            tree(&intercambio, &intercambio, &mut conjunto);
            conjunto
        };

        let catalog = reference_catalog().expect("valid reference catalogue");
        let mut request = base(Mode::Reference, 200);
        request.motion_references = vec![ref_mov("guia-1", 200)];
        let plan = prepare(&catalog, &request, "2026-12-18").expect("local preparation");
        let _json = serde_json::to_string(&plan).expect("serializar sin escribir");
        assert_eq!(plan.effects.uploads, 0);
        assert_eq!(plan.effects.generations, 0);

        let despues: BTreeSet<PathBuf> = {
            let mut conjunto = BTreeSet::new();
            tree(&intercambio, &intercambio, &mut conjunto);
            conjunto
        };
        assert_eq!(antes, despues, "prepare must not create any file");
        let _ = std::fs::remove_dir(&intercambio);
    }

    #[test]
    fn structural_errors_distinct_from_incompatibilities() {
        let catalog = reference_catalog().expect("valid reference catalogue");
        let mut request = base(Mode::Reference, 200);
        request.motion_references = vec![ref_mov("repetida", 100), ref_mov("repetida", 100)];
        let error = prepare(&catalog, &request, "2026-12-18").expect_err("duplicada");
        assert_eq!(error.code, request::DUPLICATE_ID);

        let error_fecha = prepare(&catalog, &base(Mode::Reference, 200), "18/12/2026")
            .expect_err("fecha mal formada");
        assert_eq!(error_fecha.code, request::INVALID_ARGUMENT);

        assert_eq!(Role::Style.name(), "estilo");
        assert_eq!(Role::Scene.name(), "escena");
        assert_eq!(Role::Subject.name(), "sujeto");
        assert_eq!(
            serde_json::from_str::<Role>("\"estilo\"").unwrap(),
            Role::Style
        );
        assert_eq!(
            serde_json::from_str::<Role>("\"sujeto\"").unwrap(),
            Role::Subject
        );
        assert!(serde_json::from_str::<Role>("\"movimiento\"").is_err());
    }
}

#[cfg(test)]
mod recibida_wiring_tests {
    use super::{received_guide, received_provenance, split_received, validate_received_flags};
    use std::path::PathBuf;

    fn args(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn split_received_separates_flags_and_positionals() {
        let flags = split_received(&args(&["compare", "g.mp4", "reg"])).unwrap();
        assert_eq!(flags.positional, args(&["compare", "g.mp4", "reg"]));
        assert!(flags.annotation.is_none());
        assert!(flags.guide_manifest.is_none());

        let flags = split_received(&args(&[
            "compare",
            "g.mp4",
            "--anotacion=a.json",
            "reg",
            "--guia-manifiesto",
            "g.manifest.json",
        ]))
        .unwrap();
        assert_eq!(flags.annotation, Some(PathBuf::from("a.json")));
        assert_eq!(flags.guide_manifest, Some(PathBuf::from("g.manifest.json")));
        assert_eq!(flags.positional, args(&["compare", "g.mp4", "reg"]));

        let flags = split_received(&args(&[
            "importar",
            "g.mp4",
            "r.mp4",
            "reg",
            "--procedencia-origen=generador-x",
            "--procedencia-declara",
            "operadora",
        ]))
        .unwrap();
        assert_eq!(flags.provenance_origin.as_deref(), Some("generador-x"));
        assert_eq!(flags.provenance_by.as_deref(), Some("operadora"));

        assert!(split_received(&args(&["--clase="])).is_err());
        assert!(split_received(&args(&["--motivo"])).is_err());
        assert!(split_received(&args(&["--texto=a", "--texto=b"])).is_err());
        assert!(split_received(&args(&["--otra"])).is_err());
    }

    #[test]
    fn validate_flags_rejects_foreign_ones_per_suboperation() {
        let flags = split_received(&args(&["importar", "g", "r", "reg"])).unwrap();
        assert!(validate_received_flags("importar", &flags).is_ok());
        let flags = split_received(&args(&["importar", "g", "r", "reg", "--clase=other"])).unwrap();
        assert!(validate_received_flags("importar", &flags).is_err());

        let flags = split_received(&args(&["clasificar", "reg", "g.mp4"])).unwrap();
        assert!(validate_received_flags("clasificar", &flags).is_err());
        let flags = split_received(&args(&[
            "clasificar",
            "reg",
            "g.mp4",
            "--clase=other",
            "--texto=t",
        ]))
        .unwrap();
        assert!(validate_received_flags("clasificar", &flags).is_ok());

        let flags = split_received(&args(&["previo", "reg", "--motivo=m"])).unwrap();
        assert!(validate_received_flags("previo", &flags).is_err());
        let flags = split_received(&args(&["previo", "reg"])).unwrap();
        assert!(validate_received_flags("previo", &flags).is_ok());
        assert!(validate_received_flags("inventada", &flags).is_err());
    }

    #[test]
    fn default_provenance_stays_declared() {
        let flags = split_received(&args(&[])).unwrap();
        let provenance = received_provenance(&flags);
        assert_eq!(
            provenance.origin,
            "sin-origen-declarado (defecto de la CLI recibida)"
        );
        assert_eq!(provenance.declared_by, "operador via CLI recibida");

        let flags = split_received(&args(&[
            "--procedencia-origen=externo",
            "--procedencia-declara=yo",
        ]))
        .unwrap();
        let provenance = received_provenance(&flags);
        assert_eq!(provenance.origin, "externo");
        assert_eq!(provenance.declared_by, "yo");
    }

    /// hermano `<guia>.manifest.json` si existe; si no, ninguno.
    #[test]
    fn guide_resolves_the_sibling_manifest_if_it_exists() {
        let dir = std::env::temp_dir().join(format!("saiakera-sai034-guia-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let clip = dir.join("guia.mp4");
        std::fs::write(&clip, b"").unwrap();

        let guide = received_guide(clip.to_str().unwrap(), None);
        assert_eq!(guide.manifest, None);

        let sibling = dir.join("guia.manifest.json");
        std::fs::write(&sibling, b"{}").unwrap();
        let guide = received_guide(clip.to_str().unwrap(), None);
        assert_eq!(guide.manifest, Some(sibling.clone()));

        let explicito = dir.join("other.json");
        let guide = received_guide(clip.to_str().unwrap(), Some(&explicito));
        assert_eq!(guide.manifest, Some(explicito));

        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod presupuesto_tests {
    // mismas aserciones. Fixture simulada: 40 (borrador) + 12
    use super::budget::{
        AlternativeKind, Amount, BudgetOffer, ComparisonReport, ComparisonRequest, Concept,
        OfferLine, QuotedIdentity, QuotedResolution, SIMULATED_OFFER_JSON, Scenario, compare,
        load_offer, offer_from_str, simulated_offer,
    };
    use std::path::PathBuf;

    const FECHA: &str = "2026-12-18";

    fn amount(cantidad: u64) -> Amount {
        Amount {
            amount_value: cantidad,
            unit: "creditos".to_string(),
        }
    }

    fn current_identity() -> QuotedIdentity {
        QuotedIdentity {
            resolution: QuotedResolution {
                width: 1920,
                height: 1080,
            },
            prompt_id: "prompt-paso-v1".to_string(),
            references: vec![
                "guia-movimiento-paso".to_string(),
                "aspecto-puerto-escena".to_string(),
            ],
            final_quality: "1080p".to_string(),
        }
    }

    fn base_request() -> ComparisonRequest {
        ComparisonRequest {
            job_id: "paso-sustituir-plano".to_string(),
            sequence_id: "paso".to_string(),
            shot_id: "S08".to_string(),
            substitution_seconds: 3,
            current_identity: current_identity(),
            prior_spend: amount(40),
            reserved: amount(0),
            total_limit: None,
            chosen_scenario: Scenario::FullPass,
        }
    }

    fn base_report() -> ComparisonReport {
        compare(&simulated_offer().unwrap(), &base_request(), FECHA).unwrap()
    }

    fn mut_line(offer: &mut BudgetOffer, concepto: Concept) -> &mut OfferLine {
        offer
            .lines
            .iter_mut()
            .find(|l| l.concept == concepto)
            .unwrap()
    }

    fn codes(informe: &ComparisonReport) -> Vec<String> {
        informe
            .invalidation_reasons
            .iter()
            .map(|m| m.code.clone())
            .collect()
    }

    #[test]
    fn simulated_52_versus_200_with_breakdown() {
        let informe = base_report();
        assert!(informe.offer_valid);
        assert!(informe.invalidation_reasons.is_empty());
        assert!(!informe.requires_new_offer);
        assert!(informe.is_simulated);
        assert_eq!(informe.offer_id, "oferta-simulada-paso-2026-12");

        let parcial = &informe.partial_draft_scenario;
        assert!(parcial.comparable);
        assert_eq!(parcial.prior_spend, amount(40));
        assert_eq!(parcial.reserved, amount(0));
        assert_eq!(parcial.additional_maximum, Some(amount(12)));
        assert_eq!(parcial.total, Some(amount(52)));
        assert!(parcial.known_minimum_total.is_none());
        assert_eq!(parcial.final_quality.as_deref(), Some("480p"));
        assert_eq!(
            parcial.description,
            "40 creditos (prior spend) + 0 creditos (reserved) + 12 creditos (partial substitution of 3 s; quotation) = 52 creditos"
        );

        let completa = &informe.full_pass_scenario;
        assert!(completa.comparable);
        assert_eq!(completa.prior_spend, amount(40));
        assert_eq!(completa.reserved, amount(0));
        assert_eq!(completa.additional_maximum, Some(amount(160)));
        assert_eq!(completa.total, Some(amount(200)));
        assert_eq!(completa.final_quality.as_deref(), Some("1080p"));

        let diferencia = informe.additional_maxima_difference.as_ref().unwrap();
        assert_eq!(diferencia.partial_draft, amount(12));
        assert_eq!(diferencia.full_pass, amount(160));
        assert_eq!(diferencia.full_minus_partial_difference, 148);
        assert_eq!(diferencia.unit, "creditos");
    }

    /// informe lo advierte nombrando ambas; si coinciden, no hay aviso.
    #[test]
    fn quality_notice_only_when_they_differ() {
        let informe = base_report();
        let aviso = informe.quality_warning.as_ref().unwrap();
        assert_eq!(aviso.partial_draft_final_quality.as_deref(), Some("480p"));
        assert_eq!(aviso.full_pass_final_quality.as_deref(), Some("1080p"));
        assert!(aviso.message.contains("480p") && aviso.message.contains("1080p"));

        let mut offer = simulated_offer().unwrap();
        mut_line(&mut offer, Concept::PartialSubstitution).final_quality =
            Some("1080p".to_string());
        let informe = compare(&offer, &base_request(), FECHA).unwrap();
        assert!(informe.quality_warning.is_none());
        let json = serde_json::to_string(&informe).unwrap();
        assert!(!json.contains("aviso_calidades"), "{json}");
    }

    #[test]
    fn reserved_breaks_down_in_both_scenarios() {
        let mut request = base_request();
        request.reserved = amount(5);
        let informe = compare(&simulated_offer().unwrap(), &request, FECHA).unwrap();
        assert_eq!(informe.partial_draft_scenario.reserved, amount(5));
        assert_eq!(informe.partial_draft_scenario.total, Some(amount(57)));
        assert_eq!(informe.full_pass_scenario.total, Some(amount(205)));
        assert_eq!(
            informe.full_pass_scenario.additional_maximum,
            Some(amount(160))
        );
    }

    /// nombrada.
    #[test]
    fn unquoted_is_never_zero() {
        let mut offer = simulated_offer().unwrap();
        mut_line(&mut offer, Concept::PartialSubstitution).amount = None;
        let informe = compare(&offer, &base_request(), FECHA).unwrap();
        let parcial = &informe.partial_draft_scenario;
        assert!(!parcial.comparable);
        assert!(parcial.additional_maximum.is_none());
        assert!(parcial.total.is_none());
        assert_eq!(parcial.known_minimum_total, Some(amount(40)));
        assert_eq!(parcial.unquoted_lines.len(), 1);
        assert_eq!(parcial.unquoted_lines[0].concept, "sustitucion_parcial");
        assert!(parcial.description.contains("at least 40 creditos"));
        assert_eq!(informe.full_pass_scenario.total, Some(amount(200)));
        assert!(informe.additional_maxima_difference.is_none());

        let mut offer = simulated_offer().unwrap();
        offer.lines.retain(|l| l.concept != Concept::FullPass);
        let informe = compare(&offer, &base_request(), FECHA).unwrap();
        let completa = &informe.full_pass_scenario;
        assert!(!completa.comparable);
        assert_eq!(completa.unquoted_lines[0].concept, "pasada_completa");
        assert_eq!(informe.partial_draft_scenario.total, Some(amount(52)));
    }

    /// reutilizar importes.
    #[test]
    fn invalidation_for_each_cause_with_exact_reason() {
        type Caso = (&'static str, Box<dyn Fn(&mut ComparisonRequest) -> String>);
        let casos: Vec<Caso> = vec![
            (
                "resolucion_distinta",
                Box::new(|s| {
                    s.current_identity.resolution = QuotedResolution {
                        width: 1280,
                        height: 720,
                    };
                    FECHA.to_string()
                }),
            ),
            (
                "prompt_distinto",
                Box::new(|s| {
                    s.current_identity.prompt_id = "prompt-paso-v2".to_string();
                    FECHA.to_string()
                }),
            ),
            (
                "referencias_distintas",
                Box::new(|s| {
                    s.current_identity.references = vec!["guia-movimiento-paso".to_string()];
                    FECHA.to_string()
                }),
            ),
            (
                "calidad_distinta",
                Box::new(|s| {
                    s.current_identity.final_quality = "720p".to_string();
                    FECHA.to_string()
                }),
            ),
            (
                "trabajo_distinto",
                Box::new(|s| {
                    s.job_id = "other-trabajo".to_string();
                    FECHA.to_string()
                }),
            ),
            ("oferta_caducada", Box::new(|_s| "2027-01-15".to_string())),
            (
                "oferta_aun_no_vigente",
                Box::new(|_s| "2026-11-01".to_string()),
            ),
        ];
        for (codigo, aplicar) in casos {
            let mut request = base_request();
            let offer = simulated_offer().unwrap();
            let date = aplicar(&mut request);
            let informe = compare(&offer, &request, &date).unwrap();
            assert!(!informe.offer_valid, "{codigo}");
            assert!(informe.requires_new_offer, "{codigo}");
            assert!(
                codes(&informe).contains(&codigo.to_string()),
                "{codigo}: {:?}",
                codes(&informe)
            );
            assert!(informe.partial_draft_scenario.total.is_none(), "{codigo}");
            assert!(informe.full_pass_scenario.total.is_none(), "{codigo}");
            assert!(!informe.partial_draft_scenario.comparable, "{codigo}");
            assert!(informe.limit_warning.is_none(), "{codigo}");
            assert!(informe.local_alternative.is_none(), "{codigo}");
        }
        let mut request = base_request();
        request.current_identity.resolution = QuotedResolution {
            width: 1280,
            height: 720,
        };
        let informe = compare(&simulated_offer().unwrap(), &request, FECHA).unwrap();
        let mensaje = &informe.invalidation_reasons[0].message;
        assert!(
            mensaje.contains("1920x1080") && mensaje.contains("1280x720"),
            "{mensaje}"
        );
    }

    /// alternativa.
    #[test]
    fn exact_limit_generates_no_excess() {
        let mut request = base_request();
        request.total_limit = Some(amount(200));
        let informe = compare(&simulated_offer().unwrap(), &request, FECHA).unwrap();
        assert!(informe.limit_warning.is_none());
        assert!(informe.local_alternative.is_none());
    }

    /// alternativa local ya cotizada (parcial, total 52 desglosado).
    #[test]
    fn insufficient_limit_excess_and_partial_alternative() {
        let mut request = base_request();
        request.total_limit = Some(amount(150));
        let informe = compare(&simulated_offer().unwrap(), &request, FECHA).unwrap();
        let aviso = informe.limit_warning.as_ref().unwrap();
        assert_eq!(aviso.chosen_scenario, Scenario::FullPass);
        assert_eq!(aviso.chosen_scenario_total, amount(200));
        assert_eq!(aviso.limit, amount(150));
        assert_eq!(aviso.excess, amount(50));
        assert!(aviso.message.contains("50 creditos"));

        let alternativa = informe.local_alternative.as_ref().unwrap();
        assert_eq!(alternativa.kind, AlternativeKind::PartialSubstitution);
        assert_eq!(alternativa.kind.name(), "sustitucion_parcial");
        assert_eq!(alternativa.prior_spend, amount(40));
        assert_eq!(alternativa.reserved, amount(0));
        assert_eq!(alternativa.additional_maximum, amount(12));
        assert_eq!(alternativa.total, amount(52));
        assert!(alternativa.within_limit);
        assert_eq!(alternativa.final_quality.as_deref(), Some("480p"));
    }

    #[test]
    fn low_limit_alternative_staying_in_draft() {
        let mut request = base_request();
        request.total_limit = Some(amount(40));
        let informe = compare(&simulated_offer().unwrap(), &request, FECHA).unwrap();
        assert_eq!(informe.limit_warning.as_ref().unwrap().excess, amount(160));
        let alternativa = informe.local_alternative.as_ref().unwrap();
        assert_eq!(alternativa.kind, AlternativeKind::StayWithDraft);
        assert_eq!(alternativa.additional_maximum, amount(0));
        assert_eq!(alternativa.total, amount(40));
        assert!(alternativa.within_limit);
        assert_eq!(alternativa.final_quality.as_deref(), Some("480p"));

        let mut request = base_request();
        request.chosen_scenario = Scenario::PartialDraft;
        request.total_limit = Some(amount(50));
        let informe = compare(&simulated_offer().unwrap(), &request, FECHA).unwrap();
        assert_eq!(informe.limit_warning.as_ref().unwrap().excess, amount(2));
        assert_eq!(
            informe.local_alternative.as_ref().unwrap().kind,
            AlternativeKind::StayWithDraft
        );
    }

    /// contiene esas palabras.
    #[test]
    fn no_output_presents_the_quotation_as_a_charge() {
        let mut request = base_request();
        request.total_limit = Some(amount(150));
        let informe = compare(&simulated_offer().unwrap(), &request, FECHA).unwrap();
        let json = serde_json::to_string_pretty(&informe).unwrap();
        for palabra in ["cobrado", "pagado", "\"cargo\""] {
            assert!(
                !json.contains(palabra),
                "el informe contiene «{palabra}»:\n{json}"
            );
        }
        assert_eq!(informe.nature.name(), "cotizacion");
        assert!(json.contains("\"naturaleza\": \"cotizacion\""));
        assert!(json.contains("\"es_simulado\": true"));
        assert!(json.contains("\"unidad\": \"creditos\""));
    }

    #[test]
    fn mixed_units_is_an_explicit_error() {
        let mut request = base_request();
        request.reserved = Amount {
            amount_value: 5,
            unit: "euros".to_string(),
        };
        let error = compare(&simulated_offer().unwrap(), &request, FECHA).unwrap_err();
        assert_eq!(error.code, "unidades_mezcladas");

        let mut request = base_request();
        request.total_limit = Some(Amount {
            amount_value: 150,
            unit: "euros".to_string(),
        });
        let error = compare(&simulated_offer().unwrap(), &request, FECHA).unwrap_err();
        assert_eq!(error.code, "unidades_mezcladas");
    }

    #[test]
    fn amount_without_unit_and_invalid_date_are_errors() {
        let mut request = base_request();
        request.prior_spend = Amount {
            amount_value: 40,
            unit: String::new(),
        };
        let error = compare(&simulated_offer().unwrap(), &request, FECHA).unwrap_err();
        assert_eq!(error.code, "invalid_argument");
        assert_eq!(error.path.as_deref(), Some("gasto_previo.unidad"));

        let error =
            compare(&simulated_offer().unwrap(), &base_request(), "18/12/2026").unwrap_err();
        assert_eq!(error.code, "invalid_argument");
        assert_eq!(error.path.as_deref(), Some("fecha_evaluacion"));
    }

    #[test]
    fn offer_from_text_and_from_file() {
        let desde_texto = offer_from_str(SIMULATED_OFFER_JSON).unwrap();
        assert_eq!(desde_texto.offer_id, "oferta-simulada-paso-2026-12");
        assert_eq!(desde_texto.origin.name(), "simulado");

        let ruta: PathBuf = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/presupuesto-simulado-40-160-12.json");
        let desde_fichero = load_offer(&ruta).unwrap();
        assert_eq!(desde_fichero, desde_texto);

        let ausente = ruta.with_file_name("no-existe-sai032.json");
        let error = load_offer(&ausente).unwrap_err();
        assert_eq!(error.code, "invalid_oferta");

        let error = offer_from_str("{\"schema\": \"otra.cosa.v9\"}").unwrap_err();
        assert_eq!(error.code, "invalid_oferta");
        let error = offer_from_str("no es json").unwrap_err();
        assert_eq!(error.code, "invalid_oferta");
    }

    #[test]
    fn show_simulated_report() {
        let json = serde_json::to_string_pretty(&base_report()).unwrap();
        println!("{json}");
    }

    fn args(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    /// SAI-032 (cableado): `--fecha` en ambas formas y `--simulada`
    #[test]
    fn split_budget_separates_date_simulated_and_positionals() {
        let (date, simulada, pos) = super::split_budget(&args(&["o.json", "s.json"])).unwrap();
        assert_eq!(date, None);
        assert!(!simulada);
        assert_eq!(pos, args(&["o.json", "s.json"]));

        let (date, simulada, pos) =
            super::split_budget(&args(&["--simulada", "s.json", "--fecha=2026-12-18"])).unwrap();
        assert_eq!(date.as_deref(), Some("2026-12-18"));
        assert!(simulada);
        assert_eq!(pos, args(&["s.json"]));

        let (date, _, _) =
            super::split_budget(&args(&["--fecha", "2026-12-18", "s.json"])).unwrap();
        assert_eq!(date.as_deref(), Some("2026-12-18"));
        assert!(super::split_budget(&args(&["--fecha="])).is_err());
        assert!(super::split_budget(&args(&["--fecha"])).is_err());
        assert!(super::split_budget(&args(&["--fecha=2026-01-01", "--fecha=2026-01-02"])).is_err());
        assert!(super::split_budget(&args(&["--simulada", "--simulada"])).is_err());
        assert!(super::split_budget(&args(&["--otra"])).is_err());
    }

    /// gasto previo 40 creditos, escenario pasada completa).
    fn request_json(limite_total: Option<u64>) -> String {
        let mut valor = serde_json::json!({
            "trabajo_id": "paso-sustituir-plano",
            "secuencia_id": "paso",
            "plano_id": "S08",
            "sustitucion_segundos": 3,
            "identidad_actual": {
                "resolucion": {"ancho": 1920, "alto": 1080},
                "prompt_id": "prompt-paso-v1",
                "referencias": ["guia-movimiento-paso", "aspecto-puerto-escena"],
                "calidad_final": "1080p"
            },
            "gasto_previo": {"cantidad": 40, "unidad": "creditos"},
            "reservado": {"cantidad": 0, "unidad": "creditos"},
            "escenario_elegido": "pasada_completa"
        });
        if let Some(cantidad) = limite_total {
            valor["limite_total"] = serde_json::json!({"cantidad": cantidad, "unidad": "creditos"});
        }
        valor.to_string()
    }

    /// fichero en el comando) y the comparison da 52 frente a 200
    #[test]
    fn synthetic_request_json_compares_52_versus_200() {
        let request: ComparisonRequest = serde_json::from_str(&request_json(None)).unwrap();
        let informe = compare(&simulated_offer().unwrap(), &request, FECHA).unwrap();
        assert!(informe.is_simulated);
        assert_eq!(informe.partial_draft_scenario.total, Some(amount(52)));
        assert_eq!(informe.full_pass_scenario.total, Some(amount(200)));
        let aviso = informe.quality_warning.as_ref().unwrap();
        assert_eq!(aviso.partial_draft_final_quality.as_deref(), Some("480p"));
        assert_eq!(aviso.full_pass_final_quality.as_deref(), Some("1080p"));
        assert_eq!(informe.nature.name(), "cotizacion");
    }

    #[test]
    fn request_json_with_limit_150_excess_and_alternative() {
        let request: ComparisonRequest = serde_json::from_str(&request_json(Some(150))).unwrap();
        let informe = compare(&simulated_offer().unwrap(), &request, FECHA).unwrap();
        assert_eq!(informe.limit_warning.as_ref().unwrap().excess, amount(50));
        let alternativa = informe.local_alternative.as_ref().unwrap();
        assert_eq!(alternativa.kind, AlternativeKind::PartialSubstitution);
        assert_eq!(alternativa.total, amount(52));
    }
}

#[cfg(test)]
mod montaje_wiring_tests {
    use super::{
        AssemblyDeclarationSegment, assembly_declared_source, assembly_normalization_flags,
        assembly_substitute_source, modules, read_assembly_declaration, split_assembly,
        validate_assembly_flags,
    };
    use std::path::{Path, PathBuf};

    fn args(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn split_assembly_separates_flags_and_positionals() {
        let flags = split_assembly(&args(&["build", "d.json", "m.json"])).unwrap();
        assert_eq!(flags.positional, args(&["build", "d.json", "m.json"]));
        assert!(flags.kind.is_none());
        assert!(flags.normalize.is_none());

        let flags = split_assembly(&args(&[
            "sustituir",
            "v1.json",
            "S09",
            "clip.mp4",
            "v2.json",
            "--kind=guia",
            "--identity",
            "guia:S09",
            "--normalizar=remuestrear_tasa,ajustar_duracion",
            "--declared-by",
            "operadora",
            "--motivo=demo",
        ]))
        .unwrap();
        assert_eq!(
            flags.positional,
            args(&["sustituir", "v1.json", "S09", "clip.mp4", "v2.json"])
        );
        assert_eq!(flags.kind.as_deref(), Some("guia"));
        assert_eq!(flags.identity.as_deref(), Some("guia:S09"));
        assert_eq!(
            flags.normalize.as_deref(),
            Some("remuestrear_tasa,ajustar_duracion")
        );
        assert_eq!(flags.declared_by.as_deref(), Some("operadora"));
        assert_eq!(flags.reason.as_deref(), Some("demo"));

        assert!(split_assembly(&args(&["--kind="])).is_err());
        assert!(split_assembly(&args(&["--motivo"])).is_err());
        assert!(split_assembly(&args(&["--kind=local", "--kind=guia"])).is_err());
        assert!(split_assembly(&args(&["--otra"])).is_err());
    }

    #[test]
    fn validate_flags_rejects_foreign_ones_per_suboperation() {
        for sub in ["build", "revertir", "uniones", "exportar"] {
            let flags = split_assembly(&args(&[sub, "x"])).unwrap();
            assert!(validate_assembly_flags(sub, &flags).is_ok(), "{sub}");
            let flags = split_assembly(&args(&[sub, "x", "--kind=local"])).unwrap();
            assert!(validate_assembly_flags(sub, &flags).is_err(), "{sub}");
        }

        let base = ["sustituir", "v1.json", "S09", "c.mp4", "v2.json"];
        let con = |extra: &[&str]| {
            let mut items = base.to_vec();
            items.extend_from_slice(extra);
            split_assembly(&args(&items)).unwrap()
        };
        assert!(validate_assembly_flags("sustituir", &con(&[])).is_ok());
        assert!(validate_assembly_flags("sustituir", &con(&["--kind=recibida"])).is_ok());
        assert!(validate_assembly_flags("sustituir", &con(&["--identity=x"])).is_err());
        assert!(validate_assembly_flags("sustituir", &con(&["--kind=guia"])).is_err());
        assert!(
            validate_assembly_flags("sustituir", &con(&["--kind=guia", "--identity=x"])).is_ok()
        );
        assert!(
            validate_assembly_flags("sustituir", &con(&["--kind=recibida", "--identity=x"]))
                .is_err()
        );
        assert!(validate_assembly_flags("sustituir", &con(&["--kind=inventada"])).is_err());
        assert!(
            validate_assembly_flags("sustituir", &con(&["--normalizar=remuestrear_tasa"])).is_err()
        );
        assert!(
            validate_assembly_flags(
                "sustituir",
                &con(&["--normalizar=remuestrear_tasa", "--declared-by=yo"])
            )
            .is_err()
        );
        assert!(
            validate_assembly_flags(
                "sustituir",
                &con(&[
                    "--normalizar=remuestrear_tasa",
                    "--declared-by=yo",
                    "--motivo=m"
                ])
            )
            .is_ok()
        );
        assert!(validate_assembly_flags("sustituir", &con(&["--declared-by=yo"])).is_err());
        assert!(validate_assembly_flags("sustituir", &con(&["--motivo=m"])).is_err());

        let flags = split_assembly(&args(&["inventada", "x"])).unwrap();
        assert!(validate_assembly_flags("inventada", &flags).is_err());
    }

    #[test]
    fn normalize_separates_flags_and_rejects_unknown_ones() {
        assert_eq!(
            assembly_normalization_flags("remuestrear_tasa").unwrap(),
            (true, false, false)
        );
        assert_eq!(
            assembly_normalization_flags("remuestrear_tasa,ajustar_duracion").unwrap(),
            (true, false, true)
        );
        assert_eq!(
            assembly_normalization_flags("escalar_recortar_geometria, remuestrear_tasa").unwrap(),
            (true, true, false)
        );
        assert!(assembly_normalization_flags("inventada").is_err());
        assert!(assembly_normalization_flags("remuestrear_tasa,").is_err());
        assert!(assembly_normalization_flags("").is_err());
    }

    fn segment(json: &str) -> AssemblyDeclarationSegment {
        serde_json::from_str(json).unwrap()
    }

    #[test]
    fn declaration_requires_its_kind_fields() {
        let base = Path::new("dir-decl");
        let local = assembly_declared_source(
            base,
            &segment(r#"{"shot":"S01","kind":"local","path":"S01.mp4"}"#),
        )
        .unwrap();
        assert_eq!(local.kind, modules::assembly::SourceKind::Local);
        assert_eq!(local.path, PathBuf::from("dir-decl/S01.mp4"));
        assert!(local.identity.is_none());

        let guide = assembly_declared_source(
            base,
            &segment(r#"{"shot":"S01","kind":"guia","path":"S01.mp4","identity":"guia:S01"}"#),
        )
        .unwrap();
        assert_eq!(guide.kind, modules::assembly::SourceKind::Guide);
        assert_eq!(guide.identity.as_deref(), Some("guia:S01"));

        let sin_identidad = assembly_declared_source(
            base,
            &segment(r#"{"shot":"S01","kind":"guia","path":"S01.mp4"}"#),
        )
        .unwrap_err();
        assert!(sin_identidad.to_string().contains("identity"));

        for json in [
            r#"{"shot":"S01","kind":"local","path":"S01.mp4","identity":"x"}"#,
            r#"{"shot":"S01","kind":"local","path":"S01.mp4","record":"r"}"#,
            r#"{"shot":"S01","kind":"local"}"#,
            r#"{"shot":"S01","kind":"guia","path":"S01.mp4","record":"r","identity":"x"}"#,
            r#"{"shot":"S01","kind":"recibida","record":"r","path":"S01.mp4"}"#,
            r#"{"shot":"S01","kind":"recibida","path":"S01.mp4"}"#,
            r#"{"shot":"S01","kind":"otra","path":"S01.mp4"}"#,
        ] {
            assert!(
                assembly_declared_source(base, &segment(json)).is_err(),
                "should have rejected: {json}"
            );
        }
        assert!(
            assembly_declared_source(
                base,
                &segment(r#"{"shot":"S01","kind":"recibida","record":"sin-registro"}"#),
            )
            .is_err()
        );
        assert!(
            serde_json::from_str::<AssemblyDeclarationSegment>(
                r#"{"shot":"S01","kind":"local","path":"S01.mp4","frames":72}"#
            )
            .is_err()
        );
    }

    #[test]
    fn complete_declaration_requires_its_schema() {
        let ruta =
            std::env::temp_dir().join(format!("saiakera-sai035-decl-{}.json", std::process::id()));
        let valida = r#"{
            "schema": "saiakera.montaje-declaracion.v1",
            "id": "paso-demo",
            "fps_num": 24,
            "fps_den": 1,
            "width": 256,
            "height": 144,
            "segments": [{"shot": "S01", "kind": "local", "path": "S01.mp4"}]
        }"#;
        std::fs::write(&ruta, valida).unwrap();
        let declaration = read_assembly_declaration(&ruta).unwrap();
        assert_eq!(declaration.id, "paso-demo");
        assert_eq!(declaration.segments.len(), 1);
        assert!(declaration.sound.is_none());

        let otro_esquema = valida.replace("montaje-declaracion.v1", "montaje-declaracion.v0");
        std::fs::write(&ruta, otro_esquema).unwrap();
        let err = read_assembly_declaration(&ruta).unwrap_err();
        assert!(err.to_string().contains("montaje-declaracion.v1"));

        let _ = std::fs::remove_file(&ruta);
    }

    #[test]
    fn substitute_source_resolves_the_kind() {
        let flags = split_assembly(&args(&["sustituir", "v1", "S09", "c.mp4", "v2"])).unwrap();
        let local = assembly_substitute_source("c.mp4", &flags).unwrap();
        assert_eq!(local.kind, modules::assembly::SourceKind::Local);
        assert_eq!(local.path, PathBuf::from("c.mp4"));

        let flags = split_assembly(&args(&[
            "sustituir",
            "v1",
            "S09",
            "c.mp4",
            "v2",
            "--kind=guia",
        ]))
        .unwrap();
        assert!(assembly_substitute_source("c.mp4", &flags).is_err());

        let flags = split_assembly(&args(&[
            "sustituir",
            "v1",
            "S09",
            "c.mp4",
            "v2",
            "--kind=guia",
            "--identity=guia:S09",
        ]))
        .unwrap();
        let guide = assembly_substitute_source("c.mp4", &flags).unwrap();
        assert_eq!(guide.kind, modules::assembly::SourceKind::Guide);
        assert_eq!(guide.identity.as_deref(), Some("guia:S09"));

        let flags = split_assembly(&args(&[
            "sustituir",
            "v1",
            "S09",
            "reg",
            "v2",
            "--kind=recibida",
        ]))
        .unwrap();
        assert!(assembly_substitute_source("sin-registro", &flags).is_err());

        let flags = split_assembly(&args(&["--kind=inventada"])).unwrap();
        assert!(assembly_substitute_source("c.mp4", &flags).is_err());
    }
}

#[cfg(test)]
mod autorizacion_tests {
    // directorio) y un proveedor falso en proceso. Estos tests
    // provisional `src/lib.rs` mientras `main.rs` estaba
    // `saiakera::` por `super::`). Sin red ni cargos reales. Las
    use super::authorization::{
        AuthorizationStore, AuthorizedMaterial, Denial, EntryKind, INSUFFICIENT_FUNDS,
        INVALID_RESPONSE, IntentionIdentity, OPERATION_ALREADY_CONFIRMED, OperationState,
        PERMISSION_DENIED, ProgrammedResponse, ProviderOutcome, ProviderResponse, SendOutcome,
        VALIDITY_EXPIRED, Validity, operation_id_for,
    };
    use super::budget::{Amount, QuotedIdentity, QuotedResolution};
    use std::path::PathBuf;

    const FECHA: &str = "2026-12-18";

    fn amount(cantidad: u64) -> Amount {
        Amount {
            amount_value: cantidad,
            unit: "creditos".to_string(),
        }
    }

    fn hash_of(semilla: &str) -> String {
        blake3::hash(semilla.as_bytes()).to_hex().to_string()
    }

    fn intention(trabajo_id: &str, cantidad: u64) -> IntentionIdentity {
        IntentionIdentity {
            job_id: trabajo_id.to_string(),
            base_revision: "rev-0001".to_string(),
            quoted_identity: QuotedIdentity {
                resolution: QuotedResolution {
                    width: 1920,
                    height: 1080,
                },
                prompt_id: format!("prompt-{trabajo_id}"),
                references: vec!["ref-a".to_string(), "ref-b".to_string()],
                final_quality: "1080p".to_string(),
            },
            materials: vec![AuthorizedMaterial {
                identifier: "material-1".to_string(),
                blake3_hex: hash_of(&format!("material-{trabajo_id}")),
                size_bytes: 128,
            }],
            amount: amount(cantidad),
            destination_account_id: "cuenta-destino-a".to_string(),
            validity: Validity {
                from: "2026-12-01".to_string(),
                to: "2026-12-31".to_string(),
            },
            send_permission: true,
        }
    }

    fn directory(name: &str) -> PathBuf {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target/test-state-sai033")
            .join(format!("{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    fn open_cmd(dir: &std::path::Path, limit: u64) -> AuthorizationStore {
        AuthorizationStore::open(dir.to_path_buf(), amount(limit)).expect("open the store")
    }

    fn assert_invariant(almacen: &AuthorizationStore, limit: u64) {
        let libro = almacen.current_state().expect("leer el libro");
        assert!(
            libro.committed_amount() <= limit,
            "comprometido {} supera el tope {limit}",
            libro.committed_amount()
        );
        assert_eq!(
            almacen.committed().expect("comprometido").amount_value,
            libro.committed_amount()
        );
    }

    #[test]
    fn ac1_balance_20_two_jobs_of_12_only_one_reserves() {
        let dir = directory("ac1");
        let cliente_a = open_cmd(&dir, 20);
        let cliente_b = open_cmd(&dir, 20);
        let trabajo_x = intention("trabajo-x", 12);
        let trabajo_y = intention("trabajo-y", 12);

        let reserva = cliente_a
            .authorize("cliente-a", &trabajo_x, FECHA)
            .expect("A reserva X de 12 con saldo 20");
        assert!(reserva.created);
        assert_eq!(reserva.committed, amount(12));
        assert_eq!(reserva.operation.state, OperationState::Reserved);
        assert_invariant(&cliente_b, 20);

        let rechazo = cliente_b
            .authorize("cliente-b", &trabajo_y, FECHA)
            .expect_err("Y no cabe");
        assert_eq!(rechazo.code, INSUFFICIENT_FUNDS);
        assert_invariant(&cliente_a, 20);
        let libro = cliente_a.current_state().expect("libro");
        assert_eq!(libro.operations.len(), 1);
        assert_eq!(libro.committed_amount(), 12);
        assert!(
            libro
                .denials
                .iter()
                .any(|d: &Denial| d.reason == "fondos_insuficientes")
        );

        for (client, quien) in [(&cliente_a, "cliente-a"), (&cliente_b, "cliente-b")] {
            let repetida = client
                .authorize(quien, &trabajo_x, FECHA)
                .expect("replay de X");
            assert!(!repetida.created);
            assert_eq!(
                repetida.operation.operation_id,
                reserva.operation.operation_id
            );
            assert_eq!(repetida.committed, amount(12));
            assert_invariant(client, 20);
        }
        assert_eq!(
            cliente_b.current_state().expect("libro").operations.len(),
            1
        );
    }

    #[test]
    fn ac2_timeout_persists_across_restart_and_reconciles_once() {
        let dir = directory("ac2");
        let mut provider = super::authorization::FakeProvider::new();
        provider.schedule(ProgrammedResponse::TimeoutAfterSend);
        let operacion_id;
        {
            let almacen = open_cmd(&dir, 20);
            let reserva = almacen
                .authorize("cliente-a", &intention("trabajo-x", 12), FECHA)
                .expect("reservar X");
            operacion_id = reserva.operation.operation_id.clone();
            let envio = almacen
                .send("cliente-a", &operacion_id, FECHA, &mut provider)
                .expect("enviar con timeout");
            assert!(
                matches!(envio, SendOutcome::Uncertain(ref op) if op.state == OperationState::SentUncertain)
            );
            assert_eq!(provider.calls(), 1);
            assert_eq!(provider.sends().len(), 1);
            assert_invariant(&almacen, 20);
        }
        let bytes_antes = std::fs::read(open_cmd(&dir, 20).ledger_path()).expect("leer estado");

        let almacen = open_cmd(&dir, 20);
        let bytes_despues = std::fs::read(almacen.ledger_path()).expect("leer estado");
        assert_eq!(bytes_antes, bytes_despues);
        let libro = almacen.current_state().expect("libro tras reinicio");
        assert_eq!(libro.operations.len(), 1);
        let incierta = &libro.operations[0];
        assert_eq!(incierta.state, OperationState::SentUncertain);
        assert_eq!(incierta.reserved_amount, amount(12));
        assert_eq!(libro.committed_amount(), 12);

        provider.schedule(ProgrammedResponse::Success);
        let reenvio = almacen
            .send("cliente-b", &operacion_id, FECHA, &mut provider)
            .expect("reintento");
        assert!(matches!(reenvio, SendOutcome::Uncertain(_)));
        assert_eq!(provider.calls(), 1);
        assert_eq!(provider.sends().len(), 1);
        let cancel_incierta = almacen
            .cancel("cliente-b", &operacion_id, FECHA, "me_arrepiento")
            .expect_err("cancelar lo incierto se deniega");
        assert_eq!(cancel_incierta.code, super::authorization::UNCERTAIN_STATE);
        assert_eq!(
            almacen.current_state().expect("libro").committed_amount(),
            12
        );
        assert_invariant(&almacen, 20);

        let tardia = provider
            .late_response(&operacion_id)
            .expect("late response");
        let primera = almacen
            .reconcile("cliente-b", &operacion_id, &tardia, FECHA)
            .expect("conciliar");
        assert!(primera.applied);
        assert_eq!(primera.operation.state, OperationState::Confirmed);
        let tras_primera = almacen.current_state().expect("libro");
        let confirmaciones = tras_primera
            .entries
            .iter()
            .filter(|a| a.kind == EntryKind::Confirmation && a.operation_id == operacion_id)
            .count();
        assert_eq!(confirmaciones, 1);

        let duplicada = almacen
            .reconcile("cliente-a", &operacion_id, &tardia, FECHA)
            .expect("conciliar duplicada");
        assert!(!duplicada.applied);
        assert_eq!(duplicada.reason, "respuesta_duplicada");
        assert_eq!(almacen.current_state().expect("libro"), tras_primera);
        assert_eq!(provider.calls(), 1);
        assert_eq!(provider.sends().len(), 1);
        assert_invariant(&almacen, 20);

        let ya = almacen
            .send("cliente-a", &operacion_id, FECHA, &mut provider)
            .expect("replay send");
        assert!(matches!(ya, SendOutcome::AlreadyConfirmed(_)));
        assert_eq!(provider.calls(), 1);
        let cancel_confirmada = almacen
            .cancel("cliente-a", &operacion_id, FECHA, "tarde")
            .expect_err("no cancelable");
        assert_eq!(
            cancel_confirmada.code,
            super::authorization::STATE_NOT_SENDABLE
        );
        assert_eq!(almacen.committed().expect("comprometido"), amount(12));
    }

    #[test]
    fn ac3_five_invalidations_require_new_authorization() {
        type Mutacion = Box<dyn Fn(&mut IntentionIdentity)>;
        let causas: Vec<(&str, Mutacion)> = vec![
            (
                "revision",
                Box::new(|i| i.base_revision = "rev-0002".to_string()),
            ),
            (
                "bytes",
                Box::new(|i| i.materials[0].blake3_hex = hash_of("material-distinto")),
            ),
            ("coste", Box::new(|i| i.amount = amount(13))),
            (
                "cuenta",
                Box::new(|i| i.destination_account_id = "cuenta-destino-b".to_string()),
            ),
            (
                "vigencia",
                Box::new(|i| i.validity.to = "2026-12-30".to_string()),
            ),
        ];
        for (name, mutar) in causas {
            let dir = directory(&format!("ac3-{name}"));
            let almacen = open_cmd(&dir, 20);
            let base = intention("trabajo-x", 12);
            let primera = almacen
                .authorize("cliente-a", &base, FECHA)
                .expect("autorizar base");
            assert!(primera.created, "{name}");
            let mut variante = base.clone();
            mutar(&mut variante);
            assert_ne!(
                operation_id_for(&variante),
                operation_id_for(&base),
                "{name}"
            );

            let segunda = almacen
                .authorize("cliente-b", &variante, FECHA)
                .expect("new authorization");
            assert!(segunda.created, "{name}");
            assert_ne!(
                segunda.operation.operation_id, primera.operation.operation_id,
                "{name}"
            );
            let libro = almacen.current_state().expect("libro");
            let vieja = libro
                .operations
                .iter()
                .find(|op| op.operation_id == primera.operation.operation_id)
                .expect("la vieja sigue registrada");
            assert_eq!(vieja.state, OperationState::Invalidated, "{name}");
            assert_eq!(
                libro.committed_amount(),
                variante.amount.amount_value,
                "{name}"
            );
            let repetida = almacen
                .authorize("cliente-a", &variante, FECHA)
                .expect("replay variante");
            assert!(!repetida.created, "{name}");
            assert_eq!(
                repetida.operation.operation_id, segunda.operation.operation_id,
                "{name}"
            );
            assert_invariant(&almacen, 20);
        }
    }

    #[test]
    fn ac3_expired_validity_by_injected_date_reserves_nothing() {
        let dir = directory("ac3-vigencia-fecha");
        let almacen = open_cmd(&dir, 20);
        let error = almacen
            .authorize("cliente-a", &intention("trabajo-x", 12), "2027-01-15")
            .expect_err("fecha tras el fin de vigencia");
        assert_eq!(error.code, VALIDITY_EXPIRED);
        let libro = almacen.current_state().expect("libro");
        assert!(libro.operations.is_empty());
        assert_eq!(libro.committed_amount(), 0);
        assert!(
            libro
                .denials
                .iter()
                .any(|d| d.reason == "vigencia_expirada")
        );
    }

    #[test]
    fn ac3_without_send_permission_nothing_is_transmitted() {
        let dir = directory("ac3-sin-permiso");
        let almacen = open_cmd(&dir, 20);
        let mut sin_permiso = intention("trabajo-x", 12);
        sin_permiso.send_permission = false;
        let reserva = almacen
            .authorize("cliente-a", &sin_permiso, FECHA)
            .expect("reservar sin permiso");
        assert_eq!(reserva.operation.state, OperationState::Reserved);

        let mut provider = super::authorization::FakeProvider::new();
        provider.schedule(ProgrammedResponse::Success);
        let error = almacen
            .send(
                "cliente-a",
                &reserva.operation.operation_id,
                FECHA,
                &mut provider,
            )
            .expect_err("with no permission nothing is sent");
        assert_eq!(error.code, PERMISSION_DENIED);
        assert_eq!(provider.calls(), 0);
        assert!(provider.sends().is_empty());
        let libro = almacen.current_state().expect("libro");
        assert_eq!(libro.operations[0].state, OperationState::Reserved);
        assert_eq!(libro.committed_amount(), 12);
        assert!(
            libro
                .denials
                .iter()
                .any(|d| d.reason == "sin_permiso_envio")
        );
        let informe = almacen.public_report().expect("informe");
        assert!(
            informe
                .denials
                .iter()
                .any(|d| d.reason == "sin_permiso_envio")
        );
        assert!(!informe.operations[0].send_permission);
    }

    #[test]
    fn ac3_report_omits_secrets_and_masks_the_account() {
        let dir = directory("ac3-secretos");
        let almacen = open_cmd(&dir, 20);
        let mut con_secreto = intention("trabajo-x", 12);
        con_secreto.destination_account_id = "cuenta-secreta-XYZ987".to_string();
        let reserva = almacen
            .authorize("cliente-a", &con_secreto, FECHA)
            .expect("reservar");
        let otra = almacen
            .authorize("cliente-a", &intention("trabajo-y", 5), FECHA)
            .expect("reservar Y");
        almacen
            .cancel(
                "cliente-a",
                &otra.operation.operation_id,
                FECHA,
                "motivo-secreto-ABC123",
            )
            .expect("cancelar Y");

        let informe = almacen.public_report().expect("informe");
        let text = serde_json::to_string(&informe).expect("serializar informe");
        assert!(
            !text.contains("cuenta-secreta-XYZ987"),
            "la cuenta no viaja en claro"
        );
        assert!(
            !text.contains("motivo-secreto-ABC123"),
            "el motivo libre no viaja"
        );
        let publica = informe
            .operations
            .iter()
            .find(|op| op.operation_id == reserva.operation.operation_id)
            .expect("operation in the report");
        assert!(publica.destination_account_ref.starts_with("opaca:"));
        assert_eq!(publica.destination_account_ref.len(), "opaca:".len() + 8);
        let libro = almacen.current_state().expect("libro");
        assert_eq!(
            libro.operations[0].identity.destination_account_id,
            "cuenta-secreta-XYZ987"
        );
        assert!(
            serde_json::to_string(&libro)
                .expect("libro")
                .contains("motivo-secreto-ABC123")
        );
    }

    #[test]
    fn explicit_cancellation_frees_and_repeating_is_a_noop() {
        let dir = directory("cancelar");
        let almacen = open_cmd(&dir, 20);
        let intento = intention("trabajo-x", 12);
        let reserva = almacen
            .authorize("cliente-a", &intento, FECHA)
            .expect("reservar");
        let cancelada = almacen
            .cancel(
                "cliente-b",
                &reserva.operation.operation_id,
                FECHA,
                "ya_no_hace_falta",
            )
            .expect("cancelar");
        assert!(cancelada.applied);
        assert_eq!(cancelada.operation.state, OperationState::Cancelled);
        assert_eq!(almacen.committed().expect("comprometido"), amount(0));
        let tras_cancelar = almacen.current_state().expect("libro");

        // Cancelar dos veces: no-op declarado, libro intacto.
        let repetida = almacen
            .cancel(
                "cliente-b",
                &reserva.operation.operation_id,
                FECHA,
                "ya_no_hace_falta",
            )
            .expect("re-cancelar");
        assert!(!repetida.applied);
        assert_eq!(almacen.current_state().expect("libro"), tras_cancelar);

        let nueva = almacen
            .authorize("cliente-a", &intento, FECHA)
            .expect("reautorizar");
        assert!(nueva.created);
        assert_eq!(
            nueva.operation.operation_id,
            format!("{}-g2", reserva.operation.base_id)
        );
        assert_eq!(nueva.operation.base_id, reserva.operation.base_id);
        assert_eq!(almacen.committed().expect("comprometido"), amount(12));
        assert_invariant(&almacen, 20);
    }

    #[test]
    fn interleaved_two_clients_never_exceeds_the_limit() {
        let dir = directory("entrelazado");
        let cliente_a = open_cmd(&dir, 20);
        let cliente_b = open_cmd(&dir, 20);
        let x = intention("trabajo-x", 8);
        let y = intention("trabajo-y", 8);
        let z = intention("trabajo-z", 8);
        let w = intention("trabajo-w", 5);

        cliente_a
            .authorize("cliente-a", &x, FECHA)
            .expect("A reserva X");
        assert_invariant(&cliente_b, 20);
        let reserva_y = cliente_b
            .authorize("cliente-b", &y, FECHA)
            .expect("B reserva Y");
        assert_invariant(&cliente_a, 20);
        assert!(cliente_a.authorize("cliente-a", &z, FECHA).is_err());
        assert_invariant(&cliente_b, 20);
        cliente_b
            .cancel(
                "cliente-b",
                &reserva_y.operation.operation_id,
                FECHA,
                "libero",
            )
            .expect("B cancela Y");
        assert_invariant(&cliente_a, 20);
        cliente_a
            .authorize("cliente-a", &z, FECHA)
            .expect("A reserva Z tras liberar");
        assert_invariant(&cliente_b, 20);
        let error_w = cliente_b
            .authorize("cliente-b", &w, FECHA)
            .expect_err("W no cabe");
        assert_eq!(error_w.code, INSUFFICIENT_FUNDS);
        assert_invariant(&cliente_a, 20);
        let libro = cliente_a.current_state().expect("libro");
        assert_eq!(libro.committed_amount(), 16);
        assert_eq!(libro.operations.len(), 3);
    }

    #[test]
    fn prior_double_rejection_leaves_the_reservation_retryable() {
        let dir = directory("rechazo-previo");
        let almacen = open_cmd(&dir, 20);
        let reserva = almacen
            .authorize("cliente-a", &intention("trabajo-x", 12), FECHA)
            .expect("reservar");
        let mut provider = super::authorization::FakeProvider::new();
        provider.schedule(ProgrammedResponse::RejectionBeforeAcceptance);
        provider.schedule(ProgrammedResponse::Success);
        let primero = almacen
            .send(
                "cliente-a",
                &reserva.operation.operation_id,
                FECHA,
                &mut provider,
            )
            .expect("first send");
        assert!(matches!(primero, SendOutcome::RejectedBeforeAcceptance(_)));
        assert_eq!(
            almacen.current_state().expect("libro").operations[0].state,
            OperationState::Reserved
        );
        assert_eq!(provider.calls(), 1);
        assert!(provider.sends().is_empty());

        let segundo = almacen
            .send(
                "cliente-a",
                &reserva.operation.operation_id,
                FECHA,
                &mut provider,
            )
            .expect("reintento");
        assert!(matches!(segundo, SendOutcome::Confirmed(_)));
        assert_eq!(provider.calls(), 2);
        assert_eq!(provider.sends().len(), 1);
        assert_invariant(&almacen, 20);
    }

    #[test]
    fn reconciling_without_send_or_foreign_response_is_rejected() {
        let dir = directory("conciliar-rechazos");
        let almacen = open_cmd(&dir, 20);
        let reserva = almacen
            .authorize("cliente-a", &intention("trabajo-x", 12), FECHA)
            .expect("reservar");
        let op = reserva.operation.operation_id.clone();
        let ajena = ProviderResponse {
            response_id: "fake-otra-1".to_string(),
            operation_id: "op-otra".to_string(),
            outcome: ProviderOutcome::Confirmed,
        };
        let error_ajena = almacen
            .reconcile("cliente-a", &op, &ajena, FECHA)
            .expect_err("respuesta ajena");
        assert_eq!(error_ajena.code, INVALID_RESPONSE);
        let propia = ProviderResponse {
            response_id: "fake-x-1".to_string(),
            operation_id: op.clone(),
            outcome: ProviderOutcome::Confirmed,
        };
        let error_sin_envio = almacen
            .reconcile("cliente-a", &op, &propia, FECHA)
            .expect_err("no send");
        assert_eq!(
            error_sin_envio.code,
            super::authorization::STATE_NOT_SENDABLE
        );
        assert_eq!(
            almacen.current_state().expect("libro").operations[0].state,
            OperationState::Reserved
        );
    }

    #[test]
    fn operation_id_is_deterministic_and_confirmed_job_change_does_not_duplicate() {
        let base = intention("trabajo-x", 12);
        assert_eq!(operation_id_for(&base), operation_id_for(&base.clone()));
        let mut sin_permiso = base.clone();
        sin_permiso.send_permission = false;
        assert_eq!(operation_id_for(&sin_permiso), operation_id_for(&base));

        let dir = directory("confirmado-no-duplica");
        let almacen = open_cmd(&dir, 20);
        let mut provider = super::authorization::FakeProvider::new();
        provider.schedule(ProgrammedResponse::Success);
        let reserva = almacen
            .authorize("cliente-a", &base, FECHA)
            .expect("reservar");
        almacen
            .send(
                "cliente-a",
                &reserva.operation.operation_id,
                FECHA,
                &mut provider,
            )
            .expect("confirmar");
        let variante = intention("trabajo-x", 5);
        let error = almacen
            .authorize("cliente-b", &variante, FECHA)
            .expect_err("no duplica lo confirmado");
        assert_eq!(error.code, OPERATION_ALREADY_CONFIRMED);
        assert_eq!(almacen.committed().expect("comprometido"), amount(12));
    }

    fn wired_args(valores: &[&str]) -> Vec<String> {
        valores.iter().map(|v| v.to_string()).collect()
    }

    #[test]
    fn wiring_split_separates_suboperation_flags_and_rejects_unknown_ones() {
        let flags = super::split_authorization(&wired_args(&[
            "autorizar",
            "dir-estado",
            "intencion.json",
            "--tope=20:creditos",
            "--fecha",
            "2026-12-18",
            "--cliente=ana",
        ]))
        .expect("valid split");
        assert_eq!(
            flags.positional,
            vec!["autorizar", "dir-estado", "intencion.json"]
        );
        assert_eq!(flags.limit, Some(amount(20)));
        assert_eq!(flags.date.as_deref(), Some("2026-12-18"));
        assert_eq!(flags.client, "ana");
        assert!(flags.provider.is_none() && flags.reason.is_none());

        let por_defecto = super::split_authorization(&wired_args(&["estado", "dir-estado"]))
            .expect("minimum split");
        assert_eq!(por_defecto.client, "cli");
        assert!(por_defecto.limit.is_none() && por_defecto.date.is_none());

        assert!(
            super::split_authorization(&wired_args(&["estado", "dir", "--inventada"])).is_err()
        );
        assert!(super::split_authorization(&wired_args(&["estado", "dir", "--fecha"])).is_err());
        assert!(
            super::split_authorization(&wired_args(&[
                "estado",
                "dir",
                "--fecha=2026-12-18",
                "--fecha=2026-12-19",
            ]))
            .is_err()
        );
    }

    #[test]
    fn wiring_textual_limit_requires_quantity_colon_unit() {
        assert_eq!(
            super::parse_authorization_limit("20:creditos").expect("valid limit"),
            amount(20)
        );
        assert!(super::parse_authorization_limit("20creditos").is_err());
        assert!(super::parse_authorization_limit("veinte:creditos").is_err());
        assert!(super::parse_authorization_limit("20:").is_err());
        assert!(super::parse_authorization_limit(":creditos").is_err());
        assert!(super::parse_authorization_limit("20:cred itos").is_err());
    }

    #[test]
    fn wiring_classifies_simulator_results_versus_errors() {
        for codigo in [
            super::authorization::INSUFFICIENT_FUNDS,
            super::authorization::PERMISSION_DENIED,
            super::authorization::VALIDITY_EXPIRED,
            super::authorization::UNCERTAIN_STATE,
            super::authorization::OPERATION_ALREADY_CONFIRMED,
            super::authorization::STATE_NOT_SENDABLE,
        ] {
            assert!(super::authorization_is_outcome(codigo), "{codigo}");
        }
        for codigo in [
            super::authorization::INVALID_ARGUMENT,
            super::authorization::INVALID_INTENTION,
            super::authorization::OPERATION_NOT_FOUND,
            super::authorization::INVALID_RESPONSE,
            super::authorization::UNIDADES_MEZCLADAS,
            super::authorization::INVALID_STORE,
        ] {
            assert!(!super::authorization_is_outcome(codigo), "{codigo}");
        }
    }

    #[test]
    fn wiring_open_without_limit_reads_the_ledger_and_without_ledger_requires_it() {
        let dir = directory("cableado-abrir");
        let limit = amount(20);
        let almacen = super::open_authorization(&dir, Some(&limit)).expect("abrir con tope");
        assert_eq!(almacen.committed().expect("comprometido"), amount(0));

        let reabierto = super::open_authorization(&dir, None).expect("reabrir sin tope");
        assert_eq!(reabierto.public_report().expect("informe").cap, amount(20));

        let error = super::open_authorization(&directory("cableado-sin-libro"), None)
            .expect_err("sin libro ni tope");
        let error = error
            .downcast_ref::<super::authorization::AuthorizationError>()
            .expect("error estructurado");
        assert_eq!(error.code, super::authorization::INVALID_ARGUMENT);
    }

    #[test]
    fn wiring_timeout_flow_and_derived_reconciliation_without_secrets() {
        let dir = directory("cableado-flujo");
        let limit = amount(20);
        let almacen = super::open_authorization(&dir, Some(&limit)).expect("abrir");
        let reserva = almacen
            .authorize("cli", &intention("trabajo-x", 12), FECHA)
            .expect("reservar X");
        let operacion_id = reserva.operation.operation_id.clone();

        assert_eq!(
            super::programmed_provider("timeout").expect("valid timeout"),
            ProgrammedResponse::TimeoutAfterSend
        );
        assert!(super::programmed_provider("inventado").is_err());
        let mut provider = super::authorization::FakeProvider::new();
        provider.schedule(super::programmed_provider("timeout").expect("timeout"));
        let envio = almacen
            .send("cli", &operacion_id, FECHA, &mut provider)
            .expect("enviar con timeout");
        assert!(matches!(envio, SendOutcome::Uncertain(_)));
        assert_eq!(provider.calls(), 1);

        let almacen = super::open_authorization(&dir, None).expect("reabrir");
        let libro = almacen.current_state().expect("libro");
        assert_eq!(libro.operations[0].state, OperationState::SentUncertain);

        let tardia = super::authorization_response_cli(&operacion_id, None, None)
            .expect("respuesta derivada");
        assert_eq!(tardia.response_id, format!("fake-{operacion_id}-1"));
        assert_eq!(tardia.outcome, ProviderOutcome::Confirmed);
        let explicita =
            super::authorization_response_cli(&operacion_id, Some("otra"), Some("rechazada"))
                .expect("explicit response");
        assert_eq!(explicita.response_id, "otra");
        assert_eq!(explicita.outcome, ProviderOutcome::Rejected);
        assert!(super::authorization_response_cli(&operacion_id, None, Some("inventado")).is_err());

        let primera = almacen
            .reconcile("cli", &operacion_id, &tardia, FECHA)
            .expect("conciliar");
        assert!(primera.applied);
        assert_eq!(primera.operation.state, OperationState::Confirmed);
        let duplicada = almacen
            .reconcile("cli", &operacion_id, &tardia, FECHA)
            .expect("conciliar duplicada");
        assert!(!duplicada.applied);
        assert_eq!(duplicada.reason, "respuesta_duplicada");

        let text =
            serde_json::to_string(&almacen.public_report().expect("informe")).expect("serializar");
        assert!(
            !text.contains("cuenta-destino-a"),
            "la cuenta no viaja en claro"
        );
        assert!(text.contains("opaca:"));
    }
}

#[cfg(test)]
mod tramite_wiring_tests {
    use super::authorization::Validity;
    use super::budget::{Amount, ComparisonRequest, Concept, Scenario};
    use super::processing::{DeclaredMaterial, ProgrammedTransportResponse};
    use super::request::{
        AspectReference, Control, DeclaredDuration, FractionPolicy, Mode, MotionReference, Rate,
        Resolution as ResolucionPeticion,
    };
    use super::style::{Classification, Role};
    use std::path::{Path, PathBuf};
    use std::process::{Command, Stdio};

    const FECHA: &str = "2026-12-18";

    fn wired_args(valores: &[&str]) -> Vec<String> {
        valores.iter().map(|v| v.to_string()).collect()
    }

    fn directory(name: &str) -> PathBuf {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target/test-state-sai036")
            .join(format!("{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn hash_of(semilla: &str) -> String {
        blake3::hash(semilla.as_bytes()).to_hex().to_string()
    }

    fn ffmpeg_present() -> bool {
        Command::new("ffmpeg")
            .arg("-version")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
    }

    fn make_clip(dir: &Path, name: &str) -> PathBuf {
        let dest = dir.join(name);
        let out = Command::new("ffmpeg")
            .args([
                "-y",
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "testsrc=duration=2:size=576x324:rate=24",
                "-c:v",
                "libx264",
                "-preset",
                "fast",
                "-crf",
                "18",
                "-pix_fmt",
                "yuv420p",
                "-r",
                "24",
            ])
            .arg(&dest)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "clip sintetico: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        dest
    }

    fn reference_request() -> super::request::Request {
        super::request::Request {
            mode: Mode::Reference,
            source: DeclaredDuration {
                frames: 72,
                rate: Rate {
                    numerator: 24,
                    denominator: 1,
                },
            },
            target_resolution: ResolucionPeticion {
                width: 1920,
                height: 1080,
            },
            motion_references: vec![MotionReference {
                id: "guia-movimiento-paso".to_string(),
                duration: DeclaredDuration {
                    frames: 72,
                    rate: Rate {
                        numerator: 24,
                        denominator: 1,
                    },
                },
            }],
            aspect_references: vec![AspectReference {
                id: "aspecto-puerto-escena".to_string(),
                role: Role::Scene,
            }],
            initial_frame: None,
            final_frame: None,
            required_controls: vec![Control::Camera, Control::Motion],
            fraction_policy: FractionPolicy::Keep,
        }
    }

    fn declaration() -> super::ProcessingDeclaration {
        let offer = super::budget::simulated_offer().unwrap();
        let amount = offer
            .lines
            .iter()
            .find(|l| l.concept == Concept::FullPass)
            .and_then(|l| l.amount.clone())
            .expect("la oferta simulada cotiza la pasada completa");
        super::ProcessingDeclaration {
            schema: super::PROCESSING_DECLARATION_SCHEMA.to_string(),
            client_id: None,
            catalog: super::request::reference_catalog().unwrap(),
            request: reference_request(),
            offer: offer.clone(),
            comparison: ComparisonRequest {
                job_id: offer.job_id.clone(),
                sequence_id: "secuencia-paso".to_string(),
                shot_id: "plano-puerto".to_string(),
                substitution_seconds: 3,
                current_identity: offer.identity.clone(),
                prior_spend: Amount {
                    amount_value: 40,
                    unit: "creditos".to_string(),
                },
                reserved: Amount {
                    amount_value: 0,
                    unit: "creditos".to_string(),
                },
                total_limit: None,
                chosen_scenario: Scenario::FullPass,
            },
            base_revision: "revision-puerto-v1".to_string(),
            materials: vec![
                DeclaredMaterial {
                    identifier: "guia-movimiento-paso".to_string(),
                    blake3_hex: hash_of("material-guia-movimiento-paso"),
                    size_bytes: 2048,
                    classification: Classification::NonRevealing,
                },
                DeclaredMaterial {
                    identifier: "aspecto-puerto-escena".to_string(),
                    blake3_hex: hash_of("material-aspecto-puerto-escena"),
                    size_bytes: 1024,
                    classification: Classification::Unclassified,
                },
            ],
            amount,
            destination_account_id: "cuenta-tesoro-42".to_string(),
            validity: Validity {
                from: "2026-12-01".to_string(),
                to: "2026-12-31".to_string(),
            },
            send_permission: true,
            credentials_declared: true,
            guide: super::DeclaredGuideRef {
                clip: PathBuf::from("guia.mp4"),
                manifest: None,
            },
            received_destination: PathBuf::from("registro-recibida"),
            provenance: super::DeclaredProvenanceDecl {
                origin: "simulador-transporte-sai036".to_string(),
                declared_by: "cableado-cli-sai036".to_string(),
            },
        }
    }

    fn write_declaration(dir: &Path, declaration: &super::ProcessingDeclaration) -> PathBuf {
        let ruta = dir.join("declaracion.json");
        std::fs::write(&ruta, serde_json::to_string_pretty(declaration).unwrap()).unwrap();
        ruta
    }

    fn inputs_from(
        dir: &Path,
        declaration: super::ProcessingDeclaration,
    ) -> super::processing::ProcessingInputs {
        super::processing_inputs(declaration, dir, FECHA)
    }
    #[test]
    fn wiring_split_separates_flags_and_rejects_unknown_ones() {
        let flags = super::split_processing(&wired_args(&[
            "ejecutar",
            "dir-tramite",
            "dir-libro",
            "declaracion.json",
            "--resultado=resultado.mp4",
            "--proveedor=pendiente:3",
            "--tope=1000:creditos",
            "--fecha=2026-12-18",
            "--conciliar",
        ]))
        .expect("banderas de ejecutar");
        assert_eq!(
            flags.positional,
            vec!["ejecutar", "dir-tramite", "dir-libro", "declaracion.json"]
        );
        assert!(flags.reconcile);
        assert_eq!(flags.provider.as_deref(), Some("pendiente:3"));
        assert_eq!(flags.result.as_deref(), Some(Path::new("resultado.mp4")));
        let limit = flags.limit.expect("tope declarado");
        assert_eq!(
            (limit.amount_value, limit.unit.as_str()),
            (1000, "creditos")
        );
        assert_eq!(flags.date.as_deref(), Some(FECHA));

        assert!(super::split_processing(&wired_args(&["estado", "dir", "--inventada"])).is_err());
        assert!(
            super::split_processing(&wired_args(&[
                "ejecutar",
                "dir",
                "--conciliar",
                "--conciliar"
            ]))
            .is_err()
        );
        assert!(super::split_processing(&wired_args(&["estado", "dir", "--proveedor"])).is_err());
        assert!(
            super::split_processing(&wired_args(&["ejecutar", "dir", "--resultado="])).is_err()
        );

        let sin_flags = super::split_processing(&wired_args(&["estado", "dir-tramite"]))
            .expect("estado sin banderas");
        assert!(super::validate_processing_flags("estado", &sin_flags).is_ok());
        let con_conciliar =
            super::split_processing(&wired_args(&["estado", "dir-tramite", "--conciliar"]))
                .expect("split admite la bandera");
        assert!(super::validate_processing_flags("estado", &con_conciliar).is_err());
    }

    #[test]
    fn wiring_provider_programs_the_simulator_per_process() {
        assert_eq!(
            super::programmed_processing_provider("ok").unwrap(),
            ProgrammedTransportResponse::ImmediateSuccess
        );
        assert_eq!(
            super::programmed_processing_provider("timeout").unwrap(),
            ProgrammedTransportResponse::TimeoutAfterAcceptance
        );
        assert_eq!(
            super::programmed_processing_provider("rechazo").unwrap(),
            ProgrammedTransportResponse::PriorRejection
        );
        assert_eq!(
            super::programmed_processing_provider("pendiente").unwrap(),
            ProgrammedTransportResponse::Pending {
                queries_until_ready: 2
            }
        );
        assert_eq!(
            super::programmed_processing_provider("pendiente:5").unwrap(),
            ProgrammedTransportResponse::Pending {
                queries_until_ready: 5
            }
        );
        // SAI-128: the English spellings help documents program
        // exactly like their legacy counterparts.
        assert_eq!(
            super::programmed_processing_provider("rejected").unwrap(),
            ProgrammedTransportResponse::PriorRejection
        );
        assert_eq!(
            super::programmed_processing_provider("pending").unwrap(),
            ProgrammedTransportResponse::Pending {
                queries_until_ready: 2
            }
        );
        assert_eq!(
            super::programmed_processing_provider("pending:5").unwrap(),
            ProgrammedTransportResponse::Pending {
                queries_until_ready: 5
            }
        );
        assert!(super::programmed_processing_provider("inventado").is_err());
        assert!(super::programmed_processing_provider("pendiente:x").is_err());
        assert!(super::programmed_processing_provider("pending:x").is_err());
    }

    #[test]
    fn wiring_declaration_resolves_paths_and_requires_schema() {
        let dir = directory("declaracion");
        let ruta = write_declaration(&dir, &declaration());
        let leida = super::read_processing_declaration(&ruta).expect("valid declaration");
        let entradas = inputs_from(&dir, leida);
        assert_eq!(entradas.client_id, "cli");
        assert_eq!(entradas.date, FECHA);
        assert_eq!(entradas.reference_date, FECHA);
        assert_eq!(entradas.evaluation_date, FECHA);
        assert_eq!(entradas.guide.clip, dir.join("guia.mp4"));
        assert_eq!(entradas.received_destination, dir.join("registro-recibida"));
        assert_eq!(entradas.materials.len(), 2);

        let mut mala = declaration();
        mala.schema = "saiakera.otra-declaracion.v9".to_string();
        let ruta_mala = write_declaration(&dir, &mala);
        let error =
            super::read_processing_declaration(&ruta_mala).expect_err("esquema ajeno rechazado");
        assert_eq!(error.code, super::processing::INVALID_ARGUMENT);
    }

    fn wired_store(dir: &Path) -> super::authorization::AuthorizationStore {
        let limit = Amount {
            amount_value: 1000,
            unit: "creditos".to_string(),
        };
        super::open_authorization(&dir.join("libro"), Some(&limit)).expect("abrir el libro")
    }

    fn wired_simulator(name: &str, result: Option<&Path>) -> super::processing::TransportSimulator {
        let mut simulador = super::processing::TransportSimulator::new();
        simulador.schedule(super::programmed_processing_provider(name).unwrap());
        if let Some(ruta) = result {
            simulador.next_send_result(ruta.to_path_buf());
        }
        simulador
    }
    #[test]
    fn wiring_ok_flow_until_compared_without_secrets() {
        if !ffmpeg_present() {
            return;
        }
        let dir = directory("feliz");
        let guide = make_clip(&dir, "guia.mp4");
        let result = dir.join("resultado.mp4");
        std::fs::copy(&guide, &result).unwrap();
        let ruta = write_declaration(&dir, &declaration());
        let leida = super::read_processing_declaration(&ruta).unwrap();
        let almacen = wired_store(&dir);
        let mut simulador = wired_simulator("ok", Some(&result));
        let mut tramite =
            super::processing::Processing::new(dir.join("tramite"), inputs_from(&dir, leida))
                .unwrap();
        let informe = tramite
            .run_full(&almacen, &mut simulador, super::TRAMITE_MAX_CONSULTAS)
            .unwrap();
        assert_eq!(
            informe.phase,
            super::processing::PHASE_COMPARED,
            "{informe:?}"
        );
        assert_eq!(
            informe.execution_nature,
            super::processing::ExecutionNature::SimulatedContract
        );
        assert_eq!(
            informe.remote_capability,
            super::processing::RemoteCapability::Unverified
        );
        assert!(informe.adapter_is_simulator);
        assert_eq!(informe.transport_uploads, 1);
        assert_eq!(informe.transport_generations, 1);
        assert_eq!(simulador.uploads(), 1);
        assert_eq!(simulador.generations(), 1);
        let sobre = informe.sent_envelope.as_ref().expect("sobre enviado");
        assert_eq!(
            Some(&sobre.operation_id),
            informe.authorization.operation_id.as_ref()
        );
        assert!(informe.received_identity.is_some());
        assert_eq!(informe.first_deviation, None);
        let text = serde_json::to_string(&informe).unwrap();
        assert!(!text.contains("cuenta-tesoro-42"), "{text}");
        assert!(
            informe
                .authorization
                .destination_account_ref
                .starts_with("opaca:")
        );
        assert_eq!(
            informe.authorization.destination_account_ref.len(),
            "opaca:".len() + 8
        );
    }

    #[test]
    fn wiring_without_permission_stops_sending_without_charges() {
        let dir = directory("sin-permiso");
        let mut decl = declaration();
        decl.send_permission = false;
        let ruta = write_declaration(&dir, &decl);
        let leida = super::read_processing_declaration(&ruta).unwrap();
        let almacen = wired_store(&dir);
        let mut simulador = wired_simulator("ok", None);
        let mut tramite =
            super::processing::Processing::new(dir.join("tramite"), inputs_from(&dir, leida))
                .unwrap();
        let informe = tramite
            .run_full(&almacen, &mut simulador, super::TRAMITE_MAX_CONSULTAS)
            .unwrap();
        assert_eq!(
            informe.phase,
            super::processing::PHASE_STOPPED_SEND,
            "{informe:?}"
        );
        assert_eq!(
            informe.stop_reason.as_deref(),
            Some(super::authorization::PERMISSION_DENIED)
        );
        assert_eq!(informe.transport_uploads, 0);
        assert_eq!(informe.transport_generations, 0);
        assert_eq!(simulador.uploads(), 0);
        assert_eq!(simulador.generations(), 0);
        assert_eq!(simulador.sends().len(), 0);
    }

    #[test]
    fn wiring_timeout_requires_reconciliation_without_resending() {
        if !ffmpeg_present() {
            return;
        }
        let dir = directory("timeout");
        let guide = make_clip(&dir, "guia.mp4");
        let result = dir.join("resultado.mp4");
        std::fs::copy(&guide, &result).unwrap();
        let ruta = write_declaration(&dir, &declaration());
        let leida = super::read_processing_declaration(&ruta).unwrap();
        let almacen = wired_store(&dir);
        let mut simulador = wired_simulator("timeout", Some(&result));
        let mut tramite =
            super::processing::Processing::new(dir.join("tramite"), inputs_from(&dir, leida))
                .unwrap();
        let informe = tramite
            .run_full(&almacen, &mut simulador, super::TRAMITE_MAX_CONSULTAS)
            .unwrap();
        assert_eq!(
            informe.phase,
            super::processing::PHASE_SENT_UNCERTAIN,
            "{informe:?}"
        );
        assert!(informe.requires_reconciliation);
        assert_eq!(simulador.uploads(), 1);
        let reenvio = tramite
            .send(&almacen, &mut simulador)
            .expect_err("reenviar tras aceptar se deniega");
        assert_eq!(reenvio.code, super::processing::RESEND_DENIED);
        assert_eq!(simulador.uploads(), 1);

        let informe = tramite
            .reconcile_explicitly(&almacen, &mut simulador)
            .unwrap();
        assert_eq!(
            informe.phase,
            super::processing::PHASE_RECONCILED,
            "{informe:?}"
        );
        let informe = tramite.receive_and_compare().unwrap();
        assert_eq!(
            informe.phase,
            super::processing::PHASE_COMPARED,
            "{informe:?}"
        );
        assert!(!informe.requires_reconciliation);
    }

    #[test]
    fn wiring_state_reopens_the_persisted_report() {
        let dir = directory("estado");
        let ruta = write_declaration(&dir, &declaration());
        let leida = super::read_processing_declaration(&ruta).unwrap();
        let dir_tramite = dir.join("tramite");
        super::processing::Processing::new(&dir_tramite, inputs_from(&dir, leida)).unwrap();
        let reabierto = super::processing::Processing::open(&dir_tramite).unwrap();
        let informe = reabierto.report();
        assert_eq!(informe.phase, super::processing::PHASE_INITIAL);
        assert_eq!(informe.job_id, "paso-sustituir-plano");
        assert_eq!(informe.transport_uploads, 0);
    }
}

#[cfg(test)]
mod entorno_wiring_tests {
    use super::{
        EnvironmentDeclaration, environment_correspondence, environment_output_fps,
        environment_parse_fps, read_environment_declaration, split_environment,
        validate_environment_flags,
    };
    use std::path::Path;

    fn args(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    const SIN_TASA: &str = r#"{
        "schema": "saiakera.entorno-declaracion.v1",
        "source": {"path": "fuente.mp4", "origin": "sintetico-propio",
                   "declared_by": "operador"},
        "mask": "mascara.mp4",
        "background": "fondo.mp4"
    }"#;

    fn declaration(json: &str) -> EnvironmentDeclaration {
        serde_json::from_str(json).unwrap()
    }

    #[test]
    fn split_environment_separates_fps_and_positionals() {
        let flags = split_environment(&args(&["componer", "d.json", "salida.mp4"])).unwrap();
        assert_eq!(
            flags.positional,
            args(&["componer", "d.json", "salida.mp4"])
        );
        assert!(flags.fps.is_none());

        let flags =
            split_environment(&args(&["componer", "d.json", "--fps=24/1", "salida.mp4"])).unwrap();
        assert_eq!(flags.fps, Some((24, 1)));
        assert_eq!(
            flags.positional,
            args(&["componer", "d.json", "salida.mp4"])
        );

        let flags = split_environment(&args(&[
            "componer",
            "--fps",
            "30000/1001",
            "d.json",
            "s.mp4",
        ]))
        .unwrap();
        assert_eq!(flags.fps, Some((30000, 1001)));

        assert_eq!(environment_parse_fps("24/1").unwrap(), (24, 1));
        assert!(environment_parse_fps("24").is_err());
        assert!(environment_parse_fps("0/1").is_err());
        assert!(environment_parse_fps("24/0").is_err());
        assert!(environment_parse_fps("a/b").is_err());
        assert!(environment_parse_fps("24/1/2").is_err());

        assert!(split_environment(&args(&["--fps="])).is_err());
        assert!(split_environment(&args(&["--fps"])).is_err());
        assert!(split_environment(&args(&["--fps=24/1", "--fps=30/1"])).is_err());
        assert!(split_environment(&args(&["--otra"])).is_err());
    }

    /// SAI-030: solo `componer` admite `--fps`; `exportar` lo
    #[test]
    fn validate_environment_flags_per_suboperation() {
        let flags =
            split_environment(&args(&["componer", "d.json", "s.mp4", "--fps=24/1"])).unwrap();
        assert!(validate_environment_flags("componer", &flags).is_ok());

        let flags =
            split_environment(&args(&["exportar", "i.json", "s.mp4", "--fps=24/1"])).unwrap();
        assert!(validate_environment_flags("exportar", &flags).is_err());

        let flags = split_environment(&args(&["exportar", "i.json", "s.mp4"])).unwrap();
        assert!(validate_environment_flags("exportar", &flags).is_ok());
        assert!(validate_environment_flags("inventada", &flags).is_err());
    }

    #[test]
    fn output_fps_respects_the_declared_precedence() {
        let decl = declaration(SIN_TASA);
        assert_eq!(
            environment_output_fps(&decl, Some((30, 1)), (24, 1)).unwrap(),
            (30, 1)
        );
        assert_eq!(
            environment_output_fps(&decl, None, (24, 1)).unwrap(),
            (24, 1)
        );
        assert!(environment_output_fps(&decl, None, (0, 0)).is_err());

        let decl = declaration(
            r#"{"schema": "saiakera.entorno-declaracion.v1",
                "source": {"path": "f.mp4", "origin": "o", "declared_by": "yo"},
                "mask": "m.mp4", "background": "b.mp4",
                "output_fps_num": 25, "output_fps_den": 1}"#,
        );
        assert_eq!(
            environment_output_fps(&decl, None, (24, 1)).unwrap(),
            (25, 1)
        );
        assert_eq!(
            environment_output_fps(&decl, Some((30, 1)), (24, 1)).unwrap(),
            (30, 1)
        );

        let decl = declaration(
            r#"{"schema": "saiakera.entorno-declaracion.v1",
                "source": {"path": "f.mp4", "origin": "o", "declared_by": "yo"},
                "mask": "m.mp4", "background": "b.mp4",
                "output_fps_num": 25}"#,
        );
        assert!(environment_output_fps(&decl, None, (24, 1)).is_err());

        let decl = declaration(
            r#"{"schema": "saiakera.entorno-declaracion.v1",
                "source": {"path": "f.mp4", "origin": "o", "declared_by": "yo"},
                "mask": "m.mp4", "background": "b.mp4",
                "output_fps_num": 0, "output_fps_den": 1}"#,
        );
        assert!(environment_output_fps(&decl, None, (24, 1)).is_err());
    }

    #[test]
    fn read_declaration_requires_schema_and_contract() {
        let dir = std::env::temp_dir().join(format!("saiakera-sai030-decl-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let valida = dir.join("valida.json");
        std::fs::write(
            &valida,
            r#"{"schema": "saiakera.entorno-declaracion.v1",
                "source": {"path": "fuente.mp4", "origin": "sintetico-propio",
                           "declared_by": "operadora",
                           "license": {"license": "sintetico-propio; uso externo permitido",
                                        "permite_uso_externo": true,
                                        "declared_by": "operadora"}},
                "mask": "mascara.mp4", "background": "fondo.mp4",
                "output_fps_num": 24, "output_fps_den": 1,
                "correspondence_nearest": {"declared_by": "operadora",
                    "reason": "entradas a 30 fps para salida a 24 fps",
                    "output_frames": 72}}"#,
        )
        .unwrap();
        let decl = read_environment_declaration(&valida).unwrap();
        assert_eq!(decl.source.origin, "sintetico-propio");
        assert_eq!(decl.source.declared_by, "operadora");
        let licencia = decl.source.license.as_ref().expect("licencia declarada");
        assert!(licencia.allows_external_use);
        assert_eq!(licencia.declared_by, "operadora");
        assert_eq!(
            (decl.output_fps_num, decl.output_fps_den),
            (Some(24), Some(1))
        );
        assert_eq!(
            decl.correspondence_nearest
                .as_ref()
                .expect("nearest declarado")
                .output_frames,
            72
        );
        assert!(decl.correspondence.is_none());

        let sin_licencia = dir.join("sin-licencia.json");
        std::fs::write(&sin_licencia, SIN_TASA).unwrap();
        let decl = read_environment_declaration(&sin_licencia).unwrap();
        assert!(decl.source.license.is_none());

        let esquema = dir.join("esquema.json");
        std::fs::write(&esquema, SIN_TASA.replace("v1", "v9")).unwrap();
        assert!(read_environment_declaration(&esquema).is_err());

        let desconocido = dir.join("desconocido.json");
        std::fs::write(
            &desconocido,
            SIN_TASA.replace(
                "\"background\": \"fondo.mp4\"",
                "\"background\": \"fondo.mp4\", \"extra\": 1",
            ),
        )
        .unwrap();
        assert!(read_environment_declaration(&desconocido).is_err());

        let roto = dir.join("roto.json");
        std::fs::write(&roto, "{no json").unwrap();
        assert!(read_environment_declaration(&roto).is_err());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn correspondence_declares_a_single_form() {
        let decl = declaration(
            r#"{"schema": "saiakera.entorno-declaracion.v1",
                "source": {"path": "f.mp4", "origin": "o", "declared_by": "yo"},
                "mask": "m.mp4", "background": "b.mp4",
                "correspondence": {"declared_by": "yo", "reason": "tabla manual",
                    "output_fps_num": 24, "output_fps_den": 1,
                    "entries": [{"output_frame": 0, "source_frame": 0,
                                  "mask_frame": 0, "background_frame": 0}]},
                "correspondence_nearest": {"declared_by": "yo", "reason": "r",
                    "output_frames": 1}}"#,
        );
        assert!(
            environment_correspondence(
                &decl,
                (24, 1),
                Path::new("f.mp4"),
                Path::new("m.mp4"),
                Path::new("b.mp4"),
            )
            .is_err()
        );

        let decl = declaration(
            r#"{"schema": "saiakera.entorno-declaracion.v1",
                "source": {"path": "f.mp4", "origin": "o", "declared_by": "yo"},
                "mask": "m.mp4", "background": "b.mp4",
                "correspondence": {"declared_by": "yo", "reason": "tabla manual",
                    "output_fps_num": 24, "output_fps_den": 1,
                    "entries": [{"output_frame": 0, "source_frame": 0,
                                  "mask_frame": 0, "background_frame": 0}]}}"#,
        );
        let tabla = environment_correspondence(
            &decl,
            (24, 1),
            Path::new("f.mp4"),
            Path::new("m.mp4"),
            Path::new("b.mp4"),
        )
        .unwrap()
        .expect("tabla declarada");
        assert_eq!(tabla.declared_by, "yo");
        assert_eq!(tabla.entries.len(), 1);

        let decl = declaration(SIN_TASA);
        assert!(
            environment_correspondence(
                &decl,
                (24, 1),
                Path::new("f.mp4"),
                Path::new("m.mp4"),
                Path::new("b.mp4"),
            )
            .unwrap()
            .is_none()
        );
    }
}

#[cfg(test)]
mod limites_tests {
    use super::*;

    fn temporal(name: &str, contenido: &str) -> PathBuf {
        let base = std::env::var_os("CARGO_TARGET_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target"));
        let dir = base.join("sai039-fixtures");
        fs::create_dir_all(&dir).expect("crear el directorio de fixtures");
        let ruta = dir.join(format!("{name}-{}", std::process::id()));
        fs::write(&ruta, contenido).expect("escribir fixture temporal");
        ruta
    }

    fn port() -> Brief {
        serde_json::from_str(include_str!("../examples/puerto.json"))
            .expect("leer el ejemplo de Puerto")
    }

    #[allow(clippy::borrowed_box)]
    fn code_of(err: &Box<dyn Error>) -> &'static str {
        err.downcast_ref::<InputError>()
            .expect("error de entrada estructurado")
            .code
    }

    #[test]
    fn oversized_is_rejected_before_parsing() {
        let ruta = temporal(
            "grande",
            "this is not JSON and is larger than the test limit",
        );
        let err = read_json_bounded::<serde_json::Value>(&ruta, 8).unwrap_err();
        assert_eq!(err.code, INPUT_TOO_LARGE);
        assert_ne!(err.code, INVALID_INPUT);
        assert!(err.message.contains("bytes"), "{err}");
        let _ = fs::remove_file(&ruta);
    }

    #[test]
    fn explicit_sample_budget_at_and_above_the_limit() {
        let mut b = port();
        b.frames = 240;
        b.candidate_ends_cm = vec![550; 24];
        assert!(budget_samples_check(&b).is_ok());
        b.candidate_ends_cm = vec![550; 25];
        let err = budget_samples_check(&b).unwrap_err();
        assert_eq!(err.code, SAMPLE_BUDGET_EXCEEDED);
        assert!(err.message.contains("6000"), "{err}");
        assert!(err.message.contains("5760"), "{err}");
    }

    #[test]
    fn budget_input_and_constraints_are_distinguished() {
        // Entrada: JSON roto (ni siquiera deserializa).
        let rota = temporal("rota", "{\"version\":");
        let err_entrada = load_brief(&rota).unwrap_err();
        assert_eq!(code_of(&err_entrada), INVALID_INPUT);

        // Presupuesto: deserializa, pero exige 6000 samples > 5760.
        let mut b = port();
        b.frames = 240;
        b.candidate_ends_cm = vec![550; 25];
        let sobre = temporal("sobre", &serde_json::to_string(&b).unwrap());
        let err_presupuesto = load_brief(&sobre).unwrap_err();
        assert_eq!(code_of(&err_presupuesto), SAMPLE_BUDGET_EXCEEDED);

        // frecuencia declarada no vale.
        let mut b = port();
        b.fps = 0;
        let restringida = temporal("restringida", &serde_json::to_string(&b).unwrap());
        let err_restricciones = load_brief(&restringida).unwrap_err();
        assert_eq!(code_of(&err_restricciones), CONSTRAINT_VIOLATION);

        // estructurada habitual: {"error": {"code", ...}}.
        let codes = [INVALID_INPUT, SAMPLE_BUDGET_EXCEEDED, CONSTRAINT_VIOLATION];
        assert_ne!(codes[0], codes[1]);
        assert_ne!(codes[1], codes[2]);
        assert_ne!(codes[0], codes[2]);
        for (err, esperado) in [
            (&err_entrada, INVALID_INPUT),
            (&err_presupuesto, SAMPLE_BUDGET_EXCEEDED),
            (&err_restricciones, CONSTRAINT_VIOLATION),
        ] {
            let estructura = err
                .downcast_ref::<InputError>()
                .expect("error de entrada estructurado");
            let valor = serde_json::to_value(estructura).unwrap();
            assert_eq!(valor["error"]["code"], esperado);
            assert!(valor["error"]["message"].is_string());
            assert!(valor["error"]["path"].is_string());
        }
        for ruta in [rota, sobre, restringida] {
            let _ = fs::remove_file(ruta);
        }
    }
}

#[cfg(test)]
mod cache_wiring_tests {
    use super::split_cache;

    #[test]
    fn the_cli_separates_the_cache_option_from_the_positionals() {
        fn args(v: &[&str]) -> Vec<String> {
            v.iter().map(|s| (*s).to_string()).collect()
        }
        let (cache, pos) = split_cache(&args(&["examples/puerto.json"])).unwrap();
        assert!(cache.is_none());
        assert_eq!(pos, args(&["examples/puerto.json"]));
        let (cache, pos) = split_cache(&args(&["examples/puerto.json", "--cache"])).unwrap();
        assert_eq!(
            cache,
            Some(std::path::PathBuf::from(".saiakera-cache")),
            "--cache sin valor usa el directorio por defecto"
        );
        assert_eq!(pos, args(&["examples/puerto.json"]));
        let (cache, pos) = split_cache(&args(&["--cache=/tmp/x", "a.json", "p.json"])).unwrap();
        assert_eq!(cache, Some(std::path::PathBuf::from("/tmp/x")));
        assert_eq!(pos, args(&["a.json", "p.json"]));
        assert!(
            split_cache(&args(&["a.json", "--cache", "--cache=/tmp/x"])).is_err(),
            "repeating the option is an error"
        );
        assert!(
            split_cache(&args(&["a.json", "--cache="])).is_err(),
            "--cache= sin directorio es un error"
        );
    }
}

#[cfg(test)]
mod discovery_wiring_tests {
    use super::*;

    fn facts() -> DoctorFacts {
        DoctorFacts {
            ffmpeg: ProgramProbe::Absent,
            ffprobe: ProgramProbe::Present(Some("ffprobe version 9.9.9-stub".to_string())),
            disk_free_bytes: Some(2 * 1024 * 1024 * 1024),
            mcp_feature_enabled: false,
            mcp_tools: Vec::new(),
            mcp_consistent: true,
            guide: None,
            lesson: None,
        }
    }

    fn guide_facts() -> GuideDoctorFacts {
        GuideDoctorFacts {
            target: "guide.mp4".to_string(),
            listed: false,
            reason: Some(saiakera::headless_encode::ENCODER_NOT_LISTED),
            detail: "encoder `libx264` is not listed under its exact name in ffmpeg -encoders; descriptions and longer names do not count".to_string(),
            provider_path: Some("/stub/ffmpeg".to_string()),
            version_line: Some("ffmpeg version 9.9.9-stub Copyright".to_string()),
            verification: None,
        }
    }

    fn check<'a>(report: &'a serde_json::Value, code: &str) -> &'a serde_json::Value {
        report["checks"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["code"] == code)
            .unwrap_or_else(|| panic!("no {code} check in {report}"))
    }

    #[test]
    fn dispatch_canonicalizes_legacy_aliases_through_the_registry() {
        assert_eq!(discovery::canonical_command("sonido"), Some("sound"));
        assert_eq!(discovery::canonical_command("ciego"), Some("blind"));
        assert_eq!(discovery::canonical_command("recibida"), Some("received"));
        assert_eq!(discovery::canonical_command("--version"), Some("version"));
        assert_eq!(discovery::canonical_command("doctor"), Some("doctor"));
        assert_eq!(discovery::canonical_command("init"), Some("init"));
        assert_eq!(discovery::canonical_command("demo"), Some("demo"));
        assert_eq!(
            discovery::canonical_command("capabilities"),
            Some("capabilities")
        );
        assert_eq!(discovery::canonical_command("unknown_command"), None);
    }

    #[test]
    fn schema_value_merges_binary_note_types_over_the_shared_map() {
        // SAI-064: every shared key equals the registry value
        // the MCP surface publishes; the three binary-local
        // note types are the only additions.
        let value = schema_value();
        let shared = discovery::schema_values();
        for (key, expected) in &shared {
            assert_eq!(
                value.get(key),
                Some(expected),
                "shared schema {key} must match the registry"
            );
        }
        for key in ["director_note", "recorded_proposals", "note_report"] {
            assert!(value.get(key).is_some(), "binary schema {key} is published");
        }
        assert_eq!(value.as_object().unwrap().len(), shared.len() + 3);
    }

    #[test]
    fn cinematic_error_value_keeps_stable_codes() {
        // SAI-064: CLI cinematic failures render the core code,
        // the same code the MCP mirror returns.
        let context: Box<dyn Error> = Box::new(saiakera::cinematic_context::ContextError {
            code: saiakera::cinematic_context::INVALID_SCOPE,
            message: "unknown impact scope: bogus".to_string(),
        });
        let value = cinematic_error_value(&*context).expect("context error is cinematic");
        assert_eq!(value["error"]["code"], "invalid_scope");
        let proposal: Box<dyn Error> = Box::new(saiakera::creative_proposal::ProposalError {
            code: saiakera::creative_proposal::STALE_PROPOSAL,
            message: "stale".to_string(),
        });
        let value = cinematic_error_value(&*proposal).expect("proposal error is cinematic");
        assert_eq!(value["error"]["code"], "stale_proposal");
        let other: Box<dyn Error> = "plain failure".into();
        assert!(cinematic_error_value(&*other).is_none());
    }

    #[test]
    fn doctor_without_ffmpeg_warns_without_failing() {
        let report = build_doctor_report(&facts());
        assert_eq!(report["schema"], "saiakera.doctor.v1");
        assert_eq!(report["overall"], "warn");
        let ffmpeg = check(&report, "ffmpeg");
        assert_eq!(ffmpeg["status"], "warn");
        assert_eq!(ffmpeg["required"], false);
        assert!(ffmpeg["version"].is_null());
        let ffprobe = check(&report, "ffprobe");
        assert_eq!(ffprobe["status"], "pass");
        assert_eq!(ffprobe["required"], false);
        assert!(
            ffprobe["version"].as_str().unwrap().contains("9.9.9-stub"),
            "present ffprobe reports its version line: {ffprobe}"
        );
        let binary = check(&report, "binary_version");
        assert_eq!(binary["status"], "pass");
        assert_eq!(binary["required"], true);
        assert_eq!(binary["version"], discovery::VERSION);
    }

    #[test]
    fn doctor_with_ffmpeg_present_reports_its_version() {
        let mut present = facts();
        present.ffmpeg =
            ProgramProbe::Present(Some("ffmpeg version 9.9.9-stub Copyright".to_string()));
        present.mcp_feature_enabled = true;
        present.mcp_tools = discovery::mcp_tool_names()
            .iter()
            .map(|name| name.to_string())
            .collect();
        let report = build_doctor_report(&present);
        assert_eq!(report["overall"], "pass");
        let ffmpeg = check(&report, "ffmpeg");
        assert_eq!(ffmpeg["status"], "pass");
        assert!(
            ffmpeg["version"].as_str().unwrap().contains("9.9.9-stub"),
            "present ffmpeg reports its version line: {ffmpeg}"
        );
        let mcp = check(&report, "mcp_configuration");
        assert_eq!(mcp["status"], "pass");
        assert_eq!(mcp["feature_enabled"], true);
        assert_eq!(
            mcp["tools"].as_array().unwrap().len(),
            discovery::mcp_tool_names().len()
        );
    }

    #[test]
    fn doctor_rejected_provider_warns_with_stable_reason_and_no_version() {
        // SAI-211 first check: a provider that prints a
        // plausible version and exits 7 is rejected, never
        // present. The v1 fields stay; the reason is data.
        let mut rejected = facts();
        rejected.ffmpeg = ProgramProbe::Rejected {
            reason: saiakera::headless_encode::PROVIDER_EXIT_FAILED,
            detail: "provider `ffmpeg` exited with exit status: 7 on -version".to_string(),
        };
        let report = build_doctor_report(&rejected);
        assert_eq!(report["schema"], "saiakera.doctor.v1");
        let ffmpeg = check(&report, "ffmpeg");
        assert_eq!(ffmpeg["status"], "warn");
        assert_eq!(ffmpeg["required"], false);
        assert!(ffmpeg["version"].is_null(), "{ffmpeg}");
        assert_eq!(
            ffmpeg["reason"],
            saiakera::headless_encode::PROVIDER_EXIT_FAILED
        );
        assert!(
            ffmpeg["message"]
                .as_str()
                .unwrap()
                .contains("provider_exit_failed"),
            "{ffmpeg}"
        );
        assert_eq!(report["overall"], "warn");
        // Absence keeps its own stable reason, also warn.
        let absent_report = build_doctor_report(&facts());
        let absent = check(&absent_report, "ffmpeg");
        assert_eq!(
            absent["reason"],
            saiakera::headless_encode::PROVIDER_NOT_FOUND
        );
    }

    #[test]
    fn doctor_for_guide_adds_encoder_row_and_guide_object() {
        // SAI-211: --for appends guide rows after the v1
        // rows and an additive guide object; the sibling
        // WAV is native PCM, never a muxed track, and no
        // verification row exists without --verify.
        let mut with_guide = facts();
        with_guide.guide = Some(guide_facts());
        let report = build_doctor_report(&with_guide);
        let codes: Vec<&str> = report["checks"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|c| c["code"].as_str())
            .collect();
        assert_eq!(
            codes,
            [
                "binary_version",
                "ffmpeg",
                "ffprobe",
                "mcp_configuration",
                "disk_space",
                "guide_encoder"
            ],
            "{report}"
        );
        let encoder = check(&report, "guide_encoder");
        assert_eq!(encoder["status"], "warn");
        assert_eq!(encoder["required"], false);
        assert_eq!(encoder["encoder"], "libx264");
        assert_eq!(encoder["listed"], false);
        assert_eq!(
            encoder["reason"],
            saiakera::headless_encode::ENCODER_NOT_LISTED
        );
        let guide = &report["guide"];
        assert_eq!(guide["target"], "guide.mp4");
        assert_eq!(guide["format"], "mp4");
        assert_eq!(guide["encoder"], "libx264");
        assert_eq!(guide["muxed_track"], false);
        assert_eq!(guide["encoding"]["status"], "warn");
        assert_eq!(
            guide["encoding"]["reason"],
            saiakera::headless_encode::ENCODER_NOT_LISTED
        );
        assert_eq!(guide["verification"]["requested"], false);
        assert!(guide["verification"]["status"].is_null());
        assert_eq!(guide["sibling_wav"]["status"], "pass");
        assert_eq!(guide["sibling_wav"]["muxed"], false);
        assert_eq!(guide["sibling_wav"]["format"], "wav_pcm_s16le");
        assert_eq!(guide["sibling_wav"]["sample_rate"], 48000);
        assert_eq!(guide["sibling_wav"]["available_without_ffmpeg"], true);
    }

    #[test]
    fn doctor_for_guide_verification_row_reflects_synthetic_outcome() {
        // SAI-211: with --verify the row and object carry
        // the synthetic outcome apart from encoding; a
        // failed encode is warn with no frame count.
        let mut with_guide = facts();
        let mut guide = guide_facts();
        guide.listed = true;
        guide.reason = None;
        guide.detail = "ffmpeg at /stub/ffmpeg provides the exact encoder libx264".to_string();
        guide.verification = Some(GuideVerificationFacts {
            passed: false,
            reason: Some(saiakera::headless_encode::PROVIDER_ENCODE_FAILED),
            detail: "the synthetic guide encode exited with exit status: 3".to_string(),
            verifier: None,
            independent: false,
            format_name: None,
            codec_name: None,
            pixel_format: None,
            width: None,
            height: None,
            expected_frames: saiakera::headless_encode::SYNTHETIC_GUIDE_FRAMES,
            frames_decoded: None,
        });
        with_guide.guide = Some(guide);
        let report = build_doctor_report(&with_guide);
        let verification = check(&report, "guide_verification");
        assert_eq!(verification["status"], "warn");
        assert_eq!(
            verification["reason"],
            saiakera::headless_encode::PROVIDER_ENCODE_FAILED
        );
        assert!(verification["frames_decoded"].is_null(), "{verification}");
        assert_eq!(
            verification["expected_frames"],
            saiakera::headless_encode::SYNTHETIC_GUIDE_FRAMES
        );
        assert_eq!(report["guide"]["verification"]["requested"], true);
        assert_eq!(report["guide"]["verification"]["status"], "warn");
        assert_eq!(
            report["guide"]["verification"]["independent_verification"]["reason"],
            saiakera::headless_encode::VERIFIER_UNAVAILABLE
        );
        assert_eq!(check(&report, "guide_encoder")["status"], "pass");
    }

    #[test]
    fn doctor_for_lesson_encode_adds_ordered_rows_and_lesson_object() {
        // SAI-213 wiring: the additive lesson object is the
        // exact discovery assessment, its rows follow the v1
        // rows, and a blocked build names device_unavailable
        // first with both later legs not_checked.
        let expected = discovery::lesson_encode_doctor_value(
            false,
            discovery::LessonFontState::Missing,
            false,
        );
        let mut with_lesson = facts();
        with_lesson.lesson = Some(expected.clone());
        let report = build_doctor_report(&with_lesson);
        let codes: Vec<&str> = report["checks"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|c| c["code"].as_str())
            .collect();
        assert_eq!(
            codes,
            [
                "binary_version",
                "ffmpeg",
                "ffprobe",
                "mcp_configuration",
                "disk_space",
                discovery::LESSON_BUILD_CHECK,
                discovery::LESSON_FONT_CHECK,
                discovery::LESSON_ENCODER_CHECK,
            ],
            "{report}"
        );
        assert_eq!(report["lesson"], expected);
        assert!(report.get("guide").is_none(), "no guide object: {report}");
        let build = check(&report, discovery::LESSON_BUILD_CHECK);
        assert_eq!(build["status"], "fail");
        assert_eq!(build["reason"], "device_unavailable");
        assert_eq!(
            check(&report, discovery::LESSON_FONT_CHECK)["status"],
            "not_checked"
        );
        assert_eq!(
            check(&report, discovery::LESSON_ENCODER_CHECK)["status"],
            "not_checked"
        );
        assert_eq!(report["overall"], "fail");
    }

    #[test]
    fn doctor_args_parse_for_and_verify_forms() {
        let plain = parse_doctor_args(&[]).unwrap();
        assert_eq!(plain, DoctorRequest::default());
        let json = parse_doctor_args(&["--json".to_string()]).unwrap();
        assert!(json.as_json && json.for_target.is_none() && !json.verify);
        let guide = parse_doctor_args(&[
            "--for".to_string(),
            "guide.mp4".to_string(),
            "--json".to_string(),
        ])
        .unwrap();
        assert_eq!(guide.for_target.as_deref(), Some("guide.mp4"));
        assert!(guide.as_json && !guide.verify);
        let verified = parse_doctor_args(&[
            "--for=out/guide.MP4".to_string(),
            "--json".to_string(),
            "--verify".to_string(),
        ])
        .unwrap();
        assert_eq!(verified.for_target.as_deref(), Some("out/guide.MP4"));
        assert!(verified.verify);
        let lesson = parse_doctor_args(&[
            "--for".to_string(),
            "lesson.encode".to_string(),
            "--json".to_string(),
        ])
        .unwrap();
        assert!(lesson.for_lesson_encode && lesson.for_target.is_none() && lesson.font.is_none());
        assert!(lesson.as_json && !lesson.verify);
        let lesson_font = parse_doctor_args(&[
            "--for=lesson.encode".to_string(),
            "--font=broken.ttf".to_string(),
        ])
        .unwrap();
        assert!(lesson_font.for_lesson_encode);
        assert_eq!(lesson_font.font.as_deref(), Some("broken.ttf"));
        let lesson_font_space = parse_doctor_args(&[
            "--font".to_string(),
            "broken.ttf".to_string(),
            "--for".to_string(),
            "lesson.encode".to_string(),
        ])
        .unwrap();
        assert_eq!(lesson_font_space.font.as_deref(), Some("broken.ttf"));
        for bad in [
            vec!["--bogus".to_string()],
            vec!["--verify".to_string()],
            vec!["--for".to_string()],
            vec!["--for".to_string(), "movie.mov".to_string()],
            vec!["--for=".to_string()],
            vec![
                "--for".to_string(),
                "guide.mp4".to_string(),
                "--for".to_string(),
                "other.mp4".to_string(),
            ],
            vec!["--json".to_string(), "--json".to_string()],
            vec!["--font".to_string(), "broken.ttf".to_string()],
            vec![
                "--for".to_string(),
                "guide.mp4".to_string(),
                "--font".to_string(),
                "broken.ttf".to_string(),
            ],
            vec![
                "--for".to_string(),
                "lesson.encode".to_string(),
                "--verify".to_string(),
            ],
            vec![
                "--for".to_string(),
                "lesson.encode".to_string(),
                "--for".to_string(),
                "guide.mp4".to_string(),
            ],
            vec!["--for=lesson.encode".to_string(), "--font=".to_string()],
            vec![
                "--for=lesson.encode".to_string(),
                "--font=a.ttf".to_string(),
                "--font=b.ttf".to_string(),
            ],
        ] {
            let error = parse_doctor_args(&bad).unwrap_err();
            let structured = error
                .downcast_ref::<InputError>()
                .expect("structured usage error");
            let value = serde_json::to_value(structured).unwrap();
            assert_eq!(value["error"]["code"], USAGE_ERROR, "{bad:?}");
            assert_eq!(value["error"]["path"], "doctor", "{bad:?}");
        }
        for fragment in [
            "doctor [--json] [--for GUIDE.mp4 [--verify] | --for lesson.encode [--font=PATH]]",
            "--for lesson.encode",
            "saiakera.lesson-doctor.v1",
            "provider_exit_failed",
            "muxed_track: false",
            "never passes verification",
        ] {
            assert!(HELP_TEXT.contains(fragment), "help is missing {fragment}");
        }
    }

    #[test]
    fn doctor_disk_and_registry_problems_fail_only_their_check() {
        let mut tight = facts();
        tight.disk_free_bytes = Some(1024);
        let report = build_doctor_report(&tight);
        assert_eq!(check(&report, "disk_space")["status"], "fail");
        assert_eq!(check(&report, "disk_space")["free_bytes"], 1024);
        assert_eq!(report["overall"], "fail");

        let mut broken = facts();
        broken.mcp_feature_enabled = true;
        broken.mcp_tools = vec!["saiakera_bogus".to_string()];
        broken.mcp_consistent = false;
        let report = build_doctor_report(&broken);
        assert_eq!(check(&report, "mcp_configuration")["status"], "fail");
        assert_eq!(report["overall"], "fail");
    }

    #[test]
    fn discovery_usage_errors_are_structured() {
        assert!(!parse_json_flag(&[], "doctor").unwrap());
        assert!(parse_json_flag(&["--json".to_string()], "doctor").unwrap());
        let error = parse_json_flag(&["--bogus".to_string()], "doctor").unwrap_err();
        let structured = error
            .downcast_ref::<InputError>()
            .expect("structured usage error");
        let value = serde_json::to_value(structured).unwrap();
        assert_eq!(value["error"]["code"], USAGE_ERROR);
        assert_eq!(value["error"]["path"], "doctor");
        assert!(
            value["error"]["message"]
                .as_str()
                .unwrap()
                .contains("doctor")
        );
    }

    #[test]
    fn help_documents_the_discovery_commands() {
        for fragment in [
            "version [--json]",
            "capabilities [--json]",
            "doctor [--json]",
            "tools plan --for guide.mp4",
            "tools adopt --for guide.mp4 --ffmpeg PATH",
            "tools sync --locked --offline",
            "tools remove ffmpeg --plan",
            "tools gc [--dry-run]",
            "init --template puerto [DIR]",
            "demo [DIR]",
            "ffmpeg_not_found_on_path",
        ] {
            assert!(HELP_TEXT.contains(fragment), "help is missing {fragment}");
        }
        assert!(
            HELP_TEXT.contains("legacy: sonido"),
            "legacy aliases stay documented"
        );
        assert!(
            HELP_TEXT.contains("legacy: ciego"),
            "legacy aliases stay documented"
        );
    }

    #[test]
    fn init_and_demo_args_parse_with_their_defaults() {
        let (template, dest) =
            parse_init_args(&["--template".to_string(), "puerto".to_string()]).unwrap();
        assert_eq!(template, "puerto");
        assert_eq!(dest, PathBuf::from("puerto"));
        let (template, dest) = parse_init_args(&[
            "--template=puerto".to_string(),
            "proj".to_string(),
            "--json".to_string(),
        ])
        .unwrap();
        assert_eq!(template, "puerto");
        assert_eq!(dest, PathBuf::from("proj"));
        for bad in [
            Vec::<String>::new(),
            vec!["--template".to_string()],
            vec!["--template".to_string(), "--json".to_string()],
            vec!["--bogus".to_string()],
        ] {
            let error = parse_init_args(&bad).unwrap_err();
            let structured = error
                .downcast_ref::<InputError>()
                .expect("structured usage error");
            assert_eq!(structured.code, USAGE_ERROR);
            assert_eq!(structured.path.as_deref(), Some("init"));
        }

        assert_eq!(
            parse_demo_args(&[]).unwrap(),
            PathBuf::from("saiakera-demo")
        );
        assert_eq!(
            parse_demo_args(&["out".to_string(), "--json".to_string()]).unwrap(),
            PathBuf::from("out")
        );
        let error = parse_demo_args(&["--bogus".to_string()]).unwrap_err();
        let structured = error
            .downcast_ref::<InputError>()
            .expect("structured usage error");
        assert_eq!(structured.code, USAGE_ERROR);
        assert_eq!(structured.path.as_deref(), Some("demo"));
    }
}
