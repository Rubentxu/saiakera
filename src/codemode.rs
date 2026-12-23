//! Isolated Code Mode connector and host broker (SAI-158).
//!
//! A model-authored TypeScript composition runs *inside* a
//! disposable OpenSandbox guest (Node image pinned by digest) and
//! may invoke only the discovered SDK subset the host grant
//! advertises, through a host broker over HTTP. The host never
//! evaluates model code: it validates every envelope against the
//! project grant, the document revision, the session generation,
//! the wire schema and one aggregate parent budget
//! ([`crate::operation::OperationRegistry`] keyed by the
//! broker-supplied parent `operation_id`), then executes the work
//! itself with the same domain semantics as the installed recipes
//! ([`crate::compare::evaluate_compare`]). Heavy work, assets and
//! permissions never leave the host; the guest receives no paths,
//! documents, images, credentials, shell, process, network or
//! publish primitive — its only network destination is the broker
//! listener, named by the single egress rule of
//! [`crate::sandbox::NetworkStance::BrokerOnly`].
//!
//! Trust boundary, concretely:
//!
//! - Guest → host: a versioned JSON envelope
//!   `{v, seq, nonce, fn, revision, args}` per call, authenticated
//!   by a per-session generation token, replay-protected by
//!   strictly increasing `seq` + single-use `nonce`, and checked
//!   with unknown fields rejected at every level. The guest
//!   cannot supply `operation_id` (unknown field), so it cannot
//!   mint quota: the broker registers one parent budget and
//!   charges every dispatch — retries, format changes, nested
//!   reads — against it.
//! - Host → guest: compact candidate tuples and status words
//!   only. No frame arrays, no pixels, no image payloads, no host
//!   paths. The final proposal is validated (bounded summary,
//!   evidence references that resolve in the host store, unknown
//!   fields — including any self-claimed `verdict` — rejected);
//!   measured status in the outcome comes only from host records.
//!
//! The composition runs with the SAI-157 adapter's fail-closed
//! admission, digest-pinned image, non-root guest and confirmed
//! cleanup; [`run_code_mode`] returns only after the session
//! termination is confirmed (or honestly recorded pending). With
//! Code Mode disabled nothing changes: the direct query and the
//! fixed recipes (`sai.compare`, `orrery-compare`) run exactly as
//! before, and no Cloudflare account or service is involved.

use crate::compare::{
    document_revision, evaluate_compare, CandidateFact, CandidateOutcome, CompareReport,
    CompareRequest, CompareStatus, Goal, YawCandidate, DETAIL_PREFIX,
};
use crate::discovery::{describe_operation, DiscoveryGrant};
use crate::finish::CaptionRect;
use crate::modules::rehearsal::Rehearsal;
use crate::operation::{
    CancellationToken, OperationContext, OperationError, OperationRegistry, ResourceAllowance,
    WorkUnits,
};
use crate::sandbox::{
    verify_disposable_profile, SandboxError, SandboxSession, CleanupState, NetworkStance,
    OpenSandboxConfig, PinnedRecipe, SessionRecord, VerifiedIsolationProfile,
    DEFAULT_MAX_OUTPUT_BYTES, SANDBOX_INVALID_RECIPE, SANDBOX_TRANSPORT,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashSet};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Node guest image pinned by digest (`node:latest` manifest
/// digest observed on the operator node; runtime verified
/// `node v26`, whose default type stripping executes the guest
/// `.ts` composition without a build step).
pub const NODE_IMAGE_BY_DIGEST: &str =
    "docker.io/library/node@sha256:92161bd46fb90ae229ff170d73c37f231bb152f52d2264b72b8ac5d00c760f21";
/// Guest-reachable broker address on rootless Docker deployments:
/// the `host.containers.internal` address the container runtime
/// publishes in every guest `/etc/hosts`. Deployment-configurable
/// through [`CodeModeSpec::broker_target_ip`]; the egress rule and
/// the guest dial name must both come from this one fact.
pub const DEFAULT_BROKER_TARGET_IP: &str = "169.254.1.2";
/// Guest dial name for the broker (`/etc/hosts` in the guest).
pub const DEFAULT_BROKER_HOST_NAME: &str = "host.containers.internal";
/// Wire schema version of the guest↔broker envelope.
pub const ENVELOPE_VERSION: u32 = 1;
/// Schema of one compact compare result crossing to the guest.
pub const CODEMODE_COMPARE_SCHEMA: &str = "saiakera.codemode-compare.v1";
/// Schema of one compact overlay result crossing to the guest
/// (SAI-180): label-position measurements against the protected
/// subject of one host-held base frame.
pub const CODEMODE_OVERLAY_SCHEMA: &str = "saiakera.codemode-overlay.v1";
/// Opaque evidence-reference prefix minted for overlay facts.
/// References carry only the position id and a content digest —
/// never pixels, paths or host geometry beyond the declared
/// rectangle the guest already named by id.
pub const OVERLAY_DETAIL_PREFIX: &str = "sai-overlay-detail/v1:";
/// Byte cap of the compact domain summary one SAI-180 journey
/// reports across routes (AC1: at most 2,048 UTF-8 bytes).
pub const JOURNEY_SUMMARY_MAX_BYTES: usize = 2048;
/// Maximum request body bytes the broker accepts from the guest.
pub const MAX_ENVELOPE_BYTES: usize = 256 * 1024;
/// Maximum guest result line the host parses from stdout.
pub const MAX_GUEST_RESULT_BYTES: usize = 64 * 1024;
/// Maximum proposal summary characters a guest may submit.
pub const MAX_PROPOSAL_SUMMARY_CHARS: usize = 2_000;
/// Maximum evidence references one proposal may carry.
pub const MAX_PROPOSAL_REFS: usize = 16;
/// Maximum candidates one compare call may name.
pub const MAX_CALL_CANDIDATES: usize = 64;

/// Stable code: envelope `v` is not [`ENVELOPE_VERSION`].
pub const UNSUPPORTED_SCHEMA: &str = "unsupported_schema";
/// Stable code: an unknown field (top level or inside `args`)
/// was present; the call was not dispatched and charged nothing.
pub const UNKNOWN_FIELD: &str = "unknown_field";
/// Stable code: a `(seq, nonce)` pair was replayed, or `seq` did
/// not increase within the session generation.
pub const REPLAY_DETECTED: &str = "replay_detected";
/// Stable code: the generation token does not match this session.
pub const STALE_GENERATION: &str = "stale_generation";
/// Stable code: `fn` is not a broker function at all.
pub const UNKNOWN_FUNCTION: &str = "unknown_function";
/// Stable code: `fn` exists but the grant does not offer it.
pub const MISSING_GRANT: &str = "missing_grant";
/// Stable code: the envelope revision is not the grant's current
/// document revision.
pub const STALE_REVISION_CODEMODE: &str = "stale_revision";
/// Stable code: a candidate height/yaw is not advertised.
pub const UNSUPPORTED_CANDIDATE: &str = "unsupported_candidate";
/// Stable code: reserve candidates were requested without
/// a complete first batch — for compare heights a complete
/// `no_match` profile, for overlay positions a complete-miss
/// primary set (SAI-200) — or twice, or mixed into the batch.
pub const SECOND_BATCH_NOT_ALLOWED: &str = "second_batch_not_allowed";
/// Stable code: a proposal tried to tighten or invent authority
/// (evidence reference that does not resolve, unknown chosen id).
pub const FOREIGN_EVIDENCE: &str = "foreign_evidence";

/// Every function name the broker knows, granted or not. A name
/// outside this set is [`UNKNOWN_FUNCTION`]; inside the set but
/// outside the grant is [`MISSING_GRANT`].
pub const KNOWN_FUNCTIONS: &[&str] = &[
    "discover",
    "compare",
    "inspect",
    "submit",
    "review",
    "overlay",
];

/// The host-side grant one Code Mode session is minted under.
/// The document itself never leaves the host: the guest learns
/// the project id, the revision digest, and the advertised
/// profile (heights, yaws, goals, operations) — nothing else.
#[derive(Clone)]
pub struct CodeModeGrant {
    /// Logical project identifier (no host path semantics).
    pub project_id: String,
    /// Authoritative rehearsal document, host-resident.
    pub document: Rehearsal,
    /// Measured subject actor.
    pub subject: String,
    /// Exact invocation seed of the document.
    pub seed: u64,
    /// Discovery grant the projected signatures derive from.
    pub discovery: DiscoveryGrant,
    /// Granted function subset (subset of [`KNOWN_FUNCTIONS`]).
    pub operations: Vec<String>,
    /// Advertised camera heights in metres. When four or more
    /// are advertised, the fourth is the reserve height: it may
    /// be requested only after a complete `no_match` over a first
    /// batch covering every yaw at every earlier height (AC7/AC8).
    pub heights_m: Vec<f32>,
    /// Advertised yaw deltas in degrees.
    pub yaws_deg: Vec<i32>,
    /// Advertised director goals (guest may name any non-empty
    /// duplicate-free subset).
    pub goals: Vec<Goal>,
    /// Shared parent variant allowance for the whole composition.
    pub max_variants: u64,
    /// Shared parent call allowance.
    pub max_calls: u64,
    /// Shared parent wall-clock allowance from broker start.
    pub time_budget: Duration,
    /// Optional timed-overlay profile (SAI-180): when present
    /// and `"overlay"` is in [`Self::operations`], the guest may
    /// ask the broker to measure predeclared label positions
    /// against the protected subject of one host-held base
    /// frame. `None` leaves the binding absent (`missing_grant`
    /// for any grant that does not offer it).
    pub overlay: Option<OverlayProfile>,
}

/// One predeclared label position of an [`OverlayProfile`]:
/// the guest names only the id; the rectangle never needs to
/// cross the boundary for the guest to try it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OverlayPosition {
    /// Host-declared position identifier (opaque to the guest
    /// beyond naming it back).
    pub id: &'static str,
    /// Label rectangle in base-frame pixels.
    pub rect: CaptionRect,
}

/// Host-held timed-overlay subject (SAI-180): one panel of an
/// already-built board, its base control-id frame, and the
/// predeclared label positions a strategy may try. The base
/// ids stay host-resident (shared through an `Arc`, cloned
/// cheaply with the grant); the guest receives only compact
/// per-position counts.
///
/// The candidate set is declared once, here (SAI-200): the
/// first two declared positions are the primaries and the
/// third is the reserve. The reserve may be requested only
/// after every primary has been measured and all of them
/// crossed — a complete miss over the whole primary set,
/// mirroring the compare-height reserve gate, never on
/// partial information (a lone miss, a duplicate retry, or
/// an incomplete measurement cannot unlock it). Batch and
/// primary-set outcomes use one precedence, independent of
/// request order: any `clear` wins (one valid clear ends
/// the search), else any `incomplete`, else `miss`. Results
/// are reported in declaration order, so permuting a request
/// changes neither the outcome nor the charge.
#[derive(Clone)]
pub struct OverlayProfile {
    /// Opaque board panel reference (e.g. an event id), never
    /// a host path.
    pub panel_ref: String,
    /// Montage sample the label sits on (the panel's timed
    /// frame).
    pub sample: u32,
    /// Base-frame width in pixels.
    pub width: u32,
    /// Base-frame height in pixels.
    pub height: u32,
    /// Render id of the protected subject in `base_ids`.
    pub subject_render_id: u32,
    /// Host-held base control ids, row-major `width * height`.
    pub base_ids: Arc<[u32]>,
    /// Predeclared positions (at most three are meaningful:
    /// two primaries plus one reserve; positions declared
    /// beyond the third are not admitted by the broker).
    pub positions: Vec<OverlayPosition>,
}

