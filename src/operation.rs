//! Shared per-operation resources: cooperative cancellation and a
//! cumulative work budget (SAI-048).
//!
//! SAI-039 already bounded each input at read time (16 MiB JSON/text at
//! the CLI boundary, the GLB importer's 64 MiB budget) and each single
//! brief's sample count (240 frames × 24 candidates = 5760). This
//! module adds the two things that did not exist: a cooperative
//! cancellation token consulted at long-loop boundaries, and one
//! budget object shared by every part of a single operation, so a
//! multi-part operation (a `note` repair plus its repeated
//! verifications, an MCP `repair` over several candidates) is bounded
//! cumulatively, not just per part.
//!
//! The unit charged is one measured frame: one
//! [`crate::planner::measure_view`]-style sweep unit (a full
//! 576×324 raycast). Loops charge before doing the frame's work, so an
//! abort leaves no partial evaluation behind: callers only publish or
//! certify after the whole operation returns `Ok`, and every
//! publication path already writes through `crate::publish`
//! (temp + hard link), so an aborted operation appears nowhere. A
//! cancelled measure-cache entry is never stored, because the charge
//! precedes the measure; completed frames measured before the abort
//! stay in the cache as complete measures, never as a verdict.
//!
//! Wiring (covered operations): the planner sweep
//! (`plan`/`check`/`inspect` and anything over
//! [`crate::planner::Brief::evaluate_with_layout_ctx`]), the film
//! sweeps behind `film`/`repair`/`check-film` reports, `diagnose`,
//! the guide encode loop, the `note` loop (one context for the repair
//! plus every verification) and the MCP tools that measure.
//! The plain library entry points (`Brief::plan`, `Film::repair`,
//! `guide::run`, …) delegate with an unlimited context so existing
//! SDK behaviour and fingerprints do not change; operations that do
//! not thread a context yet (lab's internal sweep reusing the plain
//! planner API, takes rechecks, modules, package, received, style,
//! blind, assembly, environment, sound and the processing
//! simulations) are declared not covered in the CLI help.
//!
//! **Parent allowance (SAI-146).** One user intent resembles one
//! operation even when a recipe fans it out into many calls,
//! variants and images, so the budget above generalizes from the
//! single samples counter to a shared parent allowance over calls,
//! computed samples, variants, pixels, result bytes and wall-clock
//! time ([`ResourceAllowance`], [`WorkUnits`]). Clones and
//! [`OperationContext::child`] share one budget, so splitting,
//! nesting or concurrent children can never renew it; an
//! [`OperationRegistry`] keys that shared budget by operation
//! identity, so a retry under the same identity resumes against
//! the allowance already consumed instead of receiving a fresh
//! one. Every multi-resource charge is validated whole before any
//! counter moves, so an overflowing charge consumes nothing and
//! the error names the exhausted resource. The deadline is checked
//! at the same bounded checkpoints as cancellation (every `charge`
//! and `check`), and once expired it stays expired. A
//! [`BudgetReservation`] lets a caller refund exactly its own
//! untaken units on abort — idempotently, never touching another
//! child's charges — while work already executed stays charged.
//! This budget is local compute accounting only: it grants no
//! publishing, GPU or provider-spending authority, and the legacy
//! single-counter constructors keep their exact behaviour.
use serde::Serialize;
use std::collections::HashMap;
use std::error::Error;
use std::fmt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Stable code: the operation was cancelled through its token and
/// aborted at a loop boundary, publishing and certifying nothing.
pub const OPERATION_CANCELLED: &str = "operation_cancelled";
/// Stable code: the shared per-operation budget would be exceeded by
/// the next unit of work; the operation aborts before doing it.
pub const OPERATION_BUDGET_EXCEEDED: &str = "operation_budget_exceeded";
/// Stable code: the shared parent allowance's wall-clock deadline
/// expired; the operation aborts at the next bounded checkpoint
/// and every later checkpoint fails the same way.
pub const OPERATION_DEADLINE_EXCEEDED: &str = "operation_deadline_exceeded";

/// Default shared budget of one operation, in measured frames
/// (SAI-048): 120 000 frame-measures. It sits well above the largest
/// covered single operation today (a v1 plan is at most
/// 25 ends × 240 frames = 6000; the `note` loop over a 960-frame film
/// charges its repair plus verifications, still under 60 000) and far
/// below the structural film maximum, so cumulative abuse — repeated
/// verifications over one revision, a repair sweep over many
/// candidates — is named and stopped instead of growing without
/// bound. SAI-039's per-brief 5760 and the film structural maxima
/// still apply first, unchanged.
pub const DEFAULT_OPERATION_BUDGET: u64 = 120_000;

/// Default parent-allowance calls (SAI-146): dispatched tool calls
/// sharing one operation identity.
pub const DEFAULT_PARENT_CALLS: u64 = 4_096;
/// Default parent-allowance variants: candidate evaluations opened
/// from one intent (repair candidates, published ends).
pub const DEFAULT_PARENT_VARIANTS: u64 = 4_096;
/// Default parent-allowance pixels: image area computed locally.
pub const DEFAULT_PARENT_PIXELS: u64 = 1_000_000_000;
/// Default parent-allowance result bytes returned to the caller.
pub const DEFAULT_PARENT_RESULT_BYTES: u64 = 64 * 1024 * 1024;
/// Default parent-allowance wall-clock time, from the moment the
/// shared budget is created.
pub const DEFAULT_PARENT_TIME: Duration = Duration::from_secs(300);
/// Maximum operation identities one [`OperationRegistry`] holds;
/// a new identity beyond it is rejected naming `calls`, never
/// silently renewed, so the registry itself stays bounded.
pub const MAX_OPERATION_IDENTITIES: usize = 256;

