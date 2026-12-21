// Bounded path sweep planning (SAI-165, Orbe v2.1): a round
// profile carried along a curved path, with supports placed
// by travelled arc length.
//
// The chained authoring form is
//
// ```ts
// const rail = geometry
//   .sweep({ profile: circle(meters(0.04)), path })
//   .supports({ every: meters(1.5) });
// const root = createScene("perimeter").add(rail).root;
// ```
//
// Planning is pure and local, like the batch and authoring
// planners: `sweep(...)` validates its inputs (finite meter
// points, at least two of them, no zero-length segment —
// located at `path[i]`), copies and freezes them, and
// `supports(...)` derives a NEW rail carrying the stations
// at travelled arcs `0, every, 2·every, …`; the
// unsupplemented rail is preserved untouched. `Rail` keeps
// its support end remainder, total path length and stable
// support ids (`<rail>/support_<i>`), and compiles to the
// exact procedural recipe document Rust's `RecipeOp::Sweep`
// consumes (`toRecipeDocument()`), where the same arc rule,
// parallel-transport framing and located rejections (cusps,
// invalid profiles, budgets) are enforced authoritatively:
// Rust remains the only authority for the mesh. This module
// invents no geometry beyond the declared arc-length station
// arithmetic it documents.

import { SaiakeraPlanError } from "./authoring.js";
import { Meter, meterValue, meters } from "./brands.js";

/** Maximum sweep path points, mirrored from Rust (SAI-165). */
export const MAX_PATH_POINTS = 1024;
/** Maximum support stations of one layout, mirrored from Rust. */
export const MAX_SUPPORTS = 1024;
/** Default segments of a `circle(...)` profile, mirrored from Rust. */
export const DEFAULT_CIRCLE_SEGMENTS = 16;

/** One path point: `[x, y, z]` in meters. */
export type RailPoint = readonly [Meter, Meter, Meter];

/** Build one path point from three meter lengths. */
export function point(x: Meter, y: Meter, z: Meter): RailPoint {
  return Object.freeze([x, y, z] as const);
}

/** A round sweep profile: a regular polygon of `segments` points. */
export interface CircleProfile {
  readonly kind: "circle";
  /** Profile radius in meters (finite and positive). */
  readonly radius: Meter;
  /** Polygon points around the circle (3..=256). */
  readonly segments: number;
}

/**
 * The round profile of a rail: `circle(meters(0.04))` is a
 * 4 cm radius tube section. Planning rejects a non-positive
 * or non-finite radius and out-of-range segment counts
 * before any evaluation.
 */
export function circle(radius: Meter, segments: number = DEFAULT_CIRCLE_SEGMENTS): CircleProfile {
  const value = meterValue(radius);
  if (typeof value !== "number" || !Number.isFinite(value) || value <= 0) {
    throw new SaiakeraPlanError(
      `a circle profile radius must be finite and positive, in meters; got ${String(radius)}`,
    );
  }
  if (!Number.isSafeInteger(segments) || segments < 3 || segments > 256) {
    throw new SaiakeraPlanError(
      `a circle profile needs between 3 and 256 segments; got ${String(segments)}`,
    );
  }
  return Object.freeze({ kind: "circle" as const, radius, segments });
}

/** One planned support station on a rail path. */
export interface RailSupportStation {
  /** Station index along the path (0-based). */
  readonly index: number;
  /** Travelled distance from the path start, in meters. */
  readonly arc: Meter;
  /** Interpolated position on the path, in meters. */
  readonly position: RailPoint;
}

/** Input of `geometry.sweep({ profile, path })`. */
export interface SweepInput {
  /** Round (circle) profile of the rail. */
  readonly profile: CircleProfile;
  /** Path points in meters, in travelled order (at least two). */
  readonly path: readonly RailPoint[];
  /** Stable rail id; defaults to `"rail"`. */
  readonly id?: string;
}

