//! Two-page comic layout over storyboard panels (SAI-188):
//! a typed, vector-only page recipe consuming the stable
//! [`BoardPanel`](crate::storyboard::BoardPanel) references
//! SAI-177 already publishes (shot, subject, event, still
//! handle, pose digest, source revision) and arranging them
//! — never re-selecting or re-drawing them — into two
//! self-contained pages with explicit reading order, crop
//! transforms, gutters, lettering and speech tails anchored
//! in page coordinates to the caller-declared speaker.
//!
//! The layout is image-free and draw-free: it references
//! stills, it never renders a pose or encodes a still, so a
//! balloon edit reflows only its page with zero new pose or
//! still renders. Glyph bounds come from a declared
//! deterministic text measurer ([`MEASURER`]), an honest
//! estimate — not font shaping — and every result says so.
//! Optional ink/halftone decoration is local CSS treatment
//! only: it cannot certify any fact about the source shot
//! ([`ComicLayout::certifies_source_shot`] is always false).
//! Untrusted text is escaped on export, external resources
//! are refused, and failures name the page and panel by
//! opaque reference only.
use crate::storyboard::{BoardPanel, BoardView};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fmt;

/// Schema identifier of a comic-pages layout.
pub const COMIC_SCHEMA: &str = "saiakera.comic.v1";
/// Published recipe id (registered in `discovery::RECIPES`).
pub const RECIPE_ID: &str = "orrery-comic-pages";
/// Declared glyph measurer: deterministic estimate, not
/// font shaping. Stated on every balloon so no bound is
/// presented as shaped truth.
pub const MEASURER: &str = "declared_estimate_v1";
/// Panels per page (2x2 grid).
pub const PANELS_PER_PAGE: usize = 4;
/// Panels the two-page recipe places.
pub const PANELS_TOTAL: usize = 8;
/// Maximum characters one balloon may carry.
pub const MAX_BALLOON_CHARS: usize = 600;
/// Print trim width in points (A4).
pub const TRIM_W_PT: f64 = 595.28;
/// Print trim height in points (A4).
pub const TRIM_H_PT: f64 = 841.89;
/// Bleed allowance in points (3 mm).
pub const BLEED_PT: f64 = 8.5;
/// Safe-area inset in points from the trim edge.
pub const SAFE_INSET_PT: f64 = 36.0;
/// Gutter between panels in points.
pub const GUTTER_PT: f64 = 18.0;
/// Balloon lettering size at print scale, in points.
pub const FONT_SIZE_PT: f64 = 11.0;
/// Scale of the half-size preview export.
pub const PREVIEW_SCALE: f64 = 0.5;
/// Stable code: the source revision moved on (stale bind).
pub const STALE_SOURCE_REVISION: &str = "stale_source_revision";
/// Stable code: the comic revision moved on (stale edit).
pub const STALE_COMIC_REVISION: &str = "stale_comic_revision";
/// Stable code: an external resource is not admitted.
pub const UNSAFE_EXTERNAL_RESOURCE: &str = "unsafe_external_resource";
/// Stable code: dialogue names no declared speaker.
pub const UNKNOWN_SPEAKER: &str = "unknown_speaker";
/// Stable code: a declaration leaves the admitted policy.
pub const INVALID_DECLARATION: &str = "invalid_declaration";
/// Stable code: fewer panels than the two-page recipe needs.
pub const INSUFFICIENT_PANELS: &str = "insufficient_panels";
/// Stable code: no comic layout stands in this session.
pub const COMIC_NOT_BUILT: &str = "comic_not_built";
/// Stable code: no balloon edit stands to undo.
pub const NOTHING_TO_UNDO: &str = "nothing_to_undo";
/// Stable code: the panel owns no editable balloon/speaker.
pub const UNKNOWN_BALLOON: &str = "unknown_balloon";
/// Stable code: the wire operation word is unknown.
pub const INVALID_OPERATION: &str = "invalid_operation";
/// Operation word: layout JSON only, no page written.
pub const OP_LAYOUT: &str = "layout";
/// Operation word: materialize stills and write the pages.
pub const OP_EXPORT: &str = "export";

/// Axis-aligned rectangle in page points (or, panel-relative,
/// in unit space when named `*_rel`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Rect {
    /// Left edge.
    pub x: f64,
    /// Top edge.
    pub y: f64,
    /// Width.
    pub w: f64,
    /// Height.
    pub h: f64,
}
impl Rect {
    pub fn new(x: f64, y: f64, w: f64, h: f64) -> Self {
        Self { x, y, w, h }
    }
    /// Right edge (`x + w`).
    pub fn right(&self) -> f64 {
        self.x + self.w
    }
    /// Bottom edge (`y + h`).
    pub fn bottom(&self) -> f64 {
        self.y + self.h
    }
    /// Whether the rectangle has positive area.
    pub fn is_positive(&self) -> bool {
        self.w > 0.0 && self.h > 0.0 && self.w.is_finite() && self.h.is_finite()
    }
    /// Whether `other` lies inside `self` (inclusive edges).
    pub fn contains(&self, other: &Rect) -> bool {
        other.x >= self.x
            && other.y >= self.y
            && other.right() <= self.right()
            && other.bottom() <= self.bottom()
    }
    /// Overlap area with `other` (0 when disjoint).
    pub fn overlap_area(&self, other: &Rect) -> f64 {
        let w = (self.right().min(other.right()) - self.x.max(other.x)).max(0.0);
        let h = (self.bottom().min(other.bottom()) - self.y.max(other.y)).max(0.0);
        w * h
    }
    /// Whether the rectangles overlap with positive area.
    pub fn overlaps(&self, other: &Rect) -> bool {
        self.overlap_area(other) > 0.0
    }
    /// Rectangle scaled about the page origin by `scale`.
    pub fn scaled(&self, scale: f64) -> Rect {
        Rect::new(
            self.x * scale,
            self.y * scale,
            self.w * scale,
            self.h * scale,
        )
    }
}

/// Opaque page reference: binds the source revision and the
/// page number, revealing neither paths nor source text.
pub fn page_ref(source_revision: &str, page_number: usize) -> String {
    let digest = blake3::hash(format!("{source_revision}|page|{page_number}").as_bytes())
        .to_hex()
        .to_string();
    format!("sai-comic-page/v1:{}", &digest[..16])
}

/// Opaque panel reference over its stable still identity.
pub fn panel_ref(panel: &BoardPanel) -> String {
    let digest = blake3::hash(format!("{}|{}", panel.still_ref, panel.event_id).as_bytes())
        .to_hex()
        .to_string();
    format!("sai-comic-panel/v1:{}", &digest[..16])
}

