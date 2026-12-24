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

/** Schema identifier of one compact media discovery result (SAI-237). */
export const CODEMODE_MEDIA_DISCOVER_SCHEMA =
  "saiakera.codemode-media-discover.v1";

/** Schema identifier of one compact media prepare result (SAI-237). */
export const CODEMODE_MEDIA_PREPARE_SCHEMA =
  "saiakera.codemode-media-prepare.v1";

/** Schema identifier of one compact media submit result (SAI-237). */
export const CODEMODE_MEDIA_SUBMIT_SCHEMA =
  "saiakera.codemode-media-submit.v1";

/** Schema identifier of one bounded media-provenance summary (SAI-247). */
export const CODEMODE_MEDIA_PROVENANCE_SCHEMA =
  "saiakera.media-provenance-summary.v1";

/** Opaque evidence-reference prefix minted for media facts (SAI-237). */
export const MEDIA_DETAIL_PREFIX = "sai-media-detail/v1:";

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
  /**
   * Bound host media profile (SAI-237), or `null`/absent when
   * no media binding is configured: the catalog revision media
   * discovery is judged under (empty when snapshot-less) and
   * whether a host executor can submit prepared plans.
   */
  readonly media?: {
    readonly catalog_revision: string;
    readonly executable: boolean;
    /** Fixed artifact digest for `media_provenance` (SAI-247), or null. */
    readonly provenance_digest: string | null;
    /**
     * Pinned digest of every host-fixed provenance
     * candidate in fix order (SAI-255): each digest is a
     * reference one granted `mediaProvenance` call may
     * present in this session. Empty when none is fixed.
     */
    readonly provenance_digests: readonly string[];
    /**
     * Whether mid-session `job:<job_id>:<digest>`
     * provenance references resolve against the host job
     * store in this session (SAI-255 review).
     */
    readonly provenance_job_store: boolean;
    /**
     * Whether `candidate:<candidate_id>` provenance
     * references resolve against the host-fixed
     * rehearsal candidate store in this session.
     */
    readonly provenance_candidate_store: boolean;
  } | null;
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

/** `media_discover` arguments: one bounded catalog page. */
export interface CodeModeMediaDiscoverArgs {
  readonly query?: string;
  readonly kind?: "node" | "model";
  /** Page size; absent means 20, clamped to 20 by the broker. */
  readonly limit?: number;
  readonly offset?: number;
  /** Recipe whose readiness summary rides along, when named. */
  readonly recipe_id?: string;
  /** Checkpoint filename readiness is judged for. */
  readonly model?: string;
  /** Resource ids the caller authorizes. */
  readonly authorized?: readonly string[];
}

/** One bounded missing-requirement diagnostic of a media page. */
export interface CodeModeMediaDiagnosticView {
  readonly code: string;
  readonly kind: string;
  readonly name: string;
  readonly message: string;
}

/** Recipe readiness summary of one `media_discover` dispatch. */
export interface CodeModeMediaRecipeView {
  readonly recipe_id: string;
  readonly recipe_version: string;
  readonly capability: string;
  readonly workflow_digest: string;
  readonly readiness_status: string;
  readonly reasons: readonly string[];
  readonly missing_models: readonly string[];
  readonly missing_nodes: readonly string[];
  readonly paid_unauthorized: readonly string[];
}

/** Compact result of one broker `media_discover` dispatch. */
export interface CodeModeMediaDiscoverView {
  readonly schema: typeof CODEMODE_MEDIA_DISCOVER_SCHEMA;
  readonly catalog_revision: string;
  readonly query: string;
  readonly kind?: string | null;
  readonly limit: number;
  readonly offset: number;
  readonly total_matches: number;
  readonly node_count: number;
  readonly model_count: number;
  /** Bounded catalog entries (identity, kind, presence axes). */
  readonly entries: readonly unknown[];
  readonly next_offset: number | null;
  readonly diagnostics: readonly CodeModeMediaDiagnosticView[];
  readonly recipe: CodeModeMediaRecipeView | null;
  readonly budget: CodeModeBudgetView;
}

/** `media_prepare` arguments: one typed recipe request. */
export interface CodeModeMediaPrepareArgs {
  /** Recipe id; default `character-portrait`. */
  readonly recipe_id?: string;
  readonly prompt: string;
  readonly model: string;
  readonly negative_prompt?: string;
  readonly seed?: number;
  readonly steps?: number;
  readonly cfg?: number;
  readonly width?: number;
  readonly height?: number;
  /** Resource ids explicitly authorized (paid node classes). */
  readonly authorized?: readonly string[];
  /** Catalog revision the authoring targets; a mismatch refuses stale. */
  readonly expected_revision?: string;
}

/** Requirements summary of one compiled plan (counts, no graph). */
export interface CodeModeMediaRequirementsView {
  readonly nodes: number;
  readonly models: number;
  readonly unresolved: number;
  readonly statuses: readonly string[];
}

/** Compact result of one broker `media_prepare` dispatch. */
export interface CodeModeMediaPrepareView {
  readonly schema: typeof CODEMODE_MEDIA_PREPARE_SCHEMA;
  /** Opaque evidence reference resolvable via `media_submit`/`inspect`. */
  readonly ref: string;
  readonly plan_digest: string;
  readonly recipe_id: string;
  readonly recipe_version: string;
  readonly capability: string;
  readonly catalog_revision: string;
  readonly workflow_digest: string;
  readonly template_digest: string;
  readonly paid_nodes: readonly string[];
  readonly requirements: CodeModeMediaRequirementsView;
  readonly budget: CodeModeBudgetView;
}

/** `media_submit` arguments: one prepared reference plus its key. */
export interface CodeModeMediaSubmitArgs {
  readonly ref: string;
  /** Caller idempotency key (1..=128 characters). */
  readonly idempotency_key: string;
  /** Run-time authorizations; every paid node class must appear here. */
  readonly authorized?: readonly string[];
}

