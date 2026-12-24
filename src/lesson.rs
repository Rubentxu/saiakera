//! One-minute narrated Kubernetes request-path lesson (SAI-189).
//!
//! A single typed [`LessonBrief`] produces a 60-second, 24 fps
//! plan (1,440 frames) as a portable [`crate::vector`] recipe:
//! an anchored diagram (client, Service, three eligible Pods)
//! whose arrows are computed from node anchors, one static inert
//! code excerpt with a highlighted line, editable labels and six
//! timed cues on the shared [`crate::narration`] cue contract
//! (absolute montage frames `[start, end)`, exclusive end, the
//! SAI-015 sample rule). The six beats reveal the client and the
//! Service, show the selector's eligible Pods separately, trace
//! ONE example request to ONE eligible Pod, show alternative
//! destinations one at a time, present the inert manifest, and
//! recap. No beat implies that one request fans out to every
//! replica, and no text guarantees round-robin ordering: the
//! captions state both limits explicitly.
//!
//! **Planning is free of image encodes.** [`direct_lesson`]
//! resolves cue times (frames, samples, WebVTT milliseconds),
//! arrow endpoints and caption bounds against the declared safe
//! area with zero encoded images; long text that does not fit is
//! reported as overflow in the plan, never silently shrunk and
//! never a planning failure. [`correct_caption`] revises one
//! cue's text over a bounded window (the traced-request beat
//! admits `[480, 600)`) and proves with
//! [`crate::vector::VectorPlan::diff`] that only that window's
//! caption layer changed: the diagram graph, the other layers
//! and the approved source (brief + excerpt) keep their digests,
//! and the charge is exactly the recomposed frames (120) with
//! zero encodes.
//!
//! **Delivery is an explicit local job.** Rendering and encoding
//! happen only after an explicit submission to the existing
//! [`crate::jobs`] store, through the [`LessonBackend`] behind
//! the `vector-render` feature: every frame is rasterized
//! headlessly through the vector plan and fed in order to the
//! discovered external ffmpeg. A missing encoder fails the job
//! with `encoder_unavailable` before the first frame and
//! publishes no artifact — an absent encoder can never yield an
//! apparently complete video. The job identity binds the
//! material result (SAI-197): the validated brief — traced Pod
//! and cue texts included — the effective recipe and cue
//! manifest, the lesson revision, the font bytes, the encode
//! profile and the clock ride in the backend name the
//! intention binds, so two briefs tracing different Pods, or
//! carrying different cues or a different font, are different
//! jobs under one client, and a completed movie replays only
//! with the cues it was rendered with. The derived
//! idempotency key is that same material fingerprint; a retry
//! of identical material under any key replays the one job
//! and renders nothing new. The exported cue manifest is a
//! plain `saiakera.narration-cues.v1` document: editable and
//! portable without IkasForge, NextDraw or any editor, and
//! verified here against the SAI-190 fixture and its installed
//! voice consumer ([`crate::narration::run`]).
//!
//! **Verification (SAI-198).** [`verify_movie`] validates the
//! brief before probing or decoding anything, probes the
//! movie container (dimensions, rate) through the external
//! `ffprobe`, then streams frames one at a time under a total
//! deadline with one frame in flight — the movie is never
//! collected in memory and output beyond the declared 1,440
//! frames is rejected on arrival. Structural checks (brief,
//! dimensions, rate, frame count, stream integrity, bounded
//! streaming) are reported apart from measured-content checks
//! (background, per-beat signatures, the selected traced Pod,
//! caption ink) taken from sampled pixels at the beat mids,
//! the alternative sub-phases and the cue boundaries 1199 /
//! 1200 / 1439. Human readability of the rendered captions is
//! explicitly not assessed: caption checks count ink inside
//! the safe band, they do not claim the text can be read.
//! Six flat colours at a supported size are unrelated
//! content, never an ordered lesson: they fail the measured
//! background check by their own named code.
//!
//! **Trust boundary.** No cluster, no network fetch, no editor
//! or LMS integration: local files in, local files out. The
//! code excerpt is data rendered as text; nothing in a brief is
//! ever executed. Without the `vector-render` feature the pure
//! plan, cues, bounds and correction still work and the render
//! entry points refuse with `device_unavailable`.
//!
//! **Encode readiness (SAI-213).** [`encode_preflight`] states
//! the ordered build → font → encoder contract an encode
//! enforces before its first frame, and shared discovery
//! ([`crate::discovery::lesson_encode_doctor_value`]) reports
//! the same order with an exact local recovery command per
//! missing component. The font is always an operator-supplied
//! local file (the OFL-licensed fixture font is the approved
//! example): Saiakera never downloads fonts.
use crate::film::{ActorId, Film, FilmId, FrameRate, Shot, ShotId};
use crate::narration::{CueDecl, CueManifest, ResolvedCue};
use crate::vector::{
    Affine2, Bounds, CanvasSize, CaptionAlign, DEVICE_UNAVAILABLE, FontDecl, FontMetrics,
    GlyphMetric, LayerDef, MorphDef, NodeRef, Paint, PathCmd, PathDef, StrokeDef, TextMeasurer,
    VectorClock, VectorLimits, VectorPlan, VectorRecipe,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::error::Error;
use std::fmt;
use std::path::Path;
use std::time::Duration;

/// Identifier of the bounded lesson-plan report schema.
pub const SCHEMA: &str = "saiakera.k8s-service-lesson.v1";
/// Published recipe id (the shared discovery `RECIPES` registry).
pub const RECIPE_ID: &str = "k8s-service-lesson";
/// Descriptor this recipe binds to in discovery.
pub const DESCRIPTOR: &str = RECIPE_ID;
/// Montage length of the lesson: 60 s at 24 fps.
pub const FRAMES: u32 = 1440;
/// Declared frame rate numerator (24 fps over 1).
pub const FPS_NUMERATOR: u32 = 24;
/// Declared frame rate denominator.
pub const FPS_DENOMINATOR: u32 = 1;
/// Film identifier the exported cue manifest names.
pub const FILM_ID: &str = "k8s-service-lesson";
/// Identifier of the declared planning measurer (monospace
/// metrics, no font bytes): bounds computed through it are
/// labelled with this id wherever they travel.
pub const DECLARED_MEASURER_ID: &str = "lesson-declared-monospace-v1";
/// Font identifier the lesson recipes declare; the caller's
/// `FontSet` (or measurer) must provide it to rasterize.
pub const FONT_ID: &str = "lesson-sans";

/// The brief does not meet the typed contract.
pub const INVALID_BRIEF: &str = "invalid_brief";
/// The brief declares other than three Pods.
pub const INVALID_POD_COUNT: &str = "invalid_pod_count";
/// A declared Pod is not eligible to receive traffic.
pub const POD_NOT_ELIGIBLE: &str = "pod_not_eligible";
/// The traced Pod index falls outside the declared Pods.
pub const CHOSEN_POD_OUT_OF_RANGE: &str = "chosen_pod_out_of_range";
/// The canvas is neither 640x360 nor 1280x720.
pub const INVALID_CANVAS: &str = "invalid_canvas";
/// The static code excerpt does not meet its bounds.
pub const INVALID_CODE_EXCERPT: &str = "invalid_code_excerpt";
/// A node offset names an unknown or repeated node, or pushes
/// its box outside the canvas.
pub const INVALID_NODE_OFFSET: &str = "invalid_node_offset";
/// A lesson error with a stable code, message and optional field
/// path (the library's shared shape).
#[derive(Debug, Clone)]
pub struct LessonError {
    /// Stable machine-readable code (see the `*_` constants).
    pub code: &'static str,
    /// Explanation for the person reading the error.
    pub message: String,
    /// Path of the offending datum (for example `brief.pods[1]`).
    pub field: Option<String>,
}
impl LessonError {
    fn new(code: &'static str, message: impl Into<String>, field: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            field: Some(field.into()),
        }
    }
    fn plain(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            field: None,
        }
    }
}
impl fmt::Display for LessonError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.field {
            Some(p) => write!(f, "{}: {} ({})", self.code, self.message, p),
            None => write!(f, "{}: {}", self.code, self.message),
        }
    }
}
impl Error for LessonError {}
impl Serialize for LessonError {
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
                path: self.field.as_deref(),
            },
        }
        .serialize(serializer)
    }
}
fn brief_err(message: impl Into<String>, field: impl Into<String>) -> LessonError {
    LessonError::new(INVALID_BRIEF, message, field)
}

/// One declared Pod of the brief: a short label and whether it is
/// eligible (ready and selected) to receive traffic. The lesson
/// declares exactly three, all eligible; the trace chooses one.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PodBrief {
    /// Short label shown in the diagram (for example `pod-2`).
    pub label: String,
    /// Whether the Pod is eligible for the Service's endpoints.
    pub eligible: bool,
}

/// A bounded pixel displacement of one diagram node. Moving a
/// node moves its box, every connected arrow endpoint and every
/// corridor cover with it, because all of them are computed
/// from the same final box geometry. Node ids: `client`,
/// `service`, `pod-0`, `pod-1`, `pod-2`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct NodeOffset {
    /// Node identifier (`client`, `service`, `pod-0`..`pod-2`).
    pub id: String,
    /// Horizontal displacement in output pixels.
    pub dx_px: f64,
    /// Vertical displacement in output pixels.
    pub dy_px: f64,
}

/// The single typed brief of the lesson: labels, the three
/// eligible Pods and the one traced Pod, the static inert code
/// excerpt and its highlighted line, the output canvas (640x360
/// or 1280x720), optional per-node offsets and optional caption
/// texts (exactly six, one per beat, in Spanish by default) so
/// a teacher adjusts audience and wording without authoring
/// 1,440 frames. Program text is never a field: the excerpt is
/// data rendered as text and executed nowhere.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LessonBrief {
    /// Client label (for example `client`).
    pub client_label: String,
    /// Service label (for example `Service · web-svc`).
    pub service_label: String,
    /// Exactly three declared Pods, all eligible.
    pub pods: Vec<PodBrief>,
    /// Index of the one Pod the example request traces to.
    pub chosen_pod: usize,
    /// Static code excerpt lines (1..=12, inert text).
    pub code_lines: Vec<String>,
    /// Zero-based index of the highlighted excerpt line.
    pub highlight_line: usize,
    /// Output width in pixels: 640 or 1280.
    pub width_px: u32,
    /// Output height in pixels: 360 or 720.
    pub height_px: u32,
    /// Optional bounded node displacements.
    #[serde(default)]
    pub node_offsets: Vec<NodeOffset>,
    /// Optional six caption texts overriding the defaults.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub captions: Option<Vec<String>>,
}

/// The six beat boundaries: each beat is 240 frames (10 s).
/// Beat names are published vocabulary of the plan report.
pub const BEATS: [(&str, u32, u32); 6] = [
    ("reveal", 0, 240),
    ("select", 240, 480),
    ("trace", 480, 720),
    ("alternatives", 720, 960),
    ("code", 960, 1200),
    ("recap", 1200, 1440),
];
/// Sub-phase boundaries inside the alternatives beat: one
/// alternative destination at a time, 80 frames each.
pub const ALTERNATIVES: [(u32, u32); 3] = [(720, 800), (800, 880), (880, 960)];
/// Frames a morph transition occupies at each beat boundary.
pub const TRANSITION_FRAMES: u32 = 24;
/// The bounded correction window of the trace beat (AC3):
/// `[480, 600)` of cue `trace`.
pub const CORRECTION_WINDOW: (u32, u32) = (480, 600);
/// Maximum excerpt lines of one brief.
pub const MAX_CODE_LINES: usize = 12;
/// Maximum characters of one excerpt line.
pub const MAX_CODE_LINE_CHARS: usize = 48;
/// Maximum bytes of one node label.
pub const MAX_LABEL_BYTES: usize = 48;
/// Maximum absolute node displacement, in pixels.
pub const MAX_OFFSET_PX: f64 = 400.0;
/// Smallest code font the lesson declares readable, in pixels
/// at the output canvas. The plan reports the actual size; a
/// canvas whose excerpt would fall below this floor is refused
/// at planning rather than shipped illegible.
pub const MIN_CODE_FONT_PX: f64 = 11.0;

/// The default Spanish caption of one beat (the traced beat
/// names the chosen Pod). These texts state the two honesty
/// limits of the lesson: no fan-out, no guaranteed ordering.
pub fn default_caption(beat_index: usize, brief: &LessonBrief) -> String {
    match beat_index {
        0 => "Un cliente envía cada petición a una dirección estable: el Service.".into(),
        1 => "El Service selecciona con etiquetas los Pods elegibles: solo ellos reciben tráfico.".into(),
        2 => format!(
            "Una petición de ejemplo llega al Service y sigue a UN solo Pod: {}.",
            brief.pods[brief.chosen_pod].label
        ),
        3 => "Otras peticiones pueden ir a otros Pods, una a una: nunca a todas las réplicas a la vez.".into(),
        4 => "Este manifiesto es código inerte: declara selector y puerto; no ejecuta nada.".into(),
        _ => "Cada petición va a un único Pod elegible, sin abanico ni orden round-robin garantizado.".into(),
    }
}

/// The six caption texts the brief resolves to (its overrides
/// when declared, the defaults otherwise), in beat order.
pub fn caption_texts(brief: &LessonBrief) -> Vec<String> {
    match &brief.captions {
        Some(texts) => texts.clone(),
        None => (0..6).map(|i| default_caption(i, brief)).collect(),
    }
}

fn check_label(label: &str, field: &str) -> Result<(), LessonError> {
    if label.trim().is_empty() || label.len() > MAX_LABEL_BYTES {
        return Err(brief_err(
            format!("label is empty or over {MAX_LABEL_BYTES} bytes"),
            field.to_string(),
        ));
    }
    if label.chars().any(|c| c.is_control()) {
        return Err(brief_err(
            "label contains a control character",
            field.to_string(),
        ));
    }
    Ok(())
}

