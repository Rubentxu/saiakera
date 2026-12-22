//! Editable eight-panel storyboard over review references
//! (SAI-177, Orbe v2.1): a printable board arranged from the
//! decisive events SAI-153 already selected. This module
//! arranges and edits; it never re-ranks events, encodes a
//! timed film or lays out comics.
//!
//! [`StoryboardSession::build_manifest`] runs one image-free
//! review preview (`images: 0`, so `encodings` stays 0) and
//! enriches each selected event from the declared document:
//! shot, subject, event, reason, camera, action, duration,
//! optional caller-declared dialogue and the source revision.
//! The eight reference frames keep the SAI-153 presentation
//! order. [`StoryboardSession::materialize`] draws one panel
//! alone through its permitted still reference and caches the
//! encoded bytes inside the review session; a caption edit
//! invalidates only its panel and the page, preserving every
//! camera, pose and raw still key, and reversing an edit
//! restores the earlier board revision. Editing the board
//! never approves a take: approval stays with
//! [`crate::takes`].
//!
//! [`StoryboardSession::export_sheet`] publishes one offline
//! HTML page (printable, self-contained) composed only from
//! already materialized stills, so assembling or repeating a
//! page draws nothing new. Unmaterialized panels appear as
//! references, never as fabricated images.
use crate::compare::{OrreryPlanWire, orrery_plan_from_wire};
use crate::modules::rehearsal::Rehearsal;
use crate::operation::{OperationContext, OperationError};
use crate::review::{ReviewRequest, ReviewSession, SelectedEvent, StillRef, shot_camera_digest};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

/// Schema identifier of a board manifest and board view.
pub const STORYBOARD_SCHEMA: &str = "saiakera.storyboard.v1";
/// Maximum panels one board page returns (mirrors review).
pub const MAX_BOARD_PANELS: u32 = 8;
/// Maximum characters one caption may carry.
pub const MAX_CAPTION_CHARS: usize = 200;
/// Operation word: manifest only, no sheet written.
pub const OP_MANIFEST: &str = "manifest";
/// Operation word: materialize panels and write the page.
pub const OP_SHEET: &str = "sheet";
/// Stable code: the board revision moved on (stale edit).
pub const STALE_BOARD_REVISION: &str = "stale_board_revision";
/// Stable code: the panel index or montage is not on the board.
pub const UNKNOWN_PANEL: &str = "unknown_panel";
/// Stable code: the caption leaves the admitted policy.
pub const INVALID_CAPTION: &str = "invalid_caption";
/// Stable code: no edit stands to undo.
pub const NOTHING_TO_UNDO: &str = "nothing_to_undo";
/// Stable code: the operation needs a built board first.
pub const BOARD_NOT_BUILT: &str = "board_not_built";
/// Stable code: the wire operation word is unknown.
pub const INVALID_OPERATION: &str = "invalid_operation";
/// Stable code: a materialized still is unavailable.
pub const STILL_UNAVAILABLE: &str = "still_unavailable";

/// Refusal of a storyboard request, with a stable [`Self::code`],
/// the document path it belongs to and the safe next action.
/// Mapped review refusals keep their stable codes.
#[derive(Clone, Debug)]
pub struct StoryboardError {
    /// Stable machine-readable code.
    pub code: &'static str,
    /// Human-readable explanation.
    pub message: String,
    /// Document path the refusal belongs to, when known.
    pub path: Option<String>,
    /// Bounded next step the caller may safely take.
    pub next_action: Option<String>,
}
impl StoryboardError {
    fn at(
        code: &'static str,
        message: impl Into<String>,
        path: impl Into<String>,
        next_action: impl Into<String>,
    ) -> Self {
        Self {
            code,
            message: message.into(),
            path: Some(path.into()),
            next_action: Some(next_action.into()),
        }
    }
    /// Provenance of a refusal: declared input judged wrong.
    pub fn provenance(&self) -> crate::planner::Provenance {
        crate::planner::Provenance::Declared
    }
}
impl fmt::Display for StoryboardError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.path {
            Some(path) => write!(f, "{}: {} ({path})", self.code, self.message),
            None => write!(f, "{}: {}", self.code, self.message),
        }
    }
}
impl std::error::Error for StoryboardError {}
impl Serialize for StoryboardError {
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
            next_action: Option<&'a str>,
        }
        Body {
            error: Detail {
                code: self.code,
                message: &self.message,
                path: self.path.as_deref(),
                next_action: self.next_action.as_deref(),
            },
        }
        .serialize(serializer)
    }
}
impl From<crate::review::ReviewError> for StoryboardError {
    fn from(error: crate::review::ReviewError) -> Self {
        Self {
            code: error.code,
            message: error.message,
            path: error.path,
            next_action: error.next_action,
        }
    }
}
impl From<crate::compare::CompareError> for StoryboardError {
    fn from(error: crate::compare::CompareError) -> Self {
        Self {
            code: error.code,
            message: error.message,
            path: error.path,
            next_action: None,
        }
    }
}
impl From<OperationError> for StoryboardError {
    fn from(error: OperationError) -> Self {
        Self {
            code: error.code,
            message: error.message,
            path: None,
            next_action: None,
        }
    }
}

