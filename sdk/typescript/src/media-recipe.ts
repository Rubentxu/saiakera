// Versioned media recipes (SAI-231 AC1-AC5).
//
// A recipe is a typed, versioned parameterization of the
// comfy-image capability — never the capability itself: the
// descriptor (`character-portrait` v1) names both its
// `capability` and its `recipe_id`/`recipe_version`
// separately, and every operation here keeps them apart.
// The pure helpers below mirror Rust's published defaults
// and refusal codes for one typed authoring request;
// compilation into the declarative digest-bound plan and all
// execution gating stay Rust (`media recipe plan|run`), and
// the plan/describe report types derive from the published
// schemas in `./generated.js`
// (`saiakera.comfy-media-recipe.v1` /
// `saiakera.comfy-recipe-plan.v1` /
// `saiakera.comfy-media-recipe-describe.v1`). Client methods
// (`comfyRecipeDescribe`, `comfyRecipePlan`,
// `comfyRecipeRun`) live in client.ts and map one-to-one to
// the CLI subcommands; the MCP surface publishes the same
// describe/plan reports read-only through `saiakera_discover`.

import { SaiakeraInputError } from "./errors.js";
import {
  COMFY_CFG_MAX,
  COMFY_CFG_MIN,
  COMFY_IMAGE_MAX_DIMENSION_PX,
  COMFY_IMAGE_MIN_DIMENSION_PX,
  EXECUTABLE_SEED_MAX,
} from "./generated.js";
import type {
  CallOptions,
  JobAmount,
  JobCallOptions,
} from "./client.js";

/** Shared catalog-source options for recipe calls. */
export interface ComfyRecipeCatalogOptions {
  /** Served `/object_info` document file building the snapshot. */
  catalogPath?: string;
  /** Snapshot-less: requirements/readiness stay `unknown` (Rust reports, never invents). */
  catalogNone?: boolean;
  /** Loopback endpoint override (CLI adoption stays the default). */
  endpoint?: string;
  /** Per-request timeout (`--timeout-ms`). */
  timeoutMs?: number;
}

/** Options for `comfyRecipeDescribe` (descriptor plus readiness). */
export interface ComfyRecipeDescribeOptions
  extends ComfyRecipeCatalogOptions, CallOptions {
  /** Recipe id; default `character-portrait`. An unknown id throws `comfy_recipe_unknown`. */
  recipeId?: string;
  /** Checkpoint filename readiness is judged for. */
  model?: string;
  /** Resource ids the caller authorizes. */
  authorized?: string[];
}

/** Options for `comfyRecipePlan` (declarative compilation). */
export interface ComfyRecipePlanOptions
  extends ComfyRecipeCatalogOptions, CallOptions {
  /** Recipe id; default `character-portrait`. */
  recipeId?: string;
  /** Catalog revision the authoring targets; a mismatch throws `comfy_prompt_stale`. */
  expectedRevision?: string;
}

/**
 * One typed recipe authoring request: a short semantic
 * `prompt` plus the checkpoint `model` the server catalogs,
 * with the image parameters as typed numbers. Omitted
 * numerics take the recipe's published defaults in Rust
 * (seed 42, steps 20, cfg 7, 512x512); use
 * `portraitRecipeRequest` to resolve them locally first.
 */
export interface MediaRecipeRequestInput {
  /** Short semantic request (required, non-empty). */
  prompt: string;
  /** Checkpoint filename in the server catalog (required). */
  model: string;
  /** Negative prompt text; default empty. */
  negativePrompt?: string;
  /** KSampler seed, 0..=65535 in v1 (generative seed field); default 42. */
  seed?: number;
  /** Sampling steps; default 20. */
  steps?: number;
  /** Classifier-free guidance scale; default 7. */
  cfg?: number;
  /** Width in pixels, 16..8192; default 512. */
  width?: number;
  /** Height in pixels, 16..8192; default 512. */
  height?: number;
  /** Resource ids explicitly authorized (paid node classes must appear here). */
  authorized?: string[];
  /** Optional `saiakera.comfy-runtime-lock.v1` digest recorded in the plan. */
  runtimeLockDigest?: string;
}

/** A recipe request with every default resolved (Rust's published defaults). */
export interface MediaRecipeRequest {
  prompt: string;
  model: string;
  negativePrompt: string;
  seed: number;
  steps: number;
  cfg: number;
  width: number;
  height: number;
  authorized: string[];
  runtimeLockDigest?: string;
}

/**
 * Refuse, before any transport run, a recipe seed the v1
 * executable contract cannot run (SAI-245): anything that is
 * not a safe-integer `number` in 0..=65535 throws the stable
 * `comfy_recipe_invalid_request` — the same code and message
 * Rust publishes for recipe parameters. A `number` past
 * 2^53 - 1 has already rounded at the call site, so it is
 * refused here too, never narrowed into the plan. `undefined`
 * (Rust's default seed 42 applies) always passes.
 */
