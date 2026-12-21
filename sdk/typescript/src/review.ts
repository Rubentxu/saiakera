// Decisive-review selection and reversible correction
// (SAI-153, Orbe v2.1): eight event-derived stills.
//
// `sai.preview(film, { frames })` evaluates an installed
// orrery plan in exactly one transport run over Rust's
// `preview_review` (`src/review.rs`): the plan wire travels
// once on stdin (`review -`), Rust expands the native
// document, resolves each distinct world instant once,
// measures the take camera natively, derives the decisive
// events from the clock and the occlusion series, and
// returns the bounded summary parsed here. References
// travel by default; an explicit image request may draw
// and encode stills but still omits every payload — only
// its digest is published, and `bytesAttached` stays 0.
//
// Planning is pure (zero host calls): the limit, image and
// look policies, explicit frame shape and cursor rule are
// judged locally first, with the same stable codes Rust
// enforces authoritatively (`invalid_limit`,
// `invalid_images`, `invalid_look`, `invalid_frames`,
// `frame_out_of_range`, `invalid_cursor`).
//
// `sai.inspect(ref)` resolves a still handle against the
// last preview this client ran, with the same codes and
// order as Rust's `ReviewReport::inspect`
// (`foreign_review_reference` before
// `stale_review_reference`). It is a pure local read:
// nothing is drawn, encoded or mutated. Rust stays the
// authority for every measurement behind the report.

import { SaiakeraPlanError } from "./authoring.js";
import type { OrreryPlanWireView } from "./compare.js";
import { SaiakeraInputError, SaiakeraTransportError } from "./errors.js";
import type { OrreryPlan } from "./orrery.js";
import { Seed, seedFromField } from "./seed.js";

/** Schema identifier of a Rust review summary (`REVIEW_SCHEMA`). */
export const REVIEW_REPORT_SCHEMA = "saiakera.review.v1";
/** Maximum events one default review page returns (Rust policy). */
export const MAX_REVIEW_LIMIT = 8;
/** Maximum stills one request may ask to encode (Rust policy). */
export const MAX_REVIEW_IMAGES = 8;
/** Still-handle prefix minted by Rust (`STILL_PREFIX`). */
export const REVIEW_STILL_PREFIX = "sai-review-still/v1";
/** Permitted look words, in declaration order (Rust `LOOK_WORDS`). */
export const REVIEW_LOOK_WORDS: readonly string[] = ["neutral", "blue-night"];

/** Options of one preview; omitted fields read the defaults. */
export interface ReviewOptionsInput {
  readonly frames?: readonly number[];
  readonly limit?: number;
  readonly images?: number;
  readonly look?: string;
  readonly cursor?: number;
}

/** One planned preview request: exactly what Rust consumes. */
export interface ReviewRequestWire {
  readonly orrery_plan: OrreryPlanWireView;
  readonly frames?: readonly number[];
  readonly limit: number;
  readonly images: number;
  readonly look: string;
  readonly cursor?: number;
}

function planWireOf(film: OrreryPlan): OrreryPlanWireView {
  return {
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
  };
}

/**
 * Plan one preview over an installed orrery plan. Pure
 * local composition — zero host calls; the planned wire
 * document is what one `review -` run carries to Rust.
 * Equivalent explicit requests are deduplicated locally
 * (first occurrence wins); Rust re-judges every field.
 */
