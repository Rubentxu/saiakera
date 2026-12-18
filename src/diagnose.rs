//! Compact diagnosis of a shot: the first failure and the single frame.
//!
//! The response embeds no images nor the full sample list. An agent receives
//! the verdict, the observed measure and a reference to recover the image with `still`.
//! The module does not modify the planner's rule: the local copy of `classify` is contrasted
//! in tests against the official evaluation.
use crate::operation::{OperationContext, OperationError};
use crate::planner::{Brief, Evaluation, Measurement, Patch};
use crate::scene::{H, W};
use schemars::JsonSchema;
use serde::Serialize;
use std::error::Error;
use std::fmt;
use std::fs;
use std::io::Read;

/// Identifier of the diagnosis response schema.
pub const SCHEMA_ID: &str = "saiakera.diagnose.v1";

/// The scene cannot be read or does not meet the v1 contract.
pub const INVALID_SCENE: &str = "invalid_scene";
/// The patch cannot be read or is not a v1 patch.
pub const INVALID_PATCH: &str = "invalid_patch";
/// The patch belongs to another shot revision.
pub const STALE_REVISION: &str = "stale_revision";
/// The patch camera end is not authorized.
pub const END_NOT_ALLOWED: &str = "end_not_allowed";
/// The requested frame is outside the shot.
pub const FRAME_OUT_OF_RANGE: &str = "frame_out_of_range";
/// The command arguments are not usable.
pub const INVALID_ARGUMENT: &str = "invalid_argument";
/// The planner rejected the request for an uncatalogued reason.
pub const INVALID_REQUEST: &str = "invalid_request";
/// Byte cap of a scene or patch document read from disk (SAI-048):
/// mirrors the CLI boundary's 16 MiB (SAI-039). The excess is
/// rejected before parsing, with [`INPUT_TOO_LARGE`].
pub const MAX_INPUT_BYTES: u64 = 16 * 1024 * 1024;
/// Stable code: the input exceeds [`MAX_INPUT_BYTES`] and is rejected
/// before deserializing (same vocabulary as the CLI's `input_too_large`).
pub const INPUT_TOO_LARGE: &str = "input_too_large";

/// Diagnosis error with stable client code.
#[derive(Debug, Clone)]
pub struct DiagnoseError {
    /// Stable code, readable without interpreting human text.
    pub code: &'static str,
    /// Explanation for the person reading the error.
    pub message: String,
}
impl DiagnoseError {
    fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
    /// JSON body of the error, the same written to stderr.
    pub fn response(&self) -> ErrorResponse {
        ErrorResponse {
            error: ErrorDetail {
                code: self.code.to_string(),
                message: self.message.clone(),
            },
        }
    }
}
impl Serialize for DiagnoseError {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.response().serialize(serializer)
    }
}
impl fmt::Display for DiagnoseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}
impl Error for DiagnoseError {}

/// A shared-operation abort (SAI-048) surfaces with its own stable
/// code (`operation_cancelled` / `operation_budget_exceeded`), never
/// as a verdict: whoever receives it has no report.
impl From<OperationError> for DiagnoseError {
    fn from(e: OperationError) -> Self {
        Self::new(e.code, e.message)
    }
}

/// Reads a document bounded to `max_bytes` (SAI-048): at most one
/// byte past the limit is read and an excess is rejected with
/// [`INPUT_TOO_LARGE`] before parsing; a read failure keeps the
/// caller's input code, never the budget code.
fn read_bytes_bounded(
    path: &str,
    max_bytes: u64,
    io_code: &'static str,
) -> Result<Vec<u8>, DiagnoseError> {
    let mut file = fs::File::open(path)
        .map_err(|e| DiagnoseError::new(io_code, format!("No se puede leer {path}: {e}")))?;
    let mut raw = Vec::new();
    Read::take(&mut file, max_bytes.saturating_add(1))
        .read_to_end(&mut raw)
        .map_err(|e| DiagnoseError::new(io_code, format!("No se puede leer {path}: {e}")))?;
    if raw.len() as u64 > max_bytes {
        return Err(DiagnoseError::new(
            INPUT_TOO_LARGE,
            format!("{path} exceeds the input maximum of {max_bytes} bytes"),
        ));
    }
    Ok(raw)
}

/// Body of the diagnosis error.
#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct ErrorResponse {
    /// Stable code and readable detail.
    pub error: ErrorDetail,
}