/// Refusal of a comic-pages request, with a stable code, the
/// failing page and panel by opaque reference (never a raw
/// path, URL or source revision), and the safe next action.
#[derive(Clone, Debug)]
pub struct ComicError {
    /// Stable machine-readable code.
    pub code: &'static str,
    /// Human-readable explanation.
    pub message: String,
    /// Opaque reference of the failing page, when located.
    pub page_ref: Option<String>,
    /// Opaque reference of the failing panel, when located.
    pub panel_ref: Option<String>,
    /// Bounded next step the caller may safely take.
    pub next_action: Option<String>,
}
impl ComicError {
    fn at(
        code: &'static str,
        message: impl Into<String>,
        page_ref: Option<String>,
        panel_ref: Option<String>,
        next_action: impl Into<String>,
    ) -> Self {
        Self {
            code,
            message: message.into(),
            page_ref,
            panel_ref,
            next_action: Some(next_action.into()),
        }
    }
    /// Provenance of a refusal: declared input judged wrong.
    pub fn provenance(&self) -> crate::planner::Provenance {
        crate::planner::Provenance::Declared
    }
}
impl fmt::Display for ComicError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match (&self.page_ref, &self.panel_ref) {
            (Some(page), Some(panel)) => {
                write!(
                    f,
                    "{}: {} (page {page}, panel {panel})",
                    self.code, self.message
                )
            }
            (Some(page), None) => write!(f, "{}: {} (page {page})", self.code, self.message),
            (None, Some(panel)) => write!(f, "{}: {} (panel {panel})", self.code, self.message),
            (None, None) => write!(f, "{}: {}", self.code, self.message),
        }
    }
}
impl std::error::Error for ComicError {}
impl Serialize for ComicError {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        #[derive(Serialize)]
        struct Body<'a> {
            error: Detail<'a>,
        }
        #[derive(Serialize)]
        struct Detail<'a> {
            code: &'a str,
            message: &'a str,
            page_ref: Option<&'a str>,
            panel_ref: Option<&'a str>,
            next_action: Option<&'a str>,
        }
        Body {
            error: Detail {
                code: self.code,
                message: &self.message,
                page_ref: self.page_ref.as_deref(),
                panel_ref: self.panel_ref.as_deref(),
                next_action: self.next_action.as_deref(),
            },
        }
        .serialize(serializer)
    }
}
impl From<crate::storyboard::StoryboardError> for ComicError {
    fn from(error: crate::storyboard::StoryboardError) -> Self {
        Self {
            code: match error.code {
                crate::storyboard::STALE_BOARD_REVISION => STALE_SOURCE_REVISION,
                other => other,
            },
            message: error.message,
            page_ref: None,
            panel_ref: None,
            next_action: error.next_action,
        }
    }
}

/// Caller-declared speaker of one panel's dialogue: the
/// speaker identity, its anchor inside the panel image
/// (unit space) and the protected face region the lettering
/// must not cover (unit space). Nothing here is inferred:
/// an undeclared speaker anchors no tail.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SpeakerDecl {
    /// Declared speaker identity (actor/subject id).
    pub speaker: String,
    /// Anchor point `[x, y]` in panel-relative unit space.
    pub anchor: [f64; 2],
    /// Protected face rectangle in panel-relative unit
    /// space (`x, y, w, h`), when declared.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub protected_face: Option<Rect>,
    /// External resource the caller asks to place, if any.
    /// No external resource is admitted: any value refuses
    /// as `unsafe_external_resource` and is never fetched.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub external_ref: Option<String>,
}

/// One comic-pages request over an already-built board view:
/// the speakers and dialogue overrides keyed by stable
/// event id, the optional local ink/halftone decoration and
/// the source revision the caller expects to bind to.
#[derive(Clone, Debug, Default)]
pub struct ComicRequest {
    /// Revision the caller expects; a mismatch refuses
    /// before layout with `stale_source_revision`.
    pub expected_source_revision: Option<String>,
    /// Declared speakers by stable event id.
    pub speakers: BTreeMap<String, SpeakerDecl>,
    /// Declared dialogue by stable event id; overrides the
    /// board panel dialogue when both name the event.
    pub dialogue: BTreeMap<String, String>,
    /// External resources by stable event id (trap door):
    /// every non-empty value refuses unsafe, never fetched.
    pub external_refs: BTreeMap<String, String>,
    /// Local ink treatment (decorative only).
    pub ink: bool,
    /// Local halftone dot decoration (decorative only).
    pub halftone: bool,
}
impl ComicRequest {
    /// Declared input, judged before evaluation.
    pub fn provenance(&self) -> crate::planner::Provenance {
        crate::planner::Provenance::Declared
    }
}

/// Crop transform of one placed panel: the full still
/// (`source`, unit space) drawn into its page `dest` rect,
/// clipped to that rect. Scale/translate map source unit
/// coordinates into page points.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CropTransform {
    /// Source rectangle in still unit space (always full).
    pub source: Rect,
    /// Destination rectangle in page points.
    pub dest: Rect,
    /// Clip rectangle in page points (the destination).
    pub clip: Rect,
    /// Horizontal scale (page points per unit).
    pub scale_x: f64,
    /// Vertical scale (page points per unit).
    pub scale_y: f64,
    /// Horizontal translation (page points).
    pub translate_x: f64,
    /// Vertical translation (page points).
    pub translate_y: f64,
}

/// One panel placed on a page: the storyboard identity
/// verbatim (shot, original subject id, event, still handle,
/// pose digest, source revision) plus its page geometry.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PlacedPanel {
    /// One-based reading order across both pages.
    pub reading_order: usize,
    /// One-based page number.
    pub page: usize,
    /// Zero-based board panel index.
    pub panel_index: usize,
    /// Stable event identifier (from the board).
    pub event_id: String,
    /// Shot the frame belongs to (from the board).
    pub shot: String,
    /// Original subject identity, reused unchanged.
    pub subject: String,
    /// Montage (output) frame of the panel (from the board).
    pub montage: u32,
    /// Revision-bound still handle (from the board).
    pub still_ref: String,
    /// Pose digest of the sampled world (from the board).
    pub pose_digest: String,
    /// Document revision the panel binds to.
    pub source_revision: String,
    /// Editable board caption, carried for reference.
    pub caption: String,
    /// Opaque panel reference.
    pub panel_ref: String,
    /// Destination rectangle in page points.
    pub dest: Rect,
    /// Crop transform of the still into `dest`.
    pub crop: CropTransform,
}

/// Speech tail in page coordinates: from the balloon edge
/// nearest the anchor to the declared speaker anchor.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SpeechTail {
    /// Declared speaker identity.
    pub speaker: String,
    /// Point on the balloon edge, page points.
    pub from: [f64; 2],
    /// Speaker anchor point, page points.
    pub to: [f64; 2],
}

/// One bounded placement alternative for a balloon, with
/// the collision verdicts that admitted or refused it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BalloonAlternative {
    /// Candidate balloon rectangle, page points.
    pub rect: Rect,
    /// Whether it covers the protected face region.
    pub collides_face: bool,
    /// Whether it leaves the page safe area.
    pub exceeds_safe_area: bool,
    /// Whether it leaves the trim (into/past bleed).
    pub exceeds_trim: bool,
    /// Whether it covers an accepted balloon on the page.
    pub collides_balloon: bool,
    /// Whether this candidate was accepted.
    pub accepted: bool,
}

/// One lettered balloon: the full declared text intact,
/// its wrapped lines, glyph bounds (estimated by
/// [`MEASURER`]), page rectangle, anchored tail, placement
/// status and every bounded alternative considered.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Balloon {
    /// Zero-based board panel index.
    pub panel_index: usize,
    /// Stable event identifier.
    pub event_id: String,
    /// Declared speaker identity.
    pub speaker: String,
    /// Full balloon text, intact (never truncated).
    pub text: String,
    /// Wrapped lines under the declared measurer.
    pub lines: Vec<String>,
    /// Balloon rectangle in page points.
    pub rect: Rect,
    /// Glyph bounds (text area inside the padding).
    pub glyph_bounds: Rect,
    /// Lettering size at print scale, in points.
    pub font_size_pt: f64,
    /// Measurer that produced the bounds.
    pub measurer: String,
    /// Speech tail anchored to the declared speaker.
    pub tail: SpeechTail,
    /// Speaker anchor in page points.
    pub anchor_page: [f64; 2],
    /// `placed` or `overflow` (located, text intact).
    pub status: String,
    /// Every bounded candidate considered, in order.
    pub alternatives: Vec<BalloonAlternative>,
}

