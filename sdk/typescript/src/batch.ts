// Bounded variant batches (SAI-151, Orbe v2.1): one typed
// request, one expanded variant set, one typed per-item
// output.
//
// An author who wants twenty widths of one procedural
// object sends the base recipe once with an explicit id per
// delta. This module plans that request locally — exactly
// as the orrery preset plans its recipe (SAI-150): planning
// is pure, zero host calls, renders or processes start
// here — and types the summary Rust returns from
// `evaluate_batch` (see `src/procedural/batch.rs`):
//
// - `planBatch` validates an explicit variant list: every
//   id a catalog identifier, no duplicates, at most
//   `MAX_BATCH_ITEMS` variants. Planning failures raise
//   SaiakeraPlanError before any evaluation, mirroring the
//   Rust preflight codes (`duplicate_variant_id`,
//   `invalid_variant_id`, `batch_limit_exceeded`,
//   `empty_batch`) that Rust enforces authoritatively.
// - `expandAxes` builds the same list from a bounded
//   product of named axes. The product is computed from
//   axis lengths before any identity materializes; an
//   overflowing product raises `variant_product_overflow`
//   at planning time. Generated ids join axis assignments
//   (`width-m3f19999a_height-m3ecccccd`) with f32-bit tags
//   identical to Rust's, so the same axes name the same
//   variants on both sides without duplicating the base
//   recipe.
// - `parseBatchReport` turns a Rust batch summary into the
//   typed per-item view: bounded observations at full
//   precision (never rounded here), located per-item
//   failures, aggregate totals, and revision-bound detail
//   handles. Rust remains the only authority for resolution
//   and its fingerprints; this parser invents no numbers.
//
// There is no batch CLI command yet: submission of a planned
// request to the engine is Rust's `evaluate_batch` call.
// The planned request is already the exact wire document
// that call consumes (serde shape of `BatchRequest`).

import { SaiakeraPlanError } from "./authoring.js";
import { SaiakeraTransportError } from "./errors.js";

/** Maximum variants one batch request may name (Rust `MAX_BATCH_ITEMS`). */
export const MAX_BATCH_ITEMS = 256;
/** Maximum named axes of one axes product (Rust `MAX_BATCH_AXES`). */
export const MAX_BATCH_AXES = 8;
/** Schema identifier of a Rust batch summary (`BATCH_SCHEMA`). */
export const BATCH_REPORT_SCHEMA = "saiakera.procedural-batch.v1";

/** Maximum catalog-identifier length, mirrored from Rust (48). */
const MAX_ID_LEN = 48;

/**
 * One unit-tagged parameter value, in the exact wire shape
 * of Rust's `ParamValue`: a single-key object naming the
 * unit (`length` meters, `angle` radians, `scalar`
 * dimensionless, `count`, `bool`, `choice`).
 */
export type BatchParamValue =
  | { readonly length: number }
  | { readonly angle: number }
  | { readonly scalar: number }
  | { readonly count: number }
  | { readonly bool: boolean }
  | { readonly choice: string };

/** A length in meters. */
export function paramLength(value: number): BatchParamValue {
  return { length: value };
}

/** An angle in radians. */
export function paramAngle(value: number): BatchParamValue {
  return { angle: value };
}

/** A dimensionless number. */
export function paramScalar(value: number): BatchParamValue {
  return { scalar: value };
}

/** An integer count. */
export function paramCount(value: number): BatchParamValue {
  return { count: value };
}

/** A boolean flag. */
export function paramBool(value: boolean): BatchParamValue {
  return { bool: value };
}

/** A choice option name. */
export function paramChoice(value: string): BatchParamValue {
  return { choice: value };
}

/** The small edit one variant applies to the base invocation. */
export interface BatchVariantDelta {
  /** Parameter values by name; each replaces the base value. */
  readonly parameters?: Readonly<Record<string, BatchParamValue>>;
  /** Variation seed; absent keeps the base invocation's seed. */
  readonly seed?: number;
}

/** One named variant: stable explicit id plus its delta. */
export interface BatchVariantInput {
  /** Stable variant identity (a catalog identifier). */
  readonly id: string;
  /** The variant's edit over the base invocation. */
  readonly delta?: BatchVariantDelta;
}

/** Base invocation every delta edits. */
export interface BatchBaseInput {
  /** Parameter values by name. */
  readonly parameters?: Readonly<Record<string, BatchParamValue>>;
  /** Deterministic variation seed (safe-integer number). */
  readonly seed?: number;
}

