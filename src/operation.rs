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
use serde::Serialize;
use std::error::Error;
use std::fmt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

/// Stable code: the operation was cancelled through its token and
/// aborted at a loop boundary, publishing and certifying nothing.
pub const OPERATION_CANCELLED: &str = "operation_cancelled";
/// Stable code: the shared per-operation budget would be exceeded by
/// the next unit of work; the operation aborts before doing it.
pub const OPERATION_BUDGET_EXCEEDED: &str = "operation_budget_exceeded";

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

/// Operation abort with stable code, with the same serialized shape
/// as the other module errors: `{"error": {"code", "message"}}`.
/// It never accompanies a result: whoever receives it has no
/// evaluation, report or patch from the aborted operation.
#[derive(Debug, Clone)]
pub struct OperationError {
    /// Stable code ([`OPERATION_CANCELLED`] or [`OPERATION_BUDGET_EXCEEDED`]).
    pub code: &'static str,
    /// Explanation for the person reading the error.
    pub message: String,
}

impl OperationError {
    fn cancelled() -> Self {
        Self {
            code: OPERATION_CANCELLED,
            message: "the operation was cancelled; no result is published or certified".to_string(),
        }
    }
    fn over_budget(requested: u64, used: u64, limit: u64) -> Self {
        Self {
            code: OPERATION_BUDGET_EXCEEDED,
            message: format!(
                "the operation requires {requested} more frame-measures \
                 ({used} already charged) and the shared budget is {limit}"
            ),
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
/// publication only follows a completed computation.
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

/// Cumulative counter of measured frames charged to one operation.
/// Clones of the owning [`OperationContext`] share the same counter.
#[derive(Debug)]
pub struct OperationBudget {
    limit: u64,
    used: Mutex<u64>,
}

impl OperationBudget {
    /// A budget of `limit` frame-measures for a whole operation.
    pub fn new(limit: u64) -> Self {
        Self {
            limit,
            used: Mutex::new(0),
        }
    }
    /// Total frame-measures this budget allows.
    pub fn limit(&self) -> u64 {
        self.limit
    }
    /// Frame-measures charged so far.
    pub fn used(&self) -> u64 {
        *self.used.lock().unwrap_or_else(|e| e.into_inner())
    }
    /// Charges `units`, or rejects with
    /// [`OPERATION_BUDGET_EXCEEDED`] without charging anything when
    /// they would exceed the limit. A rejected charge leaves `used`
    /// untouched, so the excess is charged by exactly this call.
    pub fn charge(&self, units: u64) -> Result<(), OperationError> {
        let mut used = self.used.lock().unwrap_or_else(|e| e.into_inner());
        match used.checked_add(units) {
            Some(total) if total <= self.limit => {
                *used = total;
                Ok(())
            }
            _ => Err(OperationError::over_budget(units, *used, self.limit)),
        }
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
    /// Aborts with [`OPERATION_CANCELLED`] if cancelled, without
    /// charging. Loops that do no measurable unit between charges
    /// consult this directly.
    pub fn check(&self) -> Result<(), OperationError> {
        self.token.check()
    }
    /// Consults cancellation first, then charges `units` to the
    /// shared budget. Long loops call this once per unit of work,
    /// before doing it, so an abort never leaves the aborted unit
    /// half-done behind a published result.
    pub fn charge(&self, units: u64) -> Result<(), OperationError> {
        self.token.check()?;
        self.budget.charge(units)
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
}
