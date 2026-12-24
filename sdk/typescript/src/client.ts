// The typed client (SAI-147): short programs over the installed
// engine, one domain call per method, one transport run per call.
//
// Every method maps to exactly one CLI invocation of the same
// contract the MCP and CLI surfaces publish:
//
// - `version()`        -> `version --json`
// - `capabilities()`   -> `capabilities --json`
// - `topic(query)`     -> `capabilities --topic QUERY`
// - `describe(name)`   -> `capabilities --describe NAME`
// - `why(operation)`   -> the describe card's capability-impact block (SAI-212)
// - `route(brief)`     -> `capabilities --route BRIEF` (SAI-154)
// - `schemas()`        -> `schema`
// - `clockRange(...)`  -> `clock-range FILM START END` (one call
//   for the whole bounded range; rows are located by Rust, never
//   measured or drawn per frame here)
// - `measureModules()` -> `modules SCENE [--seed=N] [--frame=N]`
// - `compare(film)`    -> `compare -` (plan wire on stdin, SAI-152)
// - `preview(film)`    -> `review -` (plan wire on stdin, SAI-153)
// - `inspect(ref)`     -> pure local read over the retained
//   last preview report (SAI-153; Rust's inspector order)
// - `board(film)`      -> `storyboard -` (plan wire on stdin, SAI-177)
// - `editCaption(...)` -> pure local edit over the retained
//   board (SAI-177; Rust's edit order and codes) + `undoCaption`
// - `submitJob(...)`   -> `job submit DIR ... [--run]` (SAI-159)
// - `runJob(id)`       -> `job run DIR ID`
// - `jobStatus(id)`    -> `job status DIR ID`
// - `cancelJob(id)`    -> `job cancel DIR ID --reason=CODE`
// - `comfyCatalogSearch(opts)` -> `media catalog search [...]` (SAI-227)
// - `comfyCatalogDescribe(id, opts)` -> `media catalog describe ID [...]`
// - `comfyValidatePrompt(path, opts)` -> `media prompt validate PATH [...]` (SAI-228)
// - `comfySubmitImage(req, opts)` -> `media image DIR ... --workflow=-` (graph on stdin, SAI-228)
// - `comfyBlueprintImport(path, opts)` -> `media blueprint import PATH [...]` (SAI-229)
// - `comfyBlueprintCompose(l, r, opts)` -> `media blueprint compose L R [...]` (SAI-229)
// - `comfyRecipeDescribe(opts)` -> `media recipe describe [...]` (SAI-231)
// - `comfyRecipePlan(req, opts)` -> `media recipe plan ...` (SAI-231)
// - `comfyRecipeRun(plan, req, opts)` -> `media recipe run PLAN DIR ...` (SAI-231)
// - `mediaProvenance(path, opts)` -> `provenance PATH --summary [...]` (SAI-247)
//
// No clock arithmetic, range validation or measurement rule is
// re-implemented here: invalid frames, oversized ranges and
// invalid scenes are rejected by Rust and surface as
// SaiakeraInputError with Rust's stable code. The only exit-code
// interpretation is the published one: `modules` exiting 2 with a
// valid report is a measured negative observation and returns as
// a typed result, while exit 1 stays an input error (AC6).

import {
  BaseRevision,
  EffectiveRevision,
  FilmId,
  LocalFrame,
  MontageFrame,
  ShotId,
  TakeId,
  WorldFrame,
  baseRevision,
  effectiveRevision,
  filmId,
  frameNumber,
  localFrame,
  montageFrame,
  shotId,
  takeId,
  worldFrame,
} from "./brands.js";
import {
  CapabilitiesReport,
  DescribeCard,
  LensRouteReport,
  TopicReport,
  VersionReport,
} from "./discovery-types.js";
import {
  ComfyCatalogOptions,
  ComfyCatalogSearchOptions,
} from "./media.js";
import type {
  ComfyBlueprint,
  ComfyBlueprintConnection,
  ComfyCatalogDescribeReport,
  ComfyCatalogSearchReport,
  ComfyComposedBlueprint,
  ComfyEvidence,
  ComfyPromptValidationReport,
  ComfyInstallPlan,
  ComfyInstallStatus,
  ComfyRecipePlan,
  MediaRecipeDescribeReport,
  ProvenanceSurfaceSummary,
} from "./generated.js";
import type {
  ComfyRecipeCatalogOptions,
  ComfyRecipeDescribeOptions,
  ComfyRecipePlanOptions,
  ComfyRecipeRunOptions,
  ComfyRecipeRunRecipe,
  ComfyRecipeRunRequest,
  MediaRecipeRequestInput,
} from "./media-recipe.js";
import type {
  ComfyInstallPlanOptions,
  ComfyInstallStatusOptions,
} from "./media-install.js";
import type { MediaProvenanceOptions } from "./media-provenance.js";
import { SaiakeraInputError, SaiakeraTransportError } from "./errors.js";
import {
  AuthoringPlan,
  DirectIntent,
  FilmBuilder,
  FilmIntent,
  SaiakeraPlanError,
  planDirect,
} from "./authoring.js";
import {
  BatchPlanInput,
  BatchRequestWire,
  planBatch,
} from "./batch.js";
import { EXECUTABLE_SEED_MAX } from "./generated.js";
import { Seed, assertExecutableSeed, protectBigIntegers, seedFromField, seedFromWire, seedToWire } from "./seed.js";
import { assertExecutableRecipeSeed } from "./media-recipe.js";
import type { Film as FilmDocument } from "./generated.js";
import {
  CompareOptionsInput,
  CompareReportView,
  parseCompareReport,
  planCompare,
} from "./compare.js";
import {
  ReviewOptionsInput,
  ReviewReportView,
  ReviewStillDetailView,
  inspectReviewRef,
  parseReviewReport,
  planPreview,
} from "./review.js";
import {
  BoardEditState,
  BoardManifestView,
  BoardViewView,
  StoryboardOptionsInput,
  boardEditState,
  editBoardCaption,
  parseBoardManifest,
  planBoard,
  undoBoardCaption,
} from "./storyboard.js";
import {
  AnimaticManifestView,
  AnimaticOptionsInput,
  AnimaticReportView,
  parseAnimaticManifest,
  parseAnimaticReport,
  planAnimatic,
} from "./animatic.js";
import {
  OrreryDirectIntent,
  OrreryPlan,
  OrreryPlanBinder,
  OrreryRecipeBuilder,
  orreryRecipe,
  planOrreryDirect,
} from "./orrery.js";
import {
  EvadeFallDirectIntent,
  EvadeFallPlan,
  EvadeFallRecipeParams,
  evadeFallRecipe,
  planEvadeFallDirect,
} from "./evade-fall.js";
import {
  FinishVisibilityOptionsInput,
  FinishVisibilityReport,
  parseFinishVisibilityReport,
  planFinishVisibility,
} from "./finish.js";
import { CliTransport, Transport, TransportResponse } from "./transport.js";

/** Wire row of a clock-range reading, with the three clocks branded. */
export interface ClockRangeRowView {
  montage: MontageFrame;
  shot: ShotId;
  local: LocalFrame;
  world: WorldFrame;
}

/** A declared zero-rate pause intersecting the queried range. */
export interface ClockPauseView {
  shot: ShotId;
  /** First montage frame of the pause intersection (included). */
  start: MontageFrame;
  /** First montage frame after the pause intersection (excluded). */
  end: MontageFrame;
  /** The single world frame read throughout the pause. */
  world: WorldFrame;
}

/**
 * Result of one clock-range call. The transport envelope distinguishes
 * the base document revision from the effective selected-assembly
 * revision: the CLI resolves the film file itself (no take store), so
 * `selectedTakeId` is null and the effective revision equals the base;
 * a take-aware injected transport leaves `baseRevision` null instead
 * of inventing one.
 */
export interface ClockRangeResult {
  schema: "saiakera.film.clock-range.v1";
  film: FilmId;
  baseRevision: BaseRevision | null;
  effectiveRevision: EffectiveRevision;
  selectedTakeId: TakeId | null;
  start: MontageFrame;
  end: MontageFrame;
  rows: ClockRangeRowView[];
  pauses: ClockPauseView[];
}

/**
 * The binding one bounded discovery answer hands a following
 * MCP clock-range call (SAI-201): the effective selected film
 * revision to present as `base_revision`, and the take ruling
 * in the fixed store (`null` when the original assembly does).
 */
export interface FilmClockBinding {
  effectiveRevision: EffectiveRevision;
  selectedTakeId: TakeId | null;
}

/**
 * Extract the clock binding from a bounded discovery report
 * (SAI-201): the `clock-range` entry of a topic shortlist, or
 * a describe card, when the serving session fixed a film and
 * published `film_revision`/`selected_take_id` on it. Returns
 * `undefined` when the report names no session film (CLI
 * answers never do) instead of inventing a revision. Pure:
 * the report already travelled; no transport run happens here.
 */
export function filmClockBinding(
  report: TopicReport | DescribeCard,
): FilmClockBinding | undefined {
  const entry =
    "results" in report
      ? report.results.find((result) => result.name === "clock-range")
      : report;
  if (
    entry === undefined ||
    typeof entry.film_revision !== "string" ||
    entry.film_revision === "" ||
    !("selected_take_id" in entry)
  ) {
    return undefined;
  }
  const selected = entry.selected_take_id;
  return {
    effectiveRevision: effectiveRevision(entry.film_revision),
    selectedTakeId: selected === null || selected === undefined ? null : takeId(selected),
  };
}

/** Per-frame measurement inside a modules report (measured evidence). */
export interface ModulesMeasurement {
  subject: string;
  diagnostic: string;
  isolated_px: number;
  visible_px: number;
  occluded_px: number;
  clipped: boolean;
  occluded_by: string | null;
  depth_cm: number | null;
  passed: boolean;
}

/**
 * A modules measurement report. `appearance.semilla` is decimal
 * text (the exact-wire form shields it from JSON.parse rounding);
 * read it back with `reportSeed`. Extra engine fields are preserved
 * untyped rather than dropped.
 */
export interface ModulesReport {
  schema: string;
  name: string;
  version: number;
  measurement: ModulesMeasurement;
  appearance: {
    vista: string;
    /** Exact decimal seed text; see `reportSeed`. */
    semilla: string;
    instante: number;
    niebla: number;
    ambar: [number, number, number];
    agua_simple: boolean;
    legibilidad_marcada: boolean;
    [key: string]: unknown;
  };
  [key: string]: unknown;
}

/** The exact seed a modules report was rendered with, if present. */
export function reportSeed(report: ModulesReport): Seed | undefined {
  return seedFromField(report.appearance?.semilla);
}

/** State of one operation under capability evidence (SAI-212). */
export type CapabilityState = "ready" | "degraded" | "blocked" | "unknown";