/** Planning input of [`planBatch`]. */
export interface BatchPlanInput {
  /** Catalog id of the base recipe, sent once. */
  readonly recipeId: string;
  /** Base invocation (defaults: no parameters, seed 0). */
  readonly base?: BatchBaseInput;
  /** Named variants, in authoring order. */
  readonly variants: readonly BatchVariantInput[];
}

/** One named axis of a variant product. */
export interface BatchNamedAxis {
  /** Declared parameter name this axis varies. */
  readonly parameter: string;
  /** Values the parameter takes, in axis order. */
  readonly values: readonly BatchParamValue[];
}

/** The wire document `BatchRequest` (Rust serde) consumes. */
export interface BatchRequestWire {
  readonly recipe_id: string;
  readonly base: {
    readonly parameters: Readonly<Record<string, BatchParamValue>>;
    readonly seed: number;
  };
  readonly variants: readonly {
    readonly id: string;
    readonly delta: {
      readonly parameters: Readonly<Record<string, BatchParamValue>>;
      readonly seed?: number;
    };
  }[];
}

function deepFreeze<T>(value: T): T {
  if (value !== null && typeof value === "object") {
    for (const nested of Object.values(value as Record<string, unknown>)) {
      deepFreeze(nested);
    }
    Object.freeze(value);
  }
  return value;
}

/** Mirror of Rust `valid_catalog_id` (at most 48 chars). */
export function isValidBatchId(id: string): boolean {
  return (
    typeof id === "string" &&
    id.length > 0 &&
    id.length <= MAX_ID_LEN &&
    /^[A-Za-z0-9_-]+$/.test(id)
  );
}

function checkSeed(seed: number | undefined, where: string): number {
  if (seed === undefined) return 0;
  if (!Number.isSafeInteger(seed) || seed < 0) {
    throw new SaiakeraPlanError(
      `${where} seed must be a non-negative safe integer, got ${String(seed)}`,
    );
  }
  return seed;
}

function freezeParameters(
  parameters: Readonly<Record<string, BatchParamValue>> | undefined,
): Record<string, BatchParamValue> {
  const out: Record<string, BatchParamValue> = {};
  for (const [name, value] of Object.entries(parameters ?? {})) {
    if (value === null || typeof value !== "object" || Object.keys(value).length !== 1) {
      throw new SaiakeraPlanError(
        `parameter "${name}" needs a unit-tagged value ({length}, {angle}, {scalar}, {count}, {bool} or {choice})`,
      );
    }
    out[name] = { ...value };
  }
  return out;
}

/**
 * Plan one batch request: the base recipe once, the base
 * invocation, and the explicit named variants. Pure local
 * validation — duplicate or invalid ids, an empty list and
 * an over-cap list fail here, before any evaluation, with
 * the same stable codes Rust enforces. The result is the
 * exact wire document Rust's `BatchRequest` deserializes.
 */
export function planBatch(input: BatchPlanInput): BatchRequestWire {
  if (input === null || typeof input !== "object") {
    throw new SaiakeraPlanError("a batch plan needs a request object");
  }
  if (!isValidBatchId(input.recipeId)) {
    throw new SaiakeraPlanError(
      `recipe id "${String(input.recipeId)}" is not a valid identifier (at most ${MAX_ID_LEN} characters of letters, digits, '-' or '_')`,
    );
  }
  const variants = input.variants ?? [];
  if (variants.length === 0) {
    throw new SaiakeraPlanError("empty_batch: a batch request names no variants");
  }
  if (variants.length > MAX_BATCH_ITEMS) {
    throw new SaiakeraPlanError(
      `batch_limit_exceeded: a batch request names at most ${MAX_BATCH_ITEMS} variants, not ${variants.length}`,
    );
  }
  const seen = new Set<string>();
  const planned = variants.map((variant, index) => {
    if (!isValidBatchId(variant.id)) {
      throw new SaiakeraPlanError(
        `invalid_variant_id: variant id "${String(variant.id)}" at variants[${index}] is not a valid identifier`,
      );
    }
    if (seen.has(variant.id)) {
      throw new SaiakeraPlanError(
        `duplicate_variant_id: variant id "${variant.id}" is named twice`,
      );
    }
    seen.add(variant.id);
    const delta: { parameters: Record<string, BatchParamValue>; seed?: number } = {
      parameters: freezeParameters(variant.delta?.parameters),
    };
    if (variant.delta?.seed !== undefined) {
      delta.seed = checkSeed(variant.delta.seed, `variants[${index}]`);
    }
    return { id: variant.id, delta };
  });
  return deepFreeze({
    recipe_id: input.recipeId,
    base: {
      parameters: freezeParameters(input.base?.parameters),
      seed: checkSeed(input.base?.seed, "base"),
    },
    variants: planned,
  });
}

