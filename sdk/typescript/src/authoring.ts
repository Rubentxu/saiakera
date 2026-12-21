// Authoring plans (SAI-147 AC7/AC8): typed installed presets
// planned locally, submitted authoritatively to Rust.
//
// `sai.direct(intent)` turns an intent for an installed preset
// operation (clock-range, rehearsal) plus its loaded descriptor
// (a describe card) into an immutable plan: effective arguments,
// per-field provenance, the recipe (operation) identity and its
// version. Planning is pure — it starts zero host calls,
// renders, jobs or writes; the descriptor was already loaded by
// the caller, and the engine is only contacted on submission.
//
// `sai.film(...).scene(...)` composes the long form against the
// same plan root: a film intent with scenes, each scene derived
// by returning a new builder (the source builder and plan are
// preserved untouched). Both forms fail before evaluation on
// misspelled or unknown fields, missing required inputs,
// conflicting duration vs frame count, duplicate shots and
// unsupported combinations. Submission stays Rust's call:
// clock-range and rehearsal plans run through the existing
// client calls, and film plans compile to Film documents that
// Rust validates when read.

import {
  EffectiveRevision,
  FilmId,
  MontageFrame,
  ShotId,
  WorldFrame,
  frameNumber,
} from "./brands.js";
import { DescribeCard } from "./discovery-types.js";
import { SaiakeraError } from "./errors.js";
import type { Film } from "./generated.js";
import { Seed, seedToWire } from "./seed.js";

/** A plan authoring failure, raised before any evaluation. */
export class SaiakeraPlanError extends SaiakeraError {
  constructor(message: string) {
    super("invalid_plan", message);
  }
}

/** Where an effective argument value came from. */
export type ArgSource = "intent" | "preset-default" | "client-default";

/** Provenance of one effective argument. */
export interface ArgProvenance {
  source: ArgSource;
}

/** Typed intent for the installed clock-range preset. */
export interface ClockRangeIntent {
  operation: "clock-range";
  start: MontageFrame;
  end: MontageFrame;
  /**
   * Effective selected-assembly revision the clock was inspected
   * at (the descriptor's required `base_revision` input). The CLI
   * transport resolves the film file itself and does not consume
   * it; take-aware transports (MCP-shaped) guard on it in Rust.
   */
  effectiveRevision: EffectiveRevision;
}

/**
 * Authoring fields a preset accepts beyond its descriptor inputs,
 * declared once here: `seed` is the SDK's exact-decimal CLI flag
 * (`--seed=N`), which the rehearsal descriptor does not list.
 * Anything else unknown still fails planning.
 */
const PRESET_EXTRA_FIELDS: Record<string, readonly string[]> = {
  rehearsal: ["seed"],
  "clock-range": [],
};

/** Typed intent for the installed rehearsal preset. */
export interface RehearsalIntent {
  operation: "rehearsal";
  scenePath: string;
  seed?: Seed;
  frame?: WorldFrame;
}

/** Every installed preset intent `direct` can plan. */
export type DirectIntent = ClockRangeIntent | RehearsalIntent;

/** One scene of a film intent (montage interval, branded clocks). */
export interface SceneIntent {
  shotId: ShotId;
  start: MontageFrame;
  end: MontageFrame;
  /** Declared frame count; must agree with `end - start`. */
  durationFrames?: number;
  worldOrigin: WorldFrame;
  cameraEndCm: number;
}

/** A film intent: the explicit-composition root. */
export interface FilmIntent {
  filmId: FilmId;
  subject?: string;
  fps?: number;
}

/** Root of a direct (preset) plan. */
export interface DirectRoot {
  kind: "direct";
  operation: DirectIntent["operation"];
}

/** Root of a film-composition plan. */
export interface FilmRoot {
  kind: "film";
  film: FilmIntent;
  scenes: readonly SceneIntent[];
  /** Named look carried by `.look(...)` (SAI-170), when set. */
  look?: string;
}