export function assertExecutableRecipeSeed(seed: number | undefined): void {
  if (seed === undefined) return;
  // SAI-267: the bound is the generated canonical constant
  // (from the published job schema), and the wording is the
  // one Rust's recipe surface publishes — value named, exact-
  // graph alternative stated. The code stays this surface's
  // own `comfy_recipe_invalid_request` (never merged with
  // the job pre-flight `seed_out_of_range`).
  if (!Number.isSafeInteger(seed) || seed < 0 || seed > Number(EXECUTABLE_SEED_MAX)) {
    throw new SaiakeraInputError(
      "comfy_recipe_invalid_request",
      `recipe parameters are invalid: seed ${String(seed)} exceeds the v1 executable range 0..=${EXECUTABLE_SEED_MAX} (generative seed field); exact u64 seeds stay valid in graph authoring and validation, but submission needs a seed within 0..=${EXECUTABLE_SEED_MAX} — nothing was submitted`,
    );
  }
}

/**
 * Resolves one typed portrait request locally, mirroring
 * Rust's recipe defaults and refusal code: an empty prompt
 * or model, a non-integer seed outside 0..=65535, zero steps,
 * a non-finite cfg outside 0..100, or a size outside
 * 16..8192 throws `comfy_recipe_invalid_request` before any
 * transport run — the same verdict `media recipe plan`
 * publishes.
 */
export function portraitRecipeRequest(
  input: MediaRecipeRequestInput,
): MediaRecipeRequest {
  const bad = (message: string): SaiakeraInputError =>
    new SaiakeraInputError("comfy_recipe_invalid_request", message);
  if (input.prompt.trim().length === 0) {
    throw bad("recipe request requires a non-empty `prompt` (the short semantic request)");
  }
  if (input.model.trim().length === 0) {
    throw bad("recipe request requires a non-empty `model` (the template binds a checkpoint)");
  }
  const seed = input.seed ?? 42;
  assertExecutableRecipeSeed(seed);
  const steps = input.steps ?? 20;
  // SAI-267 intentional pair: this upper bound mirrors the
  // published recipe descriptor range ("1..65535"), while
  // Rust's execution validation enforces nonzero steps only
  // — the rules genuinely differ, so no shared constant is
  // generated for steps. Distinct from the seed bound above
  // despite the coincidentally equal number.
  if (!Number.isInteger(steps) || steps < 1 || steps > 65535) {
    throw bad("recipe parameters are invalid: steps cannot be zero");
  }
  const cfg = input.cfg ?? 7;
  if (!Number.isFinite(cfg) || cfg < COMFY_CFG_MIN || cfg > COMFY_CFG_MAX) {
    throw bad(
      `recipe parameters are invalid: cfg must be a finite value within ${COMFY_CFG_MIN}..=${COMFY_CFG_MAX}`,
    );
  }
  const width = input.width ?? 512;
  const height = input.height ?? 512;
  if (
    !Number.isInteger(width) ||
    width < COMFY_IMAGE_MIN_DIMENSION_PX ||
    width > COMFY_IMAGE_MAX_DIMENSION_PX ||
    !Number.isInteger(height) ||
    height < COMFY_IMAGE_MIN_DIMENSION_PX ||
    height > COMFY_IMAGE_MAX_DIMENSION_PX
  ) {
    throw bad(
      `recipe parameters are invalid: width and height must be within ${COMFY_IMAGE_MIN_DIMENSION_PX}..=${COMFY_IMAGE_MAX_DIMENSION_PX} pixels`,
    );
  }
  return {
    prompt: input.prompt,
    model: input.model,
    negativePrompt: input.negativePrompt ?? "",
    seed,
    steps,
    cfg,
    width,
    height,
    authorized: input.authorized ?? [],
    ...(input.runtimeLockDigest === undefined
      ? {}
      : { runtimeLockDigest: input.runtimeLockDigest }),
  };
}

/** Options shared by `comfyRecipeRun` (jobs flags plus recipe gates). */
export interface ComfyRecipeRunOptions
  extends ComfyRecipeCatalogOptions, JobCallOptions {
  /** Run-time authorizations; every paid node class in the plan must appear here or Rust refuses before any effect. */
  authorized?: string[];
  /** History poll interval (`--poll-ms`). */
  pollMs?: number;
  /** Polling bound (`--poll-timeout-ms`); expiry reconciles, never resends. */
  pollTimeoutMs?: number;
}

/** Execution identity for `comfyRecipeRun` (the plan file carries the rest). */
export interface ComfyRecipeRunRequest {
  /** Caller idempotency key; reuse with a changed plan conflicts in the job store. */
  idempotencyKey: string;
  /** Bounded artifact expiry (`AAAA-MM-DD`, inclusive). */
  expiresOn: string;
  /** Exact quota reserved against the store cap. */
  quota?: JobAmount;
}

/** Recipe identity block of a `comfyRecipeRun` result. */
export interface ComfyRecipeRunRecipe {
  schema: string;
  recipeId: string;
  recipeVersion: string;
  capability: string;
  planDigest: string;
}