/**
 * The deterministic tag of one axis value, identical to
 * Rust's `axis_value_tag`: a unit letter plus the canonical
 * encoding (f32 bit pattern in hex for length/angle/scalar,
 * decimal for counts, `b0`/`b1`, `choice-<option>`).
 */
export function axisValueTag(value: BatchParamValue): string {
  if ("length" in value) return `m${f32Bits(value.length)}`;
  if ("angle" in value) return `a${f32Bits(value.angle)}`;
  if ("scalar" in value) return `s${f32Bits(value.scalar)}`;
  if ("count" in value) return `c${value.count}`;
  if ("bool" in value) return `b${value.bool ? 1 : 0}`;
  return `choice-${value.choice}`;
}

function f32Bits(value: number): string {
  const buffer = new ArrayBuffer(4);
  const view = new DataView(buffer);
  view.setFloat32(0, Math.fround(value), true);
  return view.getUint32(0, true).toString(16).padStart(8, "0");
}

/**
 * Expand a bounded product of named axes into explicit
 * variants. The product is folded from axis lengths —
 * stopping as soon as it exceeds the cap — before any
 * identity materializes, so an overflowing product fails
 * with `variant_product_overflow` and no partial list.
 * Each generated id joins its assignments in declaration
 * order; each delta carries exactly those assignments.
 */
export function expandAxes(
  axes: readonly BatchNamedAxis[],
): readonly { readonly id: string; readonly delta: BatchVariantDelta }[] {
  if (!Array.isArray(axes) || axes.length === 0) {
    throw new SaiakeraPlanError("empty_batch: an axes product needs at least one named axis");
  }
  if (axes.length > MAX_BATCH_AXES) {
    throw new SaiakeraPlanError(
      `batch_limit_exceeded: an axes product declares at most ${MAX_BATCH_AXES} axes, not ${axes.length}`,
    );
  }
  const seenParameters = new Set<string>();
  for (const [index, axis] of axes.entries()) {
    if (!isValidBatchId(axis.parameter)) {
      throw new SaiakeraPlanError(
        `axis parameter "${String(axis.parameter)}" at axes[${index}] is not a valid identifier`,
      );
    }
    if (seenParameters.has(axis.parameter)) {
      throw new SaiakeraPlanError(
        `axis parameter "${axis.parameter}" is declared twice`,
      );
    }
    seenParameters.add(axis.parameter);
    if (!Array.isArray(axis.values) || axis.values.length === 0) {
      throw new SaiakeraPlanError(
        `empty_batch: axis "${axis.parameter}" declares no values`,
      );
    }
  }
  // Checked product from lengths alone, capped early: no
  // identity exists yet when this rejects.
  let product = 1;
  for (const axis of axes) {
    product *= axis.values.length;
    if (product > MAX_BATCH_ITEMS) {
      throw new SaiakeraPlanError(
        `variant_product_overflow: the axes product would materialize more than ${MAX_BATCH_ITEMS} variants`,
      );
    }
  }
  let combos: { id: string; parameters: Record<string, BatchParamValue> }[] = [
    { id: "", parameters: {} },
  ];
  for (const axis of axes) {
    const next: { id: string; parameters: Record<string, BatchParamValue> }[] = [];
    for (const combo of combos) {
      for (const value of axis.values) {
        const segment = `${axis.parameter}-${axisValueTag(value)}`;
        next.push({
          id: combo.id === "" ? segment : `${combo.id}_${segment}`,
          parameters: { ...combo.parameters, [axis.parameter]: { ...value } },
        });
      }
    }
    combos = next;
  }
  return deepFreeze(
    combos.map((combo) => {
      if (!isValidBatchId(combo.id)) {
        throw new SaiakeraPlanError(
          `invalid_variant_id: generated variant id "${combo.id}" is not a valid identifier`,
        );
      }
      return { id: combo.id, delta: { parameters: combo.parameters } };
    }),
  );
}

/**
 * Plan a batch from a bounded product of named axes over
 * one base recipe and invocation — the same request
 * [`planBatch`] would produce from the expanded list.
 */
