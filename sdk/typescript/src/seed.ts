// Exact 64-bit seed codec (SAI-147 AC5).
//
// Rust seeds are u64 (`appearance.semilla`, `--seed=N`). A
// JavaScript `number` cannot represent every u64: 9007199254740993
// (2^53 + 1) rounds to 9007199254740992 the moment it passes
// through a double. This SDK therefore carries seeds as `bigint`
// and crosses the boundary as decimal text, which both the CLI
// flag parser (`parse::<u64>()`) and the JSON writer/reader
// preserve digit for digit:
//
// - `seedToWire` renders the decimal string for `--seed=N`;
// - `encodeSeedJsonNumber` renders the raw JSON number token for
//   splicing into a document by hand (quoting it would make Rust
//   reject a string where a u64 belongs);
// - `protectBigIntegers` shields `semilla`/`seed` values in
//   engine output before JSON.parse can round them (see
//   transport.ts); `seedFromWire` then reads them back exactly.
//
// Unsafe `number` inputs are rejected, never rounded: a caller
// holding the double 9007199254740992 must say so with
// `9007199254740992n` if that exact value is what they mean.
//
// Two seed contracts coexist, and SAI-245/SAI-252 keep them
// distinct:
//
// - Graph authoring (`Seed`, below): exact u64. A composed
//   graph preserves every digit (`workflowJson()` emits the
//   raw decimal token), so 2^53+1 and 2^64-1 author and
//   validate exactly.
// - Execution (`ExecutableSeed`): the v1 job input carries
//   the seed in its own generative field (SAI-252), separate
//   from the cinematic `frame` clock, capped at 0..=65535 on
//   every execution surface (job submission, recipe
//   compile/run). The bound itself is unchanged from SAI-245;
//   only its owner moved, from the borrowed frame clock to
//   the seed field. `assertExecutableSeed` refuses anything
//   beyond that bound whole — never truncated, never
//   rounded — with the stable `seed_out_of_range` code, before
//   any transport run or other effect. The execution-bound
//   client seams (`comfySubmitImage`, `comfyRecipePlan`) call
//   it up front; graph builders never do. On the Rust side the
//   field is the nominal `ExecutableSeed` type in `jobs.rs`;
//   here it is a branded `bigint` (SAI-252), so a plain `Seed`
//   does not type-check where an `ExecutableSeed` is expected.

import { SaiakeraError, SaiakeraInputError } from "./errors.js";
import { EXECUTABLE_SEED_MAX } from "./generated.js";

const U64_MAX = (1n << 64n) - 1n;

/** A seed as an exact TypeScript bigint in `[0, 2^64)`. */
export type Seed = bigint;

/**
 * Largest seed the v1 executable job input accepts. The
 * bound is declared by the seed's own field (SAI-252: Rust
 * `ExecutableSeed::MAX`) — never by the cinematic `frame`
 * clock, which means nothing generative on the evolved
 * route. Graph authoring is not capped by it — see the
 * header.
 *
 * SAI-267: the value itself is no longer hand-copied here.
 * `EXECUTABLE_SEED_MAX` is generated into `./generated.js`
 * by `scripts/generate-types.mjs` from the published job
 * schema's seed `maximum` (the schema form of Rust's
 * `ExecutableSeed::MAX`) and re-exported by the package
 * entry point from there; this module only consumes it.
 * `scripts/check-contracts.mjs` fails if the generated
 * constant ever disagrees with the live schema.
 */

declare const executableSeedBrand: unique symbol;

/**
 * A `Seed` already proven inside the v1 executable range
 * 0..=65535. This is a genuinely nominal (branded) type
 * (SAI-252): a plain `Seed` is **not** assignable to it, so
 * the compiler keeps an unvalidated seed apart from one that
 * passed `executableSeed`/`assertExecutableSeed`. The runtime
 * value stays the same bigint, so existing v1 consumers
 * holding a `Seed` keep working — the execution-bound client
 * methods accept a `Seed` and re-check it regardless.
 */
