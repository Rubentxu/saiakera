//! Local render jobs that survive their client (SAI-159).
//!
//! A costly local render must be recoverable by a disconnected
//! client, and an uncertain status must never cause a duplicate
//! submission. This module is the local-compute counterpart of
//! the `authorization` ledger (SAI-033): the same guarantees —
//! deterministic identity, one reservation per intention, a
//! persistent ledger under a per-store lock, explicit
//! reconciliation of the uncertain — without any provider,
//! network, account or charge. The "worker" is a replaceable
//! local [`RenderBackend`]; the two shipped backends (the
//! deterministic [`FakeRenderer`] and the real CPU renderer
//! [`CpuRenderer`] over `render::rgb`) never leave the machine.
//!
//! **Identity.** A submission binds the project, the owner, the
//! base revision, the backend, the input digest and the quota
//! to a stable job id: `job-` plus 32 hex of the Blake3 of that
//! canonical intention (no clock, no idempotency key, no expiry
//! — the first submission's expiry wins). The caller also
//! declares an idempotency key: reusing a key with a changed
//! bound field (base revision, backend, input digest, quota or
//! owner) is `idempotency_conflict`, never a silent second job;
//! replaying the same intention, under any key, returns the
//! existing job. When the previous generation of the same
//! intention ended terminal (`cancelled`/`failed`), a new
//! submission creates the next generation (`<base>-g2`, …) of
//! the same base id, mirroring `authorization` — the terminal
//! record is never rewritten and never runs again. A backend
//! name may carry a material fingerprint beyond the
//! implementation (the encode profile precedent; the lesson
//! backend binds brief, cues, font and profile this way,
//! SAI-197): it is then part of the bound backend field,
//! separating identities without changing this formula for
//! any other backend.
//!
//! **Provider binding (SAI-214).** A job that depends on an
//! external media provider pair (for example the locked
//! ffmpeg/ffprobe pair of a guide) binds that pair and the
//! effective encode profile the same way: the backend name
//! minted by [`provider_bound_backend_name`] carries 16 hex of
//! the pair digest and 16 hex of the profile digest, so the
//! job identity, the status view and the publication receipt
//! (its `provider_binding`, mirrored on the
//! artifact handle) all name the selected pair and profile.
//! The geometry/physics input stays bound separately by
//! `input_digest`: changing the encoder changes the backend
//! and therefore the job — dependent outputs are invalidated
//! — while the same `input_digest` proves the unchanged
//! geometry inputs. Resolving the bound name still yields the
//! base local backend, and execution resolves from the
//! stored bound name — no `PATH` lookup is involved — so a
//! changed `PATH` after submission cannot alter an active
//! job: the pair it was submitted against is in its identity.
//!
//! **Quota.** The store declares one cap amount with its unit at
//! open (changing it on reopen is refused, as in `authorization`).
//! Committed quota — `accepted` + `running` + `unknown` +
//! `complete` — never exceeds the cap; `cancelled` and `failed`
//! release theirs. The quota is local accounting only: it
//! grants no publishing, GPU or spending authority. Execution
//! additionally draws on the shared [`crate::operation`] budget
//! the caller threads through, so a resumed attempt under the
//! same operation identity ([`crate::operation::OperationRegistry`])
//! continues against the allowance already consumed (SAI-146)
//! instead of receiving a fresh one.
//!
//! **Declared state machine.**
//!
//! - `accepted` —claimed→ `running` —published→ `complete`.
//! - `running`/`accepted` —explicit cancel→ `cancelled`.
//! - `running` —backend failure→ `failed` (terminal, releases).
//! - `running` —interruption/cancellation→ `unknown`: the
//!   outcome is uncertain and keeps counting against the cap.
//!   A backend may declare the same outcome with
//!   [`OUTCOME_UNKNOWN`] when its external work is uncertain
//!   (SAI-225); reconciliation, not resubmission, resumes it.
//! - `unknown` —reconcile→ `accepted` (no durable draft),
//!   `accepted` with its draft kept (draft verifies), or
//!   `complete` (the linked artifact verifies); then execute
//!   re-claims it under a new generation.
//! - `complete` —execute→ replay of the same receipt (no second
//!   render, no second publication); `cancelled`/`failed` never
//!   execute again.
//!
//! `running` is refused to a second execute with `job_running`:
//! two workers never run one job concurrently — the second
//! client must reconcile first. A process killed mid-claim
//! leaves `running` on disk; [`JobStore::reconcile`] is the
//! explicit takeover that declares it `unknown` (or adopts its
//! durable draft/artifact) before any new claim.
//!
//! **Fencing.** Every claim bumps the record's `generation`
//! (the fencing token); cancellation bumps it too. Publication
//! rechecks the token under the lock — a stale writer from an
//! interrupted generation is refused with `stale_writer` and
//! publishes nothing ([`JobStore::publish_with_generation`] is
//! the same guard exposed for embedders whose worker runs in
//! another process).
//!
//! **Stopping a running worker (SAI-221).** An explicit,
//! grant-checked [`JobStore::cancel`] from any other client or
//! process (the `job cancel` CLI, the MCP `saiakera_job_cancel`
//! tool or a second store handle) is observed by the worker
//! still rendering: [`JobStore::execute`] polls the ledger at
//! most every [`WORKER_CANCEL_POLL_INTERVAL`] and, when the
//! claim's generation is superseded or the job leaves
//! `running`, cancels the attempt's operation token. A backend
//! that consults its [`crate::operation::OperationContext`] at
//! its charge boundaries — as every shipped backend does —
//! therefore aborts at its next checkpoint, within one poll
//! interval plus one backend checkpoint interval, and
//! `execute` additionally checks the context after the render
//! and before publication, so a cancellation landing in the
//! final chunk publishes nothing either. An unauthorized
//! cancel attempt changes no generation, so it never stops
//! the worker. Stopping charges nothing and refunds nothing:
//! work already executed stays charged to the shared parent
//! allowance, exactly as an embedder-initiated cancellation
//! through the same token behaves.
//!
//! **Publication.** Rendering produces bytes in memory; the
//! draft is published next to the store by `publish`'s
//! temp-plus-hard-link pattern and only then recorded in the
//! ledger, and the final artifact is published the same way
//! before the ledger marks `complete`. A crash between the link
//! and the mark leaves complete bytes that nothing marks valid:
//! status stays non-terminal and no handle exists until a resume
//! verifies the linked digest against the recorded draft and
//! adopts it — without re-rendering or re-publishing. Handles
//! ([`ArtifactHandle`]) bind job, project, relative path, Blake3
//! digest, size, generation and a bounded expiry date;
//! [`verify_receipt`] rejects an unrelated receipt and
//! [`JobStore::open_artifact`] re-verifies project, expiry and
//! digest on every open.
//!
//! **Grants.** Every action is explicit and checked: the caller
//! presents a [`JobGrant`] whose principal must own the job and
//! whose capability must cover the action (`submit`, `status`,
//! `cancel`). A grant held for status alone can read and can
//! never cancel, execute or submit. Dates are injected
//! (`AAAA-MM-DD`, lexicographic): the logic never reads the
//! clock. The read-only MCP surface serves none of this; the
//! opt-in jobs endpoint and the CLI/SDK controls in `mcp`/`main`
//! are the only other callers, over the same API.
use crate::budget::Amount;
use crate::calendar::is_valid_date;
use crate::operation::{OperationContext, OperationError, OperationRegistry, ResourceAllowance};
use crate::publish;
use schemars::{JsonSchema, Schema, SchemaGenerator};
use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::error::Error;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

/// Identifier of the persisted jobs-ledger schema.
pub const LEDGER_SCHEMA: &str = "saiakera.jobs-ledger.v1";
/// Identifier of the public job-report schema.
pub const REPORT_SCHEMA: &str = "saiakera.jobs-report.v1";
/// Name of the state file inside the declared directory.
pub const STATE_FILE: &str = "jobs.json";
/// Name of the per-store lock file inside the declared directory.
pub const LOCK_FILE: &str = "jobs.json.lock";
/// Name of the deterministic fake backend (no rasterization).
pub const FAKE_BACKEND: &str = "fake-render-v1";
/// Name of the real local CPU backend (one `render::rgb` view).
pub const CPU_BACKEND: &str = "cpu-render-v1";
/// How often a running [`JobStore::execute`] worker re-reads
/// its ledger record while rendering (SAI-221): at most this
/// interval passes between an authorized cancellation (or
/// reconciliation) of the claimed job and the worker
/// cancelling its operation token. The effective stop bound
/// is this interval plus the backend's own interval between
/// operation-context checkpoints.
pub const WORKER_CANCEL_POLL_INTERVAL: Duration = Duration::from_millis(10);

/// The job arguments are not usable.
pub const INVALID_ARGUMENT: &str = "invalid_argument";
/// The job intention does not match the contract.
pub const INVALID_INTENTION: &str = "invalid_intencion";
/// The requested job does not exist in the store.
pub const JOB_NOT_FOUND: &str = "job_no_encontrado";
/// The idempotency key was reused with a changed intention.
pub const IDEMPOTENCY_CONFLICT: &str = "idempotency_conflict";
/// The grant does not cover the action, or is not the owner.
pub const PERMISSION_DENIED: &str = "permiso_denegado";
/// The job is in a state that does not admit the transition.
pub const INVALID_STATE: &str = "invalid_state";
/// A worker holds the claim: reconcile before any new claim.
pub const JOB_RUNNING: &str = "job_running";
/// The writer's generation was superseded: it cannot publish.
pub const STALE_WRITER: &str = "stale_writer";
/// The committed quota would exceed the declared cap.
pub const INSUFFICIENT_QUOTA: &str = "insufficient_quota";
/// Two amounts declare different units.
pub const MIXED_UNITS: &str = "unidades_mezcladas";
/// The handle belongs to a different project than the store.
pub const PROJECT_MISMATCH: &str = "project_mismatch";
/// The receipt does not correspond to the handle.
pub const RECEIPT_MISMATCH: &str = "receipt_mismatch";
/// The handle's bounded expiry has passed.
pub const HANDLE_EXPIRED: &str = "handle_expired";
/// The artifact bytes do not match the recorded digest.
pub const DIGEST_MISMATCH: &str = "digest_mismatch";
/// The published artifact name is occupied by other bytes.
pub const ARTIFACT_CONFLICT: &str = "artifact_conflict";
/// The persisted store cannot be read or does not match.
pub const INVALID_STORE: &str = "almacen_invalido";
/// The per-store lock could not be taken within the bounded wait.
pub const LOCK_TIMEOUT: &str = "bloqueo_agotado";
/// The filesystem does not support the OS advisory lock.
pub const LOCK_UNSUPPORTED: &str = "bloqueo_no_soportado";
/// A simulated interruption point aborted the execution; the
/// job is left `unknown`, never resent or marked valid.
pub const INTERRUPTED: &str = "interrupted";
/// A backend declares the outcome of its external work
/// uncertain (SAI-225): the job is left `unknown`, keeps
/// counting against the cap, and resumes only through
/// reconciliation — never through a blind resubmission. The
/// detailed cause travels in the error message.
pub const OUTCOME_UNKNOWN: &str = "outcome_unknown";

/// Job error with stable code, message and path of the datum.
#[derive(Debug, Clone)]
pub struct JobError {
    /// Stable code, readable without interpreting human text.
    pub code: &'static str,
    /// Explanation for the person reading the error.
    pub message: String,
    /// Path of the failing datum, like `intencion.cuota`.
    pub path: Option<String>,
}
impl JobError {
    fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            path: None,
        }
    }
    fn with_path(code: &'static str, message: impl Into<String>, path: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            path: Some(path.into()),
        }
    }
}
impl fmt::Display for JobError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.path {
            Some(p) => write!(f, "{}: {} ({})", self.code, self.message, p),
            None => write!(f, "{}: {}", self.code, self.message),
        }
    }
}
impl Error for JobError {}
impl Serialize for JobError {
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
impl From<OperationError> for JobError {
    fn from(e: OperationError) -> Self {
        Self {
            code: e.code,
            message: e.message,
            path: None,
        }
    }
}

fn valid_identifier(id: &str) -> bool {
    !id.is_empty() && id.len() <= 128 && id.chars().all(|c| !c.is_whitespace() && !c.is_control())
}

fn valid_unit(unit: &str) -> bool {
    !unit.is_empty()
        && unit.len() <= 32
        && unit.chars().all(|c| !c.is_whitespace() && !c.is_control())
}

fn valid_hash(hash: &str) -> bool {
    hash.len() == 64
        && hash
            .chars()
            .all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c))
}

fn check_date(date: &str, path: &str) -> Result<(), JobError> {
    if is_valid_date(date) {
        Ok(())
    } else {
        Err(JobError::with_path(
            INVALID_ARGUMENT,
            format!("Date \"{date}\" is not in AAAA-MM-DD form"),
            path.to_string(),
        ))
    }
}

/// A generative (KSampler) seed already declared for the v1
/// executable job input (SAI-252). This is a distinct type from
/// the cinematic frame numbers on purpose: the compiler keeps a
/// validated seed apart from a view-clock coordinate, so a
/// `frame` value can never be passed where a seed belongs (or
/// the reverse) without an explicit conversion. The v1
/// executable bound stays `0..=65535` (the SAI-245 declared
/// limit), but it is now owned by this seed field — not borrowed
/// from the `frame` clock. Exact `u64` seeds remain valid in
/// graph authoring/validation; only submission through the job
/// input is capped. The wrapped value is `u64` so an
/// over-bound wire value (65536, 2^53+1, `u64::MAX`) is refused
/// whole by validation, never truncated into a narrower type.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ExecutableSeed(pub u64);

// The published schema is the v1 executable range itself
// (`u16`-bounded integer, inlined like the other transparent
// handles): the `u64` storage exists so over-bound wire values
// reach validation whole and refuse with the seed-named
// diagnostic instead of failing an opaque deserialization cap.
impl JsonSchema for ExecutableSeed {
    fn inline_schema() -> bool {
        true
    }
    fn schema_name() -> Cow<'static, str> {
        Cow::Borrowed("ExecutableSeed")
    }
    fn json_schema(generator: &mut SchemaGenerator) -> Schema {
        u16::json_schema(generator)
    }
}

impl ExecutableSeed {
    /// Largest seed the v1 executable job input accepts.
    pub const MAX: u64 = u16::MAX as u64;

    /// Builds an executable seed, refusing every value above
    /// [`Self::MAX`] whole (stable [`INVALID_INTENTION`] code,
    /// seed-named path) — never truncated or rounded.
    pub fn new(value: u64) -> Result<Self, JobError> {
        if value > Self::MAX {
            return Err(JobError::with_path(
                INVALID_INTENTION,
                Self::exceeds_message(value),
                "seed",
            ));
        }
        Ok(Self(value))
    }

    /// The stable over-bound message (SAI-267): the wording is
    /// owned here and rendered from [`Self::MAX`], so every
    /// execution seam (typed constructor, flat and media input
    /// validation, the comfy adapter) refuses with the same
    /// sentence and the bound cannot drift from the constant.
    /// The error *code* stays each surface's own taxonomy
    /// ([`INVALID_INTENTION`] here; the TypeScript pre-flight
    /// keeps its distinct `seed_out_of_range`).
    pub(crate) fn exceeds_message(value: u64) -> String {
        format!(
            "seed {value} exceeds the v1 executable range 0..={max} (generative seed field); \
             exact u64 seeds stay valid in graph authoring and validation, but \
             submission needs a seed within 0..={max} — nothing was submitted",
            max = Self::MAX
        )
    }

    /// The wrapped seed value.
    pub fn get(self) -> u64 {
        self.0
    }
}

impl From<ExecutableSeed> for u64 {
    fn from(seed: ExecutableSeed) -> u64 {
        seed.0
    }
}

