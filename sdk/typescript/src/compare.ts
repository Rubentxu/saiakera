// Intent-aware camera comparison (SAI-152, Orbe v2.1): two
// director-intent alternatives from one typed request.
//
// `sai.compare(film, options)` evaluates an installed
// orrery plan in exactly one transport run over Rust's
// `evaluate_compare` (`src/compare.rs`): the plan wire
// travels once on stdin (`compare -`), Rust expands the
// native document, resolves each distinct world instant
// once, measures every yaw candidate view over every output
// sample natively, and returns the bounded summary parsed
// here. No image is encoded and no per-frame subprocess is
// started.
//
// Planning is pure (zero host calls): the limit policy
// (1..=2), the image policy (zero only), the goal list and
// the yaw axis are judged locally first, with the same
// stable codes Rust enforces authoritatively
// (`invalid_limit`, `images_not_supported`, `invalid_goals`,
// `invalid_yaw_axis`). The facade `film.findBestTakes(n)`
// delegates once to `sai.compare` with the plan profile.
//
// Status is a value, never an exception: `review` carries
// one or two qualified picks, `no_match` follows only a
// complete evaluation with zero eligible picks, and
// `incomplete` certifies zero picks while naming every gap.
// Typed engine refusals (exit 1) stay SaiakeraInputError
// with Rust's code untouched.

import { SaiakeraPlanError } from "./authoring.js";
import { SaiakeraTransportError } from "./errors.js";
import type { OrreryPlan } from "./orrery.js";
import { Seed, seedFromField } from "./seed.js";

/** Schema identifier of a Rust compare summary (`COMPARE_SCHEMA`). */
export const COMPARE_REPORT_SCHEMA = "saiakera.camera-compare.v1";
/** Maximum picks one compare may return (Rust `MAX_COMPARE_LIMIT`). */
export const MAX_COMPARE_LIMIT = 2;
/** Maximum yaw candidates one axis may name (Rust cap). */
export const MAX_COMPARE_CANDIDATES = 64;

/** One director goal word. */
export type CompareGoal = "show-transit" | "clear-subject";

/** Honest status of a compare report. */
export type CompareStatusView = "review" | "no_match" | "incomplete";

/** Refinement grid of a yaw axis, on the Rust wire shape. */
export interface YawRefineView {
  readonly first_deg: number;
  readonly last_deg: number;
  readonly step_deg: number;
}

/** Declared yaw axis, on the Rust wire shape (degrees). */
export interface YawAxisView {
  readonly first_deg: number;
  readonly last_deg: number;
  readonly step_deg: number;
  readonly refine?: YawRefineView;
}

/** The published orrery sweep (doc-006): 12 coarse + 5 refinement views. */
export const ORRERY_YAW_AXIS: YawAxisView = {
  first_deg: -150,
  last_deg: 180,
  step_deg: 30,
  refine: { first_deg: 125, last_deg: 145, step_deg: 5 },
};

/** Options of one compare; omitted fields read the plan profile. */
export interface CompareOptionsInput {
  readonly goals?: readonly string[];
  readonly yawAxis?: YawAxisView;
  readonly limit?: number;
  readonly images?: number;
}

/** Stable candidate identifier of one yaw delta (`yaw+135`). */
export function compareCandidateId(yawDeg: number): string {
  return yawDeg >= 0 ? `yaw+${yawDeg}` : `yaw${yawDeg}`;
}

function gridCount(first: number, last: number, step: number, what: string): number {
  if (!Number.isSafeInteger(first) || !Number.isSafeInteger(last) || !Number.isSafeInteger(step)) {
    throw new SaiakeraPlanError(`invalid_yaw_axis: the ${what} grid needs integer degrees`);
  }
  if (step <= 0) {
    throw new SaiakeraPlanError(`invalid_yaw_axis: the ${what} step must be positive, not ${step}`);
  }
  if (first > last) {
    throw new SaiakeraPlanError(
      `invalid_yaw_axis: the ${what} first yaw ${first} exceeds its last yaw ${last}`,
    );
  }
  return Math.floor((last - first) / step) + 1;
}