/// One accountable resource of the shared parent allowance.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Resource {
    /// Dispatched calls under one operation identity.
    Calls,
    /// Computed samples: the legacy frame-measure unit.
    Samples,
    /// Variants opened from the intent (candidates, ends).
    Variants,
    /// Pixels of locally computed images.
    Pixels,
    /// Bytes of results returned to the caller.
    ResultBytes,
    /// Wall-clock time since the shared budget was created.
    Time,
}

impl Resource {
    /// Stable lowercase name, as it appears in error messages.
    pub fn name(self) -> &'static str {
        match self {
            Resource::Calls => "calls",
            Resource::Samples => "samples",
            Resource::Variants => "variants",
            Resource::Pixels => "pixels",
            Resource::ResultBytes => "result_bytes",
            Resource::Time => "time",
        }
    }
}

/// Limits of one shared parent allowance (SAI-146). `u64::MAX` on a
/// counter means that dimension is uncapped; `time: None` means no
/// wall-clock deadline. The allowance is fixed when the shared
/// budget is created: later registrations under the same identity
/// cannot raise it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ResourceAllowance {
    /// Maximum dispatched calls.
    pub calls: u64,
    /// Maximum computed samples (legacy frame-measures).
    pub samples: u64,
    /// Maximum variants.
    pub variants: u64,
    /// Maximum pixels.
    pub pixels: u64,
    /// Maximum result bytes.
    pub result_bytes: u64,
    /// Wall-clock deadline length from budget creation, if any.
    pub time: Option<Duration>,
}

impl ResourceAllowance {
    /// No dimension capped and no deadline: the legacy unlimited
    /// behaviour.
    pub fn unlimited() -> Self {
        Self {
            calls: u64::MAX,
            samples: u64::MAX,
            variants: u64::MAX,
            pixels: u64::MAX,
            result_bytes: u64::MAX,
            time: None,
        }
    }
    /// The legacy single-counter shape: only samples capped.
    pub fn samples_only(limit: u64) -> Self {
        Self {
            samples: limit,
            ..Self::unlimited()
        }
    }
    /// The finite defaults a composed request shares across calls,
    /// variants and images under one operation identity.
    pub fn parent_default() -> Self {
        Self {
            calls: DEFAULT_PARENT_CALLS,
            samples: DEFAULT_OPERATION_BUDGET,
            variants: DEFAULT_PARENT_VARIANTS,
            pixels: DEFAULT_PARENT_PIXELS,
            result_bytes: DEFAULT_PARENT_RESULT_BYTES,
            time: Some(DEFAULT_PARENT_TIME),
        }
    }
}

/// Units of actual work to charge against the parent allowance in
/// one atomic step. Zero fields charge nothing on that dimension;
/// time is not charged here — it is enforced by the deadline at
/// every checkpoint.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct WorkUnits {
    /// Dispatched calls in this step.
    pub calls: u64,
    /// Computed samples in this step.
    pub samples: u64,
    /// Variants opened in this step.
    pub variants: u64,
    /// Pixels computed in this step.
    pub pixels: u64,
    /// Result bytes returned in this step.
    pub result_bytes: u64,
}

impl WorkUnits {
    /// One dispatched call.
    pub fn call() -> Self {
        Self {
            calls: 1,
            ..Self::default()
        }
    }
    /// `samples` computed samples (the legacy unit).
    pub fn samples(samples: u64) -> Self {
        Self {
            samples,
            ..Self::default()
        }
    }
    /// `variants` variants opened.
    pub fn variants(variants: u64) -> Self {
        Self {
            variants,
            ..Self::default()
        }
    }
    /// `pixels` pixels computed.
    pub fn pixels(pixels: u64) -> Self {
        Self {
            pixels,
            ..Self::default()
        }
    }
    /// `result_bytes` result bytes returned.
    pub fn result_bytes(result_bytes: u64) -> Self {
        Self {
            result_bytes,
            ..Self::default()
        }
    }
}

/// Used and limit of one counter dimension.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ResourceUsage {
    /// Units charged so far.
    pub used: u64,
    /// Units allowed by the allowance.
    pub limit: u64,
}

/// Snapshot of the shared budget: counters agree with the work
/// actually charged, per dimension, plus the time dimension.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BudgetUsage {
    /// Calls charged against the allowance.
    pub calls: ResourceUsage,
    /// Computed samples charged.
    pub samples: ResourceUsage,
    /// Variants charged.
    pub variants: ResourceUsage,
    /// Pixels charged.
    pub pixels: ResourceUsage,
    /// Result bytes charged.
    pub result_bytes: ResourceUsage,
    /// Declared time allowance, if the budget has a deadline.
    pub time_limit: Option<Duration>,
    /// Wall-clock elapsed since the shared budget was created.
    pub elapsed: Duration,
    /// Whether the deadline has already expired.
    pub deadline_exceeded: bool,
}

/// Operation abort with stable code, with the same serialized shape
/// as the other module errors: `{"error": {"code", "message"}}`.
/// It never accompanies a result: whoever receives it has no
/// evaluation, report or patch from the aborted operation.
#[derive(Debug, Clone)]
pub struct OperationError {
    /// Stable code ([`OPERATION_CANCELLED`],
    /// [`OPERATION_BUDGET_EXCEEDED`] or
    /// [`OPERATION_DEADLINE_EXCEEDED`]).
    pub code: &'static str,
    /// Explanation for the person reading the error; it names the
    /// exhausted resource.
    pub message: String,
    /// Exhausted resource when the abort is a budget or deadline
    /// rejection; `None` for a plain cancellation.
    pub resource: Option<Resource>,
}