impl OverlayProfile {
    /// The primary set: the first two declared positions
    /// (every declared position when fewer than three exist).
    /// The reserve unlocks only when this set is complete.
    pub fn primary_positions(&self) -> &[OverlayPosition] {
        let n = self.positions.len().min(2);
        &self.positions[..n]
    }

    /// The reserve: the third declared position, when the
    /// profile declares one.
    pub fn reserve_position(&self) -> Option<&OverlayPosition> {
        self.positions.get(2)
    }
}

/// Order-independent batch precedence for overlay statuses
/// (SAI-200): any `clear` wins, else any `incomplete`, else
/// `miss`. Per-position `crosses` counts toward `miss`.
fn overlay_batch_status<'a>(statuses: impl Iterator<Item = &'a str>) -> &'static str {
    let (mut clear, mut incomplete) = (false, false);
    for status in statuses {
        match status {
            "clear" => clear = true,
            "incomplete" => incomplete = true,
            _ => {}
        }
    }
    if clear {
        "clear"
    } else if incomplete {
        "incomplete"
    } else {
        "miss"
    }
}

/// Merged primary-set outcome (SAI-200): `Some` only when
/// every declared primary has been measured this revision;
/// `None` while coverage is partial.
fn overlay_primary_merged(
    profile: &OverlayProfile,
    primary_statuses: &BTreeMap<String, String>,
) -> Option<&'static str> {
    let primaries = profile.primary_positions();
    if primaries.is_empty()
        || !primaries
            .iter()
            .all(|p| primary_statuses.contains_key(p.id))
    {
        return None;
    }
    Some(overlay_batch_status(
        primary_statuses.values().map(|s| s.as_str()),
    ))
}

/// Whether a label rectangle lies fully inside the frame.
fn overlay_rect_inside(profile: &OverlayProfile, rect: CaptionRect) -> bool {
    rect.width > 0
        && rect.height > 0
        && rect
            .x
            .checked_add(rect.width)
            .is_some_and(|end| end <= profile.width)
        && rect
            .y
            .checked_add(rect.height)
            .is_some_and(|end| end <= profile.height)
}

/// One host-measured overlay fact: how many protected-subject
/// pixels a label position would cover on the base frame.
/// `status` is `clear` (covers none), `crosses` (covers some)
/// or `incomplete` (the base mask cannot certify this
/// position — truncated ids, no subject pixels, or a rectangle
/// outside the frame). It is the same fact the fixed host route
/// measures directly, so both routes mint identical references.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct OverlayFact {
    /// Predeclared position id.
    pub position_id: String,
    /// Label rectangle left edge (pixels).
    pub x: u32,
    /// Label rectangle top edge (pixels).
    pub y: u32,
    /// Label rectangle width (pixels).
    pub width: u32,
    /// Label rectangle height (pixels).
    pub height: u32,
    /// Protected-subject pixels inside the rectangle.
    pub covered_subject_px: u32,
    /// Protected-subject pixels in the whole base frame.
    pub subject_px: u32,
    /// `clear`, `crosses` or `incomplete`.
    pub status: String,
    /// Opaque evidence reference resolvable through `inspect`.
    pub reference: String,
}

/// Full-mask preparation for one bound overlay subject
/// (SAI-200): the whole-frame subject count and base
/// completeness, computed once per subject and revision
/// instead of rescanning the base frame per position. The
/// broker caches one preparation and counts it separately
/// from sampled rectangle pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PreparedOverlayMask {
    /// Protected-subject pixels in the whole base frame.
    pub subject_px: u32,
    /// Whether the base frame can certify measurements:
    /// its length matches the declared frame and it holds
    /// at least one subject pixel.
    pub mask_complete: bool,
}

/// Prepares the full-mask facts of `profile`: one scan over
/// the host-held base ids.
pub fn prepare_overlay_mask(profile: &OverlayProfile) -> PreparedOverlayMask {
    let subject_px = profile
        .base_ids
        .iter()
        .filter(|&&id| id == profile.subject_render_id)
        .count();
    let subject_px = u32::try_from(subject_px).unwrap_or(u32::MAX);
    let mask_complete = profile.base_ids.len()
        == (u64::from(profile.width) * u64::from(profile.height)) as usize
        && subject_px > 0;
    PreparedOverlayMask {
        subject_px,
        mask_complete,
    }
}

/// Measures one predeclared label position over the profile's
/// base frame: counts protected-subject pixels inside the
/// rectangle. Pure host arithmetic over already-drawn ids —
/// no render, no physics, no encode. A rectangle outside the
/// frame, a truncated base mask, or a base frame without the
/// subject yields `incomplete`, never a silent clear.
pub fn measure_overlay_position(
    profile: &OverlayProfile,
    position: &OverlayPosition,
) -> OverlayFact {
    let prepared = prepare_overlay_mask(profile);
    measure_overlay_position_prepared(profile, position, &prepared)
}

/// [`measure_overlay_position`] over an already-prepared mask:
/// the sampled-rectangle work only, with no full-frame rescan.
pub fn measure_overlay_position_prepared(
    profile: &OverlayProfile,
    position: &OverlayPosition,
    prepared: &PreparedOverlayMask,
) -> OverlayFact {
    let rect = position.rect;
    let subject_px = prepared.subject_px;
    let complete = overlay_rect_inside(profile, rect) && prepared.mask_complete;
    let covered_subject_px = if complete {
        let stride = profile.width as usize;
        let mut covered = 0u32;
        for row in rect.y..rect.y + rect.height {
            let start = row as usize * stride + rect.x as usize;
            covered += profile.base_ids[start..start + rect.width as usize]
                .iter()
                .filter(|&&id| id == profile.subject_render_id)
                .count() as u32;
        }
        covered
    } else {
        0
    };
    let status = if !complete {
        "incomplete"
    } else if covered_subject_px == 0 {
        "clear"
    } else {
        "crosses"
    };
    let material = format!(
        "sai180-overlay:{}:{}:{}:{}:{}:{}:{}:{}:{}:{}",
        profile.panel_ref,
        profile.sample,
        position.id,
        rect.x,
        rect.y,
        rect.width,
        rect.height,
        covered_subject_px,
        subject_px,
        status
    );
    let digest = blake3::hash(material.as_bytes()).to_hex().to_string();
    OverlayFact {
        position_id: position.id.to_string(),
        x: rect.x,
        y: rect.y,
        width: rect.width,
        height: rect.height,
        covered_subject_px,
        subject_px,
        status: status.to_string(),
        reference: format!("{OVERLAY_DETAIL_PREFIX}{}:{:.32}", position.id, digest),
    }
}

impl CodeModeGrant {
    /// Mints a grant over `document` with the standard Code Mode
    /// profile: operations `discover/compare/inspect/submit`,
    /// ±180° yaws, both director goals, eight shared variants.
    pub fn new(document: Rehearsal, subject: impl Into<String>, seed: u64) -> Self {
        CodeModeGrant {
            project_id: "orrery-compare-project".to_string(),
            document,
            subject: subject.into(),
            seed,
            discovery: DiscoveryGrant::cli(),
            operations: vec![
                "discover".into(),
                "compare".into(),
                "inspect".into(),
                "submit".into(),
            ],
            heights_m: vec![1.0, 1.3, 1.6, 1.9],
            yaws_deg: vec![180, -180],
            goals: vec![Goal::ShowTransit, Goal::ClearSubject],
            max_variants: 8,
            max_calls: 64,
            time_budget: Duration::from_secs(600),
            overlay: None,
        }
    }

    /// The document revision this grant currently binds.
    pub fn revision(&self) -> String {
        document_revision(&self.document, &self.subject, self.seed)
    }

    /// Advertised heights as integer millimetres-metres (×1000),
    /// the exact comparison form for wire floats.
    pub fn heights_milli(&self) -> Vec<i32> {
        self.heights_m.iter().map(|h| height_milli(*h)).collect()
    }

    /// The reserve height (fourth advertised) as milli-metres,
    /// when the profile has one.
    pub fn reserve_height_milli(&self) -> Option<i32> {
        self.heights_milli().get(3).copied()
    }

    /// The first-batch profile: every advertised yaw at every
    /// non-reserve height, as `(yaw_deg, height_milli)` pairs.
    pub fn first_batch_profile(&self) -> HashSet<(i32, i32)> {
        let millis = self.heights_milli();
        let first: &[i32] = if millis.len() >= 4 { &millis[..3] } else { &millis };
        let mut out = HashSet::new();
        for yaw in &self.yaws_deg {
            for h in first {
                out.insert((*yaw, *h));
            }
        }
        out
    }
}

/// Exact milli-metre form of a height in metres.
pub fn height_milli(height_m: f32) -> i32 {
    (height_m * 1000.0).round() as i32
}

/// Sets the camera eye height (metres) on every shot of a cloned
/// document — scene camera, shot cameras and their path keys —
/// leaving targets and worlds untouched. Host-side only: this is
/// how a `(yaw, height)` variant becomes a real native measure
/// through the existing [`evaluate_compare`] semantics.
pub fn with_eye_height(document: &Rehearsal, height_m: f32) -> Rehearsal {
    let mut doc = document.clone();
    doc.scene.camera.eye[1] = height_m;
    if let Some(end) = &mut doc.scene.camera.eye_end {
        end[1] = height_m;
    }
    for shot in &mut doc.cameras {
        shot.camera.eye[1] = height_m;
        if let Some(end) = &mut shot.camera.eye_end {
            end[1] = height_m;
        }
        if let Some(path) = &mut shot.path {
            for key in &mut path.keys {
                key.eye[1] = height_m;
            }
        }
    }
    doc
}

// ---------------------------------------------------------------------
// Wire envelope (guest → broker) and per-function args. Every level
// denies unknown fields: a guest-supplied `operation_id` (top level
// or inside args), a self-claimed `verdict`/`measured` flag, a
// `persist` attempt or any other unadvertised field rejects the
// message before dispatch and charges nothing.
// ---------------------------------------------------------------------

/// One guest→broker message. `revision` echoes the revision the
/// broker's `discover` returned (empty before the first call,
/// which must be `discover`); dispatching functions must match
/// the grant's current revision exactly.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope {
    v: u32,
    seq: u64,
    nonce: String,
    #[serde(rename = "fn")]
    func: String,
    revision: String,
    args: Value,
}

/// `compare` candidate as data: a yaw delta and a camera height.
/// No ids, paths or documents cross — the broker mints ids.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct CandidateInput {
    yaw_deg: i32,
    height_m: f32,
}

/// `compare` arguments.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct CompareArgs {
    candidates: Vec<CandidateInput>,
    goals: Vec<String>,
    #[serde(default = "default_limit")]
    limit: u32,
    #[serde(default)]
    images: u32,
}
fn default_limit() -> u32 {
    2
}

/// `overlay` arguments (SAI-180): predeclared position ids to
/// measure this dispatch, and the literal image count `0` —
/// image bytes never cross to the guest.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct OverlayArgs {
    positions: Vec<String>,
    #[serde(default)]
    images: u32,
}

/// `inspect` arguments: one opaque evidence reference.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct InspectArgs {
    #[serde(rename = "ref")]
    reference: String,
}

/// `submit` arguments: the guest's bounded proposal. `verdict`,
/// `measured`, `claim` or any other authority-claiming field is
/// unknown here and rejects — measured status is host-owned.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ProposalInput {
    summary: String,
    #[serde(default)]
    evidence_refs: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    chosen: Option<String>,
}