/// Stable code and readable detail of the error.
#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct ErrorDetail {
    /// Stable code, readable without interpreting human text.
    pub code: String,
    /// Explanation for the person reading the error.
    pub message: String,
}

/// Recoverable reference to a frame image.
#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct ImageRef {
    /// CLI command returning the image.
    pub command: &'static str,
    /// Command arguments, in order.
    pub args: Vec<String>,
    /// Full command, for whoever prefers reading it.
    pub hint: String,
}

/// Verdict of a frame.
#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct FrameReport {
    /// Frame number, counting from zero.
    pub frame: u16,
    /// Failure reason, or null if the frame passes the rules.
    pub reason: Option<&'static str>,
    /// Probe pixels inside the frame.
    pub isolated_px: u32,
    /// Probe pixels that are seen.
    pub visible_px: u32,
    /// Visible percentage over the isolated area.
    pub visible_pct: Option<f64>,
    /// Whether the probe touches the framing edge.
    pub clipped: bool,
    /// Minimum visibility required for the reveal.
    pub min_visible_pct: u8,
    /// Breached threshold, if the frame fails.
    pub threshold_pct: Option<f64>,
    /// Recoverable reference to the frame image.
    pub image_ref: ImageRef,
}

/// Compact diagnosis response.
#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct Report {
    /// Identifier of the response schema.
    pub schema: String,
    /// Revision of the scene and planner.
    pub base_revision: String,
    /// Subject of the diagnosis: the shot, or the received name.
    pub subject: String,
    /// Shot identifier declared in the scene.
    pub shot: String,
    /// Evaluated camera end, in centimeters.
    pub end_cm: u16,
    /// Origin of the evaluated end: `scene` or `patch`.
    pub source: &'static str,
    /// Whether the shot passes all rules.
    pub passed: bool,
    /// Frames breaching some rule.
    pub failed_frames: u16,
    /// First frame breaching, if any.
    pub first_failure: Option<FrameReport>,
    /// Queried frame, if the client requested it.
    pub frame: Option<FrameReport>,
}

/// Arguments of the `diagnose` command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Options {
    /// Path of the scene.
    pub scene: String,
    /// Path of the optional patch.
    pub patch: Option<String>,
    /// Queried frame.
    pub frame: Option<u16>,
    /// Subject of the diagnosis, by default the shot identifier.
    pub subject: Option<String>,
}

/// Reads the command arguments: `SCENE [PATCH] [F] [--subject NAME]`.
///
/// The frame and patch are distinguished by shape, so their order does not matter.
pub fn parse(args: &[String]) -> Result<Options, DiagnoseError> {
    let mut scene: Option<String> = None;
    let mut patch: Option<String> = None;
    let mut frame: Option<u16> = None;
    let mut subject: Option<String> = None;
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        if arg == "--subject" {
            let value = rest.next().ok_or_else(|| {
                DiagnoseError::new(INVALID_ARGUMENT, "Falta el valor de --subject")
            })?;
            subject = Some(value.clone());
        } else if let Some(value) = arg.strip_prefix("--subject=") {
            subject = Some(value.to_string());
        } else if scene.is_none() {
            scene = Some(arg.clone());
        } else if !arg.is_empty() && arg.bytes().all(|c| c.is_ascii_digit()) {
            let number: u32 = arg.parse().map_err(|_| {
                DiagnoseError::new(INVALID_ARGUMENT, format!("Frame {arg} is not a number"))
            })?;
            if number > u32::from(u16::MAX) {
                return Err(DiagnoseError::new(
                    INVALID_ARGUMENT,
                    format!("Frame {number} does not fit in a shot"),
                ));
            }
            if frame.is_some() {
                return Err(DiagnoseError::new(
                    INVALID_ARGUMENT,
                    "Solo se admite un fotograma por consulta",
                ));
            }
            frame = Some(number as u16);
        } else if patch.is_none() {
            patch = Some(arg.clone());
        } else {
            return Err(DiagnoseError::new(
                INVALID_ARGUMENT,
                "Argumentos sobrantes. Prueba saiakera help",
            ));
        }
    }
    let scene = scene.ok_or_else(|| DiagnoseError::new(INVALID_ARGUMENT, "Falta la escena"))?;
    Ok(Options {
        scene,
        patch,
        frame,
        subject,
    })
}

/// Reads the scene, validates it and returns the diagnosis.
pub fn run(opts: &Options) -> Result<Report, DiagnoseError> {
    run_with_ctx(opts, &OperationContext::unlimited())
}