/**
 * Named looks the SDK can plan (SAI-170): the same registry
 * the Rust `saiakera::look` descriptors resolve (`dusk` is
 * the pre-existing dry case; `wet-night` is the wet surface
 * style). A look name is authoring metadata on the plan —
 * Rust resolves materials and lighting from the shared
 * descriptor at submission; naming a wet surface style
 * never claims a rain simulation or a measured reflection.
 */
export const LOOK_NAMES = ["dusk", "wet-night"] as const;

/** One permitted named look. */
export type LookName = (typeof LOOK_NAMES)[number];

/** The one typed root both authoring forms compile against. */
export type PlanRoot = DirectRoot | FilmRoot;

/** An immutable authored plan, ready for submission. */
export interface AuthoringPlan {
  readonly root: PlanRoot;
  /** Installed preset operation, or `film` for the long form. */
  readonly operation: string;
  /** Descriptor (build) revision the plan was authored against. */
  readonly recipeVersion: string;
  /** Descriptor cache key at authoring time, when bound. */
  readonly descriptorCacheKey: string | null;
  /** Effective arguments after defaults, wire-shaped. */
  readonly args: Readonly<Record<string, unknown>>;
  /** Per-field provenance of the effective arguments. */
  readonly provenance: Readonly<Record<string, ArgProvenance>>;
  /** A derived plan with patched args; this plan is preserved. */
  withArgs(patch: Record<string, unknown>): AuthoringPlan;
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

function isPlainRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

/**
 * Validate intent fields against a loaded descriptor and build the
 * effective argument record. Unknown or misspelled keys, missing
 * required inputs and descriptor/intent operation mismatches fail
 * here — before evaluation, with the allowed names listed.
 */
function planDirectArgs(
  operation: string,
  intentFields: Record<string, unknown>,
  descriptor: DescribeCard,
): { args: Record<string, unknown>; provenance: Record<string, ArgProvenance> } {
  if (descriptor.name !== operation) {
    throw new SaiakeraPlanError(
      `descriptor is for "${descriptor.name}" but the intent targets "${operation}"; load the matching descriptor first`,
    );
  }
  const allowed = new Map(descriptor.inputs.map((input) => [input.name, input]));
  for (const extra of PRESET_EXTRA_FIELDS[operation] ?? []) {
    if (!allowed.has(extra)) {
      allowed.set(extra, { name: extra, type: "preset-field", required: false });
    }
  }
  // Authoring field names map onto descriptor input names.
  const wireName = (field: string): string => {
    if (operation === "rehearsal" && field === "scenePath") return "scene";
    if (operation === "clock-range" && field === "effectiveRevision") return "base_revision";
    return field;
  };
  const args: Record<string, unknown> = {};
  const provenance: Record<string, ArgProvenance> = {};
  for (const [field, value] of Object.entries(intentFields)) {
    if (value === undefined) continue;
    const name = wireName(field);
    if (!allowed.has(name)) {
      throw new SaiakeraPlanError(
        `unknown field "${field}" for ${operation}; allowed fields: ${[...allowed.keys()].join(", ")}`,
      );
    }
    args[name] = value;
    provenance[name] = { source: "intent" };
  }
  for (const input of descriptor.inputs) {
    if (input.required && !(input.name in args)) {
      throw new SaiakeraPlanError(
        `${operation} requires "${input.name}"${input.limits ? ` (${input.limits})` : ""}; allowed fields: ${[...allowed.keys()].join(", ")}`,
      );
    }
  }
  return { args, provenance };
}

function intentFieldsOf(intent: DirectIntent): Record<string, unknown> {
  if (intent.operation === "clock-range") {
    return {
      start: frameNumber(intent.start),
      end: frameNumber(intent.end),
      effectiveRevision: intent.effectiveRevision,
    };
  }
  return {
    scenePath: intent.scenePath,
    seed: intent.seed === undefined ? undefined : seedToWire(intent.seed),
    frame: intent.frame === undefined ? undefined : frameNumber(intent.frame),
  };
}

/**
 * Plan an installed-preset intent against its loaded descriptor.
 * Pure: no transport run, render, job or write is started.
 */
export function planDirect(intent: DirectIntent, descriptor: DescribeCard): AuthoringPlan {
  const planned = planDirectArgs(intent.operation, intentFieldsOf(intent), descriptor);
  return planDirectFromArgs(intent.operation, planned, descriptor);
}

function planDirectFromArgs(
  operation: DirectIntent["operation"],
  planned: { args: Record<string, unknown>; provenance: Record<string, ArgProvenance> },
  descriptor: DescribeCard,
): AuthoringPlan {
  const root: DirectRoot = { kind: "direct", operation };
  const plan: AuthoringPlan = {
    root: deepFreeze({ ...root }),
    operation,
    recipeVersion: descriptor.revision,
    descriptorCacheKey: descriptor.cache_key,
    args: deepFreeze({ ...planned.args }),
    provenance: deepFreeze({ ...planned.provenance }),
    withArgs(patch: Record<string, unknown>): AuthoringPlan {
      if (!isPlainRecord(patch)) {
        throw new SaiakeraPlanError("withArgs patch must be an object of argument fields");
      }
      const merged: Record<string, unknown> = { ...planned.args, ...patch };
      const rechecked = planDirectArgs(operation, merged, descriptor);
      return planDirectFromArgs(operation, rechecked, descriptor);
    },
  };
  return Object.freeze(plan);
}

const SCENE_FIELDS = ["shotId", "start", "end", "durationFrames", "worldOrigin", "cameraEndCm"];

function validateScene(scene: SceneIntent, existing: readonly SceneIntent[]): SceneIntent {
  if (!isPlainRecord(scene)) {
    throw new SaiakeraPlanError("a scene intent must be an object");
  }
  for (const key of Object.keys(scene)) {
    if (!SCENE_FIELDS.includes(key)) {
      throw new SaiakeraPlanError(
        `unknown scene field "${key}"; allowed fields: ${SCENE_FIELDS.join(", ")}`,
      );
    }
  }
  const start = frameNumber(scene.start);
  const end = frameNumber(scene.end);
  if (end <= start) {
    throw new SaiakeraPlanError(
      `scene "${String(scene.shotId)}" interval [${start}, ${end}) is empty or reversed; author a non-empty montage interval`,
    );
  }
  if (scene.durationFrames !== undefined && scene.durationFrames !== end - start) {
    throw new SaiakeraPlanError(
      `scene "${String(scene.shotId)}" declares durationFrames ${scene.durationFrames} but interval [${start}, ${end}) spans ${end - start} frames; conflicting duration and frame count`,
    );
  }
  if (existing.some((other) => other.shotId === scene.shotId)) {
    throw new SaiakeraPlanError(`duplicate shot "${String(scene.shotId)}" in one film intent`);
  }
  return deepFreeze({ ...scene });
}

/**
 * Immutable film builder: each `scene(...)` returns a new builder
 * carrying the added scene; the source builder is preserved.
 * Planning is pure (zero host calls until submission).
 */
export class FilmBuilder {
  readonly #film: FilmIntent;
  readonly #scenes: readonly SceneIntent[];
  readonly #recipeVersion: string;
  readonly #descriptorCacheKey: string | null;
  readonly #look: string | null;