/// A validated guest proposal, retained by the broker/host.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct GuestProposal {
    /// Guest-authored bounded summary (never a measured verdict).
    pub summary: String,
    /// Evidence references resolved against the host store.
    pub evidence_refs: Vec<String>,
    /// Chosen variant id, when the guest named a stored candidate.
    pub chosen: Option<String>,
}

/// Host-owned snapshot of one broker session, returned to the
/// product caller after shutdown. Counters are the broker's own
/// records; the guest cannot forge them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrokerSnapshot {
    /// Parent operation identity the broker supplied on every
    /// composed host request (minted host-side, never guest-set).
    pub parent_operation_id: String,
    /// Session generation id (digest prefix of the token).
    pub generation: String,
    /// Dispatched calls per function name.
    pub calls_by_fn: BTreeMap<String, u64>,
    /// Rejected messages per stable code.
    pub rejections_by_code: BTreeMap<String, u64>,
    /// Variants charged against the shared parent allowance.
    pub variants_used: u64,
    /// Variant allowance of the grant.
    pub variants_limit: u64,
    /// Calls charged against the shared parent allowance.
    pub calls_used: u64,
    /// Status of the completed first batch, when one completed.
    pub first_batch_status: Option<String>,
    /// Whether the reserve (fourth-height) batch was dispatched.
    pub reserve_dispatched: bool,
    /// Evidence references minted into the host store.
    pub evidence_refs: Vec<String>,
    /// Overlay evidence references minted this session (SAI-180).
    pub overlay_refs: Vec<String>,
    /// Status of the completed primary set (`miss`, `clear`
    /// or `incomplete`), when every primary has been
    /// measured this revision; `None` while coverage is
    /// partial (SAI-200).
    pub overlay_first_batch_status: Option<String>,
    /// Whether the reserve (third) overlay position dispatched.
    pub overlay_reserve_dispatched: bool,
    /// Overlay positions evaluated across the session:
    /// sampled-rectangle executions, one per measured
    /// position per dispatch (retries included).
    pub overlay_positions_evaluated: u64,
    /// Primaries measured this revision, of the declared
    /// primary set (SAI-200 coverage).
    pub overlay_primaries_measured: u64,
    /// Full-mask preparations executed by the broker: one
    /// per bound subject and revision, counted separately
    /// from sampled pixels (SAI-200).
    pub overlay_mask_preparations: u64,
    /// Rectangle pixels actually sampled by broker
    /// measurements (complete rectangles only, SAI-200).
    pub overlay_sampled_px: u64,
    /// Validated guest proposals accepted by `submit`.
    pub proposals: Vec<GuestProposal>,
    /// Image payloads returned to the guest (always zero).
    pub images_returned: u64,
    /// Whether the broker's cancellation token was cancelled.
    pub cancelled: bool,
}

struct StoredReport {
    height_milli: i32,
    report: CompareReport,
}

/// Cached full-mask preparation binding (SAI-200): one per
/// bound subject and revision.
struct CachedOverlayMask {
    revision: String,
    panel_ref: String,
    sample: u32,
    subject_render_id: u32,
    width: u32,
    height: u32,
    base_len: usize,
    prepared: PreparedOverlayMask,
}

struct CoreState {
    grant: CodeModeGrant,
    revision: String,
    last_seq: u64,
    seen_nonces: HashSet<String>,
    reports: Vec<StoredReport>,
    first_batch_status: Option<CompareStatus>,
    reserve_dispatched: bool,
    overlay_facts: BTreeMap<String, OverlayFact>,
    overlay_stale_refs: HashSet<String>,
    overlay_first_batch_status: Option<String>,
    overlay_reserve_dispatched: bool,
    overlay_positions_evaluated: u64,
    overlay_primary_statuses: BTreeMap<String, String>,
    overlay_mask_cache: Option<CachedOverlayMask>,
    overlay_mask_preparations: u64,
    overlay_sampled_px: u64,
    calls_by_fn: BTreeMap<String, u64>,
    rejections_by_code: BTreeMap<String, u64>,
    proposals: Vec<GuestProposal>,
}

/// The broker core: transport-independent validation + dispatch.
/// One core serves one session generation under one parent
/// operation budget; every dispatch charges that budget, so
/// retries, format changes and nested reads cannot mint quota.
pub struct BrokerCore {
    state: Mutex<CoreState>,
    token: String,
    generation: String,
    parent_operation_id: String,
    budget: Arc<crate::operation::OperationBudget>,
    token_cancel: CancellationToken,
}

/// Bounded permitted alternative for a capability denial
/// (SAI-203, AC3): named for the codes where the guest can
/// still do permitted work. It carries no host path, no
/// install primitive and no grant expansion — the parent
/// allowance and granted function set are untouched by
/// every failed branch.
fn permitted_alternative(code: &str) -> Option<&'static str> {
    match code {
        UNKNOWN_FUNCTION => Some(
            "permitted alternative: call one of the broker functions granted in discover \
             (discover, compare, inspect, submit as granted); no other host function exists",
        ),
        MISSING_GRANT => Some(
            "permitted alternative: use only the granted operations from discover; \
             request the missing capability from the host operator",
        ),
        SECOND_BATCH_NOT_ALLOWED => Some(
            "permitted alternative: finish the first batch and submit its evidence; \
             the reserve batch unlocks only on its stated condition",
        ),
        _ => None,
    }
}

fn broker_error(code: &str, message: impl Into<String>) -> (u16, Value) {
    let message = message.into();
    let mut body = json!({"v": ENVELOPE_VERSION, "ok": false, "code": code, "message": message});
    if let Some(alternative) = permitted_alternative(code) {
        body["alternative"] = json!(alternative);
    }
    (200, body)
}

fn ok_response(result: Value) -> (u16, Value) {
    (200, json!({"v": ENVELOPE_VERSION, "ok": true, "code": "ok", "result": result}))
}

impl BrokerCore {
    /// Creates a core for one guest session. `parent_operation_id`
    /// is minted host-side (see [`mint_parent_operation_id`]) and
    /// registered in `registry` under the grant's allowance; the
    /// guest never supplies it.
    pub fn new(
        grant: CodeModeGrant,
        token: String,
        parent_operation_id: String,
        registry: &OperationRegistry,
    ) -> Result<Arc<Self>, OperationError> {
        let generation = blake3::hash(token.as_bytes()).to_hex().to_string()[..16].to_string();
        let allowance = ResourceAllowance {
            calls: grant.max_calls,
            samples: 4_000_000,
            variants: grant.max_variants,
            pixels: 1_000_000_000,
            result_bytes: 16 * 1024 * 1024,
            time: Some(grant.time_budget),
        };
        let budget = registry.budget_for(&parent_operation_id, allowance)?;
        let revision = grant.revision();
        Ok(Arc::new(BrokerCore {
            state: Mutex::new(CoreState {
                grant,
                revision,
                last_seq: 0,
                seen_nonces: HashSet::new(),
                reports: Vec::new(),
                first_batch_status: None,
                reserve_dispatched: false,
                overlay_facts: BTreeMap::new(),
                overlay_stale_refs: HashSet::new(),
                overlay_first_batch_status: None,
                overlay_reserve_dispatched: false,
                overlay_positions_evaluated: 0,
                overlay_primary_statuses: BTreeMap::new(),
                overlay_mask_cache: None,
                overlay_mask_preparations: 0,
                overlay_sampled_px: 0,
                calls_by_fn: BTreeMap::new(),
                rejections_by_code: BTreeMap::new(),
                proposals: Vec::new(),
            }),
            token,
            generation,
            parent_operation_id,
            budget,
            token_cancel: CancellationToken::new(),
        }))
    }

    /// Session generation id this core authenticates.
    pub fn generation(&self) -> &str {
        &self.generation
    }

    /// Requests cancellation: later dispatches reject with
    /// `operation_cancelled` and in-flight compares abort at the
    /// next shared-context checkpoint.
    pub fn cancel(&self) {
        self.token_cancel.cancel();
    }