/** One registry edge inside a capability view (SAI-212). */
export interface CapabilityEdgeView {
  capability: string;
  kind: "required" | "alternative" | "optional";
  profile: string | null;
  verdict: "present" | "absent" | "unknown";
  evidence_scope: string;
  fingerprint?: string;
  stale?: boolean;
}

/** One operation/profile pair that remains available (SAI-212). */
export interface CapabilityRemainingOperation {
  operation: string;
  profile: string;
  state: CapabilityState;
}

/**
 * The bounded capability-impact block of a describe card
 * (SAI-212, `saiakera.capability-impact.v1`): whether the
 * operation is ready, degraded, blocked or unknown under
 * the evidence the answering surface holds, with stable
 * reasons and exactly one permitted next action. A missing
 * required capability is never a silent degradation, and an
 * unavailable or stale result never authorizes production
 * (`production_authorized: false`). No host path or
 * credential ever rides this view.
 */
export interface CapabilityImpact {
  schema: "saiakera.capability-impact.v1";
  operation: string;
  profile: string;
  state: CapabilityState;
  callable: boolean;
  production_authorized: boolean;
  grant_available: boolean;
  reasons: string[];
  edges: CapabilityEdgeView[];
  fallback: string | null;
  remaining_operations: CapabilityRemainingOperation[];
  next_action: string;
  cache_key: string;
}

/** Options shared by every client call. */
export interface CallOptions {
  signal?: AbortSignal;
}

/** Options for `clockRange`. */
export interface ClockRangeOptions extends CallOptions {
  /** Film document to read; overrides the client default. */
  filmPath?: string;
}

/** Options for `measureModules`. */
export interface MeasureModulesOptions extends CallOptions {
  /** Exact u64 seed, sent as decimal text in `--seed=N`. */
  seed?: Seed;
  /** Sampled world frame (`--frame=N`, world clock). */
  frame?: WorldFrame;
}

/** Declared states of a local render job (SAI-159 AC2). */
export type JobStateName =
  | "accepted"
  | "running"
  | "unknown"
  | "cancelled"
  | "failed"
  | "complete";

/** An exact amount with its declared unit (never a bare number). */
export interface JobAmount {
  amount: number;
  unit: string;
}

/**
 * Evolved cinematic job input (SAI-260): one view's clock
 * coordinates, nothing generative — a seed can never ride
 * here.
 */
export interface JobCinematicInput {
  kind: "cinematic";
  /** Cinematic view-clock frame (0..=65535). */
  frame: number;
  count: number;
  fps: number;
  endCm: number;
}

/**
 * Evolved media job input (SAI-260): the generative parameters
 * under their own names and units. No cinematic field is
 * present: steps never travel as `count`, width never as
 * `fps`, height never as `endCm`.
 */
export interface JobMediaInput {
  kind: "media";
  /** KSampler seed (0..=65535 in v1, its own field). */
  seed: number;
  /** Sampling steps. */
  steps: number;
  /** Width in pixels. */
  widthPx: number;
  /** Height in pixels. */
  heightPx: number;
}

/**
 * Legacy flat v1 job input, read back from stores saved
 * before the union (SAI-260): the pre-SAI-252 form carries
 * no seed (the media backend reads it from `frame` through
 * the legacy adapter only); the SAI-252 form carries `seed`
 * beside an untouched `frame`. No evolved route submits
 * this shape as a new declaration.
 */
export interface JobLegacyInput {
  frame: number;
  count: number;
  fps: number;
  endCm: number;
  seed?: number;
}

/** Declared render input of a job: one discriminated union. */
export type JobInput = JobCinematicInput | JobMediaInput | JobLegacyInput;

/** Backward-compatible alias for the job input union. */
export type JobRenderInput = JobInput;

/** Durable rendered draft evidence (never a valid product alone). */
export interface JobDraftView {
  path: string;
  blake3Hex: string;
  sizeBytes: number;
  generation: number;
}

/** Handle of a published artifact; carries no host path. */
export interface JobArtifactHandleView {
  jobId: string;
  baseId: string;
  projectId: string;
  path: string;
  blake3Hex: string;
  sizeBytes: number;
  generation: number;
  expiresOn: string;
}

/** Receipt of the single publication, bound to its handle. */
export interface JobReceiptView {
  jobId: string;
  baseId: string;
  projectId: string;
  blake3Hex: string;
  sizeBytes: number;
  generation: number;
}

/** One history event of a job (codes, no free texts). */
export interface JobEventView {
  kind: string;
  date: string;
  principal: string;
  reason?: string;
}

/** Status view of a local render job (`saiakera.jobs-report.v1`). */
export interface JobStatusView {
  schema: string;
  jobId: string;
  baseId: string;
  state: JobStateName;
  generation: number;
  projectId: string;
  owner: string;
  idempotencyKey: string;
  baseRevision: string;
  backend: string;
  input: JobInput;
  inputDigest: string;
  quota: JobAmount;
  expiresOn: string;
  draft?: JobDraftView;
  artifact?: JobArtifactHandleView;
  failure?: string;
  history: JobEventView[];
}

/** Intention submitted by `submitJob` (bound fields, SAI-159). */
export interface JobSubmission {
  /** Caller idempotency key; reuse with a changed input conflicts. */
  idempotencyKey: string;
  /** Declared base revision the render binds to. */
  baseRevision: string;
  /** Local backend (`fake-render-v1` or `cpu-render-v1`). */
  backend: string;
  /** Declared render input (one discriminated domain input). */
  input: JobInput;
  /** Exact quota reserved against the store cap. */
  quota: JobAmount;
  /** Bounded artifact expiry (`AAAA-MM-DD`, inclusive). */
  expiresOn: string;
}

/** Options shared by the job calls (SAI-159). */
export interface JobCallOptions extends CallOptions {
  /** Jobs store directory; overrides the client default. */
  jobsDir?: string;
  /** Owning principal (`--client`); default `local-owner`. */
  client?: string;
  /** Store cap (`--cap`); must match an existing store. */
  cap?: JobAmount;
  /** Injected date (`--date`); the CLI defaults to real UTC. */
  date?: string;
}

/** Result of `submitJob`/`runJob`: job plus publication evidence when run. */
export interface JobSubmitResult {
  job: JobStatusView;
  /** Present on a reserving submit: `true` if created now. */
  created?: boolean;
  /** Present when the job ran to completion here. */
  receipt?: JobReceiptView;
  /** Present when the job ran to completion here. */
  handle?: JobArtifactHandleView;
  /** Whether this call rendered (a resume adopting bytes is `false`). */
  rendered?: boolean;
}

/** Result of `cancelJob`: repeated cancellation applies nothing. */
export interface JobCancelResult {
  job: JobStatusView;
  /** `false` when the job was already terminal. */
  applied: boolean;
}

/** Options for `comfyValidatePrompt` (SAI-228). */
export interface ComfyPromptValidateOptions extends CallOptions {
  /** Catalog revision the graph was authored against; a mismatch throws `comfy_prompt_stale`. */
  expectedRevision?: string;
  /** Loopback endpoint override (CLI adoption stays the default). */
  endpoint?: string;
}

/** Shared catalog-source options for blueprint calls (SAI-229). */
export interface ComfyBlueprintCatalogOptions {
  /** Served `/object_info` document file building the snapshot (document order included). */
  catalogPath?: string;
  /** Import/compose snapshot-less: requirements stay `unknown` (Rust reports, never invents). */
  catalogNone?: boolean;
  /** Catalog revision the result was authored against; a mismatch throws `comfy_prompt_stale`. */
  expectedRevision?: string;
  /** Loopback endpoint override (CLI adoption stays the default). */
  endpoint?: string;
  /** Per-request timeout (`--timeout-ms`). */
  timeoutMs?: number;
}

/** Options for `comfyBlueprintImport` (SAI-229). */
export interface ComfyBlueprintImportOptions
  extends ComfyBlueprintCatalogOptions, CallOptions {
  /** `api` or `visual`; omitted auto-detects from the document shape. */
  kind?: "api" | "visual";
}

/** Options for `comfyBlueprintCompose` (SAI-229). */
export interface ComfyBlueprintComposeOptions
  extends ComfyBlueprintCatalogOptions, CallOptions {
  /** The two fragment names, in positional order. */
  names: [string, string];
  /** Explicit port connections; each rewires one named target input. */
  connections?: readonly ComfyBlueprintConnection[];
}

/**
 * One composed image graph submitted through the job
 * contract (SAI-228). `workflowJson` is the exact document
 * `ComfyGraph.workflowJson()` serialized (concrete graph or
 * sentinel template); it travels on stdin (`--workflow=-`),
 * bounded by Rust to 1 MiB. Prompt/model/seed fields bind
 * the job identity exactly as in SAI-225: for a template
 * they substitute the sentinels; for a concrete graph they
 * must name the same material the graph literals spell.
 * The seed crosses as exact decimal text, but the v1 job
 * input's generative seed field still caps it at 0..=65535
 * (declared limit: graph validation preserves u64, job
 * submission refuses beyond; the cinematic `frame` clock
 * carries no seed meaning since SAI-252).
 * SAI-245: that cap is enforced here, before any transport
 * run — a seed above 65535 throws the stable
 * `seed_out_of_range` locally; exact u64 seeds remain valid
 * for graph authoring/validation only.
 */
export interface ComfyImageSubmitRequest {
  /** Exact graph document (concrete or sentinel template). */
  workflowJson: string;
  /** Positive prompt text binding the job identity. */
  prompt: string;
  /** Negative prompt text (templates: the `negative` sentinel value). */
  negative?: string;
  /** Checkpoint filename, cataloged by the server before submit. */
  model?: string;
  /** Classifier-free guidance scale. */
  cfg?: number;
  /**
   * Exact u64 seed; v1 job submission caps it at 0..=65535 in
   * the dedicated generative seed field (SAI-252). Above the
   * cap `comfySubmitImage` refuses locally with
   * `seed_out_of_range` before sending (SAI-245); validate a
   * wider exact seed at graph level instead.
   */
  seed?: Seed;
  steps?: number;
  width?: number;
  height?: number;
  /** Caller idempotency key; reuse with a changed graph conflicts. */
  idempotencyKey: string;
  /** Bounded artifact expiry (`AAAA-MM-DD`, inclusive). */
  expiresOn: string;
  /** Exact quota reserved against the store cap. */
  quota?: JobAmount;
}

/** Options shared by `comfySubmitImage` (jobs flags plus endpoint bounds). */
export interface ComfyImageSubmitOptions extends JobCallOptions {
  /** Loopback endpoint override (CLI adoption stays the default). */
  endpoint?: string;
  /** Per-request timeout (`--timeout-ms`). */
  timeoutMs?: number;
  /** History poll interval (`--poll-ms`). */
  pollMs?: number;
  /** Polling bound (`--poll-timeout-ms`); expiry reconciles, never resends. */
  pollTimeoutMs?: number;
}