/// Exact shot duration of one panel: frame count plus the
/// reduced seconds fraction at the film rate.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BoardDuration {
    /// Frames of the shot the panel belongs to.
    pub frames: u32,
    /// Seconds numerator of the exact duration fraction.
    pub seconds_numerator: u64,
    /// Seconds denominator of the exact duration fraction.
    pub seconds_denominator: u64,
    /// Duration in seconds as a float, for display only.
    pub seconds: f64,
}

/// Declared camera of a panel's shot, verbatim from the
/// document: published mode word, eye, target and field of
/// view. A caption edit never changes these values.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BoardCamera {
    /// Shot camera identifier (the shot id).
    pub shot: String,
    /// Published camera mode word (`fija`, `travelling`, ...).
    pub mode: String,
    /// Declared eye endpoint, in meters.
    pub eye: [f32; 3],
    /// Declared target point, in meters.
    pub target: [f32; 3],
    /// Vertical field of view in degrees.
    pub fov_deg: f32,
}
/// One board panel: an SAI-153 selected event enriched from
/// the declared document, plus its editable caption. Image
/// bytes never travel in this row; the still reference names
/// the permitted materialization path.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BoardPanel {
    /// Zero-based position on the board, in presentation order.
    pub index: usize,
    /// Shot the frame belongs to.
    pub shot: String,
    /// Measured subject actor.
    pub subject: String,
    /// Stable event identifier.
    pub event_id: String,
    /// Why this frame was selected (stable word).
    pub reason: String,
    /// Montage (output) frame.
    pub montage: u32,
    /// Frame inside the shot, on its local clock.
    pub local: u32,
    /// World frame sampled at this output.
    pub world: u32,
    /// Montage range `[start, end)` of the shot.
    pub shot_range: [u32; 2],
    /// Declared camera of the shot.
    pub camera: BoardCamera,
    /// Digest of the shot camera declaration.
    pub camera_digest: String,
    /// Declared shot note when present, else the world-clock
    /// position (`world frame N`). Never invented blocking.
    pub action: String,
    /// Exact duration of the shot.
    pub duration: BoardDuration,
    /// Caller-declared dialogue for this event, when named.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dialogue: Option<String>,
    /// Editable caption; defaults to the derived frame label.
    pub caption: String,
    /// Whether the caption was edited after the manifest.
    pub caption_edited: bool,
    /// Document revision every identity binds to.
    pub source_revision: String,
    /// Revision-bound evidence reference of the event.
    pub evidence_ref: String,
    /// Revision-bound still handle for materialization.
    pub still_ref: String,
    /// Pose digest of the sampled world (camera-independent).
    pub pose_digest: String,
}

/// Exact coverage claim carried over from the review: named
/// frames only. Selected stills are never interval evidence.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BoardCoverage {
    /// Always `review_selection`.
    pub kind: String,
    /// Whether every montage frame was checked (never here).
    pub covers_all_frames: bool,
    /// Whether this board satisfies a full-interval check.
    pub complete_interval_check: bool,
    /// Distinct frames backing the selection with facts.
    pub checked_frames: usize,
    /// Total montage frames of the film.
    pub total_frames: u32,
}

/// Honest per-call work accounting of the manifest build,
/// mirrored from the review preview. A manifest build
/// encodes nothing: `encodings` is always 0 here.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BoardCounters {
    /// Scene preparations in this call (0 or 1).
    pub preparations: u64,
    /// Distinct world instants resolved in this call.
    pub worlds_resolved: usize,
    /// Native projections (view checks) taken in this call.
    pub projections: usize,
    /// Stills drawn and JPEG-encoded in this call (always 0).
    pub encodings: usize,
    /// Bytes those encodings produced (always 0 here).
    pub encoded_bytes: usize,
    /// Bytes of image payload attached here (always 0).
    pub bytes_attached: usize,
    /// Source rasterizations across this session so far.
    pub rasterizations: usize,
}

/// Bounded board manifest: the eight-panel arrangement of one
/// review selection, image-free and revision-bound. Carries
/// no image payload and approves nothing.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BoardManifest {
    /// Schema identifier ([`STORYBOARD_SCHEMA`]).
    pub schema: String,
    /// Document revision every panel binds to.
    pub source_revision: String,
    /// Board revision at edit count 0 (`{source}#e0`).
    pub board_revision: String,
    /// Measured subject actor.
    pub subject: String,
    /// Exact invocation seed.
    pub seed: u64,
    /// Selection mode (`default_selection`).
    pub mode: String,
    /// Declared look of any future materialized stills.
    pub look: String,
    /// Exact coverage claim (never a full-interval pass).
    pub coverage: BoardCoverage,
    /// Panels in presentation order.
    pub panels: Vec<BoardPanel>,
    /// Candidates the limit hid from this page.
    pub omitted: Vec<crate::review::OmittedEvent>,
    /// Bounded continuation (`cursor:N`) when events remain.
    pub continuation: Option<String>,
    /// Per-call work accounting; `encodings` stays 0.
    pub counters: BoardCounters,
    /// Editing this board never approves a take (always false).
    pub approves_take: bool,
}

