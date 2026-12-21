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

import { SaiakeraError } from "./errors.js";

const U64_MAX = (1n << 64n) - 1n;

/** A seed as an exact TypeScript bigint in `[0, 2^64)`. */
export type Seed = bigint;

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
