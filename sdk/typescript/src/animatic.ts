// Animatic playback and retiming (SAI-182): a storyboard
// played as a labelled movie of held stills, without
// re-rendering the shot.
//
// `sai.animatic(film, options)` publishes Rust's validated
// range manifest in exactly one transport run over
// `animatic -`: eight held ranges covering `[0, total)`
// exactly once, with zero encodes and zero draws.
// `sai.animaticMovie(film, outputPath, options)` encodes
// those held materialized stills to a new movie file in one
// run and returns the bounded report. The report discloses
// retained frames and never certifies continuous action;
// movie payloads never travel here. Planning is pure
// (zero host calls) and judges the same policies Rust
// enforces authoritatively.

import { SaiakeraPlanError } from "./authoring.js";
import type { OrreryPlanWireView } from "./compare.js";
import { SaiakeraTransportError } from "./errors.js";
import type { OrreryPlan } from "./orrery.js";

/** Schema identifier of a Rust animatic manifest. */
export const ANIMATIC_SCHEMA = "saiakera.animatic.v1";
/** Schema identifier of a Rust animatic encode report. */
export const ANIMATIC_REPORT_SCHEMA = "saiakera.animatic-report.v1";
/** Artifact kind every animatic report carries. */
export const ANIMATIC_ARTIFACT_KIND = "animatic";
/** Permitted gap policies, in declaration order. */
export const GAP_POLICY_WORDS: readonly string[] = [
  "refuse",
  "extend_previous",
  "extend_next",
];
/** Maximum output frames one bounded encode admits. */
export const MAX_ANIMATIC_OUTPUT_FRAMES = 3600;
/** Maximum retime edges one plan may name. */
export const MAX_ANIMATIC_EDGES = 64;

/** Exact rational frame rate (frames per second). */
export interface FrameRateView {
  readonly numerator: number;
  readonly denominator: number;
}

/** One retime edit named by internal boundary. */
export interface AnimaticEdgeInput {
  readonly boundary: number;
  readonly frame: number;
}

/** Options of one animatic request; omitted fields read defaults. */
export interface AnimaticOptionsInput {
  readonly limit?: number;
  readonly look?: string;
  readonly gapPolicy?: string;
  readonly outputRate?: FrameRateView;
  readonly edges?: readonly AnimaticEdgeInput[];
}