/// Current editable board state after caption edits: the
/// manifest panels with live captions, the rotating board
/// revision and the invalidation ledger. Materialization
/// state travels separately in [`SheetSummary`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BoardView {
    /// Schema identifier ([`STORYBOARD_SCHEMA`]).
    pub schema: String,
    /// Document revision every panel binds to.
    pub source_revision: String,
    /// Live board revision (`{source}#e{edit_count}`).
    pub board_revision: String,
    /// Net caption edits applied (undo decrements).
    pub edit_count: u32,
    /// Whether editing approves a take (always false).
    pub approves_take: bool,
    /// Panels with live captions, in presentation order.
    pub panels: Vec<BoardPanel>,
    /// Panels invalidated by edits since the manifest.
    pub invalidated_panels: Vec<usize>,
    /// Source rasterizations across this session so far.
    pub rasterizations: usize,
}

/// One board request: the editable document once, its
/// subject and seed, the page policy, and optional
/// caller-declared dialogue keyed by stable event id.
#[derive(Clone, Debug)]
pub struct StoryboardRequest {
    /// Editable rehearsal document to arrange.
    pub document: Rehearsal,
    /// Semantic actor measured as the subject (`sol`).
    pub subject: String,
    /// Exact invocation seed the document was expanded with.
    pub seed: u64,
    /// Maximum panels one page returns, `1..=8`.
    pub limit: u32,
    /// Declared look word for materialized stills.
    pub look: String,
    /// Continuation offset into the selected events.
    pub cursor: Option<u32>,
    /// Caller-declared dialogue by event id (optional).
    pub dialogue: BTreeMap<String, String>,
    /// Revision the caller expects; a mismatch refuses
    /// before any work with `stale_revision`.
    pub expected_revision: Option<String>,
}
impl StoryboardRequest {
    /// Declared input, judged before evaluation.
    pub fn provenance(&self) -> crate::planner::Provenance {
        crate::planner::Provenance::Declared
    }
}

/// One materialized panel still, cached by the session:
/// payload digest and size, with every identity key the
/// cache validates before reuse.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MaterializedStill {
    /// Zero-based panel index.
    pub panel_index: usize,
    /// Montage (output) frame drawn.
    pub montage: u32,
    /// Still handle the draw was permitted through.
    pub still_ref: String,
    /// Blake3 hex of the encoded JPEG bytes.
    pub payload_digest: String,
    /// Encoded byte count (never attached to reports).
    pub encoded_bytes: usize,
    /// Whether this call drew the still (false on warm hits).
    pub drawn_this_call: bool,
}

#[derive(Clone, Debug)]
struct CaptionHistory {
    panel_index: usize,
    previous_caption: String,
    previous_edited: bool,
    previous_edit_count: u32,
}

#[derive(Clone, Debug)]
struct BoardState {
    source_revision: String,
    panels: Vec<BoardPanel>,
    invalidated: BTreeSet<usize>,
    edit_count: u32,
    history: Vec<CaptionHistory>,
}

/// Retained storyboard state across calls (one authoring
/// session): the review session (worlds, facts, encoded
/// payloads), the editable board and the materialized-still
/// ledger. Retention is what makes warm repeats cost zero
/// rasterizations.
#[derive(Clone, Debug, Default)]
pub struct StoryboardSession {
    review: ReviewSession,
    request: Option<StoryboardRequest>,
    report: Option<crate::review::ReviewReport>,
    board: Option<BoardState>,
    materialized: BTreeMap<u32, MaterializedStill>,
    rasterizations: usize,
}
impl StoryboardSession {
    /// A fresh, empty session.
    pub fn new() -> Self {
        Self::default()
    }
    /// Source rasterizations (still draws) across this session.
    pub fn rasterizations(&self) -> usize {
        self.rasterizations
    }
    /// Live board revision, when a board stands.
    pub fn board_revision(&self) -> Option<String> {
        self.board
            .as_ref()
            .map(|board| board_revision_of(&board.source_revision, board.edit_count))
    }
}

fn board_revision_of(source_revision: &str, edit_count: u32) -> String {
    format!("{source_revision}#e{edit_count}")
}

fn default_caption(event: &SelectedEvent) -> String {
    format!("F{} · {} · {}", event.montage, event.reason, event.shot)
}

fn panel_of(
    index: usize,
    event: &SelectedEvent,
    still: &StillRef,
    source_revision: &str,
    request: &StoryboardRequest,
) -> Result<BoardPanel, StoryboardError> {
    let shot_camera = request
        .document
        .cameras
        .iter()
        .find(|camera| camera.id == event.shot)
        .ok_or_else(|| {
            StoryboardError::at(
                "invalid_document",
                format!("shot `{}` declares no camera on the board", event.shot),
                "camaras",
                "declare one camera per shot before arranging a board",
            )
        })?;
    let shot = request
        .document
        .film
        .shots
        .iter()
        .find(|shot| shot.id.as_str() == event.shot)
        .ok_or_else(|| {
            StoryboardError::at(
                "invalid_document",
                format!("panel names shot `{}` outside the film", event.shot),
                "pelicula.shots",
                "declare the panel shot in the film before arranging a board",
            )
        })?;
    let frames = shot.end.saturating_sub(shot.start);
    let exact = request.document.film.rate().time_at(u64::from(frames));
    let action = shot_camera
        .note
        .clone()
        .filter(|note| !note.trim().is_empty())
        .unwrap_or_else(|| format!("world frame {}", event.world));
    Ok(BoardPanel {
        index,
        shot: event.shot.clone(),
        subject: event.subject.clone(),
        event_id: event.event_id.clone(),
        reason: event.reason.clone(),
        montage: event.montage,
        local: event.local,
        world: event.world,
        shot_range: event.shot_range,
        camera: BoardCamera {
            shot: event.shot.clone(),
            mode: shot_camera.camera.mode.name().to_string(),
            eye: shot_camera.camera.eye,
            target: shot_camera.camera.target,
            fov_deg: shot_camera.camera.fov_deg,
        },
        camera_digest: shot_camera_digest(shot_camera),
        action,
        duration: BoardDuration {
            frames,
            seconds_numerator: u64::try_from(exact.numerator).unwrap_or(u64::MAX),
            seconds_denominator: exact.denominator,
            seconds: exact.to_f64(),
        },
        dialogue: request.dialogue.get(&event.event_id).cloned(),
        caption: default_caption(event),
        caption_edited: false,
        source_revision: source_revision.to_string(),
        evidence_ref: event.evidence_ref.clone(),
        still_ref: still.reference.clone(),
        pose_digest: event.pose_digest.clone(),
    })
}