/// The declared render input: one view of the local scene.
/// `frame`/`count` are the view-clock coordinates
/// (`scene::View::new`), `fps` its rate and `end_cm` the camera
/// end in centimeters. The input digest binds exactly this.
///
/// `seed` (SAI-252) is the generative route's own parameter,
/// separate from the cinematic clock: on the evolved media
/// route it carries the KSampler seed in
/// [`ExecutableSeed::MAX`] range while `frame` stays a pure
/// view-clock coordinate with no generative meaning. It is
/// `None` on cinematic routes and on legacy v1 media inputs
/// written before this field existed; only the legacy media
/// reading ([`RenderInput::generative_seed`]) falls back to
/// `frame` in that case.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RenderInput {
    /// Frame index inside the declared count (cinematic view
    /// clock, `0..=65535`; no generative meaning on the evolved
    /// media route).
    pub frame: u32,
    /// Total frames of the declared clip.
    pub count: u32,
    /// Declared rate denominator unit (`fps` numerator over 1).
    pub fps: u16,
    /// Camera end in centimeters.
    pub end_cm: u16,
    /// Generative seed for the media route (own field,
    /// `0..=65535` in v1). Absent (`None`, omitted on the wire)
    /// on cinematic inputs and on legacy v1 media inputs, whose
    /// seed the legacy media reading takes from `frame`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seed: Option<ExecutableSeed>,
}

impl RenderInput {
    fn validate(&self, path: &str) -> Result<(), JobError> {
        if self.frame > u32::from(u16::MAX) || self.count > u32::from(u16::MAX) {
            return Err(JobError::with_path(
                INVALID_INTENTION,
                "frame and count must fit the v1 view clock (0..=65535)",
                format!("{path}.frame"),
            ));
        }
        if self.count == 0 {
            return Err(JobError::with_path(
                INVALID_INTENTION,
                "count cannot be zero: the view clock needs at least one frame",
                format!("{path}.count"),
            ));
        }
        if self.fps == 0 {
            return Err(JobError::with_path(
                INVALID_INTENTION,
                "fps cannot be zero",
                format!("{path}.fps"),
            ));
        }
        // SAI-252: the generative seed bound is owned by the
        // seed field itself, refused whole with a seed-named
        // path — before any effect, never truncated. A seed
        // smuggled in through the raw constructor or straight
        // off the wire meets the same stable refusal here.
        if let Some(seed) = self.seed
            && seed.get() > ExecutableSeed::MAX
        {
            return Err(JobError::with_path(
                INVALID_INTENTION,
                ExecutableSeed::exceeds_message(seed.get()),
                format!("{path}.seed"),
            ));
        }
        Ok(())
    }

    /// The generative seed this input declares for the media
    /// route: the dedicated `seed` field when present (the
    /// evolved route, where `frame` carries no generative
    /// meaning), otherwise the legacy v1 reading `seed = frame`
    /// (inputs written before the seed field existed). The
    /// bound is not re-checked here; [`Self::validate`] and the
    /// media parameter validation refuse over-bound values
    /// whole before any effect.
    pub fn generative_seed(&self) -> u64 {
        match self.seed {
            Some(seed) => seed.get(),
            None => u64::from(self.frame),
        }
    }
}

/// Blake3 (lowercase hex) of the canonical input JSON: the
/// digest a submission binds and a resume re-derives. The
/// `seed` key joins the canonical form only when the field is
/// present (SAI-252), so cinematic and legacy v1 inputs keep
/// their exact pre-field digests, while an evolved media input
/// binds its seed beside — never through — its frame.
pub fn input_digest(input: &RenderInput) -> String {
    let mut canonical = serde_json::json!({
        "frame": input.frame,
        "count": input.count,
        "fps": input.fps,
        "end_cm": input.end_cm,
    });
    if let Some(seed) = input.seed {
        canonical["seed"] = serde_json::json!(seed.get());
    }
    let bytes = canonical.to_string();
    blake3::hash(bytes.as_bytes()).to_hex().to_string()
}

/// Cinematic domain input (SAI-260): one view of the local
/// scene under the view clock. This is the evolved cinematic
/// contract — the same four view-clock coordinates the legacy
/// flat [`RenderInput`] carried, with no generative field: a
/// seed can never ride here, and a cinematic value can never
/// be read as image parameters. Its digest is versioned by
/// domain (see [`job_input_digest`]); legacy flat inputs keep
/// their pre-union digests through [`JobInput::Legacy`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CinematicInput {
    /// Frame index inside the declared count (`0..=65535`).
    pub frame: u32,
    /// Total frames of the declared clip.
    pub count: u32,
    /// Declared rate denominator unit (`fps` numerator over 1).
    pub fps: u16,
    /// Camera end in centimeters.
    pub end_cm: u16,
}

impl CinematicInput {
    fn validate(&self, path: &str) -> Result<(), JobError> {
        if self.frame > u32::from(u16::MAX) || self.count > u32::from(u16::MAX) {
            return Err(JobError::with_path(
                INVALID_INTENTION,
                "frame and count must fit the v1 view clock (0..=65535)",
                format!("{path}.frame"),
            ));
        }
        if self.count == 0 {
            return Err(JobError::with_path(
                INVALID_INTENTION,
                "count cannot be zero: the view clock needs at least one frame",
                format!("{path}.count"),
            ));
        }
        if self.fps == 0 {
            return Err(JobError::with_path(
                INVALID_INTENTION,
                "fps cannot be zero",
                format!("{path}.fps"),
            ));
        }
        Ok(())
    }
}

/// Smallest image dimension (pixels) the media job input
/// accepts (SAI-267). Published in the discovery limits
/// vocabulary and mirrored into the TypeScript SDK from
/// there; the comfy adapter validates against the same
/// constant, so the bound has one Rust source.
pub const MEDIA_MIN_DIMENSION_PX: u32 = 16;

/// Largest image dimension (pixels) the media job input
/// accepts (SAI-267). See [`MEDIA_MIN_DIMENSION_PX`].
pub const MEDIA_MAX_DIMENSION_PX: u32 = 8192;

/// Media (generative image) domain input (SAI-260): the
/// parameters live under their own names and units — a
/// sampling step count, pixel dimensions, and the dedicated
/// generative seed — never under cinematic view-clock names.
/// No field here is a frame, a frame rate or a camera
/// position, and no cinematic field carries generative
/// meaning on this route.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MediaInput {
    /// KSampler seed (`0..=65535` in v1, owned by
    /// [`ExecutableSeed`]; over-bound values refuse whole at
    /// validation, never truncated).
    pub seed: ExecutableSeed,
    /// Sampling steps (`1..=`; zero refuses).
    pub steps: u32,
    /// Width in pixels (`16..=8192`).
    pub width_px: u16,
    /// Height in pixels (`16..=8192`).
    pub height_px: u16,
}

impl MediaInput {
    fn validate(&self, path: &str) -> Result<(), JobError> {
        if self.seed.get() > ExecutableSeed::MAX {
            return Err(JobError::with_path(
                INVALID_INTENTION,
                ExecutableSeed::exceeds_message(self.seed.get()),
                format!("{path}.seed"),
            ));
        }
        if self.steps == 0 {
            return Err(JobError::with_path(
                INVALID_INTENTION,
                "steps cannot be zero",
                format!("{path}.steps"),
            ));
        }
        if !(MEDIA_MIN_DIMENSION_PX..=MEDIA_MAX_DIMENSION_PX).contains(&u32::from(self.width_px))
            || !(MEDIA_MIN_DIMENSION_PX..=MEDIA_MAX_DIMENSION_PX)
                .contains(&u32::from(self.height_px))
        {
            return Err(JobError::with_path(
                INVALID_INTENTION,
                format!(
                    "width_px and height_px must be within {MEDIA_MIN_DIMENSION_PX}..={MEDIA_MAX_DIMENSION_PX} pixels"
                ),
                format!("{path}.width_px"),
            ));
        }
        Ok(())
    }
}

/// The discriminated job input (SAI-260): one job manager,
/// two domain contracts, plus the legacy reading.
///
/// - [`JobInput::Cinematic`] is the evolved cinematic route:
///   view-clock coordinates only, semantically unchanged.
/// - [`JobInput::Media`] is the evolved media route: image
///   parameters under their own names/units; it never writes
///   `count`/`fps`/`end_cm` (or `frame`) with generative
///   meaning.
/// - [`JobInput::Legacy`] is the flat v1 wire/store form
///   ([`RenderInput`], including pre-SAI-252 frame-seeded
///   inputs and SAI-252 seed-field inputs). It is read for
///   compatibility only: no evolved route constructs it, and
///   interpreting a legacy media value (seed from `frame`,
///   steps from `count`, …) happens exclusively in the media
///   legacy adapter (`media_comfy::ImageParams::from_legacy_input`).
///
/// Wire form: cinematic and media inputs are internally
/// tagged (`{"kind":"cinematic",…}` / `{"kind":"media",…}`);
/// a legacy input keeps its exact flat shape (no `kind`), so
/// stores and views written before this union round-trip
/// byte-for-byte at the value level.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JobInput {
    /// Evolved cinematic input (view clock only).
    Cinematic(CinematicInput),
    /// Evolved media input (generative parameters only).
    Media(MediaInput),
    /// Legacy flat v1 input, read-only compatibility form.
    Legacy(RenderInput),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CinematicWire {
    #[serde(rename = "kind")]
    _kind: CinematicKind,
    frame: u32,
    count: u32,
    fps: u16,
    end_cm: u16,
}

#[derive(Deserialize)]
enum CinematicKind {
    #[serde(rename = "cinematic")]
    Cinematic,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MediaWire {
    #[serde(rename = "kind")]
    _kind: MediaKind,
    seed: ExecutableSeed,
    steps: u32,
    width_px: u16,
    height_px: u16,
}

#[derive(Deserialize)]
enum MediaKind {
    #[serde(rename = "media")]
    Media,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum JobInputWire {
    Cinematic(CinematicWire),
    Media(MediaWire),
    Legacy(RenderInput),
}

impl Serialize for JobInput {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        match self {
            JobInput::Cinematic(input) => {
                let mut map = serializer.serialize_map(Some(5))?;
                map.serialize_entry("kind", "cinematic")?;
                map.serialize_entry("frame", &input.frame)?;
                map.serialize_entry("count", &input.count)?;
                map.serialize_entry("fps", &input.fps)?;
                map.serialize_entry("end_cm", &input.end_cm)?;
                map.end()
            }
            JobInput::Media(input) => {
                let mut map = serializer.serialize_map(Some(5))?;
                map.serialize_entry("kind", "media")?;
                map.serialize_entry("seed", &input.seed.get())?;
                map.serialize_entry("steps", &input.steps)?;
                map.serialize_entry("width_px", &input.width_px)?;
                map.serialize_entry("height_px", &input.height_px)?;
                map.end()
            }
            JobInput::Legacy(input) => input.serialize(serializer),
        }
    }
}

impl<'de> Deserialize<'de> for JobInput {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        match JobInputWire::deserialize(deserializer)? {
            JobInputWire::Cinematic(wire) => Ok(JobInput::Cinematic(CinematicInput {
                frame: wire.frame,
                count: wire.count,
                fps: wire.fps,
                end_cm: wire.end_cm,
            })),
            JobInputWire::Media(wire) => Ok(JobInput::Media(MediaInput {
                seed: wire.seed,
                steps: wire.steps,
                width_px: wire.width_px,
                height_px: wire.height_px,
            })),
            JobInputWire::Legacy(input) => Ok(JobInput::Legacy(input)),
        }
    }
}

impl JsonSchema for JobInput {
    fn inline_schema() -> bool {
        true
    }
    fn schema_name() -> Cow<'static, str> {
        Cow::Borrowed("JobInput")
    }
    fn json_schema(generator: &mut SchemaGenerator) -> Schema {
        fn tagged(schema: Schema, kind: &str) -> serde_json::Value {
            let mut value = schema.to_value();
            if let Some(object) = value.as_object_mut() {
                if let Some(properties) =
                    object.get_mut("properties").and_then(|p| p.as_object_mut())
                {
                    properties.insert(
                        "kind".to_string(),
                        serde_json::json!({"const": kind, "type": "string"}),
                    );
                }
                match object.get_mut("required").and_then(|r| r.as_array_mut()) {
                    Some(required) => required.insert(0, serde_json::json!("kind")),
                    None => {
                        object.insert("required".to_string(), serde_json::json!(["kind"]));
                    }
                }
            }
            value
        }
        serde_json::from_value(serde_json::json!({
            "oneOf": [
                tagged(CinematicInput::json_schema(generator), "cinematic"),
                tagged(MediaInput::json_schema(generator), "media"),
                RenderInput::json_schema(generator).to_value(),
            ]
        }))
        .expect("the job input union schema is a valid schema")
    }
}

impl JobInput {
    /// Validates the input under its own domain's rules and
    /// path vocabulary (`{path}.frame` cinematic, `{path}.seed`/
    /// `{path}.steps`/`{path}.width_px` media, the unchanged
    /// legacy paths for [`JobInput::Legacy`]).
    pub fn validate(&self, path: &str) -> Result<(), JobError> {
        match self {
            JobInput::Cinematic(input) => input.validate(path),
            JobInput::Media(input) => input.validate(path),
            JobInput::Legacy(input) => input.validate(path),
        }
    }

    /// Blake3 of this input's canonical form (see
    /// [`job_input_digest`]).
    pub fn digest(&self) -> String {
        job_input_digest(self)
    }

    /// The cinematic payload, when this input is cinematic.
    pub fn as_cinematic(&self) -> Option<&CinematicInput> {
        match self {
            JobInput::Cinematic(input) => Some(input),
            JobInput::Media(_) | JobInput::Legacy(_) => None,
        }
    }

    /// The media payload, when this input is media.
    pub fn as_media(&self) -> Option<&MediaInput> {
        match self {
            JobInput::Media(input) => Some(input),
            JobInput::Cinematic(_) | JobInput::Legacy(_) => None,
        }
    }

    /// The legacy flat payload, when this input was read from
    /// the v1 flat form.
    pub fn as_legacy(&self) -> Option<&RenderInput> {
        match self {
            JobInput::Legacy(input) => Some(input),
            JobInput::Cinematic(_) | JobInput::Media(_) => None,
        }
    }

    /// The view-clock coordinates this input declares, for
    /// cinematic backends: the cinematic payload itself, or
    /// the flat coordinates of a legacy input (its seed, if
    /// any, carries no view meaning and is dropped here, as
    /// the pre-union cpu renderer already ignored it). A media
    /// input declares no view clock and yields `None`.
    pub fn cinematic_fields(&self) -> Option<CinematicInput> {
        match self {
            JobInput::Cinematic(input) => Some(*input),
            JobInput::Legacy(input) => Some(CinematicInput {
                frame: input.frame,
                count: input.count,
                fps: input.fps,
                end_cm: input.end_cm,
            }),
            JobInput::Media(_) => None,
        }
    }
}

/// Blake3 (lowercase hex) of a job input's canonical form.
///
/// Legacy inputs keep the exact pre-union digest
/// ([`input_digest`], SAI-252 property included: the `seed`
/// key joins only when present), so saved stores verify and
/// resume unchanged. Cinematic and media inputs digest under
/// their own explicit versioned canonical forms
/// (`{"domain":"cinematic","v":1,…}` /
/// `{"domain":"media","v":1,…}`), which cannot collide with
/// the legacy flat form or with each other: the same field
/// values submitted through different domains bind different
/// jobs.
pub fn job_input_digest(input: &JobInput) -> String {
    let canonical = match input {
        JobInput::Legacy(legacy) => return input_digest(legacy),
        JobInput::Cinematic(c) => serde_json::json!({
            "domain": "cinematic",
            "v": 1,
            "frame": c.frame,
            "count": c.count,
            "fps": c.fps,
            "end_cm": c.end_cm,
        }),
        JobInput::Media(m) => serde_json::json!({
            "domain": "media",
            "v": 1,
            "seed": m.seed.get(),
            "steps": m.steps,
            "width_px": m.width_px,
            "height_px": m.height_px,
        }),
    };
    let bytes = canonical.to_string();
    blake3::hash(bytes.as_bytes()).to_hex().to_string()
}

