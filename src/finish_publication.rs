//! Published finish-visibility evaluation (SAI-192): the one
//! typed request every transport consumes — the CLI `finish`
//! command, the `finish-visibility` MCP recipe and the
//! TypeScript SDK consumer — so a front-rail or rear-rail
//! fixture question returns the same verdicts, counts,
//! evidence keys and rejection codes on every surface.
//!
//! The measurement itself stays in [`crate::finish`], read
//! here through its public API only: the baseline side is
//! always the absent-decoration fixture, the finish side is
//! the caller's per-sample placement (`absent`, `rear` or
//! `front`) at pass `geometry`, judged by the reused SAI-077
//! assessment. Nothing is re-measured or re-judged on this
//! layer; an empty attributed revision or material rejects
//! with the finish key's own code, an empty placement series
//! with the comparison's coverage code, and a negative
//! tolerance with the comparison's tolerance code, verbatim.

use crate::finish::{
    DecorationPlacement, FinishComparison, FinishError, FinishFrame, FinishPolicy,
    compare_finish_series, director_summary, fixture_declaration, fixture_windows,
    measure_fixture_frame,
};
use serde::Deserialize;
use serde_json::{Value, json};

/// Stable code: the published request itself is malformed
/// (an unknown placement word, or more samples than the
/// published cap). Measurement refusals keep the finish
/// module's own codes instead.
pub const INVALID_ARGUMENTS: &str = "invalid_arguments";
/// Largest admitted number of compared samples per call,
/// published in the shared limits vocabulary. The fixture
/// series SAI-171 judged had eight samples; eight measured
/// samples still never certify an 84-frame shot.
pub const MAX_FINISH_SAMPLES: usize = 8;
/// Default document revision bound into every evidence key
/// when the caller declares none: the SAI-171 fixture
/// revision, so published keys name the same fixture the
/// Rust API measures in its regression suite.
pub const DEFAULT_REVISION: &str = "sai171-fixture-r1";
/// Default material bound into every evidence key when the
/// caller declares none.
pub const DEFAULT_MATERIAL: &str = "concrete";
/// Placement words the request accepts, in reporting order.
pub const PLACEMENT_WORDS: [&str; 3] = ["absent", "rear", "front"];

fn finish_error(
    code: &'static str,
    message: impl Into<String>,
    path: impl Into<String>,
) -> FinishError {
    FinishError {
        code,
        message: message.into(),
        path: Some(path.into()),
    }
}

/// Typed finish-visibility request, travelling as data on
/// every transport (CLI file or stdin, MCP recipe arguments,
/// SDK stdin). Unknown keys reject; program text has no
/// field to travel in.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FinishVisibilityRequest {
    /// Per-sample finish placement words (`absent` | `rear`
    /// | `front`); default `["rear"]`. The baseline side is
    /// always measured absent at the same samples.
    #[serde(default)]
    pub finish_placements: Option<Vec<String>>,
    /// Document revision bound into every evidence key;
    /// default [`DEFAULT_REVISION`]. An empty string rejects
    /// with `incomplete_finish_attribution`, as the Rust
    /// key validation does.
    #[serde(default)]
    pub revision: Option<String>,
    /// Material bound into every evidence key; default
    /// [`DEFAULT_MATERIAL`].
    #[serde(default)]
    pub material: Option<String>,
    /// Absolute visible-share divergence tolerance in
    /// percentage points; default the finish policy's 1.0.
    #[serde(default)]
    pub tolerance_pct: Option<f64>,
    /// Declared samples the shot interval requires; default
    /// the measured series length. Declaring 84 against
    /// eight measured samples reports the interval
    /// uncovered and uncertified, exactly as the Rust API.
    #[serde(default)]
    pub required_samples: Option<u32>,
    /// Declared transparent materials (explicitly unverified).
    #[serde(default)]
    pub transparent: bool,
    /// Declared blur/defocus (explicitly unverified).
    #[serde(default)]
    pub blur: bool,
    /// Author style preference, carried in the report and
    /// judged nowhere.
    #[serde(default)]
    pub style_preference: Option<String>,
}

/// One evaluated finish-visibility question: the reused
/// comparison plus both measured series, kept typed so the
/// Director surface can embed its summary without
/// re-reading JSON.
#[derive(Clone, Debug)]
pub struct FinishVisibilityOutcome {
    /// Comparison verdicts, divergences and full keys.
    pub comparison: FinishComparison,
    /// Measured baseline frames, sample order.
    pub baseline_frames: Vec<FinishFrame>,
    /// Measured finish frames, sample order.
    pub finish_frames: Vec<FinishFrame>,
    /// Revision bound into the keys.
    pub revision: String,
    /// Material bound into the keys.
    pub material: String,
    /// Placement words as requested (defaults resolved).
    pub finish_placements: Vec<String>,
}