/// One laid-out page: trim/bleed/safe geometry, placed
/// panels, explicit gutters and its balloons.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ComicPage {
    /// One-based page number.
    pub page: usize,
    /// Opaque page reference.
    pub page_ref: String,
    /// Paper preset name (`A4`).
    pub preset: String,
    /// Trim width in points.
    pub trim_w_pt: f64,
    /// Trim height in points.
    pub trim_h_pt: f64,
    /// Bleed allowance in points.
    pub bleed_pt: f64,
    /// Safe-area rectangle in page points.
    pub safe_rect: Rect,
    /// Panels placed on this page, in reading order.
    pub panels: Vec<PlacedPanel>,
    /// Gutter rectangles between panels, page points.
    pub gutters: Vec<Rect>,
    /// Balloons lettered on this page.
    pub balloons: Vec<Balloon>,
}

/// One ordered transcript entry: reading order across both
/// pages, panel identity, declared speaker and the intact
/// dialogue text (plus the board caption for reference).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TranscriptEntry {
    /// One-based reading order.
    pub reading_order: usize,
    /// One-based page number.
    pub page: usize,
    /// Zero-based board panel index.
    pub panel_index: usize,
    /// Stable event identifier.
    pub event_id: String,
    /// Declared speaker, when the panel carries dialogue.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speaker: Option<String>,
    /// Intact dialogue text, when declared.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// Board caption of the panel (reference only).
    pub caption: String,
}

/// Honest work accounting of a layout: pure geometry over
/// references. Pose renders and still renders are always
/// zero here — layout draws nothing, ever.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ComicCounters {
    /// Pose renders performed by layout (always 0).
    pub pose_renders: usize,
    /// Still renders performed by layout (always 0).
    pub still_renders: usize,
    /// Panels placed.
    pub panels_placed: usize,
    /// Balloons placed cleanly.
    pub balloons_placed: usize,
    /// Balloons in located overflow (text intact).
    pub balloons_overflow: usize,
}

/// Bounded two-page layout result: self-contained pages
/// with explicit reading order, crop transforms, gutters
/// and the ordered transcript. Approves no take and
/// certifies no fact about any source shot; the optional
/// ink treatment is decoration only.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ComicLayout {
    /// Schema identifier ([`COMIC_SCHEMA`]).
    pub schema: String,
    /// Document revision every panel binds to.
    pub source_revision: String,
    /// Live comic revision (`{source}#c{edit_count}`).
    pub comic_revision: String,
    /// Net balloon edits applied (undo decrements).
    pub edit_count: u32,
    /// Editing/layout approves a take (always false).
    pub approves_take: bool,
    /// Whether this layout certifies source-shot facts
    /// (always false; ink treatment never certifies).
    pub certifies_source_shot: bool,
    /// Whether local ink treatment was applied.
    pub ink_applied: bool,
    /// Whether local halftone decoration was applied.
    pub halftone_applied: bool,
    /// Glyph measurer behind every balloon bound.
    pub measurer: String,
    /// Board panel indices in explicit reading order.
    pub reading_order: Vec<usize>,
    /// Laid-out pages (two for eight panels).
    pub pages: Vec<ComicPage>,
    /// Ordered accessible transcript, reading order.
    pub transcript: Vec<TranscriptEntry>,
    /// Draw-free work accounting.
    pub counters: ComicCounters,
}

fn comic_revision_of(source_revision: &str, edit_count: u32) -> String {
    format!("{source_revision}#c{edit_count}")
}

fn safe_rect() -> Rect {
    Rect::new(
        SAFE_INSET_PT,
        SAFE_INSET_PT,
        TRIM_W_PT - 2.0 * SAFE_INSET_PT,
        TRIM_H_PT - 2.0 * SAFE_INSET_PT,
    )
}

fn trim_rect() -> Rect {
    Rect::new(0.0, 0.0, TRIM_W_PT, TRIM_H_PT)
}

/// Whether a declared reference names an admitted internal
/// handle. Anything else — URLs, absolute or traversing
/// paths, `data:`/`file:` schemes, foreign handles — is an
/// unsafe external resource and is never fetched.
fn is_internal_ref(value: &str) -> bool {
    value.starts_with("sai-review-still/v1:")
        || value.starts_with("sai-review-evidence/v1:")
        || value.starts_with("sai-comic-panel/v1:")
        || value.starts_with("sai-comic-page/v1:")
}

fn unsafe_resource(what: &str, page_ref: Option<String>, panel: Option<&BoardPanel>) -> ComicError {
    ComicError::at(
        UNSAFE_EXTERNAL_RESOURCE,
        format!(
            "{what} names an external resource; only internal revision-bound references are admitted and nothing is fetched"
        ),
        page_ref,
        panel.map(panel_ref),
        "remove the external reference and bind the panel to its internal still reference",
    )
}

/// Estimated advance of one character, in ems, under the
/// declared measurer. Accented letters count as one glyph.
fn advance_em(character: char) -> f64 {
    match character {
        ' ' => 0.30,
        'i' | 'l' | 'j' | 't' | 'f' | '.' | ',' | '\'' | 'í' => 0.34,
        'm' | 'w' | 'M' | 'W' => 0.86,
        'á' | 'é' | 'ó' | 'ú' | 'ñ' | 'ü' => 0.56,
        c if c.is_uppercase() => 0.68,
        c if c.is_ascii_digit() => 0.56,
        c if c.is_alphabetic() => 0.55,
        _ => 0.60,
    }
}

/// Estimated width of a text run in points at `font_size`.
pub fn estimate_text_width_pt(text: &str, font_size_pt: f64) -> f64 {
    text.chars().map(advance_em).sum::<f64>() * font_size_pt
}

/// Wraps text to `max_width_pt` under the declared measurer,
/// breaking overlong words by characters (text stays intact
/// when lines are rejoined with single spaces for word
/// wraps; hard breaks rejoin directly and are marked by the
/// absence of a space at the seam).
pub fn wrap_text(text: &str, max_width_pt: f64, font_size_pt: f64) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    let mut current = String::new();
    for word in text.split_whitespace() {
        let candidate = if current.is_empty() {
            word.to_string()
        } else {
            format!("{current} {word}")
        };
        if estimate_text_width_pt(&candidate, font_size_pt) <= max_width_pt || current.is_empty() {
            // An overlong single word hard-breaks below.
            if estimate_text_width_pt(&candidate, font_size_pt) <= max_width_pt {
                current = candidate;
                continue;
            }
            let mut rest = candidate;
            while estimate_text_width_pt(&rest, font_size_pt) > max_width_pt && !rest.is_empty() {
                let mut take = 0usize;
                let mut width = 0.0f64;
                for (index, character) in rest.char_indices() {
                    let next = width + advance_em(character) * font_size_pt;
                    if next > max_width_pt && take > 0 {
                        break;
                    }
                    width = next;
                    take = index + character.len_utf8();
                }
                if take == 0 {
                    break;
                }
                let (head, tail) = rest.split_at(take);
                lines.push(head.to_string());
                rest = tail.to_string();
            }
            current = rest;
            continue;
        }
        lines.push(std::mem::take(&mut current));
        if estimate_text_width_pt(word, font_size_pt) <= max_width_pt {
            current = word.to_string();
        } else {
            // Hard-break the overlong word across lines.
            let mut rest = word.to_string();
            while estimate_text_width_pt(&rest, font_size_pt) > max_width_pt && !rest.is_empty() {
                let mut take = 0usize;
                let mut width = 0.0f64;
                for (index, character) in rest.char_indices() {
                    let next = width + advance_em(character) * font_size_pt;
                    if next > max_width_pt && take > 0 {
                        break;
                    }
                    width = next;
                    take = index + character.len_utf8();
                }
                if take == 0 {
                    break;
                }
                let (head, tail) = rest.split_at(take);
                lines.push(head.to_string());
                rest = tail.to_string();
            }
            current = rest;
        }
    }
    if !current.is_empty() || lines.is_empty() {
        lines.push(current);
    }
    lines
}