  constructor(
    film: FilmIntent,
    scenes: readonly SceneIntent[] = [],
    recipeVersion = "unbound",
    descriptorCacheKey: string | null = null,
    look: string | null = null,
  ) {
    this.#film = deepFreeze({ ...film });
    this.#scenes = deepFreeze([...scenes]);
    this.#recipeVersion = recipeVersion;
    this.#descriptorCacheKey = descriptorCacheKey;
    this.#look = look;
  }

  /** Named look carried by this builder, or `null` when unset. */
  get lookName(): string | null {
    return this.#look;
  }

  /** The film intent this builder carries. */
  get filmIntent(): FilmIntent {
    return this.#film;
  }

  /** Scenes authored so far, in authoring order. */
  get scenes(): readonly SceneIntent[] {
    return this.#scenes;
  }

  /** A new builder with `scene` appended; this builder is preserved. */
  scene(scene: SceneIntent): FilmBuilder {
    const validated = validateScene(scene, this.#scenes);
    return new FilmBuilder(
      this.#film,
      [...this.#scenes, validated],
      this.#recipeVersion,
      this.#descriptorCacheKey,
      this.#look,
    );
  }

  /**
   * A new builder carrying the named look (SAI-170); this
   * builder is preserved untouched. The look applies to the
   * already prepared scenes without moving them: Rust
   * resolves material and lighting defaults from the shared
   * descriptor when the plan is submitted. Unknown names
   * fail here, before any evaluation, listing the permitted
   * choices.
   */
  look(name: string): FilmBuilder {
    if (!(LOOK_NAMES as readonly string[]).includes(name)) {
      throw new SaiakeraPlanError(
        `unknown look "${name}"; permitted choices: ${LOOK_NAMES.join(", ")}`,
      );
    }
    return new FilmBuilder(
      this.#film,
      [...this.#scenes],
      this.#recipeVersion,
      this.#descriptorCacheKey,
      name,
    );
  }

  /** Freeze this builder state as a film plan on the shared root. */
  plan(): AuthoringPlan {
    if (this.#scenes.length === 0) {
      throw new SaiakeraPlanError(
        "a film plan needs at least one scene; call .scene(...) before .plan()",
      );
    }
    const root: FilmRoot = deepFreeze({
      kind: "film",
      film: { ...this.#film },
      scenes: [...this.#scenes],
      ...(this.#look !== null ? { look: this.#look } : {}),
    });
    const args: Record<string, unknown> = {
      filmId: this.#film.filmId,
      scenes: this.#scenes.map((scene) => ({
        shotId: scene.shotId,
        start: frameNumber(scene.start),
        end: frameNumber(scene.end),
        worldOrigin: frameNumber(scene.worldOrigin),
        cameraEndCm: scene.cameraEndCm,
      })),
    };
    if (this.#film.subject !== undefined) args["subject"] = this.#film.subject;
    if (this.#film.fps !== undefined) args["fps"] = this.#film.fps;
    if (this.#look !== null) args["look"] = this.#look;
    const provenance: Record<string, ArgProvenance> = {
      filmId: { source: "intent" },
      scenes: { source: "intent" },
    };
    if (this.#film.subject !== undefined) provenance["subject"] = { source: "intent" };
    if (this.#film.fps !== undefined) provenance["fps"] = { source: "intent" };
    if (this.#look !== null) provenance["look"] = { source: "intent" };
    const plan: AuthoringPlan = {
      root,
      operation: "film",
      recipeVersion: this.#recipeVersion,
      descriptorCacheKey: this.#descriptorCacheKey,
      args: deepFreeze(args),
      provenance: deepFreeze(provenance),
      withArgs(): AuthoringPlan {
        throw new SaiakeraPlanError(
          "film plans are edited through the builder (.scene(...)), not argument patches; derive a new builder from the source",
        );
      },
    };
    return Object.freeze(plan);
  }

  /**
   * Compile the authored film to a Film document (generated type).
   * Pure conversion: Rust validates the document authoritatively
   * when it is read or submitted through the CLI/MCP surfaces.
   */
  toFilmDocument(): Film {
    this.plan(); // validation only; the document below is the result
    return {
      version: 1,
      film: String(this.#film.filmId),
      ...(this.#film.fps !== undefined ? { fps: this.#film.fps } : {}),
      shots: this.#scenes.map((scene) => ({
        id: String(scene.shotId),
        start: frameNumber(scene.start),
        end: frameNumber(scene.end),
        world_origin: frameNumber(scene.worldOrigin),
        camera_end_cm: scene.cameraEndCm,
      })),
      ...(this.#film.subject !== undefined ? { subject: this.#film.subject } : {}),
    } as Film;
  }
}