/// The exact intention a submission stays bound to. Any change
/// to a bound field (base revision, backend, input digest,
/// quota, owner, project) under a reused idempotency key is a
/// conflict; `expires_on` is the artifact handle's bounded
/// expiry and is not part of the identity (the first
/// submission's date wins on a replay). `input_digest` must be
/// [`job_input_digest`] of `input`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct JobIntention {
    /// Project the job belongs to; handles of any other project
    /// are refused by its store.
    pub project_id: String,
    /// Owner principal: only its grants may act on the job.
    pub owner: String,
    /// Caller-declared idempotency key, reused safely on retry.
    pub idempotency_key: String,
    /// Declared base revision the render is bound to.
    pub base_revision: String,
    /// Backend name (`fake-render-v1`, `cpu-render-v1`, …).
    pub backend: String,
    /// Declared render input: the discriminated domain
    /// contract (SAI-260), or the legacy flat form when read
    /// back from a v1 store.
    pub input: JobInput,
    /// Blake3 of the canonical input (see [`job_input_digest`];
    /// for [`JobInput::Legacy`] this is exactly the pre-union
    /// [`input_digest`]).
    pub input_digest: String,
    /// Exact quota reserved against the store cap, with unit.
    pub quota: Amount,
    /// Bounded artifact expiry (`AAAA-MM-DD`, inclusive).
    pub expires_on: String,
}

/// Capabilities a principal presents for one action. The
/// principal must also be the job's owner: a grant never
/// transfers ownership, and `status` alone can never cancel,
/// execute or submit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JobGrant {
    /// Declared principal identity (never a credential).
    pub principal: String,
    /// May submit (and execute/resume) owned jobs.
    pub submit: bool,
    /// May read owned jobs' status and open their artifacts.
    pub status: bool,
    /// May cancel owned jobs explicitly.
    pub cancel: bool,
}

impl JobGrant {
    /// The full owner grant: submit, status and cancel.
    pub fn owner(principal: impl Into<String>) -> Self {
        Self {
            principal: principal.into(),
            submit: true,
            status: true,
            cancel: true,
        }
    }
    /// Read-only grant: status (and artifact opening) only.
    pub fn status_only(principal: impl Into<String>) -> Self {
        Self {
            principal: principal.into(),
            submit: false,
            status: true,
            cancel: false,
        }
    }
    fn require(&self, capability: &str, allowed: bool, owner: &str) -> Result<(), JobError> {
        if self.principal != owner || !allowed {
            return Err(JobError::new(
                PERMISSION_DENIED,
                format!(
                    "principal \"{}\" may not {capability} a job owned by \"{owner}\"{extra}",
                    self.principal,
                    extra = if self.principal == owner {
                        ": the grant does not cover this action"
                    } else {
                        ""
                    }
                ),
            ));
        }
        Ok(())
    }
}

/// Capabilities a principal presents for provider
/// maintenance (SAI-215): installing a managed media
/// provider into the private user cache is a maintenance
/// action, never a side effect of reading, diagnosing,
/// encoding through a recipe or any other surface. Only a
/// grant built with [`Self::owner`] covers it; a read-only
/// grant (the kind `doctor`, recipe/MCP guests and status
/// surfaces hold) is refused with [`PERMISSION_DENIED`]
/// before anything is fetched, staged or written.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MaintenanceGrant {
    /// Declared principal identity (never a credential).
    pub principal: String,
    /// May perform provider maintenance (managed install).
    pub maintenance: bool,
}

impl MaintenanceGrant {
    /// The full maintenance grant: managed provider install
    /// may proceed under it (after every other verification).
    pub fn owner(principal: impl Into<String>) -> Self {
        Self {
            principal: principal.into(),
            maintenance: true,
        }
    }
    /// Read-only grant: may observe plans and reports, and
    /// can never trigger maintenance.
    pub fn read_only(principal: impl Into<String>) -> Self {
        Self {
            principal: principal.into(),
            maintenance: false,
        }
    }
    /// Refuses with [`PERMISSION_DENIED`] when this grant
    /// does not cover maintenance.
    pub fn require_maintenance(&self) -> Result<(), JobError> {
        if !self.maintenance {
            return Err(JobError::new(
                PERMISSION_DENIED,
                format!(
                    "principal \"{}\" may not perform provider maintenance: the grant does not cover this action; \
                     maintenance requires an explicit owner grant on the `tools install` command only",
                    self.principal
                ),
            ));
        }
        Ok(())
    }
}

/// Declared state of a job (AC2 vocabulary, published names).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum JobState {
    /// Reserved against the cap, not yet claimed by a worker.
    Accepted,
    /// A worker holds the claim and is rendering/publishing.
    Running,
    /// Interrupted with uncertain outcome; counts against the
    /// cap until reconciled, never silently replaced.
    Unknown,
    /// Explicitly cancelled by its owner; quota released.
    Cancelled,
    /// The backend failed; terminal, quota released.
    Failed,
    /// Published atomically and marked valid exactly once.
    Complete,
}

impl JobState {
    /// Stable name of the state (published value).
    pub fn name(self) -> &'static str {
        match self {
            JobState::Accepted => "accepted",
            JobState::Running => "running",
            JobState::Unknown => "unknown",
            JobState::Cancelled => "cancelled",
            JobState::Failed => "failed",
            JobState::Complete => "complete",
        }
    }
    /// Whether the job still counts its quota against the cap.
    pub fn counts_against_cap(self) -> bool {
        matches!(
            self,
            JobState::Accepted | JobState::Running | JobState::Unknown | JobState::Complete
        )
    }
    /// Whether no transition out of the state exists (a retry
    /// after `failed`/`cancelled` is a new generation instead).
    pub fn is_terminal(self) -> bool {
        matches!(
            self,
            JobState::Cancelled | JobState::Failed | JobState::Complete
        )
    }
}

fn validate_intention(intention: &JobIntention) -> Result<(), JobError> {
    let path = "intencion";
    for (field, value) in [
        ("project_id", &intention.project_id),
        ("owner", &intention.owner),
        ("idempotency_key", &intention.idempotency_key),
        ("base_revision", &intention.base_revision),
        ("backend", &intention.backend),
    ] {
        if !valid_identifier(value) {
            return Err(JobError::with_path(
                INVALID_INTENTION,
                format!("{field} is empty or contains spaces"),
                format!("{path}.{field}"),
            ));
        }
    }
    intention.input.validate(&format!("{path}.input"))?;
    if !valid_hash(&intention.input_digest) {
        return Err(JobError::with_path(
            INVALID_INTENTION,
            "input_digest is not 64 lowercase Blake3 hex",
            format!("{path}.input_digest"),
        ));
    }
    if intention.input_digest != job_input_digest(&intention.input) {
        return Err(JobError::with_path(
            INVALID_INTENTION,
            "input_digest does not correspond to the declared input",
            format!("{path}.input_digest"),
        ));
    }
    if intention.quota.amount_value == 0 || !valid_unit(&intention.quota.unit) {
        return Err(JobError::with_path(
            INVALID_INTENTION,
            "the quota is zero or its unit is empty or contains spaces",
            format!("{path}.cuota"),
        ));
    }
    check_date(&intention.expires_on, &format!("{path}.expires_on"))?;
    Ok(())
}

/// Whether two intentions bind the same job (bound fields; the
/// idempotency key and the expiry are not identity).
fn same_bound_intention(a: &JobIntention, b: &JobIntention) -> bool {
    a.project_id == b.project_id
        && a.owner == b.owner
        && a.base_revision == b.base_revision
        && a.backend == b.backend
        && a.input_digest == b.input_digest
        && a.quota == b.quota
}

/// Deterministic base id of an intention: `job-` plus 32 hex of
/// the Blake3 of its bound canonical JSON. The same intention
/// byte for byte derives the same id, also after a restart and
/// under any idempotency key; a terminal generation keeps the
/// base and adds `-g2`, `-g3`, … to its record id.
pub fn job_id_for(intention: &JobIntention) -> String {
    let canonical = serde_json::json!({
        "project_id": intention.project_id,
        "owner": intention.owner,
        "base_revision": intention.base_revision,
        "backend": intention.backend,
        "input_digest": intention.input_digest,
        "quota": {
            "amount": intention.quota.amount_value,
            "unit": intention.quota.unit,
        },
    });
    format!(
        "job-{}",
        &blake3::hash(canonical.to_string().as_bytes())
            .to_hex()
            .as_str()[..32]
    )
}

/// A durable rendered draft: complete bytes published next to
/// the store and recorded before the final publication. A draft
/// is never a valid product by itself.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DraftRef {
    /// Store-relative draft path (forward slashes).
    pub path: String,
    /// Blake3 of the draft bytes (64 lowercase hex).
    pub blake3_hex: String,
    /// Draft size in bytes.
    pub size_bytes: u64,
    /// Claim generation that rendered the draft.
    pub generation: u64,
}

/// Handle of a published artifact. It travels without any host
/// path: the store resolves it inside its own directory, checks
/// its project, expiry and digest, and refuses foreign handles.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ArtifactHandle {
    /// Record id (`job-…` or a `-gN` generation).
    pub job_id: String,
    /// Deterministic base id of the intention.
    pub base_id: String,
    /// Project the artifact belongs to.
    pub project_id: String,
    /// Store-relative artifact path (forward slashes).
    pub path: String,
    /// Blake3 of the artifact bytes.
    pub blake3_hex: String,
    /// Artifact size in bytes.
    pub size_bytes: u64,
    /// Claim generation that published it.
    pub generation: u64,
    /// Bounded expiry (`AAAA-MM-DD`, inclusive).
    pub expires_on: String,
    /// Provider/profile binding fingerprint when the job's
    /// backend was minted by [`provider_bound_backend_name`]
    /// (SAI-214); `None` for an unbound backend. Absent on
    /// handles persisted before SAI-214.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_binding: Option<String>,
}

/// Attributable receipt of the single publication. Verifying it
/// against a handle ([`verify_receipt`]) rejects any receipt
/// that does not correspond to that handle's job.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PublishReceipt {
    /// Record id (`job-…` or a `-gN` generation).
    pub job_id: String,
    /// Deterministic base id of the intention.
    pub base_id: String,
    /// Project the artifact belongs to.
    pub project_id: String,
    /// Blake3 of the artifact bytes.
    pub blake3_hex: String,
    /// Artifact size in bytes.
    pub size_bytes: u64,
    /// Claim generation that published it.
    pub generation: u64,
    /// Provider/profile binding fingerprint of the job that
    /// published the artifact (SAI-214), when bound; absent
    /// on receipts persisted before SAI-214. A receipt whose
    /// binding differs from its handle's is rejected like
    /// any other mismatch, so evidence cannot travel across
    /// an encoder change.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_binding: Option<String>,
}

/// Rejects a receipt that does not correspond to the handle:
/// job, base, project, digest, size, generation and provider
/// binding must all be the publication's own. Pure
/// comparison; no store needed.
pub fn verify_receipt(receipt: &PublishReceipt, handle: &ArtifactHandle) -> Result<(), JobError> {
    let matches = receipt.job_id == handle.job_id
        && receipt.base_id == handle.base_id
        && receipt.project_id == handle.project_id
        && receipt.blake3_hex == handle.blake3_hex
        && receipt.size_bytes == handle.size_bytes
        && receipt.generation == handle.generation
        && receipt.provider_binding == handle.provider_binding;
    if matches {
        Ok(())
    } else {
        Err(JobError::new(
            RECEIPT_MISMATCH,
            "the receipt does not correspond to this artifact handle",
        ))
    }
}

/// One history event of a job (codes, no free texts).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct JobEvent {
    /// Stable event code (`submitted`, `claimed`, `rendered`,
    /// `published`, `cancelled`, `failed`, `unknown`,
    /// `reconciled`).
    pub kind: String,
    /// Injected date of the event.
    pub date: String,
    /// Declared principal that executed the transition.
    pub principal: String,
    /// Declared reason code (cancellation, failure), if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// Persistent record of one job generation: the bound
/// intention, every idempotency key submitted for it, the
/// current state, the fencing generation, the live claim, the
/// durable draft, the published handle and the history.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct JobRecord {
    /// Record id (`job-…`, or `<base>-gN` after a terminal).
    pub job_id: String,
    /// Deterministic base id every generation derives from.
    pub base_id: String,
    /// The bound intention (first submission's expiry wins).
    pub intention: JobIntention,
    /// Idempotency keys bound to this record, in submit order.
    pub idempotency_keys: Vec<String>,
    /// Current declared state.
    pub state: JobState,
    /// Fencing token: bumped by every claim and cancellation.
    pub generation: u64,
    /// Principal holding the live claim, if `running`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worker: Option<String>,
    /// Durable rendered draft, if recorded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub draft: Option<DraftRef>,
    /// Published artifact handle, if `complete`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artifact: Option<ArtifactHandle>,
    /// Stable failure code, if `failed`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure: Option<String>,
    /// Event history of the record.
    pub history: Vec<JobEvent>,
}

impl JobRecord {
    fn event(&mut self, kind: &str, date: &str, principal: &str, reason: Option<String>) {
        self.history.push(JobEvent {
            kind: kind.to_string(),
            date: date.to_string(),
            principal: principal.to_string(),
            reason,
        });
    }
    /// The public status view of this record.
    pub fn view(&self) -> JobView {
        JobView {
            schema: REPORT_SCHEMA.to_string(),
            job_id: self.job_id.clone(),
            base_id: self.base_id.clone(),
            state: self.state,
            generation: self.generation,
            project_id: self.intention.project_id.clone(),
            owner: self.intention.owner.clone(),
            idempotency_key: self.intention.idempotency_key.clone(),
            base_revision: self.intention.base_revision.clone(),
            backend: self.intention.backend.clone(),
            input: self.intention.input,
            input_digest: self.intention.input_digest.clone(),
            quota: self.intention.quota.clone(),
            expires_on: self.intention.expires_on.clone(),
            draft: self.draft.clone(),
            artifact: self.artifact.clone(),
            failure: self.failure.clone(),
            history: self.history.clone(),
        }
    }
}

/// The full persisted store: project binding, declared cap and
/// every job record in creation order. It is what survives a
/// restart (a reopened store is the resumed client).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct JobsLedger {
    /// Schema of the ledger.
    pub schema: String,
    /// Project this store is bound to.
    pub project_id: String,
    /// Cap (authorized quota) declared when opening the store.
    pub cap: Amount,
    /// Job records, in creation order.
    pub records: Vec<JobRecord>,
}

impl JobsLedger {
    /// Exact committed quota now (accepted, running, unknown
    /// and complete), or `None` when the sum leaves `u64` —
    /// only reachable from a store written outside `submit`.
    pub fn checked_committed(&self) -> Option<u64> {
        self.records
            .iter()
            .filter(|r| r.state.counts_against_cap())
            .map(|r| r.intention.quota.amount_value)
            .try_fold(0u64, |acc, n| acc.checked_add(n))
    }
    fn find_mut(&mut self, job_id: &str) -> Option<&mut JobRecord> {
        self.records.iter_mut().find(|r| r.job_id == job_id)
    }
    fn find(&self, job_id: &str) -> Option<&JobRecord> {
        self.records.iter().find(|r| r.job_id == job_id)
    }
}

/// Public status view of a job: the bound intention fields,
/// state, fencing generation, draft/handle/failure evidence
/// and history. Serializes under [`REPORT_SCHEMA`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct JobView {
    /// Report schema (`saiakera.jobs-report.v1`).
    #[serde(default = "report_schema")]
    pub schema: String,
    /// Record id (`job-…`, or `<base>-gN` after a terminal).
    pub job_id: String,
    /// Deterministic base id of the intention.
    pub base_id: String,
    /// Current declared state.
    pub state: JobState,
    /// Fencing generation (claims + cancellations so far).
    pub generation: u64,
    /// Owning project.
    pub project_id: String,
    /// Owning principal.
    pub owner: String,
    /// Idempotency key of the creating submission.
    pub idempotency_key: String,
    /// Declared base revision.
    pub base_revision: String,
    /// Declared backend name.
    pub backend: String,
    /// Declared render input (discriminated domain contract,
    /// SAI-260; legacy flat form for jobs read back from v1
    /// stores).
    pub input: JobInput,
    /// Bound input digest.
    pub input_digest: String,
    /// Reserved quota with unit.
    pub quota: Amount,
    /// Bounded artifact expiry.
    pub expires_on: String,
    /// Durable draft, if recorded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub draft: Option<DraftRef>,
    /// Published handle, if complete.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artifact: Option<ArtifactHandle>,
    /// Stable failure code, if failed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure: Option<String>,
    /// Event history.
    pub history: Vec<JobEvent>,
}

fn report_schema() -> String {
    REPORT_SCHEMA.to_string()
}