export function batchFromAxes(input: {
  readonly recipeId: string;
  readonly base?: BatchBaseInput;
  readonly axes: readonly BatchNamedAxis[];
}): BatchRequestWire {
  return planBatch({
    recipeId: input.recipeId,
    base: input.base,
    variants: expandAxes(input.axes),
  });
}

// ---------------------------------------------------------------------
// Typed per-item output: the Rust summary, parsed without
// inventing or rounding any number.
// ---------------------------------------------------------------------

/**
 * Bounded view of one resolved descriptor, in Rust's wire
 * shape: one key naming the kind. Indexed meshes summarize
 * by counts; their buffers stay in the retained Rust asset.
 */
export type BatchDescriptorView =
  | { readonly box: { readonly size: readonly [number, number, number] } }
  | {
      readonly sphere: {
        readonly radius: number;
        readonly segments: number;
        readonly rings: number;
      };
    }
  | {
      readonly capsule: {
        readonly radius: number;
        readonly length: number;
        readonly segments: number;
        readonly hemisphere_rings: number;
      };
    }
  | {
      readonly cylinder: {
        readonly radius: number;
        readonly height: number;
        readonly segments: number;
      };
    }
  | {
      readonly cone: {
        readonly radius: number;
        readonly height: number;
        readonly segments: number;
      };
    }
  | {
      readonly frustum: {
        readonly radius_bottom: number;
        readonly radius_top: number;
        readonly height: number;
        readonly segments: number;
      };
    }
  | {
      readonly ellipsoid: {
        readonly radii: readonly [number, number, number];
        readonly segments: number;
        readonly rings: number;
      };
    }
  | {
      readonly revolution: {
        /** Profile points `[radius, y]` in meters. */
        readonly profile: readonly (readonly [number, number])[];
        readonly segments: number;
      };
    }
  | {
      readonly indexed_mesh: {
        readonly vertices: number;
        readonly indices: number;
      };
    };

/** One part of a variant observation (no mesh buffers). */
export interface BatchPartView {
  readonly id: string;
  readonly actor: string;
  readonly part: string;
  readonly kind: string;
  readonly descriptor: BatchDescriptorView | null;
  readonly placementLinear: readonly [
    readonly [number, number, number],
    readonly [number, number, number],
    readonly [number, number, number],
  ];
  readonly placementTranslation: readonly [number, number, number];
  readonly vertices: number;
  readonly triangles: number;
}

/** One semantic anchor in asset-root space, meters. */
export interface BatchAnchorView {
  readonly id: string;
  readonly name: string;
  readonly partId: string | null;
  readonly position: readonly [number, number, number];
}

/** One direct dependency instantiation with its fingerprint. */
export interface BatchDependencyView {
  readonly namespace: string;
  readonly recipeId: string;
  readonly fingerprint: string;
}

/**
 * The usable observation of one successful variant. Every
 * measurement is carried at the full precision Rust stored;
 * this SDK never rounds — display rounding is the caller's
 * independent choice.
 */
export interface BatchObservationView {
  readonly id: string;
  readonly fingerprint: string;
  readonly generatorVersion: number;
  readonly seed: number;
  readonly parameters: Readonly<Record<string, BatchParamValue>>;
  readonly parts: readonly BatchPartView[];
  readonly anchors: readonly BatchAnchorView[];
  readonly dependencies: readonly BatchDependencyView[];
  readonly vertices: number;
  readonly triangles: number;
  readonly residentBytes: number;
  readonly expansionBytes: number;
  readonly cacheHit: boolean;
  /** Revision-bound handle for Rust's detail resolution. */
  readonly detailHandle: string;
}

/** One located per-item failure. */
export interface BatchItemFailureView {
  readonly code: string;
  readonly message: string;
  readonly path: string | null;
}

/** The outcome of one variant: observation or located failure. */
export type BatchItemView =
  | { readonly id: string; readonly status: "ok"; readonly observation: BatchObservationView }
  | { readonly id: string; readonly status: "error"; readonly error: BatchItemFailureView };

/** Aggregate accounting of one batch evaluation. */
export interface BatchTotalsView {
  readonly requested: number;
  readonly succeeded: number;
  readonly failed: number;
  readonly cacheHits: number;
  readonly visits: number;
  readonly residentBytes: number;
  readonly expansionBytes: number;
  readonly triangles: number;
  readonly vertices: number;
}