    /// Replaces the authoritative document (revision moves).
    /// Stored evidence is dropped with the old revision; later
    /// guest envelopes echoing the old revision reject stale.
    pub fn rotate_document(&self, document: Rehearsal) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state.grant.document = document;
        state.revision = state.grant.revision();
        state.reports.clear();
        state.first_batch_status = None;
        state.reserve_dispatched = false;
        // Overlay facts minted under the old revision expire:
        // their references move to the stale set so a later
        // `inspect` names the expiry instead of a foreign ref.
        let expired: Vec<String> = state.overlay_facts.keys().cloned().collect();
        state.overlay_facts.clear();
        state.overlay_stale_refs.extend(expired);
        state.overlay_first_batch_status = None;
        state.overlay_reserve_dispatched = false;
        // SAI-200: coverage and the prepared mask bind to the
        // old revision; both reset, while session work
        // counters stay cumulative.
        state.overlay_primary_statuses.clear();
        state.overlay_mask_cache = None;
    }

    fn reject(&self, code: &str, message: impl Into<String>) -> (u16, Value) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        *state.rejections_by_code.entry(code.to_string()).or_insert(0) += 1;
        drop(state);
        broker_error(code, message)
    }

    fn shared_ctx(&self) -> OperationContext {
        OperationContext::with_shared_budget(self.token_cancel.clone(), self.budget.clone())
    }

    fn budget_view(&self) -> Value {
        let usage = self.budget.usage();
        json!({
            "variants_used": usage.variants.used,
            "variants_limit": usage.variants.limit,
            "calls_used": usage.calls.used,
            "calls_limit": usage.calls.limit,
            "samples_used": usage.samples.used,
            "parent_operation_id": self.parent_operation_id,
        })
    }

    /// Host-owned snapshot of counters and retained evidence.
    pub fn snapshot(&self) -> BrokerSnapshot {
        let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let usage = self.budget.usage();
        let mut evidence_refs = Vec::new();
        for stored in &state.reports {
            for outcome in stored.report.candidates.values() {
                let fact = match outcome {
                    CandidateOutcome::Evaluated(f) => f,
                    CandidateOutcome::Failed(_) => continue,
                };
                evidence_refs.push(crate::compare::detail_handle(&fact.id, &stored.report.revision));
            }
        }
        evidence_refs.sort();
        BrokerSnapshot {
            parent_operation_id: self.parent_operation_id.clone(),
            generation: self.generation.clone(),
            calls_by_fn: state.calls_by_fn.clone(),
            rejections_by_code: state.rejections_by_code.clone(),
            variants_used: usage.variants.used,
            variants_limit: usage.variants.limit,
            calls_used: usage.calls.used,
            first_batch_status: state.first_batch_status.map(|s| status_word(s).to_string()),
            reserve_dispatched: state.reserve_dispatched,
            evidence_refs,
            overlay_refs: state.overlay_facts.keys().cloned().collect(),
            overlay_first_batch_status: state.overlay_first_batch_status.clone(),
            overlay_reserve_dispatched: state.overlay_reserve_dispatched,
            overlay_positions_evaluated: state.overlay_positions_evaluated,
            overlay_primaries_measured: state.overlay_primary_statuses.len() as u64,
            overlay_mask_preparations: state.overlay_mask_preparations,
            overlay_sampled_px: state.overlay_sampled_px,
            proposals: state.proposals.clone(),
            images_returned: 0,
            cancelled: self.token_cancel.is_cancelled(),
        }
    }

    /// Handles one raw guest request body. `token_header` is the
    /// session generation token presented by the caller. Returns
    /// `(http_status, response_json)`; every broker-level refusal
    /// is a 200 with `ok:false` and a stable code so the guest
    /// shim can branch on it, while transport-shape failures
    /// (oversized/unparseable) are 400s with the same envelope.
    pub fn handle(&self, token_header: Option<&str>, body: &[u8]) -> (u16, Value) {
        if token_header != Some(self.token.as_str()) {
            return self.reject(STALE_GENERATION, "session generation token does not match");
        }
        if body.len() > MAX_ENVELOPE_BYTES {
            return self.reject(UNKNOWN_FIELD, "envelope exceeds the size bound");
        }
        let raw: Value = match serde_json::from_slice(body) {
            Ok(v) => v,
            Err(e) => return self.reject(UNKNOWN_FIELD, format!("envelope is not JSON: {e}")),
        };
        // Top-level unknown-field gate before typed parsing, so a
        // guest `operation_id` (or any extra key) is named, never
        // silently dropped.
        const ALLOWED: &[&str] = &["v", "seq", "nonce", "fn", "revision", "args"];
        if let Some(obj) = raw.as_object() {
            for key in obj.keys() {
                if !ALLOWED.contains(&key.as_str()) {
                    return self.reject(
                        UNKNOWN_FIELD,
                        format!("unknown envelope field `{key}`"),
                    );
                }
            }
        } else {
            return self.reject(UNKNOWN_FIELD, "envelope is not an object");
        }
        let env: Envelope = match serde_json::from_value(raw) {
            Ok(e) => e,
            Err(e) => {
                return self.reject(UNKNOWN_FIELD, format!("envelope shape rejected: {e}"))
            }
        };
        if env.v != ENVELOPE_VERSION {
            return self.reject(
                UNSUPPORTED_SCHEMA,
                format!("envelope version {} is not {ENVELOPE_VERSION}", env.v),
            );
        }
        // Replay gate: strictly increasing seq, single-use nonce,
        // recorded before dispatch so a replayed dispatch — even
        // of a rejected call — can never charge twice.
        {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if env.seq <= state.last_seq || state.seen_nonces.contains(&env.nonce) {
                drop(state);
                return self.reject(
                    REPLAY_DETECTED,
                    "seq/nonce replay within this session generation",
                );
            }
            state.last_seq = env.seq;
            state.seen_nonces.insert(env.nonce.clone());
        }
        if !KNOWN_FUNCTIONS.contains(&env.func.as_str()) {
            return self.reject(
                UNKNOWN_FUNCTION,
                format!("`{}` is not a broker function; no path, process, network or persist primitive exists here", env.func),
            );
        }
        let (granted, current_revision) = {
            let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            (
                state.grant.operations.iter().any(|op| op == &env.func),
                state.revision.clone(),
            )
        };
        if !granted {
            return self.reject(
                MISSING_GRANT,
                format!("`{}` is not granted to this session", env.func),
            );
        }
        if self.token_cancel.is_cancelled() {
            return self.reject(
                crate::operation::OPERATION_CANCELLED,
                "the broker session was cancelled; nothing further dispatches",
            );
        }
        // `discover` bootstraps the revision; every dispatching
        // function must echo the current one exactly.
        if env.func != "discover" && env.revision != current_revision {
            return self.reject(
                STALE_REVISION_CODEMODE,
                format!(
                    "envelope revision `{}` is not the current document revision",
                    env.revision
                ),
            );
        }
        let result = match env.func.as_str() {
            "discover" => self.dispatch_discover(&env),
            "compare" => self.dispatch_compare(&env),
            "inspect" => self.dispatch_inspect(&env),
            "submit" => self.dispatch_submit(&env),
            "overlay" => self.dispatch_overlay(&env),
            _ => unreachable!("known+granted gated above"),
        };
        // Charge the response bytes against the same parent budget.
        if let Ok((_, value)) = &result {
            if value.get("ok").and_then(Value::as_bool) == Some(true) {
                let len = serde_json::to_vec(value).map(|b| b.len() as u64).unwrap_or(0);
                if let Err(e) = self.budget.charge_work(WorkUnits::result_bytes(len)) {
                    return self.reject(e.code, e.message);
                }
            }
        }
        match result {
            Ok(pair) => pair,
            Err(pair) => pair,
        }
    }

    fn charge_call(&self, ctx: &OperationContext, func: &str) -> Result<(), (u16, Value)> {
        ctx.charge_work(WorkUnits::call())
            .map_err(|e| self.reject(e.code, e.message.clone()))?;
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        *state.calls_by_fn.entry(func.to_string()).or_insert(0) += 1;
        Ok(())
    }

    fn dispatch_discover(&self, env: &Envelope) -> Result<(u16, Value), (u16, Value)> {
        // Args must be an empty object — unknown fields reject.
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct DiscoverArgs {}
        if serde_json::from_value::<DiscoverArgs>(env.args.clone()).is_err() {
            return Err(self.reject(
                UNKNOWN_FIELD,
                "discover args must be an empty object",
            ));
        }
        let ctx = self.shared_ctx();
        self.charge_call(&ctx, "discover")?;
        let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let grant = &state.grant;
        let operations: Vec<Value> = grant
            .operations
            .iter()
            .map(|name| {
                json!({
                    "name": name,
                    "signature": projected_signature(name),
                    "description": describe_operation(name, &grant.discovery)
                        .ok()
                        .and_then(|d| d.get("summary").and_then(Value::as_str).map(String::from))
                        .unwrap_or_default(),
                })
            })
            .collect();
        Ok(ok_response(json!({
            "schema": "saiakera.codemode-discover.v1",
            "project_id": grant.project_id,
            "revision": state.revision,
            "subject": grant.subject,
            "operations": operations,
            "typescript": project_typescript_signatures(grant),
            "heights_m": grant.heights_m,
            "yaws_deg": grant.yaws_deg,
            "goals": grant.goals.iter().map(|g| g.word()).collect::<Vec<_>>(),
            "variants_limit": grant.max_variants,
            "overlay_profile": grant.overlay.as_ref().map(|p| json!({
                "panel_ref": p.panel_ref,
                "sample": p.sample,
                "positions": p.positions.iter().map(|pos| pos.id).collect::<Vec<_>>(),
            })),
            "budget": self.budget_view(),
        })))
    }

    fn dispatch_compare(&self, env: &Envelope) -> Result<(u16, Value), (u16, Value)> {
        let args: CompareArgs = match serde_json::from_value(env.args.clone()) {
            Ok(a) => a,
            Err(e) => {
                return Err(self.reject(
                    UNKNOWN_FIELD,
                    format!("compare args rejected: {e}"),
                ))
            }
        };
        if args.images != 0 {
            return Err(self.reject(
                crate::compare::IMAGES_NOT_SUPPORTED,
                format!("compare encodes no images; images must be 0, not {}", args.images),
            ));
        }
        if args.limit == 0 || args.limit > crate::compare::MAX_COMPARE_LIMIT {
            return Err(self.reject(
                crate::compare::INVALID_LIMIT,
                format!("limit {} is outside the admitted 1..=2 policy", args.limit),
            ));
        }
        if args.candidates.is_empty() || args.candidates.len() > MAX_CALL_CANDIDATES {
            return Err(self.reject(
                UNSUPPORTED_CANDIDATE,
                format!(
                    "compare names {} candidates; admitted 1..={MAX_CALL_CANDIDATES}",
                    args.candidates.len()
                ),
            ));
        }
        // Snapshot the grant profile; the state lock is released
        // before any measurement (and never held across a reject,
        // which locks the same mutex to count itself).
        let grant = {
            let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            state.grant.clone()
        };
        let mut goals: Vec<Goal> = Vec::new();
        {
            let mut seen: Vec<Goal> = Vec::new();
            for word in &args.goals {
                let goal = match Goal::parse(word) {
                    Ok(g) => g,
                    Err(e) => {
                        return Err(self.reject(crate::compare::INVALID_GOALS, e.message.clone()))
                    }
                };
                if !grant.goals.contains(&goal) || seen.contains(&goal) {
                    return Err(self.reject(
                        crate::compare::INVALID_GOALS,
                        format!("goal `{word}` is not advertised or is duplicated"),
                    ));
                }
                seen.push(goal);
                goals.push(goal);
            }
            if goals.is_empty() {
                return Err(self.reject(
                    crate::compare::INVALID_GOALS,
                    "a compare request names no goals",
                ));
            }
        }
        let heights = grant.heights_milli();
        let mut normalized: Vec<(i32, i32)> = Vec::with_capacity(args.candidates.len());
        for cand in &args.candidates {
            let milli = height_milli(cand.height_m);
            if !grant.yaws_deg.contains(&cand.yaw_deg) || !heights.contains(&milli) {
                return Err(self.reject(
                    UNSUPPORTED_CANDIDATE,
                    format!(
                        "candidate yaw {} at {} m is not advertised by this grant",
                        cand.yaw_deg, cand.height_m
                    ),
                ));
            }
            let pair = (cand.yaw_deg, milli);
            if normalized.contains(&pair) {
                return Err(self.reject(
                    UNSUPPORTED_CANDIDATE,
                    format!("candidate yaw {} at {} m is named twice", cand.yaw_deg, cand.height_m),
                ));
            }
            normalized.push(pair);
        }
        // Reserve-height gate (AC7/AC8): the fourth advertised
        // height may be requested only as its own batch, once,
        // after a single dispatch covering the whole first-batch
        // profile completed with `no_match`.
        let reserve = grant.reserve_height_milli();
        let has_reserve = reserve.is_some_and(|r| normalized.iter().any(|(_, h)| *h == r));
        let has_first = normalized.iter().any(|(_, h)| Some(*h) != reserve);
        if has_reserve {
            let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            let allowed = !has_first
                && !state.reserve_dispatched
                && state.first_batch_status == Some(CompareStatus::NoMatch);
            drop(state);
            if !allowed {
                return Err(self.reject(
                    SECOND_BATCH_NOT_ALLOWED,
                    "the reserve height requires a completed no_match first batch, as its own batch, once",
                ));
            }
        }
        let ctx = self.shared_ctx();
        self.charge_call(&ctx, "compare")?;
        // Aggregate variant charge against the shared parent
        // allowance, whole-call atomic: the ninth variant (even
        // under a changed goal/limit profile) rejects before any
        // measurement and charges nothing.
        ctx.charge_work(WorkUnits {
            variants: normalized.len() as u64,
            ..WorkUnits::default()
        })
        .map_err(|e: OperationError| self.reject(e.code, e.message.clone()))?;
        if has_reserve {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            state.reserve_dispatched = true;
        }
        // Group by height; each group is one native
        // `evaluate_compare` over the height-shifted document
        // clone — the installed recipe's exact semantics.
        let mut by_height: BTreeMap<i32, Vec<i32>> = BTreeMap::new();
        for (yaw, milli) in &normalized {
            by_height.entry(*milli).or_default().push(*yaw);
        }
        let mut attempts: Vec<Value> = Vec::new();
        let mut merged_picks: Vec<Value> = Vec::new();
        let mut merged_status = CompareStatus::NoMatch;
        let mut evaluated_total = 0usize;
        for (milli, yaws) in &by_height {
            let height_m = *milli as f32 / 1000.0;
            let document = with_eye_height(&grant.document, height_m);
            let request = CompareRequest {
                document,
                subject: grant.subject.clone(),
                seed: grant.seed,
                goals: goals.clone(),
                candidates: yaws.iter().map(|y| YawCandidate::named(*y)).collect(),
                limit: args.limit,
                images: 0,
                expected_revision: None,
            };
            let report = match evaluate_compare(&request, &ctx) {
                Ok(r) => r,
                Err(e) => return Err(self.reject(e.code, e.message.clone())),
            };
            evaluated_total += report.totals.candidates_evaluated;
            // Merged status: any incomplete group dominates, then
            // any review, else a complete no_match.
            match report.status {
                CompareStatus::Incomplete => merged_status = CompareStatus::Incomplete,
                CompareStatus::Review => {
                    if merged_status != CompareStatus::Incomplete {
                        merged_status = CompareStatus::Review;
                    }
                }
                CompareStatus::NoMatch => {}
            }
            let mut cand_views: Vec<Value> = Vec::new();
            for outcome in report.candidates.values() {
                match outcome {
                    CandidateOutcome::Evaluated(fact) => {
                        cand_views.push(compact_candidate(fact, *milli, &report.revision));
                    }
                    CandidateOutcome::Failed(f) => {
                        let yaw = yaw_from_candidate_id(&f.id);
                        cand_views.push(json!({
                            "id": variant_id(yaw, *milli),
                            "yaw_deg": yaw,
                            "height_m": height_m,
                            "status": "failed",
                            "code": f.code,
                            "message": f.message,
                        }));
                    }
                }
            }
            for pick in &report.picks {
                merged_picks.push(json!({
                    "id": variant_id(pick.yaw_deg, *milli),
                    "yaw_deg": pick.yaw_deg,
                    "height_m": height_m,
                    "goals": pick.goals.iter().map(|g| g.word()).collect::<Vec<_>>(),
                    "ref": pick.reference,
                    "worst_fraction": pick.worst_fraction,
                    "worst_frame": pick.worst_frame,
                }));
            }
            attempts.push(json!({
                "height_m": height_m,
                "status": status_word(report.status),
                "revision": report.revision,
                "candidates": cand_views,
                "totals": {
                    "requested": report.totals.candidates_requested,
                    "evaluated": report.totals.candidates_evaluated,
                    "failed": report.totals.candidates_failed,
                    "view_checks": report.totals.view_checks,
                    "world_instants_resolved": report.totals.world_instants_resolved,
                },
                "gaps": report.gaps.len(),
            }));
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            state.reports.push(StoredReport {
                height_milli: *milli,
                report,
            });
        }
        // Record first-batch completion when this single dispatch
        // covered the whole first profile at non-reserve heights.
        if !has_reserve {
            let covered: HashSet<(i32, i32)> = normalized.iter().copied().collect();
            if covered == grant.first_batch_profile() {
                let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
                state.first_batch_status = Some(merged_status);
            }
        }
        Ok(ok_response(json!({
            "schema": CODEMODE_COMPARE_SCHEMA,
            "status": status_word(merged_status),
            "revision": grant.revision(),
            "attempts": attempts,
            "picks": merged_picks,
            "variants_requested": normalized.len(),
            "variants_evaluated": evaluated_total,
            "images": 0,
            "claim": crate::compare::COMPARE_CLAIM,
            "budget": self.budget_view(),
        })))
    }

    /// SAI-180 overlay dispatch: measures predeclared label
    /// positions over the grant's host-held base frame and
    /// returns compact counts only. Reserve discipline mirrors
    /// compare heights (SAI-200): the third declared position
    /// may be requested only as its own batch, once, after a
    /// complete miss over the whole primary set — every
    /// primary measured, none clear or incomplete. Partial
    /// coverage never unlocks it. The full mask is prepared
    /// once per bound subject and revision; sampled rectangle
    /// pixels and the full-mask scan are charged to the shared
    /// parent allowance and counted separately, retries
    /// included. Outcomes use one precedence (`clear`, else
    /// `incomplete`, else `miss`) and are reported in
    /// declaration order, so request permutation cannot flip
    /// a decision.
    fn dispatch_overlay(&self, env: &Envelope) -> Result<(u16, Value), (u16, Value)> {
        let args: OverlayArgs = match serde_json::from_value(env.args.clone()) {
            Ok(a) => a,
            Err(e) => return Err(self.reject(UNKNOWN_FIELD, format!("overlay args rejected: {e}"))),
        };
        if args.images != 0 {
            return Err(self.reject(
                crate::compare::IMAGES_NOT_SUPPORTED,
                format!(
                    "overlay returns no images; images must be 0, not {}",
                    args.images
                ),
            ));
        }
        let profile = {
            let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            state.grant.overlay.clone()
        };
        let profile = match profile {
            Some(p) => p,
            None => {
                return Err(self.reject(MISSING_GRANT, "`overlay` is not granted to this session"));
            }
        };
        if args.positions.is_empty() || args.positions.len() > profile.positions.len() {
            return Err(self.reject(
                UNSUPPORTED_CANDIDATE,
                format!(
                    "overlay names {} positions; admitted 1..={}",
                    args.positions.len(),
                    profile.positions.len()
                ),
            ));
        }
        let mut chosen: Vec<&OverlayPosition> = Vec::with_capacity(args.positions.len());
        for id in &args.positions {
            if chosen.iter().any(|p| p.id == id.as_str()) {
                return Err(self.reject(
                    UNSUPPORTED_CANDIDATE,
                    format!("position `{id}` is named twice"),
                ));
            }
            match profile.positions.iter().find(|p| p.id == id.as_str()) {
                Some(p) => chosen.push(p),
                None => {
                    return Err(self.reject(
                        UNSUPPORTED_CANDIDATE,
                        format!("position `{id}` is not predeclared by this grant"),
                    ));
                }
            }
        }
        // Declared set (SAI-200): two primaries plus one
        // reserve. Positions beyond the third are not
        // admitted, and results are reported in declaration
        // order regardless of request order.
        if chosen.iter().any(|p| {
            profile
                .positions
                .iter()
                .position(|d| d.id == p.id)
                .is_some_and(|idx| idx >= 3)
        }) {
            return Err(self.reject(
                UNSUPPORTED_CANDIDATE,
                "this overlay profile declares positions beyond the reserve; only the two primaries and the reserve may be named",
            ));
        }
        chosen.sort_by_key(|p| {
            profile
                .positions
                .iter()
                .position(|d| d.id == p.id)
                .unwrap_or(usize::MAX)
        });
        let primary_ids: HashSet<&str> = profile.primary_positions().iter().map(|p| p.id).collect();
        // Reserve gate: the third declared position, alone,
        // once, only after a complete miss over the completed
        // primary set. A missing primary, a duplicate-only
        // retry or incomplete coverage cannot unlock it.
        let reserve_id: Option<&str> = profile.reserve_position().map(|p| p.id);
        let has_reserve = reserve_id.is_some_and(|r| chosen.iter().any(|p| p.id == r));
        if has_reserve {
            let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            let allowed = chosen.len() == 1
                && !state.overlay_reserve_dispatched
                && overlay_primary_merged(&profile, &state.overlay_primary_statuses)
                    == Some("miss");
            drop(state);
            if !allowed {
                return Err(self.reject(
                    SECOND_BATCH_NOT_ALLOWED,
                    "the reserve position requires a completed complete-miss primary set (both primaries measured), as its own batch, once",
                ));
            }
        }
        // Full-mask preparation, once per bound subject and
        // revision (SAI-200): reuse the cached preparation
        // when its binding still matches; a fresh preparation
        // is counted and cached only after the charge below
        // succeeds, so a refused dispatch counts no work.
        let (prepared, needs_prep) = {
            let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            let cache = &state.overlay_mask_cache;
            let hit = cache.as_ref().filter(|c| {
                c.revision == state.revision
                    && c.panel_ref == profile.panel_ref
                    && c.sample == profile.sample
                    && c.subject_render_id == profile.subject_render_id
                    && c.width == profile.width
                    && c.height == profile.height
                    && c.base_len == profile.base_ids.len()
            });
            match hit {
                Some(c) => (c.prepared, false),
                None => (prepare_overlay_mask(&profile), true),
            }
        };
        // Planned sampled pixels: complete rectangles only,
        // exactly the rectangles the measurement loop scans.
        let planned_sampled_px: u64 = chosen
            .iter()
            .filter(|p| prepared.mask_complete && overlay_rect_inside(&profile, p.rect))
            .map(|p| u64::from(p.rect.width) * u64::from(p.rect.height))
            .sum();
        let planned_pixels = planned_sampled_px
            + if needs_prep {
                profile.base_ids.len() as u64
            } else {
                0
            };
        let ctx = self.shared_ctx();
        self.charge_call(&ctx, "overlay")?;
        ctx.charge_work(WorkUnits {
            variants: chosen.len() as u64,
            pixels: planned_pixels,
            ..WorkUnits::default()
        })
        .map_err(|e: OperationError| self.reject(e.code, e.message.clone()))?;
        let mut views: Vec<Value> = Vec::with_capacity(chosen.len());
        let mut picks: Vec<Value> = Vec::new();
        let mut facts: Vec<OverlayFact> = Vec::with_capacity(chosen.len());
        for position in &chosen {
            let fact = measure_overlay_position_prepared(&profile, position, &prepared);
            if fact.status == "clear" {
                picks.push(json!({
                    "id": fact.position_id,
                    "ref": fact.reference,
                    "covered_subject_px": fact.covered_subject_px,
                }));
            }
            views.push(json!({
                "id": fact.position_id,
                "x": fact.x,
                "y": fact.y,
                "width": fact.width,
                "height": fact.height,
                "status": fact.status,
                "covered_subject_px": fact.covered_subject_px,
                "subject_px": fact.subject_px,
                "ref": fact.reference,
            }));
            facts.push(fact);
        }
        let status = overlay_batch_status(facts.iter().map(|f| f.status.as_str()));
        {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if needs_prep {
                state.overlay_mask_cache = Some(CachedOverlayMask {
                    revision: state.revision.clone(),
                    panel_ref: profile.panel_ref.clone(),
                    sample: profile.sample,
                    subject_render_id: profile.subject_render_id,
                    width: profile.width,
                    height: profile.height,
                    base_len: profile.base_ids.len(),
                    prepared,
                });
                state.overlay_mask_preparations += 1;
            }
            if has_reserve {
                state.overlay_reserve_dispatched = true;
            }
            for fact in &facts {
                state.overlay_positions_evaluated += 1;
                if fact.status != "incomplete" {
                    state.overlay_sampled_px += u64::from(fact.width) * u64::from(fact.height);
                }
                if primary_ids.contains(fact.position_id.as_str()) {
                    state
                        .overlay_primary_statuses
                        .insert(fact.position_id.clone(), fact.status.clone());
                }
                state
                    .overlay_facts
                    .insert(fact.reference.clone(), fact.clone());
            }
            // First-batch completion (SAI-200): recorded only
            // when the primary set is complete — a partial
            // dispatch, however it is ordered or split across
            // calls, leaves it unset.
            if !has_reserve
                && let Some(merged) =
                    overlay_primary_merged(&profile, &state.overlay_primary_statuses)
            {
                state.overlay_first_batch_status = Some(merged.to_string());
            }
        }
        Ok(ok_response(json!({
            "schema": CODEMODE_OVERLAY_SCHEMA,
            "status": status,
            "panel_ref": profile.panel_ref,
            "sample": profile.sample,
            "positions": views,
            "picks": picks,
            "variants_requested": chosen.len(),
            "images": 0,
            "budget": self.budget_view(),
        })))
    }

    fn dispatch_inspect(&self, env: &Envelope) -> Result<(u16, Value), (u16, Value)> {
        let args: InspectArgs = match serde_json::from_value(env.args.clone()) {
            Ok(a) => a,
            Err(e) => {
                return Err(self.reject(
                    UNKNOWN_FIELD,
                    format!("inspect args rejected: {e}"),
                ))
            }
        };
        let ctx = self.shared_ctx();
        self.charge_call(&ctx, "inspect")?;
        // Overlay references (SAI-180) resolve against facts
        // minted this session; a reference expired by document
        // rotation names `stale_detail_reference`, a fabricated
        // one stays foreign.
        if args.reference.starts_with(OVERLAY_DETAIL_PREFIX) {
            let (fact, stale) = {
                let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
                (
                    state.overlay_facts.get(&args.reference).cloned(),
                    state.overlay_stale_refs.contains(&args.reference),
                )
            };
            if let Some(fact) = fact {
                return Ok(ok_response(json!({
                    "schema": "saiakera.codemode-inspect.v1",
                    "candidate": {
                        "id": fact.position_id,
                        "x": fact.x,
                        "y": fact.y,
                        "width": fact.width,
                        "height": fact.height,
                        "status": fact.status,
                        "covered_subject_px": fact.covered_subject_px,
                        "subject_px": fact.subject_px,
                        "ref": fact.reference,
                    },
                    "budget": self.budget_view(),
                })));
            }
            if stale {
                return Err(self.reject(
                    crate::compare::STALE_DETAIL_REFERENCE,
                    format!(
                        "evidence reference `{}` expired with its document revision",
                        args.reference
                    ),
                ));
            }
            return Err(self.reject(
                crate::compare::FOREIGN_DETAIL_REFERENCE,
                format!(
                    "evidence reference `{}` was not minted in this session",
                    args.reference
                ),
            ));
        }
        // Resolve under the lock but reject only after dropping
        // it (`reject` locks the same mutex to count itself).
        let mut stale_hit: Option<(u16, Value)> = None;
        let mut found: Option<Value> = None;
        {
            let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            for stored in &state.reports {
                match stored.report.detail(&args.reference) {
                    Ok(fact) => {
                        let mut view = compact_candidate(fact, stored.height_milli, &stored.report.revision);
                        if let Some(obj) = view.as_object_mut() {
                            obj.insert("bands".into(), json!(fact.bands.len()));
                        }
                        found = Some(view);
                        break;
                    }
                    Err(e) => {
                        if e.code == crate::compare::STALE_DETAIL_REFERENCE && stale_hit.is_none() {
                            stale_hit = Some(broker_error(e.code, e.message.clone()));
                        }
                        // Foreign to this report; try the next
                        // stored report (height revisions coexist).
                    }
                }
            }
        }
        if let Some(view) = found {
            return Ok(ok_response(json!({
                "schema": "saiakera.codemode-inspect.v1",
                "candidate": view,
                "budget": self.budget_view(),
            })));
        }
        if let Some(pair) = stale_hit {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            *state
                .rejections_by_code
                .entry(crate::compare::STALE_DETAIL_REFERENCE.to_string())
                .or_insert(0) += 1;
            drop(state);
            return Err(pair);
        }
        Err(self.reject(
            crate::compare::FOREIGN_DETAIL_REFERENCE,
            format!("evidence reference `{}` was not minted in this session", args.reference),
        ))
    }

    fn dispatch_submit(&self, env: &Envelope) -> Result<(u16, Value), (u16, Value)> {
        let args: ProposalInput = match serde_json::from_value(env.args.clone()) {
            Ok(a) => a,
            Err(e) => {
                return Err(self.reject(
                    UNKNOWN_FIELD,
                    format!("proposal rejected: {e}"),
                ))
            }
        };
        if args.summary.chars().count() > MAX_PROPOSAL_SUMMARY_CHARS
            || args.evidence_refs.len() > MAX_PROPOSAL_REFS
        {
            return Err(self.reject(
                UNKNOWN_FIELD,
                "proposal exceeds its bounded summary/reference budget",
            ));
        }
        let ctx = self.shared_ctx();
        self.charge_call(&ctx, "submit")?;
        // Every cited reference must resolve in the host store,
        // and a chosen id must name a stored candidate. Guest
        // text alone never mints evidence or a measured verdict.
        // Resolution happens under the lock; rejection after it
        // is dropped (`reject` locks the same mutex).
        let refusal: Option<String> = {
            let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            let mut refusal = None;
            for reference in &args.evidence_refs {
                let resolves = reference.starts_with(OVERLAY_DETAIL_PREFIX)
                    && state.overlay_facts.contains_key(reference)
                    || reference.starts_with(DETAIL_PREFIX)
                        && state
                            .reports
                            .iter()
                            .any(|stored| stored.report.detail(reference).is_ok());
                if !resolves {
                    refusal = Some(format!(
                        "evidence reference `{reference}` does not resolve in this session"
                    ));
                    break;
                }
            }
            if refusal.is_none() {
                if let Some(chosen) = &args.chosen {
                    let known = state.reports.iter().any(|stored| {
                        stored.report.candidates.keys().any(|id| {
                            variant_id(yaw_from_candidate_id(id), stored.height_milli) == *chosen
                        })
                    }) || state
                        .overlay_facts
                        .values()
                        .any(|fact| fact.position_id == *chosen);
                    if !known {
                        refusal = Some(format!(
                            "chosen candidate `{chosen}` is not a stored variant"
                        ));
                    }
                }
            }
            refusal
        };
        if let Some(message) = refusal {
            return Err(self.reject(FOREIGN_EVIDENCE, message));
        }
        let proposal = GuestProposal {
            summary: args.summary.clone(),
            evidence_refs: args.evidence_refs.clone(),
            chosen: args.chosen.clone(),
        };
        let digest = blake3::hash(
            serde_json::to_string(&proposal)
                .unwrap_or_default()
                .as_bytes(),
        )
        .to_hex()
        .to_string();
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state.proposals.push(proposal);
        Ok(ok_response(json!({
            "schema": "saiakera.codemode-proposal.v1",
            "accepted": true,
            "proposal_digest": digest,
            "provenance": "guest_authored_unmeasured",
            "budget": self.budget_view(),
        })))
    }
}