export function planPreview(
  film: OrreryPlan,
  options: ReviewOptionsInput = {},
): ReviewRequestWire {
  if (film === null || typeof film !== "object" || (film as { kind?: unknown }).kind !== "orrery") {
    throw new SaiakeraPlanError(
      "preview needs an installed orrery plan (sai.direct({ scene: \"orrery\", ... }) or sai.recipe(\"orrery\", ...).plan())",
    );
  }
  const limit = options.limit ?? MAX_REVIEW_LIMIT;
  if (!Number.isSafeInteger(limit) || limit < 1 || limit > MAX_REVIEW_LIMIT) {
    throw new SaiakeraPlanError(
      `invalid_limit: limit ${String(limit)} is outside the admitted 1..=${MAX_REVIEW_LIMIT} policy`,
    );
  }
  const images = options.images ?? 0;
  if (!Number.isSafeInteger(images) || images < 0 || images > MAX_REVIEW_IMAGES) {
    throw new SaiakeraPlanError(
      `invalid_images: images ${String(images)} is outside the admitted 0..=${MAX_REVIEW_IMAGES} policy`,
    );
  }
  const look = options.look ?? "neutral";
  if (!REVIEW_LOOK_WORDS.includes(look)) {
    throw new SaiakeraPlanError(
      `invalid_look: unknown look "${look}"; permitted choices: ${REVIEW_LOOK_WORDS.join(", ")}`,
    );
  }
  let frames: readonly number[] | undefined;
  if (options.frames !== undefined) {
    if (options.frames.length === 0) {
      throw new SaiakeraPlanError(
        "invalid_frames: an explicit frame list names no frames; omit frames for the default selection",
      );
    }
    const distinct: number[] = [];
    options.frames.forEach((frame, index) => {
      if (!Number.isSafeInteger(frame) || frame < 0) {
        throw new SaiakeraPlanError(
          `invalid_frames: frames[${index}] ${String(frame)} is not a montage frame index`,
        );
      }
      if (frame >= film.frames) {
        throw new SaiakeraPlanError(
          `frame_out_of_range: frame ${frame} is outside the admitted montage range 0..${film.frames} (frames[${index}]); request frames in 0..${film.frames}, or omit frames for the default selection`,
        );
      }
      if (!distinct.includes(frame)) {
        distinct.push(frame);
      }
    });
    frames = distinct;
  }
  if (frames !== undefined && options.cursor !== undefined) {
    throw new SaiakeraPlanError(
      "invalid_cursor: a cursor paginates the default selection only; omit the cursor, or omit frames to page the default selection",
    );
  }
  if (
    options.cursor !== undefined &&
    (!Number.isSafeInteger(options.cursor) || options.cursor < 0)
  ) {
    throw new SaiakeraPlanError(
      `invalid_cursor: cursor ${String(options.cursor)} is not a non-negative offset`,
    );
  }
  return {
    orrery_plan: planWireOf(film),
    ...(frames === undefined ? {} : { frames }),
    limit,
    images,
    look,
    ...(options.cursor === undefined ? {} : { cursor: options.cursor }),
  };
}

/** One selected event, image-free (stable identities only). */
export interface ReviewEventView {
  readonly eventId: string;
  readonly shot: string;
  readonly subject: string;
  readonly shotRange: readonly [number, number];
  readonly montage: number;
  readonly local: number;
  readonly world: number;
  readonly reason: string;
  readonly evidenceRef: string;
  readonly poseDigest: string;
}

/** One returned still reference; the payload never travels. */
export interface ReviewStillView {
  readonly ref: string;
  readonly montage: number;
  readonly shot: string;
  readonly local: number;
  readonly world: number;
  readonly encoded: boolean;
  readonly payloadDigest: string | null;
  readonly encodedBytes: number;
}

/** Measured fact of one returned frame under the take camera. */
export interface ReviewFrameView {
  readonly montage: number;
  readonly world: number;
  readonly isolatedPx: number;
  readonly visiblePx: number;
  readonly occludedPx: number;
  readonly clipped: boolean;
}

/** One candidate the page limit hid, disclosed. */
export interface ReviewOmittedView {
  readonly eventId: string;
  readonly montage: number;
  readonly reason: string;
}

/** Exact coverage claim: named frames only, never complete. */
export interface ReviewCoverageView {
  readonly kind: string;
  readonly coversAllFrames: boolean;
  readonly completeIntervalCheck: boolean;
  readonly checkedFrames: number;
  readonly totalFrames: number;
}

/** Per-call accounting; sampling, projection and encoding apart. */
export interface ReviewCountersView {
  readonly preparations: number;
  readonly worldsResolved: number;
  readonly clockRows: number;
  readonly projections: number;
  readonly encodings: number;
  readonly encodedBytes: number;
  readonly bytesAttached: number;
}

/** Session reuse ledger of one call. */
export interface ReviewReuseView {
  readonly worldsReused: boolean;
  readonly factsReused: boolean;
  readonly factsMeasured: number;
}