/** The bounded summary of one batch evaluation. */
export interface BatchReportView {
  readonly schema: typeof BATCH_REPORT_SCHEMA;
  readonly recipeId: string;
  readonly recipeRevision: string;
  readonly generatorVersion: number;
  readonly batchRevision: string;
  /** False when any variant failed; observations stay usable. */
  readonly complete: boolean;
  /** Per-variant outcomes keyed by stable id. */
  readonly items: Readonly<Record<string, BatchItemView>>;
  readonly totals: BatchTotalsView;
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
  if (typeof value !== "number" || !Number.isFinite(value)) {
    throw new SaiakeraTransportError(`${what} is missing numeric field "${key}"`);
  }
  return value;
}

function reqBool(record: Record<string, unknown>, key: string, what: string): boolean {
  const value = record[key];
  if (typeof value !== "boolean") {
    throw new SaiakeraTransportError(`${what} is missing boolean field "${key}"`);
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

function numTriple(value: unknown, what: string): readonly [number, number, number] {
  if (!Array.isArray(value) || value.length !== 3 || value.some((v) => typeof v !== "number")) {
    throw new SaiakeraTransportError(`${what} is not a numeric triple`);
  }
  return [value[0] as number, value[1] as number, value[2] as number];
}

function parseParamValue(value: unknown, what: string): BatchParamValue {
  const record = asRecord(value, what);
  const keys = Object.keys(record);
  if (keys.length !== 1) {
    throw new SaiakeraTransportError(`${what} is not a unit-tagged value`);
  }
  const key = keys[0] as string;
  const inner = record[key];
  switch (key) {
    case "length":
    case "angle":
    case "scalar":
      if (typeof inner !== "number") throw new SaiakeraTransportError(`${what}.${key} is not a number`);
      return { [key]: inner } as BatchParamValue;
    case "count":
      if (typeof inner !== "number") throw new SaiakeraTransportError(`${what}.count is not a number`);
      return { count: inner };
    case "bool":
      if (typeof inner !== "boolean") throw new SaiakeraTransportError(`${what}.bool is not a boolean`);
      return { bool: inner };
    case "choice":
      if (typeof inner !== "string") throw new SaiakeraTransportError(`${what}.choice is not a string`);
      return { choice: inner };
    default:
      throw new SaiakeraTransportError(`${what} names unknown unit "${key}"`);
  }
}

function parseDescriptor(value: unknown, what: string): BatchDescriptorView | null {
  if (value === null || value === undefined) return null;
  const record = asRecord(value, what);
  const keys = Object.keys(record);
  if (keys.length !== 1) {
    throw new SaiakeraTransportError(`${what} is not a descriptor view`);
  }
  // Rust owns the descriptor vocabulary; the fields pass
  // through typed by kind, never reinterpreted here.
  return record as unknown as BatchDescriptorView;
}

function parseObservation(
  id: string,
  raw: unknown,
): BatchObservationView {
  const record = asRecord(raw, `batch item "${id}" observation`);
  const parametersRaw = asRecord(record["parameters"], `batch item "${id}" parameters`);
  const parameters: Record<string, BatchParamValue> = {};
  for (const [name, value] of Object.entries(parametersRaw)) {
    parameters[name] = parseParamValue(value, `parameter "${name}"`);
  }
  const parts = reqArray(record, "parts", "observation").map((partRaw, index) => {
    const part = asRecord(partRaw, `observation.parts[${index}]`);
    const linear = reqArray(part, "placement_linear", "part");
    if (linear.length !== 3) {
      throw new SaiakeraTransportError(`observation.parts[${index}] placement_linear is not 3 columns`);
    }
    return {
      id: reqString(part, "id", "part"),
      actor: reqString(part, "actor", "part"),
      part: reqString(part, "part", "part"),
      kind: reqString(part, "kind", "part"),
      descriptor: parseDescriptor(part["descriptor"], `observation.parts[${index}].descriptor`),
      placementLinear: linear.map((col, c) =>
        numTriple(col, `observation.parts[${index}].placement_linear[${c}]`),
      ) as unknown as BatchPartView["placementLinear"],
      placementTranslation: numTriple(
        part["placement_translation"],
        `observation.parts[${index}].placement_translation`,
      ),
      vertices: reqNumber(part, "vertices", "part"),
      triangles: reqNumber(part, "triangles", "part"),
    } satisfies BatchPartView;
  });
  const anchors = reqArray(record, "anchors", "observation").map((anchorRaw, index) => {
    const anchor = asRecord(anchorRaw, `observation.anchors[${index}]`);
    const partId = anchor["part_id"];
    return {
      id: reqString(anchor, "id", "anchor"),
      name: reqString(anchor, "name", "anchor"),
      partId: partId === null || partId === undefined ? null : String(partId),
      position: numTriple(anchor["position"], `observation.anchors[${index}].position`),
    } satisfies BatchAnchorView;
  });
  const dependencies = reqArray(record, "dependencies", "observation").map((depRaw, index) => {
    const dep = asRecord(depRaw, `observation.dependencies[${index}]`);
    return {
      namespace: reqString(dep, "namespace", "dependency"),
      recipeId: reqString(dep, "recipe_id", "dependency"),
      fingerprint: reqString(dep, "fingerprint", "dependency"),
    } satisfies BatchDependencyView;
  });
  return {
    id: reqString(record, "id", "observation"),
    fingerprint: reqString(record, "fingerprint", "observation"),
    generatorVersion: reqNumber(record, "generator_version", "observation"),
    seed: reqNumber(record, "seed", "observation"),
    parameters,
    parts,
    anchors,
    dependencies,
    vertices: reqNumber(record, "vertices", "observation"),
    triangles: reqNumber(record, "triangles", "observation"),
    residentBytes: reqNumber(record, "resident_bytes", "observation"),
    expansionBytes: reqNumber(record, "expansion_bytes", "observation"),
    cacheHit: reqBool(record, "cache_hit", "observation"),
    detailHandle: reqString(record, "detail_handle", "observation"),
  };
}

/**
 * Parse a Rust batch summary into the typed per-item view.
 * Shape failures raise SaiakeraTransportError: a malformed
 * summary is a transport defect, never a measured result.
 * Numbers pass through unrounded and unreinterpreted.
 */
export function parseBatchReport(value: unknown): BatchReportView {
  const record = asRecord(value, "batch report");
  const schema = reqString(record, "schema", "batch report");
  if (schema !== BATCH_REPORT_SCHEMA) {
    throw new SaiakeraTransportError(
      `batch report schema "${schema}" is not "${BATCH_REPORT_SCHEMA}"`,
    );
  }
  const itemsRaw = asRecord(record["items"], "batch report items");
  const items: Record<string, BatchItemView> = {};
  for (const [id, itemRaw] of Object.entries(itemsRaw)) {
    const item = asRecord(itemRaw, `batch item "${id}"`);
    const status = reqString(item, "status", `batch item "${id}"`);
    const itemId = reqString(item, "id", `batch item "${id}"`);
    if (status === "ok") {
      items[id] = {
        id: itemId,
        status: "ok",
        observation: parseObservation(itemId, item["observation"]),
      };
    } else if (status === "error") {
      const error = asRecord(item["error"], `batch item "${id}" error`);
      const path = error["path"];
      items[id] = {
        id: itemId,
        status: "error",
        error: {
          code: reqString(error, "code", "item error"),
          message: reqString(error, "message", "item error"),
          path: path === null || path === undefined ? null : String(path),
        },
      };
    } else {
      throw new SaiakeraTransportError(`batch item "${id}" has unknown status "${status}"`);
    }
  }
  const totals = asRecord(record["totals"], "batch report totals");
  return {
    schema: BATCH_REPORT_SCHEMA,
    recipeId: reqString(record, "recipe_id", "batch report"),
    recipeRevision: reqString(record, "recipe_revision", "batch report"),
    generatorVersion: reqNumber(record, "generator_version", "batch report"),
    batchRevision: reqString(record, "batch_revision", "batch report"),
    complete: reqBool(record, "complete", "batch report"),
    items,
    totals: {
      requested: reqNumber(totals, "requested", "batch totals"),
      succeeded: reqNumber(totals, "succeeded", "batch totals"),
      failed: reqNumber(totals, "failed", "batch totals"),
      cacheHits: reqNumber(totals, "cache_hits", "batch totals"),
      visits: reqNumber(totals, "visits", "batch totals"),
      residentBytes: reqNumber(totals, "resident_bytes", "batch totals"),
      expansionBytes: reqNumber(totals, "expansion_bytes", "batch totals"),
      triangles: reqNumber(totals, "triangles", "batch totals"),
      vertices: reqNumber(totals, "vertices", "batch totals"),
    },
  };
}