/// Stable status word of a compare report.
fn status_word(status: CompareStatus) -> &'static str {
    match status {
        CompareStatus::Review => "review",
        CompareStatus::NoMatch => "no_match",
        CompareStatus::Incomplete => "incomplete",
    }
}

/// Broker-minted variant id from yaw + height milli-metres,
/// e.g. `yaw+180@h1.9`.
fn variant_id(yaw_deg: i32, height_milli: i32) -> String {
    let base = crate::compare::yaw_candidate_id(yaw_deg);
    let whole = height_milli / 1000;
    let frac = height_milli % 1000;
    if frac == 0 {
        format!("{base}@h{whole}")
    } else {
        let mut text = format!("{frac:03}").trim_end_matches('0').to_string();
        while text.ends_with('0') {
            text.pop();
        }
        format!("{base}@h{whole}.{text}")
    }
}

/// Compact host-measured tuple crossing to the guest: counts and
/// fractions only — never frame arrays, pixels or images. `ref`
/// is the compare detail handle bound to the height document's
/// revision, resolvable through the broker's `inspect`.
fn compact_candidate(fact: &CandidateFact, height_milli: i32, revision: &str) -> Value {
    json!({
        "id": variant_id(fact.yaw_deg, height_milli),
        "yaw_deg": fact.yaw_deg,
        "height_m": height_milli as f32 / 1000.0,
        "status": "evaluated",
        "eligible": fact.eligible,
        "worst_fraction": fact.worst_fraction,
        "worst_frame": fact.worst_frame,
        "occluded_frames": fact.occluded_frames,
        "measured_frames": fact.measured_frames,
        "satisfied_goals": fact.satisfied_goals.iter().map(|g| g.word()).collect::<Vec<_>>(),
        "ref": crate::compare::detail_handle(&fact.id, revision),
    })
}