impl StoryboardSession {
    /// Builds the image-free board manifest over one review
    /// preview. Encodes nothing (`images: 0`): the counters
    /// prove it. Rebuilding replaces the editable board and
    /// drops the materialization ledger, because every still
    /// key binds to the new arrangement.
    pub fn build_manifest(
        &mut self,
        request: &StoryboardRequest,
        ctx: &OperationContext,
    ) -> Result<BoardManifest, StoryboardError> {
        let preview = ReviewRequest {
            document: request.document.clone(),
            subject: request.subject.clone(),
            seed: request.seed,
            frames: None,
            limit: request.limit,
            images: 0,
            look: request.look.clone(),
            cursor: request.cursor,
            expected_revision: request.expected_revision.clone(),
        };
        let report = self.review.preview(&preview, ctx)?;
        let source_revision = report.revision.clone();
        let mut panels: Vec<BoardPanel> = Vec::with_capacity(report.events.len());
        for (index, event) in report.events.iter().enumerate() {
            let still = report
                .stills
                .iter()
                .find(|still| still.montage == event.montage)
                .cloned()
                .ok_or_else(|| {
                    StoryboardError::at(
                        "invalid_document",
                        format!(
                            "selected event `{}` returned no still reference",
                            event.event_id
                        ),
                        "stills",
                        "re-run the review preview against the current revision",
                    )
                })?;
            panels.push(panel_of(index, event, &still, &source_revision, request)?);
        }
        let counters = BoardCounters {
            preparations: report.counters.preparations,
            worlds_resolved: report.counters.worlds_resolved,
            projections: report.counters.projections,
            encodings: report.counters.encodings,
            encoded_bytes: report.counters.encoded_bytes,
            bytes_attached: report.counters.bytes_attached,
            rasterizations: self.rasterizations,
        };
        let manifest = BoardManifest {
            schema: STORYBOARD_SCHEMA.to_string(),
            source_revision: source_revision.clone(),
            board_revision: board_revision_of(&source_revision, 0),
            subject: request.subject.clone(),
            seed: request.seed,
            mode: report.mode.to_string(),
            look: request.look.clone(),
            coverage: BoardCoverage {
                kind: report.coverage.kind.to_string(),
                covers_all_frames: report.coverage.covers_all_frames,
                complete_interval_check: report.coverage.complete_interval_check,
                checked_frames: report.coverage.checked_frames,
                total_frames: report.coverage.total_frames,
            },
            panels: panels.clone(),
            omitted: report.omitted.clone(),
            continuation: report.continuation.clone(),
            counters,
            approves_take: false,
        };
        self.request = Some(request.clone());
        self.report = Some(report);
        self.board = Some(BoardState {
            source_revision,
            panels,
            invalidated: BTreeSet::new(),
            edit_count: 0,
            history: Vec::new(),
        });
        self.materialized.clear();
        Ok(manifest)
    }

    /// Current editable board view, when a board stands.
    pub fn view(&self) -> Result<BoardView, StoryboardError> {
        let board = self.board.as_ref().ok_or_else(|| {
            StoryboardError::at(
                BOARD_NOT_BUILT,
                "no board stands in this session",
                "board",
                "build a board manifest first",
            )
        })?;
        Ok(BoardView {
            schema: STORYBOARD_SCHEMA.to_string(),
            source_revision: board.source_revision.clone(),
            board_revision: board_revision_of(&board.source_revision, board.edit_count),
            edit_count: board.edit_count,
            approves_take: false,
            panels: board.panels.clone(),
            invalidated_panels: board.invalidated.iter().copied().collect(),
            rasterizations: self.rasterizations,
        })
    }

    fn panel(&self, panel_index: usize) -> Result<&BoardPanel, StoryboardError> {
        let board = self.board.as_ref().ok_or_else(|| {
            StoryboardError::at(
                BOARD_NOT_BUILT,
                "no board stands in this session",
                "board",
                "build a board manifest first",
            )
        })?;
        board.panels.get(panel_index).ok_or_else(|| {
            StoryboardError::at(
                UNKNOWN_PANEL,
                format!(
                    "panel {panel_index} is outside the board's {} panel(s)",
                    board.panels.len()
                ),
                "panel",
                format!("name a panel in 0..{}", board.panels.len()),
            )
        })
    }

