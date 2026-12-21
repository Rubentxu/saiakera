// Branded handle types (SAI-147 AC2/AC5).
//
// The JSON Schemas publish these quantities as bare numbers and
// strings (serde-transparent wrappers in Rust), so the wire types
// in generated.ts stay plain. This module adds the compile-time
// distinctions Rust already enforces by concept type:
//
// - the three frame domains (montage, local, world) are three
//   different types: passing a LocalFrame where a MontageFrame is
//   expected is a compile error, not a silent clock mix-up;
// - degrees and radians are different types (the camera fields
//   are degrees, `Radian` descriptor fields are radians);
// - a base document revision and an effective (selected-take)
//   revision are different types;
// - film, shot, actor and take identifiers cannot be swapped.
//
// Constructors check only representability in TypeScript (a safe
// integer, a 64-hex revision, a non-empty id). Every domain rule —
// range order, the 256-frame bound, assembly bounds, id shape
// rules inside a document — stays in Rust and is rejected there
// with its stable code; nothing here re-implements a clock rule.

import { SaiakeraError } from "./errors.js";

declare const brand: unique symbol;

/** Frame of the output assembly (montage clock). */
export type MontageFrame = number & { readonly [brand]: "MontageFrame" };
/** Frame inside one shot (local clock). */
export type LocalFrame = number & { readonly [brand]: "LocalFrame" };
/** Frame of the shared world clock. */
export type WorldFrame = number & { readonly [brand]: "WorldFrame" };

/** A length in meters (SAI-165 sweep profiles, paths and pitches). */
export type Meter = number & { readonly [brand]: "Meter" };

/**
 * Build a length in meters. Checks only representability
 * (finite); range rules (positive radius, pitch, segment
 * counts) stay with the constructors that consume it and,
 * authoritatively, with Rust.
 */
export function meters(value: number): Meter {
  if (typeof value !== "number" || !Number.isFinite(value)) {
    throw new SaiakeraError(
      "invalid_length",
      `a meter length must be a finite number, got ${String(value)}`,
    );
  }
  return value as Meter;
}

/** The plain number on the wire. */
export function meterValue(length: Meter): number {
  return length;
}

/** Angle in degrees (the unit of `fov_deg` and camera fields). */
export type Degree = number & { readonly [brand]: "Degree" };
/** Angle in radians (the unit of `Radian` descriptor fields). */
export type Radian = number & { readonly [brand]: "Radian" };

/** Revision of a declared document (its Blake3 fingerprint). */
export type BaseRevision = string & { readonly [brand]: "BaseRevision" };
/**
 * Revision of the effectively selected assembly (original or ruling
 * take). The MCP clock-range mirror requires this handle; the CLI
 * resolves the file's own assembly, where it equals the base.
 */
export type EffectiveRevision = string & { readonly [brand]: "EffectiveRevision" };

/** Identifier of a film document. */
export type FilmId = string & { readonly [brand]: "FilmId" };
/** Identifier of one shot inside a film. */
export type ShotId = string & { readonly [brand]: "ShotId" };
/** Identifier of the stable subject an assembly measures. */
export type ActorId = string & { readonly [brand]: "ActorId" };
/** Identifier of a stored take (64 lowercase hex). */
export type TakeId = string & { readonly [brand]: "TakeId" };

function frameValue(kind: string, value: number): number {
  if (!Number.isSafeInteger(value) || value < 0) {
    throw new SaiakeraError(
      "invalid_frame",
      `a ${kind} frame must be a non-negative safe integer, got ${String(value)}`,
    );
  }
  return value;
}

/** Build a montage-clock frame. Range rules stay in Rust. */
export function montageFrame(value: number): MontageFrame {
  return frameValue("montage", value) as MontageFrame;
}

/** Build a local-clock frame. Range rules stay in Rust. */
export function localFrame(value: number): LocalFrame {
  return frameValue("local", value) as LocalFrame;
}

/**
 * Short form of `localFrame` (the doc-005 authoring form:
 * `local(24)` inside `.hold({ from: local(24), ... })`).
 */
export const local = localFrame;

/** Build a world-clock frame. Range rules stay in Rust. */
export function worldFrame(value: number): WorldFrame {
  return frameValue("world", value) as WorldFrame;
}

/** The plain number on the wire. */
export function frameNumber(frame: MontageFrame | LocalFrame | WorldFrame): number {
  return frame;
}

function angleValue(kind: string, value: number): number {
  if (typeof value !== "number" || !Number.isFinite(value)) {
    throw new SaiakeraError(
      "invalid_angle",
      `an angle in ${kind} must be a finite number, got ${String(value)}`,
    );
  }
  return value;
}

/** Build an angle in degrees. */
export function degrees(value: number): Degree {
  return angleValue("degrees", value) as Degree;
}

/** Build an angle in radians. */
export function radians(value: number): Radian {
  return angleValue("radians", value) as Radian;
}

/** The same angle in radians. Conversion only; no field reinterprets units. */
export function toRadians(angle: Degree): Radian {
  return radians((angle * Math.PI) / 180);
}

/** The same angle in degrees. Conversion only; no field reinterprets units. */
export function toDegrees(angle: Radian): Degree {
  return degrees((angle * 180) / Math.PI);
}

const REVISION_RE = /^[0-9a-f]{64}$/;

function revisionValue(kind: string, value: string): string {
  if (typeof value !== "string" || !REVISION_RE.test(value)) {
    throw new SaiakeraError(
      "invalid_revision",
      `a ${kind} revision must be 64 lowercase hex characters, got ${JSON.stringify(value)}`,
    );
  }
  return value;
}

/** Build a base document-revision handle from a inspected fingerprint. */
export function baseRevision(value: string): BaseRevision {
  return revisionValue("base", value) as BaseRevision;
}

/** Build an effective selected-assembly revision handle. */
export function effectiveRevision(value: string): EffectiveRevision {
  return revisionValue("effective", value) as EffectiveRevision;
}

function idValue(kind: string, value: string): string {
  if (typeof value !== "string" || value.length === 0) {
    throw new SaiakeraError(
      "invalid_identifier",
      `a ${kind} identifier must be a non-empty string`,
    );
  }
  return value;
}

/** Build a film identifier handle. */
export function filmId(value: string): FilmId {
  return idValue("film", value) as FilmId;
}

/** Build a shot identifier handle. */
export function shotId(value: string): ShotId {
  return idValue("shot", value) as ShotId;
}

/** Build an actor identifier handle. */
export function actorId(value: string): ActorId {
  return idValue("actor", value) as ActorId;
}

/** Build a take identifier handle (the store's 64-hex record name). */
export function takeId(value: string): TakeId {
  return idValue("take", value) as TakeId;
}