/** Result of `comfySubmitImage`: job evidence plus comfy server evidence. */
export interface ComfyImageSubmitResult {
  job: JobStatusView;
  /** Whether this call created the job now. */
  created?: boolean;
  receipt?: JobReceiptView;
  handle?: JobArtifactHandleView;
  /** Whether this call rendered (a replayed completion is `false`). */
  rendered?: boolean;
  /** Server evidence when this call rendered (`saiakera.comfy-evidence.v1` shape). */
  comfy?: ComfyEvidence;
}

/** Result of `comfyRecipeRun`: recipe identity plus the job evidence (SAI-231). */
export interface ComfyRecipeRunResult {
  /** Recipe identity block (id, version, capability, plan digest). */
  recipe: ComfyRecipeRunRecipe;
  job: JobStatusView;
  /** Whether this call created the job now. */
  created?: boolean;
  receipt?: JobReceiptView;
  handle?: JobArtifactHandleView;
  /** Whether this call rendered (a replayed completion is `false`). */
  rendered?: boolean;
  /** Server evidence when this call rendered. */
  comfy?: ComfyEvidence;
}

function parseJsonExact(text: string, what: string): Record<string, unknown> {
  let parsed: unknown;
  try {
    parsed = JSON.parse(protectBigIntegers(text)) as unknown;
  } catch (error) {
    throw new SaiakeraTransportError(
      `${what} did not publish JSON (${error instanceof Error ? error.message : String(error)}): ${excerpt(text)}`,
    );
  }
  if (typeof parsed !== "object" || parsed === null || Array.isArray(parsed)) {
    throw new SaiakeraTransportError(`${what} published non-object JSON: ${excerpt(text)}`);
  }
  return parsed as Record<string, unknown>;
}

function excerpt(text: string): string {
  const trimmed = text.trim();
  return trimmed.length <= 240 ? trimmed : `${trimmed.slice(0, 240)}…`;
}

/** Map the CLI's structured stderr error to a typed input error. */
function inputErrorFrom(response: TransportResponse): SaiakeraInputError | undefined {
  try {
    const parsed = JSON.parse(response.stderr) as {
      error?: { code?: unknown; message?: unknown; path?: unknown };
    };
    const error = parsed.error;
    if (error && typeof error.code === "string" && typeof error.message === "string") {
      return new SaiakeraInputError(
        error.code,
        error.message,
        typeof error.path === "string" ? error.path : undefined,
      );
    }
  } catch {
    return undefined;
  }
  return undefined;
}

function stringField(record: Record<string, unknown>, key: string, what: string): string {
  const value = record[key];
  if (typeof value !== "string") {
    throw new SaiakeraTransportError(`${what} is missing string field "${key}"`);
  }
  return value;
}

function numberField(record: Record<string, unknown>, key: string, what: string): number {
  const value = record[key];
  if (typeof value !== "number") {
    throw new SaiakeraTransportError(`${what} is missing numeric field "${key}"`);
  }
  return value;
}

/** Client construction options. */
export interface SaiakeraClientOptions {
  /** Installed binary path for the default CLI transport. */
  binaryPath?: string;
  /** Injected transport; takes precedence over `binaryPath`. */
  transport?: Transport;
  /** Default film document for `clockRange` calls. */
  filmPath?: string;
  /** Default jobs store directory for the job calls (SAI-159). */
  jobsDir?: string;
}

/**
 * Typed client over one injectable transport. Construct with
 * `binaryPath` for the installed binary or with `transport` for an
 * embedded host; both drive the identical result and error model.
 */
export class SaiakeraClient {
  readonly #transport: Transport;
  readonly #filmPath?: string;
  readonly #jobsDir?: string;
  #lastReview: ReviewReportView | undefined;
  #lastBoard: BoardEditState | undefined;

  constructor(options: SaiakeraClientOptions = {}) {
    if (options.transport !== undefined) {
      this.#transport = options.transport;
    } else if (options.binaryPath !== undefined) {
      this.#transport = new CliTransport(options.binaryPath);
    } else {
      throw new SaiakeraTransportError(
        "createSaiakeraClient needs a binaryPath (installed saiakera binary) or an injected transport",
      );
    }
    this.#filmPath = options.filmPath;
    this.#jobsDir = options.jobsDir;
  }

  /** The transport this client runs over (one run per domain call). */
  get transport(): Transport {
    return this.#transport;
  }