/// Like [`run`], reading both documents bounded (SAI-048) and
/// consulting the shared operation context at every frame of the
/// sweep: an abort returns no report.
pub fn run_with_ctx(opts: &Options, ctx: &OperationContext) -> Result<Report, DiagnoseError> {
    let raw = read_bytes_bounded(&opts.scene, MAX_INPUT_BYTES, INVALID_SCENE)?;
    let brief: Brief = serde_json::from_slice(&raw).map_err(|e| {
        DiagnoseError::new(
            INVALID_SCENE,
            format!("The scene is not a readable Brief: {e}"),
        )
    })?;
    brief
        .validate()
        .map_err(|e| DiagnoseError::new(INVALID_SCENE, e))?;
    let patch = load_patch(opts)?;
    report_with_ctx(&brief, opts, patch.as_ref(), ctx)
}

/// Reads and parses the optional patch document of `opts`, bounded
/// (SAI-048); `None` when the diagnosis carries no patch.
fn load_patch(opts: &Options) -> Result<Option<Patch>, DiagnoseError> {
    match &opts.patch {
        Some(path) => {
            let raw = read_bytes_bounded(path, MAX_INPUT_BYTES, INVALID_PATCH)?;
            let patch: Patch = serde_json::from_slice(&raw).map_err(|e| {
                DiagnoseError::new(
                    INVALID_PATCH,
                    format!("The patch is not a readable patch: {e}"),
                )
            })?;
            Ok(Some(patch))
        }
        None => Ok(None),
    }
}

/// Diagnoses the shot described by the scene and optional patch.
pub fn report(brief: &Brief, opts: &Options) -> Result<Report, DiagnoseError> {
    let patch = load_patch(opts)?;
    report_with_ctx(brief, opts, patch.as_ref(), &OperationContext::unlimited())
}

/// Diagnoses the shot with an already read patch.
pub fn report_with(
    brief: &Brief,
    opts: &Options,
    patch: Option<&Patch>,
) -> Result<Report, DiagnoseError> {
    report_with_ctx(brief, opts, patch, &OperationContext::unlimited())
}

/// Like [`report_with`], consulting the shared operation context
/// at every frame of the sweep (SAI-048): an abort returns no
/// report, so no verdict is certified from a partial sweep.
pub fn report_with_ctx(
    brief: &Brief,
    opts: &Options,
    patch: Option<&Patch>,
    ctx: &OperationContext,
) -> Result<Report, DiagnoseError> {
    let base_revision = brief.revision();
    let (evaluation, source) = match patch {
        Some(patch) => {
            // Revision is contrasted here, not with the planner's text, so the error code does not
            // depend on that text.
            let Patch::SetCameraEnd {
                shot,
                base_revision: revision,
                ..
            } = patch;
            if revision != &base_revision || shot != &brief.shot {
                return Err(DiagnoseError::new(
                    STALE_REVISION,
                    "The patch belongs to another shot revision",
                ));
            }
            let evaluation = match brief.check_with_ctx(patch, None, ctx) {
                Ok(Ok(evaluation)) => evaluation,
                Ok(Err(m)) => {
                    let (code, message) = translate(&m);
                    return Err(DiagnoseError::new(code, message));
                }
                Err(op) => return Err(op.into()),
            };
            (evaluation, "patch")
        }
        None => (brief.evaluate_with_ctx(brief.camera_end_cm, ctx)?, "scene"),
    };
    let first_failure = evaluation.first_failure.map(|(frame, reason)| {
        frame_report(
            brief,
            &evaluation,
            frame,
            Some(reason),
            &opts.scene,
            opts.patch.as_deref(),
        )
    });
    let frame = match opts.frame {
        Some(f) => {
            if f >= brief.frames {
                return Err(DiagnoseError::new(
                    FRAME_OUT_OF_RANGE,
                    format!("Frame {f} is outside the shot of {} frames", brief.frames),
                ));
            }
            // The first failure is dictated by the planner; the rest is deduced from the same rule
            // with the local copy of classify.
            let reason = match evaluation.first_failure {
                Some((first, reason)) if first == f => Some(reason),
                _ => classify(brief, &evaluation.samples[f as usize]),
            };
            Some(frame_report(
                brief,
                &evaluation,
                f,
                reason,
                &opts.scene,
                opts.patch.as_deref(),
            ))
        }
        None => None,
    };
    Ok(Report {
        schema: SCHEMA_ID.to_string(),
        base_revision,
        subject: opts.subject.clone().unwrap_or_else(|| brief.shot.clone()),
        shot: brief.shot.clone(),
        end_cm: evaluation.end_cm,
        source,
        passed: evaluation.passed,
        failed_frames: evaluation.failed_frames,
        first_failure,
        frame,
    })
}