fn parse_placement(word: &str) -> Result<DecorationPlacement, FinishError> {
    match word {
        "absent" => Ok(DecorationPlacement::Absent),
        "rear" => Ok(DecorationPlacement::Rear),
        "front" => Ok(DecorationPlacement::Front),
        other => Err(finish_error(
            INVALID_ARGUMENTS,
            format!(
                "unknown finish placement `{other}`; permitted choices: {}",
                PLACEMENT_WORDS.join(", ")
            ),
            "finish_placements",
        )),
    }
}

/// Evaluates one request through the public finish API:
/// measure the baseline (absent) and finish (declared
/// placements) series at samples `0..len`, then compare
/// with [`compare_finish_series`]. Every refusal keeps the
/// stable code the Rust API returns for the same input.
pub fn run(request: &FinishVisibilityRequest) -> Result<FinishVisibilityOutcome, FinishError> {
    let words = request
        .finish_placements
        .clone()
        .unwrap_or_else(|| vec!["rear".to_string()]);
    if words.is_empty() {
        return Err(finish_error(
            crate::finish::INCOMPLETE_COVERAGE,
            "a finish comparison needs at least one measured sample on each side",
            "finish_placements",
        ));
    }
    if words.len() > MAX_FINISH_SAMPLES {
        return Err(finish_error(
            INVALID_ARGUMENTS,
            format!(
                "the finish series declares {} samples; at most {MAX_FINISH_SAMPLES} are admitted per call",
                words.len()
            ),
            "finish_placements",
        ));
    }
    let mut placements = Vec::with_capacity(words.len());
    for word in &words {
        placements.push(parse_placement(word)?);
    }
    let revision = request
        .revision
        .clone()
        .unwrap_or_else(|| DEFAULT_REVISION.to_string());
    let material = request
        .material
        .clone()
        .unwrap_or_else(|| DEFAULT_MATERIAL.to_string());
    let mut baseline_frames = Vec::with_capacity(words.len());
    let mut finish_frames = Vec::with_capacity(words.len());
    for (sample, placement) in placements.iter().enumerate() {
        let sample = sample as u32;
        baseline_frames.push(measure_fixture_frame(
            DecorationPlacement::Absent,
            sample,
            &revision,
            &material,
            "baseline",
            "geometry",
        )?);
        finish_frames.push(measure_fixture_frame(
            *placement, sample, &revision, &material, "finish", "geometry",
        )?);
    }
    let policy = FinishPolicy {
        tolerance_pct: request.tolerance_pct.unwrap_or(1.0),
        required_samples: Some(
            request
                .required_samples
                .unwrap_or_else(|| words.len() as u32),
        ),
        effects: crate::finish::FinishEffects {
            transparent: request.transparent,
            blur: request.blur,
        },
        style_preference: request.style_preference.clone(),
    };
    let comparison = compare_finish_series(
        &baseline_frames,
        &finish_frames,
        &[fixture_declaration()],
        &fixture_windows(),
        &policy,
    )?;
    Ok(FinishVisibilityOutcome {
        comparison,
        baseline_frames,
        finish_frames,
        revision,
        material,
        finish_placements: words,
    })
}

fn frame_row(frame: &FinishFrame) -> Value {
    json!({
        "sample": frame.key.sample,
        "isolated_px": frame.observation.isolated_px,
        "visible_px": frame.observation.visible_px,
        "visible_pct": frame.visible_pct(),
        "subject_depth_cm": frame.subject_depth_cm,
        "clipped": frame.observation.clipped,
        "occluders": frame.observation.occluders,
    })
}

/// The one published report shape: the CLI prints it, the
/// MCP recipe wraps it as its compact result and the SDK
/// parses it, so verdicts, counts and evidence keys are
/// byte-identical facts on every transport.
pub fn report_value(outcome: &FinishVisibilityOutcome) -> Value {
    let comparison = &outcome.comparison;
    json!({
        "schema": crate::finish::FINISH_SCHEMA,
        "revision": outcome.revision,
        "material": outcome.material,
        "finish_placements": outcome.finish_placements,
        "baseline_verdict": comparison.baseline_verdict.name(),
        "finish_verdict": comparison.finish_verdict.name(),
        "verdict": comparison.verdict.name(),
        "divergent": comparison.divergent,
        "first_divergent_index": comparison.first_divergent_index,
        "divergences": comparison.divergences,
        "measured_samples": comparison.measured_samples,
        "required_samples": comparison.required_samples,
        "covers_all_frames": comparison.covers_all_frames,
        "certified": comparison.certified(),
        "unverified_effects": comparison.unverified_effects,
        "measured_min_visible_pct": comparison.measured_min_visible_pct,
        "style_preference": comparison.style_preference,
        "baseline_keys": comparison.baseline_keys,
        "finish_keys": comparison.finish_keys,
        "baseline_frames": outcome.baseline_frames.iter().map(frame_row).collect::<Vec<_>>(),
        "finish_frames": outcome.finish_frames.iter().map(frame_row).collect::<Vec<_>>(),
        "director_summary": director_summary(comparison),
    })
}

/// Parses and evaluates one request document, the single
/// entry every transport shares.
pub fn evaluate(request: &FinishVisibilityRequest) -> Result<Value, FinishError> {
    Ok(report_value(&run(request)?))
}