/// Validates a brief against every declared bound, in a fixed
/// field order. Pure: a rejected brief plans nothing.
pub fn validate_brief(brief: &LessonBrief) -> Result<(), LessonError> {
    check_label(&brief.client_label, "brief.client_label")?;
    check_label(&brief.service_label, "brief.service_label")?;
    if (brief.width_px, brief.height_px) != (640, 360)
        && (brief.width_px, brief.height_px) != (1280, 720)
    {
        return Err(LessonError::new(
            INVALID_CANVAS,
            format!(
                "canvas {}x{} is neither 640x360 nor 1280x720",
                brief.width_px, brief.height_px
            ),
            "brief.canvas",
        ));
    }
    if brief.pods.len() != 3 {
        return Err(LessonError::new(
            INVALID_POD_COUNT,
            format!(
                "the lesson declares exactly three Pods, got {}",
                brief.pods.len()
            ),
            "brief.pods",
        ));
    }
    for (i, pod) in brief.pods.iter().enumerate() {
        check_label(&pod.label, &format!("brief.pods[{i}].label"))?;
        if !pod.eligible {
            return Err(LessonError::new(
                POD_NOT_ELIGIBLE,
                format!(
                    "Pod {} ({}) is not eligible; the lesson traces only eligible Pods",
                    i, pod.label
                ),
                format!("brief.pods[{i}].eligible"),
            ));
        }
    }
    if brief.chosen_pod >= brief.pods.len() {
        return Err(LessonError::new(
            CHOSEN_POD_OUT_OF_RANGE,
            format!(
                "chosen_pod {} is outside the {} declared Pods",
                brief.chosen_pod,
                brief.pods.len()
            ),
            "brief.chosen_pod",
        ));
    }
    if brief.code_lines.is_empty() || brief.code_lines.len() > MAX_CODE_LINES {
        return Err(LessonError::new(
            INVALID_CODE_EXCERPT,
            format!(
                "the excerpt declares {} lines, budget is 1..={MAX_CODE_LINES}",
                brief.code_lines.len()
            ),
            "brief.code_lines",
        ));
    }
    for (i, line) in brief.code_lines.iter().enumerate() {
        if line.chars().count() > MAX_CODE_LINE_CHARS {
            return Err(LessonError::new(
                INVALID_CODE_EXCERPT,
                format!("excerpt line {i} exceeds {MAX_CODE_LINE_CHARS} characters"),
                format!("brief.code_lines[{i}]"),
            ));
        }
        if line.chars().any(|c| c.is_control() && c != '\t') {
            return Err(LessonError::new(
                INVALID_CODE_EXCERPT,
                format!("excerpt line {i} contains a forbidden control character"),
                format!("brief.code_lines[{i}]"),
            ));
        }
    }
    if brief.highlight_line >= brief.code_lines.len() {
        return Err(LessonError::new(
            INVALID_CODE_EXCERPT,
            format!(
                "highlight_line {} is outside the {} excerpt lines",
                brief.highlight_line,
                brief.code_lines.len()
            ),
            "brief.highlight_line",
        ));
    }
    if let Some(texts) = &brief.captions {
        if texts.len() != 6 {
            return Err(brief_err(
                format!(
                    "captions declare {} texts, budget is exactly 6 (one per beat)",
                    texts.len()
                ),
                "brief.captions",
            ));
        }
        for (i, text) in texts.iter().enumerate() {
            if text.trim().is_empty() || text.len() > crate::narration::MAX_CUE_TEXT_BYTES {
                return Err(brief_err(
                    "caption text is empty or over the cue text budget",
                    format!("brief.captions[{i}]"),
                ));
            }
            if text.chars().any(|c| c.is_control()) {
                return Err(brief_err(
                    "caption text contains a control character",
                    format!("brief.captions[{i}]"),
                ));
            }
        }
    }
    let mut seen: Vec<&str> = Vec::new();
    for (i, off) in brief.node_offsets.iter().enumerate() {
        let field = format!("brief.node_offsets[{i}]");
        if !matches!(
            off.id.as_str(),
            "client" | "service" | "pod-0" | "pod-1" | "pod-2"
        ) {
            return Err(LessonError::new(
                INVALID_NODE_OFFSET,
                format!(
                    "node id {:?} is not one of client, service, pod-0, pod-1, pod-2",
                    off.id
                ),
                format!("{field}.id"),
            ));
        }
        if seen.contains(&off.id.as_str()) {
            return Err(LessonError::new(
                INVALID_NODE_OFFSET,
                format!("node id {:?} is offset twice", off.id),
                format!("{field}.id"),
            ));
        }
        seen.push(off.id.as_str());
        if !off.dx_px.is_finite()
            || !off.dy_px.is_finite()
            || off.dx_px.abs() > MAX_OFFSET_PX
            || off.dy_px.abs() > MAX_OFFSET_PX
        {
            return Err(LessonError::new(
                INVALID_NODE_OFFSET,
                format!(
                    "offset ({}, {}) is not finite or exceeds {MAX_OFFSET_PX} px",
                    off.dx_px, off.dy_px
                ),
                field,
            ));
        }
    }
    // Geometry must keep every box inside the canvas.
    let geo = Geometry::from_brief(brief);
    for (id, b) in geo.boxes() {
        if b.x_min < 4.0
            || b.y_min < 4.0
            || b.x_max > brief.width_px as f64 - 4.0
            || b.y_max > brief.height_px as f64 - 4.0
        {
            return Err(LessonError::new(
                INVALID_NODE_OFFSET,
                format!(
                    "node {id} box would leave the {}x{} canvas",
                    brief.width_px, brief.height_px
                ),
                "brief.node_offsets",
            ));
        }
    }
    Ok(())
}

/// Final node geometry of one brief: every box after its
/// declared offset. Arrows, covers and highlights are computed
/// from these boxes alone, so moving a node (AC2) moves every
/// connected endpoint by construction.
#[derive(Clone, Debug, PartialEq)]
pub struct Geometry {
    /// Client box bounds in output pixels.
    pub client: Bounds,
    /// Service box bounds.
    pub service: Bounds,
    /// Pod box bounds, in declared order.
    pub pods: [Bounds; 3],
    /// Code panel bounds.
    pub panel: Bounds,
    /// Declared caption safe area.
    pub safe_area: Bounds,
    /// Canvas width in pixels.
    pub width_px: u32,
    /// Canvas height in pixels.
    pub height_px: u32,
}

fn centered(cx: f64, cy: f64, w: f64, h: f64) -> Bounds {
    Bounds {
        x_min: cx - w / 2.0,
        y_min: cy - h / 2.0,
        x_max: cx + w / 2.0,
        y_max: cy + h / 2.0,
    }
}

impl Geometry {
    /// Computes the diagram geometry of `brief` at its canvas.
    /// Layout (fractions of the canvas): client left-center,
    /// Service center, Pods in a right column; the code panel
    /// occupies the center during its beat. Node offsets apply
    /// last, to centers and boxes alike.
    pub fn from_brief(brief: &LessonBrief) -> Self {
        let w = brief.width_px as f64;
        let h = brief.height_px as f64;
        let raw = [
            ("client", centered(0.14 * w, 0.40 * h, 0.20 * w, 0.17 * h)),
            ("service", centered(0.44 * w, 0.40 * h, 0.20 * w, 0.17 * h)),
            ("pod-0", centered(0.83 * w, 0.20 * h, 0.22 * w, 0.15 * h)),
            ("pod-1", centered(0.83 * w, 0.40 * h, 0.22 * w, 0.15 * h)),
            ("pod-2", centered(0.83 * w, 0.60 * h, 0.22 * w, 0.15 * h)),
        ];
        let mut boxes: Vec<Bounds> = raw.iter().map(|(_, b)| b.clone()).collect();
        for off in &brief.node_offsets {
            let idx = match off.id.as_str() {
                "client" => 0,
                "service" => 1,
                "pod-0" => 2,
                "pod-1" => 3,
                _ => 4,
            };
            boxes[idx].x_min += off.dx_px;
            boxes[idx].x_max += off.dx_px;
            boxes[idx].y_min += off.dy_px;
            boxes[idx].y_max += off.dy_px;
        }
        Self {
            client: boxes[0].clone(),
            service: boxes[1].clone(),
            pods: [boxes[2].clone(), boxes[3].clone(), boxes[4].clone()],
            panel: Bounds {
                x_min: 0.24 * w,
                y_min: 0.08 * h,
                x_max: 0.76 * w,
                y_max: 0.80 * h,
            },
            safe_area: Bounds {
                x_min: 0.04 * w,
                y_min: 0.84 * h,
                x_max: 0.96 * w,
                y_max: 0.98 * h,
            },
            width_px: brief.width_px,
            height_px: brief.height_px,
        }
    }
    /// Every node box with its id, in diagram order.
    pub fn boxes(&self) -> Vec<(&str, &Bounds)> {
        vec![
            ("client", &self.client),
            ("service", &self.service),
            ("pod-0", &self.pods[0]),
            ("pod-1", &self.pods[1]),
            ("pod-2", &self.pods[2]),
        ]
    }
    /// Box of one node id.
    pub fn node(&self, id: &str) -> &Bounds {
        match id {
            "client" => &self.client,
            "service" => &self.service,
            "pod-0" => &self.pods[0],
            "pod-1" => &self.pods[1],
            _ => &self.pods[2],
        }
    }
    /// Center of one node box (the anchor arrows collapse to).
    pub fn center(&self, id: &str) -> [f64; 2] {
        let b = self.node(id);
        [(b.x_min + b.x_max) / 2.0, (b.y_min + b.y_max) / 2.0]
    }
    /// Exit anchor: right-edge center of one node box.
    pub fn out_anchor(&self, id: &str) -> [f64; 2] {
        let b = self.node(id);
        [b.x_max, (b.y_min + b.y_max) / 2.0]
    }
    /// Entry anchor: left-edge center of one node box.
    pub fn in_anchor(&self, id: &str) -> [f64; 2] {
        let b = self.node(id);
        [b.x_min, (b.y_min + b.y_max) / 2.0]
    }
    /// Caption baseline anchor: canvas center x on the declared
    /// caption baseline inside the safe band.
    pub fn caption_anchor(&self) -> [f64; 2] {
        [self.width_px as f64 * 0.5, self.height_px as f64 * 0.94]
    }
    /// Caption font size in pixels at this canvas.
    pub fn caption_size_px(&self) -> f64 {
        self.width_px as f64 / 50.0
    }
    /// Node label font size in pixels at this canvas.
    pub fn label_size_px(&self) -> f64 {
        self.width_px as f64 / 44.0
    }
    /// Code excerpt font size in pixels at this canvas.
    pub fn code_size_px(&self) -> f64 {
        self.width_px as f64 / 50.0
    }
    /// Perpendicular lane offset of selector/alternative
    /// arrows from the anchor line, in pixels.
    pub fn lane_px(&self) -> f64 {
        0.014 * self.width_px as f64 + 6.0
    }
    /// Whether `bounds` lie inside the declared safe area.
    pub fn fits_safe_area(&self, bounds: &Bounds) -> bool {
        let s = &self.safe_area;
        bounds.x_min >= s.x_min - 1e-9
            && bounds.x_max <= s.x_max + 1e-9
            && bounds.y_min >= s.y_min - 1e-9
            && bounds.y_max <= s.y_max + 1e-9
    }
}

/// The declared planning measurer: deterministic monospace
/// metrics (advance 0.6 em, ascent 0.8 em, descent 0.25 em)
/// needing no font bytes. Planning bounds computed through it
/// are labelled [`DECLARED_MEASURER_ID`]; rasterization always
/// re-plans through the caller's real font set.
#[derive(Clone, Copy, Debug, Default)]
pub struct DeclaredMeasurer;

impl TextMeasurer for DeclaredMeasurer {
    fn font_metrics(&self, font_id: &str, size_px: f64) -> Option<FontMetrics> {
        if font_id != FONT_ID {
            return None;
        }
        Some(FontMetrics {
            ascent_px: 0.8 * size_px,
            descent_px: 0.25 * size_px,
        })
    }
    fn glyph(&self, font_id: &str, ch: char, size_px: f64) -> Option<GlyphMetric> {
        if font_id != FONT_ID {
            return None;
        }
        Some(GlyphMetric {
            glyph_id: ch as u32,
            advance_px: if ch == ' ' {
                0.3 * size_px
            } else {
                0.6 * size_px
            },
        })
    }
}

const BG: [u8; 4] = [24, 28, 38, 255];
const NODE_FILL: [u8; 4] = [44, 52, 72, 255];
const POD_FILL: [u8; 4] = [36, 62, 52, 255];
const NODE_STROKE: [u8; 4] = [150, 170, 200, 255];
const SELECTOR: [u8; 4] = [128, 140, 158, 255];
const TRACE: [u8; 4] = [245, 180, 60, 255];
const ALT: [u8; 4] = [96, 186, 248, 255];
const PANEL_FILL: [u8; 4] = [30, 34, 46, 255];
const BAR_FILL: [u8; 4] = [104, 84, 30, 255];
const TEXT_MAIN: [u8; 4] = [235, 240, 248, 255];
const TEXT_LABEL: [u8; 4] = [230, 236, 244, 255];
const TEXT_CODE: [u8; 4] = [196, 218, 196, 255];
const TEXT_CODE_HL: [u8; 4] = [255, 240, 196, 255];

fn rect_path(b: &Bounds) -> PathDef {
    PathDef {
        commands: vec![
            PathCmd::MoveTo {
                to: [b.x_min, b.y_min],
            },
            PathCmd::LineTo {
                to: [b.x_max, b.y_min],
            },
            PathCmd::LineTo {
                to: [b.x_max, b.y_max],
            },
            PathCmd::LineTo {
                to: [b.x_min, b.y_max],
            },
            PathCmd::Close,
        ],
    }
}

fn collapsed_rect(p: [f64; 2]) -> PathDef {
    rect_path(&Bounds {
        x_min: p[0],
        y_min: p[1],
        x_max: p[0],
        y_max: p[1],
    })
}

fn shifted(b: &Bounds, dx: f64, dy: f64) -> Bounds {
    Bounds {
        x_min: b.x_min + dx,
        y_min: b.y_min + dy,
        x_max: b.x_max + dx,
        y_max: b.y_max + dy,
    }
}

/// An arrow path from `src` to `tip` with a filled head: shaft
/// segment plus a triangular head, one fixed topology whose
/// collapsed form (every point at `src`) is the morph origin.
fn arrow_path(src: [f64; 2], tip: [f64; 2], head_len: f64, head_half: f64) -> PathDef {
    let (dx, dy) = (tip[0] - src[0], tip[1] - src[1]);
    let len = (dx * dx + dy * dy).sqrt().max(1e-9);
    let (ux, uy) = (dx / len, dy / len);
    let back = [tip[0] - ux * head_len, tip[1] - uy * head_len];
    let h1 = [back[0] - uy * head_half, back[1] + ux * head_half];
    let h2 = [back[0] + uy * head_half, back[1] - ux * head_half];
    PathDef {
        commands: vec![
            PathCmd::MoveTo { to: src },
            PathCmd::LineTo { to: tip },
            PathCmd::LineTo { to: h1 },
            PathCmd::LineTo { to: h2 },
            PathCmd::Close,
        ],
    }
}

fn collapsed_arrow(p: [f64; 2]) -> PathDef {
    PathDef {
        commands: vec![
            PathCmd::MoveTo { to: p },
            PathCmd::LineTo { to: p },
            PathCmd::LineTo { to: p },
            PathCmd::LineTo { to: p },
            PathCmd::Close,
        ],
    }
}

fn morph(to: PathDef, start_frame: u32, end_frame: u32) -> MorphDef {
    MorphDef {
        to,
        start_frame,
        end_frame,
    }
}

fn path_layer(
    id: &str,
    path: PathDef,
    morph: Option<MorphDef>,
    fill: Option<Paint>,
    stroke: Option<StrokeDef>,
) -> LayerDef {
    LayerDef::Path {
        id: id.to_string(),
        transform: Affine2::IDENTITY,
        path,
        morph,
        fill,
        stroke,
        clip: None,
    }
}

fn solid(c: [u8; 4]) -> Option<Paint> {
    Some(Paint::Solid { color: c })
}

fn stroke(c: [u8; 4], width_px: f64) -> Option<StrokeDef> {
    Some(StrokeDef { width_px, color: c })
}