/// Outcome of submitting: the job view and whether this call
/// created the record (`false` on an idempotent replay).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SubmitOutcome {
    /// The existing or newly created job.
    pub view: JobView,
    /// `true` if created now; `false` if replayed.
    pub created: bool,
}

/// Outcome of executing: the final view, the publication
/// receipt and handle, and whether this call rendered (a
/// resume adopting a durable draft or the linked artifact
/// reports `false` — no duplicate work).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExecuteOutcome {
    /// The job after execution (or its replayed completion).
    pub view: JobView,
    /// Receipt of the single publication.
    pub receipt: PublishReceipt,
    /// Handle of the published artifact.
    pub handle: ArtifactHandle,
    /// Whether this call rendered the bytes.
    pub rendered: bool,
}

/// Outcome of cancelling: the job view and whether this call
/// performed the cancellation (`false` when it was already
/// terminal — repeated cancellation releases nothing).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CancelOutcome {
    /// The job after cancellation (or intact if terminal).
    pub view: JobView,
    /// `true` if this call moved the job to `cancelled`.
    pub applied: bool,
}

/// A replaceable local render backend. It receives only the
/// declared input and the shared operation context (whose
/// budget and cancellation it must consult); it returns the
/// complete artifact bytes. Backends never touch the ledger,
/// the network or any host path outside their return value.
pub trait RenderBackend {
    /// Declared backend name, bound into the intention.
    fn name(&self) -> &str;
    /// Render the complete artifact bytes for `input`.
    fn render(&mut self, input: &JobInput, ctx: &OperationContext) -> Result<Vec<u8>, JobError>;
}

/// Deterministic fake renderer (`fake-render-v1`): expands the
/// input digest into a fixed byte stream with a Blake3
/// keystream — the same input always yields the same bytes, no
/// rasterization runs, and the shared budget is charged one
/// sample plus the result bytes. It exists so recovery tests
/// are deterministic; it claims no image.
#[derive(Clone, Copy, Debug, Default)]
pub struct FakeRenderer;

impl RenderBackend for FakeRenderer {
    fn name(&self) -> &str {
        FAKE_BACKEND
    }
    fn render(&mut self, input: &JobInput, ctx: &OperationContext) -> Result<Vec<u8>, JobError> {
        ctx.charge(1)?;
        let seed = job_input_digest(input);
        let mut bytes = Vec::with_capacity(8192);
        let mut counter = 0u32;
        while bytes.len() < 8192 {
            let block = blake3::hash(format!("{seed}:{counter}").as_bytes());
            bytes.extend_from_slice(block.as_bytes());
            counter += 1;
        }
        bytes.truncate(8192);
        ctx.charge_work(crate::operation::WorkUnits::result_bytes(bytes.len() as u64))?;
        Ok(bytes)
    }
}

/// Real local CPU renderer (`cpu-render-v1`): draws the one
/// declared view with `render::rgb` and returns its raw RGB
/// bytes (`W × H × 3`). The whole image is charged as pixels
/// to the shared budget before drawing, so cancellation or
/// budget exhaustion aborts before any work is published.
#[derive(Clone, Copy, Debug, Default)]
pub struct CpuRenderer;

impl RenderBackend for CpuRenderer {
    fn name(&self) -> &str {
        CPU_BACKEND
    }
    fn render(&mut self, input: &JobInput, ctx: &OperationContext) -> Result<Vec<u8>, JobError> {
        let Some(clock) = input.cinematic_fields() else {
            return Err(JobError::with_path(
                INVALID_INTENTION,
                "cpu-render-v1 requires a cinematic input (a view clock); a media input declares generative parameters, not a view",
                "input.kind",
            ));
        };
        let pixels = (crate::scene::W * crate::scene::H) as u64;
        ctx.charge_work(crate::operation::WorkUnits::pixels(pixels))?;
        let view = crate::scene::View::new(
            clock.frame as u16,
            clock.count as u16,
            clock.fps,
            clock.end_cm,
        );
        Ok(crate::render::rgb(&view))
    }
}

/// The provider/profile binding carried by a bound backend
/// name (SAI-214): the base local backend plus the digest
/// prefixes of the selected provider pair and the effective
/// profile. `fingerprint` is the exact suffix the receipt
/// and handle publish, so evidence names the pair without
/// naming any host path.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProviderBinding {
    /// Base local backend name (before the `+` suffix).
    pub base_backend: String,
    /// First 16 hex of the selected provider pair digest.
    pub pair_prefix: String,
    /// First 16 hex of the effective profile digest.
    pub profile_prefix: String,
    /// Full binding suffix (`provider-<16>-profile-<16>`).
    pub fingerprint: String,
}

fn binding_tail(tail: &str) -> Option<(&str, &str)> {
    let rest = tail.strip_prefix("provider-")?;
    let (pair, profile) = rest.split_once("-profile-")?;
    let hex16 = |value: &str| {
        value.len() == 16
            && value
                .chars()
                .all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c))
    };
    (hex16(pair) && hex16(profile)).then_some((pair, profile))
}

/// Parses a provider-bound backend name minted by
/// [`provider_bound_backend_name`]; `None` for an unbound
/// name or a malformed suffix (which then matches no base
/// backend and fails closed at resolution).
pub fn provider_binding_of_backend(backend: &str) -> Option<ProviderBinding> {
    let (base, tail) = backend.split_once('+')?;
    let (pair, profile) = binding_tail(tail)?;
    Some(ProviderBinding {
        base_backend: base.to_string(),
        pair_prefix: pair.to_string(),
        profile_prefix: profile.to_string(),
        fingerprint: tail.to_string(),
    })
}

/// The base backend name of `backend`: itself when unbound,
/// the part before the provider-binding suffix when bound.
pub fn backend_base_name(backend: &str) -> &str {
    match backend.split_once('+') {
        Some((base, tail)) if binding_tail(tail).is_some() => base,
        _ => backend,
    }
}

/// Mints the backend name binding a job to a selected
/// provider pair and an effective profile (SAI-214):
/// `{base}+provider-{pair16}-profile-{profile16}`. Both
/// digests must be 64 lowercase hex (Blake3) and `base` a
/// shipped local backend, so a bound name still resolves to
/// exactly that backend while its job identity, view and
/// receipt name the pair. The same intention bound to a
/// different pair is a different job (dependent outputs are
/// invalidated) with the same `input_digest` (unchanged
/// geometry inputs).
pub fn provider_bound_backend_name(
    base: &str,
    pair_digest: &str,
    profile_digest: &str,
) -> Result<String, JobError> {
    if !matches!(base, FAKE_BACKEND | CPU_BACKEND) {
        return Err(JobError::with_path(
            INVALID_ARGUMENT,
            format!("provider binding base \"{base}\" is not a shipped local backend"),
            "backend".to_string(),
        ));
    }
    for (label, digest) in [
        ("pair_digest", pair_digest),
        ("profile_digest", profile_digest),
    ] {
        if !valid_hash(digest) {
            return Err(JobError::with_path(
                INVALID_ARGUMENT,
                format!("{label} is not 64 lowercase Blake3 hex"),
                label.to_string(),
            ));
        }
    }
    Ok(format!(
        "{base}+provider-{}-profile-{}",
        &pair_digest[..16],
        &profile_digest[..16]
    ))
}

/// The shipped local backend named `name`, boxed for the
/// execute/resume calls. A provider-bound name (SAI-214)
/// resolves to its base backend; the binding itself is
/// checked against the stored intention at execution, never
/// here. Unknown names are refused: a job never silently
/// falls back to a different backend.
pub fn backend_by_name(name: &str) -> Result<Box<dyn RenderBackend + Send>, JobError> {
    match backend_base_name(name) {
        FAKE_BACKEND => Ok(Box::new(FakeRenderer)),
        CPU_BACKEND => Ok(Box::new(CpuRenderer)),
        _ => Err(JobError::with_path(
            INVALID_ARGUMENT,
            format!("unknown local backend \"{name}\""),
            "backend".to_string(),
        )),
    }
}

/// One live provider lease found in a jobs ledger (SAI-217):
/// a non-terminal job whose provider-bound backend names one
/// of the scanned pair digests. Terminal jobs (`complete`,
/// `cancelled`, `failed`) hold no lease: their artifact bytes
/// and receipts remain valid without the cached pair, so they
/// never block retiring a managed version. A lease is `stale`
/// when the job is `unknown` (interrupted with uncertain
/// outcome) or its declared expiry has passed; stale leases
/// are protected exactly like active ones until reconciled.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ProviderLeaseRef {
    /// Record id of the leased job.
    pub job_id: String,
    /// Declared state of the job (`accepted`, `running` or
    /// `unknown`).
    pub state: &'static str,
    /// Whether the lease is stale (`unknown` or expired).
    pub stale: bool,
    /// Principal holding the live claim, if `running`.
    pub worker: Option<String>,
    /// Fencing generation of the leased record.
    pub generation: u64,
    /// First 16 hex of the pair digest the job binds.
    pub pair_prefix: String,
}

/// Lists the live provider leases in `ledger` for any of
/// `pair_prefixes` (16-hex pair prefixes, as minted by
/// [`provider_bound_backend_name`]) (SAI-217). Pure scan over
/// the already-loaded ledger: no store is opened, locked or
/// written, so a read-only retirement plan can use it.
pub fn provider_leases(
    ledger: &JobsLedger,
    pair_prefixes: &[String],
    today: &str,
) -> Vec<ProviderLeaseRef> {
    let mut leases = Vec::new();
    for record in &ledger.records {
        if record.state.is_terminal() {
            continue;
        }
        let Some(binding) = provider_binding_of_backend(&record.intention.backend) else {
            continue;
        };
        if !pair_prefixes.contains(&binding.pair_prefix) {
            continue;
        }
        let stale = record.state == JobState::Unknown
            || !is_valid_date(&record.intention.expires_on)
            || record.intention.expires_on.as_str() < today;
        leases.push(ProviderLeaseRef {
            job_id: record.job_id.clone(),
            state: record.state.name(),
            stale,
            worker: record.worker.clone(),
            generation: record.generation,
            pair_prefix: binding.pair_prefix.clone(),
        });
    }
    leases
}

/// Byte cap of a ledger read by [`load_ledger_readonly`].
const LEDGER_READONLY_MAX_BYTES: u64 = 64 * 1024 * 1024;

/// Reads a job store ledger without opening the store
/// (SAI-217): creates nothing, takes no lock and writes
/// nothing. `Ok(None)` when the store directory holds no
/// ledger yet (never opened, so it cannot hold a job);
/// `Err` ([`INVALID_STORE`]) when the ledger is unreadable,
/// oversized or off-schema, so callers fail closed instead
/// of guessing that no lease exists. Ledger writes are
/// atomic renames, so this snapshot is always whole.
pub fn load_ledger_readonly(directory: &Path) -> Result<Option<JobsLedger>, JobError> {
    let path = directory.join(STATE_FILE);
    let metadata = match std::fs::metadata(&path) {
        Ok(metadata) => metadata,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => {
            return Err(JobError::with_path(
                INVALID_STORE,
                format!("Could not stat the local store \"{}\": {e}", path.display()),
                path.display().to_string(),
            ));
        }
    };
    if metadata.len() > LEDGER_READONLY_MAX_BYTES {
        return Err(JobError::with_path(
            INVALID_STORE,
            format!(
                "The local store \"{}\" exceeds the {} byte read bound; refusing to guess at its leases",
                path.display(),
                LEDGER_READONLY_MAX_BYTES
            ),
            path.display().to_string(),
        ));
    }
    let text = std::fs::read_to_string(&path).map_err(|e| {
        JobError::with_path(
            INVALID_STORE,
            format!("Could not read the local store \"{}\": {e}", path.display()),
            path.display().to_string(),
        )
    })?;
    let ledger: JobsLedger = serde_json::from_str(&text).map_err(|e| {
        JobError::with_path(
            INVALID_STORE,
            format!("The local store does not match the contract: {e}"),
            path.display().to_string(),
        )
    })?;
    if ledger.schema != LEDGER_SCHEMA {
        return Err(JobError::with_path(
            INVALID_STORE,
            format!(
                "The store schema is \"{}\", not \"{LEDGER_SCHEMA}\"",
                ledger.schema
            ),
            path.display().to_string(),
        ));
    }
    Ok(Some(ledger))
}

/// Interruption points of an execution, in order. The hook is
/// the crash seam for tests and embedders: returning an error
/// abandons the attempt exactly where a killed client would
/// (the job is left `unknown`); returning `Ok` continues. The
/// lock is never held across a hook or a render.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExecPoint {
    /// The claim is durable (`running`, generation bumped).
    AfterClaim,
    /// The bytes are rendered, before anything is durable.
    BeforeCompletion,
    /// The final artifact is linked, before the completion mark.
    DuringPublication,
}

/// The default store cap for host surfaces that fix no cap of
/// their own (the opt-in MCP endpoint): one billion frames of
/// declared quota in the `frames` unit.
pub fn default_cap() -> Amount {
    Amount {
        amount_value: 1_000_000_000,
        unit: "frames".to_string(),
    }
}

// The per-store lock below is the same pattern `authorization`
// established (SAI-117/SAI-137): an OS advisory lock on a stable
// per-directory file, non-blocking attempts classified by
// outcome, a bounded wait, and fail-closed refusal where locking
// is unsupported. It is repeated here rather than shared because
// each ledger module owns its store directory and its error
// vocabulary, exactly as `budget`/`processing` repeat their
// small validators.
static TEMP_SEQUENCE: AtomicU64 = AtomicU64::new(0);
const LOCK_WAIT: Duration = Duration::from_secs(10);
const LOCK_POLL: Duration = Duration::from_millis(10);

enum LockAttempt {
    Acquired,
    Contended,
    Unsupported(Option<i32>),
}

struct StoreLock {
    file: std::fs::File,
}

impl Drop for StoreLock {
    fn drop(&mut self) {
        unlock_file(&self.file);
    }
}

#[cfg(unix)]
mod lock_ffi {
    use std::os::unix::io::RawFd;

    pub const LOCK_EX: i32 = 2;
    pub const LOCK_NB: i32 = 4;
    pub const LOCK_UN: i32 = 8;

    unsafe extern "C" {
        pub fn flock(fd: RawFd, operation: i32) -> i32;
    }
}

#[cfg(unix)]
fn try_lock_file(file: &std::fs::File) -> LockAttempt {
    use std::os::unix::io::AsRawFd;
    let rc = unsafe { lock_ffi::flock(file.as_raw_fd(), lock_ffi::LOCK_EX | lock_ffi::LOCK_NB) };
    if rc == 0 {
        return LockAttempt::Acquired;
    }
    let error = std::io::Error::last_os_error();
    match error.kind() {
        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::Interrupted => LockAttempt::Contended,
        _ => LockAttempt::Unsupported(error.raw_os_error()),
    }
}

#[cfg(unix)]
fn unlock_file(file: &std::fs::File) {
    use std::os::unix::io::AsRawFd;
    let _ = unsafe { lock_ffi::flock(file.as_raw_fd(), lock_ffi::LOCK_UN) };
}

#[cfg(windows)]
mod lock_ffi {
    use std::os::raw::c_void;
    use std::os::windows::io::RawHandle;

    pub const LOCKFILE_FAIL_IMMEDIATELY: u32 = 0x0000_0001;
    pub const LOCKFILE_EXCLUSIVE_LOCK: u32 = 0x0000_0002;
    pub const ERROR_LOCK_VIOLATION: u32 = 33;

    #[repr(C)]
    pub struct Overlapped {
        internal: usize,
        internal_high: usize,
        offset: u32,
        offset_high: u32,
        event: *mut c_void,
    }

    impl Overlapped {
        pub fn zeroed() -> Self {
            Self {
                internal: 0,
                internal_high: 0,
                offset: 0,
                offset_high: 0,
                event: std::ptr::null_mut(),
            }
        }
    }

    unsafe extern "system" {
        pub fn LockFileEx(
            handle: RawHandle,
            flags: u32,
            reserved: u32,
            bytes_low: u32,
            bytes_high: u32,
            overlapped: *mut Overlapped,
        ) -> i32;
        pub fn UnlockFileEx(
            handle: RawHandle,
            reserved: u32,
            bytes_low: u32,
            bytes_high: u32,
            overlapped: *mut Overlapped,
        ) -> i32;
        pub fn GetLastError() -> u32;
    }
}