impl OperationError {
    fn cancelled() -> Self {
        Self {
            code: OPERATION_CANCELLED,
            message: "the operation was cancelled; no result is published or certified".to_string(),
            resource: None,
        }
    }
    fn over_budget(requested: u64, used: u64, limit: u64) -> Self {
        Self {
            code: OPERATION_BUDGET_EXCEEDED,
            message: format!(
                "the operation requires {requested} more frame-measures \
                 ({used} already charged) and the shared budget is {limit}"
            ),
            resource: Some(Resource::Samples),
        }
    }
    fn over_resource(resource: Resource, requested: u64, used: u64, limit: u64) -> Self {
        if resource == Resource::Samples {
            return Self::over_budget(requested, used, limit);
        }
        Self {
            code: OPERATION_BUDGET_EXCEEDED,
            message: format!(
                "the operation requires {requested} more {} \
                 ({used} already charged) and the shared budget is {limit} {}",
                resource.name(),
                resource.name()
            ),
            resource: Some(resource),
        }
    }
    fn deadline_exceeded(limit: Duration) -> Self {
        Self {
            code: OPERATION_DEADLINE_EXCEEDED,
            message: format!(
                "the time allowance of {} ms has expired; \
                 no result is published or certified",
                limit.as_millis()
            ),
            resource: Some(Resource::Time),
        }
    }
    fn empty_identity() -> Self {
        Self {
            code: OPERATION_BUDGET_EXCEEDED,
            message: "the operation identity must be non-empty".to_string(),
            resource: Some(Resource::Calls),
        }
    }
    fn identity_slots_exhausted(used: usize, max: usize) -> Self {
        Self {
            code: OPERATION_BUDGET_EXCEEDED,
            message: format!(
                "the operation requires 1 more calls slot \
                 ({used} already charged) and the shared budget is {max} calls slots"
            ),
            resource: Some(Resource::Calls),
        }
    }
}

impl fmt::Display for OperationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}
impl Error for OperationError {}
impl Serialize for OperationError {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        #[derive(Serialize)]
        struct Body<'a> {
            error: Detail<'a>,
        }
        #[derive(Serialize)]
        struct Detail<'a> {
            code: &'a str,
            message: &'a str,
        }
        Body {
            error: Detail {
                code: self.code,
                message: &self.message,
            },
        }
        .serialize(serializer)
    }
}

/// Cooperative cancellation flag, cheap to clone and share: the owner
/// cancels once and every charged loop boundary observes it. This is
/// the seam embedders and tests drive; no signal handler is wired in
/// the CLI (that would need a new crate or unsafe FFI — see the CLI
/// help), so a killed process publishes nothing simply because
/// publication only follows a completed computation. The jobs
/// worker (SAI-221) is one such owner: while a claimed render
/// runs, its watcher cancels this token when an authorized
/// ledger cancellation supersedes the claim, so the backend
/// aborts at its next charged boundary without the shared
/// budget being refunded or renewed.
#[derive(Clone, Debug, Default)]
pub struct CancellationToken(Arc<AtomicBool>);

impl CancellationToken {
    /// A token nobody has cancelled.
    pub fn new() -> Self {
        Self(Arc::new(AtomicBool::new(false)))
    }
    /// Whether cancellation was requested through any clone.
    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }
    /// Requests cancellation: the next checked boundary aborts.
    pub fn cancel(&self) {
        self.0.store(true, Ordering::SeqCst);
    }
    /// Aborts with [`OPERATION_CANCELLED`] if cancelled.
    pub fn check(&self) -> Result<(), OperationError> {
        if self.is_cancelled() {
            Err(OperationError::cancelled())
        } else {
            Ok(())
        }
    }
}

/// Counters of every chargeable dimension, moved only under the
/// budget mutex so a multi-resource charge validates whole.
#[derive(Debug, Default, Clone, Copy)]
struct Counters {
    calls: u64,
    samples: u64,
    variants: u64,
    pixels: u64,
    result_bytes: u64,
}

impl Counters {
    fn get(&self, resource: Resource) -> u64 {
        match resource {
            Resource::Calls => self.calls,
            Resource::Samples => self.samples,
            Resource::Variants => self.variants,
            Resource::Pixels => self.pixels,
            Resource::ResultBytes => self.result_bytes,
            Resource::Time => 0,
        }
    }
    fn amount(&self, resource: Resource, units: &WorkUnits) -> u64 {
        match resource {
            Resource::Calls => units.calls,
            Resource::Samples => units.samples,
            Resource::Variants => units.variants,
            Resource::Pixels => units.pixels,
            Resource::ResultBytes => units.result_bytes,
            Resource::Time => 0,
        }
    }
    fn limit(allowance: &ResourceAllowance, resource: Resource) -> u64 {
        match resource {
            Resource::Calls => allowance.calls,
            Resource::Samples => allowance.samples,
            Resource::Variants => allowance.variants,
            Resource::Pixels => allowance.pixels,
            Resource::ResultBytes => allowance.result_bytes,
            Resource::Time => u64::MAX,
        }
    }
    fn add(&mut self, units: &WorkUnits) {
        self.calls += units.calls;
        self.samples += units.samples;
        self.variants += units.variants;
        self.pixels += units.pixels;
        self.result_bytes += units.result_bytes;
    }
    fn subtract(&mut self, units: &WorkUnits) {
        self.calls = self.calls.saturating_sub(units.calls);
        self.samples = self.samples.saturating_sub(units.samples);
        self.variants = self.variants.saturating_sub(units.variants);
        self.pixels = self.pixels.saturating_sub(units.pixels);
        self.result_bytes = self.result_bytes.saturating_sub(units.result_bytes);
    }
}