fn validate_speaker(
    event_id: &str,
    decl: &SpeakerDecl,
    panel: &BoardPanel,
    page_number: usize,
    source_revision: &str,
) -> Result<(), ComicError> {
    let located = |code: &'static str, message: String, next: &str| {
        ComicError::at(
            code,
            message,
            Some(page_ref(source_revision, page_number)),
            Some(panel_ref(panel)),
            next.to_string(),
        )
    };
    if decl.speaker.trim().is_empty() || decl.speaker.chars().count() > 64 {
        return Err(located(
            INVALID_DECLARATION,
            format!("speaker declaration for event `{event_id}` leaves the admitted policy"),
            "declare a speaker identity of 1..=64 characters",
        ));
    }
    if let Some(external) = &decl.external_ref
        && !external.trim().is_empty()
        && !is_internal_ref(external.trim())
    {
        return Err(unsafe_resource(
            "the speaker declaration",
            Some(page_ref(source_revision, page_number)),
            Some(panel),
        ));
    }
    let [ax, ay] = decl.anchor;
    if !ax.is_finite()
        || !ay.is_finite()
        || !(0.0..=1.0).contains(&ax)
        || !(0.0..=1.0).contains(&ay)
    {
        return Err(located(
            INVALID_DECLARATION,
            format!("speaker anchor for event `{event_id}` lies outside the panel"),
            "declare an anchor inside the panel (0..=1 in both axes)",
        ));
    }
    if let Some(face) = &decl.protected_face {
        let unit = Rect::new(0.0, 0.0, 1.0, 1.0);
        if !face.is_positive() || !unit.contains(face) {
            return Err(located(
                INVALID_DECLARATION,
                format!("protected face for event `{event_id}` lies outside the panel"),
                "declare a protected face rectangle inside the panel",
            ));
        }
    }
    Ok(())
}

fn face_page_rect(panel_dest: &Rect, face: &Rect) -> Rect {
    Rect::new(
        panel_dest.x + face.x * panel_dest.w,
        panel_dest.y + face.y * panel_dest.h,
        face.w * panel_dest.w,
        face.h * panel_dest.h,
    )
}

fn anchor_page(panel_dest: &Rect, anchor: [f64; 2]) -> [f64; 2] {
    [
        panel_dest.x + anchor[0] * panel_dest.w,
        panel_dest.y + anchor[1] * panel_dest.h,
    ]
}

/// Nearest point on `rect` to `point` (the tail foot).
fn nearest_on_rect(rect: &Rect, point: [f64; 2]) -> [f64; 2] {
    [
        point[0].clamp(rect.x, rect.right()),
        point[1].clamp(rect.y, rect.bottom()),
    ]
}

/// Letters one balloon over `dest`: wraps the text, orders
/// the four bounded corner candidates farthest-first from
/// the speaker anchor, accepts the first clean one, or
/// returns a located overflow at the preferred candidate
/// with the full text intact and every alternative judged.
#[allow(clippy::too_many_arguments)]
fn letter_balloon(
    panel: &BoardPanel,
    dest: &Rect,
    decl: &SpeakerDecl,
    text: &str,
    accepted: &[Rect],
) -> Balloon {
    let padding = 8.0f64;
    let margin = 8.0f64;
    let max_text_w = (dest.w - 2.0 * margin - 2.0 * padding).max(24.0);
    let lines = wrap_text(text, max_text_w, FONT_SIZE_PT);
    let text_w = lines
        .iter()
        .map(|line| estimate_text_width_pt(line, FONT_SIZE_PT))
        .fold(0.0f64, f64::max);
    let balloon_w = text_w + 2.0 * padding;
    let line_h = FONT_SIZE_PT * 1.25;
    let balloon_h = lines.len() as f64 * line_h + 2.0 * padding;
    let anchor = anchor_page(dest, decl.anchor);
    let mut candidates = vec![
        Rect::new(dest.x + margin, dest.y + margin, balloon_w, balloon_h),
        Rect::new(
            dest.right() - margin - balloon_w,
            dest.y + margin,
            balloon_w,
            balloon_h,
        ),
        Rect::new(
            dest.x + margin,
            dest.bottom() - margin - balloon_h,
            balloon_w,
            balloon_h,
        ),
        Rect::new(
            dest.right() - margin - balloon_w,
            dest.bottom() - margin - balloon_h,
            balloon_w,
            balloon_h,
        ),
    ];
    // Farthest corner from the speaker first: the balloon
    // sits away from the face it must not cover; the tail
    // carries the eye back to the declared speaker.
    candidates.sort_by(|a, b| {
        let da = (a.x + a.w / 2.0 - anchor[0]).powi(2) + (a.y + a.h / 2.0 - anchor[1]).powi(2);
        let db = (b.x + b.w / 2.0 - anchor[0]).powi(2) + (b.y + b.h / 2.0 - anchor[1]).powi(2);
        db.partial_cmp(&da).unwrap_or(std::cmp::Ordering::Equal)
    });
    let face = decl.protected_face.map(|f| face_page_rect(dest, &f));
    let safe = safe_rect();
    let trim = trim_rect();
    let mut alternatives: Vec<BalloonAlternative> = Vec::with_capacity(candidates.len());
    let mut chosen: Option<Rect> = None;
    for candidate in candidates {
        let collides_face = face.is_some_and(|f| candidate.overlaps(&f));
        let exceeds_safe_area = !safe.contains(&candidate);
        let exceeds_trim = !trim.contains(&candidate);
        let collides_balloon = accepted.iter().any(|other| candidate.overlaps(other));
        let clean = !collides_face && !exceeds_safe_area && !collides_balloon;
        let accepted_now = clean && chosen.is_none();
        if accepted_now {
            chosen = Some(candidate);
        }
        alternatives.push(BalloonAlternative {
            rect: candidate,
            collides_face,
            exceeds_safe_area,
            exceeds_trim,
            collides_balloon,
            accepted: accepted_now,
        });
    }
    let (rect, status) = match chosen {
        Some(rect) => (rect, "placed".to_string()),
        None => (alternatives[0].rect, "overflow".to_string()),
    };
    Balloon {
        panel_index: panel.index,
        event_id: panel.event_id.clone(),
        speaker: decl.speaker.clone(),
        text: text.to_string(),
        lines,
        rect,
        glyph_bounds: Rect::new(
            rect.x + padding,
            rect.y + padding,
            (rect.w - 2.0 * padding).max(0.0),
            (rect.h - 2.0 * padding).max(0.0),
        ),
        font_size_pt: FONT_SIZE_PT,
        measurer: MEASURER.to_string(),
        tail: SpeechTail {
            speaker: decl.speaker.clone(),
            from: nearest_on_rect(&rect, anchor),
            to: anchor,
        },
        anchor_page: anchor,
        status,
        alternatives,
    }
}

fn page_cells(page_number: usize, panels_on_page: usize) -> Vec<Rect> {
    let safe = safe_rect();
    let cell_w = (safe.w - GUTTER_PT) / 2.0;
    let cell_h = (safe.h - GUTTER_PT) / 2.0;
    (0..panels_on_page)
        .map(|slot| {
            let col = (slot % 2) as f64;
            let row = (slot / 2) as f64;
            let _ = page_number;
            Rect::new(
                safe.x + col * (cell_w + GUTTER_PT),
                safe.y + row * (cell_h + GUTTER_PT),
                cell_w,
                cell_h,
            )
        })
        .collect()
}

fn page_gutters(cells: &[Rect]) -> Vec<Rect> {
    if cells.len() < 2 {
        return Vec::new();
    }
    let safe = safe_rect();
    // Vertical gutter between the columns (full height) and
    // horizontal gutter between the rows (full width).
    vec![
        Rect::new(cells[0].right(), safe.y, GUTTER_PT, safe.h),
        Rect::new(safe.x, cells[0].bottom(), safe.w, GUTTER_PT),
    ]
}