#[cfg(windows)]
fn try_lock_file(file: &std::fs::File) -> LockAttempt {
    use std::os::windows::io::AsRawHandle;
    let mut overlapped = lock_ffi::Overlapped::zeroed();
    let rc = unsafe {
        lock_ffi::LockFileEx(
            file.as_raw_handle(),
            lock_ffi::LOCKFILE_EXCLUSIVE_LOCK | lock_ffi::LOCKFILE_FAIL_IMMEDIATELY,
            0,
            u32::MAX,
            u32::MAX,
            &mut overlapped,
        )
    };
    if rc != 0 {
        return LockAttempt::Acquired;
    }
    let error = unsafe { lock_ffi::GetLastError() };
    if error == lock_ffi::ERROR_LOCK_VIOLATION {
        LockAttempt::Contended
    } else {
        LockAttempt::Unsupported(Some(error as i32))
    }
}

#[cfg(windows)]
fn unlock_file(file: &std::fs::File) {
    use std::os::windows::io::AsRawHandle;
    let mut overlapped = lock_ffi::Overlapped::zeroed();
    let _ = unsafe {
        lock_ffi::UnlockFileEx(file.as_raw_handle(), 0, u32::MAX, u32::MAX, &mut overlapped)
    };
}

#[cfg(not(any(unix, windows)))]
fn try_lock_file(_file: &std::fs::File) -> LockAttempt {
    LockAttempt::Unsupported(None)
}

#[cfg(not(any(unix, windows)))]
fn unlock_file(_file: &std::fs::File) {}

/// Persistent local job store over a declared directory.
/// Two instances over the same directory are the two clients:
/// each mutation re-reads the ledger under the per-store lock,
/// so interleavings in one process or across processes behave
/// as the serial sequence of their calls. Reopening the store
/// is the resumed client; the project and cap bound at creation
/// must match on every reopen.
#[derive(Clone, Debug)]
pub struct JobStore {
    directory: PathBuf,
    project_id: String,
    cap: Amount,
}

impl JobStore {
    /// Opens (or creates) the store at `directory` for
    /// `project_id` with the declared quota `cap`. An existing
    /// store bound to another project or cap is refused
    /// (`project_mismatch` / `almacen_invalido`), never silently
    /// rebound. The `drafts/` and `artifacts/` subdirectories
    /// are created beside the ledger.
    pub fn open(
        directory: impl Into<PathBuf>,
        project_id: impl Into<String>,
        cap: Amount,
    ) -> Result<Self, JobError> {
        let project_id = project_id.into();
        if !valid_identifier(&project_id) {
            return Err(JobError::with_path(
                INVALID_ARGUMENT,
                "The project identifier is empty or contains spaces",
                "project_id".to_string(),
            ));
        }
        if !valid_unit(&cap.unit) {
            return Err(JobError::with_path(
                INVALID_ARGUMENT,
                "The cap unit is empty, exceeds 32 characters or contains spaces",
                "cap.unit".to_string(),
            ));
        }
        let store = Self {
            directory: directory.into(),
            project_id,
            cap,
        };
        std::fs::create_dir_all(store.drafts_dir()).map_err(|e| {
            JobError::with_path(
                INVALID_STORE,
                format!("Could not create the declared state directory: {e}"),
                store.directory.display().to_string(),
            )
        })?;
        std::fs::create_dir_all(store.artifacts_dir()).map_err(|e| {
            JobError::with_path(
                INVALID_STORE,
                format!("Could not create the artifacts directory: {e}"),
                store.directory.display().to_string(),
            )
        })?;
        let _lock = store.acquire_lock()?;
        if store.ledger_path().exists() {
            let ledger = store.load_locked()?;
            if ledger.project_id != store.project_id {
                return Err(JobError::new(
                    PROJECT_MISMATCH,
                    format!(
                        "Project \"{}\" does not own the store bound to \"{}\"",
                        store.project_id, ledger.project_id
                    ),
                ));
            }
            if ledger.cap != store.cap {
                return Err(JobError::new(
                    INVALID_STORE,
                    format!(
                        "Declared cap \"{}\" is not that of the existing ledger \"{}\"",
                        store.cap.text(),
                        ledger.cap.text()
                    ),
                ));
            }
        } else {
            let ledger = JobsLedger {
                schema: LEDGER_SCHEMA.to_string(),
                project_id: store.project_id.clone(),
                cap: store.cap.clone(),
                records: Vec::new(),
            };
            store.persist_locked(&ledger)?;
        }
        Ok(store)
    }

    /// Path of the state file inside the declared directory.
    pub fn ledger_path(&self) -> PathBuf {
        self.directory.join(STATE_FILE)
    }

    /// Path of the per-store lock file.
    pub fn lock_path(&self) -> PathBuf {
        self.directory.join(LOCK_FILE)
    }

    /// The project this store is bound to.
    pub fn project_id(&self) -> &str {
        &self.project_id
    }

    fn drafts_dir(&self) -> PathBuf {
        self.directory.join("drafts")
    }

    fn artifacts_dir(&self) -> PathBuf {
        self.directory.join("artifacts")
    }

    fn artifact_relative(job_id: &str) -> String {
        format!("artifacts/{job_id}.bin")
    }

    fn draft_relative(job_id: &str, generation: u64) -> String {
        format!("drafts/{job_id}-g{generation}.bin")
    }

    fn resolve_relative(&self, relative: &str) -> PathBuf {
        self.directory.join(relative)
    }

    fn acquire_lock(&self) -> Result<StoreLock, JobError> {
        let path = self.lock_path();
        let file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&path)
            .map_err(|e| {
                JobError::with_path(
                    INVALID_STORE,
                    format!(
                        "Could not open the store lock file \"{}\": {e}",
                        path.display()
                    ),
                    path.display().to_string(),
                )
            })?;
        let deadline = Instant::now() + LOCK_WAIT;
        loop {
            match try_lock_file(&file) {
                LockAttempt::Acquired => return Ok(StoreLock { file }),
                LockAttempt::Unsupported(errno) => {
                    let detail = match errno {
                        Some(errno) => format!(" (OS error {errno})"),
                        None => " (platform without an OS advisory-lock binding)".to_string(),
                    };
                    return Err(JobError::with_path(
                        LOCK_UNSUPPORTED,
                        format!(
                            "The filesystem at \"{}\" does not support OS advisory locking{detail}: refusing to access the store unlocked",
                            path.display()
                        ),
                        path.display().to_string(),
                    ));
                }
                LockAttempt::Contended => {
                    if Instant::now() >= deadline {
                        return Err(JobError::with_path(
                            LOCK_TIMEOUT,
                            format!(
                                "The store lock could not be taken within {} seconds: another client holds it. Nothing was read or written",
                                LOCK_WAIT.as_secs()
                            ),
                            path.display().to_string(),
                        ));
                    }
                    std::thread::sleep(LOCK_POLL);
                }
            }
        }
    }

    /// Reads the ledger; callers hold the lock.
    fn load_locked(&self) -> Result<JobsLedger, JobError> {
        let path = self.ledger_path();
        let text = std::fs::read_to_string(&path).map_err(|e| {
            JobError::with_path(
                INVALID_STORE,
                format!("Could not read the local store \"{}\": {e}", path.display()),
                path.display().to_string(),
            )
        })?;
        let ledger: JobsLedger = serde_json::from_str(&text).map_err(|e| {
            JobError::with_path(
                INVALID_STORE,
                format!("The local store does not match the contract: {e}"),
                path.display().to_string(),
            )
        })?;
        if ledger.schema != LEDGER_SCHEMA {
            return Err(JobError::with_path(
                INVALID_STORE,
                format!(
                    "The store schema is \"{}\", not \"{LEDGER_SCHEMA}\"",
                    ledger.schema
                ),
                path.display().to_string(),
            ));
        }
        Ok(ledger)
    }

    /// Atomic write via a unique temporary file + rename;
    /// callers hold the lock.
    fn persist_locked(&self, ledger: &JobsLedger) -> Result<(), JobError> {
        use std::io::Write;
        let sequence = TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed);
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let temp_path = self.directory.join(format!(
            "{STATE_FILE}.tmp-{}-{sequence}-{nanos}",
            std::process::id()
        ));
        let text = serde_json::to_string_pretty(ledger).map_err(|e| {
            JobError::new(INVALID_STORE, format!("The store does not serialize: {e}"))
        })?;
        let written = (|| -> std::io::Result<()> {
            let mut temp_file = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&temp_path)?;
            temp_file.write_all(text.as_bytes())?;
            temp_file.sync_all()?;
            drop(temp_file);
            std::fs::rename(&temp_path, self.ledger_path())
        })();
        if written.is_err() {
            let _ = std::fs::remove_file(&temp_path);
        }
        written.map_err(|e| {
            JobError::with_path(
                INVALID_STORE,
                format!("Could not persist the local store: {e}"),
                self.directory.display().to_string(),
            )
        })
    }

    /// The ledger as it is right now on disk (re-read under the
    /// lock), for inspection by owners and tests.
    pub fn current_state(&self) -> Result<JobsLedger, JobError> {
        let _lock = self.acquire_lock()?;
        self.load_locked()
    }

    fn record_or_err<'a>(ledger: &'a JobsLedger, job_id: &str) -> Result<&'a JobRecord, JobError> {
        ledger.find(job_id).ok_or_else(|| {
            JobError::with_path(
                JOB_NOT_FOUND,
                format!("Job \"{job_id}\" does not exist in this store"),
                "job_id".to_string(),
            )
        })
    }
}

impl JobStore {
    /// Submits an intention under a `submit` grant of its
    /// owner. The same intention — under the same or any other
    /// idempotency key — returns the existing job; a reused key
    /// with a changed bound field conflicts; when the previous
    /// generation is terminal (`cancelled`/`failed`), a new
    /// generation of the same base id is created. A `complete`
    /// generation replays as-is: resubmission never duplicates
    /// work or quota. New reservations are checked whole
    /// against the cap before anything is written.
    pub fn submit(
        &self,
        intention: &JobIntention,
        grant: &JobGrant,
        date: &str,
    ) -> Result<SubmitOutcome, JobError> {
        validate_intention(intention)?;
        check_date(date, "date")?;
        if intention.project_id != self.project_id {
            return Err(JobError::new(
                PROJECT_MISMATCH,
                format!(
                    "Intention project \"{}\" does not match this store's project \"{}\"",
                    intention.project_id, self.project_id
                ),
            ));
        }
        grant.require("submit", grant.submit, &intention.owner)?;
        if intention.quota.unit != self.cap.unit {
            return Err(JobError::with_path(
                MIXED_UNITS,
                format!(
                    "Quota unit \"{}\" differs from the store cap unit \"{}\"",
                    intention.quota.unit, self.cap.unit
                ),
                "intencion.cuota".to_string(),
            ));
        }
        let base_id = job_id_for(intention);
        let _lock = self.acquire_lock()?;
        let mut ledger = self.load_locked()?;

        // Idempotency key index: a reused key with a changed
        // bound intention is a conflict, whatever the state.
        if let Some(existing) = ledger.records.iter().find(|r| {
            r.idempotency_keys
                .iter()
                .any(|k| k == &intention.idempotency_key)
        }) {
            if !same_bound_intention(&existing.intention, intention) {
                return Err(JobError::with_path(
                    IDEMPOTENCY_CONFLICT,
                    format!(
                        "Idempotency key \"{}\" was already used for a different intention (job {})",
                        intention.idempotency_key, existing.job_id
                    ),
                    "intencion.idempotency_key".to_string(),
                ));
            }
            if !existing.state.is_terminal() || existing.state == JobState::Complete {
                let view = existing.view();
                return Ok(SubmitOutcome {
                    view,
                    created: false,
                });
            }
            // Same key and intention over a cancelled/failed
            // generation: fall through to the next generation.
        }

        // Same base intention already active (any key): replay.
        let generations: Vec<&JobRecord> = ledger
            .records
            .iter()
            .filter(|r| r.base_id == base_id)
            .collect();
        if let Some(active) = generations
            .iter()
            .rev()
            .find(|r| !r.state.is_terminal() || r.state == JobState::Complete)
        {
            // Bind the new key to the active record for future
            // conflict checks, without creating anything.
            let active_id = active.job_id.clone();
            let record = ledger.find_mut(&active_id).expect("active record");
            if !record.idempotency_keys.contains(&intention.idempotency_key) {
                record
                    .idempotency_keys
                    .push(intention.idempotency_key.clone());
            }
            let view = record.view();
            self.persist_locked(&ledger)?;
            return Ok(SubmitOutcome {
                view,
                created: false,
            });
        }

        // A new record: first generation, or the next after
        // every previous generation ended cancelled/failed.
        let committed = ledger.checked_committed().ok_or_else(|| {
            JobError::new(
                INSUFFICIENT_QUOTA,
                "The committed quota leaves the exact-representation budget",
            )
        })?;
        let total = committed.checked_add(intention.quota.amount_value);
        match total {
            Some(total) if total <= self.cap.amount_value => {}
            _ => {
                return Err(JobError::with_path(
                    INSUFFICIENT_QUOTA,
                    format!(
                        "The quota {} would commit {} against the cap {}",
                        intention.quota.text(),
                        total
                            .map(|t| t.to_string())
                            .unwrap_or_else(|| "overflow".into()),
                        self.cap.text()
                    ),
                    "intencion.cuota".to_string(),
                ));
            }
        }
        let generation_number = generations.len() as u64;
        let job_id = if generation_number == 0 {
            base_id.clone()
        } else {
            format!("{base_id}-g{}", generation_number + 1)
        };
        let mut record = JobRecord {
            job_id: job_id.clone(),
            base_id: base_id.clone(),
            intention: intention.clone(),
            idempotency_keys: vec![intention.idempotency_key.clone()],
            state: JobState::Accepted,
            generation: 0,
            worker: None,
            draft: None,
            artifact: None,
            failure: None,
            history: Vec::new(),
        };
        record.event("submitted", date, &grant.principal, None);
        let view = record.view();
        ledger.records.push(record);
        self.persist_locked(&ledger)?;
        Ok(SubmitOutcome {
            view,
            created: true,
        })
    }

    /// Status of one job under a `status` grant of its owner.
    pub fn status(&self, job_id: &str, grant: &JobGrant) -> Result<JobView, JobError> {
        let _lock = self.acquire_lock()?;
        let ledger = self.load_locked()?;
        let record = Self::record_or_err(&ledger, job_id)?;
        grant.require("read status of", grant.status, &record.intention.owner)?;
        Ok(record.view())
    }

    /// Explicit cancellation under a `cancel` grant of the
    /// owner. From `accepted`/`running`/`unknown` it moves the
    /// job to `cancelled`, bumps the fencing generation (a
    /// worker still rendering loses its publish right) and
    /// releases the quota. Repeated cancellation, and cancelling
    /// a `complete`/`failed` job, is a safe no-op
    /// (`applied: false`): silence never releases, only this
    /// recorded action does.
    pub fn cancel(
        &self,
        job_id: &str,
        grant: &JobGrant,
        date: &str,
        reason: &str,
    ) -> Result<CancelOutcome, JobError> {
        check_date(date, "date")?;
        if !valid_identifier(reason) {
            return Err(JobError::with_path(
                INVALID_ARGUMENT,
                "The cancellation reason is empty or contains spaces",
                "reason".to_string(),
            ));
        }
        let _lock = self.acquire_lock()?;
        let mut ledger = self.load_locked()?;
        let owner = Self::record_or_err(&ledger, job_id)?
            .intention
            .owner
            .clone();
        grant.require("cancel", grant.cancel, &owner)?;
        let record = ledger.find_mut(job_id).expect("record exists");
        if record.state.is_terminal() {
            let view = record.view();
            return Ok(CancelOutcome {
                view,
                applied: false,
            });
        }
        record.state = JobState::Cancelled;
        record.generation += 1;
        record.worker = None;
        record.event(
            "cancelled",
            date,
            &grant.principal,
            Some(reason.to_string()),
        );
        let view = record.view();
        self.persist_locked(&ledger)?;
        Ok(CancelOutcome {
            view,
            applied: true,
        })
    }
}

/// The handle does not correspond to the stored complete job.
pub const HANDLE_INVALID: &str = "handle_invalid";