    fn check_board_revision(&self, expected: &str) -> Result<(), StoryboardError> {
        let current = self.board_revision().ok_or_else(|| {
            StoryboardError::at(
                BOARD_NOT_BUILT,
                "no board stands in this session",
                "board",
                "build a board manifest first",
            )
        })?;
        if expected != current {
            return Err(StoryboardError::at(
                STALE_BOARD_REVISION,
                format!("the edit binds board revision {expected}, but the board is at {current}"),
                "expected_board_revision",
                "re-read the board view and edit against its board_revision",
            ));
        }
        Ok(())
    }

    /// Edits one caption against the live board revision.
    /// Only that panel and the page are invalidated; camera,
    /// pose and raw still keys stay byte-identical, and no
    /// rasterization happens. Editing approves nothing.
    pub fn edit_caption(
        &mut self,
        panel_index: usize,
        caption: &str,
        expected_board_revision: &str,
    ) -> Result<BoardView, StoryboardError> {
        self.check_board_revision(expected_board_revision)?;
        if caption.chars().count() > MAX_CAPTION_CHARS {
            return Err(StoryboardError::at(
                INVALID_CAPTION,
                format!(
                    "caption carries {} characters over the {MAX_CAPTION_CHARS} cap",
                    caption.chars().count()
                ),
                "caption",
                format!("name a caption of at most {MAX_CAPTION_CHARS} characters"),
            ));
        }
        let _ = self.panel(panel_index)?;
        let board = self.board.as_mut().expect("checked above");
        let panel = &mut board.panels[panel_index];
        board.history.push(CaptionHistory {
            panel_index,
            previous_caption: panel.caption.clone(),
            previous_edited: panel.caption_edited,
            previous_edit_count: board.edit_count,
        });
        panel.caption = caption.to_string();
        panel.caption_edited = true;
        board.edit_count += 1;
        board.invalidated.insert(panel_index);
        self.view()
    }

    /// Undoes the last caption edit, restoring its caption
    /// and the earlier board revision. The undone panel and
    /// the page are invalidated again; still keys survive.
    pub fn undo_caption(
        &mut self,
        expected_board_revision: &str,
    ) -> Result<BoardView, StoryboardError> {
        self.check_board_revision(expected_board_revision)?;
        let board = self.board.as_mut().expect("checked above");
        let history = board.history.pop().ok_or_else(|| {
            StoryboardError::at(
                NOTHING_TO_UNDO,
                "no caption edit stands to undo",
                "undo",
                "edit a caption first, then undo it against the live board revision",
            )
        })?;
        let panel = &mut board.panels[history.panel_index];
        panel.caption = history.previous_caption;
        panel.caption_edited = history.previous_edited;
        board.edit_count = history.previous_edit_count;
        board.invalidated.insert(history.panel_index);
        self.view()
    }

    /// Panel index of one montage frame on the live board.
    pub fn panel_index_of_montage(&self, montage: u32) -> Result<usize, StoryboardError> {
        let board = self.board.as_ref().ok_or_else(|| {
            StoryboardError::at(
                BOARD_NOT_BUILT,
                "no board stands in this session",
                "board",
                "build a board manifest first",
            )
        })?;
        board
            .panels
            .iter()
            .find(|panel| panel.montage == montage)
            .map(|panel| panel.index)
            .ok_or_else(|| {
                StoryboardError::at(
                    UNKNOWN_PANEL,
                    format!("montage {montage} is not a panel of this board"),
                    "materialize",
                    "name a montage frame the manifest returned",
                )
            })
    }

    /// Materializes one panel through its permitted still
    /// reference: the retained report must resolve the handle
    /// (foreign and stale handles refuse with the review
    /// codes), then exactly one still is drawn and encoded
    /// and cached by montage with its identity keys. A warm
    /// repeat under unchanged keys draws nothing.
    pub fn materialize(
        &mut self,
        panel_index: usize,
        ctx: &OperationContext,
    ) -> Result<MaterializedStill, StoryboardError> {
        let panel = self.panel(panel_index)?.clone();
        if let Some(cached) = self.materialized.get(&panel.montage)
            && cached.still_ref == panel.still_ref
            && cached.panel_index == panel_index
        {
            let mut hit = cached.clone();
            hit.drawn_this_call = false;
            return Ok(hit);
        }
        let report = self.report.as_ref().ok_or_else(|| {
            StoryboardError::at(
                BOARD_NOT_BUILT,
                "no review report stands to permit a still reference",
                "board",
                "build a board manifest first",
            )
        })?;
        report.inspect(&panel.still_ref)?;
        let retained = self.request.clone().ok_or_else(|| {
            StoryboardError::at(
                BOARD_NOT_BUILT,
                "no board request stands in this session",
                "board",
                "build a board manifest first",
            )
        })?;
        let preview = ReviewRequest {
            document: retained.document,
            subject: retained.subject,
            seed: retained.seed,
            frames: Some(vec![panel.montage]),
            limit: MAX_BOARD_PANELS,
            images: 1,
            look: retained.look,
            cursor: None,
            expected_revision: Some(panel.source_revision.clone()),
        };
        let drawn = self.review.preview(&preview, ctx)?;
        let still = drawn
            .stills
            .iter()
            .find(|still| still.montage == panel.montage)
            .ok_or_else(|| {
                StoryboardError::at(
                    STILL_UNAVAILABLE,
                    format!("montage {} drew no still", panel.montage),
                    "materialize",
                    "re-run the preview against the current revision",
                )
            })?;
        let digest = still.payload_digest.clone().ok_or_else(|| {
            StoryboardError::at(
                STILL_UNAVAILABLE,
                format!("montage {} encoded no payload digest", panel.montage),
                "materialize",
                "re-run the preview against the current revision",
            )
        })?;
        if self
            .review
            .encoded_payload(panel.montage, &digest)
            .is_none()
        {
            return Err(StoryboardError::at(
                STILL_UNAVAILABLE,
                format!(
                    "encoded bytes for montage {} are not retained by the session",
                    panel.montage
                ),
                "materialize",
                "materialize through this session; payloads never travel in reports",
            ));
        }
        self.rasterizations += 1;
        let done = MaterializedStill {
            panel_index,
            montage: panel.montage,
            still_ref: panel.still_ref.clone(),
            payload_digest: digest,
            encoded_bytes: still.encoded_bytes,
            drawn_this_call: true,
        };
        self.materialized.insert(panel.montage, done.clone());
        Ok(done)
    }