/// Cumulative counters charged to one operation identity. Clones
/// of the owning [`OperationContext`] share the same budget, so
/// parts, children and concurrent callers draw on one allowance.
#[derive(Debug)]
pub struct OperationBudget {
    allowance: ResourceAllowance,
    used: Mutex<Counters>,
    created: Instant,
    deadline: Option<Instant>,
}

impl OperationBudget {
    /// A budget of `limit` frame-measures for a whole operation
    /// (legacy single-counter shape, unchanged).
    pub fn new(limit: u64) -> Self {
        Self::with_allowance(ResourceAllowance::samples_only(limit))
    }
    /// A shared budget under a full parent allowance (SAI-146).
    pub fn with_allowance(allowance: ResourceAllowance) -> Self {
        let created = Instant::now();
        let deadline = allowance.time.and_then(|span| created.checked_add(span));
        Self {
            allowance,
            used: Mutex::new(Counters::default()),
            created,
            deadline,
        }
    }
    /// The allowance this budget was created with; it never changes.
    pub fn allowance(&self) -> ResourceAllowance {
        self.allowance
    }
    /// Total frame-measures this budget allows (legacy accessor).
    pub fn limit(&self) -> u64 {
        self.allowance.samples
    }
    /// Frame-measures charged so far (legacy accessor).
    pub fn used(&self) -> u64 {
        self.used.lock().unwrap_or_else(|e| e.into_inner()).samples
    }
    /// Whether the wall-clock deadline has expired.
    pub fn deadline_exceeded(&self) -> bool {
        self.deadline.is_some_and(|d| Instant::now() >= d)
    }
    /// Aborts with [`OPERATION_DEADLINE_EXCEEDED`] once the deadline
    /// has passed; before it, a no-op. Repeated calls keep failing
    /// the same way: expiry is terminal.
    pub fn check_deadline(&self) -> Result<(), OperationError> {
        if self.deadline_exceeded() {
            Err(OperationError::deadline_exceeded(
                self.allowance.time.unwrap_or_default(),
            ))
        } else {
            Ok(())
        }
    }
    /// Snapshot of every counter against its limit.
    pub fn usage(&self) -> BudgetUsage {
        let used = *self.used.lock().unwrap_or_else(|e| e.into_inner());
        let a = &self.allowance;
        BudgetUsage {
            calls: ResourceUsage {
                used: used.calls,
                limit: a.calls,
            },
            samples: ResourceUsage {
                used: used.samples,
                limit: a.samples,
            },
            variants: ResourceUsage {
                used: used.variants,
                limit: a.variants,
            },
            pixels: ResourceUsage {
                used: used.pixels,
                limit: a.pixels,
            },
            result_bytes: ResourceUsage {
                used: used.result_bytes,
                limit: a.result_bytes,
            },
            time_limit: a.time,
            elapsed: self.created.elapsed(),
            deadline_exceeded: self.deadline_exceeded(),
        }
    }
    /// Charges `units` (legacy samples-only entry point), or
    /// rejects with [`OPERATION_BUDGET_EXCEEDED`] without charging
    /// anything when they would exceed the limit. A rejected charge
    /// leaves `used` untouched, so the excess is charged by exactly
    /// this call.
    pub fn charge(&self, units: u64) -> Result<(), OperationError> {
        self.charge_work(WorkUnits::samples(units))
    }
    /// Charges every dimension of `units` atomically: the deadline
    /// is consulted first, then each dimension is validated, and
    /// only when all fit does any counter move. On overflow the
    /// error names the first exhausted resource and nothing is
    /// charged, so a rejected expansion never spends allowance.
    pub fn charge_work(&self, units: WorkUnits) -> Result<(), OperationError> {
        self.check_deadline()?;
        let mut used = self.used.lock().unwrap_or_else(|e| e.into_inner());
        for resource in [
            Resource::Calls,
            Resource::Samples,
            Resource::Variants,
            Resource::Pixels,
            Resource::ResultBytes,
        ] {
            let requested = used.amount(resource, &units);
            let already = used.get(resource);
            let limit = Counters::limit(&self.allowance, resource);
            match already.checked_add(requested) {
                Some(total) if total <= limit => {}
                _ => {
                    return Err(OperationError::over_resource(
                        resource, requested, already, limit,
                    ));
                }
            }
        }
        used.add(&units);
        Ok(())
    }
    /// Refunds exactly `units` (the release path of a
    /// [`BudgetReservation`]); counters never go below zero.
    fn release(&self, units: WorkUnits) {
        let mut used = self.used.lock().unwrap_or_else(|e| e.into_inner());
        used.subtract(&units);
    }
}

/// Units charged ahead of a chunk of work ([`OperationContext::reserve`]).
/// Dropping the reservation keeps the charge — the work happened.
/// [`BudgetReservation::release`] refunds exactly these units when
/// the chunk is aborted before doing them; it is idempotent, so a
/// repeated terminal signal cannot refund twice and renew the
/// allowance, and it touches no other child's charges.
#[derive(Debug)]
pub struct BudgetReservation {
    budget: Arc<OperationBudget>,
    units: WorkUnits,
    released: AtomicBool,
}