fn receipt_of(handle: &ArtifactHandle) -> PublishReceipt {
    PublishReceipt {
        job_id: handle.job_id.clone(),
        base_id: handle.base_id.clone(),
        project_id: handle.project_id.clone(),
        blake3_hex: handle.blake3_hex.clone(),
        size_bytes: handle.size_bytes,
        generation: handle.generation,
        provider_binding: handle.provider_binding.clone(),
    }
}

fn is_cancellation(code: &str) -> bool {
    code == crate::operation::OPERATION_CANCELLED
        || code == crate::operation::OPERATION_DEADLINE_EXCEEDED
}

/// RAII watcher of one claimed execution (SAI-221): while the
/// worker renders, a side thread re-reads the ledger at most
/// every [`WORKER_CANCEL_POLL_INTERVAL`] (single non-blocking
/// lock attempts, so a contended poll is simply skipped) and
/// cancels the attempt's operation token when the claim's
/// generation is superseded or the job is no longer
/// `running` — exactly what an authorized
/// [`JobStore::cancel`] (or a reconciliation) records. The
/// backend then aborts at its next operation-context
/// checkpoint; stages after the render re-check the context
/// before publishing. Dropping the guard — on success and on
/// every early return alike — stops and joins the thread, so
/// no poll outlives its execution.
struct CancelWatcher {
    stop: Arc<AtomicBool>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl CancelWatcher {
    fn spawn(
        store: &JobStore,
        job_id: &str,
        generation: u64,
        token: crate::operation::CancellationToken,
    ) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let thread_stop = stop.clone();
        let store = store.clone();
        let job_id = job_id.to_string();
        let handle = std::thread::spawn(move || {
            while !thread_stop.load(Ordering::SeqCst) {
                std::thread::sleep(WORKER_CANCEL_POLL_INTERVAL);
                if thread_stop.load(Ordering::SeqCst) {
                    break;
                }
                let Some(ledger) = store.try_load_current() else {
                    continue;
                };
                let superseded = ledger.find(&job_id).is_none_or(|record| {
                    record.generation != generation || record.state != JobState::Running
                });
                if superseded {
                    token.cancel();
                    break;
                }
            }
        });
        Self {
            stop,
            handle: Some(handle),
        }
    }
}

impl Drop for CancelWatcher {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

impl JobStore {
    /// The ledger as it is right now, or `None` when the store
    /// lock is contended or the read fails: one non-blocking
    /// attempt, for the cancellation watcher (SAI-221), which
    /// polls again on the next tick instead of queueing behind
    /// another client's mutation.
    fn try_load_current(&self) -> Option<JobsLedger> {
        let file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(self.lock_path())
            .ok()?;
        match try_lock_file(&file) {
            LockAttempt::Acquired => {
                let _lock = StoreLock { file };
                self.load_locked().ok()
            }
            _ => None,
        }
    }
}

impl JobStore {
    /// Marks the claim `generation` abandoned as `unknown`
    /// (uncertain outcome, quota kept). Best-effort: a newer
    /// claim or a cancellation already superseded it.
    fn mark_unknown(&self, job_id: &str, generation: u64, date: &str, principal: &str) {
        let Ok(_lock) = self.acquire_lock() else {
            return;
        };
        let Ok(mut ledger) = self.load_locked() else {
            return;
        };
        let Some(record) = ledger.find_mut(job_id) else {
            return;
        };
        if record.generation == generation && record.state == JobState::Running {
            record.state = JobState::Unknown;
            record.worker = None;
            record.event("unknown", date, principal, Some(INTERRUPTED.to_string()));
            let _ = self.persist_locked(&ledger);
        }
    }

    /// Marks the claim `generation` as `failed` with the
    /// backend's stable code (quota released by the state).
    fn mark_failed(&self, job_id: &str, generation: u64, date: &str, principal: &str, code: &str) {
        let Ok(_lock) = self.acquire_lock() else {
            return;
        };
        let Ok(mut ledger) = self.load_locked() else {
            return;
        };
        let Some(record) = ledger.find_mut(job_id) else {
            return;
        };
        if record.generation == generation && record.state == JobState::Running {
            record.state = JobState::Failed;
            record.worker = None;
            record.failure = Some(code.to_string());
            record.event("failed", date, principal, Some(code.to_string()));
            let _ = self.persist_locked(&ledger);
        }
    }

    /// Fencing check under the held lock: the claim is still
    /// the current generation of a running job owned by
    /// `principal`. Returns the record handle for mutation.
    fn fence<'a>(
        ledger: &'a mut JobsLedger,
        job_id: &str,
        generation: u64,
        principal: &str,
    ) -> Result<&'a mut JobRecord, JobError> {
        let record = ledger.find_mut(job_id).ok_or_else(|| {
            JobError::with_path(
                JOB_NOT_FOUND,
                format!("Job \"{job_id}\" does not exist in this store"),
                "job_id".to_string(),
            )
        })?;
        if record.generation != generation
            || record.state != JobState::Running
            || record.worker.as_deref() != Some(principal)
        {
            return Err(JobError::new(
                STALE_WRITER,
                format!(
                    "Generation {generation} of job {job_id} was superseded (current generation {}, state {}): it cannot publish",
                    record.generation,
                    record.state.name()
                ),
            ));
        }
        Ok(record)
    }

    /// Publishes `bytes` at `destination` through the atomic
    /// hard-link pattern, adopting an already-linked identical
    /// file instead of publishing twice. Returns whether this
    /// call linked the destination.
    fn link_artifact(
        &self,
        destination: &Path,
        bytes: &[u8],
        expected: &str,
    ) -> Result<bool, JobError> {
        if destination.exists() {
            let existing = std::fs::read(destination).map_err(|e| {
                JobError::new(
                    INVALID_STORE,
                    format!(
                        "Could not read the existing artifact \"{}\": {e}",
                        destination.display()
                    ),
                )
            })?;
            if blake3::hash(&existing).to_hex().to_string() == expected {
                return Ok(false);
            }
            return Err(JobError::new(
                ARTIFACT_CONFLICT,
                format!(
                    "The artifact name \"{}\" is already occupied by different bytes",
                    destination.display()
                ),
            ));
        }
        publish::publish_bytes(destination, bytes).map_err(|e| {
            JobError::new(
                INVALID_STORE,
                format!(
                    "Could not publish the artifact \"{}\": {e}",
                    destination.display()
                ),
            )
        })?;
        Ok(true)
    }

    /// Executes (or resumes) one job under a `submit` grant of
    /// its owner, through the declared local backend. The
    /// claim, reconciliation and publication steps are
    /// documented on the module: an interruption at any
    /// [`ExecPoint`] (hook error), a cancelled/deadline-expired
    /// context or a backend failure leaves the job `unknown`
    /// (retryable by resume) or `failed` (terminal) — never
    /// `complete` without the single verified publication. A
    /// second execute over a live `running` claim is refused
    /// (`job_running`); reconcile first. Executing a `complete`
    /// job replays its receipt without rendering. While the
    /// claim is held, an authorized [`Self::cancel`] (or
    /// reconciliation) from another client cancels this
    /// attempt's context within [`WORKER_CANCEL_POLL_INTERVAL`]
    /// plus the backend's next checkpoint (SAI-221); the job
    /// then reads as the cancelling client recorded it
    /// (`cancelled`), never `complete`, and this call returns
    /// the cancellation error without publishing.
    #[allow(clippy::too_many_arguments)]
    pub fn execute(
        &self,
        job_id: &str,
        grant: &JobGrant,
        backend: &mut dyn RenderBackend,
        ctx: &OperationContext,
        date: &str,
        hook: &mut dyn FnMut(ExecPoint) -> Result<(), JobError>,
    ) -> Result<ExecuteOutcome, JobError> {
        check_date(date, "date")?;
        // Phase A (locked): validate, replay-terminal, or claim.
        let (intention, generation, prior_draft) = {
            let _lock = self.acquire_lock()?;
            let mut ledger = self.load_locked()?;
            let record = Self::record_or_err(&ledger, job_id)?;
            grant.require("execute", grant.submit, &record.intention.owner)?;
            // SAI-214: an unbound intention still requires
            // the exact backend name. A provider-bound
            // intention executes through its base backend
            // (resolved from the stored bound name, so no
            // PATH lookup is involved at execution) or
            // through a backend carrying the stored bound
            // name itself; any other name is refused.
            let backend_matches = backend.name() == record.intention.backend
                || (backend.name() == backend_base_name(&record.intention.backend)
                    && provider_binding_of_backend(&record.intention.backend).is_some());
            if !backend_matches {
                return Err(JobError::with_path(
                    INVALID_ARGUMENT,
                    format!(
                        "Backend \"{}\" does not match the job's bound backend \"{}\"",
                        backend.name(),
                        record.intention.backend
                    ),
                    "backend".to_string(),
                ));
            }
            match record.state {
                JobState::Complete => {
                    let handle = record.artifact.clone().expect("complete has a handle");
                    let view = record.view();
                    return Ok(ExecuteOutcome {
                        receipt: receipt_of(&handle),
                        handle,
                        view,
                        rendered: false,
                    });
                }
                JobState::Cancelled | JobState::Failed => {
                    return Err(JobError::new(
                        INVALID_STATE,
                        format!(
                            "Job {job_id} is {} and never runs again; resubmit its intention for a new generation",
                            record.state.name()
                        ),
                    ));
                }
                JobState::Running => {
                    return Err(JobError::new(
                        JOB_RUNNING,
                        format!(
                            "Job {job_id} is claimed by another worker; reconcile it before any new claim"
                        ),
                    ));
                }
                JobState::Accepted | JobState::Unknown => {}
            }
            let intention = record.intention.clone();
            let prior_draft = record.draft.clone();
            let record = ledger.find_mut(job_id).expect("record exists");
            record.generation += 1;
            let generation = record.generation;
            record.state = JobState::Running;
            record.worker = Some(grant.principal.clone());
            record.event("claimed", date, &grant.principal, None);
            self.persist_locked(&ledger)?;
            (intention, generation, prior_draft)
        };
        let principal = grant.principal.clone();
        // SAI-221: an authorized cancellation recorded by
        // another client while this worker renders cancels
        // the attempt's token within one poll interval; the
        // backend aborts at its next checkpoint. The guard
        // joins the watcher on every return path below.
        let _watcher = CancelWatcher::spawn(self, job_id, generation, ctx.token().clone());
        if let Err(e) = hook(ExecPoint::AfterClaim) {
            self.mark_unknown(job_id, generation, date, &principal);
            return Err(e);
        }

        // Adoption (unlocked reads): a linked artifact or a
        // durable draft that verifies against the recorded
        // digest is resumed without rendering again.
        let artifact_path = self.resolve_relative(&Self::artifact_relative(job_id));
        let mut bytes: Option<Vec<u8>> = None;
        let mut rendered = false;
        if let Some(draft) = &prior_draft {
            if artifact_path.exists()
                && let Ok(existing) = std::fs::read(&artifact_path)
                && blake3::hash(&existing).to_hex().to_string() == draft.blake3_hex
                && existing.len() as u64 == draft.size_bytes
            {
                bytes = Some(existing);
            }
            if bytes.is_none() {
                let draft_path = self.resolve_relative(&draft.path);
                if let Ok(existing) = std::fs::read(&draft_path)
                    && blake3::hash(&existing).to_hex().to_string() == draft.blake3_hex
                    && existing.len() as u64 == draft.size_bytes
                {
                    bytes = Some(existing);
                }
            }
        }
        if bytes.is_none() {
            match backend.render(&intention.input, ctx) {
                Ok(found) => bytes = Some(found),
                Err(e) if is_cancellation(e.code) || e.code == OUTCOME_UNKNOWN => {
                    self.mark_unknown(job_id, generation, date, &principal);
                    return Err(e);
                }
                Err(e) => {
                    let code = e.code;
                    self.mark_failed(job_id, generation, date, &principal, code);
                    return Err(e);
                }
            }
            rendered = true;
            // SAI-221: a cancellation that landed during the
            // render's final chunk (after the backend's last
            // checkpoint) still publishes nothing.
            if let Err(e) = ctx.check().map_err(JobError::from) {
                self.mark_unknown(job_id, generation, date, &principal);
                return Err(e);
            }
            if let Err(e) = hook(ExecPoint::BeforeCompletion) {
                self.mark_unknown(job_id, generation, date, &principal);
                return Err(e);
            }
            let found = bytes.clone().expect("rendered bytes");
            let digest = blake3::hash(&found).to_hex().to_string();
            let draft_rel = Self::draft_relative(job_id, generation);
            let draft_path = self.resolve_relative(&draft_rel);
            match self.link_artifact(&draft_path, &found, &digest) {
                Ok(_) => {}
                Err(e) => {
                    self.mark_unknown(job_id, generation, date, &principal);
                    return Err(e);
                }
            }
            // Record the draft durably, fenced, before publishing.
            let _lock = self.acquire_lock()?;
            let mut ledger = self.load_locked()?;
            let record = Self::fence(&mut ledger, job_id, generation, &principal)?;
            record.draft = Some(DraftRef {
                path: draft_rel,
                blake3_hex: digest,
                size_bytes: found.len() as u64,
                generation,
            });
            record.event("rendered", date, &principal, None);
            self.persist_locked(&ledger)?;
        }
        let found = bytes.expect("bytes to publish");
        let digest = blake3::hash(&found).to_hex().to_string();

        // Publication (unlocked link, fenced mark). SAI-221:
        // re-check the context first, so a cancellation that
        // landed while the draft was recorded links nothing;
        // the fence below remains the publication guard.
        if let Err(e) = ctx.check().map_err(JobError::from) {
            self.mark_unknown(job_id, generation, date, &principal);
            return Err(e);
        }
        if let Err(e) = self.link_artifact(&artifact_path, &found, &digest) {
            self.mark_unknown(job_id, generation, date, &principal);
            return Err(e);
        }
        if let Err(e) = hook(ExecPoint::DuringPublication) {
            self.mark_unknown(job_id, generation, date, &principal);
            return Err(e);
        }
        let _lock = self.acquire_lock()?;
        let mut ledger = self.load_locked()?;
        let handle = ArtifactHandle {
            job_id: job_id.to_string(),
            base_id: intention_base(&intention),
            project_id: intention.project_id.clone(),
            path: Self::artifact_relative(job_id),
            blake3_hex: digest.clone(),
            size_bytes: found.len() as u64,
            generation,
            expires_on: intention.expires_on.clone(),
            provider_binding: provider_binding_of_backend(&intention.backend)
                .map(|binding| binding.fingerprint),
        };
        let record = Self::fence(&mut ledger, job_id, generation, &principal)?;
        record.state = JobState::Complete;
        record.worker = None;
        record.artifact = Some(handle.clone());
        record.event("published", date, &principal, None);
        let view = record.view();
        self.persist_locked(&ledger)?;
        Ok(ExecuteOutcome {
            receipt: receipt_of(&handle),
            handle,
            view,
            rendered,
        })
    }

    /// [`Self::execute`] under the shared parent allowance of
    /// `job_id` in `registry`: a resume passes the same registry
    /// and identity, so the attempt continues against the
    /// budget already consumed instead of a fresh one (SAI-146).
    #[allow(clippy::too_many_arguments)]
    pub fn execute_registered(
        &self,
        job_id: &str,
        grant: &JobGrant,
        backend: &mut dyn RenderBackend,
        registry: &OperationRegistry,
        allowance: ResourceAllowance,
        token: crate::operation::CancellationToken,
        date: &str,
        hook: &mut dyn FnMut(ExecPoint) -> Result<(), JobError>,
    ) -> Result<ExecuteOutcome, JobError> {
        let budget = registry.budget_for(job_id, allowance)?;
        let ctx = OperationContext::with_shared_budget(token, budget);
        self.execute(job_id, grant, backend, &ctx, date, hook)
    }
}

fn intention_base(intention: &JobIntention) -> String {
    job_id_for(intention)
}