/// Parses the yaw back out of a `yaw+180`/`yaw-180` candidate id.
fn yaw_from_candidate_id(id: &str) -> i32 {
    id.trim_start_matches("yaw").parse().unwrap_or(0)
}

/// One projected TypeScript signature line for a granted broker
/// function, derived from the discovery registry under the same
/// grant (AC5). Ungranted functions project nothing.
fn projected_signature(func: &str) -> String {
    match func {
        "discover" => {
            "discover(): Promise<DiscoverView>".to_string()
        }
        "compare" => {
            let extra = describe_operation("compare", &DiscoveryGrant::cli())
                .ok()
                .and_then(|d| {
                    d.get("inputs")
                        .and_then(Value::as_array)
                        .map(|inputs| {
                            inputs
                                .iter()
                                .filter_map(|i| i.get("name").and_then(Value::as_str))
                                .collect::<Vec<_>>()
                                .join(", ")
                        })
                })
                .unwrap_or_default();
            format!(
                "compare(args: CompareArgs /* discovery inputs: {extra} */): Promise<CompareView>"
            )
        }
        "inspect" => "inspect(ref: string): Promise<InspectView>".to_string(),
        "submit" => "submit(proposal: ProposalInput): Promise<ProposalReceipt>".to_string(),
        "overlay" => "overlay(args: OverlayArgs): Promise<OverlayView>".to_string(),
        other => format!("{other}(...): unknown"),
    }
}

/// The `.d.ts`-style projection shipped to the guest: signatures
/// for exactly the granted subset, generated from the grant and
/// the discovery registry — never a hand-maintained second list.
pub fn project_typescript_signatures(grant: &CodeModeGrant) -> String {
    let mut out = String::from(
        "// Projected from the session grant + discovery registry (SAI-158).\n\
         // Only granted signatures appear; the broker enforces the same subset.\n",
    );
    for func in &grant.operations {
        out.push_str(&format!("declare function {};\n", projected_signature(func)));
    }
    out.push_str(
        "interface CompareArgs { candidates: { yaw_deg: number; height_m: number }[]; goals: string[]; limit: number; images: 0 }\ninterface OverlayArgs { positions: string[]; images: 0 }\ninterface OverlayView { schema: string; status: string; panel_ref: string; sample: number; positions: OverlayFactView[]; picks: { id: string; ref: string; covered_subject_px: number }[]; variants_requested: number; images: 0; budget: BudgetView }\ninterface OverlayFactView { id: string; x: number; y: number; width: number; height: number; status: string; covered_subject_px: number; subject_px: number; ref: string }\ninterface OverlayProfileView { panel_ref: string; sample: number; positions: string[] }\ninterface DiscoverView { project_id: string; revision: string; subject: string; operations: { name: string; signature: string }[]; typescript: string; heights_m: number[]; yaws_deg: number[]; goals: string[]; variants_limit: number; overlay_profile?: OverlayProfileView | null; budget: BudgetView }\ninterface InspectView { schema: string; candidate: CandidateView | OverlayFactView; budget: BudgetView }\n",
    );
    out
}

/// Host-authored guest SDK shim (TypeScript, erasable types only
/// so Node's type stripping runs it directly). It is the ONLY
/// capability the guest code receives: the typed functions over
/// one authenticated, sequenced fetch channel. No filesystem,
/// process, path or general-network helper is exported.
pub fn guest_shim_ts() -> &'static str {
    r#"// sai SDK shim for isolated Code Mode guests (host-authored).