/** Expands a yaw axis into candidate ids, coarse first (pure). */
export function expandYawAxis(axis: YawAxisView): string[] {
  const degs: number[] = [];
  const push = (first: number, last: number, step: number): void => {
    for (let value = first; value <= last; value += step) {
      if (!degs.includes(value)) {
        degs.push(value);
      }
    }
  };
  gridCount(axis.first_deg, axis.last_deg, axis.step_deg, "coarse");
  push(axis.first_deg, axis.last_deg, axis.step_deg);
  if (axis.refine !== undefined) {
    gridCount(axis.refine.first_deg, axis.refine.last_deg, axis.refine.step_deg, "refinement");
    push(axis.refine.first_deg, axis.refine.last_deg, axis.refine.step_deg);
  }
  if (degs.length > MAX_COMPARE_CANDIDATES) {
    throw new SaiakeraPlanError(
      `invalid_yaw_axis: the yaw axis names ${degs.length} candidates over the policy cap of ${MAX_COMPARE_CANDIDATES}`,
    );
  }
  return degs.map(compareCandidateId);
}

/** Wire form of the orrery plan one compare run carries. */
export interface OrreryPlanWireView {
  readonly version: number;
  readonly recipe: string;
  readonly root: string;
  readonly subject: string;
  readonly seed: string;
  readonly style: string;
  readonly anchor: string;
  readonly camera: string;
  readonly goals: readonly string[];
  readonly freeze: { readonly from: number; readonly until: number };
  readonly frames: number;
  readonly fps: number;
  readonly parameters: readonly {
    readonly name: string;
    readonly value: number | string;
    readonly unit: string;
  }[];
}

/** One planned compare request: exactly what Rust consumes. */
export interface CompareRequestWire {
  readonly orrery_plan: OrreryPlanWireView;
  readonly goals: readonly string[];
  readonly yaw_axis: YawAxisView;
  readonly limit: number;
  readonly images: 0;
}

const GOAL_WORDS: readonly string[] = ["show-transit", "clear-subject"];

/**
 * Plan one compare over an installed orrery plan. Pure local
 * composition — zero host calls; the planned wire document
 * is what one `compare -` run carries to Rust.
 */
export function planCompare(film: OrreryPlan, options: CompareOptionsInput = {}): CompareRequestWire {
  if (film === null || typeof film !== "object" || (film as { kind?: unknown }).kind !== "orrery") {
    throw new SaiakeraPlanError(
      "compare needs an installed orrery plan (sai.direct({ scene: \"orrery\", ... }) or sai.recipe(\"orrery\", ...).plan())",
    );
  }
  const limit = options.limit ?? 2;
  if (!Number.isSafeInteger(limit) || limit < 1 || limit > MAX_COMPARE_LIMIT) {
    throw new SaiakeraPlanError(
      `invalid_limit: limit ${String(limit)} is outside the admitted 1..=${MAX_COMPARE_LIMIT} policy`,
    );
  }
  const images = options.images ?? 0;
  if (images !== 0) {
    throw new SaiakeraPlanError(
      `images_not_supported: compare encodes no images; images must be 0, not ${String(images)}`,
    );
  }
  const goals = options.goals ?? [...film.goals];
  if (goals.length === 0) {
    throw new SaiakeraPlanError("invalid_goals: a compare request names no goals");
  }
  const seen = new Set<string>();
  for (const goal of goals) {
    if (!GOAL_WORDS.includes(goal)) {
      throw new SaiakeraPlanError(
        `invalid_goals: unknown goal "${goal}"; permitted choices: ${GOAL_WORDS.join(", ")}`,
      );
    }
    if (seen.has(goal)) {
      throw new SaiakeraPlanError(`invalid_goals: goal "${goal}" is named twice`);
    }
    seen.add(goal);
  }
  const yawAxis = options.yawAxis ?? ORRERY_YAW_AXIS;
  // Local expansion judge: the same axis errors Rust raises,
  // before any host call exists.
  expandYawAxis(yawAxis);
  return {
    orrery_plan: {
      version: film.version,
      recipe: film.recipe,
      root: film.root,
      subject: film.subject,
      seed: film.seed,
      style: film.style,
      anchor: film.anchor,
      camera: film.camera,
      goals: [...film.goals],
      freeze: { from: film.freeze.from, until: film.freeze.until },
      frames: film.frames,
      fps: film.fps,
      parameters: film.parameters.map((param) => ({
        name: param.name,
        value: param.value,
        unit: param.unit,
      })),
    },
    goals: [...goals],
    yaw_axis: yawAxis.refine === undefined
      ? { first_deg: yawAxis.first_deg, last_deg: yawAxis.last_deg, step_deg: yawAxis.step_deg }
      : {
          first_deg: yawAxis.first_deg,
          last_deg: yawAxis.last_deg,
          step_deg: yawAxis.step_deg,
          refine: {
            first_deg: yawAxis.refine.first_deg,
            last_deg: yawAxis.refine.last_deg,
            step_deg: yawAxis.refine.step_deg,
          },
        },
    limit,
    images: 0,
  };
}

