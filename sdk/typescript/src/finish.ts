// Finish-visibility publication (SAI-192): whether the
// native finish changed subject visibility at the same
// shot samples, over the installed opaque rail fixture.
//
// `sai.finishVisibility(options)` sends the one typed
// request Rust publishes (`finish_placements`, revision,
// material, tolerance, declared coverage, unverified
// effects) in exactly one transport run over `finish -`
// and returns Rust's judged report: baseline/finish
// verdicts, divergences with both evidence references,
// per-frame counts, the full attributed evidence keys and
// the Director summary. The same request runs through the
// `finish-visibility` MCP recipe, so verdicts, counts,
// evidence keys and rejection codes are identical on
// every transport — Rust measures and judges, this module
// only types and parses. Planning is pure (zero host
// calls); an engine refusal arrives as SaiakeraInputError
// carrying Rust's stable code verbatim.

import { SaiakeraTransportError } from "./errors.js";

/** Schema identifier of a Rust finish-visibility report. */
export const FINISH_VISIBILITY_SCHEMA = "saiakera.finish-visibility.v1";
/** Permitted per-sample placement words, in declaration order. */
export const FINISH_PLACEMENT_WORDS: readonly string[] = [
  "absent",
  "rear",
  "front",
];
/** Maximum compared samples one call admits (published limit). */
export const FINISH_MAX_SAMPLES = 8;

/** One finish placement at one shot sample. */
export type FinishPlacement = "absent" | "rear" | "front";

/** Options of one finish-visibility request; omitted fields read the published defaults. */
export interface FinishVisibilityOptionsInput {
  /** Per-sample finish placements; default `["rear"]`. */
  readonly finishPlacements?: readonly FinishPlacement[];
  /** Revision bound into every evidence key. */
  readonly revision?: string;
  /** Material bound into every evidence key; default `concrete`. */
  readonly material?: string;
  /** Divergence tolerance in percentage points; default 1.0. */
  readonly tolerancePct?: number;
  /** Declared samples the interval must cover. */
  readonly requiredSamples?: number;
  /** Declared transparent materials (explicitly unverified). */
  readonly transparent?: boolean;
  /** Declared blur/defocus (explicitly unverified). */
  readonly blur?: boolean;
  /** Style preference, carried in the report and judged nowhere. */
  readonly stylePreference?: string;
}

/** One attributed finish evidence key, as Rust stamps it. */
export interface FinishEvidenceKeyView {
  readonly revision: string;
  readonly renderer: string;
  readonly representation: string;
  readonly pass: string;
  readonly width: number;
  readonly height: number;
  readonly sample: number;
  readonly material: string;
  readonly assetDigest: string;
  readonly camera: string;
  readonly clock: string;
  readonly origin: string;
}

/** One measured finish frame row (counts only; its key travels beside it). */
export interface FinishFrameView {
  readonly sample: number;
  readonly isolatedPx: number;
  readonly visiblePx: number;
  readonly visiblePct: number | null;
  readonly subjectDepthCm: number;
  readonly clipped: boolean;
  readonly occluders: readonly { by: string; px: number; depthCm: number }[];
}

/** One divergent sample, with both evidence references. */
export interface FinishDivergenceView {
  readonly index: number;
  readonly sample: number;
  readonly subject: string;
  readonly baselineIsolatedPx: number;
  readonly baselineVisiblePx: number;
  readonly finishIsolatedPx: number;
  readonly finishVisiblePx: number;
  readonly baselinePct: number | null;
  readonly finishPct: number | null;
  readonly baselineRef: string;
  readonly finishRef: string;
}

/** The compact Director summary embedded in lab reports. */
export interface FinishDirectorSummaryView {
  readonly schema: string;
  readonly baselineVerdict: string;
  readonly finishVerdict: string;
  readonly finishOnlyFailure: boolean;
  readonly firstDivergentIndex: number | null;
  readonly measuredSamples: number;
  readonly requiredSamples: number | null;
  readonly coversAllFrames: boolean;
  readonly certified: boolean;
  readonly unverifiedEffects: readonly string[];
  readonly measuredMinVisiblePct: number;
  readonly notes: readonly string[];
}