/** Support pitch input: `.supports({ every: meters(1.5) })`. */
export interface SupportsInput {
  /** Support pitch in meters (finite and positive). */
  readonly every: Meter;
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

function plainPoint(value: RailPoint, index: number): [number, number, number] {
  if (!Array.isArray(value) || value.length !== 3) {
    throw new SaiakeraPlanError(`path[${index}] must be an [x, y, z] point in meters`);
  }
  const components = value.map((component) => meterValue(component));
  for (let k = 0; k < 3; k += 1) {
    if (typeof components[k] !== "number" || !Number.isFinite(components[k])) {
      throw new SaiakeraPlanError(`path[${index}][${k}] must be finite, in meters`);
    }
  }
  return components as [number, number, number];
}

function segmentLengths(points: readonly (readonly [number, number, number])[]): number[] {
  const lengths: number[] = [];
  for (let i = 0; i + 1 < points.length; i += 1) {
    const a = points[i]!;
    const b = points[i + 1]!;
    const length = Math.hypot(b[0] - a[0], b[1] - a[1], b[2] - a[2]);
    if (length === 0) {
      throw new SaiakeraPlanError(
        `path segment ${i} (path[${i}] -> path[${i + 1}]) has zero length; remove the duplicated point or move it`,
      );
    }
    lengths.push(length);
  }
  return lengths;
}

/**
 * Stations at travelled arcs `0, pitch, 2·pitch, …` along the
 * polyline — the same rule Rust's `support_layout` applies,
 * so resampling an equivalent path keeps every intended
 * station. Returns `null` values never; callers pass a
 * validated pitch and path.
 */
function planStations(
  points: readonly (readonly [number, number, number])[],
  lengths: readonly number[],
  pitch: number,
): { stations: RailSupportStation[]; totalLength: number; endRemainder: number } {
  const cumulative: number[] = [0];
  for (const length of lengths) {
    cumulative.push(cumulative[cumulative.length - 1]! + length);
  }
  const total = cumulative[cumulative.length - 1]!;
  const ratio = total / pitch;
  if (ratio >= MAX_SUPPORTS) {
    throw new SaiakeraPlanError(
      `spacing ${pitch} m over a ${total} m path needs more than ${MAX_SUPPORTS} supports; widen the spacing`,
    );
  }
  const lastIndex = Math.floor(ratio);
  const stations: RailSupportStation[] = [];
  let segment = 0;
  for (let index = 0; index <= lastIndex; index += 1) {
    const arc = Math.min(index * pitch, total);
    while (segment + 1 < lengths.length && arc > cumulative[segment + 1]!) {
      segment += 1;
    }
    const t = Math.min(1, Math.max(0, (arc - cumulative[segment]!) / lengths[segment]!));
    const a = points[segment]!;
    const b = points[segment + 1]!;
    stations.push({
      index,
      arc: meters(arc),
      position: point(
        meters(a[0] + t * (b[0] - a[0])),
        meters(a[1] + t * (b[1] - a[1])),
        meters(a[2] + t * (b[2] - a[2])),
      ),
    });
  }
  return {
    stations,
    totalLength: total,
    endRemainder: total - Math.min(lastIndex * pitch, total),
  };
}

/**
 * An immutable planned rail: a swept profile along a path,
 * optionally supplemented with arc-length supports.
 * `supports(...)` derives a new rail; this rail (and every
 * earlier derivation) is preserved untouched, mesh inputs
 * included — supplementing never changes the sweep itself.
 */
export class Rail {
  readonly #id: string;
  readonly #profile: CircleProfile;
  readonly #path: readonly RailPoint[];
  readonly #points: readonly (readonly [number, number, number])[];
  readonly #lengths: readonly number[];
  readonly #supportSpacing: Meter | null;
  readonly #stations: readonly RailSupportStation[];
  readonly #supportIds: readonly string[];
  readonly #totalLength: number;
  readonly #endRemainder: number | null;

  constructor(
    id: string,
    profile: CircleProfile,
    path: readonly RailPoint[],
    points: readonly (readonly [number, number, number])[],
    lengths: readonly number[],
    supportSpacing: Meter | null = null,
    stations: readonly RailSupportStation[] = [],
    endRemainder: number | null = null,
  ) {
    this.#id = id;
    this.#profile = profile;
    this.#path = path;
    this.#points = points;
    this.#lengths = lengths;
    this.#supportSpacing = supportSpacing;
    this.#stations = stations;
    this.#supportIds = Object.freeze(stations.map((s) => `${id}/support_${s.index}`));
    this.#totalLength = lengths.reduce((sum, length) => sum + length, 0);
    this.#endRemainder = endRemainder;
  }

