// Authored shot cameras (SAI-149): `camera(orbit({...}))` and
// `camera(fixed({...}))` compile a director intent into the
// shot-camera body of a rehearsal document.
//
// ```ts
// const body = camera(orbit({
//   from: local(36), until: local(84), target: [0, 0, 0],
//   yawDeg: 360, radius: 4, height: 1.3, easing: "smooth",
// }));
// // embed as one `camaras` entry: { id: "A", ...body }
// ```
//
// Planning is pure: zero host calls, renders or writes happen
// here. This module only checks representability — unknown or
// misspelled fields, finite numbers, a well-formed point, a
// non-empty window, a permitted easing — and shapes the wire
// document. Every domain rule stays in Rust and is reported
// there with its stable code: the one-turn span bound, the
// radius and elevation bounds, window-in-shot membership,
// anchor resolution and the sampling itself. In particular a
// span over one turn compiles here and is rejected by Rust:
// nothing here re-implements an orbit rule.
//
// The compiled orbit declares its signed `yawDeg` explicitly,
// so a full revolution (±360°) survives authoring instead of
// collapsing to the shortest arc an endpoint-only orbital shot
// would take; endpoints outside the window hold. The base
// camera's `eye` names the start position (azimuth 0 under the
// default up: target + height vertically, radius toward +Z);
// the authored resolver derives every eye from the orbit
// itself and ignores the base extremes, exactly as a path
// shot's resolver ignores its base eye.

import { SaiakeraPlanError } from "./authoring.js";
import { LocalFrame, frameNumber } from "./brands.js";

/** Easing names an authored orbit admits (published values). */
export type OrbitEasing = "smooth" | "suave";

/** Director intent for an authored orbit over a local window. */
export interface OrbitIntent {
  /** First local frame of the move (relative angle 0°). */
  from: LocalFrame;
  /** Exclusive local frame after the move (full span swept). */
  until: LocalFrame;
  /** Point the camera orbits, in meters. */
  target: readonly [number, number, number];
  /** Signed angular span in degrees; the sign is the direction. */
  yawDeg: number;
  /** Horizontal distance from the target, in meters. */
  radius: number;
  /** Vertical offset of the eye above the target, in meters. */
  height: number;
  /** Window advance; default smooth. Always written on the wire. */
  easing?: OrbitEasing;
}

/** Director intent for a fixed shot camera. */
export interface FixedIntent {
  /** Point the camera looks at, in meters. */
  target: readonly [number, number, number];
  /**
   * Camera position in meters. Omitted, the eye stands at the
   * documented default standoff (see `FIXED_EYE_OFFSET_M`).
   */
  eye?: readonly [number, number, number];
}

/** Default fixed-camera standoff from its target, in meters. */
export const FIXED_EYE_OFFSET_M: readonly [number, number, number] = [0, 1, 4];

/** A validated authored-orbit declaration, ready to compile. */
export interface OrbitDeclaration {
  readonly kind: "orbit";
  readonly from: LocalFrame;
  readonly until: LocalFrame;
  readonly target: readonly [number, number, number];
  readonly yawDeg: number;
  readonly radius: number;
  readonly height: number;
  readonly easing: OrbitEasing;
}

/** A validated fixed-camera declaration, ready to compile. */
export interface FixedDeclaration {
  readonly kind: "fixed";
  readonly target: readonly [number, number, number];
  readonly eye: readonly [number, number, number];
}

/** Every declaration `camera(...)` can compile. */
export type CameraDeclaration = OrbitDeclaration | FixedDeclaration;

/** Wire shape of the base camera inside a shot body. */
export interface ShotCameraBodyCamera {
  readonly eye: readonly [number, number, number];
  readonly target: readonly [number, number, number];
  readonly mode: "orbital" | "fija";
}

/** Wire shape of the authored orbit inside a shot body. */
export interface ShotCameraBodyOrbit {
  readonly from: number;
  readonly until: number;
  readonly target: readonly [number, number, number];
  readonly yaw_deg: number;
  readonly radius: number;
  readonly height: number;
  readonly easing: OrbitEasing;
}

/**
 * Shot-camera body (minus the shot `id`): spread it into one
 * `camaras` entry of a rehearsal document, e.g.
 * `{ id: "A", ...camera(orbit(intent)) }`. Rust validates the
 * composed document authoritatively when it is read.
 */