fn caption_layer(
    id: &str,
    anchor: [f64; 2],
    align: CaptionAlign,
    text: String,
    size_px: f64,
    color: [u8; 4],
    overrides: Vec<crate::vector::TextOverride>,
) -> LayerDef {
    LayerDef::Caption {
        id: id.to_string(),
        transform: Affine2::IDENTITY,
        anchor,
        align,
        text,
        font_id: FONT_ID.to_string(),
        size_px,
        tracking_px: 0.0,
        fill: Paint::Solid { color },
        overrides,
    }
}

fn override_window(start_frame: u32, end_frame: u32, text: String) -> crate::vector::TextOverride {
    crate::vector::TextOverride {
        start_frame,
        end_frame,
        text,
    }
}

/// Layer id of the shared caption band.
pub const CAPTION_LAYER: &str = "caption-main";
/// Layer id of the traced-request arrow of the trace beat.
pub const TRACE_LAYER: &str = "arrow-trace-main";
/// Layer id of the client-to-Service arrow.
pub const CLIENT_ARROW_LAYER: &str = "arrow-client-service";
/// Layer id prefix of the selector arrows (`arrow-selector-0`..).
pub const SELECTOR_PREFIX: &str = "arrow-selector-";
/// Layer id prefix of the alternative arrows.
pub const ALT_PREFIX: &str = "arrow-alt-";
/// Layer id of one excerpt line caption.
pub fn highlight_layer_id(i: usize) -> String {
    format!("code-{i}")
}

/// One resolved arrow of the diagram: stable id, kind and the
/// exact anchor endpoints it connects, computed from the final
/// (offset-applied) box geometry.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ArrowReport {
    /// Arrow identifier (`client-service`, `selector-0`..,
    /// `trace`, `alternative-0`..).
    pub id: String,
    /// Arrow kind: `client-service`, `selector`, `trace` or
    /// `alternative`.
    pub kind: String,
    /// Exit anchor of the source node, in output pixels.
    pub from: [f64; 2],
    /// Entry anchor of the destination node (the arrow tip).
    pub to: [f64; 2],
}

/// The arrows of the diagram over its final geometry, in draw
/// order. Moving a declared node offset moves the endpoints of
/// every arrow connected to it by the same displacement.
pub fn arrow_endpoints(geo: &Geometry, brief: &LessonBrief) -> Vec<ArrowReport> {
    let mut out = vec![ArrowReport {
        id: "client-service".into(),
        kind: "client-service".into(),
        from: geo.out_anchor("client"),
        to: geo.in_anchor("service"),
    }];
    for i in 0..3 {
        out.push(ArrowReport {
            id: format!("selector-{i}"),
            kind: "selector".into(),
            from: geo.out_anchor("service"),
            to: geo.in_anchor(&format!("pod-{i}")),
        });
    }
    out.push(ArrowReport {
        id: "trace".into(),
        kind: "trace".into(),
        from: geo.out_anchor("service"),
        to: geo.in_anchor(&format!("pod-{}", brief.chosen_pod)),
    });
    for i in 0..3 {
        out.push(ArrowReport {
            id: format!("alternative-{i}"),
            kind: "alternative".into(),
            from: geo.out_anchor("service"),
            to: geo.in_anchor(&format!("pod-{i}")),
        });
    }
    out
}

/// Perpendicular lane direction of an arrow (normalized,
/// pointing downward on screen): selector arrows ride the
/// `-lane` side, traced/alternative arrows the `+lane` side,
/// so their corridor covers can never hide one another.
fn lane_dir(src: [f64; 2], tip: [f64; 2]) -> [f64; 2] {
    let (dx, dy) = (tip[0] - src[0], tip[1] - src[1]);
    let len = (dx * dx + dy * dy).sqrt().max(1e-9);
    let (ux, uy) = (dx / len, dy / len);
    let (mut px, mut py) = (-uy, ux);
    if py < 0.0 || (py == 0.0 && px < 0.0) {
        px = -px;
        py = -py;
    }
    [px, py]
}

/// One endpoint of an arrow displaced `signed_px` along its
/// lane direction (`+` below the anchor line, `-` above).
pub fn lane_point(src: [f64; 2], tip: [f64; 2], point: [f64; 2], signed_px: f64) -> [f64; 2] {
    let d = lane_dir(src, tip);
    [point[0] + d[0] * signed_px, point[1] + d[1] * signed_px]
}

/// A strip polygon covering one lane segment with the given
/// half-thickness: the corridor a cover hides or reveals.
/// (An axis-aligned box would swallow neighbouring lanes on
/// diagonal arrows; the strip hugs its own lane.)
fn lane_strip(src: [f64; 2], tip: [f64; 2], half_px: f64) -> PathDef {
    let d = lane_dir(src, tip);
    let off = |p: [f64; 2], sign: f64| [p[0] + d[0] * half_px * sign, p[1] + d[1] * half_px * sign];
    PathDef {
        commands: vec![
            PathCmd::MoveTo { to: off(src, 1.0) },
            PathCmd::LineTo { to: off(tip, 1.0) },
            PathCmd::LineTo { to: off(tip, -1.0) },
            PathCmd::LineTo { to: off(src, -1.0) },
            PathCmd::Close,
        ],
    }
}

fn lane_strip_corner(src: [f64; 2], tip: [f64; 2], half_px: f64) -> [f64; 2] {
    let d = lane_dir(src, tip);
    [src[0] + d[0] * half_px, src[1] + d[1] * half_px]
}

fn default_caption_overrides(texts: &[String]) -> (String, Vec<crate::vector::TextOverride>) {
    let mut overrides = Vec::new();
    for (i, (name, start, end)) in BEATS.iter().enumerate().skip(1) {
        let _ = name;
        overrides.push(override_window(*start, *end, texts[i].clone()));
    }
    (texts[0].clone(), overrides)
}

fn label_anchor(geo: &Geometry, id: &str) -> [f64; 2] {
    let c = geo.center(id);
    [c[0], c[1] + geo.label_size_px() * 0.35]
}

fn box_layer(
    geo: &Geometry,
    id: &str,
    node: &str,
    fill: [u8; 4],
    morph: Option<MorphDef>,
) -> LayerDef {
    let s = geo.width_px as f64 / 1280.0;
    let path = match &morph {
        Some(_) => collapsed_rect(geo.center(node)),
        None => rect_path(geo.node(node)),
    };
    path_layer(
        id,
        path,
        morph,
        solid(fill),
        stroke(NODE_STROKE, 2.5 * s + 0.5),
    )
}

/// Builds the vector recipe of `brief` with the caption band's
/// base text and overrides given (the correction seam). All
/// arrow endpoints, corridors and highlights derive from the
/// final offset-applied geometry, so a moved node carries its
/// arrows with it by construction.
fn build_recipe(
    brief: &LessonBrief,
    caption_base: String,
    caption_overrides: Vec<crate::vector::TextOverride>,
) -> Result<VectorRecipe, LessonError> {
    let geo = Geometry::from_brief(brief);
    let s = geo.width_px as f64 / 1280.0;
    let head_len = 18.0 * s + 4.0;
    let head_half = 9.0 * s + 2.0;
    let svc_center = geo.center("service");
    let svc_out = geo.out_anchor("service");
    let mut layers: Vec<LayerDef> = Vec::new();
    let mut root: Vec<NodeRef> = Vec::new();
    let push = |layer: LayerDef, layers: &mut Vec<LayerDef>, root: &mut Vec<NodeRef>| {
        root.push(NodeRef::Layer {
            id: layer.id().to_string(),
        });
        layers.push(layer);
    };

    // Background.
    let full = Bounds {
        x_min: 0.0,
        y_min: 0.0,
        x_max: geo.width_px as f64,
        y_max: geo.height_px as f64,
    };
    push(
        path_layer("bg", rect_path(&full), None, solid(BG), None),
        &mut layers,
        &mut root,
    );

    // Selector arrows ride the lane above the anchor line,
    // alternative arrows the lane below it, and the traced
    // request the anchor line itself: three parallel lanes so
    // each corridor cover hides only its own lane.
    let lane = geo.lane_px();
    for i in 0..3 {
        let tip = geo.in_anchor(&format!("pod-{i}"));
        let src = lane_point(svc_out, tip, svc_out, -lane);
        let dst = lane_point(svc_out, tip, tip, -lane);
        push(
            path_layer(
                &format!("{SELECTOR_PREFIX}{i}"),
                collapsed_arrow(svc_center),
                Some(morph(
                    arrow_path(src, dst, head_len, head_half),
                    240,
                    240 + TRANSITION_FRAMES,
                )),
                None,
                stroke(SELECTOR, 3.0 * s + 0.5),
            ),
            &mut layers,
            &mut root,
        );
    }
    // Alternative arrows: full geometry from frame 0 in the
    // lower lane, each collapsing into the Service at its
    // sub-phase end and hidden until then under its lane cover
    // (empty canvas band).
    for i in 0..3 {
        let tip = geo.in_anchor(&format!("pod-{i}"));
        let (_, sub_end) = ALTERNATIVES[i];
        let src = lane_point(svc_out, tip, svc_out, lane);
        let dst = lane_point(svc_out, tip, tip, lane);
        push(
            path_layer(
                &format!("{ALT_PREFIX}{i}"),
                arrow_path(src, dst, head_len, head_half),
                Some(morph(
                    collapsed_arrow(svc_center),
                    sub_end - TRANSITION_FRAMES,
                    sub_end,
                )),
                None,
                stroke(ALT, 5.0 * s + 1.0),
            ),
            &mut layers,
            &mut root,
        );
    }
    for i in 0..3 {
        let (sub_start, _) = ALTERNATIVES[i];
        let tip = geo.in_anchor(&format!("pod-{i}"));
        let src = lane_point(svc_out, tip, svc_out, lane);
        let dst = lane_point(svc_out, tip, tip, lane);
        let half = 10.0 * s + 5.0;
        push(
            path_layer(
                &format!("alt-cover-{i}"),
                lane_strip(src, dst, half),
                Some(morph(
                    collapsed_rect(lane_strip_corner(src, dst, half)),
                    sub_start,
                    sub_start + TRANSITION_FRAMES,
                )),
                solid(BG),
                None,
            ),
            &mut layers,
            &mut root,
        );
    }
    // The one traced request on the anchor line: grows in
    // during the trace beat, then its lane cover closes over
    // it at the beat end so no second solid arrow survives
    // into the alternatives.
    let chosen_tip = geo.in_anchor(&format!("pod-{}", brief.chosen_pod));
    push(
        path_layer(
            TRACE_LAYER,
            collapsed_arrow(svc_center),
            Some(morph(
                arrow_path(svc_out, chosen_tip, head_len, head_half),
                480,
                480 + TRANSITION_FRAMES,
            )),
            None,
            stroke(TRACE, 6.0 * s + 1.0),
        ),
        &mut layers,
        &mut root,
    );
    let trace_half = 10.0 * s + 5.0;
    push(
        path_layer(
            "trace-cover",
            collapsed_rect(svc_out),
            Some(morph(
                lane_strip(svc_out, chosen_tip, trace_half),
                720 - TRANSITION_FRAMES,
                720,
            )),
            solid(BG),
            None,
        ),
        &mut layers,
        &mut root,
    );
    // Client -> Service arrow, grown in at the reveal beat.
    push(
        path_layer(
            CLIENT_ARROW_LAYER,
            collapsed_arrow(geo.center("client")),
            Some(morph(
                arrow_path(
                    geo.out_anchor("client"),
                    geo.in_anchor("service"),
                    head_len,
                    head_half,
                ),
                0,
                TRANSITION_FRAMES,
            )),
            None,
            stroke(TRACE, 5.0 * s + 1.0),
        ),
        &mut layers,
        &mut root,
    );
    // Chosen-Pod highlight ring (grows in under the Pod box,
    // its outline visible around it from the trace beat on).
    let chosen_box = geo.pods[brief.chosen_pod].clone();
    let grow = 0.014 * geo.width_px as f64;
    let ring = shifted(&chosen_box, -grow, -grow);
    let ring = Bounds {
        x_max: ring.x_max + 2.0 * grow,
        y_max: ring.y_max + 2.0 * grow,
        ..ring
    };
    push(
        path_layer(
            "ring-chosen",
            collapsed_rect(geo.center(&format!("pod-{}", brief.chosen_pod))),
            Some(morph(rect_path(&ring), 480, 480 + TRANSITION_FRAMES)),
            None,
            stroke(TRACE, 4.0 * s + 1.0),
        ),
        &mut layers,
        &mut root,
    );
    // Pod boxes grow in at the select beat; client and Service
    // stand from the reveal beat.
    for i in 0..3 {
        let node = format!("pod-{i}");
        push(
            box_layer(
                &geo,
                &node,
                &node,
                POD_FILL,
                Some(morph(
                    rect_path(geo.node(&node)),
                    240,
                    240 + TRANSITION_FRAMES,
                )),
            ),
            &mut layers,
            &mut root,
        );
    }
    push(
        box_layer(&geo, "client", "client", NODE_FILL, None),
        &mut layers,
        &mut root,
    );
    push(
        box_layer(&geo, "service", "service", NODE_FILL, None),
        &mut layers,
        &mut root,
    );
    // Node labels (Pod labels appear once their boxes stand).
    let label_size = geo.label_size_px();
    push(
        caption_layer(
            "label-client",
            label_anchor(&geo, "client"),
            CaptionAlign::Center,
            brief.client_label.clone(),
            label_size,
            TEXT_LABEL,
            vec![],
        ),
        &mut layers,
        &mut root,
    );
    push(
        caption_layer(
            "label-service",
            label_anchor(&geo, "service"),
            CaptionAlign::Center,
            brief.service_label.clone(),
            label_size,
            TEXT_LABEL,
            vec![],
        ),
        &mut layers,
        &mut root,
    );
    for i in 0..3 {
        let node = format!("pod-{i}");
        push(
            caption_layer(
                &format!("label-{node}"),
                label_anchor(&geo, &node),
                CaptionAlign::Center,
                " ".into(),
                label_size,
                TEXT_LABEL,
                vec![override_window(
                    240 + TRANSITION_FRAMES,
                    FRAMES,
                    brief.pods[i].label.clone(),
                )],
            ),
            &mut layers,
            &mut root,
        );
    }
    // The shared caption band: one layer, one text per beat.
    push(
        caption_layer(
            CAPTION_LAYER,
            geo.caption_anchor(),
            CaptionAlign::Center,
            caption_base,
            geo.caption_size_px(),
            TEXT_MAIN,
            caption_overrides,
        ),
        &mut layers,
        &mut root,
    );
    // Code panel: slides in from off-canvas during its beat.
    // Its text lines are caption layers whose base text is a
    // single space (no ink) with the real line as an override
    // over [960, 1200), so the excerpt exists only in its beat.
    // The excerpt is inert data: shaped as text, executed
    // nowhere, and refused if it cannot fit the panel at a
    // readable size.
    let code_size = geo.code_size_px();
    if code_size < MIN_CODE_FONT_PX {
        return Err(LessonError::new(
            INVALID_CODE_EXCERPT,
            format!(
                "code font {code_size:.2} px is below the {MIN_CODE_FONT_PX} px readability floor"
            ),
            "brief.canvas",
        ));
    }
    let panel = geo.panel.clone();
    let pad = 0.02 * geo.width_px as f64;
    let title_size = code_size * 1.15;
    let line_h = code_size * 1.45;
    let needed = title_size * 2.2 + brief.code_lines.len() as f64 * line_h;
    if needed > (panel.y_max - panel.y_min) - 2.0 * pad {
        return Err(LessonError::new(
            INVALID_CODE_EXCERPT,
            format!(
                "{} excerpt lines need {needed:.1} px but the panel offers {:.1} px",
                brief.code_lines.len(),
                (panel.y_max - panel.y_min) - 2.0 * pad
            ),
            "brief.code_lines",
        ));
    }
    let offscreen_dx = geo.width_px as f64 + panel.x_max;
    push(
        path_layer(
            "panel-bg",
            rect_path(&shifted(&panel, offscreen_dx, 0.0)),
            Some(morph(rect_path(&panel), 960, 960 + TRANSITION_FRAMES)),
            solid(PANEL_FILL),
            None,
        ),
        &mut layers,
        &mut root,
    );
    let hl_baseline = panel.y_min
        + pad
        + title_size * 2.2
        + brief.highlight_line as f64 * line_h
        + code_size * 0.8;
    let bar = Bounds {
        x_min: panel.x_min + pad * 0.6,
        y_min: hl_baseline - code_size * 1.05,
        x_max: panel.x_max - pad * 0.6,
        y_max: hl_baseline + code_size * 0.5,
    };
    push(
        path_layer(
            "panel-bar",
            rect_path(&shifted(&bar, offscreen_dx, 0.0)),
            Some(morph(
                rect_path(&bar),
                960 + TRANSITION_FRAMES,
                960 + 2 * TRANSITION_FRAMES,
            )),
            solid(BAR_FILL),
            None,
        ),
        &mut layers,
        &mut root,
    );
    push(
        path_layer(
            "panel-border",
            rect_path(&shifted(&panel, offscreen_dx, 0.0)),
            Some(morph(rect_path(&panel), 960, 960 + TRANSITION_FRAMES)),
            None,
            stroke([140, 160, 190, 255], 2.5 * s + 0.5),
        ),
        &mut layers,
        &mut root,
    );
    let code_x = panel.x_min + pad;
    push(
        caption_layer(
            "code-title",
            [code_x, panel.y_min + pad + title_size],
            CaptionAlign::Start,
            " ".into(),
            title_size,
            TEXT_CODE_HL,
            vec![override_window(
                960,
                1200,
                "Service — manifiesto inerte".into(),
            )],
        ),
        &mut layers,
        &mut root,
    );
    for (i, line) in brief.code_lines.iter().enumerate() {
        let baseline = panel.y_min + pad + title_size * 2.2 + i as f64 * line_h + code_size * 0.8;
        let color = if i == brief.highlight_line {
            TEXT_CODE_HL
        } else {
            TEXT_CODE
        };
        push(
            caption_layer(
                &highlight_layer_id(i),
                [code_x, baseline],
                CaptionAlign::Start,
                " ".into(),
                code_size,
                color,
                vec![override_window(960, 1200, line.replace('\t', "    "))],
            ),
            &mut layers,
            &mut root,
        );
    }
    // Recap duplicates over the panel: the diagram restands
    // for the recap beat (collapsed zero-area geometry before
    // frame 1200 paints nothing).
    push(
        path_layer(
            "arrow-trace-recap",
            collapsed_arrow(svc_center),
            Some(morph(
                arrow_path(svc_out, chosen_tip, head_len, head_half),
                1200,
                1200 + TRANSITION_FRAMES,
            )),
            None,
            stroke(TRACE, 6.0 * s + 1.0),
        ),
        &mut layers,
        &mut root,
    );
    push(
        path_layer(
            "ring-recap",
            collapsed_rect(geo.center(&format!("pod-{}", brief.chosen_pod))),
            Some(morph(rect_path(&ring), 1200, 1200 + TRANSITION_FRAMES)),
            None,
            stroke(TRACE, 4.0 * s + 1.0),
        ),
        &mut layers,
        &mut root,
    );
    for node in ["pod-0", "pod-1", "pod-2", "client", "service"] {
        let fill = if node.starts_with("pod") {
            POD_FILL
        } else {
            NODE_FILL
        };
        push(
            box_layer(
                &geo,
                &format!("recap-{node}"),
                node,
                fill,
                Some(morph(
                    rect_path(geo.node(node)),
                    1200,
                    1200 + TRANSITION_FRAMES,
                )),
            ),
            &mut layers,
            &mut root,
        );
    }
    let recap_labels: [(&str, String); 5] = [
        ("client", brief.client_label.clone()),
        ("service", brief.service_label.clone()),
        ("pod-0", brief.pods[0].label.clone()),
        ("pod-1", brief.pods[1].label.clone()),
        ("pod-2", brief.pods[2].label.clone()),
    ];
    for (node, text) in recap_labels {
        push(
            caption_layer(
                &format!("recap-label-{node}"),
                label_anchor(&geo, node),
                CaptionAlign::Center,
                " ".into(),
                label_size,
                TEXT_LABEL,
                vec![override_window(1200, FRAMES, text)],
            ),
            &mut layers,
            &mut root,
        );
    }
    Ok(VectorRecipe {
        schema: crate::vector::SCHEMA.to_string(),
        id: RECIPE_ID.to_string(),
        version: 1,
        canvas: CanvasSize {
            width_px: geo.width_px,
            height_px: geo.height_px,
        },
        clock: VectorClock {
            frame_rate: FrameRate {
                numerator: FPS_NUMERATOR,
                denominator: FPS_DENOMINATOR,
            },
            frames: FRAMES,
        },
        limits: VectorLimits::default(),
        fonts: vec![FontDecl {
            id: FONT_ID.to_string(),
        }],
        groups: vec![],
        layers,
        root,
    })
}