/** One planned animatic request: exactly what Rust consumes. */
export interface AnimaticRequestWire {
  readonly orrery_plan: OrreryPlanWireView;
  readonly limit: number;
  readonly look: string;
  readonly gap_policy?: string;
  readonly output_rate?: FrameRateView;
  readonly edges?: readonly AnimaticEdgeInput[];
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
 * Plan one animatic over an installed orrery plan. Pure
 * local composition — zero host calls. Rust re-judges every
 * field authoritatively, ranges included.
 */
export function planAnimatic(
  film: OrreryPlan,
  options: AnimaticOptionsInput = {},
): AnimaticRequestWire {
  if (film === null || typeof film !== "object" || (film as { kind?: unknown }).kind !== "orrery") {
    throw new SaiakeraPlanError(
      "animatic needs an installed orrery plan (sai.direct({ scene: \"orrery\", ... }) or sai.recipe(\"orrery\", ...).plan())",
    );
  }
  const limit = options.limit ?? 8;
  if (!Number.isSafeInteger(limit) || limit < 1 || limit > 8) {
    throw new SaiakeraPlanError(
      `invalid_limit: limit ${String(limit)} is outside the admitted 1..=8 policy`,
    );
  }
  const look = options.look ?? "neutral";
  if (look !== "neutral" && look !== "blue-night") {
    throw new SaiakeraPlanError(
      `invalid_look: unknown look "${look}"; permitted choices: neutral, blue-night`,
    );
  }
  if (options.gapPolicy !== undefined && !GAP_POLICY_WORDS.includes(options.gapPolicy)) {
    throw new SaiakeraPlanError(
      `invalid_animatic: unknown gap policy "${options.gapPolicy}"; permitted choices: ${GAP_POLICY_WORDS.join(", ")}`,
    );
  }
  let outputRate: FrameRateView | undefined;
  if (options.outputRate !== undefined) {
    const { numerator, denominator } = options.outputRate;
    if (
      !Number.isSafeInteger(numerator) ||
      !Number.isSafeInteger(denominator) ||
      numerator < 1 ||
      denominator < 1
    ) {
      throw new SaiakeraPlanError(
        "invalid_animatic: output_rate numerator and denominator must be positive integers",
      );
    }
    outputRate = { numerator, denominator };
  }
  let edges: readonly AnimaticEdgeInput[] | undefined;
  if (options.edges !== undefined) {
    if (options.edges.length > MAX_ANIMATIC_EDGES) {
      throw new SaiakeraPlanError(
        `invalid_animatic: ${options.edges.length} retime edges exceed the ${MAX_ANIMATIC_EDGES} cap`,
      );
    }
    for (const edge of options.edges) {
      if (
        !Number.isSafeInteger(edge?.boundary) ||
        !Number.isSafeInteger(edge?.frame) ||
        edge.boundary < 1 ||
        edge.frame < 0
      ) {
        throw new SaiakeraPlanError(
          "invalid_animatic: each retime edge names boundary >= 1 and frame >= 0",
        );
      }
    }
    edges = options.edges.map((edge) => ({ boundary: edge.boundary, frame: edge.frame }));
  }
  return {
    orrery_plan: planWireOf(film),
    limit,
    look,
    ...(options.gapPolicy === undefined ? {} : { gap_policy: options.gapPolicy }),
    ...(outputRate === undefined ? {} : { output_rate: outputRate }),
    ...(edges === undefined || edges.length === 0 ? {} : { edges }),
  };
}

/** One held panel range over the montage clock. */
export interface AnimaticRangeView {
  readonly panelIndex: number;
  readonly eventId: string;
  readonly shot: string;
  readonly sourceStart: number;
  readonly sourceEnd: number;
  readonly sourceMontage: number;
  readonly world: number;
  readonly stillRef: string;
}

/** Exact output duration: frames plus the reduced seconds fraction. */
export interface AnimaticDurationView {
  readonly frames: number;
  readonly secondsNumerator: number;
  readonly secondsDenominator: number;
  readonly seconds: number;
}

/** Bounded animatic range manifest, published before encoding. */
export interface AnimaticManifestView {
  readonly schema: typeof ANIMATIC_SCHEMA;
  readonly artifactKind: string;
  readonly certifiesContinuousAction: boolean;
  readonly sourceRevision: string;
  readonly boardRevision: string;
  readonly animaticRevision: string;
  readonly editCount: number;
  readonly manifestDigest: string;
  readonly totalSourceFrames: number;
  readonly sourceRate: FrameRateView;
  readonly outputRate: FrameRateView;
  readonly outputFrames: number;
  readonly duration: AnimaticDurationView;
  readonly gapPolicy: string;
  readonly fills: readonly { panelIndex: number; start: number; end: number }[];
  readonly ranges: readonly AnimaticRangeView[];
  readonly outputRanges: readonly (readonly [number, number])[];
  readonly distinctSourceStills: number;
  readonly heldSourceFrames: number;
  readonly approvesTake: boolean;
}

/** Bounded result descriptor of one animatic encode. */
export interface AnimaticReportView {
  readonly schema: string;
  readonly artifactKind: string;
  readonly certifiesContinuousAction: boolean;
  readonly sourceRevision: string;
  readonly boardRevision: string;
  readonly animaticRevision: string;
  readonly manifestDigest: string;
  readonly backend: string;
  readonly profile: {
    readonly width: number;
    readonly height: number;
    readonly outputRate: FrameRateView;
    readonly range: string;
    readonly pixelFormat: string;
    readonly encoder: string;
    readonly crf: number;
  };
  readonly encoder: { readonly name: string; readonly ffmpegVersion: string } | null;
  readonly outputFrames: number;
  readonly duration: AnimaticDurationView;
  readonly coverage: {
    readonly kind: string;
    readonly outputFramesCovered: number;
    readonly totalOutputFrames: number;
    readonly distinctSourceStills: number;
    readonly heldFrames: number;
    readonly continuousActionVerified: boolean;
  };
  readonly movieDigest: string;
  readonly movieBytes: number;
  readonly counters: {
    readonly sceneRenders: number;
    readonly stillDecodes: number;
    readonly decodeCacheHits: number;
    readonly framesEncoded: number;
    readonly rasterizationsBefore: number;
    readonly rasterizationsAfter: number;
  };
  readonly approvesTake: boolean;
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

function reqPair(record: Record<string, unknown>, key: string, what: string): readonly [number, number] {
  const values = reqArray(record, key, what);
  const from = values[0];
  const until = values[1];
  if (typeof from !== "number" || typeof until !== "number" || values.length !== 2) {
    throw new SaiakeraTransportError(`${what} field "${key}" is not a frame pair`);
  }
  return [from, until] as const;
}

function parseRate(record: Record<string, unknown>, key: string, what: string): FrameRateView {
  const raw = asRecord(record[key], `${what} ${key}`);
  return {
    numerator: reqNumber(raw, "numerator", `${what} ${key}`),
    denominator: reqNumber(raw, "denominator", `${what} ${key}`),
  };
}

function parseDuration(raw: Record<string, unknown>, what: string): AnimaticDurationView {
  const duration = asRecord(raw["duration"], `${what} duration`);
  return {
    frames: reqNumber(duration, "frames", `${what} duration`),
    secondsNumerator: reqNumber(duration, "seconds_numerator", `${what} duration`),
    secondsDenominator: reqNumber(duration, "seconds_denominator", `${what} duration`),
    seconds: reqNumber(duration, "seconds", `${what} duration`),
  };
}

/** Parse a Rust animatic manifest into the typed view. */
export function parseAnimaticManifest(raw: unknown): AnimaticManifestView {
  const record = asRecord(raw, "animatic manifest");
  const schema = reqString(record, "schema", "animatic manifest");
  if (schema !== ANIMATIC_SCHEMA) {
    throw new SaiakeraTransportError(
      `animatic manifest schema "${schema}" is not "${ANIMATIC_SCHEMA}"`,
    );
  }
  const what = "animatic manifest";
  return {
    schema: ANIMATIC_SCHEMA,
    artifactKind: reqString(record, "artifact_kind", what),
    certifiesContinuousAction: record["certifies_continuous_action"] === true,
    sourceRevision: reqString(record, "source_revision", what),
    boardRevision: reqString(record, "board_revision", what),
    animaticRevision: reqString(record, "animatic_revision", what),
    editCount: reqNumber(record, "edit_count", what),
    manifestDigest: reqString(record, "manifest_digest", what),
    totalSourceFrames: reqNumber(record, "total_source_frames", what),
    sourceRate: parseRate(record, "source_rate", what),
    outputRate: parseRate(record, "output_rate", what),
    outputFrames: reqNumber(record, "output_frames", what),
    duration: parseDuration(record, what),
    gapPolicy: reqString(record, "gap_policy", what),
    fills: reqArray(record, "fills", what).map((entry, index) => {
      const fill = asRecord(entry, `${what} fill ${index}`);
      return {
        panelIndex: reqNumber(fill, "panel_index", `${what} fill ${index}`),
        start: reqNumber(fill, "start", `${what} fill ${index}`),
        end: reqNumber(fill, "end", `${what} fill ${index}`),
      };
    }),
    ranges: reqArray(record, "ranges", what).map((entry, index) => {
      const range = asRecord(entry, `${what} range ${index}`);
      return {
        panelIndex: reqNumber(range, "panel_index", `${what} range ${index}`),
        eventId: reqString(range, "event_id", `${what} range ${index}`),
        shot: reqString(range, "shot", `${what} range ${index}`),
        sourceStart: reqNumber(range, "source_start", `${what} range ${index}`),
        sourceEnd: reqNumber(range, "source_end", `${what} range ${index}`),
        sourceMontage: reqNumber(range, "source_montage", `${what} range ${index}`),
        world: reqNumber(range, "world", `${what} range ${index}`),
        stillRef: reqString(range, "still_ref", `${what} range ${index}`),
      };
    }),
    outputRanges: reqArray(record, "output_ranges", what).map((entry, index) => {
      const pair = asRecord({ pair: entry }, `${what} output range ${index}`);
      return reqPair(pair, "pair", `${what} output range ${index}`);
    }),
    distinctSourceStills: reqNumber(record, "distinct_source_stills", what),
    heldSourceFrames: reqNumber(record, "held_source_frames", what),
    approvesTake: record["approves_take"] === true,
  };
}

/** Parse a Rust animatic report into the typed view. */
export function parseAnimaticReport(raw: unknown): AnimaticReportView {
  const record = asRecord(raw, "animatic report");
  const schema = reqString(record, "schema", "animatic report");
  if (schema !== ANIMATIC_REPORT_SCHEMA) {
    throw new SaiakeraTransportError(
      `animatic report schema "${schema}" is not "${ANIMATIC_REPORT_SCHEMA}"`,
    );
  }
  const what = "animatic report";
  const profileRaw = asRecord(record["profile"], `${what} profile`);
  const coverageRaw = asRecord(record["coverage"], `${what} coverage`);
  const countersRaw = asRecord(record["counters"], `${what} counters`);
  const encoderRaw = record["encoder"];
  return {
    schema,
    artifactKind: reqString(record, "artifact_kind", what),
    certifiesContinuousAction: record["certifies_continuous_action"] === true,
    sourceRevision: reqString(record, "source_revision", what),
    boardRevision: reqString(record, "board_revision", what),
    animaticRevision: reqString(record, "animatic_revision", what),
    manifestDigest: reqString(record, "manifest_digest", what),
    backend: reqString(record, "backend", what),
    profile: {
      width: reqNumber(profileRaw, "width", `${what} profile`),
      height: reqNumber(profileRaw, "height", `${what} profile`),
      outputRate: parseRate(profileRaw, "output_rate", `${what} profile`),
      range: reqString(profileRaw, "range", `${what} profile`),
      pixelFormat: reqString(profileRaw, "pixel_format", `${what} profile`),
      encoder: reqString(profileRaw, "encoder", `${what} profile`),
      crf: reqNumber(profileRaw, "crf", `${what} profile`),
    },
    encoder:
      encoderRaw === null || encoderRaw === undefined
        ? null
        : {
            name: reqString(asRecord(encoderRaw, `${what} encoder`), "name", `${what} encoder`),
            ffmpegVersion: reqString(
              asRecord(encoderRaw, `${what} encoder`),
              "ffmpeg_version",
              `${what} encoder`,
            ),
          },
    outputFrames: reqNumber(record, "output_frames", what),
    duration: parseDuration(record, what),
    coverage: {
      kind: reqString(coverageRaw, "kind", `${what} coverage`),
      outputFramesCovered: reqNumber(coverageRaw, "output_frames_covered", `${what} coverage`),
      totalOutputFrames: reqNumber(coverageRaw, "total_output_frames", `${what} coverage`),
      distinctSourceStills: reqNumber(coverageRaw, "distinct_source_stills", `${what} coverage`),
      heldFrames: reqNumber(coverageRaw, "held_frames", `${what} coverage`),
      continuousActionVerified: coverageRaw["continuous_action_verified"] === true,
    },
    movieDigest: reqString(record, "movie_digest", what),
    movieBytes: reqNumber(record, "movie_bytes", what),
    counters: {
      sceneRenders: reqNumber(countersRaw, "scene_renders", `${what} counters`),
      stillDecodes: reqNumber(countersRaw, "still_decodes", `${what} counters`),
      decodeCacheHits: reqNumber(countersRaw, "decode_cache_hits", `${what} counters`),
      framesEncoded: reqNumber(countersRaw, "frames_encoded", `${what} counters`),
      rasterizationsBefore: reqNumber(countersRaw, "rasterizations_before", `${what} counters`),
      rasterizationsAfter: reqNumber(countersRaw, "rasterizations_after", `${what} counters`),
    },
    approvesTake: record["approves_take"] === true,
  };
}