/// Translates the planner's text to a stable code and message.
fn translate(message: &str) -> (&'static str, String) {
    match message {
        STALE_REVISION => (
            STALE_REVISION,
            "The patch belongs to another shot revision".to_string(),
        ),
        END_NOT_ALLOWED => (
            END_NOT_ALLOWED,
            "The camera end is not authorized for this shot".to_string(),
        ),
        _ => (INVALID_REQUEST, message.to_string()),
    }
}

/// Describes a frame with its verdict and image reference.
fn frame_report(
    brief: &Brief,
    evaluation: &Evaluation,
    frame: u16,
    reason: Option<&'static str>,
    scene: &str,
    patch: Option<&str>,
) -> FrameReport {
    let m = &evaluation.samples[frame as usize];
    let mut args = vec![scene.to_string(), frame.to_string()];
    if let Some(path) = patch {
        args.push(path.to_string());
    }
    FrameReport {
        frame,
        reason,
        isolated_px: m.isolated_px,
        visible_px: m.visible_px,
        visible_pct: m.pct(),
        clipped: m.clipped,
        min_visible_pct: brief.min_visible_pct,
        threshold_pct: threshold(brief, reason),
        image_ref: ImageRef {
            command: "still",
            hint: format!("saiakera still {}", args.join(" ")),
            args,
        },
    }
}

/// Threshold the frame breaches, if it breaches any.
fn threshold(brief: &Brief, reason: Option<&'static str>) -> Option<f64> {
    match reason {
        Some("occluded") => Some(f64::from(brief.min_visible_pct)),
        Some("too_small") => Some(f64::from(brief.min_screen_pct)),
        Some("early_reveal") => Some(f64::from(brief.max_visible_before_pct)),
        _ => None,
    }
}