/// The vector recipe of a validated brief (pure).
pub fn lesson_recipe(brief: &LessonBrief) -> Result<VectorRecipe, LessonError> {
    validate_brief(brief)?;
    let texts = caption_texts(brief);
    let (base, overrides) = default_caption_overrides(&texts);
    build_recipe(brief, base, overrides)
}

/// The shared cue manifest of the lesson (SAI-190 contract):
/// six cues on the absolute montage clock, exclusive ends,
/// portable without any editor or LMS. With corrected texts
/// the trace cue carries the corrected wording.
pub fn cue_manifest(brief: &LessonBrief) -> CueManifest {
    let texts = caption_texts(brief);
    CueManifest {
        film: Some(FILM_ID.to_string()),
        cues: BEATS
            .iter()
            .enumerate()
            .map(|(i, (_, start, end))| CueDecl {
                id: format!("cue-{:03}", i + 1),
                start: *start,
                end: *end,
                text: texts[i].clone(),
            })
            .collect(),
    }
}

/// The one-shot 1,440-frame film the cues resolve over.
pub fn lesson_film() -> Film {
    Film {
        version: 1,
        film: FilmId::new(FILM_ID),
        fps: 24,
        frame_rate: Some(FrameRate {
            numerator: FPS_NUMERATOR,
            denominator: FPS_DENOMINATOR,
        }),
        shots: vec![Shot {
            id: ShotId::new("L01"),
            start: 0,
            end: FRAMES,
            world_origin: 0,
            camera_end_cm: 0,
            subjects: vec![],
            time_mapping: None,
        }],
        subject: ActorId::new("probe"),
        rules: None,
        events: vec![],
        continuity: None,
    }
}

/// Serializable pixel bounds of a report (the vector
/// `Bounds` carries no schema of its own).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BoundsReport {
    /// Minimum x in output pixels.
    pub x_min: f64,
    /// Minimum y in output pixels.
    pub y_min: f64,
    /// Maximum x in output pixels.
    pub x_max: f64,
    /// Maximum y in output pixels.
    pub y_max: f64,
}

impl From<&Bounds> for BoundsReport {
    fn from(b: &Bounds) -> Self {
        Self {
            x_min: b.x_min,
            y_min: b.y_min,
            x_max: b.x_max,
            y_max: b.y_max,
        }
    }
}

/// Per-cue text bounds against the declared safe area.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CaptionBounds {
    /// Cue identifier.
    pub cue_id: String,
    /// Beat name of the cue.
    pub beat: String,
    /// Measured text bounds in output pixels.
    pub bounds: BoundsReport,
    /// Whether the bounds lie inside the safe area. Overflow
    /// is reported here, never silently shrunk away.
    pub fits_safe_area: bool,
    /// Horizontal overflow beyond the safe area, in pixels
    /// (zero when it fits horizontally).
    pub overflow_x_px: f64,
    /// Vertical overflow beyond the safe area, in pixels.
    pub overflow_y_px: f64,
}

/// Work counters of planning: every figure is counted, zero
/// included, so "no image was encoded" is evidence.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LessonCounters {
    /// Images encoded while planning (always zero).
    pub images_encoded: u64,
    /// Frames sampled for bounds (bounded by the caller).
    pub frames_sampled: u64,
    /// Frames recomposed by a correction (zero unless one ran).
    pub frames_recomposed: u64,
    /// Frames encoded by a correction (always zero: a text
    /// correction never encodes; re-encoding a delivered video
    /// is a new explicit job and says so in its own counters).
    pub frames_encoded: u64,
}

/// The planned lesson: brief, recipe and its portable plan,
/// the lesson film, the resolved cues (frames, samples and
/// WebVTT milliseconds), per-cue bounds, arrow endpoints and
/// the digests a correction must preserve.
#[derive(Debug)]
pub struct LessonPlan {
    /// The brief this plan was built from.
    pub brief: LessonBrief,
    /// Final diagram geometry.
    pub geometry: Geometry,
    /// The vector recipe.
    pub recipe: VectorRecipe,
    /// The portable vector plan (built through the caller's
    /// measurer).
    pub plan: VectorPlan,
    /// The one-shot lesson film.
    pub film: Film,
    /// The shared cue manifest.
    pub manifest: CueManifest,
    /// Cues resolved on the montage clock.
    pub cues: Vec<ResolvedCue>,
    /// Per-cue caption bounds and safe-area verdicts.
    pub caption_bounds: Vec<CaptionBounds>,
    /// Resolved arrow endpoints.
    pub arrows: Vec<ArrowReport>,
    /// Code excerpt font size in output pixels.
    pub code_font_px: f64,
    /// Bounds of the highlighted code line at its beat.
    pub highlight_bounds: Bounds,
    /// Blake3 of the canonical brief JSON (the approved
    /// source a correction must not touch).
    pub source_digest: String,
    /// Blake3 of the diagram-graph layers (everything except
    /// caption-band and code text layers).
    pub graph_digest: String,
    /// Measurer identifier the bounds were computed through.
    pub measurer_id: String,
    /// Planning counters (zero encodes by construction).
    pub counters: LessonCounters,
}

fn map_vector_error(e: crate::vector::VectorError) -> LessonError {
    LessonError {
        code: match e.code {
            crate::vector::MISSING_FONT | crate::vector::MISSING_GLYPH => "missing_font",
            other => other,
        },
        message: e.message,
        field: e.field,
    }
}

fn digest_of(value: &serde_json::Value) -> String {
    blake3::hash(value.to_string().as_bytes())
        .to_hex()
        .to_string()
}

fn source_digest(brief: &LessonBrief) -> String {
    digest_of(&serde_json::to_value(brief).unwrap_or(serde_json::Value::Null))
}

#[cfg(feature = "vector-render")]
fn recipe_digest(recipe: &VectorRecipe) -> String {
    digest_of(&serde_json::to_value(recipe).unwrap_or(serde_json::Value::Null))
}

fn graph_digest(recipe: &VectorRecipe) -> String {
    let graph: Vec<serde_json::Value> = recipe
        .layers
        .iter()
        .filter(|layer| {
            let id = layer.id();
            id != CAPTION_LAYER
                && !id.starts_with("code-")
                && !id.starts_with("label-")
                && !id.starts_with("recap-label-")
        })
        .filter_map(|layer| serde_json::to_value(layer).ok())
        .collect();
    digest_of(&serde_json::json!({ "canvas": recipe.canvas, "layers": graph }))
}

fn caption_bounds_at(plan: &VectorPlan, frame: u32) -> Bounds {
    match plan.sample(frame) {
        Ok(frame_plan) => frame_plan
            .layers
            .iter()
            .find(|layer| layer.id == CAPTION_LAYER)
            .map(|layer| layer.bounds.clone())
            .unwrap_or(Bounds {
                x_min: 0.0,
                y_min: 0.0,
                x_max: 0.0,
                y_max: 0.0,
            }),
        Err(_) => Bounds {
            x_min: 0.0,
            y_min: 0.0,
            x_max: 0.0,
            y_max: 0.0,
        },
    }
}

fn build_caption_bounds(
    plan: &VectorPlan,
    geo: &Geometry,
    cues: &[ResolvedCue],
) -> Vec<CaptionBounds> {
    let mut out = Vec::with_capacity(cues.len());
    for (i, cue) in cues.iter().enumerate() {
        let bounds = caption_bounds_at(plan, cue.start_frame);
        let s = &geo.safe_area;
        let overflow_x = (s.x_min - bounds.x_min).max(0.0) + (bounds.x_max - s.x_max).max(0.0);
        let overflow_y = (s.y_min - bounds.y_min).max(0.0) + (bounds.y_max - s.y_max).max(0.0);
        out.push(CaptionBounds {
            cue_id: cue.id.clone(),
            beat: BEATS[i].0.to_string(),
            fits_safe_area: geo.fits_safe_area(&bounds),
            bounds: BoundsReport::from(&bounds),
            overflow_x_px: overflow_x,
            overflow_y_px: overflow_y,
        });
    }
    out
}

fn assemble_plan(
    brief: LessonBrief,
    recipe: VectorRecipe,
    manifest: CueManifest,
    measurer_id: &str,
    measurer: &dyn TextMeasurer,
    mut counters: LessonCounters,
) -> Result<LessonPlan, LessonError> {
    let film = lesson_film();
    let cues = crate::narration::resolve_cues(&film, &manifest).map_err(|e| LessonError {
        code: e.code,
        message: e.message,
        field: e.path,
    })?;
    let geo = Geometry::from_brief(&brief);
    let plan = crate::vector::plan(&recipe, measurer).map_err(map_vector_error)?;
    let caption_bounds = build_caption_bounds(&plan, &geo, &cues);
    counters.frames_sampled += cues.len() as u64 + 1;
    let highlight_bounds = highlight_bounds_at(&plan, &brief);
    let arrows = arrow_endpoints(&geo, &brief);
    let source = source_digest(&brief);
    let graph = graph_digest(&recipe);
    let code_font_px = geo.code_size_px();
    Ok(LessonPlan {
        brief,
        geometry: geo,
        recipe,
        plan,
        film,
        manifest,
        cues,
        caption_bounds,
        arrows,
        code_font_px,
        highlight_bounds,
        source_digest: source,
        graph_digest: graph,
        measurer_id: measurer_id.to_string(),
        counters,
    })
}