/** Bounded summary of one review preview. */
export interface ReviewReportView {
  readonly schema: typeof REVIEW_REPORT_SCHEMA;
  readonly revision: string;
  readonly subject: string;
  /** Exact invocation seed (the client shields it from rounding). */
  readonly seed: Seed;
  readonly mode: "default_selection" | "explicit_frames";
  readonly look: string;
  readonly coverage: ReviewCoverageView;
  readonly events: readonly ReviewEventView[];
  readonly stills: readonly ReviewStillView[];
  readonly frameFacts: readonly ReviewFrameView[];
  readonly omitted: readonly ReviewOmittedView[];
  readonly continuation: string | null;
  readonly nextStep: string | null;
  readonly counters: ReviewCountersView;
  readonly reuse: ReviewReuseView;
}

/** Resolved still detail returned by `inspect`. */
export interface ReviewStillDetailView {
  readonly still: ReviewStillView;
  readonly event: ReviewEventView | null;
  readonly fact: ReviewFrameView;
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

function optString(record: Record<string, unknown>, key: string, what: string): string | null {
  const value = record[key];
  if (value === null || value === undefined) {
    return null;
  }
  if (typeof value !== "string") {
    throw new SaiakeraTransportError(`${what} field "${key}" is not a string or null`);
  }
  return value;
}

/** Parse a Rust review summary into the typed view. */
export function parseReviewReport(raw: unknown): ReviewReportView {
  const record = asRecord(raw, "review report");
  const schema = reqString(record, "schema", "review report");
  if (schema !== REVIEW_REPORT_SCHEMA) {
    throw new SaiakeraTransportError(
      `review report schema "${schema}" is not "${REVIEW_REPORT_SCHEMA}"`,
    );
  }
  const modeRaw = reqString(record, "mode", "review report");
  if (modeRaw !== "default_selection" && modeRaw !== "explicit_frames") {
    throw new SaiakeraTransportError(`review report has unknown mode "${modeRaw}"`);
  }
  const coverageRaw = asRecord(record["coverage"], "review report coverage");
  const countersRaw = asRecord(record["counters"], "review report counters");
  const reuseRaw = asRecord(record["reuse"], "review report reuse");
  return {
    schema: REVIEW_REPORT_SCHEMA,
    revision: reqString(record, "revision", "review report"),
    subject: reqString(record, "subject", "review report"),
    seed: seedFromField(record["seed"]) ?? (() => {
      throw new SaiakeraTransportError("review report field \"seed\" is not an exact seed");
    })(),
    mode: modeRaw,
    look: reqString(record, "look", "review report"),
    coverage: {
      kind: reqString(coverageRaw, "kind", "review coverage"),
      coversAllFrames: coverageRaw["covers_all_frames"] === true,
      completeIntervalCheck: coverageRaw["complete_interval_check"] === true,
      checkedFrames: reqNumber(coverageRaw, "checked_frames", "review coverage"),
      totalFrames: reqNumber(coverageRaw, "total_frames", "review coverage"),
    },
    events: reqArray(record, "events", "review report").map((entry, index) => {
      const event = asRecord(entry, `review event ${index}`);
      const range = reqArray(event, "shot_range", `review event ${index}`);
      const from = range[0];
      const until = range[1];
      if (typeof from !== "number" || typeof until !== "number") {
        throw new SaiakeraTransportError(`review event ${index} shot_range is not a frame pair`);
      }
      return {
        eventId: reqString(event, "event_id", `review event ${index}`),
        shot: reqString(event, "shot", `review event ${index}`),
        subject: reqString(event, "subject", `review event ${index}`),
        shotRange: [from, until] as const,
        montage: reqNumber(event, "montage", `review event ${index}`),
        local: reqNumber(event, "local", `review event ${index}`),
        world: reqNumber(event, "world", `review event ${index}`),
        reason: reqString(event, "reason", `review event ${index}`),
        evidenceRef: reqString(event, "evidence_ref", `review event ${index}`),
        poseDigest: reqString(event, "pose_digest", `review event ${index}`),
      };
    }),
    stills: reqArray(record, "stills", "review report").map((entry, index) => {
      const still = asRecord(entry, `review still ${index}`);
      return {
        ref: reqString(still, "ref", `review still ${index}`),
        montage: reqNumber(still, "montage", `review still ${index}`),
        shot: reqString(still, "shot", `review still ${index}`),
        local: reqNumber(still, "local", `review still ${index}`),
        world: reqNumber(still, "world", `review still ${index}`),
        encoded: still["encoded"] === true,
        payloadDigest: optString(still, "payload_digest", `review still ${index}`),
        encodedBytes: reqNumber(still, "encoded_bytes", `review still ${index}`),
      };
    }),
    frameFacts: reqArray(record, "frame_facts", "review report").map((entry, index) => {
      const frame = asRecord(entry, `review frame ${index}`);
      return {
        montage: reqNumber(frame, "montage", `review frame ${index}`),
        world: reqNumber(frame, "world", `review frame ${index}`),
        isolatedPx: reqNumber(frame, "isolated_px", `review frame ${index}`),
        visiblePx: reqNumber(frame, "visible_px", `review frame ${index}`),
        occludedPx: reqNumber(frame, "occluded_px", `review frame ${index}`),
        clipped: frame["clipped"] === true,
      };
    }),
    omitted: reqArray(record, "omitted", "review report").map((entry, index) => {
      const omitted = asRecord(entry, `review omitted ${index}`);
      return {
        eventId: reqString(omitted, "event_id", `review omitted ${index}`),
        montage: reqNumber(omitted, "montage", `review omitted ${index}`),
        reason: reqString(omitted, "reason", `review omitted ${index}`),
      };
    }),
    continuation: optString(record, "continuation", "review report"),
    nextStep: optString(record, "next_step", "review report"),
    counters: {
      preparations: reqNumber(countersRaw, "preparations", "review counters"),
      worldsResolved: reqNumber(countersRaw, "worlds_resolved", "review counters"),
      clockRows: reqNumber(countersRaw, "clock_rows", "review counters"),
      projections: reqNumber(countersRaw, "projections", "review counters"),
      encodings: reqNumber(countersRaw, "encodings", "review counters"),
      encodedBytes: reqNumber(countersRaw, "encoded_bytes", "review counters"),
      bytesAttached: reqNumber(countersRaw, "bytes_attached", "review counters"),
    },
    reuse: {
      worldsReused: reuseRaw["worlds_reused"] === true,
      factsReused: reuseRaw["facts_reused"] === true,
      factsMeasured: reqNumber(reuseRaw, "facts_measured", "review reuse"),
    },
  };
}

/**
 * Resolve one still handle against one retained report —
 * the local mirror of Rust's `ReviewReport::inspect` (same
 * prefix, revision check and codes, in the same order).
 * Pure: mutates nothing, draws nothing.
 */
export function inspectReviewRef(
  report: ReviewReportView,
  reference: string,
): ReviewStillDetailView {
  const prefix = `${REVIEW_STILL_PREFIX}:`;
  if (!reference.startsWith(prefix)) {
    throw new SaiakeraInputError(
      "foreign_review_reference",
      `still handle "${reference}" was not minted by a review`,
    );
  }
  const rest = reference.slice(prefix.length);
  const cut = rest.lastIndexOf(":");
  if (cut < 0) {
    throw new SaiakeraInputError(
      "foreign_review_reference",
      `still handle "${reference}" is malformed`,
    );
  }
  const montageText = rest.slice(0, cut);
  const revision = rest.slice(cut + 1);
  if (revision !== report.revision) {
    throw new SaiakeraInputError(
      "stale_review_reference",
      `still handle for montage ${montageText} binds revision ${revision}, not ${report.revision}`,
      "ref",
    );
  }
  const montage = Number(montageText);
  const still = report.stills.find((candidate) => candidate.montage === montage);
  if (still === undefined || !Number.isSafeInteger(montage)) {
    throw new SaiakeraInputError(
      "foreign_review_reference",
      `still handle names montage ${montageText}, which this report did not return`,
    );
  }
  const fact = report.frameFacts.find((candidate) => candidate.montage === montage);
  if (fact === undefined) {
    throw new SaiakeraInputError(
      "foreign_review_reference",
      `montage ${montage} has no retained fact in this report`,
    );
  }
  const event = report.events.find((candidate) => candidate.montage === montage) ?? null;
  return { still, event, fact };
}