    /// SAI-182 additive extension (read-only): encoded JPEG
    /// bytes of one materialized panel still, retained by
    /// this session. The animatic encoder decodes these
    /// held stills instead of drawing the scene again;
    /// payloads still never travel in reports.
    pub fn encoded_still_bytes(&self, panel_index: usize) -> Result<&[u8], StoryboardError> {
        let panel = self.panel(panel_index)?.clone();
        let still = self.materialized.get(&panel.montage).ok_or_else(|| {
            StoryboardError::at(
                STILL_UNAVAILABLE,
                format!("panel {panel_index} is not materialized in this session"),
                "materialize",
                "materialize the panel in this session before reading its bytes",
            )
        })?;
        self.review
            .encoded_payload(panel.montage, &still.payload_digest)
            .ok_or_else(|| {
                StoryboardError::at(
                    STILL_UNAVAILABLE,
                    format!(
                        "encoded bytes for panel {panel_index} are not retained by the session"
                    ),
                    "materialize",
                    "materialize through this session; payloads never travel in reports",
                )
            })
    }

    /// SAI-182 additive extension (read-only): total montage
    /// frames of the retained review report, when a board
    /// stands. The animatic manifest covers exactly this
    /// interval.
    pub fn total_frames(&self) -> Option<u32> {
        self.report
            .as_ref()
            .map(|report| report.coverage.total_frames)
    }

    /// Materialized ledger entry of one panel, when drawn.
    pub fn materialized(&self, panel_index: usize) -> Option<&MaterializedStill> {
        let panel = self.board.as_ref()?.panels.get(panel_index)?;
        self.materialized.get(&panel.montage)
    }
}

/// One panel line of a sheet summary: identity, still handle
/// and payload digest when materialized.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct SheetPanelSummary {
    /// Zero-based panel index.
    pub index: usize,
    /// Montage (output) frame.
    pub montage: u32,
    /// Revision-bound still handle.
    pub still_ref: String,
    /// Blake3 hex of the JPEG bytes, when materialized.
    pub payload_digest: Option<String>,
    /// Whether the panel still stands materialized.
    pub materialized: bool,
}

/// Bounded result of a sheet export: board and source
/// revisions, per-panel materialization, invalidated panels
/// and honest rasterization counters.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct SheetSummary {
    /// Schema identifier ([`STORYBOARD_SCHEMA`]).
    pub schema: String,
    /// Document revision every panel binds to.
    pub source_revision: String,
    /// Live board revision at export.
    pub board_revision: String,
    /// Net caption edits applied.
    pub edit_count: u32,
    /// Editing/exporting approves a take (always false).
    pub approves_take: bool,
    /// Destination path, when the caller names one.
    pub output: Option<String>,
    /// Panels in presentation order.
    pub panels: Vec<SheetPanelSummary>,
    /// Panels invalidated by edits since the manifest.
    pub invalidated_panels: Vec<usize>,
    /// Source rasterizations across this session so far.
    pub rasterizations: usize,
}

fn escape_html(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            other => out.push(other),
        }
    }
    out
}

impl StoryboardSession {
    /// Summary of the current board for a sheet export.
    pub fn sheet_summary(&self, output: Option<String>) -> Result<SheetSummary, StoryboardError> {
        let view = self.view()?;
        let panels = view
            .panels
            .iter()
            .map(|panel| {
                let hit = self.materialized.get(&panel.montage);
                SheetPanelSummary {
                    index: panel.index,
                    montage: panel.montage,
                    still_ref: panel.still_ref.clone(),
                    payload_digest: hit.map(|hit| hit.payload_digest.clone()),
                    materialized: hit.is_some(),
                }
            })
            .collect();
        Ok(SheetSummary {
            schema: STORYBOARD_SCHEMA.to_string(),
            source_revision: view.source_revision,
            board_revision: view.board_revision,
            edit_count: view.edit_count,
            approves_take: false,
            output,
            panels,
            invalidated_panels: view.invalidated_panels,
            rasterizations: self.rasterizations,
        })
    }