impl JobStore {
    /// Explicit reconciliation of uncertain work under a
    /// `status` grant of the owner — the required step before
    /// any replacement claim. It adopts the on-disk truth:
    /// a linked artifact verifying against the recorded draft
    /// completes the job; a verifying draft returns it to
    /// `accepted` with the draft kept (the resume publishes it
    /// without re-rendering); anything else declares `unknown`
    /// and clears the stale claim. Terminal and accepted jobs
    /// reconcile as themselves. Reconciling never renders and
    /// never publishes new bytes.
    pub fn reconcile(
        &self,
        job_id: &str,
        grant: &JobGrant,
        date: &str,
    ) -> Result<JobView, JobError> {
        check_date(date, "date")?;
        let _lock = self.acquire_lock()?;
        let mut ledger = self.load_locked()?;
        let owner = Self::record_or_err(&ledger, job_id)?
            .intention
            .owner
            .clone();
        grant.require("reconcile", grant.status, &owner)?;
        let (state, draft) = {
            let record = Self::record_or_err(&ledger, job_id)?;
            (record.state, record.draft.clone())
        };
        if matches!(
            state,
            JobState::Accepted | JobState::Cancelled | JobState::Failed | JobState::Complete
        ) {
            return Ok(Self::record_or_err(&ledger, job_id)?.view());
        }
        // `running` (possibly a killed claim) or `unknown`:
        // adopt what verifies on disk.
        let mut settled: Option<JobState> = None;
        if let Some(draft_ref) = &draft {
            let artifact_path = self.resolve_relative(&Self::artifact_relative(job_id));
            let artifact_ok = std::fs::read(&artifact_path).is_ok_and(|bytes| {
                blake3::hash(&bytes).to_hex().to_string() == draft_ref.blake3_hex
                    && bytes.len() as u64 == draft_ref.size_bytes
            });
            if artifact_ok {
                settled = Some(JobState::Complete);
            } else {
                let draft_path = self.resolve_relative(&draft_ref.path);
                let draft_ok = std::fs::read(&draft_path).is_ok_and(|bytes| {
                    blake3::hash(&bytes).to_hex().to_string() == draft_ref.blake3_hex
                        && bytes.len() as u64 == draft_ref.size_bytes
                });
                if draft_ok {
                    settled = Some(JobState::Accepted);
                }
            }
        }
        let settled = settled.unwrap_or(JobState::Unknown);
        let record = ledger.find_mut(job_id).expect("record exists");
        record.worker = None;
        if settled == JobState::Complete {
            let handle = ArtifactHandle {
                job_id: job_id.to_string(),
                base_id: record.base_id.clone(),
                project_id: record.intention.project_id.clone(),
                path: Self::artifact_relative(job_id),
                blake3_hex: draft
                    .as_ref()
                    .expect("draft for a complete adoption")
                    .blake3_hex
                    .clone(),
                size_bytes: draft
                    .as_ref()
                    .expect("draft for a complete adoption")
                    .size_bytes,
                generation: record.generation,
                expires_on: record.intention.expires_on.clone(),
                provider_binding: provider_binding_of_backend(&record.intention.backend)
                    .map(|binding| binding.fingerprint),
            };
            record.artifact = Some(handle);
        }
        record.state = settled;
        record.event(
            "reconciled",
            date,
            &grant.principal,
            Some(settled.name().to_string()),
        );
        let view = record.view();
        self.persist_locked(&ledger)?;
        Ok(view)
    }

    /// Guarded publication for embedders whose worker runs
    /// outside [`Self::execute`]: publishes `content` as the
    /// job's artifact and marks it `complete` only while
    /// `generation` is still the record's current claim
    /// generation of a `running` job. A superseded generation
    /// is refused with `stale_writer` and publishes nothing;
    /// content whose digest is not `expected_blake3` is refused
    /// with `digest_mismatch`.
    pub fn publish_with_generation(
        &self,
        job_id: &str,
        generation: u64,
        expected_blake3: &str,
        content: &[u8],
    ) -> Result<JobView, JobError> {
        let _lock = self.acquire_lock()?;
        let mut ledger = self.load_locked()?;
        let record0 = Self::record_or_err(&ledger, job_id)?;
        if record0.generation != generation || record0.state != JobState::Running {
            return Err(JobError::new(
                STALE_WRITER,
                format!(
                    "Generation {generation} of job {job_id} was superseded (current generation {}, state {}): it cannot publish",
                    record0.generation,
                    record0.state.name()
                ),
            ));
        }
        if blake3::hash(content).to_hex().to_string() != expected_blake3 {
            return Err(JobError::new(
                DIGEST_MISMATCH,
                "The content does not match the expected digest",
            ));
        }
        let intention = record0.intention.clone();
        let base_id = record0.base_id.clone();
        let worker = record0.worker.clone().unwrap_or_default();
        let destination = self.resolve_relative(&Self::artifact_relative(job_id));
        self.link_artifact(&destination, content, expected_blake3)?;
        let record = Self::fence(&mut ledger, job_id, generation, &worker)?;
        record.state = JobState::Complete;
        record.worker = None;
        record.artifact = Some(ArtifactHandle {
            job_id: job_id.to_string(),
            base_id,
            project_id: intention.project_id.clone(),
            path: Self::artifact_relative(job_id),
            blake3_hex: expected_blake3.to_string(),
            size_bytes: content.len() as u64,
            generation,
            expires_on: intention.expires_on.clone(),
            provider_binding: provider_binding_of_backend(&intention.backend)
                .map(|binding| binding.fingerprint),
        });
        let view = record.view();
        self.persist_locked(&ledger)?;
        Ok(view)
    }