export type ExecutableSeed = Seed & { readonly [executableSeedBrand]: "ExecutableSeed" };

/**
 * Refuse, whole and before any effect, every seed the v1
 * executable contract cannot run: values above 65535 throw
 * `SaiakeraInputError` with the stable `seed_out_of_range`
 * code, naming the value, the bound and the exact-graph
 * alternative (author/validate the u64 seed in the graph;
 * submit only within 0..=65535). Values outside `[0, 2^64)`
 * or not bigint at all keep the `invalid_seed` refusal from
 * the exact codec. Nothing is truncated or rounded.
 */
export function assertExecutableSeed(seed: Seed): ExecutableSeed {
  assertU64(seed);
  if (seed > EXECUTABLE_SEED_MAX) {
    throw new SaiakeraInputError(
      "seed_out_of_range",
      `seed ${seed.toString(10)} exceeds the v1 executable range 0..=${EXECUTABLE_SEED_MAX} (generative seed field); exact u64 seeds stay valid in graph authoring and validation, but submission needs a seed within 0..=${EXECUTABLE_SEED_MAX} — nothing was submitted`,
      "seed",
    );
  }
  return seed as ExecutableSeed;
}

/** Validate a seed for execution and return it as `ExecutableSeed`. */
export function executableSeed(seed: Seed): ExecutableSeed {
  return assertExecutableSeed(seed);
}

function assertU64(seed: bigint): bigint {
  if (typeof seed !== "bigint" || seed < 0n || seed > U64_MAX) {
    throw new SaiakeraError(
      "invalid_seed",
      `a seed must be a bigint in [0, 2^64), got ${String(seed)}`,
    );
  }
  return seed;
}

/**
 * Convert a `number` seed, rejecting anything a double cannot
 * represent exactly. `Number.isSafeInteger` is the gate: values
 * past 2^53 - 1 (including 9007199254740992) are refused so the
 * caller writes the bigint literal they actually mean.
 */
export function seedFromNumber(value: number): Seed {
  if (typeof value !== "number" || !Number.isSafeInteger(value) || value < 0) {
    throw new SaiakeraError(
      "unsafe_seed_number",
      `seed ${String(value)} is not a safe-integer number; pass a bigint literal (for example ${String(value)}n) so no digit is rounded`,
    );
  }
  return assertU64(BigInt(value));
}

/** Parse a decimal wire string exactly. */
export function seedFromWire(value: string): Seed {
  if (typeof value !== "string" || !/^(0|[1-9][0-9]*)$/.test(value)) {
    throw new SaiakeraError(
      "invalid_seed",
      `a seed wire value must be decimal digits, got ${JSON.stringify(value)}`,
    );
  }
  return assertU64(BigInt(value));
}

/** Decimal wire text for `--seed=N` and JSON number tokens. */
export function seedToWire(seed: Seed): string {
  return assertU64(seed).toString(10);
}

/**
 * The raw JSON number token for a seed, without quotes, for
 * documents the caller serialises by hand. `JSON.stringify` of a
 * number would go through a double; this never does.
 */
export function encodeSeedJsonNumber(seed: Seed): string {
  return seedToWire(seed);
}

/**
 * Shield large `semilla`/`seed` integers in engine JSON text by
 * quoting them before JSON.parse, so a value such as
 * 9007199254740993 survives the parse as the exact string
 * "9007199254740993" instead of rounding to ...992. Small values
 * are quoted too, uniformly: readers convert with `seedFromWire`
 * or accept the string form documented on ModulesReport.
 */
export function protectBigIntegers(jsonText: string): string {
  return jsonText.replace(
    /("(?:semilla|seed)"\s*:\s*)(-?[0-9]+)/g,
    (_match, prefix: string, digits: string) => `${prefix}"${digits}"`,
  );
}

/** Read a protected (quoted) or plain seed field back to a bigint. */
export function seedFromField(value: unknown): Seed | undefined {
  if (typeof value === "string") {
    return seedFromWire(value);
  }
  if (typeof value === "number") {
    return seedFromNumber(value);
  }
  return undefined;
}
