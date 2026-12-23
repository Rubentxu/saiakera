// Isolated Code Mode wire types (SAI-158): the guest↔broker
// envelope and the compact views crossing it. These mirror the
// host-written guest shim (`saiakera::codemode::guest_shim_ts`)
// and the broker's compact compare result; Rust remains the
// only authority for measurement, quota and verdicts. Guest
// results are proposals — `provenance` is always
// `guest_authored_unmeasured` until the host records them.

/** Wire schema version of the guest↔broker envelope. */
export const CODEMODE_ENVELOPE_VERSION = 1;

/** Schema identifier of one compact broker compare result. */
export const CODEMODE_COMPARE_SCHEMA = "saiakera.codemode-compare.v1";

/** Schema identifier of one compact broker overlay result (SAI-180). */
export const CODEMODE_OVERLAY_SCHEMA = "saiakera.codemode-overlay.v1";

/** Schema identifier of one compact broker inspect result. */
export const CODEMODE_INSPECT_SCHEMA = "saiakera.codemode-inspect.v1";

/** Opaque evidence-reference prefix minted for overlay facts. */
export const OVERLAY_DETAIL_PREFIX = "sai-overlay-detail/v1:";

/** One versioned guest→broker message. */
export interface CodeModeEnvelope<A = unknown> {
  readonly v: typeof CODEMODE_ENVELOPE_VERSION;
  readonly seq: number;
  readonly nonce: string;
  readonly fn: string;
  readonly revision: string;
  readonly args: A;
}

/** One compare candidate as data (broker mints ids). */
export interface CodeModeCandidateInput {
  readonly yaw_deg: number;
  readonly height_m: number;
}

/** `compare` arguments; `images` admits only literal 0. */
export interface CodeModeCompareArgs {
  readonly candidates: readonly CodeModeCandidateInput[];
  readonly goals: readonly string[];
  readonly limit: number;
  readonly images: 0;
}

/** Compact measured tuple crossing to the guest (no pixels). */
export interface CodeModeCandidateView {
  readonly id: string;
  readonly yaw_deg: number;
  readonly height_m: number;
  readonly status: string;
  readonly eligible?: boolean;
  readonly worst_fraction?: number;
  readonly worst_frame?: number | null;
  readonly occluded_frames?: number;
  readonly measured_frames?: number;
  readonly satisfied_goals?: readonly string[];
  /** Host evidence reference, resolvable via `inspect`. */
  readonly ref?: string;
  readonly code?: string;
  readonly message?: string;
}

/** One qualified pick of a broker compare. */
export interface CodeModePickView {
  readonly id: string;
  readonly yaw_deg: number;
  readonly height_m: number;
  readonly goals: readonly string[];
  readonly ref: string;
  readonly worst_fraction: number;
  readonly worst_frame: number | null;
}

/** Shared parent-budget view supplied by the broker. */
export interface CodeModeBudgetView {
  readonly variants_used: number;
  readonly variants_limit: number;
  readonly calls_used: number;
  readonly calls_limit: number;
  readonly samples_used?: number;
  readonly parent_operation_id: string;
}

/** One height attempt of a broker compare. */
export interface CodeModeAttemptView {
  readonly height_m: number;
  readonly status: string;
  readonly revision: string;
  readonly candidates: readonly CodeModeCandidateView[];
  readonly gaps: number;
}

/** Compact result of one broker `compare` dispatch. */
export interface CodeModeCompareView {
  readonly schema: typeof CODEMODE_COMPARE_SCHEMA;
  readonly status: string;
  readonly revision: string;
  readonly attempts: readonly CodeModeAttemptView[];
  readonly picks: readonly CodeModePickView[];
  readonly variants_requested: number;
  readonly variants_evaluated: number;
  readonly images: 0;
  readonly claim: string;
  readonly budget: CodeModeBudgetView;
}

/**
 * Granted timed-overlay profile published by `discover`
 * (SAI-205): the board panel and sample the label sits on,
 * and the predeclared position ids in declaration order.
 * The first two ids are the primaries; the third, when
 * declared, is the reserve (SAI-200). A consumer names
 * positions from this list instead of hard-coding them.
 * Absent (`null`) when the grant carries no overlay binding.
 */
export interface CodeModeOverlayProfileView {
  readonly panel_ref: string;
  readonly sample: number;
  readonly positions: readonly string[];
}

/** `discover` result: grant profile + projected signatures. */
export interface CodeModeDiscoverView {
  readonly project_id: string;
  readonly revision: string;
  readonly subject: string;
  readonly operations: readonly { readonly name: string; readonly signature: string }[];
  readonly typescript: string;
  readonly heights_m: readonly number[];
  readonly yaws_deg: readonly number[];
  readonly goals: readonly string[];
  readonly variants_limit: number;
  /** Granted overlay profile, or `null` when none is bound. */
  readonly overlay_profile?: CodeModeOverlayProfileView | null;
  readonly budget: CodeModeBudgetView;
}

/** Guest proposal input (bounded; no verdict claims allowed). */
export interface CodeModeProposalInput {
  readonly summary: string;
  readonly evidence_refs?: readonly string[];
  readonly chosen?: string;
}

/** `overlay` arguments (SAI-180); `images` admits only literal 0. */
export interface CodeModeOverlayArgs {
  readonly positions: readonly string[];
  readonly images: 0;
}

/** One measured label position crossing to the guest (no pixels). */
export interface CodeModeOverlayFactView {
  readonly id: string;
  readonly x: number;
  readonly y: number;
  readonly width: number;
  readonly height: number;
  /** `clear`, `crosses` or `incomplete`. */
  readonly status: string;
  readonly covered_subject_px: number;
  readonly subject_px: number;
  /** Host evidence reference, resolvable via `inspect`. */
  readonly ref: string;
}

/** One clear label position an overlay dispatch picked. */
export interface CodeModeOverlayPickView {
  readonly id: string;
  readonly ref: string;
  readonly covered_subject_px: number;
}

/** Compact result of one broker `overlay` dispatch. */
export interface CodeModeOverlayView {
  readonly schema: typeof CODEMODE_OVERLAY_SCHEMA;
  readonly status: string;
  readonly panel_ref: string;
  readonly sample: number;
  readonly positions: readonly CodeModeOverlayFactView[];
  readonly picks: readonly CodeModeOverlayPickView[];
  readonly variants_requested: number;
  readonly images: 0;
  readonly budget: CodeModeBudgetView;
}

/**
 * Compact result of one broker `inspect` dispatch. The
 * candidate is a compare fact or an overlay fact depending
 * on the reference inspected; narrow with
 * `"covered_subject_px" in candidate` (SAI-205) instead of
 * casting — overlay facts carry that field, compare facts
 * do not.
 */
export interface CodeModeInspectView {
  readonly schema: typeof CODEMODE_INSPECT_SCHEMA;
  readonly candidate: CodeModeCandidateView | CodeModeOverlayFactView;
  readonly budget: CodeModeBudgetView;
}

/** Broker receipt for an accepted guest proposal. */
export interface CodeModeProposalReceipt {
  readonly accepted: boolean;
  readonly proposal_digest: string;
  readonly provenance: "guest_authored_unmeasured";
  readonly budget: CodeModeBudgetView;
}