// Typed surface only: discover/compare/inspect/submit/overlay over the
// sequenced broker envelope. No fs/process/network primitives.
export interface CandidateInput { yaw_deg: number; height_m: number }
export interface CompareArgs { candidates: CandidateInput[]; goals: string[]; limit: number; images: 0 }
export interface CandidateView {
  id: string; yaw_deg: number; height_m: number; status: string;
  eligible?: boolean; worst_fraction?: number; worst_frame?: number | null;
  occluded_frames?: number; measured_frames?: number;
  satisfied_goals?: string[]; ref?: string; code?: string; message?: string;
}
export interface PickView { id: string; yaw_deg: number; height_m: number; goals: string[]; ref: string; worst_fraction: number; worst_frame: number | null }
export interface AttemptView { height_m: number; status: string; revision: string; candidates: CandidateView[]; gaps: number }
export interface BudgetView { variants_used: number; variants_limit: number; calls_used: number; calls_limit: number; samples_used?: number; parent_operation_id: string }
export interface CompareView {
  schema: string; status: string; revision: string;
  attempts: AttemptView[]; picks: PickView[];
  variants_requested: number; variants_evaluated: number;
  images: 0; claim: string; budget: BudgetView;
}
export interface OverlayProfileView { panel_ref: string; sample: number; positions: string[] }
export interface DiscoverView {
  project_id: string; revision: string; subject: string;
  operations: { name: string; signature: string }[];
  typescript: string; heights_m: number[]; yaws_deg: number[];
  goals: string[]; variants_limit: number;
  overlay_profile?: OverlayProfileView | null; budget: BudgetView;
}
export interface InspectView { schema: string; candidate: CandidateView | OverlayFactView; budget: BudgetView }
export interface OverlayArgs { positions: string[]; images: 0 }
export interface OverlayFactView { id: string; x: number; y: number; width: number; height: number; status: string; covered_subject_px: number; subject_px: number; ref: string }
export interface OverlayPickView { id: string; ref: string; covered_subject_px: number }
export interface OverlayView { schema: string; status: string; panel_ref: string; sample: number; positions: OverlayFactView[]; picks: OverlayPickView[]; variants_requested: number; images: 0; budget: BudgetView }
export interface ProposalInput { summary: string; evidence_refs?: string[]; chosen?: string }
export interface ProposalReceipt { accepted: boolean; proposal_digest: string; provenance: string; budget: BudgetView }

export class BrokerError extends Error {
  readonly code: string;
  readonly alternative: string;
  constructor(code: string, message: string, alternative: string = "") { super(message); this.code = code; this.alternative = alternative; }
}

const base: string = process.env.SAI158_BROKER_URL ?? "";
const token: string = process.env.SAI158_BROKER_TOKEN ?? "";
let seq: number = 0;
let revision: string = "";

// One sequence counter per guest session, shared by the typed
// surface and any raw envelope a composition crafts itself:
// the broker requires strictly increasing seq across both.
export function nextBrokerSeq(): number {
  seq += 1;
  return seq;
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null;
}

function isSuccess<T>(value: unknown): value is { ok: true; result: T } {
  return isRecord(value) && value.ok === true && "result" in value;
}

async function call<T>(func: string, args: unknown): Promise<T> {
  seq = nextBrokerSeq();
  const body = { v: 1, seq, nonce: crypto.randomUUID(), fn: func, revision, args };
  const res = await fetch(base + "/invoke", {
    method: "POST",
    headers: { "content-type": "application/json", "x-sai158-token": token },
    body: JSON.stringify(body),
  });
  const j: unknown = await res.json();
  if (!isSuccess<T>(j)) {
    const code = isRecord(j) && typeof j.code === "string" ? j.code : "broker_error";
    const message = isRecord(j) && typeof j.message === "string" ? j.message : "broker call failed";
    const alternative = isRecord(j) && typeof j.alternative === "string" ? j.alternative : "";
    throw new BrokerError(code, message, alternative);
  }
  return j.result;
}

export const sai = {
  async discover(): Promise<DiscoverView> {
    const r: DiscoverView = await call<DiscoverView>("discover", {});
    revision = r.revision;
    return r;
  },
  async compare(args: CompareArgs): Promise<CompareView> {
    return call<CompareView>("compare", args);
  },
  async inspect(ref: string): Promise<InspectView> {
    return call<InspectView>("inspect", { ref });
  },
  async submit(proposal: ProposalInput): Promise<ProposalReceipt> {
    return call<ProposalReceipt>("submit", proposal);
  },
  async overlay(args: OverlayArgs): Promise<OverlayView> {
    return call<OverlayView>("overlay", args);
  },
};
"#
}

/// Mints a host-side parent operation identity for one composed
/// invocation. The guest never sees a quota-bearing identity of
/// its own choosing: this id is registered by the broker and
/// supplied on every composed host request (AC9).
pub fn mint_parent_operation_id(token: &str, snippet_digest: &str) -> String {
    let material = format!("sai-codemode:{token}:{snippet_digest}");
    format!("op-{}", &blake3::hash(material.as_bytes()).to_hex().to_string()[..24])
}

/// Mints a per-session generation token (32 hex chars) from the
/// OS RNG, falling back to a hashed pid/time/counter mix.
pub fn mint_session_token() -> String {
    use std::sync::atomic::AtomicU64;
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let mut bytes = [0u8; 16];
    if let Ok(mut f) = std::fs::File::open("/dev/urandom") {
        let _ = f.read_exact(&mut bytes);
    }
    if bytes.iter().all(|b| *b == 0) {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let material = format!(
            "sai158:{}:{}:{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0),
            n
        );
        bytes = blake3::hash(material.as_bytes()).as_bytes()[..16]
            .try_into()
            .unwrap_or([0u8; 16]);
    }
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

// ---------------------------------------------------------------------
// Broker HTTP transport: loopback listener, one JSON route.
// ---------------------------------------------------------------------

/// Running broker listener. `shutdown` stops accepting, joins
/// the accept thread and yields the host-owned snapshot.
pub struct BrokerHandle {
    core: Arc<BrokerCore>,
    port: u16,
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl BrokerHandle {
    /// Ephemeral loopback port the broker listens on.
    pub fn port(&self) -> u16 {
        self.port
    }

    /// The core (counters, cancellation, document rotation).
    pub fn core(&self) -> &Arc<BrokerCore> {
        &self.core
    }

    /// Cancels the session token: later dispatches reject.
    pub fn cancel(&self) {
        self.core.cancel();
    }

    /// Stops the listener and returns the final snapshot.
    pub fn shutdown(mut self) -> BrokerSnapshot {
        self.stop.store(true, Ordering::SeqCst);
        // Wake the accept loop with a self-connection.
        let _ = TcpStream::connect(("127.0.0.1", self.port));
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        self.core.snapshot()
    }
}

/// Starts the broker on an ephemeral port at `bind_ip`
/// (`0.0.0.0` by default — see [`CodeModeSpec::broker_bind_ip`]
/// for why loopback-only cannot work on this deployment). The
/// guest reaches it through the single egress rule; nothing else
/// can route to it, and the per-session generation token
/// authenticates every dispatch.
pub fn start_broker_on(
    core: Arc<BrokerCore>,
    bind_ip: &str,
) -> Result<BrokerHandle, SandboxError> {
    let listener = TcpListener::bind((bind_ip, 0)).map_err(|e| {
        SandboxError::new(
            SANDBOX_TRANSPORT,
            format!("broker bind {bind_ip}:0 failed: {e}"),
        )
    })?;
    let port = listener.local_addr().map_err(|e| {
        SandboxError::new(SANDBOX_TRANSPORT, format!("broker local_addr failed: {e}"))
    })?.port();
    listener.set_nonblocking(true).ok();
    let stop = Arc::new(AtomicBool::new(false));
    let stop_thread = stop.clone();
    let thread_core = core.clone();
    let thread = std::thread::spawn(move || {
        while !stop_thread.load(Ordering::SeqCst) {
            match listener.accept() {
                Ok((stream, _)) => {
                    let core = thread_core.clone();
                    std::thread::spawn(move || serve_connection(stream, core));
                }
                Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(_) => break,
            }
        }
    });
    Ok(BrokerHandle {
        core,
        port,
        stop,
        thread: Some(thread),
    })
}

/// Starts the broker on all interfaces, ephemeral port (see
/// [`start_broker_on`]).
pub fn start_broker(core: Arc<BrokerCore>) -> Result<BrokerHandle, SandboxError> {
    start_broker_on(core, "0.0.0.0")
}

fn serve_connection(mut stream: TcpStream, core: Arc<BrokerCore>) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(120)));
    let mut buffer: Vec<u8> = Vec::new();
    loop {
        // Read one HTTP request (head + Content-Length body),
        // keep-alive friendly, hard-bounded.
        let head_end = loop {
            if let Some(pos) = buffer.windows(4).position(|w| w == b"\r\n\r\n") {
                break pos;
            }
            if buffer.len() > MAX_ENVELOPE_BYTES + 16 * 1024 {
                return;
            }
            if !fill_buffer(&mut stream, &mut buffer) {
                return;
            }
        };
        let head = String::from_utf8_lossy(&buffer[..head_end]).to_string();
        let mut lines = head.lines();
        let request_line = lines.next().unwrap_or_default().to_string();
        let mut content_length: usize = 0;
        let mut token: Option<String> = None;
        for line in lines {
            if let Some((name, value)) = line.split_once(':') {
                let name = name.trim().to_ascii_lowercase();
                let value = value.trim().to_string();
                if name == "content-length" {
                    content_length = value.parse().unwrap_or(0);
                } else if name == "x-sai158-token" {
                    token = Some(value);
                }
            }
        }
        let total = head_end + 4 + content_length;
        if total > MAX_ENVELOPE_BYTES + 16 * 1024 {
            respond(&mut stream, 413, &json!({"v": ENVELOPE_VERSION, "ok": false, "code": UNKNOWN_FIELD, "message": "request too large"}));
            return;
        }
        while buffer.len() < total {
            if !fill_buffer(&mut stream, &mut buffer) {
                return;
            }
        }
        let body: Vec<u8> = buffer.drain(..total).collect();
        let payload = &body[head_end + 4..];
        let mut parts = request_line.split_whitespace();
        let method = parts.next().unwrap_or("");
        let path = parts.next().unwrap_or("");
        let route = path.split('?').next().unwrap_or("");
        if method == "GET" && route == "/health" {
            if !respond(&mut stream, 200, &json!({"status": "ok"})) {
                return;
            }
            continue;
        }
        if method != "POST" || route != "/invoke" {
            if !respond(&mut stream, 404, &json!({"v": ENVELOPE_VERSION, "ok": false, "code": UNKNOWN_FUNCTION, "message": "only POST /invoke exists"})) {
                return;
            }
            continue;
        }
        let (status, value) = core.handle(token.as_deref(), payload);
        if !respond(&mut stream, status, &value) {
            return;
        }
    }
}

fn fill_buffer(stream: &mut TcpStream, buffer: &mut Vec<u8>) -> bool {
    let mut chunk = [0u8; 8192];
    match stream.read(&mut chunk) {
        Ok(0) => false,
        Ok(n) => {
            buffer.extend_from_slice(&chunk[..n]);
            true
        }
        Err(_) => false,
    }
}

fn respond(stream: &mut TcpStream, status: u16, value: &Value) -> bool {
    let body = serde_json::to_vec(value).unwrap_or_default();
    let reason = match status {
        200 => "OK",
        404 => "Not Found",
        413 => "Payload Too Large",
        _ => "Error",
    };
    let head = format!(
        "HTTP/1.1 {status} {reason}\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n",
        body.len()
    );
    stream.write_all(head.as_bytes()).is_ok() && stream.write_all(&body).is_ok()
}

// ---------------------------------------------------------------------
// Composition orchestration: broker + pinned guest session.
// ---------------------------------------------------------------------