  async #run(args: string[], signal?: AbortSignal): Promise<TransportResponse> {
    return this.#transport.run(signal === undefined ? { args } : { args, signal });
  }

  /** Run expecting exit 0; map a structured exit 1 authoritatively. */
  async #runOk(args: string[], what: string, signal?: AbortSignal): Promise<Record<string, unknown>> {
    const response = await this.#run(args, signal);
    if (response.exitCode === 0) {
      return parseJsonExact(response.stdout, what);
    }
    const inputError = inputErrorFrom(response);
    if (inputError !== undefined) {
      throw inputError;
    }
    throw new SaiakeraTransportError(
      `${what} failed with exit ${response.exitCode} and no structured error: ${excerpt(response.stderr || response.stdout)}`,
    );
  }

  /** `version --json` for the installed binary. */
  async version(options: CallOptions = {}): Promise<VersionReport> {
    const value = await this.#runOk(["version", "--json"], "version", options.signal);
    return value as unknown as VersionReport;
  }

  /** Full capabilities report, including advertised limits and scope. */
  async capabilities(options: CallOptions = {}): Promise<CapabilitiesReport> {
    const value = await this.#runOk(["capabilities", "--json"], "capabilities", options.signal);
    return value as unknown as CapabilitiesReport;
  }

  /** Compact topic shortlist (at most five operations, 2048 bytes). */
  async topic(query: string, options: CallOptions = {}): Promise<TopicReport> {
    const value = await this.#runOk(
      ["capabilities", "--topic", query],
      "capabilities --topic",
      options.signal,
    );
    return value as unknown as TopicReport;
  }

  /**
   * One operation's signature card: canonical name, typed inputs
   * with units and limits, outputs, effects, stable errors and
   * availability under the current grant. Legacy aliases resolve
   * to the canonical card, exactly as the CLI publishes it.
   */
  async describe(name: string, options: CallOptions = {}): Promise<DescribeCard> {
    const value = await this.#runOk(
      ["capabilities", "--describe", name],
      "capabilities --describe",
      options.signal,
    );
    return value as unknown as DescribeCard;
  }

  /** Load one operation descriptor (its describe card) for planning. */
  async descriptor(name: string, options: CallOptions = {}): Promise<DescribeCard> {
    return this.describe(name, options);
  }

  /**
   * The bounded capability-impact view of one operation
   * (SAI-212): the `capability_impact` block of its describe
   * card — the same operation, stable reasons and
   * grant-filtered next action the installed CLI and the MCP
   * `saiakera_discover` describe answer publish. One
   * transport run (`capabilities --describe NAME`); nothing
   * is probed, rendered or installed here. Describe carries
   * no probe evidence, so an operation with registered
   * edges reads `unknown` with a `probe ...` next action
   * until a probing consumer (the MCP `why` door, or
   * `doctor --for`) supplies evidence; that answer can
   * never authorize production by itself. Throws
   * `SaiakeraTransportError` when the installed engine
   * predates the block instead of inventing one.
   */
  async why(operation: string, options: CallOptions = {}): Promise<CapabilityImpact> {
    const card = (await this.describe(operation, options)) as DescribeCard & {
      capability_impact?: CapabilityImpact;
    };
    if (!card.capability_impact || card.capability_impact.schema !== "saiakera.capability-impact.v1") {
      throw new SaiakeraTransportError(
        "the installed engine's describe card carries no saiakera.capability-impact.v1 block; upgrade the engine",
      );
    }
    return card.capability_impact;
  }

  /**
   * Route one short creative brief to its authoring lens
   * (SAI-154): one transport run (`capabilities --route`)
   * returns the single lens, the one descriptor to load next
   * and one bounded next action. A decision is reported only
   * when a material constraint is missing (no lens, or a
   * biped brief naming neither actor nor action); an
   * unavailable operation is never listed as executable and
   * carries the lens native route instead. The answer stays
   * inside the advertised topic byte budget.
   *
   * SAI-202: a brief naming a reviewed deliverable recipe
   * (its id/alias, or its deliverable-plus-capability words,
   * in English or Spanish) routes straight to that recipe
   * door: `recipe_id` names it and `next_action` is its
   * bounded example (or its describe step when this build
   * lacks the mcp feature), before any broad lens category.
   * Legitimate comparison and board requests keep the
   * operation route. A road brief, with no registered road
   * recipe, answers with the limitation and bounded choices.
   * Routing never executes a render, install or host call.
   */
  async route(brief: string, options: CallOptions = {}): Promise<LensRouteReport> {
    const value = await this.#runOk(
      ["capabilities", "--route", brief],
      "capabilities --route",
      options.signal,
    );
    return value as unknown as LensRouteReport;
  }

  /**
   * Plan an installed-preset intent against its loaded descriptor
   * (SAI-147 AC7). Pure: starts zero host calls; the returned plan
   * is immutable and carries effective args, provenance and the
   * recipe version. Submit it with `submitPlan`.
   */
  async direct(intent: DirectIntent, descriptor: DescribeCard): Promise<AuthoringPlan>;
  /**
   * Plan the orrery preset (SAI-150 AC8): the short form
   * `sai.direct({ scene: "orrery", seed: 7n })` expands from
   * the installed descriptor to the same plan as the explicit
   * `sai.recipe("orrery", ...)` form. Pure local composition —
   * zero host calls; the expanded native document stays
   * Rust's to produce and validate.
   */
  async direct(intent: OrreryDirectIntent): Promise<OrreryPlan>;
  /**
   * Plan the evade-and-fall recipe (SAI-169): the brief form
   * `sai.direct({ scene: "rooftop", actor: "Lur",
   * action: "evade-and-fall", camera: "bullet-time",
   * look: "wet-night", duration: 6, constraints: [...] })`
   * expands from the installed descriptor to the same plan
   * as the explicit `sai.recipe("evade-and-fall", ...)` form.
   * Pure local composition — zero host calls.
   */
  async direct(intent: EvadeFallDirectIntent): Promise<EvadeFallPlan>;
  async direct(
    intent: DirectIntent | OrreryDirectIntent | EvadeFallDirectIntent,
    descriptor?: DescribeCard,
  ): Promise<AuthoringPlan | OrreryPlan | EvadeFallPlan> {
    if ("scene" in intent && intent.scene === "rooftop") {
      return planEvadeFallDirect(intent as EvadeFallDirectIntent);
    }
    if ("scene" in intent) {
      return planOrreryDirect(intent as OrreryDirectIntent, this.#orreryBinder());
    }
    return planDirect(intent as DirectIntent, descriptor as DescribeCard);
  }

  /**
   * Start an installed typed recipe (SAI-150): currently the
   * orrery preset. Unknown recipe names fail at planning,
   * offering the permitted choice. Pure until submission.
   */
  /**
   * Plan a bounded variant batch (SAI-151): the base recipe
   * once with an explicit id per delta, validated locally
   * (duplicate/invalid ids and over-cap lists fail before
   * any evaluation). Pure — zero host calls; the planned
   * wire document is what Rust's `evaluate_batch` consumes.
   * Axes products come from `batchFromAxes` the same way.
   */
  planBatch(input: BatchPlanInput): BatchRequestWire {
    return planBatch(input);
  }

  recipe(name: "evade-and-fall", params?: EvadeFallRecipeParams): EvadeFallPlan;
  recipe(name: string, params?: { seed?: Seed }): OrreryRecipeBuilder;
  recipe(name: string, params?: { seed?: Seed } | EvadeFallRecipeParams): OrreryRecipeBuilder | EvadeFallPlan {
    if (name === "evade-and-fall") {
      return evadeFallRecipe(params as EvadeFallRecipeParams);
    }
    if (name !== "orrery") {
      throw new SaiakeraPlanError(
        `unknown recipe "${name}"; permitted choices: orrery, evade-and-fall`,
      );
    }
    return orreryRecipe(params as { seed?: Seed }, this.#orreryBinder());
  }

  /**
   * Attach the `findBestTakes` facade to one fresh plan
   * before it freezes (SAI-152 AC5/AC7): a non-enumerable
   * method delegating once to `compare` with the plan
   * profile, so plan data and deep equality are unchanged.
   */
  #orreryBinder(): OrreryPlanBinder {
    const client = this;
    return (plan: OrreryPlan): void => {
      Object.defineProperty(plan, "findBestTakes", {
        value: (limit: number): Promise<CompareReportView> => client.compare(plan, { limit }),
        enumerable: false,
        writable: false,
        configurable: false,
      });
    };
  }

  /**
   * Evaluate one intent-aware camera comparison over an
   * installed orrery plan (SAI-152): the plan wire travels
   * in exactly one transport run (`compare -` on stdin) and
   * Rust returns the bounded report. Planning judges the
   * limit, image, goal and axis policies locally first;
   * engine refusals keep Rust's stable code. Review,
   * no-match and incomplete are returned values.
   */
  async compare(
    film: OrreryPlan,
    options: CompareOptionsInput = {},
    callOptions: CallOptions = {},
  ): Promise<CompareReportView> {
    const wire = planCompare(film, options);
    const request = { args: ["compare", "-"], stdin: JSON.stringify(wire) };
    const response = await this.#transport.run(
      callOptions.signal === undefined ? request : { ...request, signal: callOptions.signal },
    );
    if (response.exitCode === 0) {
      return parseCompareReport(parseJsonExact(response.stdout, "compare"));
    }
    const inputError = inputErrorFrom(response);
    if (inputError !== undefined) {
      throw inputError;
    }
    throw new SaiakeraTransportError(
      `compare failed with exit ${response.exitCode} and no structured error: ${excerpt(
        response.stderr || response.stdout,
      )}`,
    );
  }

  /**
   * Preview the decisive review stills of an installed
   * orrery plan (SAI-153): the plan wire travels in exactly
   * one transport run (`review -` on stdin) and Rust returns
   * the bounded report. With no `frames`, the eight
   * event-derived decisive stills come back as references;
   * an explicit ordered list returns exactly those frames,
   * deduplicated. `images` may draw and encode stills, but
   * no payload is ever attached. The report is retained on
   * this client for `inspect`.
   */
  async preview(
    film: OrreryPlan,
    options: ReviewOptionsInput = {},
    callOptions: CallOptions = {},
  ): Promise<ReviewReportView> {
    const wire = planPreview(film, options);
    const request = { args: ["review", "-"], stdin: JSON.stringify(wire) };
    const response = await this.#transport.run(
      callOptions.signal === undefined ? request : { ...request, signal: callOptions.signal },
    );
    if (response.exitCode === 0) {
      const report = parseReviewReport(parseJsonExact(response.stdout, "review preview"));
      this.#lastReview = report;
      return report;
    }
    const inputError = inputErrorFrom(response);
    if (inputError !== undefined) {
      throw inputError;
    }
    throw new SaiakeraTransportError(
      `review preview failed with exit ${response.exitCode} and no structured error: ${excerpt(
        response.stderr || response.stdout,
      )}`,
    );
  }

  /**
   * Resolve one still reference from the last preview this
   * client ran (SAI-153): a pure local read over the
   * retained report — draws nothing, mutates nothing.
   * Foreign and stale handles raise SaiakeraInputError with
   * Rust's codes, in Rust's order.
   */
  async inspect(reference: string): Promise<ReviewStillDetailView> {
    if (this.#lastReview === undefined) {
      throw new SaiakeraInputError(
        "foreign_review_reference",
        `still handle "${reference}" cannot be resolved: no preview has run on this client`,
      );
    }
    return inspectReviewRef(this.#lastReview, reference);
  }

  /**
   * Arrange the decisive events of an installed orrery plan
   * as an editable eight-panel storyboard (SAI-177): the
   * plan wire travels in exactly one transport run
   * (`storyboard -` on stdin) and Rust returns the bounded
   * image-free manifest with zero encodes. The board is
   * retained on this client for `editCaption`/`undoCaption`.
   */
  async board(
    film: OrreryPlan,
    options: StoryboardOptionsInput = {},
    callOptions: CallOptions = {},
  ): Promise<BoardManifestView> {
    const wire = planBoard(film, options);
    const request = { args: ["storyboard", "-"], stdin: JSON.stringify(wire) };
    const response = await this.#transport.run(
      callOptions.signal === undefined ? request : { ...request, signal: callOptions.signal },
    );
    if (response.exitCode === 0) {
      const manifest = parseBoardManifest(parseJsonExact(response.stdout, "storyboard board"));
      this.#lastBoard = boardEditState(manifest);
      return manifest;
    }
    const inputError = inputErrorFrom(response);
    if (inputError !== undefined) {
      throw inputError;
    }
    throw new SaiakeraTransportError(
      `storyboard board failed with exit ${response.exitCode} and no structured error: ${excerpt(
        response.stderr || response.stdout,
      )}`,
    );
  }

  /**
   * Publish the validated animatic range manifest of an
   * installed orrery plan (SAI-182): the plan wire travels
   * in exactly one transport run (`animatic -` on stdin)
   * and Rust returns the held ranges covering the film
   * exactly once, with zero encodes and zero draws. No
   * movie is encoded by this call.
   */
  async animatic(
    film: OrreryPlan,
    options: AnimaticOptionsInput = {},
    callOptions: CallOptions = {},
  ): Promise<AnimaticManifestView> {
    const wire = planAnimatic(film, options);
    const request = { args: ["animatic", "-"], stdin: JSON.stringify(wire) };
    const response = await this.#transport.run(
      callOptions.signal === undefined ? request : { ...request, signal: callOptions.signal },
    );
    if (response.exitCode === 0) {
      return parseAnimaticManifest(parseJsonExact(response.stdout, "animatic manifest"));
    }
    const inputError = inputErrorFrom(response);
    if (inputError !== undefined) {
      throw inputError;
    }
    throw new SaiakeraTransportError(
      `animatic manifest failed with exit ${response.exitCode} and no structured error: ${excerpt(
        response.stderr || response.stdout,
      )}`,
    );
  }

  /**
   * Encode the held stills of an installed orrery plan as a
   * labelled animatic movie at a new host path (SAI-182):
   * exactly one transport run (`animatic - OUTPUT.mp4`).
   * Rust validates the ranges first, materializes each
   * panel once and reuses its still — zero new scene
   * renders. The bounded report discloses retained frames
   * and never certifies continuous action; the movie bytes
   * stay at the named host path.
   */
  async animaticMovie(
    film: OrreryPlan,
    outputPath: string,
    options: AnimaticOptionsInput = {},
    callOptions: CallOptions = {},
  ): Promise<AnimaticReportView> {
    if (typeof outputPath !== "string" || outputPath.length === 0) {
      throw new SaiakeraInputError(
        "invalid_argument",
        "animaticMovie needs a non-empty output path on the host",
        "outputPath",
      );
    }
    const wire = planAnimatic(film, options);
    const request = { args: ["animatic", "-", outputPath], stdin: JSON.stringify(wire) };
    const response = await this.#transport.run(
      callOptions.signal === undefined ? request : { ...request, signal: callOptions.signal },
    );
    if (response.exitCode === 0) {
      return parseAnimaticReport(parseJsonExact(response.stdout, "animatic report"));
    }
    const inputError = inputErrorFrom(response);
    if (inputError !== undefined) {
      throw inputError;
    }
    throw new SaiakeraTransportError(
      `animatic encode failed with exit ${response.exitCode} and no structured error: ${excerpt(
        response.stderr || response.stdout,
      )}`,
    );
  }

  /**
   * Measure whether the native finish changes subject
   * visibility at the same shot samples (SAI-192): the
   * typed request travels in exactly one transport run
   * (`finish -` on stdin) and Rust returns the judged
   * report — verdicts, counts, full evidence keys and the
   * Director summary. The same request runs through the
   * `finish-visibility` MCP recipe, so every transport
   * agrees; a refusal keeps Rust's stable code (for
   * example `incomplete_finish_attribution` for an empty
   * revision, `incomplete_frame_coverage` for an empty
   * series, `invalid_tolerance` for a negative one).
   * A non-finite `tolerancePct` or `requiredSamples`
   * (SAI-220) refuses locally before any transport run:
   * JSON cannot carry `NaN` or infinity (`null` on the wire,
   * which Rust reads as the absent default), so without the
   * guard the request would silently certify under defaults
   * the caller never chose. The local codes mirror the ones
   * Rust returns for the same ill-typed field.
   */
  async finishVisibility(
    options: FinishVisibilityOptionsInput = {},
    callOptions: CallOptions = {},
  ): Promise<FinishVisibilityReport> {
    if (options.tolerancePct !== undefined && !Number.isFinite(options.tolerancePct)) {
      throw new SaiakeraInputError(
        "invalid_tolerance",
        "finishVisibility tolerancePct must be finite; JSON cannot carry NaN or Infinity to the engine",
        "tolerance_pct",
      );
    }
    if (options.requiredSamples !== undefined && !Number.isFinite(options.requiredSamples)) {
      throw new SaiakeraInputError(
        "invalid_input",
        "finishVisibility requiredSamples must be finite; JSON cannot carry NaN or Infinity to the engine",
        "required_samples",
      );
    }
    const wire = planFinishVisibility(options);
    const request = { args: ["finish", "-"], stdin: JSON.stringify(wire) };
    const response = await this.#transport.run(
      callOptions.signal === undefined ? request : { ...request, signal: callOptions.signal },
    );
    if (response.exitCode === 0) {
      return parseFinishVisibilityReport(
        parseJsonExact(response.stdout, "finish-visibility report"),
      );
    }
    const inputError = inputErrorFrom(response);
    if (inputError !== undefined) {
      throw inputError;
    }
    throw new SaiakeraTransportError(
      `finish-visibility report failed with exit ${response.exitCode} and no structured error: ${excerpt(
        response.stderr || response.stdout,
      )}`,
    );
  }

  /**
   * Edit one caption of the retained board (SAI-177): a pure
   * local mirror of Rust's edit — same checks, same order,
   * same codes. Draws nothing, encodes nothing and approves
   * no take. Returns the live board view.
   */
  editCaption(
    panel: number,
    caption: string,
    expectedBoardRevision: string,
  ): BoardViewView {
    if (this.#lastBoard === undefined) {
      throw new SaiakeraInputError(
        "board_not_built",
        "caption cannot be edited: no board has run on this client",
      );
    }
    this.#lastBoard = editBoardCaption(
      this.#lastBoard,
      panel,
      caption,
      expectedBoardRevision,
    );
    return this.#lastBoard.board;
  }

  /**
   * Undo the last caption edit of the retained board
   * (SAI-177): restores the caption and the earlier board
   * revision locally; still identities never change.
   */
  undoCaption(expectedBoardRevision: string): BoardViewView {
    if (this.#lastBoard === undefined) {
      throw new SaiakeraInputError(
        "board_not_built",
        "caption cannot be undone: no board has run on this client",
      );
    }
    this.#lastBoard = undoBoardCaption(this.#lastBoard, expectedBoardRevision);
    return this.#lastBoard.board;
  }

  /**
   * Start the explicit film composition (SAI-147 AC8): chain
   * `.scene(...)` calls on the returned immutable builder, then
   * `.plan()` or `.toFilmDocument()`. Pure until submission.
   */
  film(intent: FilmIntent, descriptor?: DescribeCard): FilmBuilder {
    return new FilmBuilder(
      intent,
      [],
      descriptor?.revision ?? "unbound",
      descriptor?.cache_key ?? null,
    );
  }

  /**
   * Submit an authored plan to the engine (Rust stays
   * authoritative). Clock-range and rehearsal plans run through
   * the existing typed calls; film plans compile to a Film
   * document for the caller to persist and submit through the
   * CLI/MCP film surfaces, where Rust validates it.
   */
  async submitPlan(
    plan: AuthoringPlan,
    options: CallOptions = {},
  ): Promise<ClockRangeResult | ModulesReport | FilmDocument> {
    if (plan.root.kind === "film") {
      const builder = new FilmBuilder(
        plan.root.film,
        [...plan.root.scenes],
        plan.recipeVersion,
        plan.descriptorCacheKey,
        plan.root.look ?? null,
      );
      return builder.toFilmDocument();
    }
    if (plan.operation === "clock-range") {
      return this.clockRange(
        {
          start: montageFrame(Number(plan.args["start"])),
          end: montageFrame(Number(plan.args["end"])),
        },
        options,
      );
    }
    if (plan.operation === "rehearsal") {
      const seedRaw = plan.args["seed"];
      const frameRaw = plan.args["frame"];
      return this.measureModules(String(plan.args["scene"]), {
        ...options,
        ...(seedRaw === undefined ? {} : { seed: seedFromWire(String(seedRaw)) }),
        ...(frameRaw === undefined ? {} : { frame: worldFrame(Number(frameRaw)) }),
      });
    }
    throw new SaiakeraPlanError(
      `no installed submission path for operation "${plan.operation}"; planning is supported, submission is not yet wired for it`,
    );
  }

  /** The published JSON Schema map (`schema`), keyed by contract name. */
  async schemas(options: CallOptions = {}): Promise<Record<string, unknown>> {
    return this.#runOk(["schema"], "schema", options.signal);
  }

  /**
   * Read a bounded montage range of a film's clock in one domain
   * call: ordered montage/local/world rows plus declared pauses,
   * drawing nothing. Bounds and emptiness are Rust's call; an
   * invalid range throws SaiakeraInputError with Rust's code.
   *
   * Over MCP the same reading is two business calls (SAI-201):
   * first a bounded discovery answer -- the film projection,
   * or a topic/describe report naming `film_revision` and
   * `selected_take_id`, at most 2048 compact bytes -- binds
   * the effective revision (see `filmClockBinding`), then
   * `saiakera_read_clock_range` presents it as `base_revision`.
   * No full discovery sweep and no frame is needed. This CLI
   * method resolves the film file itself, so it needs neither.
   */
  async clockRange(
    range: { start: MontageFrame; end: MontageFrame },
    options: ClockRangeOptions = {},
  ): Promise<ClockRangeResult> {
    const filmPath = options.filmPath ?? this.#filmPath;
    if (filmPath === undefined) {
      throw new SaiakeraTransportError(
        "clockRange needs a film document path (per-call filmPath or client default)",
      );
    }
    const value = await this.#runOk(
      ["clock-range", filmPath, String(frameNumber(range.start)), String(frameNumber(range.end))],
      "clock-range",
      options.signal,
    );
    const selectedRaw = value["selected_take_id"];
    const selectedTakeId: TakeId | null =
      selectedRaw === null || selectedRaw === undefined ? null : takeId(String(selectedRaw));
    const wireRevision = stringField(value, "revision", "clock-range envelope");
    const rowsRaw = value["rows"];
    const pausesRaw = value["pauses"];
    if (!Array.isArray(rowsRaw) || !Array.isArray(pausesRaw)) {
      throw new SaiakeraTransportError("clock-range envelope is missing rows/pauses arrays");
    }
    const rows: ClockRangeRowView[] = rowsRaw.map((row) => {
      const record = row as Record<string, unknown>;
      return {
        montage: montageFrame(numberField(record, "montage", "clock-range row")),
        shot: shotId(stringField(record, "shot", "clock-range row")),
        local: localFrame(numberField(record, "local", "clock-range row")),
        world: worldFrame(numberField(record, "world", "clock-range row")),
      };
    });
    const pauses: ClockPauseView[] = pausesRaw.map((pause) => {
      const record = pause as Record<string, unknown>;
      return {
        shot: shotId(stringField(record, "shot", "clock pause")),
        start: montageFrame(numberField(record, "start", "clock pause")),
        end: montageFrame(numberField(record, "end", "clock pause")),
        world: worldFrame(numberField(record, "world", "clock pause")),
      };
    });
    return {
      schema: "saiakera.film.clock-range.v1",
      film: filmId(stringField(value, "film", "clock-range envelope")),
      // The CLI resolves the file's own assembly: no take is
      // selected, so effective and base revision coincide. A
      // take-aware transport names an effective revision whose
      // base it does not publish; say so with null.
      baseRevision: selectedTakeId === null ? baseRevision(wireRevision) : null,
      effectiveRevision: effectiveRevision(wireRevision),
      selectedTakeId,
      start: montageFrame(numberField(value, "start", "clock-range envelope")),
      end: montageFrame(numberField(value, "end", "clock-range envelope")),
      rows,
      pauses,
    };
  }

  /**
   * Measure a modules Assembly scene. Exit 0 (passed) and exit 2
   * (valid negative observation) both return the typed report;
   * exit 1 throws SaiakeraInputError. A measured failure is never
   * retried as a transport failure.
   */
  async measureModules(
    scenePath: string,
    options: MeasureModulesOptions = {},
  ): Promise<ModulesReport> {
    const args = ["modules", scenePath];
    if (options.seed !== undefined) {
      args.push(`--seed=${seedToWire(options.seed)}`);
    }
    if (options.frame !== undefined) {
      args.push(`--frame=${frameNumber(options.frame)}`);
    }
    const response = await this.#run(args, options.signal);
    if (response.exitCode === 0 || response.exitCode === 2) {
      return parseJsonExact(response.stdout, "modules") as unknown as ModulesReport;
    }
    const inputError = inputErrorFrom(response);
    if (inputError !== undefined) {
      throw inputError;
    }
    throw new SaiakeraTransportError(
      `modules failed with exit ${response.exitCode} and no structured error: ${excerpt(response.stderr || response.stdout)}`,
    );
  }

  #jobsDirOrThrow(options: JobCallOptions): string {
    const dir = options.jobsDir ?? this.#jobsDir;
    if (dir === undefined) {
      throw new SaiakeraTransportError(
        "a job call needs a jobs store directory (per-call jobsDir or client default)",
      );
    }
    return dir;
  }

  #jobCommonFlags(options: JobCallOptions): string[] {
    const flags: string[] = [];
    if (options.client !== undefined) {
      flags.push(`--client=${options.client}`);
    }
    if (options.cap !== undefined) {
      flags.push(`--cap=${options.cap.amount}:${options.cap.unit}`);
    }
    if (options.date !== undefined) {
      flags.push(`--date=${options.date}`);
    }
    return flags;
  }

  /**
   * Submit a local render job intention (SAI-159). Without
   * `run` the job is only reserved (`accepted`); with it the
   * render runs locally to completion in the same call and the
   * result carries its handle and receipt. Replaying the same
   * intention returns the existing job; a changed input under
   * the same idempotency key throws SaiakeraInputError with
   * Rust's `idempotency_conflict` code. No remote or paid call
   * ever occurs.
   */
  async submitJob(
    submission: JobSubmission,
    options: JobCallOptions & { run?: boolean } = {},
  ): Promise<JobSubmitResult> {
    // SAI-252/SAI-260: the generative seed field is refused
    // whole, before any transport run, with the stable
    // `seed_out_of_range` code (Rust re-checks at parse).
    // The flag set follows the declared domain exactly: a
    // media input sends steps/width/height/seed and never a
    // cinematic flag; a cinematic input sends the view clock
    // and never a seed; a legacy flat input keeps the
    // pre-union flag shape (the legacy adapter on the wire).
    const input = submission.input;
    const refuseSeed = (value: unknown): void => {
      if (
        value !== undefined &&
        (!Number.isSafeInteger(value) ||
          (value as number) < 0 ||
          BigInt(value as number) > EXECUTABLE_SEED_MAX)
      ) {
        throw new SaiakeraInputError(
          "seed_out_of_range",
          `seed ${String(value)} exceeds the v1 executable range 0..=${EXECUTABLE_SEED_MAX} (generative seed field); exact u64 seeds stay valid in graph authoring and validation, but submission needs a seed within 0..=${EXECUTABLE_SEED_MAX} — nothing was submitted`,
          "seed",
        );
      }
    };
    let domainFlags: string[];
    if ("kind" in input && input.kind === "media") {
      refuseSeed(input.seed);
      domainFlags = [
        `--steps=${input.steps}`,
        `--width=${input.widthPx}`,
        `--height=${input.heightPx}`,
        `--seed=${input.seed}`,
      ];
    } else if ("kind" in input && input.kind === "cinematic") {
      domainFlags = [
        `--frame=${input.frame}`,
        `--count=${input.count}`,
        `--fps=${input.fps}`,
        `--end-cm=${input.endCm}`,
      ];
    } else {
      const legacy = input as JobLegacyInput;
      refuseSeed(legacy.seed);
      domainFlags = [
        `--frame=${legacy.frame}`,
        `--count=${legacy.count}`,
        `--fps=${legacy.fps}`,
        `--end-cm=${legacy.endCm}`,
        ...(legacy.seed === undefined ? [] : [`--seed=${legacy.seed}`]),
      ];
    }
    const dir = this.#jobsDirOrThrow(options);
    const args = [
      "job",
      "submit",
      dir,
      `--backend=${submission.backend}`,
      `--base-revision=${submission.baseRevision}`,
      `--idempotency-key=${submission.idempotencyKey}`,
      ...domainFlags,
      `--quota=${submission.quota.amount}:${submission.quota.unit}`,
      `--expires=${submission.expiresOn}`,
      ...this.#jobCommonFlags(options),
    ];
    if (options.run === true) {
      args.push("--run");
    }
    const value = await this.#runOk(args, "job submit", options.signal);
    return jobSubmitFromWire(value);
  }

  /**
   * Execute or resume one local job by id (SAI-159): an
   * interrupted attempt reconciles its durable draft/artifact
   * instead of duplicating work, and completing one replays
   * its receipt. A live claim by another worker throws with
   * Rust's `job_running` code until reconciled.
   */
  async runJob(jobId: string, options: JobCallOptions = {}): Promise<JobSubmitResult> {
    const dir = this.#jobsDirOrThrow(options);
    const value = await this.#runOk(
      ["job", "run", dir, jobId, ...this.#jobCommonFlags(options)],
      "job run",
      options.signal,
    );
    return jobSubmitFromWire(value);
  }

  /** Status of one local job by id (SAI-159), owner grant required. */
  async jobStatus(jobId: string, options: JobCallOptions = {}): Promise<JobStatusView> {
    const dir = this.#jobsDirOrThrow(options);
    const value = await this.#runOk(
      ["job", "status", dir, jobId, ...this.#jobCommonFlags(options)],
      "job status",
      options.signal,
    );
    return jobViewFromWire(value);
  }

  /**
   * Explicitly cancel one local job (SAI-159). Repeated
   * cancellation is safe (`applied: false`); a grant held for
   * status alone throws with Rust's `permiso_denegado` code.
   */
  async cancelJob(
    jobId: string,
    reason: string,
    options: JobCallOptions = {},
  ): Promise<JobCancelResult> {
    const dir = this.#jobsDirOrThrow(options);
    const value = await this.#runOk(
      ["job", "cancel", dir, jobId, `--reason=${reason}`, ...this.#jobCommonFlags(options)],
      "job cancel",
      options.signal,
    );
    const jobRaw = value["job"];
    if (typeof jobRaw !== "object" || jobRaw === null) {
      throw new SaiakeraTransportError("job cancel envelope is missing its job view");
    }
    return {
      job: jobViewFromWire(jobRaw as Record<string, unknown>),
      applied: value["applied"] === true,
    };
  }

  /**
   * One bounded page of the adopted local ComfyUI catalog
   * (SAI-227): `media catalog search`. The report carries the
   * canonical catalog revision, totals and next offset;
   * declared-but-missing requirements appear as entries with
   * observed/installed false plus bounded diagnostics. A
   * stale `expectedRevision` throws SaiakeraInputError with
   * Rust's `comfy_catalog_stale` code.
   */
  async comfyCatalogSearch(
    options: ComfyCatalogSearchOptions = {},
  ): Promise<ComfyCatalogSearchReport> {
    const args = ["media", "catalog", "search"];
    if (options.query !== undefined) args.push(`--query=${options.query}`);
    if (options.kind !== undefined) args.push(`--kind=${options.kind}`);
    if (options.limit !== undefined) args.push(`--limit=${options.limit}`);
    if (options.offset !== undefined) args.push(`--offset=${options.offset}`);
    args.push(...this.#comfyCatalogFlags(options));
    const value = await this.#runOk(args, "media catalog search", options.signal);
    return value as unknown as ComfyCatalogSearchReport;
  }

  /**
   * One resource card of the adopted local ComfyUI catalog
   * (SAI-227): `media catalog describe ID`. Raw server type
   * strings (unknown custom types included) are preserved
   * verbatim; an unobserved id throws SaiakeraInputError with
   * Rust's `comfy_node_unavailable` code.
   */
  async comfyCatalogDescribe(
    id: string,
    options: ComfyCatalogOptions = {},
  ): Promise<ComfyCatalogDescribeReport> {
    const args = [
      "media",
      "catalog",
      "describe",
      id,
      ...this.#comfyCatalogFlags(options),
    ];
    const value = await this.#runOk(args, "media catalog describe", options.signal);
    return value as unknown as ComfyCatalogDescribeReport;
  }

  /**
   * Validate one composed graph file (or `-` is not accepted
   * here; pass a path) against the adopted endpoint's
   * authoritative catalog revision (SAI-228): `media prompt
   * validate PATH`. Validation is a read-only authoring
   * check — nothing is submitted or executed. The report is
   * data: `valid` false carries bounded diagnostics; a stale
   * `expectedRevision` throws SaiakeraInputError with Rust's
   * `comfy_prompt_stale` code.
   */
  async comfyValidatePrompt(
    workflowPath: string,
    options: ComfyPromptValidateOptions = {},
  ): Promise<ComfyPromptValidationReport> {
    const args = ["media", "prompt", "validate", workflowPath];
    if (options.expectedRevision !== undefined) {
      args.push(`--expected-revision=${options.expectedRevision}`);
    }
    if (options.endpoint !== undefined) {
      args.push(`--endpoint=${options.endpoint}`);
    }
    const value = await this.#runOk(args, "media prompt validate", options.signal);
    return value as unknown as ComfyPromptValidationReport;
  }

  /**
   * Import one API prompt or visual workflow file into a
   * preserved-source blueprint (SAI-229): `media blueprint
   * import PATH`. Nothing is submitted or executed; the
   * record carries the compiled prompt, explicit ports and
   * declared requirements beside the verbatim source.
   * Unsupported frontend-only behavior throws
   * SaiakeraInputError with Rust's stable code (all bounded
   * diagnostics joined in the message).
   */
  async comfyBlueprintImport(
    documentPath: string,
    options: ComfyBlueprintImportOptions = {},
  ): Promise<ComfyBlueprint> {
    const args = ["media", "blueprint", "import", documentPath];
    if (options.kind !== undefined) args.push(`--kind=${options.kind}`);
    args.push(...this.#comfyBlueprintCatalogFlags(options));
    const value = await this.#runOk(args, "media blueprint import", options.signal);
    return value as unknown as ComfyBlueprint;
  }

  /**
   * Compose two imported blueprint records through explicit
   * named ports (SAI-229): `media blueprint compose LEFT
   * RIGHT --names=left,right [--connect=...]`. Ids remap to
   * stable fragment-prefixed forms; both sources stay
   * retained in the manifest beside the executable prompt.
   */
  async comfyBlueprintCompose(
    leftPath: string,
    rightPath: string,
    options: ComfyBlueprintComposeOptions,
  ): Promise<ComfyComposedBlueprint> {
    const args = [
      "media",
      "blueprint",
      "compose",
      leftPath,
      rightPath,
      `--names=${options.names[0]},${options.names[1]}`,
    ];
    if (options.connections !== undefined && options.connections.length > 0) {
      const list = options.connections
        .map(
          (connection) =>
            `${connection.from_fragment}:${connection.from_port}>${connection.to_fragment}:${connection.to_node_id}.${connection.to_input}`,
        )
        .join(",");
      args.push(`--connect=${list}`);
    }
    args.push(...this.#comfyBlueprintCatalogFlags(options));
    const value = await this.#runOk(args, "media blueprint compose", options.signal);
    return value as unknown as ComfyComposedBlueprint;
  }

  /** Shared SAI-229 blueprint catalog flags. */
  #comfyBlueprintCatalogFlags(options: ComfyBlueprintCatalogOptions): string[] {
    if (options.catalogPath !== undefined && options.catalogNone === true) {
      throw new SaiakeraInputError(
        "comfy_blueprint_invalid_source",
        "catalogPath and catalogNone are mutually exclusive; pass one catalog source",
      );
    }
    const flags: string[] = [];
    if (options.catalogNone === true) flags.push("--catalog=none");
    else if (options.catalogPath !== undefined) flags.push(`--catalog=${options.catalogPath}`);
    if (options.expectedRevision !== undefined) {
      flags.push(`--expected-revision=${options.expectedRevision}`);
    }
    if (options.endpoint !== undefined) flags.push(`--endpoint=${options.endpoint}`);
    if (options.timeoutMs !== undefined) flags.push(`--timeout-ms=${options.timeoutMs}`);
    return flags;
  }

  /**
   * Describe one versioned media recipe with readiness
   * (SAI-231): `media recipe describe`. The report carries
   * the typed descriptor (capability named apart from the
   * recipe) plus ready/blocked/unknown readiness under the
   * observed catalog — nothing is installed or run. With
   * `catalogNone` readiness stays `unknown`; an unknown
   * recipe id throws `comfy_recipe_unknown`.
   */
  async comfyRecipeDescribe(
    options: ComfyRecipeDescribeOptions = {},
  ): Promise<MediaRecipeDescribeReport> {
    const args = ["media", "recipe", "describe"];
    if (options.recipeId !== undefined) args.push(`--recipe=${options.recipeId}`);
    if (options.model !== undefined) args.push(`--model=${options.model}`);
    args.push(...this.#comfyRecipeCatalogFlags(options));
    if (options.authorized !== undefined && options.authorized.length > 0) {
      args.push(`--authorized=${options.authorized.join(",")}`);
    }
    const value = await this.#runOk(args, "media recipe describe", options.signal);
    return value as unknown as MediaRecipeDescribeReport;
  }

  /**
   * Compile one typed recipe request into the declarative
   * digest-bound plan (SAI-231): `media recipe plan`. A
   * missing model throws `comfy_model_missing`, a stale
   * expected revision `comfy_prompt_stale`, and a paid node
   * class in use without authorization
   * `comfy_recipe_paid_node_unauthorized` — all before
   * anything is compiled or submitted.
   */
  async comfyRecipePlan(
    request: MediaRecipeRequestInput,
    options: ComfyRecipePlanOptions = {},
  ): Promise<ComfyRecipePlan> {
    // SAI-245: the v1 executable seed bound is refused here,
    // before any transport run (Rust re-checks at compile).
    assertExecutableRecipeSeed(request.seed);
    const args = [
      "media",
      "recipe",
      "plan",
      `--prompt=${request.prompt}`,
      `--model=${request.model}`,
    ];
    if (options.recipeId !== undefined) args.push(`--recipe=${options.recipeId}`);
    // An empty negative prompt is Rust's default; it travels
    // omitted because the CLI refuses empty flag values.
    if (request.negativePrompt !== undefined && request.negativePrompt.length > 0) {
      args.push(`--negative=${request.negativePrompt}`);
    }
    if (request.seed !== undefined) args.push(`--seed=${request.seed}`);
    if (request.steps !== undefined) args.push(`--steps=${request.steps}`);
    if (request.cfg !== undefined) args.push(`--cfg=${request.cfg}`);
    if (request.width !== undefined) args.push(`--width=${request.width}`);
    if (request.height !== undefined) args.push(`--height=${request.height}`);
    args.push(...this.#comfyRecipeCatalogFlags(options));
    if (options.expectedRevision !== undefined) {
      args.push(`--expected-revision=${options.expectedRevision}`);
    }
    if (request.authorized !== undefined && request.authorized.length > 0) {
      args.push(`--authorized=${request.authorized.join(",")}`);
    }
    if (request.runtimeLockDigest !== undefined) {
      args.push(`--runtime-lock-digest=${request.runtimeLockDigest}`);
    }
    const value = await this.#runOk(args, "media recipe plan", options.signal);
    return value as unknown as ComfyRecipePlan;
  }

  /**
   * Execute one compiled recipe plan through the existing
   * job store (SAI-231): `media recipe run PLAN DIR ...`.
   * Rust re-validates the plan before any effect — a stale
   * plan throws `comfy_recipe_stale_plan`, a missing model
   * `comfy_model_missing`, an unauthorized paid node
   * `comfy_recipe_paid_node_unauthorized`, each with no store
   * writes and no submission. A passing run publishes the
   * verified artifact with its receipt plus comfy evidence,
   * exactly like `comfySubmitImage`. `planPath` is the exact
   * file `media recipe plan` emitted: a plan object
   * round-tripped through JSON here loses exact-number
   * typing (protectBigIntegers) and Rust refuses it at
   * decode instead of guessing.
   */
  async comfyRecipeRun(
    planPath: string,
    request: ComfyRecipeRunRequest,
    options: ComfyRecipeRunOptions = {},
  ): Promise<ComfyRecipeRunResult> {
    const dir = this.#jobsDirOrThrow(options);
    const args = [
      "media",
      "recipe",
      "run",
      planPath,
      dir,
      `--idempotency-key=${request.idempotencyKey}`,
      `--expires=${request.expiresOn}`,
      ...(request.quota !== undefined
        ? [`--quota=${request.quota.amount}:${request.quota.unit}`]
        : []),
      ...this.#jobCommonFlags(options),
      ...this.#comfyRecipeCatalogFlags(options),
      ...(options.authorized !== undefined && options.authorized.length > 0
        ? [`--authorized=${options.authorized.join(",")}`]
        : []),
      ...(options.pollMs !== undefined ? [`--poll-ms=${options.pollMs}`] : []),
      ...(options.pollTimeoutMs !== undefined
        ? [`--poll-timeout-ms=${options.pollTimeoutMs}`]
        : []),
    ];
    const runRequest =
      options.signal === undefined ? { args } : { args, signal: options.signal };
    const response = await this.#transport.run(runRequest);
    if (response.exitCode === 0) {
      const value = parseJsonExact(response.stdout, "media recipe run");
      const base = jobSubmitFromWire(value);
      const recipeRaw = value["recipe"];
      if (typeof recipeRaw !== "object" || recipeRaw === null) {
        throw new SaiakeraTransportError(
          "media recipe run envelope is missing its recipe identity block",
        );
      }
      const recipe = recipeRaw as Record<string, unknown>;
      const comfyRaw = value["comfy"];
      return {
        recipe: {
          schema: stringField(recipe, "schema", "recipe run recipe"),
          recipeId: stringField(recipe, "recipe_id", "recipe run recipe"),
          recipeVersion: stringField(recipe, "recipe_version", "recipe run recipe"),
          capability: stringField(recipe, "capability", "recipe run recipe"),
          planDigest: stringField(recipe, "plan_digest", "recipe run recipe"),
        },
        ...base,
        ...(comfyRaw === undefined || comfyRaw === null
          ? {}
          : { comfy: comfyRaw as ComfyEvidence }),
      };
    }
    const inputError = inputErrorFrom(response);
    if (inputError !== undefined) {
      throw inputError;
    }
    throw new SaiakeraTransportError(
      `media recipe run failed with exit ${response.exitCode} and no structured error: ${excerpt(response.stderr || response.stdout)}`,
    );
  }

  /** Shared SAI-231 recipe catalog flags. */
  #comfyRecipeCatalogFlags(options: ComfyRecipeCatalogOptions): string[] {
    if (options.catalogPath !== undefined && options.catalogNone === true) {
      throw new SaiakeraInputError(
        "comfy_recipe_invalid_request",
        "catalogPath and catalogNone are mutually exclusive; pass one catalog source",
      );
    }
    const flags: string[] = [];
    if (options.catalogNone === true) flags.push("--catalog=none");
    else if (options.catalogPath !== undefined) flags.push(`--catalog=${options.catalogPath}`);
    if (options.endpoint !== undefined) flags.push(`--endpoint=${options.endpoint}`);
    if (options.timeoutMs !== undefined) flags.push(`--timeout-ms=${options.timeoutMs}`);
    return flags;
  }

  /**
   * Plan a private headless ComfyUI installation
   * read-only (SAI-232): `media install plan`. The
   * report observes the pinned comfy-cli (version plus
   * install help) and uv, and digests the approved
   * minimal profile, budgets and target store; a
   * missing tool or an unpinned comfy-cli degrades the
   * plan (`status: "degraded"`) with named unknowns
   * instead of failing. Applying the plan stays on the
   * CLI maintenance surface (`media install apply
   * --maintenance-grant --plan-digest=...`).
   */
  async comfyInstallPlan(
    options: ComfyInstallPlanOptions = {},
  ): Promise<ComfyInstallPlan> {
    const args = ["media", "install", "plan"];
    if (options.cachePath !== undefined) args.push(`--cache=${options.cachePath}`);
    if (options.comfyCliPath !== undefined) args.push(`--comfy-cli=${options.comfyCliPath}`);
    if (options.uvPath !== undefined) args.push(`--uv=${options.uvPath}`);
    if (options.downloadBudgetBytes !== undefined) {
      args.push(`--download-budget=${options.downloadBudgetBytes}`);
    }
    if (options.diskBudgetBytes !== undefined) {
      args.push(`--disk-budget=${options.diskBudgetBytes}`);
    }
    if (options.timeoutMs !== undefined) args.push(`--timeout-ms=${options.timeoutMs}`);
    const value = await this.#runOk(args, "media install plan", options.signal);
    return value as unknown as ComfyInstallPlan;
  }

  /**
   * Report the private ComfyUI store read-only
   * (SAI-232): `media install status`. An empty store
   * reports `installed: false` — the CPU baseline needs
   * no Python to stay usable. Rollback stays on the CLI
   * maintenance surface.
   */
  async comfyInstallStatus(
    options: ComfyInstallStatusOptions = {},
  ): Promise<ComfyInstallStatus> {
    const args = ["media", "install", "status"];
    if (options.cachePath !== undefined) args.push(`--cache=${options.cachePath}`);
    const value = await this.#runOk(args, "media install status", options.signal);
    return value as unknown as ComfyInstallStatus;
  }

  /**
   * Inspect one existing artifact's media provenance
   * (SAI-247): `provenance PATH --summary [...]`. The
   * bounded summary carries every field's own attribution
   * (measured over the inspected bytes, declared by the
   * artifact or a supplied receipt, observed_historical
   * from a lock/provision capture, or explicit unknown),
   * the report seal, and `cinematic_approval: false`
   * always. A missing artifact throws SaiakeraInputError
   * with Rust's `provenance_artifact_unreadable` code.
   * Read-only: nothing is generated, written or approved.
   */
  async mediaProvenance(
    artifactPath: string,
    options: MediaProvenanceOptions = {},
  ): Promise<ProvenanceSurfaceSummary> {
    const args = ["provenance", artifactPath, "--summary"];
    if (options.receiptPath !== undefined) args.push(`--receipt=${options.receiptPath}`);
    if (options.runtimeLockPath !== undefined) {
      args.push(`--runtime-lock=${options.runtimeLockPath}`);
    }
    if (options.provisionReceiptPath !== undefined) {
      args.push(`--provision-receipt=${options.provisionReceiptPath}`);
    }
    if (options.modelDigest !== undefined) {
      args.push(`--model-digest=${options.modelDigest}`);
    }
    if (options.installedModelPath !== undefined) {
      args.push(`--installed-model=${options.installedModelPath}`);
    }
    if (options.visualStatus !== undefined) args.push(`--visual=${options.visualStatus}`);
    if (options.visualDetail !== undefined) {
      args.push(`--visual-detail=${options.visualDetail}`);
    }
    if (options.visualEvaluator !== undefined) {
      args.push(`--visual-evaluator=${options.visualEvaluator}`);
    }
    const value = await this.#runOk(args, "provenance", options.signal);
    return value as unknown as ProvenanceSurfaceSummary;
  }

  /**
   * Submit and execute one composed image graph through the
   * existing job store (SAI-228 over SAI-225): `media image
   * DIR ... --workflow=-` with the exact graph document on
   * stdin. Quota, idempotency, grants and scoped cancellation
   * are the job contract's; an ambiguous submit reconciles by
   * deterministic client id instead of resending. The v1 seed
   * cap (0..=65535, generative seed field since SAI-252) is
   * refused here, before any transport run, with the stable
   * `seed_out_of_range` code (SAI-245) — never rounded, never
   * truncated; Rust re-checks the same bound as the executing
   * authority.
   */
  async comfySubmitImage(
    request: ComfyImageSubmitRequest,
    options: ComfyImageSubmitOptions = {},
  ): Promise<ComfyImageSubmitResult> {
    if (request.seed !== undefined) {
      assertExecutableSeed(request.seed);
    }
    const dir = this.#jobsDirOrThrow(options);
    const args = [
      "media",
      "image",
      dir,
      `--prompt=${request.prompt}`,
      ...(request.negative !== undefined ? [`--negative=${request.negative}`] : []),
      ...(request.model !== undefined ? [`--model=${request.model}`] : []),
      ...(request.seed !== undefined ? [`--seed=${seedToWire(request.seed)}`] : []),
      ...(request.steps !== undefined ? [`--steps=${request.steps}`] : []),
      ...(request.cfg !== undefined ? [`--cfg=${request.cfg}`] : []),
      ...(request.width !== undefined ? [`--width=${request.width}`] : []),
      ...(request.height !== undefined ? [`--height=${request.height}`] : []),
      `--idempotency-key=${request.idempotencyKey}`,
      `--expires=${request.expiresOn}`,
      ...(request.quota !== undefined
        ? [`--quota=${request.quota.amount}:${request.quota.unit}`]
        : []),
      ...this.#jobCommonFlags(options),
      ...(options.endpoint !== undefined ? [`--endpoint=${options.endpoint}`] : []),
      ...(options.timeoutMs !== undefined ? [`--timeout-ms=${options.timeoutMs}`] : []),
      ...(options.pollMs !== undefined ? [`--poll-ms=${options.pollMs}`] : []),
      ...(options.pollTimeoutMs !== undefined
        ? [`--poll-timeout-ms=${options.pollTimeoutMs}`]
        : []),
      "--workflow=-",
    ];
    const runRequest =
      options.signal === undefined
        ? { args, stdin: request.workflowJson }
        : { args, stdin: request.workflowJson, signal: options.signal };
    const response = await this.#transport.run(runRequest);
    if (response.exitCode === 0) {
      const value = parseJsonExact(response.stdout, "media image");
      const base = jobSubmitFromWire(value);
      const comfyRaw = value["comfy"];
      return {
        ...base,
        ...(comfyRaw === undefined || comfyRaw === null
          ? {}
          : { comfy: comfyRaw as ComfyEvidence }),
      };
    }
    const inputError = inputErrorFrom(response);
    if (inputError !== undefined) {
      throw inputError;
    }
    throw new SaiakeraTransportError(
      `media image failed with exit ${response.exitCode} and no structured error: ${excerpt(response.stderr || response.stdout)}`,
    );
  }

  /** Shared SAI-227 catalog flags; lists travel comma-separated. */
  #comfyCatalogFlags(options: ComfyCatalogOptions): string[] {
    const flags: string[] = [];
    const csv = (flag: string, values?: string[]) => {
      if (values !== undefined && values.length > 0) {
        flags.push(`${flag}=${values.join(",")}`);
      }
    };
    if (options.expectedRevision !== undefined) {
      flags.push(`--expected-revision=${options.expectedRevision}`);
    }
    csv("--required-models", options.requiredModels);
    csv("--required-nodes", options.requiredNodes);
    csv("--required-node-packages", options.requiredNodePackages);
    csv("--authorized", options.authorized);
    if (options.endpoint !== undefined) {
      flags.push(`--endpoint=${options.endpoint}`);
    }
    return flags;
  }
}

/**
 * The generative seed field of a job view input (SAI-252), if
 * the wire carries one. `protectBigIntegers` quotes `"seed"`
 * values before parsing, so the field may arrive as a decimal
 * string; both forms must be a safe integer inside the v1
 * executable range — anything else is a transport contract
 * break, never a rounded value. Absent stays absent (cinematic
 * and legacy media inputs).
 */
function jobInputFromWire(inputRaw: Record<string, unknown>): JobInput {
  // SAI-260: the tagged domain forms parse by kind; a flat
  // object without one is the legacy v1 form, read exactly
  // as before (seed beside frame, or seedless pre-252).
  const kind = inputRaw["kind"];
  if (kind === "cinematic") {
    return {
      kind: "cinematic",
      frame: numberField(inputRaw, "frame", "job input"),
      count: numberField(inputRaw, "count", "job input"),
      fps: numberField(inputRaw, "fps", "job input"),
      endCm: numberField(inputRaw, "end_cm", "job input"),
    };
  }
  if (kind === "media") {
    // The seed crosses exact: `protectBigIntegers` quotes it,
    // so it arrives as decimal text, never as a bare number.
    const seedExact = seedFromField(inputRaw["seed"]);
    if (seedExact === undefined || seedExact > EXECUTABLE_SEED_MAX) {
      throw new SaiakeraTransportError(
        `job input seed ${String(inputRaw["seed"])} is outside the v1 executable range 0..=${EXECUTABLE_SEED_MAX}`,
      );
    }
    return {
      kind: "media",
      seed: Number(seedExact),
      steps: numberField(inputRaw, "steps", "job input"),
      widthPx: numberField(inputRaw, "width_px", "job input"),
      heightPx: numberField(inputRaw, "height_px", "job input"),
    };
  }
  if (kind !== undefined) {
    throw new SaiakeraTransportError(`job input declares unknown kind "${String(kind)}"`);
  }
  return {
    frame: numberField(inputRaw, "frame", "job input"),
    count: numberField(inputRaw, "count", "job input"),
    fps: numberField(inputRaw, "fps", "job input"),
    endCm: numberField(inputRaw, "end_cm", "job input"),
    ...jobSeedFromWire(inputRaw["seed"]),
  };
}

function jobSeedFromWire(value: unknown): { seed?: number } {
  if (value === undefined) return {};
  const exact = seedFromField(value);
  if (exact === undefined || exact > EXECUTABLE_SEED_MAX) {
    throw new SaiakeraTransportError(
      `job input seed ${String(value)} is outside the v1 executable range 0..=${EXECUTABLE_SEED_MAX}`,
    );
  }
  return { seed: Number(exact) };
}

function jobAmountFromWire(record: Record<string, unknown>, what: string): JobAmount {
  // The published Amount wire spells cantidad/unidad.
  const amount = record["cantidad"] ?? record["amount"];
  const unit = record["unidad"] ?? record["unit"];
  if (typeof amount !== "number" || typeof unit !== "string") {
    throw new SaiakeraTransportError(`${what} is missing its exact amount with unit`);
  }
  return { amount, unit };
}

function jobHandleFromWire(
  raw: Record<string, unknown>,
): JobArtifactHandleView {
  return {
    jobId: stringField(raw, "job_id", "artifact handle"),
    baseId: stringField(raw, "base_id", "artifact handle"),
    projectId: stringField(raw, "project_id", "artifact handle"),
    path: stringField(raw, "path", "artifact handle"),
    blake3Hex: stringField(raw, "blake3_hex", "artifact handle"),
    sizeBytes: numberField(raw, "size_bytes", "artifact handle"),
    generation: numberField(raw, "generation", "artifact handle"),
    expiresOn: stringField(raw, "expires_on", "artifact handle"),
  };
}

function jobReceiptFromWire(raw: Record<string, unknown>): JobReceiptView {
  return {
    jobId: stringField(raw, "job_id", "publication receipt"),
    baseId: stringField(raw, "base_id", "publication receipt"),
    projectId: stringField(raw, "project_id", "publication receipt"),
    blake3Hex: stringField(raw, "blake3_hex", "publication receipt"),
    sizeBytes: numberField(raw, "size_bytes", "publication receipt"),
    generation: numberField(raw, "generation", "publication receipt"),
  };
}

/** Map one wire job view (`saiakera.jobs-report.v1`) to its typed view. */
function jobViewFromWire(value: Record<string, unknown>): JobStatusView {
  const inputRaw = value["input"] as Record<string, unknown> | undefined;
  const quotaRaw = value["quota"] as Record<string, unknown> | undefined;
  if (inputRaw === undefined || quotaRaw === undefined) {
    throw new SaiakeraTransportError("job view is missing its input or quota");
  }
  const draftRaw = value["draft"] as Record<string, unknown> | undefined;
  const artifactRaw = value["artifact"] as Record<string, unknown> | undefined;
  const historyRaw = value["history"];
  if (!Array.isArray(historyRaw)) {
    throw new SaiakeraTransportError("job view is missing its history array");
  }
  return {
    schema: stringField(value, "schema", "job view"),
    jobId: stringField(value, "job_id", "job view"),
    baseId: stringField(value, "base_id", "job view"),
    state: stringField(value, "state", "job view") as JobStateName,
    generation: numberField(value, "generation", "job view"),
    projectId: stringField(value, "project_id", "job view"),
    owner: stringField(value, "owner", "job view"),
    idempotencyKey: stringField(value, "idempotency_key", "job view"),
    baseRevision: stringField(value, "base_revision", "job view"),
    backend: stringField(value, "backend", "job view"),
    input: jobInputFromWire(inputRaw),
    inputDigest: stringField(value, "input_digest", "job view"),
    quota: jobAmountFromWire(quotaRaw, "job quota"),
    expiresOn: stringField(value, "expires_on", "job view"),
    ...(draftRaw === undefined
      ? {}
      : {
          draft: {
            path: stringField(draftRaw, "path", "job draft"),
            blake3Hex: stringField(draftRaw, "blake3_hex", "job draft"),
            sizeBytes: numberField(draftRaw, "size_bytes", "job draft"),
            generation: numberField(draftRaw, "generation", "job draft"),
          },
        }),
    ...(artifactRaw === undefined ? {} : { artifact: jobHandleFromWire(artifactRaw) }),
    ...(typeof value["failure"] === "string" ? { failure: value["failure"] } : {}),
    history: historyRaw.map((entry) => {
      const record = entry as Record<string, unknown>;
      return {
        kind: stringField(record, "kind", "job event"),
        date: stringField(record, "date", "job event"),
        principal: stringField(record, "principal", "job event"),
        ...(typeof record["reason"] === "string" ? { reason: record["reason"] } : {}),
      };
    }),
  };
}

function jobSubmitFromWire(value: Record<string, unknown>): JobSubmitResult {
  const jobRaw = value["job"];
  if (typeof jobRaw !== "object" || jobRaw === null) {
    throw new SaiakeraTransportError("job submit envelope is missing its job view");
  }
  const receiptRaw = value["receipt"] as Record<string, unknown> | undefined;
  const handleRaw = value["handle"] as Record<string, unknown> | undefined;
  return {
    job: jobViewFromWire(jobRaw as Record<string, unknown>),
    ...(typeof value["created"] === "boolean" ? { created: value["created"] } : {}),
    ...(receiptRaw === undefined ? {} : { receipt: jobReceiptFromWire(receiptRaw) }),
    ...(handleRaw === undefined ? {} : { handle: jobHandleFromWire(handleRaw) }),
    ...(typeof value["rendered"] === "boolean" ? { rendered: value["rendered"] } : {}),
  };
}

/** Create a client over the installed binary or an injected transport. */
export function createSaiakeraClient(options: SaiakeraClientOptions): SaiakeraClient {
  return new SaiakeraClient(options);
}