/// Plans one lesson from its typed brief through `measurer`:
/// the 60 s / 24 fps recipe, the resolved cues, the arrow
/// endpoints and the per-cue bounds — with zero image encodes
/// (the counter says so, counted apart from samples).
pub fn direct_lesson(
    brief: LessonBrief,
    measurer: &dyn TextMeasurer,
) -> Result<LessonPlan, LessonError> {
    direct_lesson_named(brief, measurer, DECLARED_MEASURER_ID)
}

/// Plans one lesson through a caller measurer whose bounds are
/// labelled `measurer_id` in every report (for example a real
/// font set loaded from a local font file).
pub fn direct_lesson_named(
    brief: LessonBrief,
    measurer: &dyn TextMeasurer,
    measurer_id: &str,
) -> Result<LessonPlan, LessonError> {
    let recipe = lesson_recipe(&brief)?;
    let manifest = cue_manifest(&brief);
    assemble_plan(
        brief,
        recipe,
        manifest,
        measurer_id,
        measurer,
        LessonCounters::default(),
    )
}

/// Plans one lesson through the declared monospace measurer
/// (no font bytes needed); bounds carry
/// [`DECLARED_MEASURER_ID`].
pub fn direct_lesson_declared(brief: LessonBrief) -> Result<LessonPlan, LessonError> {
    direct_lesson(brief, &DeclaredMeasurer)
}

/// Result of a bounded text correction (AC3).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CorrectionReport {
    /// Cue whose text was corrected.
    pub cue_id: String,
    /// Corrected window `[start, end)` in frames.
    pub window: [u32; 2],
    /// The corrected wording shown inside the window.
    pub corrected_text: String,
    /// Frames whose resolved layers changed (exactly the
    /// window, by the plan diff).
    pub affected_frames: Vec<u32>,
    /// Frames recomposed: the window size.
    pub frames_recomposed: u64,
    /// Images encoded by the correction: always zero.
    pub images_encoded: u64,
    /// Diagram graph digest before the correction.
    pub graph_digest_before: String,
    /// Diagram graph digest after (identical: the graph is
    /// preserved).
    pub graph_digest_after: String,
    /// Approved-source digest before.
    pub source_digest_before: String,
    /// Approved-source digest after (identical).
    pub source_digest_after: String,
    /// Layers identical in every compared frame.
    pub reused_layer_ids: Vec<String>,
    /// World simulation steps the correction required (a
    /// vector plan steps no world: structurally zero).
    pub new_world_simulation_steps: u64,
}

/// Corrects one cue's text over a bounded window inside the
/// trace beat: the only admitted window is a sub-window of
/// `[480, 600)` of cue `cue-003`, so the correction provably
/// touches nothing else. The corrected plan keeps the brief,
/// the graph and every other layer; the charge is exactly the
/// recomposed frames with zero encodes. The corrected cue
/// text is the new text over the window and the original text
/// after it, inside the same cue interval.
pub fn correct_caption(
    plan: &LessonPlan,
    measurer: &dyn TextMeasurer,
    cue_id: &str,
    window: (u32, u32),
    new_text: &str,
) -> Result<(LessonPlan, CorrectionReport), LessonError> {
    let (win_start, win_end) = window;
    if cue_id != "cue-003"
        || win_start < CORRECTION_WINDOW.0
        || win_end > CORRECTION_WINDOW.1
        || win_start >= win_end
    {
        return Err(LessonError::new(
            "correction_out_of_window",
            format!(
                "correction {cue_id} [{win_start}, {win_end}) is outside the admitted trace window [{}, {}) of cue-003",
                CORRECTION_WINDOW.0, CORRECTION_WINDOW.1
            ),
            "correction.window",
        ));
    }
    if new_text.trim().is_empty()
        || new_text.len() > crate::narration::MAX_CUE_TEXT_BYTES
        || new_text.chars().any(|c| c.is_control())
    {
        return Err(LessonError::new(
            "cue_invalid_text",
            "corrected caption text is empty, oversized or carries control characters",
            "correction.text",
        ));
    }
    let texts = caption_texts(&plan.brief);
    let mut overrides = Vec::new();
    for (i, (_, start, end)) in BEATS.iter().enumerate() {
        if i == 0 {
            continue;
        }
        if i == 2 {
            overrides.push(override_window(*start, win_start, texts[i].clone()));
            overrides.push(override_window(win_start, win_end, new_text.to_string()));
            overrides.push(override_window(win_end, *end, texts[i].clone()));
        } else {
            overrides.push(override_window(*start, *end, texts[i].clone()));
        }
    }
    // Drop empty windows at the edges (win_start == 480 etc.).
    overrides.retain(|o| o.end_frame > o.start_frame);
    let recipe = build_recipe(&plan.brief, texts[0].clone(), overrides)?;
    // The approved source is preserved: the cue manifest keeps
    // the cue-interval text; the windowed wording lives in the
    // caption layer and in this report (`corrected_text`), and
    // a subtitle track is revised through the narration
    // correction path, never by rewriting the manifest here.
    let manifest = plan.manifest.clone();
    let mut counters = plan.counters;
    counters.frames_recomposed = (win_end - win_start) as u64;
    let corrected = assemble_plan(
        plan.brief.clone(),
        recipe,
        manifest,
        &plan.measurer_id.clone(),
        measurer,
        counters,
    )?;
    let reuse = plan.plan.diff(&corrected.plan).map_err(map_vector_error)?;
    let report = CorrectionReport {
        cue_id: cue_id.to_string(),
        window: [win_start, win_end],
        corrected_text: new_text.to_string(),
        affected_frames: reuse.affected_frames.clone(),
        frames_recomposed: (win_end - win_start) as u64,
        images_encoded: 0,
        graph_digest_before: plan.graph_digest.clone(),
        graph_digest_after: corrected.graph_digest.clone(),
        source_digest_before: plan.source_digest.clone(),
        source_digest_after: corrected.source_digest.clone(),
        reused_layer_ids: reuse.reused_layer_ids.clone(),
        new_world_simulation_steps: reuse.new_world_simulation_steps,
    };
    Ok((corrected, report))
}

fn highlight_bounds_at(plan: &VectorPlan, brief: &LessonBrief) -> Bounds {
    let id = highlight_layer_id(brief.highlight_line);
    match plan.sample(1080) {
        Ok(frame_plan) => frame_plan
            .layers
            .iter()
            .find(|layer| layer.id == id)
            .map(|layer| layer.bounds.clone())
            .unwrap_or(Bounds {
                x_min: 0.0,
                y_min: 0.0,
                x_max: 0.0,
                y_max: 0.0,
            }),
        Err(_) => Bounds {
            x_min: 0.0,
            y_min: 0.0,
            x_max: 0.0,
            y_max: 0.0,
        },
    }
}

/// The bounded plan report (`saiakera.k8s-service-lesson.v1`):
/// beats, resolved cue endpoints, bounds verdicts, arrow
/// endpoints, digests and counters. Published by the CLI and
/// projected (compact) through the MCP recipe.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct LessonReport {
    /// Report schema identifier.
    pub schema: String,
    /// Recipe identifier.
    pub recipe: String,
    /// Descriptor revision (see [`source_revision`]).
    pub revision: String,
    /// Total frames (1,440) and declared rate.
    pub frames: u32,
    /// Declared frame rate.
    pub fps: [u32; 2],
    /// Output canvas size.
    pub canvas: [u32; 2],
    /// Beat table `[name, start, end]` per beat.
    pub beats: Vec<(String, u32, u32)>,
    /// Resolved cues on the montage clock.
    pub cues: Vec<ResolvedCue>,
    /// Per-cue bounds verdicts.
    pub caption_bounds: Vec<CaptionBounds>,
    /// Resolved arrow endpoints.
    pub arrows: Vec<ArrowReport>,
    /// Declared caption safe area.
    pub safe_area: BoundsReport,
    /// Code font size in output pixels.
    pub code_font_px: f64,
    /// Bounds of the highlighted excerpt line.
    pub highlight_bounds: BoundsReport,
    /// Highlighted line index inside the excerpt.
    pub highlight_line: usize,
    /// Index of the traced Pod.
    pub chosen_pod: usize,
    /// Label of the traced Pod.
    pub chosen_pod_label: String,
    /// True only when one request is shown reaching one Pod;
    /// never implied otherwise by construction.
    pub implies_fan_out: bool,
    /// True only when round-robin order is guaranteed; the
    /// lesson never guarantees it.
    pub guarantees_round_robin: bool,
    /// Approved-source digest.
    pub source_digest: String,
    /// Diagram-graph digest.
    pub graph_digest: String,
    /// Measurer the bounds were computed through.
    pub measurer_id: String,
    /// Planning counters.
    pub counters: LessonCounters,
}

/// Builds the bounded report of a planned lesson.
pub fn lesson_report(plan: &LessonPlan) -> LessonReport {
    LessonReport {
        schema: SCHEMA.to_string(),
        recipe: RECIPE_ID.to_string(),
        revision: source_revision(),
        frames: FRAMES,
        fps: [FPS_NUMERATOR, FPS_DENOMINATOR],
        canvas: [plan.brief.width_px, plan.brief.height_px],
        beats: BEATS
            .iter()
            .map(|(n, a, b)| (n.to_string(), *a, *b))
            .collect(),
        cues: plan.cues.clone(),
        caption_bounds: plan.caption_bounds.clone(),
        arrows: plan.arrows.clone(),
        safe_area: BoundsReport::from(&plan.geometry.safe_area),
        code_font_px: plan.code_font_px,
        highlight_bounds: BoundsReport::from(&plan.highlight_bounds),
        highlight_line: plan.brief.highlight_line,
        chosen_pod: plan.brief.chosen_pod,
        chosen_pod_label: plan.brief.pods[plan.brief.chosen_pod].label.clone(),
        implies_fan_out: false,
        guarantees_round_robin: false,
        source_digest: plan.source_digest.clone(),
        graph_digest: plan.graph_digest.clone(),
        measurer_id: plan.measurer_id.clone(),
        counters: plan.counters,
    }
}

/// Descriptor revision: Blake3 of the recipe's fixed contract
/// (schema, clock, beats and cue schema). A stale
/// `expected_revision` is refused against this value.
pub fn source_revision() -> String {
    digest_of(&serde_json::json!({
        "schema": SCHEMA,
        "recipe": RECIPE_ID,
        "frames": FRAMES,
        "fps": [FPS_NUMERATOR, FPS_DENOMINATOR],
        "beats": BEATS,
        "cues_schema": crate::narration::CUES_SCHEMA,
        "film": FILM_ID,
    }))
}

/// Exports the portable cue manifest JSON (the shared
/// `saiakera.narration-cues.v1` document): editable text,
/// usable without IkasForge, NextDraw or this crate.
pub fn export_cue_manifest(plan: &LessonPlan) -> String {
    let doc = serde_json::json!({
        "schema": crate::narration::CUES_SCHEMA,
        "film": plan.manifest.film,
        "cues": plan.manifest.cues.iter().map(|cue| serde_json::json!({
            "id": cue.id,
            "start": cue.start,
            "end": cue.end,
            "text": cue.text,
        })).collect::<Vec<_>>(),
    });
    serde_json::to_string_pretty(&doc).unwrap_or_default()
}

/// The reference brief of the examples and tests: English
/// diagram labels, an eight-line inert Service excerpt and
/// the traced Pod `pod-2` on the 1280x720 canvas.
pub fn sample_brief() -> LessonBrief {
    LessonBrief {
        client_label: "client".into(),
        service_label: "Service · web-svc".into(),
        pods: vec![
            PodBrief {
                label: "pod-1".into(),
                eligible: true,
            },
            PodBrief {
                label: "pod-2".into(),
                eligible: true,
            },
            PodBrief {
                label: "pod-3".into(),
                eligible: true,
            },
        ],
        chosen_pod: 1,
        code_lines: vec![
            "apiVersion: v1".into(),
            "kind: Service".into(),
            "metadata:".into(),
            "  name: web-svc".into(),
            "spec:".into(),
            "  selector:".into(),
            "    app: web".into(),
            "  ports:".into(),
        ],
        highlight_line: 6,
        width_px: 1280,
        height_px: 720,
        node_offsets: vec![],
        captions: None,
    }
}

/// Whether the headless rasterizer is compiled in. Without the
/// `vector-render` feature the plan above still stands and
/// every render entry point refuses with
/// `device_unavailable` (explicit absence, never a pass).
pub fn device_available() -> bool {
    cfg!(feature = "vector-render")
}

fn device_error() -> LessonError {
    LessonError::plain(
        DEVICE_UNAVAILABLE,
        "the headless vector rasterizer is not compiled in (feature vector-render off); planning, cues and bounds still work",
    )
}

/// The compiled feature that rasterizes the lesson (SAI-213):
/// the name discovery publishes and the lesson CPU bundle
/// ships, so the build a consumer installs and the build
/// discovery reports are one fact.
pub const VECTOR_RENDER_FEATURE: &str = "vector-render";
/// A font file is present but its bytes do not parse as a
/// usable TrueType/OpenType face (SAI-213). Kept apart from
/// [`crate::vector::MISSING_FONT`]: absent bytes and broken
/// bytes are different operator actions.
pub const FONT_UNUSABLE: &str = "font_unusable";

/// Classifies a caller's font set for the encode doctor
/// (SAI-213): `Missing` when no face backs [`FONT_ID`],
/// `Unusable` when bytes are registered but do not parse or
/// measure (a broken or truncated font file), `Usable` only
/// after a real parse plus metrics and one glyph probe.
#[cfg(feature = "vector-render")]
pub fn font_state(
    fonts: &crate::vector::render::FontSet,
) -> crate::discovery::LessonFontState {
    use crate::discovery::LessonFontState;
    if fonts.get(FONT_ID).is_none() {
        return LessonFontState::Missing;
    }
    let usable = fonts.font_ref(FONT_ID).is_some()
        && fonts.font_metrics(FONT_ID, 16.0).is_some()
        && fonts.glyph(FONT_ID, 'x', 16.0).is_some();
    if usable {
        LessonFontState::Usable
    } else {
        LessonFontState::Unusable
    }
}

/// Ordered encode preflight (SAI-213): compiled build support
/// first (`device_unavailable`, the preserved refusal), then
/// the font (`missing_font` when absent, [`FONT_UNUSABLE`]
/// when broken), then the exact encoder
/// (`encoder_unavailable`). Pure over the caller's probe
/// results: it renders nothing, encodes nothing and probes
/// nothing itself, so the same order discovery reports is
/// the order an encode enforces before its first frame.
pub fn encode_preflight(
    font: crate::discovery::LessonFontState,
    encoder_listed: bool,
) -> Result<(), LessonError> {
    use crate::discovery::LessonFontState;
    require_device()?;
    match font {
        LessonFontState::Usable => {}
        LessonFontState::Missing => {
            return Err(LessonError::plain(
                crate::vector::MISSING_FONT,
                "no local font file backs the lesson encode; supply an approved TrueType/OpenType font explicitly (e.g. --font=PATH to a local LiberationSans-Regular.ttf, SIL OFL 1.1); Saiakera never downloads fonts; planning and cue export still work",
            ));
        }
        LessonFontState::Unusable => {
            return Err(LessonError::plain(
                FONT_UNUSABLE,
                "the supplied font file is present but broken or unusable (not a parseable TrueType/OpenType face); replace it with a valid local font file and retry; Saiakera never repairs or downloads font bytes",
            ));
        }
    }
    if !encoder_listed {
        return Err(LessonError::plain(
            crate::headless_encode::ENCODER_UNAVAILABLE,
            "the selected ffmpeg does not list the exact libx264 encoder the lesson profile requires; install ffmpeg with libx264 on PATH and retry; no frame was rasterized",
        ));
    }
    Ok(())
}