/** Compact result of one broker `media_submit` dispatch. */
export interface CodeModeMediaSubmitView {
  readonly schema: typeof CODEMODE_MEDIA_SUBMIT_SCHEMA;
  readonly ref: string;
  readonly plan_digest: string;
  readonly recipe_id: string;
  readonly capability: string;
  readonly status: string;
  readonly created: boolean;
  readonly job_id: string;
  readonly job_state: string | null;
  readonly prompt_id: string | null;
  readonly server_version: string | null;
  readonly workflow_digest: string;
  readonly image_blake3: string;
  readonly budget: CodeModeBudgetView;
}

/**
 * One media fact resolvable through `inspect` (SAI-237):
 * digests and job evidence identity only — never the bound
 * workflow, a host path or image bytes.
 */
export interface CodeModeMediaFactView {
  readonly id: string;
  readonly kind: "media";
  readonly ref: string;
  /** `prepared` before submission, `submitted` after. */
  readonly status: string;
  readonly plan_digest: string;
  readonly recipe_id: string;
  readonly recipe_version: string;
  readonly capability: string;
  readonly catalog_revision: string;
  readonly workflow_digest: string;
  readonly template_digest: string;
  readonly paid_nodes: readonly string[];
  readonly diagnostics: readonly string[];
  readonly prompt_id?: string;
  readonly server_version?: string;
  readonly image_blake3?: string;
  readonly job_id?: string;
  readonly job_state?: string;
}

/** One attributed provenance field crossing to the guest (SAI-247). */
export interface CodeModeAttributedView<T> {
  readonly status: string;
  readonly value: T | null;
  readonly source: string;
}

/** `media_provenance` arguments (SAI-264 canonical declaration). */
export interface CodeModeMediaProvenanceArgs {
  /** Blake3 digest of the host-fixed artifact; never a path. */
  readonly ref: string;
  /** When present, must equal the freshly measured digest. */
  readonly expected_digest?: string;
  /**
   * Optional subset of bounded summary field names; absent or
   * empty publishes the full summary. `schema` is always retained.
   */
  readonly fields?: readonly string[];
}

/**
 * Compact result of one broker `media_provenance` dispatch
 * (SAI-247): the bounded attributed summary of the
 * host-fixed artifact (the same projection the CLI
 * `--summary`, MCP and SDK surfaces publish), plus only
 * the broker budget block. Never approval.
 */
export interface CodeModeMediaProvenanceView {
  readonly schema: typeof CODEMODE_MEDIA_PROVENANCE_SCHEMA;
  readonly artifact_digest: CodeModeAttributedView<string>;
  readonly artifact_bytes: CodeModeAttributedView<number>;
  readonly artifact_format: CodeModeAttributedView<string>;
  readonly width_px: CodeModeAttributedView<number>;
  readonly height_px: CodeModeAttributedView<number>;
  readonly embedded_status: CodeModeAttributedView<string>;
  readonly embedded_keywords: readonly string[];
  readonly prompt_graph_digest: CodeModeAttributedView<string>;
  readonly workflow_digest_requested: CodeModeAttributedView<string>;
  readonly backend: CodeModeAttributedView<string>;
  readonly job_id: CodeModeAttributedView<string>;
  readonly prompt_id: CodeModeAttributedView<string>;
  readonly server_version: CodeModeAttributedView<string>;
  readonly seed: CodeModeAttributedView<unknown>;
  readonly steps: CodeModeAttributedView<unknown>;
  readonly cfg: CodeModeAttributedView<unknown>;
  readonly sampler_name: CodeModeAttributedView<string>;
  readonly scheduler: CodeModeAttributedView<string>;
  readonly prompt_text: CodeModeAttributedView<string>;
  readonly negative_text: CodeModeAttributedView<string>;
  readonly model_name: CodeModeAttributedView<string>;
  readonly model_digest: CodeModeAttributedView<string>;
  readonly duration_ms: CodeModeAttributedView<number>;
  readonly artifact_digest_reported: CodeModeAttributedView<string>;
  readonly artifact_digest_matches_inspected: CodeModeAttributedView<boolean>;
  readonly size_matches_inspected: CodeModeAttributedView<boolean>;
  readonly origin_refs: readonly string[];
  readonly lock_digest: CodeModeAttributedView<string>;
  readonly lock_digest_matches_receipt: CodeModeAttributedView<boolean>;
  readonly provision_present: boolean;
  readonly visual_status: string;
  readonly cinematic_approval: boolean;
  readonly bitwise_deterministic_claim: boolean;
  readonly evidence_scope: string;
  readonly truncated_fields: readonly string[];
  readonly report_digest: string;
  readonly budget: CodeModeBudgetView;
}

/**
 * Compact result of one broker `inspect` dispatch. The
 * candidate is a compare fact, an overlay fact or a media
 * fact (SAI-237) depending on the reference inspected; narrow
 * with `"covered_subject_px" in candidate` (SAI-205) for
 * overlay facts or `"kind" in candidate` for media facts
 * instead of casting — compare facts carry neither field.
 */
export interface CodeModeInspectView {
  readonly schema: typeof CODEMODE_INSPECT_SCHEMA;
  readonly candidate:
    | CodeModeCandidateView
    | CodeModeOverlayFactView
    | CodeModeMediaFactView;
  readonly budget: CodeModeBudgetView;
}

/** Broker receipt for an accepted guest proposal. */
export interface CodeModeProposalReceipt {
  readonly accepted: boolean;
  readonly proposal_digest: string;
  readonly provenance: "guest_authored_unmeasured";
  readonly budget: CodeModeBudgetView;
}