export interface ShotCameraBody {
  readonly camera: ShotCameraBodyCamera;
  readonly orbit?: ShotCameraBodyOrbit;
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

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function checkFields(
  what: string,
  intent: Record<string, unknown>,
  allowed: readonly string[],
): void {
  for (const key of Object.keys(intent)) {
    if (!allowed.includes(key)) {
      throw new SaiakeraPlanError(
        `unknown ${what} field "${key}"; allowed fields: ${allowed.join(", ")}`,
      );
    }
  }
}

function finiteNumber(what: string, field: string, value: unknown): number {
  if (typeof value !== "number" || !Number.isFinite(value)) {
    throw new SaiakeraPlanError(
      `${what} field "${field}" must be a finite number, got ${String(value)}`,
    );
  }
  return value;
}

function point3(
  what: string,
  field: string,
  value: unknown,
): readonly [number, number, number] {
  if (
    !Array.isArray(value) ||
    value.length !== 3 ||
    !value.every((v) => typeof v === "number" && Number.isFinite(v))
  ) {
    throw new SaiakeraPlanError(
      `${what} field "${field}" must be a point of three finite numbers`,
    );
  }
  const [x, y, z] = value as [number, number, number];
  return [x, y, z] as const;
}

/**
 * Validate an authored-orbit intent into an immutable
 * declaration. Pure shaping: span, radius and elevation bounds
 * are Rust's and are not re-checked here.
 */
export function orbit(intent: OrbitIntent): OrbitDeclaration {
  if (!isRecord(intent)) {
    throw new SaiakeraPlanError("an orbit intent must be an object");
  }
  const fields = intent as unknown as Record<string, unknown>;
  checkFields("orbit", fields, [
    "from",
    "until",
    "target",
    "yawDeg",
    "radius",
    "height",
    "easing",
  ]);
  const from = frameNumber(intent.from);
  const until = frameNumber(intent.until);
  if (until <= from) {
    throw new SaiakeraPlanError(
      `orbit window [${from}, ${until}) is empty or reversed; declare from < until in local frames`,
    );
  }
  const easing = intent.easing ?? "smooth";
  if (easing !== "smooth" && easing !== "suave") {
    throw new SaiakeraPlanError(
      `unknown orbit easing "${String(easing)}"; permitted choices: smooth, suave`,
    );
  }
  return deepFreeze({
    kind: "orbit" as const,
    from: intent.from,
    until: intent.until,
    target: point3("orbit", "target", intent.target),
    yawDeg: finiteNumber("orbit", "yawDeg", intent.yawDeg),
    radius: finiteNumber("orbit", "radius", intent.radius),
    height: finiteNumber("orbit", "height", intent.height),
    easing,
  });
}

/**
 * Validate a fixed-camera intent into an immutable
 * declaration; a missing eye resolves to the documented
 * default standoff `FIXED_EYE_OFFSET_M` from the target.
 */
export function fixed(intent: FixedIntent): FixedDeclaration {
  if (!isRecord(intent)) {
    throw new SaiakeraPlanError("a fixed intent must be an object");
  }
  checkFields("fixed", intent as unknown as Record<string, unknown>, ["target", "eye"]);
  const target = point3("fixed", "target", intent.target);
  const eye =
    intent.eye === undefined
      ? ([
          target[0] + FIXED_EYE_OFFSET_M[0],
          target[1] + FIXED_EYE_OFFSET_M[1],
          target[2] + FIXED_EYE_OFFSET_M[2],
        ] as const)
      : point3("fixed", "eye", intent.eye);
  return deepFreeze({ kind: "fixed" as const, target, eye });
}

/**
 * Compile a declaration into a shot-camera body. The orbit
 * form carries the mode `orbital` plus the authored window;
 * the fixed form carries the mode `fija` and no orbit key.
 * Pure conversion: Rust validates the composed rehearsal
 * document when it is read or submitted.
 */
export function camera(declaration: CameraDeclaration): ShotCameraBody {
  if (declaration.kind === "orbit") {
    const { target, radius, height } = declaration;
    return deepFreeze({
      camera: {
        eye: [target[0], target[1] + height, target[2] + radius] as const,
        target: [...target],
        mode: "orbital" as const,
      },
      orbit: {
        from: frameNumber(declaration.from),
        until: frameNumber(declaration.until),
        target: [...target],
        yaw_deg: declaration.yawDeg,
        radius,
        height,
        easing: declaration.easing,
      },
    });
  }
  return deepFreeze({
    camera: {
      eye: [...declaration.eye],
      target: [...declaration.target],
      mode: "fija" as const,
    },
  });
}