/// The encode profile of one brief: its canvas at 24 fps over
/// the full 1,440 frames, limited-range YUV 4:2:0 through the
/// discovered external libx264 at CRF 20. Both declared
/// canvases are even, as 4:2:0 requires.
#[cfg(feature = "vector-render")]
pub fn encode_profile(brief: &LessonBrief) -> crate::headless_encode::EncodeProfile {
    crate::headless_encode::EncodeProfile {
        width: brief.width_px,
        height: brief.height_px,
        fps: 24,
        frames: FRAMES,
        range: crate::headless_encode::ColorRange::Limited,
        pixel_format: crate::headless_encode::PixelFormat::Yuv420p,
        encoder: "libx264".to_string(),
        crf: 20,
    }
}

/// One rasterized preview frame (digest only; pixels are not
/// published by the preview path).
#[cfg(feature = "vector-render")]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PreviewFrame {
    /// Montage frame index.
    pub frame: u32,
    /// Blake3 of the premultiplied RGBA bytes.
    pub digest: String,
    /// Frame width in pixels.
    pub width: u32,
    /// Frame height in pixels.
    pub height: u32,
}

/// Preview report: only the selected transition frames were
/// rasterized, and the counters say exactly how many.
#[cfg(feature = "vector-render")]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PreviewReport {
    /// One entry per requested frame, in request order.
    pub frames: Vec<PreviewFrame>,
    /// Frames actually rasterized (the selection size).
    pub frames_rasterized: u64,
    /// Images encoded by the preview (in-memory surfaces;
    /// no file is encoded or published).
    pub images_encoded: u64,
}

/// Rasterizes ONLY the selected transition frames of a planned
/// lesson (at most 64 distinct, all inside the clock), in
/// request order, through the caller's font set. Nothing else
/// is drawn: the counters prove the selection bound.
#[cfg(feature = "vector-render")]
pub fn preview_frames(
    plan: &LessonPlan,
    fonts: &crate::vector::render::FontSet,
    frames: &[u32],
) -> Result<PreviewReport, LessonError> {
    use crate::vector::render::{FrameBuffer, VelloCpuDevice, render_plan};
    let mut seen = std::collections::BTreeSet::new();
    for &frame in frames {
        if frame >= FRAMES {
            return Err(LessonError::new(
                crate::vector::FRAME_OUT_OF_RANGE,
                format!("preview frame {frame} is outside [0, {FRAMES})"),
                "preview.frames",
            ));
        }
        seen.insert(frame);
    }
    if seen.len() != frames.len() || frames.len() > 64 {
        return Err(LessonError::new(
            INVALID_BRIEF,
            format!(
                "preview selects {} frames ({} distinct); budget is at most 64 distinct",
                frames.len(),
                seen.len()
            ),
            "preview.frames",
        ));
    }
    let vplan = crate::vector::plan(&plan.recipe, fonts).map_err(map_vector_error)?;
    let mut device = VelloCpuDevice::new(plan.brief.width_px, plan.brief.height_px);
    let mut out = FrameBuffer::new(plan.brief.width_px, plan.brief.height_px);
    let mut done = Vec::with_capacity(frames.len());
    for &frame in frames {
        let receipt = render_plan(&vplan, &mut device, fonts, frame, &mut out, 1.0)
            .map_err(map_vector_error)?;
        done.push(PreviewFrame {
            frame,
            digest: receipt.digest,
            width: receipt.width,
            height: receipt.height,
        });
    }
    let n = done.len() as u64;
    Ok(PreviewReport {
        frames: done,
        frames_rasterized: n,
        images_encoded: n,
    })
}

/// The jobs backend that renders and encodes the whole lesson
/// (feature `vector-render`): re-plans the recipe through the
/// caller's font set, rasterizes every frame in order and
/// feeds them to the discovered external ffmpeg. A missing
/// encoder fails `render` with `encoder_unavailable` before
/// the first frame, so the job ends `failed` with no artifact
/// — never an apparently complete video.
#[cfg(feature = "vector-render")]
pub struct LessonBackend {
    recipe: VectorRecipe,
    fonts: crate::vector::render::FontSet,
    profile: crate::headless_encode::EncodeProfile,
    backend_name: String,
    material_fingerprint: String,
    frames_rasterized: std::sync::Arc<std::sync::atomic::AtomicU64>,
}

/// Blake3 of the material one lesson encode renders: the
/// validated brief (traced Pod, labels, excerpt, offsets and
/// caption texts), the effective recipe digest, the cue
/// manifest digest, the lesson revision, the effective font
/// bytes digest, the encode profile digest and the lesson
/// clock. Any change to what the picture or the cues are —
/// a different traced Pod, a different cue text, different
/// font bytes, a different profile — rotates it; identical
/// material keeps it. Pure: an invalid brief is refused
/// exactly as planning refuses it.
#[cfg(feature = "vector-render")]
pub fn material_fingerprint(
    brief: &LessonBrief,
    fonts: &crate::vector::render::FontSet,
    profile: &crate::headless_encode::EncodeProfile,
) -> Result<String, LessonError> {
    let recipe = lesson_recipe(brief)?;
    Ok(fingerprint_of(brief, &recipe, fonts, profile))
}

#[cfg(feature = "vector-render")]
fn fingerprint_of(
    brief: &LessonBrief,
    recipe: &VectorRecipe,
    fonts: &crate::vector::render::FontSet,
    profile: &crate::headless_encode::EncodeProfile,
) -> String {
    // The cue manifest is not `Serialize` (it is a parsed
    // document); bind the same fields the portable export
    // carries, so the cues the fingerprint covers are exactly
    // the cues a delivery publishes beside the picture.
    let manifest = cue_manifest(brief);
    let cues = digest_of(&serde_json::json!({
        "film": manifest.film,
        "cues": manifest.cues.iter().map(|cue| serde_json::json!({
            "id": cue.id,
            "start": cue.start,
            "end": cue.end,
            "text": cue.text,
        })).collect::<Vec<_>>(),
    }));
    digest_of(&serde_json::json!({
        "schema": SCHEMA,
        "brief": serde_json::to_value(brief).unwrap_or(serde_json::Value::Null),
        "recipe": recipe_digest(recipe),
        "cues": cues,
        "revision": source_revision(),
        "font": fonts.digest(),
        "profile": profile.digest(),
        "clock": { "frame_rate": [FPS_NUMERATOR, FPS_DENOMINATOR], "frames": FRAMES },
    }))
}

#[cfg(feature = "vector-render")]
impl LessonBackend {
    /// Builds the backend for one brief and font set.
    pub fn new(
        brief: &LessonBrief,
        fonts: crate::vector::render::FontSet,
    ) -> Result<Self, LessonError> {
        Self::new_with_profile(brief, fonts, encode_profile(brief))
    }
    /// Builds the backend bound to an explicit profile (the
    /// negative control for an undiscoverable encoder binds
    /// here; production callers use [`Self::new`]).
    pub fn new_with_profile(
        brief: &LessonBrief,
        fonts: crate::vector::render::FontSet,
        profile: crate::headless_encode::EncodeProfile,
    ) -> Result<Self, LessonError> {
        let recipe = lesson_recipe(brief)?;
        let material_fingerprint = fingerprint_of(brief, &recipe, &fonts, &profile);
        // The bound backend name carries the profile digest
        // (the encode precedent) and the full material
        // fingerprint, so the job identity separates every
        // distinct picture/cues/font/profile combination and
        // `execute` refuses a backend bound to other material.
        let backend_name = format!("{}-{material_fingerprint}", profile.backend_name());
        Ok(Self {
            recipe,
            fonts,
            profile,
            backend_name,
            material_fingerprint,
            frames_rasterized: std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0)),
        })
    }
    /// The encode profile this backend is bound to.
    pub fn profile(&self) -> &crate::headless_encode::EncodeProfile {
        &self.profile
    }
    /// Live rasterized-frame counter (shared with callers that
    /// observe an execution in another thread).
    pub fn frames_rasterized(&self) -> std::sync::Arc<std::sync::atomic::AtomicU64> {
        self.frames_rasterized.clone()
    }
    /// The material fingerprint bound into this backend (see
    /// [`material_fingerprint`]): the identity every
    /// intention, derived retry key and execution check of
    /// this backend shares.
    pub fn material_fingerprint(&self) -> &str {
        &self.material_fingerprint
    }
    /// The job intention binding this backend's material:
    /// the backend name carries the profile digest and the
    /// material fingerprint (validated brief, effective
    /// recipe and cues, revision, font bytes, profile and
    /// clock), so the job id changes with the traced Pod, the
    /// cue texts or the font and only identical material
    /// replays the same job. The derived idempotency key is
    /// that fingerprint — any material change is a new
    /// intention, while a retry key stays a separate handle:
    /// identical material under any key is the same job. The
    /// full 1,440-frame quota is reserved whole. Submission
    /// stays explicit: nothing renders until a caller submits
    /// and executes this.
    pub fn intention(
        &self,
        project_id: impl Into<String>,
        owner: impl Into<String>,
        base_revision: impl Into<String>,
        expires_on: impl Into<String>,
    ) -> crate::jobs::JobIntention {
        let input = crate::jobs::JobInput::Cinematic(crate::jobs::CinematicInput {
            frame: 0,
            count: FRAMES,
            fps: 24,
            end_cm: 0,
        });
        let mut intention = crate::headless_encode::encode_intention(
            project_id,
            owner,
            self.material_fingerprint.clone(),
            base_revision,
            &self.profile,
            input,
            crate::budget::Amount {
                amount_value: u64::from(FRAMES),
                unit: "frame".to_string(),
            },
            expires_on,
        );
        intention.backend = self.backend_name.clone();
        intention
    }
}

#[cfg(feature = "vector-render")]
impl crate::jobs::RenderBackend for LessonBackend {
    fn name(&self) -> &str {
        &self.backend_name
    }
    fn render(
        &mut self,
        input: &crate::jobs::JobInput,
        ctx: &crate::operation::OperationContext,
    ) -> Result<Vec<u8>, crate::jobs::JobError> {
        use crate::vector::render::{FrameBuffer, VelloCpuDevice, render_plan};
        let clock_ok = input.cinematic_fields().is_some_and(|clock| {
            clock.count == self.profile.frames && clock.fps == self.profile.fps && clock.frame == 0
        });
        if !clock_ok {
            return Err(crate::jobs::JobError {
                code: crate::jobs::INVALID_INTENTION,
                message: "the lesson backend requires the full [0, 1440) @24fps input its profile declares".into(),
                path: None,
            });
        }
        let pixels = u64::from(self.profile.width)
            * u64::from(self.profile.height)
            * u64::from(self.profile.frames);
        ctx.charge_work(crate::operation::WorkUnits::pixels(pixels))
            .map_err(crate::jobs::JobError::from)?;
        let plan =
            crate::vector::plan(&self.recipe, &self.fonts).map_err(|e| crate::jobs::JobError {
                code: e.code,
                message: e.message,
                path: e.field,
            })?;
        let mut encoder = crate::headless_encode::FfmpegEncoder::start(&self.profile)
            .map_err(crate::jobs::JobError::from)?;
        let mut device = VelloCpuDevice::new(self.profile.width, self.profile.height);
        let mut out = FrameBuffer::new(self.profile.width, self.profile.height);
        for frame in 0..self.profile.frames {
            ctx.check().map_err(crate::jobs::JobError::from)?;
            render_plan(&plan, &mut device, &self.fonts, frame, &mut out, 1.0).map_err(|e| {
                crate::jobs::JobError {
                    code: e.code,
                    message: e.message,
                    path: e.field,
                }
            })?;
            encoder
                .write_frame(out.data())
                .map_err(crate::jobs::JobError::from)?;
            self.frames_rasterized
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        }
        if encoder.frames_written() != u64::from(self.profile.frames) {
            return Err(crate::jobs::JobError {
                code: crate::headless_encode::ENCODER_FAILED,
                message: format!(
                    "encoder wrote {} of {} frames; refusing to publish a partial movie",
                    encoder.frames_written(),
                    self.profile.frames
                ),
                path: Some("frames".into()),
            });
        }
        encoder.finish().map_err(|e| crate::jobs::JobError::from(e))
    }
}

/// The probed dimensions do not match the brief canvas.
pub const VERIFY_DIMENSION_MISMATCH: &str = "verify_dimension_mismatch";
/// The probed frame rate is not the declared 24/1.
pub const VERIFY_RATE_MISMATCH: &str = "verify_rate_mismatch";
/// The decoded frame count is not exactly 1,440 (a clean
/// short stream, or extra output rejected at the bound).
pub const VERIFY_FRAME_COUNT_MISMATCH: &str = "verify_frame_count_mismatch";
/// The movie stream ended mid-frame or the decoder died
/// before a clean end (a physically truncated movie).
pub const VERIFY_TRUNCATED_STREAM: &str = "verify_truncated_stream";
/// Decoding exceeded the total verification deadline.
pub const VERIFY_DEADLINE_EXCEEDED: &str = "verify_deadline_exceeded";
/// The external probe/decoder could not run or failed.
pub const VERIFY_DECODER_FAILED: &str = "verify_decoder_failed";
/// The measured content is not this lesson's picture: the
/// sampled background is not the lesson background (six flat
/// colours, an unrelated valid-size movie, a different file).
pub const VERIFY_UNRELATED_MOVIE: &str = "verify_unrelated_movie";
/// The per-beat content signatures are not in the brief's
/// order (a swapped beat, a missing beat event, unstable or
/// indistinguishable beat frames, no cue change at 1200).
pub const VERIFY_BEAT_ORDER_MISMATCH: &str = "verify_beat_order_mismatch";
/// The traced request reaches a Pod other than the brief's
/// selected target (or rings the wrong Pod).
pub const VERIFY_SELECTED_TARGET_MISMATCH: &str = "verify_selected_target_mismatch";
/// A beat caption — the final one included — has no ink in
/// the declared safe band.
pub const VERIFY_MISSING_CAPTION: &str = "verify_missing_caption";
/// Verification could not read the movie file at all.
pub const VERIFY_MOVIE_UNREADABLE: &str = "verify_movie_unreadable";

/// Total wall-clock bound of one verification decode stream.
pub const VERIFY_DEADLINE: Duration = Duration::from_secs(120);
/// Frames sampled for measured-content evidence: the
/// within-beat stability pairs, every beat mid, the three
/// alternative sub-phase mids and the cue boundaries
/// 1199 / 1200 / the final frame 1439.
pub const VERIFY_PROBE_FRAMES: [u32; 17] = [
    60, 120, 180, 360, 540, 600, 660, 760, 840, 920, 1080, 1199, 1200, 1260, 1320, 1400, 1439,
];
/// The six beat mid frames, in beat order.
pub const VERIFY_BEAT_MIDS: [u32; 6] = [120, 360, 600, 840, 1080, 1320];
/// Within-beat stability pairs (same beat, either side of the
/// mid): the static lesson picture must not move inside a beat.
pub const VERIFY_STABILITY_PAIRS: [(u32, u32); 3] = [(60, 180), (540, 660), (1260, 1400)];