fn dialogue_of<'a>(panel: &'a BoardPanel, request: &'a ComicRequest) -> Option<&'a str> {
    request
        .dialogue
        .get(&panel.event_id)
        .map(String::as_str)
        .or(panel.dialogue.as_deref())
}

fn layout_one_page(
    page_number: usize,
    panels: &[BoardPanel],
    request: &ComicRequest,
    source_revision: &str,
) -> Result<ComicPage, ComicError> {
    let cells = page_cells(page_number, panels.len());
    let gutters = page_gutters(&cells);
    let mut placed: Vec<PlacedPanel> = Vec::with_capacity(panels.len());
    let mut balloons: Vec<Balloon> = Vec::new();
    let mut accepted_rects: Vec<Rect> = Vec::new();
    for (slot, panel) in panels.iter().enumerate() {
        let dest = cells[slot];
        let reading_order = (page_number - 1) * PANELS_PER_PAGE + slot + 1;
        if !is_internal_ref(&panel.still_ref) {
            return Err(unsafe_resource(
                "the panel still reference",
                Some(page_ref(source_revision, page_number)),
                Some(panel),
            ));
        }
        if let Some(external) = request.external_refs.get(&panel.event_id)
            && !external.trim().is_empty()
            && !is_internal_ref(external.trim())
        {
            return Err(unsafe_resource(
                "the declared panel resource",
                Some(page_ref(source_revision, page_number)),
                Some(panel),
            ));
        }
        let decl = request.speakers.get(&panel.event_id);
        if let Some(decl) = decl {
            validate_speaker(&panel.event_id, decl, panel, page_number, source_revision)?;
        }
        placed.push(PlacedPanel {
            reading_order,
            page: page_number,
            panel_index: panel.index,
            event_id: panel.event_id.clone(),
            shot: panel.shot.clone(),
            subject: panel.subject.clone(),
            montage: panel.montage,
            still_ref: panel.still_ref.clone(),
            pose_digest: panel.pose_digest.clone(),
            source_revision: panel.source_revision.clone(),
            caption: panel.caption.clone(),
            panel_ref: panel_ref(panel),
            dest,
            crop: CropTransform {
                source: Rect::new(0.0, 0.0, 1.0, 1.0),
                dest,
                clip: dest,
                scale_x: dest.w,
                scale_y: dest.h,
                translate_x: dest.x,
                translate_y: dest.y,
            },
        });
        if let Some(text) = dialogue_of(panel, request) {
            if text.chars().count() > MAX_BALLOON_CHARS {
                return Err(ComicError::at(
                    INVALID_DECLARATION,
                    format!(
                        "dialogue for event `{}` carries {} characters over the {MAX_BALLOON_CHARS} cap",
                        panel.event_id,
                        text.chars().count()
                    ),
                    Some(page_ref(source_revision, page_number)),
                    Some(panel_ref(panel)),
                    format!("name dialogue of at most {MAX_BALLOON_CHARS} characters"),
                ));
            }
            let Some(decl) = decl else {
                return Err(ComicError::at(
                    UNKNOWN_SPEAKER,
                    format!(
                        "dialogue for event `{}` names no declared speaker; no tail can anchor",
                        panel.event_id
                    ),
                    Some(page_ref(source_revision, page_number)),
                    Some(panel_ref(panel)),
                    "declare the speaker and its panel anchor before lettering the dialogue",
                ));
            };
            let balloon = letter_balloon(panel, &dest, decl, text, &accepted_rects);
            if balloon.status == "placed" {
                accepted_rects.push(balloon.rect);
            }
            balloons.push(balloon);
        }
    }
    Ok(ComicPage {
        page: page_number,
        page_ref: page_ref(source_revision, page_number),
        preset: "A4".to_string(),
        trim_w_pt: TRIM_W_PT,
        trim_h_pt: TRIM_H_PT,
        bleed_pt: BLEED_PT,
        safe_rect: safe_rect(),
        panels: placed,
        gutters,
        balloons,
    })
}

/// Builds a comic layout over one board view. Pure geometry
/// over the board's stable references: zero pose renders,
/// zero still renders. A stale expected source revision
/// refuses before any placement (never silently rebound);
/// an unsafe external resource or an undeclared speaker
/// refuses located by opaque page/panel reference. Balloon
/// collisions do not refuse: they yield bounded alternatives
/// or a located overflow with the text intact.
pub fn layout_comic_pages(
    view: &BoardView,
    request: &ComicRequest,
) -> Result<ComicLayout, ComicError> {
    if let Some(expected) = &request.expected_source_revision
        && expected != &view.source_revision
    {
        return Err(ComicError::at(
            STALE_SOURCE_REVISION,
            "the request binds a source revision the board no longer stands on; nothing was rebound",
            None,
            None,
            "re-read the board view and lay out against its source_revision",
        ));
    }
    if view.panels.is_empty() {
        return Err(ComicError::at(
            INSUFFICIENT_PANELS,
            "the board carries no panels to lay out",
            None,
            None,
            "build a board manifest with panels first",
        ));
    }
    // External resources keyed by events the board does not
    // carry still refuse unsafe: admission never depends on
    // whether the panel happens to be placed.
    for (event_id, external) in &request.external_refs {
        if !external.trim().is_empty() && !is_internal_ref(external.trim()) {
            let panel = view.panels.iter().find(|p| &p.event_id == event_id);
            return Err(match panel {
                Some(panel) => unsafe_resource(
                    "the declared panel resource",
                    Some(page_ref(
                        &view.source_revision,
                        panel.index / PANELS_PER_PAGE + 1,
                    )),
                    Some(panel),
                ),
                None => ComicError::at(
                    UNSAFE_EXTERNAL_RESOURCE,
                    format!("resource for event `{event_id}` is external; nothing is fetched"),
                    None,
                    None,
                    "remove the external reference; only internal references are admitted",
                ),
            });
        }
    }
    for (event_id, decl) in &request.speakers {
        if let Some(external) = &decl.external_ref
            && !external.trim().is_empty()
            && !is_internal_ref(external.trim())
        {
            let panel = view.panels.iter().find(|p| &p.event_id == event_id);
            return Err(match panel {
                Some(panel) => unsafe_resource(
                    "the speaker declaration",
                    Some(page_ref(
                        &view.source_revision,
                        panel.index / PANELS_PER_PAGE + 1,
                    )),
                    Some(panel),
                ),
                None => ComicError::at(
                    UNSAFE_EXTERNAL_RESOURCE,
                    format!(
                        "speaker resource for event `{event_id}` is external; nothing is fetched"
                    ),
                    None,
                    None,
                    "remove the external reference; only internal references are admitted",
                ),
            });
        }
    }
    let mut pages = Vec::new();
    let mut transcript: Vec<TranscriptEntry> = Vec::with_capacity(view.panels.len());
    let mut balloons_placed = 0usize;
    let mut balloons_overflow = 0usize;
    for (chunk_index, chunk) in view.panels.chunks(PANELS_PER_PAGE).enumerate() {
        let page = layout_one_page(chunk_index + 1, chunk, request, &view.source_revision)?;
        for balloon in &page.balloons {
            if balloon.status == "placed" {
                balloons_placed += 1;
            } else {
                balloons_overflow += 1;
            }
        }
        pages.push(page);
    }
    for panel in &view.panels {
        let text = dialogue_of(panel, request);
        transcript.push(TranscriptEntry {
            reading_order: panel.index + 1,
            page: panel.index / PANELS_PER_PAGE + 1,
            panel_index: panel.index,
            event_id: panel.event_id.clone(),
            speaker: text.and_then(|_| {
                request
                    .speakers
                    .get(&panel.event_id)
                    .map(|decl| decl.speaker.clone())
            }),
            text: text.map(str::to_string),
            caption: panel.caption.clone(),
        });
    }
    Ok(ComicLayout {
        schema: COMIC_SCHEMA.to_string(),
        source_revision: view.source_revision.clone(),
        comic_revision: comic_revision_of(&view.source_revision, 0),
        edit_count: 0,
        approves_take: false,
        certifies_source_shot: false,
        ink_applied: request.ink,
        halftone_applied: request.halftone,
        measurer: MEASURER.to_string(),
        reading_order: view.panels.iter().map(|p| p.index).collect(),
        pages,
        counters: ComicCounters {
            pose_renders: 0,
            still_renders: 0,
            panels_placed: view.panels.len(),
            balloons_placed,
            balloons_overflow,
        },
        transcript,
    })
}