  /** Stable rail id (the recipe part name). */
  get id(): string {
    return this.#id;
  }

  /** Round profile of the sweep. */
  get profile(): CircleProfile {
    return this.#profile;
  }

  /** Path points in meters, in travelled order (frozen copy). */
  get path(): readonly RailPoint[] {
    return this.#path;
  }

  /** Support pitch in meters, or `null` when unsupplemented. */
  get supportSpacing(): Meter | null {
    return this.#supportSpacing;
  }

  /** Planned support stations (empty when unsupplemented). */
  get supportsList(): readonly RailSupportStation[] {
    return this.#stations;
  }

  /** Stable support ids, `<id>/support_<index>` in travelled order. */
  get supportIds(): readonly string[] {
    return this.#supportIds;
  }

  /** Total travelled path length in meters. */
  get totalLength(): Meter {
    return meters(this.#totalLength);
  }

  /**
   * Distance from the last support to the path end, in
   * meters, in `[0, spacing)`; `null` when unsupplemented.
   */
  get endRemainder(): Meter | null {
    return this.#endRemainder === null ? null : meters(this.#endRemainder);
  }

  /**
   * A new rail carrying supports every `every` meters of
   * travelled arc; this rail is preserved untouched.
   * Re-supplementing replaces the pitch on the derivation
   * only.
   */
  supports(input: SupportsInput): Rail {
    if (input === null || typeof input !== "object") {
      throw new SaiakeraPlanError("supports expects an object like { every: meters(1.5) }");
    }
    const pitch = meterValue(input.every);
    if (typeof pitch !== "number" || !Number.isFinite(pitch) || pitch <= 0) {
      throw new SaiakeraPlanError(
        `support spacing must be finite and positive, in meters; got ${String(input.every)}`,
      );
    }
    const planned = planStations(this.#points, this.#lengths, pitch);
    return new Rail(
      this.#id,
      this.#profile,
      this.#path,
      this.#points,
      this.#lengths,
      input.every,
      Object.freeze(planned.stations),
      planned.endRemainder,
    );
  }

  /**
   * The exact procedural recipe document Rust's sweep
   * operation consumes (one `sweep` part named by this
   * rail's id; `support_spacing` present only when
   * supplemented). Pure planning: Rust validates and builds
   * the mesh authoritatively when the document is resolved.
   */
  toRecipeDocument(): Record<string, unknown> {
    const radius = meterValue(this.#profile.radius);
    const profile = Array.from({ length: this.#profile.segments }, (_, j) => {
      const theta = (2 * Math.PI * j) / this.#profile.segments;
      return [
        { literal: radius * Math.cos(theta) },
        { literal: radius * Math.sin(theta) },
      ];
    });
    const path = this.#points.map((p) => [
      { literal: p[0] },
      { literal: p[1] },
      { literal: p[2] },
    ]);
    const sweepOp: Record<string, unknown> = {
      part: this.#id,
      template: { profile, path, cap_ends: true },
      placement: {
        offset: [{ literal: 0 }, { literal: 0 }, { literal: 0 }],
      },
    };
    if (this.#supportSpacing !== null) {
      sweepOp["support_spacing"] = { literal: meterValue(this.#supportSpacing) };
    }
    return deepFreeze({
      version: 1,
      description: `Curved rail ${this.#id}`,
      provenance: "SAI-165 SDK plan",
      parameters: [],
      parts: [{ sweep: sweepOp }],
      anchors: [],
    });
  }
}

/**
 * Plan a sweep: `geometry.sweep({ profile: circle(meters(0.04)), path })`.
 * The returned rail is unsupplemented; call `.supports(...)`
 * to derive the supported rail. Inputs are copied and
 * frozen, so later mutation of the caller's arrays cannot
 * reach the rail.
 */
export function sweep(input: SweepInput): Rail {
  if (input === null || typeof input !== "object") {
    throw new SaiakeraPlanError("sweep expects an object like { profile: circle(meters(0.04)), path }");
  }
  const { profile, path } = input;
  if (profile === null || typeof profile !== "object" || profile.kind !== "circle") {
    throw new SaiakeraPlanError('sweep expects a circle profile, like circle(meters(0.04))');
  }
  // Re-run the circle constructor checks on the carried values.
  circle(profile.radius, profile.segments);
  const id = input.id ?? "rail";
  if (typeof id !== "string" || id.length === 0 || /[\s/]/.test(id)) {
    throw new SaiakeraPlanError(`a rail id must be a non-empty name without spaces or "/"; got ${String(id)}`);
  }
  if (!Array.isArray(path) || path.length < 2 || path.length > MAX_PATH_POINTS) {
    throw new SaiakeraPlanError(
      `a sweep path needs between 2 and ${MAX_PATH_POINTS} points; got ${Array.isArray(path) ? path.length : "a non-array"}`,
    );
  }
  const points = path.map((value, index) => plainPoint(value, index));
  const lengths = segmentLengths(points);
  const frozenPath = Object.freeze(
    points.map((p) => point(meters(p[0]), meters(p[1]), meters(p[2]))),
  );
  return new Rail(id, profile, frozenPath, Object.freeze(points.map((p) => Object.freeze([...p] as [number, number, number]))), Object.freeze(lengths));
}

/** The geometry planning namespace: `geometry.sweep(...)`. */
export const geometry = Object.freeze({ sweep });

/** One rail entry of a scene root. */
export interface SceneRootRail {
  /** Rail id (recipe part name). */
  readonly id: string;
  /** Stable support ids in travelled order (empty when unsupplemented). */
  readonly supportIds: readonly string[];
  /** Planned support stations (empty when unsupplemented). */
  readonly supports: readonly RailSupportStation[];
  /** Support pitch in meters, or `null` when unsupplemented. */
  readonly supportSpacing: Meter | null;
}

/** The root a scene builder publishes: name, rails and their support ids. */
export interface SceneRoot {
  /** Scene name (the named perimeter). */
  readonly name: string;
  /** Rails added so far, in add order. */
  readonly rails: readonly SceneRootRail[];
}

/**
 * An immutable named scene (the perimeter): `add(rail)`
 * returns a new scene and preserves this one untouched, so
 * the source scene and any unsupplemented rail keep their
 * exact prior shape.
 */
export class SaiakeraScene {
  readonly #name: string;
  readonly #rails: readonly Rail[];

  constructor(name: string, rails: readonly Rail[] = []) {
    this.#name = name;
    this.#rails = Object.freeze([...rails]);
  }

  /** Scene name. */
  get name(): string {
    return this.#name;
  }

  /** Rails added so far, in add order. */
  get rails(): readonly Rail[] {
    return this.#rails;
  }

  /** A new scene with `rail` appended; this scene is preserved. */
  add(rail: Rail): SaiakeraScene {
    if (!(rail instanceof Rail)) {
      throw new SaiakeraPlanError("scene.add expects a rail from geometry.sweep(...)");
    }
    if (this.#rails.some((existing) => existing.id === rail.id)) {
      throw new SaiakeraPlanError(
        `scene "${this.#name}" already carries a rail "${rail.id}"; rail ids are unique per scene`,
      );
    }
    return new SaiakeraScene(this.#name, [...this.#rails, rail]);
  }

  /** The published root: one entry per rail, with its support ids. */
  get root(): SceneRoot {
    return deepFreeze({
      name: this.#name,
      rails: this.#rails.map((rail) => ({
        id: rail.id,
        supportIds: [...rail.supportIds],
        supports: rail.supportsList.map((station) => ({
          index: station.index,
          arc: station.arc,
          position: [...station.position] as [Meter, Meter, Meter],
        })),
        supportSpacing: rail.supportSpacing,
      })),
    });
  }
}

/** Create an empty named scene: `createScene("perimeter")`. */
export function createScene(name: string): SaiakeraScene {
  if (typeof name !== "string" || name.length === 0) {
    throw new SaiakeraPlanError(`a scene needs a non-empty perimeter name; got ${String(name)}`);
  }
  return new SaiakeraScene(name);
}