/// Everything one isolated composition needs. The snippet is
/// guest TypeScript authored against the shim types; the host
/// only transports it (base64-free JSON argv payload) and never
/// evaluates it.
#[derive(Clone)]
pub struct CodeModeSpec {
    /// Host grant (document, profile, allowances).
    pub grant: CodeModeGrant,
    /// Guest TypeScript composition (erasable types only).
    pub snippet_ts: String,
    /// Host-supplied parent operation id; minted when `None`.
    /// The guest cannot set or replace it (AC9).
    pub parent_operation_id: Option<String>,
    /// Egress-rule destination IP for the broker (deployment fact).
    pub broker_target_ip: String,
    /// Guest dial name resolving to `broker_target_ip`.
    pub broker_host_name: String,
    /// Host bind IP for the broker listener (ephemeral port).
    /// Defaults to `0.0.0.0`: on the rootless deployment the
    /// guest's `host.containers.internal` dial is delivered by
    /// slirp to the host's LAN-facing stack (verified live:
    /// loopback-only bind returns ECONNREFUSED, wildcard bind
    /// connects), so a loopback bind has no guest route. The
    /// listener is still short-lived, ephemeral-ported and
    /// authenticated by the per-session generation token; pin a
    /// specific interface IP where the deployment allows it.
    pub broker_bind_ip: String,
    /// Execd per-command wall-time cap (ms) for the snippet run.
    pub command_timeout_ms: u32,
    /// Sandbox wall-time (s); server minimum applies.
    pub session_timeout_secs: u32,
    /// Bounded candidate data per guest stream (bytes).
    pub max_output_bytes: usize,
}

impl CodeModeSpec {
    /// A spec with deployment defaults for the local OpenSandbox
    /// node and a 180 s snippet budget.
    pub fn new(grant: CodeModeGrant, snippet_ts: impl Into<String>) -> Self {
        CodeModeSpec {
            grant,
            snippet_ts: snippet_ts.into(),
            parent_operation_id: None,
            broker_target_ip: DEFAULT_BROKER_TARGET_IP.to_string(),
            broker_host_name: DEFAULT_BROKER_HOST_NAME.to_string(),
            broker_bind_ip: "0.0.0.0".to_string(),
            command_timeout_ms: 180_000,
            session_timeout_secs: 300,
            max_output_bytes: DEFAULT_MAX_OUTPUT_BYTES,
        }
    }
}

/// Recorded outcome of one isolated composition. `broker` is the
/// host-owned snapshot (the authoritative counters/status);
/// `guest_result` is the guest's bounded final JSON line when it
/// printed one (validated against the broker's proposal store by
/// the caller); `record.cleanup` tells whether session
/// termination was confirmed before this outcome was returned.
#[derive(Debug, Clone, PartialEq)]
pub struct CodeModeOutcome {
    /// Sandbox session record (identity, isolation, cleanup).
    pub record: SessionRecord,
    /// Broker snapshot (parent id, counters, evidence, proposals).
    pub broker: BrokerSnapshot,
    /// Guest exit code, when the snippet terminated.
    pub guest_exit_code: Option<i64>,
    /// Guest stdout (bounded), for evidence inspection.
    pub guest_stdout: String,
    /// Guest stderr (bounded).
    pub guest_stderr: String,
    /// Parsed `SAI158_RESULT:` JSON line, when present (bounded).
    pub guest_result: Option<Value>,
    /// Whether guest output exceeded its bound.
    pub guest_truncated: bool,
}

/// Writes the SDK shim and the snippet into the guest at
/// `/tmp/sai158/` via one bounded `node -e` bootstrap argv
/// payload — no project mount, no shell. Used by
/// [`run_code_mode`] and by tests composing sessions manually
/// (background/cancel paths).
pub fn write_guest_files(
    session: &mut SandboxSession,
    snippet_ts: &str,
) -> Result<crate::sandbox::BoundedExecution, SandboxError> {
    let mut files = serde_json::Map::new();
    files.insert(
        "sdk.ts".to_string(),
        Value::String(guest_shim_ts().to_string()),
    );
    files.insert(
        "snippet.ts".to_string(),
        Value::String(snippet_ts.to_string()),
    );
    // Deterministic ESM for top-level await in the composition.
    files.insert(
        "package.json".to_string(),
        Value::String("{\"type\":\"module\"}".to_string()),
    );
    let payload = Value::Object(files).to_string();
    const BOOTSTRAP: &str = "const fs=require('fs');\
fs.mkdirSync('/tmp/sai158',{recursive:true});\
const files=JSON.parse(process.argv[1]);\
for(const [n,c] of Object.entries(files)){fs.writeFileSync('/tmp/sai158/'+n,c,{mode:0o600})}\
console.log('SAI158_FILES_OK')";
    session.run_argv(&[
        "node".to_string(),
        "-e".to_string(),
        BOOTSTRAP.to_string(),
        "--".to_string(),
        payload,
    ])
}

/// Verify the Code Mode broker profile against the disposable
/// authorized host (SAI-203): create one real session under
/// the broker-only stance for `broker_target_ip` at exactly
/// `broker_port` (admission proves the single egress rule by
/// strict read-back), terminate it with confirmed cleanup and
/// return the evidence. A zero port is refused before any
/// session exists; with no endpoint configured or reachable
/// the precise `NOT_RUN` diagnosis comes back and nothing is
/// constructed. The guest runs only the inert tail argv.
pub fn verify_code_mode_profile(
    config: &OpenSandboxConfig,
    broker_target_ip: &str,
    broker_port: u16,
) -> Result<VerifiedIsolationProfile, SandboxError> {
    if broker_port == 0 {
        return Err(SandboxError::new(
            SANDBOX_INVALID_RECIPE,
            "broker port zero is not a valid requested policy; refusing verification",
        ));
    }
    let recipe = PinnedRecipe {
        image_by_digest: NODE_IMAGE_BY_DIGEST.to_string(),
        argv: vec!["tail".to_string(), "-f".to_string(), "/dev/null".to_string()],
        cpu: "500m".to_string(),
        memory: "512Mi".to_string(),
        storage: None,
        timeout_secs: 300,
        command_timeout_ms: 180_000,
        uid: 10001,
        gid: 10001,
        network: NetworkStance::BrokerOnly {
            target_ip: broker_target_ip.to_string(),
            port: broker_port,
        },
        env: std::collections::BTreeMap::new(),
        max_output_bytes: DEFAULT_MAX_OUTPUT_BYTES,
    };
    verify_disposable_profile(config, &recipe)
}

/// Record one sandbox verification as the discovery
/// projection's last-verified evidence (SAI-203): the summary
/// the projection rechecks (endpoint, digest pin, stance,
/// strict target/port, recognized modes, backend, confirmed
/// cleanup, freshness) before it may report `verified`.
pub fn isolated_verification(
    evidence: &VerifiedIsolationProfile,
) -> crate::discovery::IsolatedVerification {
    let (stance, target_ip, port) = match &evidence.stance {
        NetworkStance::DenyAll => ("deny_all".to_string(), String::new(), 0),
        NetworkStance::BrokerOnly { target_ip, port } => {
            ("broker_only".to_string(), target_ip.clone(), *port)
        }
    };
    crate::discovery::IsolatedVerification {
        endpoint: evidence.endpoint.clone(),
        image_by_digest: evidence.image_by_digest.clone(),
        recipe_digest: evidence.recipe_digest.clone(),
        stance,
        target_ip,
        port,
        policy_mode: evidence.policy_mode.clone(),
        enforcement_mode: evidence.enforcement_mode.clone(),
        backend_type: evidence.backend_type.clone(),
        cleanup_confirmed: true,
        verified_unix_secs: evidence.verified_unix_secs,
    }
}

/// Runs one isolated Code Mode composition end to end:
///
/// 1. mint session token + parent operation id (host-side);
/// 2. start the loopback broker and register the parent budget;
/// 3. create the pinned Node session under the broker-only
///    egress stance (fail-closed read-back admission);
/// 4. write shim + snippet into the guest, run the snippet;
/// 5. terminate the session (confirmed cleanup awaited), shut
///    the broker down, return the host-owned outcome.
///
/// Infrastructure failures (create/write) terminate whatever was
/// created and return [`SandboxError`]; a guest that errors,
/// times out or never submits is data on the outcome, with the
/// broker snapshot telling the authoritative story.
pub fn run_code_mode(
    config: &OpenSandboxConfig,
    spec: &CodeModeSpec,
) -> Result<CodeModeOutcome, SandboxError> {
    let token = mint_session_token();
    let snippet_digest = blake3::hash(spec.snippet_ts.as_bytes()).to_hex().to_string();
    let parent_id = spec
        .parent_operation_id
        .clone()
        .unwrap_or_else(|| mint_parent_operation_id(&token, &snippet_digest));
    let registry = OperationRegistry::new();
    let core = BrokerCore::new(
        spec.grant.clone(),
        token.clone(),
        parent_id.clone(),
        &registry,
    )
    .map_err(|e| SandboxError::new(SANDBOX_TRANSPORT, format!("broker core: {e}")))?;
    let broker = start_broker_on(core, &spec.broker_bind_ip)?;
    let port = broker.port();
    let mut env = std::collections::BTreeMap::new();
    env.insert(
        "SAI158_BROKER_URL".to_string(),
        format!("http://{}:{port}", spec.broker_host_name),
    );
    env.insert("SAI158_BROKER_TOKEN".to_string(), token);
    env.insert(
        "SAI158_GENERATION".to_string(),
        broker.core().generation().to_string(),
    );
    let recipe = PinnedRecipe {
        image_by_digest: NODE_IMAGE_BY_DIGEST.to_string(),
        argv: vec!["tail".to_string(), "-f".to_string(), "/dev/null".to_string()],
        cpu: "500m".to_string(),
        memory: "512Mi".to_string(),
        storage: None,
        timeout_secs: spec.session_timeout_secs,
        command_timeout_ms: spec.command_timeout_ms,
        uid: 10001,
        gid: 10001,
        network: NetworkStance::BrokerOnly {
            target_ip: spec.broker_target_ip.clone(),
            port,
        },
        env,
        max_output_bytes: spec.max_output_bytes,
    };
    let digest = recipe.selection_digest();
    let mut session = match SandboxSession::create(config, &recipe, &digest) {
        Ok(s) => s,
        Err(e) => {
            let _ = broker.shutdown();
            return Err(e);
        }
    };
    let written = write_guest_files(&mut session, &spec.snippet_ts);
    let execution = match written {
        Ok(w) if w.exit_code == Some(0) => {
            match session.run_argv(&["node".to_string(), "/tmp/sai158/snippet.ts".to_string()]) {
                Ok(exec) => Some(exec),
                Err(_) => None,
            }
        }
        Ok(w) => {
            // Bootstrap failed: keep its bounded output as evidence.
            Some(w)
        }
        Err(_) => None,
    };
    let record = session.terminate();
    let snapshot = broker.shutdown();
    let (exit_code, stdout, stderr, truncated) = match &execution {
        Some(exec) => (
            exec.exit_code,
            exec.stdout.clone(),
            exec.stderr.clone(),
            exec.truncated,
        ),
        None => (None, String::new(), String::new(), false),
    };
    Ok(CodeModeOutcome {
        record,
        broker: snapshot,
        guest_exit_code: exit_code,
        guest_stdout: stdout.clone(),
        guest_stderr: stderr,
        guest_result: parse_guest_result(&stdout),
        guest_truncated: truncated,
    })
}

/// Parses the last bounded `SAI158_RESULT:` JSON line of guest
/// stdout. Anything else is ignored; oversized lines are not
/// parsed (the stream bound already applied).
pub fn parse_guest_result(stdout: &str) -> Option<Value> {
    let mut found = None;
    for line in stdout.lines() {
        if let Some(rest) = line.trim().strip_prefix("SAI158_RESULT:") {
            if rest.len() <= MAX_GUEST_RESULT_BYTES {
                if let Ok(value) = serde_json::from_str::<Value>(rest.trim()) {
                    found = Some(value);
                }
            }
        }
    }
    found
}

/// Cleanup state name re-exported for outcome assertions.
pub fn cleanup_confirmed(outcome: &CodeModeOutcome) -> bool {
    outcome.record.cleanup == CleanupState::Confirmed
}