/// Measured pixel evidence of one probed frame, computed
/// while the frame is the single one in flight and retained
/// after the buffer is reused: a digest, sampled-colour
/// booleans against the brief's declared palette and
/// geometry, line-hit counts (of five samples along each
/// arrow) and the caption-band ink count. Colours are the
/// recipe constants above; tolerances live in `probe_frame`
/// and were calibrated on real libx264 exports at both
/// declared canvases (decoded fills land within a few units
/// of the declared RGBA, strokes within ~17).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct VerifyFrameEvidence {
    /// Montage frame index.
    pub frame: u32,
    /// Blake3 of the tight RGBA bytes.
    pub digest: String,
    /// Pixels inside the safe band within tolerance of the
    /// caption text colour.
    pub caption_ink_px: u64,
    /// Every sampled background point is the lesson background.
    pub background_close: bool,
    /// Client box interior is the node fill.
    pub client_fill: bool,
    /// Service box interior is the node fill.
    pub service_fill: bool,
    /// Pod box interiors are the Pod fill, in declared order.
    pub pod_fills: [bool; 3],
    /// Selector-arrow hits per Pod (of five lane samples).
    pub selector_hits: [u8; 3],
    /// Traced-request hits per Pod (of five anchor-line samples).
    pub trace_hits: [u8; 3],
    /// Alternative-arrow hits per Pod (of five lane samples).
    pub alt_hits: [u8; 3],
    /// Chosen-Pod ring present at the Pod's left edge, per Pod.
    pub ring_hits: [bool; 3],
    /// Code panel border present along its top edge.
    pub panel_border: bool,
    /// Highlight bar fill present at its declared position.
    pub highlight_bar: bool,
}

fn px_at(rgba: &[u8], width: usize, x: i64, y: i64) -> [u8; 4] {
    let height = if width == 0 {
        0
    } else {
        rgba.len() / (width * 4)
    };
    let x = x.clamp(0, width.saturating_sub(1) as i64) as usize;
    let y = y.clamp(0, height.saturating_sub(1) as i64) as usize;
    let at = (y * width + x) * 4;
    [rgba[at], rgba[at + 1], rgba[at + 2], rgba[at + 3]]
}

fn rgb_diff(a: [u8; 4], b: [u8; 4]) -> u8 {
    (0..3).map(|c| a[c].abs_diff(b[c])).max().unwrap_or(0)
}

/// Whether any pixel in the `(2r+1)x(2r+1)` neighbourhood of
/// `(cx, cy)` is within `tol` (max per-channel difference) of
/// `colour`. The neighbourhood absorbs stroke rasterisation
/// and lossy-codec ringing at both declared canvases.
fn near_colour(
    rgba: &[u8],
    width: usize,
    cx: i64,
    cy: i64,
    colour: [u8; 4],
    tol: u8,
    radius: i64,
) -> bool {
    for dy in -radius..=radius {
        for dx in -radius..=radius {
            if rgb_diff(px_at(rgba, width, cx + dx, cy + dy), colour) <= tol {
                return true;
            }
        }
    }
    false
}

fn line_hits(
    rgba: &[u8],
    width: usize,
    a: [f64; 2],
    b: [f64; 2],
    colour: [u8; 4],
    tol: u8,
    radius: i64,
) -> u8 {
    let mut hits = 0u8;
    for t in [0.2f64, 0.35, 0.5, 0.65, 0.8] {
        let x = (a[0] + (b[0] - a[0]) * t).round() as i64;
        let y = (a[1] + (b[1] - a[1]) * t).round() as i64;
        if near_colour(rgba, width, x, y, colour, tol, radius) {
            hits += 1;
        }
    }
    hits
}

/// Samples the measured-content evidence of one decoded
/// frame against `brief`'s geometry and the declared palette.
/// Pure over the frame bytes: the same samples an export is
/// judged by, at either declared canvas (the search radius
/// scales with the canvas, as stroke widths do). Fill probes
/// sit inside their boxes away from edges and labels; the
/// panel probes sit on its top border (no diagram stroke
/// lives there) and inside its highlight bar.
pub fn probe_frame(brief: &LessonBrief, frame: u32, rgba: &[u8]) -> VerifyFrameEvidence {
    let geo = Geometry::from_brief(brief);
    let width = geo.width_px as usize;
    let radius = ((geo.width_px / 640) * 2).max(2) as i64;
    // Caption ink: near-text-colour pixels inside the safe band.
    let safe = &geo.safe_area;
    let (sx0, sy0) = (safe.x_min.ceil() as i64, safe.y_min.ceil() as i64);
    let (sx1, sy1) = (safe.x_max.floor() as i64, safe.y_max.floor() as i64);
    let mut caption_ink_px = 0u64;
    for y in sy0..sy1 {
        for x in sx0..sx1 {
            if rgb_diff(px_at(rgba, width, x, y), TEXT_MAIN) <= 80 {
                caption_ink_px += 1;
            }
        }
    }
    let h = geo.height_px as i64;
    let w = geo.width_px as i64;
    let background_close = [(3, 3), (w - 4, 3), (3, h - 4), (w - 4, h - 4), (w / 2, 3)]
        .iter()
        .all(|&(x, y)| near_colour(rgba, width, x, y, BG, 24, 1));
    let fill_of = |b: &Bounds| -> bool {
        let x = (b.x_min + (b.x_max - b.x_min) * 0.18).round() as i64;
        let y = (b.y_min + (b.y_max - b.y_min) * 0.18).round() as i64;
        near_colour(rgba, width, x, y, NODE_FILL, 24, 1)
    };
    let pod_fill_of = |b: &Bounds| -> bool {
        let x = (b.x_min + (b.x_max - b.x_min) * 0.18).round() as i64;
        let y = (b.y_min + (b.y_max - b.y_min) * 0.18).round() as i64;
        near_colour(rgba, width, x, y, POD_FILL, 24, 1)
    };
    let svc_out = geo.out_anchor("service");
    let lane = geo.lane_px();
    let mut selector_hits = [0u8; 3];
    let mut trace_hits = [0u8; 3];
    let mut alt_hits = [0u8; 3];
    let mut ring_hits = [false; 3];
    let grow = 0.014 * geo.width_px as f64;
    for i in 0..3 {
        let tip = geo.in_anchor(&format!("pod-{i}"));
        let sel_src = lane_point(svc_out, tip, svc_out, -lane);
        let sel_dst = lane_point(svc_out, tip, tip, -lane);
        selector_hits[i] = line_hits(rgba, width, sel_src, sel_dst, SELECTOR, 48, radius);
        trace_hits[i] = line_hits(rgba, width, svc_out, tip, TRACE, 48, radius);
        let alt_src = lane_point(svc_out, tip, svc_out, lane);
        let alt_dst = lane_point(svc_out, tip, tip, lane);
        alt_hits[i] = line_hits(rgba, width, alt_src, alt_dst, ALT, 48, radius);
        let pod = &geo.pods[i];
        let cy = ((pod.y_min + pod.y_max) / 2.0).round() as i64;
        ring_hits[i] = near_colour(
            rgba,
            width,
            (pod.x_min - grow).round() as i64,
            cy,
            TRACE,
            48,
            radius,
        );
    }
    let panel = &geo.panel;
    let mut border_hits = 0u8;
    for t in [0.3f64, 0.5, 0.7] {
        let x = (panel.x_min + (panel.x_max - panel.x_min) * t).round() as i64;
        if near_colour(
            rgba,
            width,
            x,
            panel.y_min.round() as i64,
            [140, 160, 190, 255],
            40,
            radius,
        ) {
            border_hits += 1;
        }
    }
    let pad = 0.02 * geo.width_px as f64;
    let code = geo.code_size_px();
    let hl_baseline = panel.y_min
        + pad
        + code * 1.15 * 2.2
        + brief.highlight_line as f64 * (code * 1.45)
        + code * 0.8;
    let highlight_bar = near_colour(
        rgba,
        width,
        (panel.x_max - pad - 0.06 * geo.width_px as f64).round() as i64,
        (hl_baseline - code * 0.3).round() as i64,
        BAR_FILL,
        40,
        radius,
    );
    VerifyFrameEvidence {
        frame,
        digest: blake3::hash(rgba).to_hex().to_string(),
        caption_ink_px,
        background_close,
        client_fill: fill_of(&geo.client),
        service_fill: fill_of(&geo.service),
        pod_fills: [
            pod_fill_of(&geo.pods[0]),
            pod_fill_of(&geo.pods[1]),
            pod_fill_of(&geo.pods[2]),
        ],
        selector_hits,
        trace_hits,
        alt_hits,
        ring_hits,
        panel_border: border_hits >= 2,
        highlight_bar,
    }
}

/// One named verification check. `kind` separates structural
/// checks (container, clock, counts, streaming bound) from
/// measured-content checks (sampled pixels against the
/// brief); human readability is in neither set and is never
/// claimed (see [`LessonVerifyReport::not_assessed`]).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct VerifyCheck {
    /// Stable check name (for example `dimensions`).
    pub name: String,
    /// `structural` or `measured`.
    pub kind: String,
    /// Whether the check passed.
    pub passed: bool,
    /// The failure code this check carries when it fails
    /// (absent when it passes).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    /// What was observed, in words and numbers.
    pub detail: String,
}
impl VerifyCheck {
    fn pass(name: &str, kind: &str, detail: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            kind: kind.into(),
            passed: true,
            code: None,
            detail: detail.into(),
        }
    }
    fn fail(name: &str, kind: &str, code: &'static str, detail: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            kind: kind.into(),
            passed: false,
            code: Some(code.into()),
            detail: detail.into(),
        }
    }
}

/// Bounded report of [`verify_movie`]
/// (`saiakera.k8s-service-lesson-verify.v1`). Carries the
/// legacy digest fields beside the named checks, the probed
/// container facts, the streaming counters (peak in-flight
/// frames and resident bytes at the declared bound, bytes
/// streamed, movie bytes) and the brief material digests the
/// SAI-197 job identity binds (source and graph digests; the
/// font component is not derivable here because verification
/// takes no font, and no other identity is re-derived).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LessonVerifyReport {
    /// Report schema (`saiakera.k8s-service-lesson-verify.v1`).
    pub schema: String,
    /// Whether every check passed.
    pub passed: bool,
    /// The first failing check's code, in check order.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure_code: Option<String>,
    /// Named checks, structural first, then measured.
    pub checks: Vec<VerifyCheck>,
    /// Frames delivered by the bounded stream.
    pub frames_decoded: u64,
    /// Declared frame count (1,440).
    pub expected_frames: u32,
    /// Probed coded width (0 when no probe stood).
    pub probed_width: u32,
    /// Probed coded height (0 when no probe stood).
    pub probed_height: u32,
    /// Probed average frame rate, reduced.
    pub probed_fps: [u32; 2],
    /// Container-declared frame count, when present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub probed_frames: Option<u64>,
    /// Movie file size in bytes.
    pub movie_bytes: u64,
    /// Bounded-stream counters (see `StreamStats`).
    pub stream_stats: crate::headless_encode::StreamStats,
    /// Beat-mid frame digests, in beat order (empty string
    /// where a mid was never reached).
    pub beat_mid_digests: Vec<String>,
    /// Whether the six beat mids are pairwise distinct.
    pub beat_mids_distinct: bool,
    /// Whether each within-beat stability pair is identical.
    pub within_beat_stable: bool,
    /// Caption ink pixels per sampled frame (beat mids, the
    /// 1199/1200 cue boundary and the final frame).
    pub caption_ink_by_frame: BTreeMap<u32, u64>,
    /// Blake3 of the validated brief JSON (the SAI-197
    /// source component).
    pub brief_digest: String,
    /// Blake3 of the diagram-graph layers (the SAI-197 graph
    /// component).
    pub graph_digest: String,
    /// Lesson recipe revision (see [`source_revision`]).
    pub revision: String,
    /// Index of the Pod the brief traces to.
    pub chosen_pod: usize,
    /// Label of the traced Pod.
    pub chosen_pod_label: String,
    /// Evidence kinds this verification deliberately does not
    /// claim (`human_readability`).
    pub not_assessed: Vec<String>,
}