fn recount(layout: &mut ComicLayout) {
    let mut placed = 0usize;
    let mut overflow = 0usize;
    for page in &layout.pages {
        for balloon in &page.balloons {
            if balloon.status == "placed" {
                placed += 1;
            } else {
                overflow += 1;
            }
        }
    }
    layout.counters.balloons_placed = placed;
    layout.counters.balloons_overflow = overflow;
    layout.counters.pose_renders = 0;
    layout.counters.still_renders = 0;
}

/// Outcome of one balloon edit: the relaid pages named
/// explicitly (only the affected page for a fixed layout)
/// and the draw counters proving nothing was re-rendered.
#[derive(Clone, Debug, PartialEq)]
pub struct BalloonEditOutcome {
    /// One-based page numbers reflowed by this edit.
    pub reflowed_pages: Vec<usize>,
    /// Pose renders performed (always 0).
    pub pose_renders: usize,
    /// Still renders performed (always 0).
    pub still_renders: usize,
}

#[derive(Clone, Debug)]
struct BalloonHistory {
    panel_index: usize,
    previous_text: Option<String>,
    previous_page: ComicPage,
    previous_edit_count: u32,
}

/// Retained comic session: the board view the layout binds
/// to, the live layout and the balloon-edit history. The
/// binding is checked on every edit: a board that moved
/// (different source revision) refuses stale instead of
/// silently rebinding the lettering to new panels.
#[derive(Clone, Debug, Default)]
pub struct ComicSession {
    view: Option<BoardView>,
    request: ComicRequest,
    layout: Option<ComicLayout>,
    history: Vec<BalloonHistory>,
}
impl ComicSession {
    /// A fresh, empty session.
    pub fn new() -> Self {
        Self::default()
    }
    /// Live comic revision (`{source}#c{edit_count}`).
    pub fn comic_revision(&self) -> Option<String> {
        self.layout
            .as_ref()
            .map(|layout| layout.comic_revision.clone())
    }
    /// The live layout, when built.
    pub fn layout(&self) -> Result<&ComicLayout, ComicError> {
        self.layout.as_ref().ok_or_else(|| {
            ComicError::at(
                COMIC_NOT_BUILT,
                "no comic layout stands in this session",
                None,
                None,
                "lay out a board view first",
            )
        })
    }
    /// Builds the two-page layout over one board view.
    pub fn build(
        &mut self,
        view: &BoardView,
        request: &ComicRequest,
    ) -> Result<ComicLayout, ComicError> {
        let layout = layout_comic_pages(view, request)?;
        self.view = Some(view.clone());
        self.request = request.clone();
        self.history.clear();
        self.layout = Some(layout.clone());
        Ok(layout)
    }
    fn check_comic_revision(&self, expected: &str) -> Result<(), ComicError> {
        let current = self.comic_revision().ok_or_else(|| {
            ComicError::at(
                COMIC_NOT_BUILT,
                "no comic layout stands in this session",
                None,
                None,
                "lay out a board view first",
            )
        })?;
        if expected != current {
            return Err(ComicError::at(
                STALE_COMIC_REVISION,
                "the edit binds a comic revision the layout has left",
                None,
                None,
                "re-read the layout and edit against its comic_revision",
            ));
        }
        Ok(())
    }
    /// Edits one balloon's text against the live comic
    /// revision and reflows only its page (fixed layout:
    /// panel geometry never moves). Zero pose/still renders.
    /// A stale source binding refuses before any change.
    pub fn edit_balloon(
        &mut self,
        panel_index: usize,
        text: &str,
        expected_comic_revision: &str,
    ) -> Result<BalloonEditOutcome, ComicError> {
        self.check_comic_revision(expected_comic_revision)?;
        if text.chars().count() > MAX_BALLOON_CHARS {
            return Err(ComicError::at(
                INVALID_DECLARATION,
                format!(
                    "balloon text carries {} characters over the {MAX_BALLOON_CHARS} cap",
                    text.chars().count()
                ),
                None,
                None,
                format!("name balloon text of at most {MAX_BALLOON_CHARS} characters"),
            ));
        }
        let view = self.view.clone().expect("checked above");
        let panel = view.panels.get(panel_index).ok_or_else(|| {
            ComicError::at(
                UNKNOWN_BALLOON,
                format!("panel {panel_index} is outside the board"),
                None,
                None,
                "name a panel of the laid-out board",
            )
        })?;
        let page_number = panel_index / PANELS_PER_PAGE + 1;
        let page_ref_value = page_ref(&view.source_revision, page_number);
        let panel_ref_value = panel_ref(panel);
        if !self.request.speakers.contains_key(&panel.event_id) {
            return Err(ComicError::at(
                UNKNOWN_SPEAKER,
                "the panel declares no speaker; no balloon can anchor there",
                Some(page_ref_value),
                Some(panel_ref_value),
                "declare the speaker and its panel anchor before editing a balloon",
            ));
        }
        let previous_page = self
            .layout
            .as_ref()
            .expect("checked above")
            .pages
            .get(page_number - 1)
            .cloned()
            .ok_or_else(|| {
                ComicError::at(
                    COMIC_NOT_BUILT,
                    "the affected page is not laid out",
                    Some(page_ref_value.clone()),
                    Some(panel_ref_value.clone()),
                    "lay out the board again in this session",
                )
            })?;
        let previous_text = self.request.dialogue.get(&panel.event_id).cloned();
        let previous_edit_count = self.layout.as_ref().expect("checked").edit_count;
        // Reflow first on a cloned request: a refusal here
        // leaves the session exactly as it stood.
        let mut trial = self.request.clone();
        trial
            .dialogue
            .insert(panel.event_id.clone(), text.to_string());
        trial.expected_source_revision = Some(view.source_revision.clone());
        let chunk_start = (page_number - 1) * PANELS_PER_PAGE;
        let chunk_end = (chunk_start + PANELS_PER_PAGE).min(view.panels.len());
        let relaid = layout_one_page(
            page_number,
            &view.panels[chunk_start..chunk_end],
            &trial,
            &view.source_revision,
        )
        .map_err(|mut error| {
            // The edit itself was validated; keep the located
            // page/panel identity on any reflow refusal.
            if error.page_ref.is_none() {
                error.page_ref = Some(page_ref_value.clone());
            }
            if error.panel_ref.is_none() {
                error.panel_ref = Some(panel_ref_value.clone());
            }
            error
        })?;
        self.history.push(BalloonHistory {
            panel_index,
            previous_text,
            previous_page,
            previous_edit_count,
        });
        self.request = trial;
        let layout = self.layout.as_mut().expect("checked above");
        layout.pages[page_number - 1] = relaid;
        layout.edit_count += 1;
        layout.comic_revision = comic_revision_of(&layout.source_revision, layout.edit_count);
        if let Some(entry) = layout
            .transcript
            .iter_mut()
            .find(|entry| entry.panel_index == panel_index)
        {
            entry.text = Some(text.to_string());
            entry.speaker = self
                .request
                .speakers
                .get(&panel.event_id)
                .map(|decl| decl.speaker.clone());
        }
        recount(layout);
        Ok(BalloonEditOutcome {
            reflowed_pages: vec![page_number],
            pose_renders: 0,
            still_renders: 0,
        })
    }
    /// Undoes the last balloon edit, restoring the prior
    /// page layout, balloon text and comic revision.
    pub fn undo_balloon(
        &mut self,
        expected_comic_revision: &str,
    ) -> Result<BalloonEditOutcome, ComicError> {
        self.check_comic_revision(expected_comic_revision)?;
        let history = self.history.pop().ok_or_else(|| {
            ComicError::at(
                NOTHING_TO_UNDO,
                "no balloon edit stands to undo",
                None,
                None,
                "edit a balloon first, then undo it against the live comic revision",
            )
        })?;
        let view = self.view.clone().expect("checked above");
        let panel = view
            .panels
            .get(history.panel_index)
            .expect("history names a laid-out panel");
        match &history.previous_text {
            Some(previous) => {
                self.request
                    .dialogue
                    .insert(panel.event_id.clone(), previous.clone());
            }
            None => {
                self.request.dialogue.remove(&panel.event_id);
            }
        }
        let page_number = history.panel_index / PANELS_PER_PAGE + 1;
        let layout = self.layout.as_mut().expect("checked above");
        layout.pages[page_number - 1] = history.previous_page;
        layout.edit_count = history.previous_edit_count;
        layout.comic_revision = comic_revision_of(&layout.source_revision, layout.edit_count);
        // Transcript follows the restored dialogue source.
        let restored = dialogue_of(panel, &self.request).map(str::to_string);
        if let Some(entry) = layout
            .transcript
            .iter_mut()
            .find(|entry| entry.panel_index == history.panel_index)
        {
            entry.text = restored;
        }
        recount(layout);
        Ok(BalloonEditOutcome {
            reflowed_pages: vec![page_number],
            pose_renders: 0,
            still_renders: 0,
        })
    }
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

fn num(value: f64) -> String {
    format!("{value:.2}")
}

/// Exports the laid-out pages as one self-contained HTML
/// document: two page sections at `scale` (1.0 print,
/// [`PREVIEW_SCALE`] half-size preview), panels with their
/// materialized stills embedded when the caller supplies
/// them (keyed by board panel index; absence renders the
/// still reference, never a fabricated image), balloons
/// with SVG tails, an explicit reading-order list and the
/// ordered transcript. All untrusted text is escaped; no
/// external resource is referenced. Composing draws nothing.
pub fn export_pages_html(
    layout: &ComicLayout,
    stills: &BTreeMap<usize, Vec<u8>>,
    scale: f64,
) -> String {
    let scale = if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    };
    let ink_class = if layout.ink_applied { " ink" } else { "" };
    let halftone_class = if layout.halftone_applied {
        " halftone"
    } else {
        ""
    };
    let mut pages_html = String::new();
    for page in &layout.pages {
        let page_w = page.trim_w_pt * scale;
        let page_h = page.trim_h_pt * scale;
        let safe = page.safe_rect.scaled(scale);
        let mut panels_html = String::new();
        for panel in &page.panels {
            let dest = panel.dest.scaled(scale);
            let image = match stills.get(&panel.panel_index) {
                Some(bytes) => format!(
                    "<img alt=\"Panel {} — {} · {} · F{}\" src=\"data:image/jpeg;base64,{}\" style=\"width:{}pt;height:{}pt\">",
                    panel.reading_order,
                    escape_html(&panel.shot),
                    escape_html(&panel.event_id),
                    panel.montage,
                    STANDARD.encode(bytes),
                    num(dest.w),
                    num(dest.h)
                ),
                None => format!(
                    "<div class=\"pending\" data-materialized=\"false\">Reference only — {}</div>",
                    escape_html(&panel.still_ref)
                ),
            };
            panels_html.push_str(&format!(
                "<figure class=\"placed-panel\" id=\"comic-panel-{}\" data-panel=\"{}\" data-reading-order=\"{}\" data-panel-ref=\"{}\" style=\"left:{}pt;top:{}pt;width:{}pt;height:{}pt\">{}\n<figcaption><strong>{}</strong> <span class=\"meta\">{} · {} · {}</span></figcaption></figure>\n",
                panel.panel_index,
                panel.panel_index,
                panel.reading_order,
                escape_html(&panel.panel_ref),
                num(dest.x),
                num(dest.y),
                num(dest.w),
                num(dest.h),
                image,
                escape_html(&panel.caption),
                escape_html(&panel.shot),
                escape_html(&panel.event_id),
                escape_html(&panel.subject),
            ));
        }
        let mut balloons_html = String::new();
        let mut tails_svg = String::new();
        for balloon in &page.balloons {
            let rect = balloon.rect.scaled(scale);
            let from = [balloon.tail.from[0] * scale, balloon.tail.from[1] * scale];
            let to = [balloon.tail.to[0] * scale, balloon.tail.to[1] * scale];
            tails_svg.push_str(&format!(
                "<line x1=\"{}\" y1=\"{}\" x2=\"{}\" y2=\"{}\" stroke=\"#111\" stroke-width=\"1.5\"/>\n",
                num(from[0]),
                num(from[1]),
                num(to[0]),
                num(to[1])
            ));
            let lines_html = balloon
                .lines
                .iter()
                .map(|line| escape_html(line))
                .collect::<Vec<_>>()
                .join("<br>");
            balloons_html.push_str(&format!(
                "<div class=\"balloon\" data-panel=\"{}\" data-speaker=\"{}\" data-status=\"{}\" style=\"left:{}pt;top:{}pt;width:{}pt;min-height:{}pt;font-size:{}pt\"><span class=\"speaker\">{}</span><br>{}</div>\n",
                balloon.panel_index,
                escape_html(&balloon.speaker),
                escape_html(&balloon.status),
                num(rect.x),
                num(rect.y),
                num(rect.w),
                num(rect.h),
                num(balloon.font_size_pt * scale),
                escape_html(&balloon.speaker),
                lines_html,
            ));
        }
        pages_html.push_str(&format!(
            "<section class=\"comic-page{ink_class}{halftone_class}\" id=\"comic-page-{}\" data-page=\"{}\" data-page-ref=\"{}\" aria-label=\"Comic page {} of {}\" style=\"width:{}pt;height:{}pt\">\n<div class=\"safe\" style=\"left:{}pt;top:{}pt;width:{}pt;height:{}pt\"></div>\n<svg class=\"tails\" width=\"{}\" height=\"{}\" viewBox=\"0 0 {} {}\" aria-hidden=\"true\">{tails_svg}</svg>\n{panels_html}{balloons_html}</section>\n",
            page.page,
            page.page,
            escape_html(&page.page_ref),
            page.page,
            layout.pages.len(),
            num(page_w),
            num(page_h),
            num(safe.x),
            num(safe.y),
            num(safe.w),
            num(safe.h),
            num(page_w),
            num(page_h),
            num(page_w),
            num(page_h),
        ));
    }
    let nav: Vec<String> = layout
        .transcript
        .iter()
        .map(|entry| {
            format!(
                "<li><a href=\"#comic-panel-{}\">Panel {} (page {}) — {}</a></li>",
                entry.panel_index,
                entry.reading_order,
                entry.page,
                escape_html(&entry.event_id),
            )
        })
        .collect();
    let transcript_items: Vec<String> = layout
        .transcript
        .iter()
        .map(|entry| {
            let speech = match (&entry.speaker, &entry.text) {
                (Some(speaker), Some(text)) => format!(
                    "<strong>{}</strong>: &ldquo;{}&rdquo;",
                    escape_html(speaker),
                    escape_html(text)
                ),
                _ => "<em>No declared dialogue</em>".to_string(),
            };
            format!(
                "<li data-reading-order=\"{}\" data-panel=\"{}\">{} <span class=\"caption-ref\">{}</span></li>",
                entry.reading_order,
                entry.panel_index,
                speech,
                escape_html(&entry.caption),
            )
        })
        .collect();
    format!(
        "<!doctype html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n<title>Comic pages</title>\n<style>body{{font-family:system-ui,sans-serif;margin:1rem;color:#111}}section.comic-page{{position:relative;margin:0 auto 2rem;border:1px solid #111;background:#fff;break-after:page}}.comic-page.halftone{{background-image:radial-gradient(circle,#999 1px,transparent 1.4px);background-size:7pt 7pt}}.comic-page.ink img{{filter:grayscale(1) contrast(1.25)}}.safe{{position:absolute;border:1px dashed #bbb;pointer-events:none}}svg.tails{{position:absolute;left:0;top:0;pointer-events:none}}figure.placed-panel{{position:absolute;margin:0;border:2px solid #111;padding:0;background:#fff;box-sizing:border-box}}figure.placed-panel img{{display:block;object-fit:cover}}.pending{{border:2px dashed #999;min-height:60pt;display:flex;align-items:center;justify-content:center;color:#555;text-align:center}}.balloon{{position:absolute;background:#fff;border:2px solid #111;border-radius:12pt;padding:4pt;box-sizing:border-box;line-height:1.25;z-index:3}}.balloon .speaker{{font-weight:700}}figcaption{{font-size:7pt}}@media print{{body{{margin:0}}nav{{display:none}}}}</style>\n</head>\n<body>\n<header><h1>Comic pages</h1><p>Source revision {}</p><p>Decoration certifies no source-shot fact. Ink applied: {}. Halftone applied: {}.</p><nav><ol class=\"reading-order\">{}</ol></nav></header>\n<main>\n{pages_html}</main>\n<section aria-label=\"Transcript\"><h2>Transcript</h2><ol>{}</ol></section>\n</body>\n</html>\n",
        escape_html(&layout.source_revision),
        layout.ink_applied,
        layout.halftone_applied,
        nav.join(""),
        transcript_items.join(""),
    )
}