impl BudgetReservation {
    /// Units this reservation charged.
    pub fn units(&self) -> WorkUnits {
        self.units
    }
    /// Whether [`BudgetReservation::release`] already ran.
    pub fn is_released(&self) -> bool {
        self.released.load(Ordering::SeqCst)
    }
    /// Refunds this reservation's units exactly once. Later calls
    /// are no-ops: releasing an unrelated or already-released
    /// reservation can never create allowance.
    pub fn release(&self) {
        if !self.released.swap(true, Ordering::SeqCst) {
            self.budget.release(self.units);
        }
    }
}

/// Shared budgets keyed by operation identity (SAI-146). One user
/// intent fanned out over many calls registers once; every later
/// call or retry under the same identity draws on the same budget
/// (with a fresh cancellation token per attempt), so splitting or
/// retrying never renews the parent allowance, while a different
/// identity gets its own. The first registration fixes the
/// allowance; later ones under the same identity are ignored.
#[derive(Debug, Default)]
pub struct OperationRegistry {
    budgets: Mutex<HashMap<String, Arc<OperationBudget>>>,
}

impl OperationRegistry {
    /// An empty registry.
    pub fn new() -> Self {
        Self::default()
    }
    /// Number of registered identities.
    pub fn len(&self) -> usize {
        self.budgets.lock().unwrap_or_else(|e| e.into_inner()).len()
    }
    /// Whether no identity is registered.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
    /// The shared budget of `identity`, creating it under
    /// `allowance` on first use. Rejects an empty identity and a
    /// new identity beyond [`MAX_OPERATION_IDENTITIES`], naming
    /// `calls`; an existing identity always returns its budget.
    pub fn budget_for(
        &self,
        identity: &str,
        allowance: ResourceAllowance,
    ) -> Result<Arc<OperationBudget>, OperationError> {
        if identity.is_empty() {
            return Err(OperationError::empty_identity());
        }
        let mut budgets = self.budgets.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(existing) = budgets.get(identity) {
            return Ok(existing.clone());
        }
        if budgets.len() >= MAX_OPERATION_IDENTITIES {
            return Err(OperationError::identity_slots_exhausted(
                budgets.len(),
                MAX_OPERATION_IDENTITIES,
            ));
        }
        let budget = Arc::new(OperationBudget::with_allowance(allowance));
        budgets.insert(identity.to_string(), budget.clone());
        Ok(budget)
    }
    /// Registers an existing budget under `identity` (for example
    /// one built by a caller that already charged work), replacing
    /// any previous registration.
    pub fn register(&self, identity: &str, budget: Arc<OperationBudget>) {
        self.budgets
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(identity.to_string(), budget);
    }
    /// Forgets `identity`, ending its allowance; a later call under
    /// the same identity starts a fresh budget. Returns whether an
    /// identity was registered.
    pub fn forget(&self, identity: &str) -> bool {
        self.budgets
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(identity)
            .is_some()
    }
}

/// One operation's resources: a cancellation token plus the shared
/// budget. Threaded by reference or clone through every part of the
/// operation (repair, its verifications, a whole MCP call), so the
/// budget accumulates across parts while each part still returns a
/// value only when complete.
#[derive(Clone, Debug)]
pub struct OperationContext {
    token: CancellationToken,
    budget: Arc<OperationBudget>,
}