/** One qualified pick of a review. */
export interface ComparePickView {
  readonly id: string;
  readonly yawDeg: number;
  readonly goals: readonly CompareGoal[];
  readonly reasons: readonly string[];
  readonly worstFraction: number;
  readonly worstFrame: number | null;
  /** Evidence reference for the retained candidate facts. */
  readonly ref: string;
}

/** Measured fact of one output frame under one candidate. */
export interface CompareFrameView {
  readonly montage: number;
  readonly world: number;
  readonly isolatedPx: number;
  readonly visiblePx: number;
  readonly occludedPx: number;
  readonly clipped: boolean;
}

/** One contiguous occlusion band over output frames. */
export interface CompareBandView {
  readonly start: number;
  readonly len: number;
  readonly peakFraction: number;
  readonly peakFrame: number;
}

/** Raw retained facts of one evaluated candidate. */
export interface CompareCandidateView {
  readonly id: string;
  readonly yawDeg: number;
  readonly frames: readonly CompareFrameView[];
  readonly bands: readonly CompareBandView[];
  readonly worstFrame: number | null;
  readonly worstFraction: number;
  readonly occludedFrames: number;
  readonly measuredFrames: number;
  readonly clippedFrames: readonly number[];
  readonly occluders: Readonly<Record<string, number>>;
  readonly satisfiedGoals: readonly CompareGoal[];
  readonly eligible: boolean;
}

/** Located per-candidate failure; the candidate keeps its id. */
export interface CompareFailureView {
  readonly id: string;
  readonly code: string;
  readonly message: string;
}

/** Per-candidate outcome: retained facts or a located failure. */
export type CompareOutcomeView =
  | { readonly status: "evaluated"; readonly fact: CompareCandidateView }
  | { readonly status: "failed"; readonly failure: CompareFailureView };

/** One coverage gap of an incomplete comparison. */
export interface CompareGapView {
  readonly code: string;
  readonly candidateId: string | null;
  readonly frames: readonly number[];
  readonly message: string;
  readonly nextStep: string;
}

/** Aggregate accounting; view checks and worlds counted apart. */
export interface CompareTotalsView {
  readonly candidatesRequested: number;
  readonly candidatesEvaluated: number;
  readonly candidatesFailed: number;
  readonly framesPerCandidate: number;
  readonly viewChecks: number;
  readonly worldInstantsResolved: number;
  readonly preparations: number;
}

/** Bounded summary of one compare evaluation. */
export interface CompareReportView {
  readonly schema: typeof COMPARE_REPORT_SCHEMA;
  readonly status: CompareStatusView;
  readonly revision: string;
  readonly subject: string;
  /** Exact invocation seed (the client shields it from rounding). */
  readonly seed: Seed;
  readonly goals: readonly CompareGoal[];
  readonly limit: number;
  readonly claim: string;
  readonly picks: readonly ComparePickView[];
  readonly deferredGoals: readonly CompareGoal[];
  readonly candidates: Readonly<Record<string, CompareOutcomeView>>;
  readonly rejected: readonly CompareFailureView[];
  readonly gaps: readonly CompareGapView[];
  readonly totals: CompareTotalsView;
}

function asRecord(value: unknown, what: string): Record<string, unknown> {
  if (value === null || typeof value !== "object" || Array.isArray(value)) {
    throw new SaiakeraTransportError(`${what} is not an object`);
  }
  return value as Record<string, unknown>;
}

function reqString(record: Record<string, unknown>, key: string, what: string): string {
  const value = record[key];
  if (typeof value !== "string") {
    throw new SaiakeraTransportError(`${what} field "${key}" is not a string`);
  }
  return value;
}