/// Local copy of the planner's failure rule.
///
/// The planner does not expose its rule for a single frame. The copy is contrasted in tests
/// against `Evaluation::first_failure` and against the failed-frame count.
fn classify(brief: &Brief, m: &Measurement) -> Option<&'static str> {
    let v = 100 * m.visible_px;
    let area = m.isolated_px;
    if area == 0 {
        Some("out_of_view")
    } else if m.clipped {
        Some("clipped")
    } else if m.frame < brief.keep_hidden_until
        && v > u32::from(brief.max_visible_before_pct) * area
    {
        Some("early_reveal")
    } else if m.frame >= brief.show_from && v < u32::from(brief.min_visible_pct) * area {
        Some("occluded")
    } else if m.frame >= brief.show_from && v < u32::from(brief.min_screen_pct) * (W * H) as u32 {
        Some("too_small")
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn puerto() -> Brief {
        serde_json::from_str(include_str!("../examples/puerto.json")).unwrap()
    }
    fn patch(b: &Brief, end_cm: u16) -> Patch {
        Patch::SetCameraEnd {
            shot: b.shot.clone(),
            base_revision: b.revision(),
            end_cm,
        }
    }
    fn options(scene: &str, patch: Option<&str>, frame: Option<u16>) -> Options {
        Options {
            scene: scene.to_string(),
            patch: patch.map(str::to_string),
            frame,
            subject: None,
        }
    }
    /// The local copy must coincide with the planner's evaluation.
    fn coincide(b: &Brief, e: &Evaluation) {
        let local: Vec<_> = e
            .samples
            .iter()
            .filter(|m| classify(b, m).is_some())
            .collect();
        assert_eq!(
            local.len(),
            usize::from(e.failed_frames),
            "recuento de fallos"
        );
        match e.first_failure {
            Some((frame, reason)) => {
                let first = local.first().expect("primer fallo local");
                assert_eq!(first.frame, frame, "primer fotograma");
                assert_eq!(classify(b, first), Some(reason), "motivo");
            }
            None => assert!(local.is_empty(), "sin fallos, sin veredictos"),
        }
    }

    #[test]
    fn diagnosis_does_not_bring_the_film() {
        let b = puerto();
        let e = b.check(&patch(&b, 500)).unwrap();
        let r = report(
            &b,
            &options("examples/puerto.json", Some("examples/near.json"), None),
        )
        .unwrap();
        let f = r.first_failure.as_ref().expect("primer fallo");
        assert_eq!(f.frame, 72);
        assert_eq!(f.reason, Some("occluded"));
        assert_eq!(f.visible_px, 8268);
        assert_eq!(f.isolated_px, 9312);
        assert_eq!(f.min_visible_pct, 90);
        assert_eq!(f.threshold_pct, Some(90.0));
        assert_eq!(f.image_ref.command, "still");
        assert_eq!(
            f.image_ref.args,
            vec![
                "examples/puerto.json".to_string(),
                "72".to_string(),
                "examples/near.json".to_string()
            ]
        );
        assert_eq!(r.base_revision, b.revision());
        assert_eq!(r.subject, "puerto-01");
        assert_eq!(r.end_cm, 500);
        assert_eq!(r.source, "patch");
        assert!(!r.passed);
        assert_eq!(r.failed_frames, 1);
        assert_eq!(
            r.first_failure.as_ref().unwrap().visible_pct,
            e.samples[72].pct()
        );
        let bytes = serde_json::to_string(&r).unwrap();
        assert!(bytes.len() < 2048, "response of {} bytes", bytes.len());
        assert!(!bytes.contains("samples"), "must not bring the samples");
        assert!(!bytes.contains("data:image"), "must not embed images");
    }

    #[test]
    fn each_frame_requested_alone() {
        let b = puerto();
        for (f, reason) in [(71, None), (72, Some("occluded")), (73, None)] {
            let r = report(
                &b,
                &options("examples/puerto.json", Some("examples/near.json"), Some(f)),
            )
            .unwrap();
            let frame = r.frame.as_ref().expect("queried frame");
            assert_eq!(frame.frame, f);
            assert_eq!(frame.reason, reason);
            assert_eq!(frame.image_ref.args[1], f.to_string());
            let bytes = serde_json::to_string(&r).unwrap();
            assert!(bytes.len() < 2048, "response of {} bytes", bytes.len());
        }
    }

    #[test]
    fn valid_take_invents_no_failures() {
        let b = puerto();
        let e = b.check(&patch(&b, 550)).unwrap();
        assert!(e.passed);
        let r = report(
            &b,
            &options(
                "examples/puerto.json",
                Some("examples/camera.json"),
                Some(72),
            ),
        )
        .unwrap();
        assert!(r.passed);
        assert_eq!(r.failed_frames, 0);
        assert!(r.first_failure.is_none());
        let frame = r.frame.as_ref().expect("queried frame");
        assert_eq!(frame.reason, None);
        assert_eq!(frame.min_visible_pct, 90);
    }

    #[test]
    fn local_classification_matches_planner() {
        let b = puerto();
        for end in [200, 300, 500, 550, 700, 900] {
            let e = b.evaluate(end);
            coincide(&b, &e);
        }
        // The same shot with reveal moved earlier and no hidden margin.
        let temprano = Brief {
            camera_end_cm: 900,
            candidate_ends_cm: vec![900],
            max_visible_before_pct: 0,
            ..puerto()
        };
        let e = temprano.evaluate(900);
        coincide(&temprano, &e);
        assert_eq!(e.first_failure, Some((23, "early_reveal")));
    }

    #[test]
    fn patch_of_other_revision_rejected() {
        let b = puerto();
        let err = report(
            &b,
            &options(
                "examples/puerto.json",
                Some("examples/diagnose-stale.json"),
                None,
            ),
        )
        .unwrap_err();
        assert_eq!(err.code, STALE_REVISION);
        assert_eq!(err.response().error.code, STALE_REVISION);
        // A foreign revision is also rejected in memory.
        let ajeno = Patch::SetCameraEnd {
            shot: b.shot.clone(),
            base_revision: "0".repeat(64),
            end_cm: 500,
        };
        let err = report_with(
            &b,
            &options("examples/puerto.json", None, None),
            Some(&ajeno),
        )
        .unwrap_err();
        assert_eq!(err.code, STALE_REVISION);
        // A patch of another shot is not accepted either.
        let otro = Patch::SetCameraEnd {
            shot: "otro-plano".into(),
            base_revision: b.revision(),
            end_cm: 500,
        };
        let err = report_with(
            &b,
            &options("examples/puerto.json", None, None),
            Some(&otro),
        )
        .unwrap_err();
        assert_eq!(err.code, STALE_REVISION);
    }

    #[test]
    fn unauthorized_end_rejected() {
        let b = puerto();
        let no_autorizado = Patch::SetCameraEnd {
            shot: b.shot.clone(),
            base_revision: b.revision(),
            end_cm: 640,
        };
        let err = report_with(
            &b,
            &options("examples/puerto.json", None, None),
            Some(&no_autorizado),
        )
        .unwrap_err();
        assert_eq!(err.code, END_NOT_ALLOWED);
    }

    #[test]
    fn frame_outside_shot_rejected() {
        let b = puerto();
        let err = report(
            &b,
            &options(
                "examples/puerto.json",
                Some("examples/near.json"),
                Some(120),
            ),
        )
        .unwrap_err();
        assert_eq!(err.code, FRAME_OUT_OF_RANGE);
    }

    #[test]
    fn arguments_are_parsed() {
        let p = parse(&["examples/puerto.json".into()]).unwrap();
        assert_eq!(p.scene, "examples/puerto.json");
        assert_eq!(p.patch, None);
        assert_eq!(p.frame, None);
        let p = parse(&[
            "examples/puerto.json".into(),
            "examples/near.json".into(),
            "72".into(),
        ])
        .unwrap();
        assert_eq!(p.patch.as_deref(), Some("examples/near.json"));
        assert_eq!(p.frame, Some(72));
        let p = parse(&["examples/puerto.json".into(), "72".into()]).unwrap();
        assert_eq!(p.patch, None);
        assert_eq!(p.frame, Some(72));
        let p = parse(&[
            "examples/puerto.json".into(),
            "--subject".into(),
            "puerto-01/dron".into(),
        ])
        .unwrap();
        assert_eq!(p.subject.as_deref(), Some("puerto-01/dron"));
        let p = parse(&[
            "examples/puerto.json".into(),
            "--subject=puerto-01/dron".into(),
        ])
        .unwrap();
        assert_eq!(p.subject.as_deref(), Some("puerto-01/dron"));
        assert!(parse(&["examples/puerto.json".into(), "72".into(), "73".into()]).is_err());
        assert!(parse(&[]).is_err());
        // An impossible frame is an argument error, not a patch.
        let err = parse(&["examples/puerto.json".into(), "99999".into()]).unwrap_err();
        assert_eq!(err.code, INVALID_ARGUMENT);
    }

    #[test]
    fn default_subject_is_the_shot() {
        let b = puerto();
        let r = report(&b, &options("examples/puerto.json", None, None)).unwrap();
        assert_eq!(r.subject, "puerto-01");
        assert_eq!(r.shot, "puerto-01");
        assert_eq!(r.source, "scene");
        let con = Options {
            subject: Some("puerto-01/dron".into()),
            ..options("examples/puerto.json", None, None)
        };
        assert_eq!(report(&b, &con).unwrap().subject, "puerto-01/dron");
    }

    #[test]
    fn original_shot_also_explained() {
        let b = puerto();
        let r = report(&b, &options("examples/puerto.json", None, None)).unwrap();
        assert_eq!(r.end_cm, 200);
        assert!(!r.passed);
        let f = r.first_failure.as_ref().expect("primer fallo");
        assert_eq!(f.frame, 72);
        assert_eq!(f.reason, Some("occluded"));
    }

    /// SAI-048: scene and patch documents are read bounded before
    /// parsing; an oversized input is named with the budget code
    /// even when its content is not JSON at all.
    #[test]
    fn oversized_diagnose_input_is_rejected_before_parsing() {
        let dir = std::env::temp_dir().join(format!("sai048-diagnose-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("grande.json");
        fs::write(&path, "this is not JSON and is larger than the test cap").unwrap();
        let err = read_bytes_bounded(path.to_str().unwrap(), 8, INVALID_SCENE).unwrap_err();
        assert_eq!(err.code, INPUT_TOO_LARGE, "{err}");
        assert_eq!(MAX_INPUT_BYTES, 16 * 1024 * 1024);
        let _ = fs::remove_dir_all(&dir);
    }

    /// SAI-048: a cancelled context aborts the diagnosis sweep at
    /// the first frame: no report, so no verdict is certified.
    #[test]
    fn cancelled_diagnosis_certifies_nothing() {
        let b = puerto();
        let ctx = OperationContext::new(1_000_000);
        ctx.token().cancel();
        let err = report_with_ctx(&b, &options("examples/puerto.json", None, None), None, &ctx)
            .expect_err("a cancelled sweep returns no report");
        assert_eq!(err.code, crate::operation::OPERATION_CANCELLED, "{err}");
        assert_eq!(ctx.used(), 0);
    }
}