/// One balloon text edit named by board panel index.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BalloonEdit {
    /// Zero-based board panel index.
    pub panel: usize,
    /// Replacement balloon text (bounded by policy).
    pub text: String,
}

/// One `comic` wire request: a rehearsal document or an
/// installed orrery plan wire (exactly one), the board
/// policy, declared speakers/dialogue, the local decoration
/// switches, operation and optional balloon edits.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ComicWireRequest {
    /// Editable rehearsal document, when named.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub document: Option<crate::modules::rehearsal::Rehearsal>,
    /// Installed orrery plan wire, when named instead.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub orrery_plan: Option<crate::compare::OrreryPlanWire>,
    /// Measured subject actor (document form).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subject: Option<String>,
    /// Exact seed (document form).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seed: Option<u64>,
    /// Maximum panels one board page returns (default 8).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u32>,
    /// Source revision the caller expects to bind to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_revision: Option<String>,
    /// Declared speakers by stable event id.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub speakers: BTreeMap<String, SpeakerDecl>,
    /// Declared dialogue by stable event id.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub dialogue: BTreeMap<String, String>,
    /// External resources by event id (always refused).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub external_refs: BTreeMap<String, String>,
    /// Local ink treatment switch (decorative only).
    #[serde(default, skip_serializing_if = "is_false")]
    pub ink: bool,
    /// Local halftone decoration switch (decorative only).
    #[serde(default, skip_serializing_if = "is_false")]
    pub halftone: bool,
    /// Operation word: `layout` (default) or `export`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub operation: Option<String>,
    /// Balloon edits applied in order after the build.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub balloon_edits: Vec<BalloonEdit>,
    /// Undo the last balloon edit after applying edits.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub undo_last: Option<bool>,
}