/** The typed finish-visibility report one transport run returns. */
export interface FinishVisibilityReport {
  readonly schema: typeof FINISH_VISIBILITY_SCHEMA;
  readonly revision: string;
  readonly material: string;
  readonly finishPlacements: readonly string[];
  readonly baselineVerdict: string;
  readonly finishVerdict: string;
  readonly verdict: string;
  readonly divergent: boolean;
  readonly firstDivergentIndex: number | null;
  readonly divergences: readonly FinishDivergenceView[];
  readonly measuredSamples: number;
  readonly requiredSamples: number | null;
  readonly coversAllFrames: boolean;
  readonly certified: boolean;
  readonly unverifiedEffects: readonly string[];
  readonly measuredMinVisiblePct: number;
  readonly stylePreference: string | null;
  readonly baselineKeys: readonly FinishEvidenceKeyView[];
  readonly finishKeys: readonly FinishEvidenceKeyView[];
  readonly baselineFrames: readonly FinishFrameView[];
  readonly finishFrames: readonly FinishFrameView[];
  readonly directorSummary: FinishDirectorSummaryView;
}

/**
 * Plans one finish-visibility request: exactly the wire
 * Rust consumes, with omitted options left absent so Rust
 * reads its published defaults. Pure local shaping — the
 * engine still measures and judges.
 */
export function planFinishVisibility(
  options: FinishVisibilityOptionsInput = {},
): Record<string, unknown> {
  const wire: Record<string, unknown> = {};
  if (options.finishPlacements !== undefined) {
    wire["finish_placements"] = [...options.finishPlacements];
  }
  if (options.revision !== undefined) wire["revision"] = options.revision;
  if (options.material !== undefined) wire["material"] = options.material;
  if (options.tolerancePct !== undefined) {
    wire["tolerance_pct"] = options.tolerancePct;
  }
  if (options.requiredSamples !== undefined) {
    wire["required_samples"] = options.requiredSamples;
  }
  if (options.transparent !== undefined) {
    wire["transparent"] = options.transparent;
  }
  if (options.blur !== undefined) wire["blur"] = options.blur;
  if (options.stylePreference !== undefined) {
    wire["style_preference"] = options.stylePreference;
  }
  return wire;
}

function asRecord(value: unknown, what: string): Record<string, unknown> {
  if (typeof value !== "object" || value === null || Array.isArray(value)) {
    throw new SaiakeraTransportError(`${what} is not an object`);
  }
  return value as Record<string, unknown>;
}

function reqString(record: Record<string, unknown>, key: string, what: string): string {
  const value = record[key];
  if (typeof value !== "string") {
    throw new SaiakeraTransportError(`${what} is missing string field "${key}"`);
  }
  return value;
}

function reqNumber(record: Record<string, unknown>, key: string, what: string): number {
  const value = record[key];
  if (typeof value !== "number") {
    throw new SaiakeraTransportError(`${what} is missing numeric field "${key}"`);
  }
  return value;
}

function optNumberOrNull(
  record: Record<string, unknown>,
  key: string,
  what: string,
): number | null {
  const value = record[key];
  if (value === null || value === undefined) return null;
  if (typeof value !== "number") {
    throw new SaiakeraTransportError(`${what} field "${key}" is neither number nor null`);
  }
  return value;
}

function reqArray(record: Record<string, unknown>, key: string, what: string): unknown[] {
  const value = record[key];
  if (!Array.isArray(value)) {
    throw new SaiakeraTransportError(`${what} is missing array field "${key}"`);
  }
  return value;
}

function reqStrings(record: Record<string, unknown>, key: string, what: string): string[] {
  return reqArray(record, key, what).map((entry, index) => {
    if (typeof entry !== "string") {
      throw new SaiakeraTransportError(`${what} ${key}[${index}] is not a string`);
    }
    return entry;
  });
}

function parseKey(raw: unknown, what: string): FinishEvidenceKeyView {
  const record = asRecord(raw, what);
  return {
    revision: reqString(record, "revision", what),
    renderer: reqString(record, "renderer", what),
    representation: reqString(record, "representation", what),
    pass: reqString(record, "pass", what),
    width: reqNumber(record, "width", what),
    height: reqNumber(record, "height", what),
    sample: reqNumber(record, "sample", what),
    material: reqString(record, "material", what),
    assetDigest: reqString(record, "asset_digest", what),
    camera: reqString(record, "camera", what),
    clock: reqString(record, "clock", what),
    origin: reqString(record, "origin", what),
  };
}

function parseFrame(raw: unknown, what: string): FinishFrameView {
  const record = asRecord(raw, what);
  return {
    sample: reqNumber(record, "sample", what),
    isolatedPx: reqNumber(record, "isolated_px", what),
    visiblePx: reqNumber(record, "visible_px", what),
    visiblePct: optNumberOrNull(record, "visible_pct", what),
    subjectDepthCm: reqNumber(record, "subject_depth_cm", what),
    clipped: record["clipped"] === true,
    occluders: reqArray(record, "occluders", what).map((entry, index) => {
      const occluder = asRecord(entry, `${what} occluder ${index}`);
      return {
        by: reqString(occluder, "by", `${what} occluder ${index}`),
        px: reqNumber(occluder, "px", `${what} occluder ${index}`),
        depthCm: reqNumber(occluder, "depth_cm", `${what} occluder ${index}`),
      };
    }),
  };
}