    /// Opens a published artifact by handle under a `status`
    /// grant of its owner, re-verifying on every open: the
    /// handle must be the stored complete job's own handle
    /// (`handle_invalid`), of this store's project
    /// (`project_mismatch`), inside its bounded expiry
    /// (`handle_expired`), and the bytes on disk must still
    /// match its digest and size (`digest_mismatch`). Returns
    /// the resolved path inside the store directory; the
    /// handle itself carries no host path.
    pub fn open_artifact(
        &self,
        handle: &ArtifactHandle,
        grant: &JobGrant,
        today: &str,
    ) -> Result<PathBuf, JobError> {
        check_date(today, "date")?;
        if handle.project_id != self.project_id {
            return Err(JobError::new(
                PROJECT_MISMATCH,
                format!(
                    "Handle project \"{}\" does not match this store's project \"{}\"",
                    handle.project_id, self.project_id
                ),
            ));
        }
        let _lock = self.acquire_lock()?;
        let ledger = self.load_locked()?;
        let record = Self::record_or_err(&ledger, &handle.job_id)?;
        grant.require(
            "open the artifact of",
            grant.status,
            &record.intention.owner,
        )?;
        if record.state != JobState::Complete || record.artifact.as_ref() != Some(handle) {
            return Err(JobError::new(
                HANDLE_INVALID,
                format!(
                    "Handle does not correspond to the complete job {}",
                    handle.job_id
                ),
            ));
        }
        if today > handle.expires_on.as_str() {
            return Err(JobError::new(
                HANDLE_EXPIRED,
                format!("Handle expired on {} (today is {today})", handle.expires_on),
            ));
        }
        if handle.path != Self::artifact_relative(&handle.job_id) {
            return Err(JobError::new(
                HANDLE_INVALID,
                "Handle path does not resolve inside this store",
            ));
        }
        let path = self.resolve_relative(&handle.path);
        let bytes = std::fs::read(&path).map_err(|e| {
            JobError::new(
                DIGEST_MISMATCH,
                format!("The artifact \"{}\" cannot be read: {e}", path.display()),
            )
        })?;
        if blake3::hash(&bytes).to_hex().to_string() != handle.blake3_hex
            || bytes.len() as u64 != handle.size_bytes
        {
            return Err(JobError::new(
                DIGEST_MISMATCH,
                format!(
                    "Artifact {} no longer matches its recorded digest",
                    handle.job_id
                ),
            ));
        }
        Ok(path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::budget::Amount;
    use std::sync::atomic::{AtomicU32, Ordering};

    static SEQ: AtomicU32 = AtomicU32::new(0);
    const PAIR_A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const PAIR_B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
    const PROFILE: &str = "cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc";

    fn intention(backend: String) -> JobIntention {
        let input = JobInput::Cinematic(CinematicInput {
            frame: 72,
            count: 960,
            fps: 24,
            end_cm: 550,
        });
        JobIntention {
            project_id: "project-puerto".to_string(),
            owner: "alice".to_string(),
            idempotency_key: "key-1".to_string(),
            base_revision: "revision-puerto-v1".to_string(),
            backend,
            input,
            input_digest: job_input_digest(&input),
            quota: Amount {
                amount_value: 120,
                unit: "frames".to_string(),
            },
            expires_on: "2026-12-31".to_string(),
        }
    }

    /// SAI-252: the generative seed is its own field, apart from
    /// the cinematic frame. Frontier on both routes: the legacy
    /// reading (no `seed` key) takes the seed from `frame` with
    /// the exact pre-field digest; the evolved reading takes it
    /// from the seed field alone, so `frame=24` with
    /// `seed=65535` is valid and binds a different digest than
    /// the legacy `frame=65535` input.
    #[test]
    fn seed_field_is_separate_from_frame_with_legacy_reading() {
        // Legacy v1 wire form: no seed key at all.
        let legacy: RenderInput =
            serde_json::from_str(r#"{"frame":42,"count":20,"fps":512,"end_cm":512}"#)
                .expect("legacy input reads");
        assert_eq!(legacy.seed, None);
        assert_eq!(legacy.generative_seed(), 42, "legacy seed <- frame");
        let legacy_digest = blake3::hash(
            serde_json::json!({"frame":42,"count":20,"fps":512,"end_cm":512})
                .to_string()
                .as_bytes(),
        )
        .to_hex()
        .to_string();
        assert_eq!(
            input_digest(&legacy),
            legacy_digest,
            "cinematic/legacy digest is unchanged by the new field"
        );
        assert!(
            !serde_json::to_string(&legacy)
                .expect("legacy serializes")
                .contains("seed"),
            "absent seed stays absent on the wire"
        );

        // Evolved route: frame is a pure view-clock coordinate.
        let evolved = RenderInput {
            frame: 24,
            count: 20,
            fps: 512,
            end_cm: 512,
            seed: Some(ExecutableSeed::new(65_535).expect("seed at the bound")),
        };
        evolved.validate("intencion.input").expect("evolved input validates");
        assert_eq!(evolved.generative_seed(), 65_535, "seed no longer rides frame");
        let wire = serde_json::to_string(&evolved).expect("evolved serializes");
        assert!(wire.contains(r#""seed":65535"#), "{wire}");
        let back: RenderInput = serde_json::from_str(&wire).expect("evolved reads back");
        assert_eq!(back, evolved);
        let legacy65535 = RenderInput {
            seed: None,
            ..evolved
        };
        let legacy65535 = RenderInput {
            frame: 65_535,
            ..legacy65535
        };
        assert_ne!(
            input_digest(&evolved),
            input_digest(&legacy65535),
            "same seed, different route, different bound identity"
        );
        // Zero is an exact seed on the evolved route too.
        let zero = RenderInput {
            seed: Some(ExecutableSeed::new(0).expect("seed zero")),
            ..evolved
        };
        assert_eq!(zero.generative_seed(), 0);
        zero.validate("intencion.input").expect("seed zero validates");
    }

    /// SAI-252 frontier refusal: above the v1 bound the seed is
    /// refused whole — at the typed constructor and at input
    /// validation — with the stable code, a seed-named path and
    /// the exact digits (2^53+1 and u64::MAX never round or
    /// truncate into the bound).
    #[test]
    fn seed_field_refuses_over_bound_values_whole() {
        for value in [65_536u64, 9_007_199_254_740_993, u64::MAX] {
            let err = ExecutableSeed::new(value).expect_err("over-bound seed refuses");
            assert_eq!(err.code, INVALID_INTENTION);
            assert_eq!(err.path.as_deref(), Some("seed"));
            assert!(
                err.message
                    .contains(&format!("seed {value} exceeds the v1 executable range 0..=65535")),
                "{}",
                err.message
            );
            // Off the wire the raw value still refuses whole at
            // validation, path `.seed`, digits intact.
            let wire = format!(
                r#"{{"frame":24,"count":20,"fps":512,"end_cm":512,"seed":{value}}}"#
            );
            let input: RenderInput = serde_json::from_str(&wire).expect("u64 seed reads");
            let err = input
                .validate("intencion.input")
                .expect_err("over-bound wire seed refuses");
            assert_eq!(err.code, INVALID_INTENTION);
            assert_eq!(err.path.as_deref(), Some("intencion.input.seed"));
            assert!(
                err.message.contains(&value.to_string()),
                "exact digits survive: {}",
                err.message
            );
        }
        assert_eq!(
            ExecutableSeed::new(65_535).expect("at the bound").get(),
            65_535
        );
        // The cinematic clock bound is untouched by the seed field.
        let bad_frame = RenderInput {
            frame: 65_536,
            count: 20,
            fps: 512,
            end_cm: 512,
            seed: Some(ExecutableSeed::new(42).expect("seed inside")),
        };
        let err = bad_frame
            .validate("intencion.input")
            .expect_err("frame bound still refuses");
        assert_eq!(err.path.as_deref(), Some("intencion.input.frame"));
    }

    /// SAI-267 drift catcher: the enforcing constant, the
    /// published schema maximum the TypeScript generator
    /// reads, and the shared over-bound wording form one
    /// chain. Changing `ExecutableSeed::MAX` without the
    /// schema (or a copy of the wording without the
    /// constant) fails here; changing the schema without
    /// regenerating the SDK constants fails
    /// `sdk/typescript/scripts/check-contracts.mjs` against
    /// the live binary. The pinned values are the
    /// characterization of the current contract: an
    /// intentional bound change updates Rust, schema, SDK
    /// and this pin together.
    #[test]
    fn executable_seed_bound_matches_schema_wording_and_dimensions() {
        assert_eq!(ExecutableSeed::MAX, 65_535);
        let schemas = crate::discovery::schema_values();
        let intention = schemas.get("job_intention").expect("job_intention schema");
        let variants = intention["properties"]["input"]["oneOf"]
            .as_array()
            .expect("job input variants");
        let media = variants
            .iter()
            .find(|variant| variant["properties"].get("width_px").is_some())
            .expect("media variant");
        assert_eq!(
            media["properties"]["seed"]["maximum"].as_u64(),
            Some(ExecutableSeed::MAX)
        );
        // One wording, rendered from the constant: the typed
        // constructor and the comfy adapter refuse identically.
        let expected = ExecutableSeed::exceeds_message(65_536);
        assert_eq!(
            ExecutableSeed::new(65_536)
                .expect_err("over-bound seed refuses")
                .message,
            expected
        );
        let comfy_err = crate::media_comfy::ImageParams {
            seed: 65_536,
            steps: 20,
            width: 512,
            height: 512,
        }
        .validate()
        .expect_err("comfy adapter refuses the same seed whole");
        assert_eq!(comfy_err.message, expected);
        assert_eq!(comfy_err.code, INVALID_INTENTION);
        // Image dimension bounds: one Rust source (SAI-267),
        // published through the discovery limits vocabulary.
        assert_eq!((MEDIA_MIN_DIMENSION_PX, MEDIA_MAX_DIMENSION_PX), (16, 8192));
        let bad_size = MediaInput {
            seed: ExecutableSeed::new(42).expect("seed inside"),
            steps: 20,
            width_px: 8,
            height_px: 512,
        };
        let err = bad_size
            .validate("input")
            .expect_err("media dimension bound refuses");
        assert_eq!(
            err.message,
            format!(
                "width_px and height_px must be within {MEDIA_MIN_DIMENSION_PX}..={MEDIA_MAX_DIMENSION_PX} pixels"
            )
        );
        let comfy_size = crate::media_comfy::ImageParams {
            seed: 42,
            steps: 20,
            width: 8,
            height: 512,
        }
        .validate()
        .expect_err("comfy dimension bound refuses");
        assert_eq!(
            comfy_size.message,
            format!(
                "width and height must be within {MEDIA_MIN_DIMENSION_PX}..={MEDIA_MAX_DIMENSION_PX} pixels"
            )
        );
    }

    /// SAI-260: the flat v1 forms (pre-SAI-252 without a seed
    /// key, and the SAI-252 form with one) read as
    /// [`JobInput::Legacy`] with digests byte-identical to the
    /// pre-union [`input_digest`], and serialize back flat.
    #[test]
    fn legacy_flat_inputs_keep_byte_identical_digests() {
        for (wire, seed_key) in [
            (r#"{"frame":42,"count":20,"fps":512,"end_cm":512}"#, None),
            (
                r#"{"frame":24,"count":20,"fps":512,"end_cm":512,"seed":65535}"#,
                Some(65_535u64),
            ),
        ] {
            let input: JobInput = serde_json::from_str(wire).expect("legacy flat reads");
            let legacy = input.as_legacy().expect("flat form is the legacy variant");
            let mut canonical = serde_json::json!({
                "frame": legacy.frame,
                "count": legacy.count,
                "fps": legacy.fps,
                "end_cm": legacy.end_cm,
            });
            if let Some(seed) = legacy.seed {
                canonical["seed"] = serde_json::json!(seed.get());
            }
            let expected = blake3::hash(canonical.to_string().as_bytes())
                .to_hex()
                .to_string();
            assert_eq!(
                job_input_digest(&input),
                expected,
                "legacy digest unchanged"
            );
            assert_eq!(input.digest(), input_digest(legacy));
            let back: serde_json::Value = serde_json::from_str(wire).expect("fixture parses");
            assert_eq!(
                serde_json::to_value(input).expect("legacy serializes"),
                back,
                "legacy wire shape round-trips flat, no kind tag"
            );
            assert_eq!(legacy.seed.map(|s| s.get()), seed_key);
        }
    }

    /// SAI-260: cinematic and media inputs carry their own
    /// tagged wire forms, own-name fields and own versioned
    /// digests that collide neither with legacy nor with each
    /// other.
    #[test]
    fn cinematic_and_media_inputs_are_domain_differentiated() {
        let cinematic = JobInput::Cinematic(CinematicInput {
            frame: 42,
            count: 20,
            fps: 512,
            end_cm: 512,
        });
        let wire = serde_json::to_string(&cinematic).expect("cinematic serializes");
        let value: serde_json::Value = serde_json::from_str(&wire).expect("wire parses");
        assert_eq!(value["kind"], "cinematic");
        assert!(value.get("seed").is_none() && value.get("steps").is_none());
        let back: JobInput = serde_json::from_str(&wire).expect("cinematic reads back");
        assert_eq!(back, cinematic);
        let expected = blake3::hash(
            r#"{"count":20,"domain":"cinematic","end_cm":512,"fps":512,"frame":42,"v":1}"#
                .as_bytes(),
        )
        .to_hex()
        .to_string();
        assert_eq!(job_input_digest(&cinematic), expected);
        let legacy_same_fields: JobInput =
            serde_json::from_str(r#"{"frame":42,"count":20,"fps":512,"end_cm":512}"#)
                .expect("legacy reads");
        assert_ne!(
            job_input_digest(&cinematic),
            job_input_digest(&legacy_same_fields),
            "evolved cinematic never collides with legacy flat"
        );

        let media = JobInput::Media(MediaInput {
            seed: ExecutableSeed::new(42).expect("seed inside"),
            steps: 20,
            width_px: 512,
            height_px: 512,
        });
        let wire = serde_json::to_string(&media).expect("media serializes");
        let value: serde_json::Value = serde_json::from_str(&wire).expect("wire parses");
        assert_eq!(value["kind"], "media");
        for cinematic_key in ["frame", "count", "fps", "end_cm"] {
            assert!(
                value.get(cinematic_key).is_none(),
                "media wire carries no {cinematic_key}: {wire}"
            );
        }
        let back: JobInput = serde_json::from_str(&wire).expect("media reads back");
        assert_eq!(back, media);
        let expected = blake3::hash(
            r#"{"domain":"media","height_px":512,"seed":42,"steps":20,"v":1,"width_px":512}"#
                .as_bytes(),
        )
        .to_hex()
        .to_string();
        assert_eq!(job_input_digest(&media), expected);
        assert_ne!(
            job_input_digest(&media),
            job_input_digest(&cinematic),
            "same numbers, different domain, different job"
        );
    }

    /// SAI-260: each domain validates under its own field
    /// names/paths; unknown or cross-domain fields refuse.
    #[test]
    fn domain_inputs_validate_under_their_own_names() {
        let media = |seed: u64, steps: u32, width_px: u16| {
            JobInput::Media(MediaInput {
                seed: ExecutableSeed(seed),
                steps,
                width_px,
                height_px: 512,
            })
        };
        let err = media(42, 0, 512)
            .validate("intencion.input")
            .expect_err("zero steps refuses");
        assert_eq!(err.path.as_deref(), Some("intencion.input.steps"));
        let err = media(42, 20, 15)
            .validate("intencion.input")
            .expect_err("width below the pixel bound refuses");
        assert_eq!(err.path.as_deref(), Some("intencion.input.width_px"));
        let err = media(65_536, 20, 512)
            .validate("intencion.input")
            .expect_err("over-bound media seed refuses whole");
        assert_eq!(err.path.as_deref(), Some("intencion.input.seed"));
        assert!(err.message.contains("seed 65536 exceeds"));

        let cinematic = JobInput::Cinematic(CinematicInput {
            frame: 0,
            count: 0,
            fps: 24,
            end_cm: 550,
        });
        let err = cinematic
            .validate("intencion.input")
            .expect_err("zero count refuses");
        assert_eq!(err.path.as_deref(), Some("intencion.input.count"));

        for wire in [
            r#"{"kind":"cinematic","frame":1,"count":2,"fps":24,"end_cm":550,"seed":42}"#,
            r#"{"kind":"media","seed":42,"steps":20,"width_px":512,"height_px":512,"frame":42}"#,
            r#"{"kind":"bogus","frame":42,"count":20,"fps":512,"end_cm":512}"#,
            r#"{"frame":42,"count":20,"fps":512,"end_cm":512,"steps":20}"#,
        ] {
            assert!(
                serde_json::from_str::<JobInput>(wire).is_err(),
                "cross-domain or unknown wire refuses: {wire}"
            );
        }
    }

    /// SAI-214: a bound backend name mints and parses back,
    /// resolves to its base backend, and rejects bad digests
    /// or an unshipped base before any identity is derived.
    #[test]
    fn provider_binding_mints_parses_and_resolves() {
        let bound = provider_bound_backend_name(FAKE_BACKEND, PAIR_A, PROFILE).unwrap();
        assert_eq!(
            bound,
            "fake-render-v1+provider-aaaaaaaaaaaaaaaa-profile-cccccccccccccccc"
        );
        let binding = provider_binding_of_backend(&bound).expect("bound name parses");
        assert_eq!(binding.base_backend, FAKE_BACKEND);
        assert_eq!(binding.pair_prefix, "aaaaaaaaaaaaaaaa");
        assert_eq!(binding.profile_prefix, "cccccccccccccccc");
        assert_eq!(
            binding.fingerprint,
            "provider-aaaaaaaaaaaaaaaa-profile-cccccccccccccccc"
        );
        assert_eq!(backend_base_name(&bound), FAKE_BACKEND);
        assert_eq!(backend_base_name(FAKE_BACKEND), FAKE_BACKEND);
        assert!(provider_binding_of_backend(FAKE_BACKEND).is_none());
        assert!(provider_binding_of_backend("fake-render-v1+provider-x").is_none());
        let resolved = backend_by_name(&bound).expect("bound name resolves");
        assert_eq!(resolved.name(), FAKE_BACKEND);
        assert!(provider_bound_backend_name(FAKE_BACKEND, "not-hex", PROFILE).is_err());
        assert!(provider_bound_backend_name("other-backend", PAIR_A, PROFILE).is_err());
        assert!(backend_by_name("other-backend").is_err());
    }

    /// SAI-217: live leases are exactly the non-terminal
    /// provider-bound jobs for the scanned pair; `unknown`
    /// and expired intentions are stale (still protected),
    /// terminal and other-pair/unbound jobs hold no lease.
    /// The read-only ledger load creates nothing, returns
    /// `None` for a never-opened store and fails closed on
    /// a corrupt ledger.
    #[test]
    fn sai217_provider_leases_classify_live_stale_and_terminal() {
        let bound_a = provider_bound_backend_name(FAKE_BACKEND, PAIR_A, PROFILE).unwrap();
        let bound_b = provider_bound_backend_name(FAKE_BACKEND, PAIR_B, PROFILE).unwrap();
        let record =
            |job_id: &str, backend: String, state: JobState, expires_on: &str| -> JobRecord {
                let mut bound_intention = intention(backend);
                bound_intention.expires_on = expires_on.to_string();
                JobRecord {
                    job_id: job_id.to_string(),
                    base_id: job_id.to_string(),
                    intention: bound_intention,
                    idempotency_keys: vec![format!("key-{job_id}")],
                    state,
                    generation: 3,
                    worker: if state == JobState::Running {
                        Some("alice".to_string())
                    } else {
                        None
                    },
                    draft: None,
                    artifact: None,
                    failure: None,
                    history: Vec::new(),
                }
            };
        let ledger = JobsLedger {
            schema: LEDGER_SCHEMA.to_string(),
            project_id: "project-puerto".to_string(),
            cap: Amount {
                amount_value: 100_000,
                unit: "frames".to_string(),
            },
            records: vec![
                record(
                    "job-accepted",
                    bound_a.clone(),
                    JobState::Accepted,
                    "2026-12-31",
                ),
                record(
                    "job-running",
                    bound_a.clone(),
                    JobState::Running,
                    "2026-12-31",
                ),
                record(
                    "job-unknown",
                    bound_a.clone(),
                    JobState::Unknown,
                    "2026-12-31",
                ),
                record(
                    "job-expired",
                    bound_a.clone(),
                    JobState::Accepted,
                    "2020-01-01",
                ),
                record(
                    "job-complete",
                    bound_a.clone(),
                    JobState::Complete,
                    "2026-12-31",
                ),
                record(
                    "job-cancelled",
                    bound_a.clone(),
                    JobState::Cancelled,
                    "2026-12-31",
                ),
                record("job-other-pair", bound_b, JobState::Running, "2026-12-31"),
                record(
                    "job-unbound",
                    FAKE_BACKEND.to_string(),
                    JobState::Running,
                    "2026-12-31",
                ),
            ],
        };
        let leases = provider_leases(&ledger, &["a".repeat(16)], "2026-12-23");
        let ids: Vec<&str> = leases.iter().map(|lease| lease.job_id.as_str()).collect();
        assert_eq!(
            ids,
            vec!["job-accepted", "job-running", "job-unknown", "job-expired"]
        );
        let stale: Vec<bool> = leases.iter().map(|lease| lease.stale).collect();
        assert_eq!(stale, vec![false, false, true, true]);
        assert_eq!(leases[1].worker.as_deref(), Some("alice"));
        assert_eq!(leases[1].state, "running");
        assert_eq!(leases[0].pair_prefix, "a".repeat(16));

        // Read-only load: absent ledger is `None`, a written
        // ledger round-trips, and corruption fails closed.
        let n = SEQ.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!("sai217-jobs-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        assert!(load_ledger_readonly(&dir).unwrap().is_none());
        let text = serde_json::to_string_pretty(&ledger).unwrap();
        std::fs::write(dir.join(STATE_FILE), &text).unwrap();
        let loaded = load_ledger_readonly(&dir).unwrap().expect("ledger loads");
        assert_eq!(loaded.records.len(), 8);
        // The read created nothing beside the ledger itself.
        let mut names: Vec<String> = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        assert_eq!(names, vec![STATE_FILE.to_string()]);
        std::fs::write(dir.join(STATE_FILE), "{corrupt").unwrap();
        let err = load_ledger_readonly(&dir).unwrap_err();
        assert_eq!(err.code, INVALID_STORE, "{err:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// SAI-214: changing the selected pair changes the job
    /// identity (dependent outputs invalidated) while the
    /// geometry input digest stays identical, and a receipt
    /// bound to one pair never verifies against a handle of
    /// the other.
    #[test]
    fn provider_binding_separates_identity_but_not_geometry_input() {
        let bound_a = provider_bound_backend_name(FAKE_BACKEND, PAIR_A, PROFILE).unwrap();
        let bound_b = provider_bound_backend_name(FAKE_BACKEND, PAIR_B, PROFILE).unwrap();
        let fingerprint_b = provider_binding_of_backend(&bound_b).unwrap().fingerprint;
        let a = intention(bound_a);
        let b = intention(bound_b);
        assert_ne!(job_id_for(&a), job_id_for(&b), "encoder change invalidates");
        assert_eq!(a.input_digest, b.input_digest, "geometry input unchanged");
        assert_eq!(a.input, b.input);

        let handle = ArtifactHandle {
            job_id: job_id_for(&a),
            base_id: job_id_for(&a),
            project_id: a.project_id.clone(),
            path: "artifacts/job-x".to_string(),
            blake3_hex: "d".repeat(64),
            size_bytes: 10,
            generation: 1,
            expires_on: "2026-12-31".to_string(),
            provider_binding: provider_binding_of_backend(&a.backend)
                .map(|binding| binding.fingerprint),
        };
        let mut foreign = receipt_of(&handle);
        assert!(verify_receipt(&foreign, &handle).is_ok());
        foreign.provider_binding = Some(fingerprint_b);
        let err = verify_receipt(&foreign, &handle).unwrap_err();
        assert_eq!(err.code, RECEIPT_MISMATCH);
    }

    /// SAI-214 end to end over a real store: a job submitted
    /// with a bound backend executes through the backend
    /// resolved from its stored bound name, and its receipt,
    /// handle and view all name the selected pair/profile.
    /// The unbound path is unchanged (no binding anywhere).
    #[test]
    fn bound_job_receipt_carries_the_provider_binding() {
        let n = SEQ.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!("sai214-jobs-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let store = JobStore::open(
            dir.join("store"),
            "project-puerto",
            Amount {
                amount_value: 1000,
                unit: "frames".to_string(),
            },
        )
        .unwrap();
        let grant = JobGrant::owner("alice");
        let bound = provider_bound_backend_name(FAKE_BACKEND, PAIR_A, PROFILE).unwrap();
        let submitted = store
            .submit(&intention(bound.clone()), &grant, "2026-12-21")
            .unwrap();
        let job_id = submitted.view.job_id.clone();
        assert_eq!(submitted.view.backend, bound);
        let mut backend = backend_by_name(&submitted.view.backend).unwrap();
        let ctx = OperationContext::with_default_budget();
        let mut hook = |_: ExecPoint| Ok(());
        let done = store
            .execute(
                &job_id,
                &grant,
                &mut *backend,
                &ctx,
                "2026-12-21",
                &mut hook,
            )
            .unwrap();
        let expected = Some("provider-aaaaaaaaaaaaaaaa-profile-cccccccccccccccc".to_string());
        assert_eq!(done.receipt.provider_binding, expected);
        assert_eq!(done.handle.provider_binding, expected);
        assert_eq!(done.view.backend, bound);
        verify_receipt(&done.receipt, &done.handle).unwrap();

        // Negative control: the wrong base backend is refused
        // and the active job is not altered.
        let bound_cpu = provider_bound_backend_name(CPU_BACKEND, PAIR_A, PROFILE).unwrap();
        let mut other = intention(bound_cpu);
        other.idempotency_key = "key-2".to_string();
        let second = store.submit(&other, &grant, "2026-12-21").unwrap();
        let mut wrong = backend_by_name(FAKE_BACKEND).unwrap();
        let mut hook2 = |_: ExecPoint| Ok(());
        let err = store
            .execute(
                &second.view.job_id,
                &grant,
                &mut *wrong,
                &ctx,
                "2026-12-21",
                &mut hook2,
            )
            .unwrap_err();
        assert_eq!(err.code, INVALID_ARGUMENT);
        let view = store.status(&second.view.job_id, &grant).unwrap();
        assert_eq!(
            view.state,
            JobState::Accepted,
            "refused execute alters nothing"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// SAI-215: only an owner maintenance grant covers a
    /// managed provider install; a read-only grant (the kind
    /// doctor/recipe/MCP guests hold) is refused before any
    /// maintenance step runs.
    #[test]
    fn sai215_only_owner_maintenance_grant_covers_install() {
        let owner = MaintenanceGrant::owner("local-owner");
        assert!(owner.maintenance);
        owner.require_maintenance().unwrap();

        let read_only = MaintenanceGrant::read_only("guest");
        let err = read_only.require_maintenance().unwrap_err();
        assert_eq!(err.code, PERMISSION_DENIED);
        assert!(err.message.contains("guest"), "{err}");
    }
}