impl OperationContext {
    /// Fresh token and a budget of `limit` frame-measures.
    pub fn new(limit: u64) -> Self {
        Self {
            token: CancellationToken::new(),
            budget: Arc::new(OperationBudget::new(limit)),
        }
    }
    /// Fresh token and [`DEFAULT_OPERATION_BUDGET`].
    pub fn with_default_budget() -> Self {
        Self::new(DEFAULT_OPERATION_BUDGET)
    }
    /// The plain library entry points' context: fresh token nobody
    /// holds a clone of, and no finite limit. Delegates over this
    /// context can `expect` success because nothing can cancel or
    /// exhaust it; covered callers pass a finite budget instead.
    pub fn unlimited() -> Self {
        Self::new(u64::MAX)
    }
    /// Shares `token` (so an outer owner can cancel mid-operation)
    /// with a fresh budget of `limit` frame-measures.
    pub fn with_token(token: CancellationToken, limit: u64) -> Self {
        Self {
            token,
            budget: Arc::new(OperationBudget::new(limit)),
        }
    }
    /// Fresh token and a shared budget under a full parent
    /// allowance (SAI-146).
    pub fn with_allowance(allowance: ResourceAllowance) -> Self {
        Self {
            token: CancellationToken::new(),
            budget: Arc::new(OperationBudget::with_allowance(allowance)),
        }
    }
    /// Shares `token` with a fresh budget under `allowance`.
    pub fn with_token_and_allowance(
        token: CancellationToken,
        allowance: ResourceAllowance,
    ) -> Self {
        Self {
            token,
            budget: Arc::new(OperationBudget::with_allowance(allowance)),
        }
    }
    /// Shares `budget` — the parent allowance already consumed by
    /// earlier calls under the same operation identity — with the
    /// given per-attempt `token`. A retry passes a fresh token;
    /// the counters (and deadline) are the parent's, never renewed.
    pub fn with_shared_budget(token: CancellationToken, budget: Arc<OperationBudget>) -> Self {
        Self { token, budget }
    }
    /// A nested child of this context: same token, same shared
    /// budget. Nesting opens no allowance of its own, so a child
    /// that asks for more room still draws on the parent's counters.
    pub fn child(&self) -> Self {
        self.clone()
    }
    /// The shared budget handle, for registering this operation's
    /// identity in an [`OperationRegistry`] or handing the same
    /// parent allowance to a later attempt.
    pub fn shared_budget(&self) -> Arc<OperationBudget> {
        self.budget.clone()
    }
    /// The cancellation token of this operation.
    pub fn token(&self) -> &CancellationToken {
        &self.token
    }
    /// Frame-measures charged so far across every part.
    pub fn used(&self) -> u64 {
        self.budget.used()
    }
    /// Total frame-measures this operation's budget allows.
    pub fn limit(&self) -> u64 {
        self.budget.limit()
    }
    /// The parent allowance this context's shared budget was
    /// created with.
    pub fn allowance(&self) -> ResourceAllowance {
        self.budget.allowance()
    }
    /// Snapshot of the shared counters against the allowance.
    pub fn usage(&self) -> BudgetUsage {
        self.budget.usage()
    }
    /// Aborts with [`OPERATION_CANCELLED`] if cancelled, then with
    /// [`OPERATION_DEADLINE_EXCEEDED`] if the deadline passed,
    /// without charging. Loops that do no measurable unit between
    /// charges consult this directly; cancellation or expiry
    /// arriving between charges stops the work at this next
    /// bounded checkpoint and publishes nothing.
    pub fn check(&self) -> Result<(), OperationError> {
        self.token.check()?;
        self.budget.check_deadline()
    }
    /// Consults cancellation first, then charges `units` to the
    /// shared budget. Long loops call this once per unit of work,
    /// before doing it, so an abort never leaves the aborted unit
    /// half-done behind a published result.
    pub fn charge(&self, units: u64) -> Result<(), OperationError> {
        self.token.check()?;
        self.budget.charge(units)
    }
    /// Consults cancellation and the deadline, then charges every
    /// dimension of `units` atomically to the shared parent
    /// allowance. Callers charge the planned expansion (calls,
    /// variants, pixels) before doing it, so overflow is rejected
    /// before the expensive work starts and charges nothing.
    pub fn charge_work(&self, units: WorkUnits) -> Result<(), OperationError> {
        self.token.check()?;
        self.budget.charge_work(units)
    }
    /// Like [`OperationContext::charge_work`], but returns the
    /// reservation so an aborted chunk can refund exactly its own
    /// untaken units via [`BudgetReservation::release`]. Work
    /// already executed stays charged.
    pub fn reserve(&self, units: WorkUnits) -> Result<BudgetReservation, OperationError> {
        self.token.check()?;
        self.budget.charge_work(units)?;
        Ok(BudgetReservation {
            budget: self.budget.clone(),
            units,
            released: AtomicBool::new(false),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn code_of(err: OperationError) -> &'static str {
        err.code
    }

    /// Budget boundary: exactly at the limit charges, one more is
    /// rejected with the stable code and charges nothing.
    #[test]
    fn budget_at_limit_charges_and_over_is_rejected_without_charging() {
        let budget = OperationBudget::new(3);
        budget.charge(2).unwrap();
        budget.charge(1).unwrap();
        assert_eq!(budget.used(), 3);
        let err = budget.charge(1).unwrap_err();
        assert_eq!(code_of(err.clone()), OPERATION_BUDGET_EXCEEDED);
        assert_eq!(budget.used(), 3, "a rejected charge consumes nothing");
        assert!(err.message.contains('3'), "{err}");
        let _ = err;
    }

    /// Cancellation: a fresh token passes, a cancelled clone aborts
    /// every later boundary with the stable code, ahead of budget.
    #[test]
    fn cancelled_token_aborts_before_charging() {
        let ctx = OperationContext::new(10);
        ctx.charge(1).unwrap();
        let shared = ctx.token().clone();
        shared.cancel();
        assert!(ctx.token().is_cancelled());
        let err = ctx.charge(1).unwrap_err();
        assert_eq!(code_of(err), OPERATION_CANCELLED);
        assert_eq!(ctx.used(), 1, "cancellation charges nothing");
        assert_eq!(code_of(ctx.check().unwrap_err()), OPERATION_CANCELLED);
    }

    /// Multi-part operation: clones of one context share one budget,
    /// so parts that each fit alone exceed together — the second
    /// part is rejected with the budget code, having charged its
    /// fitting prefix only.
    #[test]
    fn shared_budget_accumulates_across_parts() {
        let ctx = OperationContext::new(10);
        let part_a = ctx.clone();
        let part_b = ctx.clone();
        part_a.charge(6).unwrap();
        part_b.charge(4).unwrap();
        assert_eq!(ctx.used(), 10);
        let err = part_b.charge(1).unwrap_err();
        assert_eq!(code_of(err), OPERATION_BUDGET_EXCEEDED);
        assert_eq!(ctx.used(), 10);
        assert_eq!(ctx.limit(), 10);
    }

    /// The error serializes with the module shape
    /// `{"error": {"code", "message"}}` the CLI already emits.
    #[test]
    fn operation_error_serializes_with_stable_code() {
        let err = OperationError::cancelled();
        let value = serde_json::to_value(&err).unwrap();
        assert_eq!(value["error"]["code"], OPERATION_CANCELLED);
        assert!(value["error"]["message"].is_string());
        assert_ne!(OPERATION_CANCELLED, OPERATION_BUDGET_EXCEEDED);
    }

    /// SAI-146 AC1/AC3: one parent allowance caps every resource at
    /// its exact boundary, a multi-resource overflow charges
    /// nothing, and the error names the exhausted resource.
    #[test]
    fn parent_allowance_caps_each_resource_and_charges_atomically() {
        let ctx = OperationContext::with_allowance(ResourceAllowance {
            calls: 2,
            samples: 3,
            variants: 2,
            pixels: 10,
            result_bytes: 5,
            time: None,
        });
        ctx.charge_work(WorkUnits {
            calls: 1,
            samples: 2,
            variants: 1,
            pixels: 6,
            result_bytes: 3,
        })
        .unwrap();
        // One atomic step to the exact limit on every dimension.
        ctx.charge_work(WorkUnits {
            calls: 1,
            samples: 1,
            variants: 1,
            pixels: 4,
            result_bytes: 2,
        })
        .unwrap();
        let usage = ctx.usage();
        assert_eq!(usage.calls.used, 2);
        assert_eq!(usage.samples.used, 3);
        assert_eq!(usage.variants.used, 2);
        assert_eq!(usage.pixels.used, 10);
        assert_eq!(usage.result_bytes.used, 5);
        for (units, resource) in [
            (WorkUnits::call(), Resource::Calls),
            (WorkUnits::samples(1), Resource::Samples),
            (WorkUnits::variants(1), Resource::Variants),
            (WorkUnits::pixels(1), Resource::Pixels),
            (WorkUnits::result_bytes(1), Resource::ResultBytes),
        ] {
            let err = ctx.charge_work(units).unwrap_err();
            assert_eq!(err.code, OPERATION_BUDGET_EXCEEDED, "{err}");
            assert_eq!(err.resource, Some(resource), "{err}");
            // The legacy samples message says "frame-measures";
            // every other resource is named by its stable name.
            let needle = if resource == Resource::Samples {
                "frame-measures"
            } else {
                resource.name()
            };
            assert!(err.message.contains(needle), "{err}");
        }
        let after = ctx.usage();
        assert_eq!(
            (
                after.calls.used,
                after.samples.used,
                after.variants.used,
                after.pixels.used,
                after.result_bytes.used
            ),
            (
                usage.calls.used,
                usage.samples.used,
                usage.variants.used,
                usage.pixels.used,
                usage.result_bytes.used
            ),
            "rejected charges consume nothing"
        );
        // A mixed step that overflows on pixels must not spend its
        // calls either: validation is whole, before any counter moves.
        let fresh = OperationContext::with_allowance(ResourceAllowance {
            pixels: 4,
            ..ResourceAllowance::unlimited()
        });
        let err = fresh
            .charge_work(WorkUnits {
                calls: 1,
                pixels: 5,
                ..WorkUnits::default()
            })
            .unwrap_err();
        assert_eq!(err.resource, Some(Resource::Pixels), "{err}");
        assert_eq!(fresh.usage().calls.used, 0);
        assert_eq!(fresh.usage().pixels.used, 0);
    }

    /// SAI-146 AC1/AC3: concurrent children draw on one allowance;
    /// exactly the limit succeeds in total, however they interleave.
    #[test]
    fn competing_children_never_exceed_the_parent_allowance() {
        use std::sync::atomic::AtomicUsize;
        let ctx = OperationContext::new(100);
        let successes = AtomicUsize::new(0);
        std::thread::scope(|scope| {
            for _ in 0..8 {
                let child = ctx.child();
                let successes = &successes;
                scope.spawn(move || {
                    loop {
                        match child.charge(1) {
                            Ok(()) => {
                                successes.fetch_add(1, Ordering::SeqCst);
                            }
                            Err(err) => {
                                assert_eq!(err.code, OPERATION_BUDGET_EXCEEDED);
                                break;
                            }
                        }
                    }
                });
            }
        });
        assert_eq!(successes.load(Ordering::SeqCst), 100);
        assert_eq!(ctx.used(), 100);
    }

    /// SAI-146 AC1: splitting over calls and retrying under the
    /// same operation identity never renews the allowance; a
    /// different identity is independent; the registry stays bounded.
    #[test]
    fn registry_identity_shares_consumed_allowance_without_renewal() {
        let registry = OperationRegistry::new();
        let allowance = ResourceAllowance::samples_only(5);
        let first = registry.budget_for("intent-1", allowance).unwrap();
        let attempt = OperationContext::with_shared_budget(CancellationToken::new(), first.clone());
        attempt.charge(4).unwrap();
        // A later registration under the same identity, even with a
        // larger allowance, returns the same budget unchanged.
        let again = registry
            .budget_for("intent-1", ResourceAllowance::unlimited())
            .unwrap();
        assert!(Arc::ptr_eq(&first, &again));
        assert_eq!(again.allowance().samples, 5);
        // Nested child and fresh-token retry draw on what remains.
        let retry = OperationContext::with_shared_budget(CancellationToken::new(), again.clone());
        retry.child().charge(1).unwrap();
        let err = retry.charge(1).unwrap_err();
        assert_eq!(err.code, OPERATION_BUDGET_EXCEEDED);
        assert_eq!(retry.used(), 5);
        // Another identity has its own full allowance.
        let other_budget = registry.budget_for("intent-2", allowance).unwrap();
        let other = OperationContext::with_shared_budget(CancellationToken::new(), other_budget);
        other.charge(5).unwrap();
        // Empty identities and registry overflow are rejected,
        // naming calls, never silently renewed.
        let err = registry.budget_for("", allowance).unwrap_err();
        assert_eq!(err.resource, Some(Resource::Calls), "{err}");
        let full = OperationRegistry::new();
        for i in 0..MAX_OPERATION_IDENTITIES {
            full.budget_for(&format!("id-{i}"), allowance).unwrap();
        }
        let err = full.budget_for("one-too-many", allowance).unwrap_err();
        assert_eq!(err.code, OPERATION_BUDGET_EXCEEDED);
        assert_eq!(err.resource, Some(Resource::Calls), "{err}");
    }

    /// SAI-146 AC2/AC3: the deadline propagates at the next
    /// checkpoint, names `time`, and stays expired on repeated
    /// terminal signals without charging further work.
    #[test]
    fn deadline_expires_terminally_and_charges_nothing_further() {
        let ctx = OperationContext::with_allowance(ResourceAllowance {
            time: Some(Duration::from_millis(50)),
            ..ResourceAllowance::unlimited()
        });
        ctx.charge_work(WorkUnits::call()).unwrap();
        std::thread::sleep(Duration::from_millis(70));
        for _ in 0..2 {
            let err = ctx.check().unwrap_err();
            assert_eq!(err.code, OPERATION_DEADLINE_EXCEEDED, "{err}");
            assert_eq!(err.resource, Some(Resource::Time), "{err}");
            assert!(err.message.contains("time"), "{err}");
        }
        let err = ctx.charge_work(WorkUnits::samples(1)).unwrap_err();
        assert_eq!(err.code, OPERATION_DEADLINE_EXCEEDED, "{err}");
        assert_eq!(ctx.usage().samples.used, 0);
        assert!(ctx.usage().deadline_exceeded);
    }

    /// SAI-146 AC2/AC3: releasing a reservation refunds exactly its
    /// own units, exactly once; a repeated release renews nothing;
    /// a dropped reservation keeps its charge as executed work.
    #[test]
    fn reservation_release_is_idempotent_and_keeps_other_children() {
        let ctx = OperationContext::new(10);
        let aborted = ctx
            .reserve(WorkUnits {
                samples: 3,
                pixels: 10,
                ..WorkUnits::default()
            })
            .unwrap();
        let executed = ctx.reserve(WorkUnits::samples(4)).unwrap();
        aborted.release();
        assert!(aborted.is_released());
        assert_eq!(ctx.usage().samples.used, 4, "only the other child remains");
        assert_eq!(ctx.usage().pixels.used, 0);
        aborted.release();
        assert_eq!(ctx.usage().samples.used, 4, "no double refund");
        drop(executed);
        assert_eq!(ctx.usage().samples.used, 4, "executed work stays charged");
        // Repeated cancellation is one terminal signal, not a reset.
        let token = ctx.token().clone();
        token.cancel();
        token.cancel();
        let err = ctx.charge(1).unwrap_err();
        assert_eq!(err.code, OPERATION_CANCELLED);
        assert_eq!(err.resource, None);
    }

    /// SAI-146 first check (AC1–AC3): a bounded sweep split into
    /// chunks under one operation identity is cancelled halfway
    /// through a chunk — no complete result, counters equal the
    /// executed units — and the retry under the same identity
    /// resumes the remaining units without renewing the allowance
    /// or repeating executed work.
    #[test]
    fn interrupted_chunked_sweep_retries_same_identity_without_renewal() {
        let registry = OperationRegistry::new();
        let allowance = ResourceAllowance::samples_only(12);
        let budget = registry.budget_for("sweep-1", allowance).unwrap();
        let token = CancellationToken::new();
        let mut executed: Vec<u64> = Vec::new();
        let attempt = |ctx: &OperationContext, from: u64, executed: &mut Vec<u64>| {
            for unit in from..12 {
                ctx.charge(1)?;
                executed.push(unit);
                if unit == 5 {
                    ctx.token().cancel();
                }
            }
            Ok::<(), OperationError>(())
        };
        let first = OperationContext::with_shared_budget(token.clone(), budget.clone());
        let err = attempt(&first, 0, &mut executed).unwrap_err();
        assert_eq!(err.code, OPERATION_CANCELLED, "{err}");
        assert_eq!(executed, vec![0, 1, 2, 3, 4, 5]);
        assert_eq!(first.used(), 6, "counters agree with executed work");
        // Retrying under the same cancelled attempt token still
        // aborts before doing or charging anything.
        let same_attempt = OperationContext::with_shared_budget(token.clone(), budget.clone());
        assert_eq!(
            same_attempt.charge(1).unwrap_err().code,
            OPERATION_CANCELLED
        );
        assert_eq!(first.used(), 6);
        // A fresh attempt token under the same identity resumes
        // where the executed work stopped, against the same
        // allowance: the remaining six units fit exactly.
        let retry_budget = registry
            .budget_for("sweep-1", ResourceAllowance::unlimited())
            .unwrap();
        assert!(Arc::ptr_eq(&budget, &retry_budget));
        let retry = OperationContext::with_shared_budget(CancellationToken::new(), retry_budget);
        attempt(&retry, executed.len() as u64, &mut executed).unwrap();
        assert_eq!(executed, (0..12).collect::<Vec<_>>());
        assert_eq!(retry.used(), 12);
        let err = retry.charge(1).unwrap_err();
        assert_eq!(err.code, OPERATION_BUDGET_EXCEEDED, "{err}");
        assert_eq!(err.resource, Some(Resource::Samples), "{err}");
    }
}