/** Parses one raw finish-visibility report into its typed view. */
export function parseFinishVisibilityReport(raw: unknown): FinishVisibilityReport {
  const record = asRecord(raw, "finish-visibility report");
  const schema = reqString(record, "schema", "finish-visibility report");
  if (schema !== FINISH_VISIBILITY_SCHEMA) {
    throw new SaiakeraTransportError(
      `finish-visibility report schema "${schema}" is not "${FINISH_VISIBILITY_SCHEMA}"`,
    );
  }
  const what = "finish-visibility report";
  const summary = asRecord(record["director_summary"], `${what} director_summary`);
  const stylePreference = record["style_preference"];
  return {
    schema: FINISH_VISIBILITY_SCHEMA,
    revision: reqString(record, "revision", what),
    material: reqString(record, "material", what),
    finishPlacements: reqStrings(record, "finish_placements", what),
    baselineVerdict: reqString(record, "baseline_verdict", what),
    finishVerdict: reqString(record, "finish_verdict", what),
    verdict: reqString(record, "verdict", what),
    divergent: record["divergent"] === true,
    firstDivergentIndex: optNumberOrNull(record, "first_divergent_index", what),
    divergences: reqArray(record, "divergences", what).map((entry, index) => {
      const divergence = asRecord(entry, `${what} divergence ${index}`);
      const at = `${what} divergence ${index}`;
      return {
        index: reqNumber(divergence, "index", at),
        sample: reqNumber(divergence, "sample", at),
        subject: reqString(divergence, "subject", at),
        baselineIsolatedPx: reqNumber(divergence, "baseline_isolated_px", at),
        baselineVisiblePx: reqNumber(divergence, "baseline_visible_px", at),
        finishIsolatedPx: reqNumber(divergence, "finish_isolated_px", at),
        finishVisiblePx: reqNumber(divergence, "finish_visible_px", at),
        baselinePct: optNumberOrNull(divergence, "baseline_pct", at),
        finishPct: optNumberOrNull(divergence, "finish_pct", at),
        baselineRef: reqString(divergence, "baseline_ref", at),
        finishRef: reqString(divergence, "finish_ref", at),
      };
    }),
    measuredSamples: reqNumber(record, "measured_samples", what),
    requiredSamples: optNumberOrNull(record, "required_samples", what),
    coversAllFrames: record["covers_all_frames"] === true,
    certified: record["certified"] === true,
    unverifiedEffects: reqStrings(record, "unverified_effects", what),
    measuredMinVisiblePct: reqNumber(record, "measured_min_visible_pct", what),
    stylePreference: typeof stylePreference === "string" ? stylePreference : null,
    baselineKeys: reqArray(record, "baseline_keys", what).map((entry, index) =>
      parseKey(entry, `${what} baseline_keys[${index}]`),
    ),
    finishKeys: reqArray(record, "finish_keys", what).map((entry, index) =>
      parseKey(entry, `${what} finish_keys[${index}]`),
    ),
    baselineFrames: reqArray(record, "baseline_frames", what).map((entry, index) =>
      parseFrame(entry, `${what} baseline_frames[${index}]`),
    ),
    finishFrames: reqArray(record, "finish_frames", what).map((entry, index) =>
      parseFrame(entry, `${what} finish_frames[${index}]`),
    ),
    directorSummary: {
      schema: reqString(summary, "schema", `${what} director_summary`),
      baselineVerdict: reqString(summary, "baseline_verdict", `${what} director_summary`),
      finishVerdict: reqString(summary, "finish_verdict", `${what} director_summary`),
      finishOnlyFailure: summary["finish_only_failure"] === true,
      firstDivergentIndex: optNumberOrNull(
        summary,
        "first_divergent_index",
        `${what} director_summary`,
      ),
      measuredSamples: reqNumber(summary, "measured_samples", `${what} director_summary`),
      requiredSamples: optNumberOrNull(
        summary,
        "required_samples",
        `${what} director_summary`,
      ),
      coversAllFrames: summary["covers_all_frames"] === true,
      certified: summary["certified"] === true,
      unverifiedEffects: reqStrings(summary, "unverified_effects", `${what} director_summary`),
      measuredMinVisiblePct: reqNumber(
        summary,
        "measured_min_visible_pct",
        `${what} director_summary`,
      ),
      notes: reqStrings(summary, "notes", `${what} director_summary`),
    },
  };
}