function reqNumber(record: Record<string, unknown>, key: string, what: string): number {
  const value = record[key];
  if (typeof value !== "number" || !Number.isFinite(value)) {
    throw new SaiakeraTransportError(`${what} field "${key}" is not a finite number`);
  }
  return value;
}

function reqArray(record: Record<string, unknown>, key: string, what: string): unknown[] {
  const value = record[key];
  if (!Array.isArray(value)) {
    throw new SaiakeraTransportError(`${what} field "${key}" is not an array`);
  }
  return value;
}

function optFrame(record: Record<string, unknown>, key: string, what: string): number | null {
  const value = record[key];
  if (value === null) {
    return null;
  }
  if (typeof value !== "number" || !Number.isFinite(value)) {
    throw new SaiakeraTransportError(`${what} field "${key}" is not a frame or null`);
  }
  return value;
}

function goalList(value: unknown, what: string): CompareGoal[] {
  if (!Array.isArray(value)) {
    throw new SaiakeraTransportError(`${what} is not an array`);
  }
  return value.map((entry) => {
    if (entry !== "show-transit" && entry !== "clear-subject") {
      throw new SaiakeraTransportError(`${what} names unknown goal "${String(entry)}"`);
    }
    return entry;
  });
}

function parseFailure(raw: unknown, what: string): CompareFailureView {
  const record = asRecord(raw, what);
  return {
    id: reqString(record, "id", what),
    code: reqString(record, "code", what),
    message: reqString(record, "message", what),
  };
}

function parseFact(raw: unknown, what: string): CompareCandidateView {
  const record = asRecord(raw, what);
  const frames = reqArray(record, "frames", what).map((entry, index) => {
    const frame = asRecord(entry, `${what} frame ${index}`);
    return {
      montage: reqNumber(frame, "montage", `${what} frame ${index}`),
      world: reqNumber(frame, "world", `${what} frame ${index}`),
      isolatedPx: reqNumber(frame, "isolated_px", `${what} frame ${index}`),
      visiblePx: reqNumber(frame, "visible_px", `${what} frame ${index}`),
      occludedPx: reqNumber(frame, "occluded_px", `${what} frame ${index}`),
      clipped: frame["clipped"] === true,
    };
  });
  const bands = reqArray(record, "bands", what).map((entry, index) => {
    const band = asRecord(entry, `${what} band ${index}`);
    return {
      start: reqNumber(band, "start", `${what} band ${index}`),
      len: reqNumber(band, "len", `${what} band ${index}`),
      peakFraction: reqNumber(band, "peak_fraction", `${what} band ${index}`),
      peakFrame: reqNumber(band, "peak_frame", `${what} band ${index}`),
    };
  });
  const occludersRaw = asRecord(record["occluders"], `${what} occluders`);
  const occluders: Record<string, number> = {};
  for (const [key, value] of Object.entries(occludersRaw)) {
    if (typeof value !== "number" || !Number.isFinite(value)) {
      throw new SaiakeraTransportError(`${what} occluder "${key}" is not a number`);
    }
    occluders[key] = value;
  }
  return {
    id: reqString(record, "id", what),
    yawDeg: reqNumber(record, "yaw_deg", what),
    frames,
    bands,
    worstFrame: optFrame(record, "worst_frame", what),
    worstFraction: reqNumber(record, "worst_fraction", what),
    occludedFrames: reqNumber(record, "occluded_frames", what),
    measuredFrames: reqNumber(record, "measured_frames", what),
    clippedFrames: reqArray(record, "clipped_frames", what).map((entry) => {
      if (typeof entry !== "number") {
        throw new SaiakeraTransportError(`${what} clipped frame is not a number`);
      }
      return entry;
    }),
    occluders,
    satisfiedGoals: goalList(record["satisfied_goals"], `${what} satisfied_goals`),
    eligible: record["eligible"] === true,
  };
}

/**
 * Parse a Rust compare summary into the typed view. Stored
 * measurements pass through at full precision: rounding for
 * display is the consumer's independent choice.
 */