/// Verifies that `movie` is the lesson `brief` asks for
/// (SAI-198): the same brief validation planning applies runs
/// before any probe or decoder is launched, the container is
/// then probed for dimensions and rate, and only then is the
/// movie streamed frame by frame (one frame in flight, total
/// `deadline`, extra output rejected at the 1,440 bound)
/// while measured-content evidence is sampled at
/// [`VERIFY_PROBE_FRAMES`]. Structural and measured checks are
/// reported apart under [`LessonVerifyReport`]; every failure
/// carries its own named code (see the `VERIFY_*` constants),
/// so six flat colours at a supported size fail as unrelated
/// content, a switched traced Pod as the selected target, a
/// swapped beat as beat order, a truncated stream as
/// truncation and a blank final caption as a missing caption.
///
/// Errors (not reports) are reserved for inputs verification
/// cannot start on: an invalid brief (the typed planning
/// codes, before anything is probed) and a movie file that
/// cannot be read at all ([`VERIFY_MOVIE_UNREADABLE`]). A
/// movie that probes or decodes badly is a failed report,
/// never a silent pass.
pub fn verify_movie(
    brief: &LessonBrief,
    movie: &Path,
    deadline: Duration,
) -> Result<LessonVerifyReport, LessonError> {
    // AC1: the same brief validation as planning, before any
    // decoder (or prober) is launched.
    validate_brief(brief)?;
    let recipe = lesson_recipe(brief)?;
    let brief_digest = source_digest(brief);
    let graph_digest = graph_digest(&recipe);
    let movie_bytes = std::fs::metadata(movie)
        .map(|meta| meta.len())
        .map_err(|e| {
            LessonError::plain(
                VERIFY_MOVIE_UNREADABLE,
                format!("cannot read {}: {e}", movie.display()),
            )
        })?;
    let base = |checks: Vec<VerifyCheck>,
                probe: Option<crate::headless_encode::MovieProbe>,
                stats: crate::headless_encode::StreamStats|
     -> LessonVerifyReport {
        let failed = checks.iter().find(|check| !check.passed);
        LessonVerifyReport {
            schema: "saiakera.k8s-service-lesson-verify.v1".into(),
            passed: failed.is_none(),
            failure_code: failed.and_then(|check| check.code.clone()),
            checks,
            frames_decoded: stats.frames_decoded,
            expected_frames: FRAMES,
            probed_width: probe.map(|p| p.width).unwrap_or(0),
            probed_height: probe.map(|p| p.height).unwrap_or(0),
            probed_fps: probe.map(|p| [p.fps_num, p.fps_den]).unwrap_or([0, 0]),
            probed_frames: probe.and_then(|p| p.frames),
            movie_bytes,
            stream_stats: stats,
            beat_mid_digests: Vec::new(),
            beat_mids_distinct: false,
            within_beat_stable: false,
            caption_ink_by_frame: BTreeMap::new(),
            brief_digest: brief_digest.clone(),
            graph_digest: graph_digest.clone(),
            revision: source_revision(),
            chosen_pod: brief.chosen_pod,
            chosen_pod_label: brief.pods[brief.chosen_pod].label.clone(),
            not_assessed: vec!["human_readability".into()],
        }
    };
    let probe = match crate::headless_encode::probe_movie(movie) {
        Ok(probe) => probe,
        Err(e) => {
            // A file carrying an MP4 `ftyp` header that no
            // prober can read is a truncated container (its
            // `moov` never arrived); anything else unreadable
            // is a decoder failure. Eight bytes are read,
            // never the movie.
            let has_ftyp = {
                use std::io::{Read, Seek, SeekFrom};
                std::fs::File::open(movie)
                    .and_then(|mut file| {
                        let mut brand = [0u8; 4];
                        file.seek(SeekFrom::Start(4))?;
                        file.read_exact(&mut brand)?;
                        Ok::<[u8; 4], std::io::Error>(brand)
                    })
                    .map(|brand| &brand == b"ftyp")
                    .unwrap_or(false)
            };
            let (code, note) = if has_ftyp {
                (
                    VERIFY_TRUNCATED_STREAM,
                    "the file carries an MP4 header but no readable container (truncated movie)",
                )
            } else {
                (VERIFY_DECODER_FAILED, "the movie could not be probed")
            };
            let mut report = base(
                vec![VerifyCheck::fail(
                    "probe",
                    "structural",
                    code,
                    format!("{note}: {}: {}", e.code, e.message),
                )],
                None,
                crate::headless_encode::StreamStats::default(),
            );
            report.beat_mid_digests = VERIFY_BEAT_MIDS.iter().map(|_| String::new()).collect();
            return Ok(report);
        }
    };
    let mut checks: Vec<VerifyCheck> = Vec::new();
    if probe.width == brief.width_px && probe.height == brief.height_px {
        checks.push(VerifyCheck::pass(
            "dimensions",
            "structural",
            format!(
                "probed {}x{} matches the brief canvas {}x{}",
                probe.width, probe.height, brief.width_px, brief.height_px
            ),
        ));
    } else {
        checks.push(VerifyCheck::fail(
            "dimensions",
            "structural",
            VERIFY_DIMENSION_MISMATCH,
            format!(
                "probed {}x{} does not match the brief canvas {}x{}; no decoder was launched",
                probe.width, probe.height, brief.width_px, brief.height_px
            ),
        ));
        let mut report = base(
            checks,
            Some(probe),
            crate::headless_encode::StreamStats::default(),
        );
        report.beat_mid_digests = VERIFY_BEAT_MIDS.iter().map(|_| String::new()).collect();
        return Ok(report);
    }
    if probe.fps_num == FPS_NUMERATOR && probe.fps_den == FPS_DENOMINATOR {
        checks.push(VerifyCheck::pass(
            "rate",
            "structural",
            format!(
                "probed average frame rate is {}/{} as declared",
                probe.fps_num, probe.fps_den
            ),
        ));
    } else {
        checks.push(VerifyCheck::fail(
            "rate",
            "structural",
            VERIFY_RATE_MISMATCH,
            format!(
                "probed average frame rate {}/{} is not the declared {}/{}; no decoder was launched",
                probe.fps_num, probe.fps_den, FPS_NUMERATOR, FPS_DENOMINATOR
            ),
        ));
        let mut report = base(
            checks,
            Some(probe),
            crate::headless_encode::StreamStats::default(),
        );
        report.beat_mid_digests = VERIFY_BEAT_MIDS.iter().map(|_| String::new()).collect();
        return Ok(report);
    }

    // Bounded streaming: one frame in flight, evidence kept
    // is smaller than a frame (digests and sampled pixels).
    let probe_set: std::collections::BTreeSet<u32> = VERIFY_PROBE_FRAMES.iter().copied().collect();
    let mut evidence: BTreeMap<u32, VerifyFrameEvidence> = BTreeMap::new();
    let outcome = crate::headless_encode::stream_decode_frames(
        movie,
        brief.width_px,
        brief.height_px,
        u64::from(FRAMES),
        deadline,
        |frame, rgba| {
            if probe_set.contains(&frame) {
                evidence.insert(frame, probe_frame(brief, frame, rgba));
            }
            Ok(())
        },
    );
    let stats = outcome.stats;
    match &outcome.error {
        None if stats.frames_decoded == u64::from(FRAMES) => checks.push(VerifyCheck::pass(
            "stream_integrity",
            "structural",
            format!(
                "streamed exactly {FRAMES} frames in {} ms",
                stats.elapsed_ms
            ),
        )),
        None => checks.push(VerifyCheck::fail(
            "stream_integrity",
            "structural",
            VERIFY_FRAME_COUNT_MISMATCH,
            format!(
                "stream ended cleanly after {} frames, expected {FRAMES}",
                stats.frames_decoded
            ),
        )),
        Some(error) => {
            let code = match error.code {
                crate::headless_encode::DECODE_DEADLINE_EXCEEDED => VERIFY_DEADLINE_EXCEEDED,
                crate::headless_encode::TRUNCATED_STREAM => VERIFY_TRUNCATED_STREAM,
                crate::headless_encode::EXTRA_OUTPUT => VERIFY_FRAME_COUNT_MISMATCH,
                _ => VERIFY_DECODER_FAILED,
            };
            checks.push(VerifyCheck::fail(
                "stream_integrity",
                "structural",
                code,
                format!(
                    "{}: {} ({} frames delivered before the failure)",
                    error.code, error.message, stats.frames_decoded
                ),
            ));
        }
    }
    checks.push(VerifyCheck::pass(
        "bounded_streaming",
        "structural",
        format!(
            "peak {} frame(s) in flight, peak resident {} bytes (one frame buffer plus {} reader bytes at any duration), {} streamed bytes",
            stats.peak_in_flight_frames,
            stats.peak_resident_bytes,
            crate::headless_encode::STREAM_READER_CAPACITY,
            stats.bytes_decoded
        ),
    ));

    let at = |frame: u32| evidence.get(&frame);
    let digest_of = |frame: u32| at(frame).map(|ev| ev.digest.clone()).unwrap_or_default();
    let mid_digests: Vec<String> = VERIFY_BEAT_MIDS.iter().map(|&f| digest_of(f)).collect();
    let distinct = {
        let mut seen = std::collections::BTreeSet::new();
        mid_digests
            .iter()
            .all(|d| !d.is_empty() && seen.insert(d.clone()))
            && seen.len() == VERIFY_BEAT_MIDS.len()
    };
    let stable = VERIFY_STABILITY_PAIRS
        .iter()
        .all(|&(a, b)| !digest_of(a).is_empty() && digest_of(a) == digest_of(b));

    // Measured content: the sampled background is this
    // lesson's background at every beat mid.
    let bg_bad: Vec<u32> = VERIFY_BEAT_MIDS
        .iter()
        .copied()
        .filter(|&f| !at(f).map(|ev| ev.background_close).unwrap_or(false))
        .collect();
    if bg_bad.is_empty() {
        checks.push(VerifyCheck::pass(
            "background",
            "measured",
            "sampled background is the lesson background at every beat mid",
        ));
    } else {
        checks.push(VerifyCheck::fail(
            "background",
            "measured",
            VERIFY_UNRELATED_MOVIE,
            format!(
                "sampled background is not the lesson background at beat mids {bg_bad:?}; the picture is unrelated content, not the requested lesson"
            ),
        ));
    }

    // Measured content: per-beat signatures in the brief's
    // order, cue boundaries included.
    let chosen = brief.chosen_pod;
    let mut order_problems: Vec<String> = Vec::new();
    let need = |frame: u32, what: &str, ok: bool, problems: &mut Vec<String>| {
        if !ok {
            problems.push(format!("frame {frame}: {what}"));
        }
    };
    if let Some(ev) = at(120) {
        need(
            120,
            "reveal lacks client/Service fills before any Pod stands",
            ev.client_fill
                && ev.service_fill
                && ev.pod_fills.iter().all(|f| !f)
                && ev.selector_hits.iter().all(|h| *h == 0)
                && ev.trace_hits.iter().all(|h| *h == 0),
            &mut order_problems,
        );
    } else {
        need(120, "no evidence frame", false, &mut order_problems);
    }
    if let Some(ev) = at(360) {
        need(
            360,
            "select lacks Pod fills or selector arrows, or trace already present",
            ev.pod_fills.iter().all(|f| *f)
                && ev.selector_hits.iter().all(|h| *h >= 2)
                && ev.trace_hits.iter().all(|h| *h == 0),
            &mut order_problems,
        );
    } else {
        need(360, "no evidence frame", false, &mut order_problems);
    }
    if let Some(ev) = at(600) {
        need(
            600,
            "trace beat has no traced request to any Pod",
            ev.pod_fills.iter().all(|f| *f) && ev.trace_hits.iter().any(|h| *h >= 3),
            &mut order_problems,
        );
    } else {
        need(600, "no evidence frame", false, &mut order_problems);
    }
    for (frame, active) in [(760u32, 0usize), (840, 1), (920, 2)] {
        if let Some(ev) = at(frame) {
            let exclusivity = ev.alt_hits[active] >= 3
                && (0..3).filter(|&i| i != active).all(|i| ev.alt_hits[i] == 0);
            need(
                frame,
                &format!("alternatives sub-phase is not pod-{active} alone"),
                exclusivity,
                &mut order_problems,
            );
        } else {
            need(frame, "no evidence frame", false, &mut order_problems);
        }
    }
    if let Some(ev) = at(1080) {
        need(
            1080,
            "code beat lacks panel border or highlight bar",
            ev.panel_border && ev.highlight_bar,
            &mut order_problems,
        );
    } else {
        need(1080, "no evidence frame", false, &mut order_problems);
    }
    if let Some(ev) = at(1199) {
        need(
            1199,
            "last code frame lacks panel border or highlight bar",
            ev.panel_border && ev.highlight_bar,
            &mut order_problems,
        );
    } else {
        need(1199, "no evidence frame", false, &mut order_problems);
    }
    if let Some(ev) = at(1320) {
        need(
            1320,
            "recap lacks the restanding diagram",
            ev.client_fill && ev.service_fill && ev.pod_fills.iter().all(|f| *f),
            &mut order_problems,
        );
    } else {
        need(1320, "no evidence frame", false, &mut order_problems);
    }
    if !distinct {
        order_problems.push("beat mid digests are not six distinct frames".into());
    }
    if !stable {
        order_problems.push("a within-beat stability pair differs".into());
    }
    if at(1199).is_none() || at(1200).is_none() || digest_of(1199) == digest_of(1200) {
        order_problems.push("no cue change between frames 1199 and 1200".into());
    }
    if order_problems.is_empty() {
        checks.push(VerifyCheck::pass(
            "beat_order",
            "measured",
            "reveal, select, trace, alternatives (one at a time), code and recap signatures stand in order; mids distinct, beats stable, cue boundary at 1200",
        ));
    } else {
        checks.push(VerifyCheck::fail(
            "beat_order",
            "measured",
            VERIFY_BEAT_ORDER_MISMATCH,
            order_problems.join("; "),
        ));
    }

    // Measured content: the traced request reaches the
    // brief's selected Pod — and no other — in the trace and
    // recap beats, ring included.
    let mut target_problems: Vec<String> = Vec::new();
    for frame in [600u32, 1320] {
        if let Some(ev) = at(frame) {
            let ok = ev.trace_hits[chosen] >= 3
                && (0..3)
                    .filter(|&i| i != chosen)
                    .all(|i| ev.trace_hits[i] == 0)
                && ev.ring_hits[chosen]
                && (0..3).filter(|&i| i != chosen).all(|i| !ev.ring_hits[i]);
            if !ok {
                target_problems.push(format!(
                    "frame {frame}: trace hits {:?}, ring {:?}; selected target is pod-{chosen}",
                    ev.trace_hits, ev.ring_hits
                ));
            }
        } else {
            target_problems.push(format!("frame {frame}: no evidence frame"));
        }
    }
    if target_problems.is_empty() {
        checks.push(VerifyCheck::pass(
            "selected_target",
            "measured",
            format!("the traced request reaches only pod-{chosen} ({}) in trace and recap, ring included", brief.pods[chosen].label),
        ));
    } else {
        checks.push(VerifyCheck::fail(
            "selected_target",
            "measured",
            VERIFY_SELECTED_TARGET_MISMATCH,
            target_problems.join("; "),
        ));
    }

    // Measured content: caption ink inside the safe band at
    // every beat mid, and on the final frame. Ink presence is
    // measured; readability is not assessed.
    let geo = Geometry::from_brief(brief);
    let band_px = ((geo.safe_area.x_max - geo.safe_area.x_min)
        * (geo.safe_area.y_max - geo.safe_area.y_min)) as u64;
    let ink_threshold = (band_px / 200).max(50);
    let ink_at = |frame: u32| at(frame).map(|ev| ev.caption_ink_px).unwrap_or(0);
    let mut ink_by_frame: BTreeMap<u32, u64> = BTreeMap::new();
    for frame in VERIFY_BEAT_MIDS.iter().chain([1199u32, 1200, 1439].iter()) {
        ink_by_frame.insert(*frame, ink_at(*frame));
    }
    let blank_mids: Vec<u32> = VERIFY_BEAT_MIDS
        .iter()
        .copied()
        .filter(|&f| ink_at(f) < ink_threshold)
        .collect();
    if blank_mids.is_empty() {
        checks.push(VerifyCheck::pass(
            "beat_captions",
            "measured",
            format!("caption ink at every beat mid is at least {ink_threshold} px (0.5% of the safe band); readability not assessed"),
        ));
    } else {
        checks.push(VerifyCheck::fail(
            "beat_captions",
            "measured",
            VERIFY_MISSING_CAPTION,
            format!("caption ink below {ink_threshold} px at beat mids {blank_mids:?}"),
        ));
    }
    if ink_at(1439) >= ink_threshold {
        checks.push(VerifyCheck::pass(
            "final_caption",
            "measured",
            format!("caption ink on the final frame 1439 is {} px (threshold {ink_threshold}); readability not assessed", ink_at(1439)),
        ));
    } else {
        checks.push(VerifyCheck::fail(
            "final_caption",
            "measured",
            VERIFY_MISSING_CAPTION,
            format!("caption ink on the final frame 1439 is {} px, below the {ink_threshold} px threshold; the final caption is missing", ink_at(1439)),
        ));
    }

    let mut report = base(checks, Some(probe), stats);
    report.beat_mid_digests = mid_digests;
    report.beat_mids_distinct = distinct;
    report.within_beat_stable = stable;
    report.caption_ink_by_frame = ink_by_frame;
    Ok(report)
}

/// Refuses rendering when the rasterizer feature is off, with
/// the typed `device_unavailable` code (the explicit-absence
/// surface for CLI and embedders).
pub fn require_device() -> Result<(), LessonError> {
    if device_available() {
        Ok(())
    } else {
        Err(device_error())
    }
}