    /// Exports the printable offline page: one self-contained
    /// HTML file, panels in manifest order, materialized
    /// stills embedded, captions visible, frame-to-panel
    /// anchors linking the index to each figure. Composing
    /// the page draws nothing new; unmaterialized panels
    /// render as references, never fabricated images.
    pub fn export_sheet(&self) -> Result<String, StoryboardError> {
        let view = self.view()?;
        let omitted = self
            .report
            .as_ref()
            .map_or(0, |report| report.omitted.len());
        let mut figures = String::new();
        for panel in &view.panels {
            let hit = self.materialized.get(&panel.montage);
            let image = match hit {
                Some(still) => {
                    let bytes = self
                        .review
                        .encoded_payload(panel.montage, &still.payload_digest)
                        .ok_or_else(|| {
                            StoryboardError::at(
                                STILL_UNAVAILABLE,
                                format!(
                                    "panel {} (montage {}) lost its encoded bytes",
                                    panel.index, panel.montage
                                ),
                                "sheet",
                                "materialize the panel again in this session",
                            )
                        })?;
                    format!(
                        "<img alt=\"Panel {} — montage frame {}\" src=\"data:image/jpeg;base64,{}\">",
                        panel.index + 1,
                        panel.montage,
                        STANDARD.encode(bytes)
                    )
                }
                None => {
                    "<div class=\"pending\" data-materialized=\"false\">Reference only — not materialized</div>"
                        .to_string()
                }
            };
            let dialogue = panel.dialogue.as_ref().map_or_else(String::new, |text| {
                format!(
                    "<span class=\"dialogue\">&ldquo;{}&rdquo;</span>",
                    escape_html(text)
                )
            });
            figures.push_str(&format!(
                "<figure class=\"panel\" id=\"panel-{}\" data-panel=\"{}\" data-montage=\"{}\" data-materialized=\"{}\">\n{image}\n<figcaption><strong class=\"caption\">{}</strong>{dialogue}<span class=\"meta\">{} · {} · {} · F{} L{} W{} · camera {} · {:.2}s · {}</span><span class=\"ref\">{}</span></figcaption>\n</figure>\n",
                panel.index,
                panel.index,
                panel.montage,
                hit.is_some(),
                escape_html(&panel.caption),
                escape_html(&panel.shot),
                escape_html(&panel.event_id),
                escape_html(&panel.reason),
                panel.montage,
                panel.local,
                panel.world,
                escape_html(&panel.camera.mode),
                panel.duration.seconds,
                escape_html(&panel.action),
                escape_html(&panel.still_ref),
            ));
        }
        let nav: Vec<String> = view
            .panels
            .iter()
            .map(|panel| {
                format!(
                    "<li><a href=\"#panel-{}\">Panel {} — F{}</a></li>",
                    panel.index,
                    panel.index + 1,
                    panel.montage
                )
            })
            .collect();
        Ok(format!(
            "<!doctype html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n<title>Storyboard</title>\n<style>body{{font-family:system-ui,sans-serif;margin:2rem;color:#111}}main{{display:grid;grid-template-columns:1fr 1fr;gap:1.5rem}}figure.panel{{margin:0;border:1px solid #999;padding:.5rem;break-inside:avoid}}figure.panel img{{width:100%;height:auto;display:block}}figcaption .caption{{display:block;font-size:1.05rem;margin:.4rem 0}}figcaption .meta,figcaption .ref{{display:block;color:#444;font-size:.85rem}}figcaption .dialogue{{display:block;font-style:italic;margin:.2rem 0}}.pending{{border:2px dashed #999;padding:2rem;text-align:center;color:#555}}@media print{{body{{margin:1cm}}nav{{display:none}}}}</style>\n</head>\n<body>\n<header><h1>Storyboard</h1><p>Source revision {}</p><p>Selected stills only — not a full-interval check. {omitted} event(s) omitted by the panel limit.</p><nav><ol>{}</ol></nav></header>\n<main>\n{figures}</main>\n</body>\n</html>\n",
            escape_html(&view.source_revision),
            nav.join("")
        ))
    }
}

/// One caption edit named by panel index, applied against
/// the live board revision inside one invocation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CaptionEdit {
    /// Zero-based panel index to caption.
    pub panel: usize,
    /// Replacement caption text (bounded by policy).
    pub caption: String,
}

/// Bounded plan decoded from one wire request: which
/// operation, which panels to materialize, which caption
/// edits to apply (and whether to undo the last one).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BoardPlan {
    /// `manifest` or `sheet` ([`OP_MANIFEST`], [`OP_SHEET`]).
    pub operation: String,
    /// Montage frames to materialize; `None` means every
    /// panel when the operation is `sheet`.
    pub materialize: Option<Vec<u32>>,
    /// Caption edits applied in order after the build.
    pub edits: Vec<CaptionEdit>,
    /// Undo the last edit/history entry after applying edits.
    pub undo_last: bool,
}