export function parseCompareReport(raw: unknown): CompareReportView {
  const record = asRecord(raw, "compare report");
  const schema = reqString(record, "schema", "compare report");
  if (schema !== COMPARE_REPORT_SCHEMA) {
    throw new SaiakeraTransportError(
      `compare report schema "${schema}" is not "${COMPARE_REPORT_SCHEMA}"`,
    );
  }
  const statusRaw = reqString(record, "status", "compare report");
  if (statusRaw !== "review" && statusRaw !== "no_match" && statusRaw !== "incomplete") {
    throw new SaiakeraTransportError(`compare report has unknown status "${statusRaw}"`);
  }
  const picks = reqArray(record, "picks", "compare report").map((entry, index) => {
    const pick = asRecord(entry, `compare pick ${index}`);
    return {
      id: reqString(pick, "id", `compare pick ${index}`),
      yawDeg: reqNumber(pick, "yaw_deg", `compare pick ${index}`),
      goals: goalList(pick["goals"], `compare pick ${index} goals`),
      reasons: reqArray(pick, "reasons", `compare pick ${index}`).map((reason) => {
        if (typeof reason !== "string") {
          throw new SaiakeraTransportError(`compare pick ${index} reason is not a string`);
        }
        return reason;
      }),
      worstFraction: reqNumber(pick, "worst_fraction", `compare pick ${index}`),
      worstFrame: optFrame(pick, "worst_frame", `compare pick ${index}`),
      ref: reqString(pick, "ref", `compare pick ${index}`),
    };
  });
  const candidatesRaw = asRecord(record["candidates"], "compare report candidates");
  const candidates: Record<string, CompareOutcomeView> = {};
  for (const [id, entry] of Object.entries(candidatesRaw)) {
    const outcome = asRecord(entry, `compare candidate "${id}"`);
    const kind = reqString(outcome, "status", `compare candidate "${id}"`);
    if (kind === "evaluated") {
      candidates[id] = { status: "evaluated", fact: parseFact(outcome, `compare candidate "${id}"`) };
    } else if (kind === "failed") {
      candidates[id] = {
        status: "failed",
        failure: parseFailure(outcome, `compare candidate "${id}" failure`),
      };
    } else {
      throw new SaiakeraTransportError(
        `compare candidate "${id}" has unknown status "${kind}"`,
      );
    }
  }
  const totals = asRecord(record["totals"], "compare report totals");
  return {
    schema: COMPARE_REPORT_SCHEMA,
    status: statusRaw,
    revision: reqString(record, "revision", "compare report"),
    subject: reqString(record, "subject", "compare report"),
    seed: seedFromField(record["seed"]) ?? (() => {
      throw new SaiakeraTransportError("compare report field \"seed\" is not an exact seed");
    })(),
    goals: goalList(record["goals"], "compare report goals"),
    limit: reqNumber(record, "limit", "compare report"),
    claim: reqString(record, "claim", "compare report"),
    picks,
    deferredGoals: goalList(record["deferred_goals"], "compare report deferred_goals"),
    candidates,
    rejected: reqArray(record, "rejected", "compare report").map((entry, index) =>
      parseFailure(entry, `compare rejected ${index}`),
    ),
    gaps: reqArray(record, "gaps", "compare report").map((entry, index) => {
      const gap = asRecord(entry, `compare gap ${index}`);
      const candidateId = gap["candidate_id"];
      if (candidateId !== null && typeof candidateId !== "string") {
        throw new SaiakeraTransportError(`compare gap ${index} candidate_id is not a string or null`);
      }
      return {
        code: reqString(gap, "code", `compare gap ${index}`),
        candidateId,
        frames: reqArray(gap, "frames", `compare gap ${index}`).map((frame) => {
          if (typeof frame !== "number") {
            throw new SaiakeraTransportError(`compare gap ${index} frame is not a number`);
          }
          return frame;
        }),
        message: reqString(gap, "message", `compare gap ${index}`),
        nextStep: reqString(gap, "next_step", `compare gap ${index}`),
      };
    }),
    totals: {
      candidatesRequested: reqNumber(totals, "candidates_requested", "compare totals"),
      candidatesEvaluated: reqNumber(totals, "candidates_evaluated", "compare totals"),
      candidatesFailed: reqNumber(totals, "candidates_failed", "compare totals"),
      framesPerCandidate: reqNumber(totals, "frames_per_candidate", "compare totals"),
      viewChecks: reqNumber(totals, "view_checks", "compare totals"),
      worldInstantsResolved: reqNumber(totals, "world_instants_resolved", "compare totals"),
      preparations: reqNumber(totals, "preparations", "compare totals"),
    },
  };
}