fn is_false(value: &bool) -> bool {
    !*value
}

impl ComicWireRequest {
    /// Resolves the wire request into the native board
    /// request, the comic request and the operation word.
    /// The orrery plan expands through compare's wire reader
    /// (SAI-152); no second expansion exists here.
    pub fn into_native(
        self,
    ) -> Result<
        (
            crate::storyboard::StoryboardRequest,
            ComicRequest,
            String,
            Vec<BalloonEdit>,
            bool,
        ),
        ComicError,
    > {
        let (document, subject, seed) = match (self.document, self.orrery_plan) {
            (Some(document), None) => {
                let subject = self.subject.ok_or_else(|| {
                    ComicError::at(
                        "invalid_plan_wire",
                        "a document comic request names its measured subject",
                        None,
                        None,
                        "declare subject and seed alongside the document",
                    )
                })?;
                let seed = self.seed.ok_or_else(|| {
                    ComicError::at(
                        "invalid_plan_wire",
                        "a document comic request names its exact seed",
                        None,
                        None,
                        "declare subject and seed alongside the document",
                    )
                })?;
                (document, subject, seed)
            }
            (None, Some(wire)) => {
                let plan =
                    crate::compare::orrery_plan_from_wire(&wire).map_err(|error| ComicError {
                        code: error.code,
                        message: error.message,
                        page_ref: None,
                        panel_ref: None,
                        next_action: None,
                    })?;
                (plan.document, plan.subject, plan.seed)
            }
            (Some(_), Some(_)) => {
                return Err(ComicError::at(
                    "invalid_plan_wire",
                    "name either document or orrery_plan, not both",
                    None,
                    None,
                    "send one source per comic request",
                ));
            }
            (None, None) => {
                return Err(ComicError::at(
                    "invalid_plan_wire",
                    "a comic request names no source",
                    None,
                    None,
                    "send a document or an orrery_plan wire",
                ));
            }
        };
        let operation = self.operation.unwrap_or_else(|| OP_LAYOUT.to_string());
        if operation != OP_LAYOUT && operation != OP_EXPORT {
            return Err(ComicError::at(
                INVALID_OPERATION,
                format!(
                    "unknown operation `{operation}`; permitted choices: {OP_LAYOUT}, {OP_EXPORT}"
                ),
                None,
                None,
                format!("name operation as {OP_LAYOUT} or {OP_EXPORT}"),
            ));
        }
        Ok((
            crate::storyboard::StoryboardRequest {
                document,
                subject,
                seed,
                limit: self.limit.unwrap_or(crate::storyboard::MAX_BOARD_PANELS),
                look: "neutral".to_string(),
                cursor: None,
                dialogue: BTreeMap::new(),
                expected_revision: self.expected_revision.clone(),
            },
            ComicRequest {
                expected_source_revision: self.expected_revision,
                speakers: self.speakers,
                dialogue: self.dialogue,
                external_refs: self.external_refs,
                ink: self.ink,
                halftone: self.halftone,
            },
            operation,
            self.balloon_edits,
            self.undo_last.unwrap_or(false),
        ))
    }
}

/// Applies balloon edits (and the optional undo) to a built
/// comic session, each against the live comic revision.
pub fn apply_balloon_edits(
    session: &mut ComicSession,
    edits: &[BalloonEdit],
    undo_last: bool,
) -> Result<BalloonEditOutcome, ComicError> {
    let mut outcome = BalloonEditOutcome {
        reflowed_pages: Vec::new(),
        pose_renders: 0,
        still_renders: 0,
    };
    for edit in edits {
        let revision = session.comic_revision().ok_or_else(|| {
            ComicError::at(
                COMIC_NOT_BUILT,
                "no comic layout stands in this session",
                None,
                None,
                "lay out a board view first",
            )
        })?;
        outcome = session.edit_balloon(edit.panel, &edit.text, &revision)?;
    }
    if undo_last {
        let revision = session.comic_revision().ok_or_else(|| {
            ComicError::at(
                COMIC_NOT_BUILT,
                "no comic layout stands in this session",
                None,
                None,
                "lay out a board view first",
            )
        })?;
        outcome = session.undo_balloon(&revision)?;
    }
    Ok(outcome)
}