/// One `storyboard` wire request: either an editable
/// rehearsal document or an installed orrery plan wire, plus
/// page policy, optional dialogue, operation and edits.
/// Unknown fields refuse at deserialization, naming the
/// field. Read from stdin (`storyboard -`) or a file.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StoryboardWireRequest {
    /// Editable rehearsal document, when named.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub document: Option<Rehearsal>,
    /// Installed orrery plan wire, when named instead.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub orrery_plan: Option<OrreryPlanWire>,
    /// Measured subject actor (document form; the plan wire
    /// carries its own).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subject: Option<String>,
    /// Exact seed (document form).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seed: Option<u64>,
    /// Maximum panels one page returns (default 8).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u32>,
    /// Continuation offset for the default selection.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor: Option<u32>,
    /// Declared look word (default `neutral`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub look: Option<String>,
    /// Revision the caller expects.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_revision: Option<String>,
    /// Caller-declared dialogue by stable event id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dialogue: Option<BTreeMap<String, String>>,
    /// Operation word: `manifest` (default) or `sheet`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub operation: Option<String>,
    /// Montage frames to materialize for a sheet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub materialize: Option<Vec<u32>>,
    /// Caption edits applied in order after the build.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub edits: Vec<CaptionEdit>,
    /// Undo the last caption edit after applying edits.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub undo_last: Option<bool>,
}
impl StoryboardWireRequest {
    /// Resolves the wire request into the native request and
    /// plan. The orrery plan expands through compare's wire
    /// reader (SAI-152); no second expansion exists here.
    pub fn into_native(self) -> Result<(StoryboardRequest, BoardPlan), StoryboardError> {
        let (document, subject, seed) = match (self.document, self.orrery_plan) {
            (Some(document), None) => {
                let subject = self.subject.ok_or_else(|| {
                    StoryboardError::at(
                        "invalid_plan_wire",
                        "a document board names its measured subject",
                        "subject",
                        "declare subject and seed alongside the document",
                    )
                })?;
                let seed = self.seed.ok_or_else(|| {
                    StoryboardError::at(
                        "invalid_plan_wire",
                        "a document board names its exact seed",
                        "seed",
                        "declare subject and seed alongside the document",
                    )
                })?;
                (document, subject, seed)
            }
            (None, Some(wire)) => {
                let plan = orrery_plan_from_wire(&wire)?;
                (plan.document, plan.subject, plan.seed)
            }
            (Some(_), Some(_)) => {
                return Err(StoryboardError::at(
                    "invalid_plan_wire",
                    "name either document or orrery_plan, not both",
                    "orrery_plan",
                    "send one source per board request",
                ));
            }
            (None, None) => {
                return Err(StoryboardError::at(
                    "invalid_plan_wire",
                    "a board request names no source",
                    "document",
                    "send a document or an orrery_plan wire",
                ));
            }
        };
        let operation = self.operation.unwrap_or_else(|| OP_MANIFEST.to_string());
        if operation != OP_MANIFEST && operation != OP_SHEET {
            return Err(StoryboardError::at(
                INVALID_OPERATION,
                format!(
                    "unknown operation `{operation}`; permitted choices: {OP_MANIFEST}, {OP_SHEET}"
                ),
                "operation",
                format!("name operation as {OP_MANIFEST} or {OP_SHEET}"),
            ));
        }
        Ok((
            StoryboardRequest {
                document,
                subject,
                seed,
                limit: self.limit.unwrap_or(MAX_BOARD_PANELS),
                look: self.look.unwrap_or_else(|| "neutral".to_string()),
                cursor: self.cursor,
                dialogue: self.dialogue.unwrap_or_default(),
                expected_revision: self.expected_revision,
            },
            BoardPlan {
                operation,
                materialize: self.materialize,
                edits: self.edits,
                undo_last: self.undo_last.unwrap_or(false),
            },
        ))
    }
}

/// Applies one decoded plan to a built board: caption edits
/// in order (each against the live board revision), then the
/// optional undo, then panel materialization for a sheet.
/// Materialization names montage frames; unknown frames
/// refuse before any draw beyond those already named.
pub fn apply_plan(
    session: &mut StoryboardSession,
    plan: &BoardPlan,
    ctx: &OperationContext,
) -> Result<(), StoryboardError> {
    for edit in &plan.edits {
        let revision = session.board_revision().ok_or_else(|| {
            StoryboardError::at(
                BOARD_NOT_BUILT,
                "no board stands in this session",
                "board",
                "build a board manifest first",
            )
        })?;
        session.edit_caption(edit.panel, &edit.caption, &revision)?;
    }
    if plan.undo_last {
        let revision = session.board_revision().ok_or_else(|| {
            StoryboardError::at(
                BOARD_NOT_BUILT,
                "no board stands in this session",
                "board",
                "build a board manifest first",
            )
        })?;
        session.undo_caption(&revision)?;
    }
    if plan.operation == OP_SHEET {
        let montages = match &plan.materialize {
            Some(montages) => montages.clone(),
            None => session
                .view()?
                .panels
                .iter()
                .map(|panel| panel.montage)
                .collect(),
        };
        let mut seen: BTreeSet<u32> = BTreeSet::new();
        for montage in montages {
            if !seen.insert(montage) {
                continue;
            }
            let panel_index = session.panel_index_of_montage(montage)?;
            session.materialize(panel_index, ctx)?;
        }
    }
    Ok(())
}
