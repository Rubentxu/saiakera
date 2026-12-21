// The orrery preset (SAI-150, Orbe v2.1): one descriptor,
// two planning forms, one expanded plan.
//
// `sai.direct({ scene: "orrery", seed: 7n })` and
// `sai.recipe("orrery", { seed: 7n }).hold({ from: local(24),
// until: local(60) }).camera("orbit-rise").plan()` derive from
// the same descriptor (`ORRERY_DESCRIPTOR`, mirrored from the
// Rust `orrery_descriptor()` and cross-checked against the
// committed `tests/fixtures/sai150/orrery-descriptor.json`)
// and must produce the identical expanded plan: same version,
// root, seed, resolved defaults with provenance and source
// paths, goals, freeze, camera and anchor (AC8).
//
// Planning is pure and local, exactly as for the installed
// operation presets: zero host calls, renders, jobs or writes
// happen here. Geometry and timing stay Rust's authority —
// the expanded native document is produced in Rust from the
// same descriptor (`ResolvedOrrery::expand`) and validated
// there; this module only plans the compact typed recipe
// (seed, style, freeze) and rejects unknown terms, wrong
// units, non-finite values and over-cap segments before any
// evaluation, offering the permitted choices at the source
// (AC4).

import { SaiakeraPlanError } from "./authoring.js";
import { LocalFrame, frameNumber } from "./brands.js";
import type { CompareReportView } from "./compare.js";
import { Seed, seedToWire } from "./seed.js";

/** One parameter declaration of the orrery descriptor. */
export interface OrreryDescriptorParam {
  readonly name: string;
  readonly unit: string;
  readonly min: number;
  readonly max: number;
  readonly default: number | string;
}

/** The orbit-rise camera coefficients of the reference shot. */
export interface OrreryOrbitRise {
  readonly azimuth_start: number;
  readonly azimuth_span: number;
  readonly radius_base: number;
  readonly radius_dip: number;
  readonly eye_height_start: number;
  readonly eye_height_drop: number;
  readonly target_height_start: number;
  readonly target_rise: number;
  readonly fov_deg: number;
}

/** The one orrery preset descriptor (mirrors the Rust original). */
export interface OrreryDescriptor {
  readonly version: number;
  readonly recipe: string;
  readonly root: string;
  readonly subject: string;
  readonly film_subject: string;
  readonly shot: string;
  readonly pivot_anchor: string;
  readonly pivot: readonly [number, number, number];
  readonly anchors: readonly string[];
  readonly materials: readonly string[];
  readonly cameras: readonly string[];
  readonly goals: readonly string[];
  readonly frames: number;
  readonly fps: number;
  readonly freeze: { readonly from: number; readonly until: number };
  readonly camera_orbit_rise: OrreryOrbitRise;
  readonly ground_limit_m: number;
  readonly max_camera_keys: number;
  readonly max_trajectory_keys: number;
  readonly parameters: readonly OrreryDescriptorParam[];
}

/**
 * The installed orrery descriptor. Mirrored from the Rust
 * `orrery_descriptor()`; the SDK suite deep-compares it with
 * the committed fixture generated from that Rust original, so
 * the two cannot drift silently (AC8: one descriptor).
 */
export const ORRERY_DESCRIPTOR: OrreryDescriptor = /*__DESCRIPTOR__*/ {
  "anchors": [
    "sun",
    "base"
  ],
  "camera_orbit_rise": {
    "azimuth_span": 1.98,
    "azimuth_start": -0.95,
    "eye_height_drop": 0.98,
    "eye_height_start": 2.87,
    "fov_deg": 35.0,
    "radius_base": 5.75,
    "radius_dip": 0.58,
    "target_height_start": 1.48,
    "target_rise": 0.12
  },
  "cameras": [
    "orbit-rise"
  ],
  "film_subject": "probe",
  "fps": 24,
  "frames": 84,
  "freeze": {
    "from": 24,
    "until": 60
  },
  "goals": [
    "show-transit",
    "clear-subject"
  ],
  "ground_limit_m": 8.0,
  "materials": [
    "default",
    "steel",
    "painted-metal"
  ],
  "max_camera_keys": 256,
  "max_trajectory_keys": 256,
  "parameters": [
    {
      "default": "default",
      "max": 1.0,
      "min": 0.0,
      "name": "style",
      "unit": "choice"
    },
    {
      "default": 0.4869999885559082,
      "max": 2.0,
      "min": 0.05,
      "name": "sun_radius",
      "unit": "meter"
    },
    {
      "default": 1.6299999952316284,
      "max": 10.0,
      "min": 0.1,
      "name": "sun_height",
      "unit": "meter"
    },
    {
      "default": 1.5299999713897705,
      "max": 8.0,
      "min": 0.05,
      "name": "base_size_0",
      "unit": "meter"
    },
    {
      "default": 0.2199999988079071,
      "max": 8.0,
      "min": 0.05,
      "name": "base_size_1",
      "unit": "meter"
    },
    {
      "default": 1.5299999713897705,
      "max": 8.0,
      "min": 0.05,
      "name": "base_size_2",
      "unit": "meter"
    },
    {
      "default": 1.2599999904632568,
      "max": 8.0,
      "min": 0.01,
      "name": "jade_distance",
      "unit": "meter"
    },
    {
      "default": 0.46000000834465027,
      "max": 3.141592653589793,
      "min": -3.141592653589793,
      "name": "jade_inclination",
      "unit": "radian"
    },
    {
      "default": 0.2800000011920929,
      "max": 6.283185307179586,
      "min": -6.283185307179586,
      "name": "jade_axis",
      "unit": "radian"
    },
    {
      "default": 0.41999998688697815,
      "max": 6.283185307179586,
      "min": -6.283185307179586,
      "name": "jade_phase",
      "unit": "radian"
    },
    {
      "default": 1.8300000429153442,
      "max": 10.0,
      "min": -10.0,
      "name": "jade_angular_speed",
      "unit": "rad/s"
    },
    {
      "default": 0.14900000393390656,
      "max": 1.0,
      "min": 0.01,
      "name": "jade_body_radius",
      "unit": "meter"
    },
    {
      "default": 0.9399999976158142,
      "max": 8.0,
      "min": 0.01,
      "name": "marfil_distance",
      "unit": "meter"
    },
    {
      "default": 1.0399999618530273,
      "max": 3.141592653589793,
      "min": -3.141592653589793,
      "name": "marfil_inclination",
      "unit": "radian"
    },
    {
      "default": 2.0999999046325684,
      "max": 6.283185307179586,
      "min": -6.283185307179586,
      "name": "marfil_axis",
      "unit": "radian"
    },
    {
      "default": 3.2300000190734863,
      "max": 6.283185307179586,
      "min": -6.283185307179586,
      "name": "marfil_phase",
      "unit": "radian"
    },
    {
      "default": -2.299999952316284,
      "max": 10.0,
      "min": -10.0,
      "name": "marfil_angular_speed",
      "unit": "rad/s"
    },
    {
      "default": 0.11299999803304672,
      "max": 1.0,
      "min": 0.01,
      "name": "marfil_body_radius",
      "unit": "meter"
    },
    {
      "default": 1.1799999475479126,
      "max": 8.0,
      "min": 0.01,
      "name": "cobre_distance",
      "unit": "meter"
    },
    {
      "default": 1.2599999904632568,
      "max": 3.141592653589793,
      "min": -3.141592653589793,
      "name": "cobre_inclination",
      "unit": "radian"
    },
    {
      "default": -0.5600000023841858,
      "max": 6.283185307179586,
      "min": -6.283185307179586,
      "name": "cobre_axis",
      "unit": "radian"
    },
    {
      "default": 1.600000023841858,
      "max": 6.283185307179586,
      "min": -6.283185307179586,
      "name": "cobre_phase",
      "unit": "radian"
    },
    {
      "default": 1.6699999570846558,
      "max": 10.0,
      "min": -10.0,
      "name": "cobre_angular_speed",
      "unit": "rad/s"
    },
    {
      "default": 0.09000000357627869,
      "max": 1.0,
      "min": 0.01,
      "name": "cobre_body_radius",
      "unit": "meter"
    }
  ],
  "pivot": [
    0.0,
    1.6299999952316284,
    0.0
  ],
  "pivot_anchor": "sun",
  "recipe": "orrery",
  "root": "orrery",
  "shot": "uno",
  "subject": "sol",
  "version": 1
};/*__END_DESCRIPTOR__*/;

function deepFreeze<T>(value: T): T {
  if (value !== null && typeof value === "object") {
    for (const nested of Object.values(value as Record<string, unknown>)) {
      deepFreeze(nested);
    }
    Object.freeze(value);
  }
  return value;
}

deepFreeze(ORRERY_DESCRIPTOR);

/** A unit-tagged parameter value supplied by the author. */
export interface OrreryParamValue {
  readonly value: number;
  readonly unit: string;
}

/** Typed intent of the short direct form (SAI-150 AC8). */
export interface OrreryDirectIntent {
  readonly scene: "orrery";
  readonly seed: Seed;
  /** Optional named material/style term. */
  readonly style?: string;
  /** Optional unit-tagged parameter overrides. */
  readonly parameters?: Readonly<Record<string, OrreryParamValue>>;
}

/** Provenance of one resolved parameter. */
export interface OrreryParamProvenance {
  readonly source: "descriptor-default" | "intent";
  readonly sourcePath: string;
}

/** One effective parameter with value, unit and provenance. */
export interface OrreryResolvedParam {
  readonly name: string;
  readonly value: number | string;
  readonly unit: string;
  readonly provenance: OrreryParamProvenance;
}

/** The expanded, immutable orrery plan both forms produce. */
export interface OrreryPlan {
  readonly kind: "orrery";
  readonly version: number;
  readonly recipe: string;
  /** The one explicit root. */
  readonly root: string;
  /** Semantic subject exported by every plan (`sol`). */
  readonly subject: string;
  /** Exact seed, decimal wire text (see `seed.ts`). */
  readonly seed: string;
  readonly style: string;
  /** Explicit pivot anchor the planets orbit. */
  readonly anchor: string;
  readonly camera: string;
  readonly goals: readonly string[];
  readonly freeze: { readonly from: number; readonly until: number };
  readonly frames: number;
  readonly fps: number;
  /** Effective parameters in descriptor order, with provenance. */
  readonly parameters: readonly OrreryResolvedParam[];
  /**
   * The `findBestTakes` facade (SAI-152): delegates once to
   * `sai.compare(plan, { limit })` with this plan's profile.
   * Bound by client-created plans (`sai.direct`/`sai.recipe`)
   * as a non-enumerable method, so the expanded plan data —
   * and its deep equality across both forms — is unchanged.
   */
  readonly findBestTakes?: (limit: number) => Promise<CompareReportView>;
}

/**
 * Binds client behaviour onto a freshly built plan before it
 * is frozen (the client attaches `findBestTakes`). Internal
 * wiring for `SaiakeraClient`; standalone planning exports
 * leave plans unbound.
 */
export type OrreryPlanBinder = (plan: OrreryPlan) => void;

interface OrreryState {
  seed: Seed;
  style: string;
  styleSourcePath: string;
  overrides: Readonly<Record<string, OrreryParamValue>>;
  freeze: { from: number; until: number };
  camera: string;
  anchor: string;
}

const descriptorParam = (name: string): OrreryDescriptorParam => {
  const found = ORRERY_DESCRIPTOR.parameters.find((param) => param.name === name);
  if (found === undefined) {
    throw new SaiakeraPlanError(
      `unknown orrery parameter "${name}"; permitted choices: ${ORRERY_DESCRIPTOR.parameters.map((param) => param.name).join(", ")}`,
    );
  }
  return found;
};

function checkOverride(name: string, tagged: OrreryParamValue): void {
  const declared = descriptorParam(name);
  if (tagged === null || typeof tagged !== "object") {
    throw new SaiakeraPlanError(
      `parameter "${name}" needs a unit-tagged value ({ value, unit }); expected unit "${declared.unit}"`,
    );
  }
  if (declared.unit === "choice") {
    throw new SaiakeraPlanError(
      `parameter "${name}" is a choice parameter; set it through .material(...) or the style field, permitted choices: ${ORRERY_DESCRIPTOR.materials.join(", ")}`,
    );
  }
  if (tagged.unit !== declared.unit) {
    throw new SaiakeraPlanError(
      `parameter "${name}" expects unit "${declared.unit}", not "${String(tagged.unit)}"`,
    );
  }
  if (typeof tagged.value !== "number" || !Number.isFinite(tagged.value)) {
    throw new SaiakeraPlanError(
      `parameter "${name}" must be a finite ${declared.unit} value, got ${String(tagged.value)}`,
    );
  }
  if (tagged.value < declared.min || tagged.value > declared.max) {
    throw new SaiakeraPlanError(
      `parameter "${name}" must be between ${declared.min} and ${declared.max} ${declared.unit}, got ${tagged.value}`,
    );
  }
}

function checkMaterial(name: string): string {
  if (!ORRERY_DESCRIPTOR.materials.includes(name)) {
    throw new SaiakeraPlanError(
      `unknown material/style "${name}"; permitted choices: ${ORRERY_DESCRIPTOR.materials.join(", ")}`,
    );
  }
  return name;
}

function checkCamera(name: string): string {
  if (!ORRERY_DESCRIPTOR.cameras.includes(name)) {
    throw new SaiakeraPlanError(
      `unknown camera "${name}"; permitted choices: ${ORRERY_DESCRIPTOR.cameras.join(", ")}`,
    );
  }
  return name;
}

function checkAnchor(name: string): string {
  if (!ORRERY_DESCRIPTOR.anchors.includes(name)) {
    throw new SaiakeraPlanError(
      `unknown anchor "${name}"; permitted choices: ${ORRERY_DESCRIPTOR.anchors.join(", ")}`,
    );
  }
  return name;
}

function checkFreeze(from: number, until: number): { from: number; until: number } {
  if (
    !Number.isSafeInteger(from) ||
    !Number.isSafeInteger(until) ||
    from < 1 ||
    from >= until ||
    until > ORRERY_DESCRIPTOR.frames
  ) {
    throw new SaiakeraPlanError(
      `freeze [${from}, ${until}) must be a non-empty segment inside the ${ORRERY_DESCRIPTOR.frames}-frame shot (from >= 1)`,
    );
  }
  // Expansion caps, checked from counts before evaluation:
  // the camera path needs one key per output frame and each
  // planet trajectory one key per distinct world sample.
  const distinctWorlds = from + (ORRERY_DESCRIPTOR.frames - until);
  if (ORRERY_DESCRIPTOR.frames > ORRERY_DESCRIPTOR.max_camera_keys) {
    throw new SaiakeraPlanError(
      `the camera path would declare ${ORRERY_DESCRIPTOR.frames} keys; the maximum is ${ORRERY_DESCRIPTOR.max_camera_keys}`,
    );
  }
  if (distinctWorlds > ORRERY_DESCRIPTOR.max_trajectory_keys) {
    throw new SaiakeraPlanError(
      `the planet trajectories would declare ${distinctWorlds} keys each; the maximum is ${ORRERY_DESCRIPTOR.max_trajectory_keys}`,
    );
  }
  return { from, until };
}

function defaultState(seed: Seed): OrreryState {
  return {
    seed,
    style: "default",
    styleSourcePath: "orrery.descriptor.parameters.style",
    overrides: {},
    freeze: { ...ORRERY_DESCRIPTOR.freeze },
    camera: ORRERY_DESCRIPTOR.cameras[0] as string,
    anchor: ORRERY_DESCRIPTOR.pivot_anchor,
  };
}

function buildPlan(state: OrreryState, binder?: OrreryPlanBinder): OrreryPlan {
  const parameters: OrreryResolvedParam[] = ORRERY_DESCRIPTOR.parameters.map((param) => {
    if (param.name === "style") {
      const fromIntent = state.styleSourcePath !== "orrery.descriptor.parameters.style";
      return {
        name: param.name,
        value: state.style,
        unit: param.unit,
        provenance: {
          source: fromIntent ? ("intent" as const) : ("descriptor-default" as const),
          sourcePath: state.styleSourcePath,
        },
      };
    }
    const override = state.overrides[param.name];
    if (override !== undefined) {
      return {
        name: param.name,
        value: override.value,
        unit: param.unit,
        provenance: {
          source: "intent" as const,
          sourcePath: `intent.parameters.${param.name}`,
        },
      };
    }
    return {
      name: param.name,
      value: param.default,
      unit: param.unit,
      provenance: {
        source: "descriptor-default" as const,
        sourcePath: `orrery.descriptor.parameters.${param.name}`,
      },
    };
  });
  const plan: OrreryPlan = {
    kind: "orrery" as const,
    version: ORRERY_DESCRIPTOR.version,
    recipe: ORRERY_DESCRIPTOR.recipe,
    root: ORRERY_DESCRIPTOR.root,
    subject: ORRERY_DESCRIPTOR.subject,
    seed: seedToWire(state.seed),
    style: state.style,
    anchor: state.anchor,
    camera: state.camera,
    goals: [...ORRERY_DESCRIPTOR.goals],
    freeze: { ...state.freeze },
    frames: ORRERY_DESCRIPTOR.frames,
    fps: ORRERY_DESCRIPTOR.fps,
    parameters,
  };
  binder?.(plan);
  return deepFreeze(plan);
}

/**
 * Immutable orrery recipe builder: every method returns a new
 * builder and preserves the source (SAI-150 AC5). The exported
 * subject and root come from the descriptor, never from the
 * order local helper variables were assigned in, so any call
 * order that reaches the same state plans the same subject.
 */
export class OrreryRecipeBuilder {
  readonly #state: OrreryState;
  readonly #binder?: OrreryPlanBinder;

  constructor(state: OrreryState, binder?: OrreryPlanBinder) {
    this.#state = deepFreeze({
      ...state,
      overrides: { ...state.overrides },
      freeze: { ...state.freeze },
    });
    this.#binder = binder;
  }

  #derive(patch: Partial<OrreryState>): OrreryRecipeBuilder {
    return new OrreryRecipeBuilder({ ...this.#state, ...patch }, this.#binder);
  }

  /** Declare the freeze segment in shot-local frames. */
  hold(span: { readonly from: LocalFrame; readonly until: LocalFrame }): OrreryRecipeBuilder {
    const freeze = checkFreeze(frameNumber(span.from), frameNumber(span.until));
    return this.#derive({ freeze });
  }

  /** Choose the shot camera by its permitted term. */
  camera(name: string): OrreryRecipeBuilder {
    return this.#derive({ camera: checkCamera(name) });
  }

  /** Place the composition on a named anchor. */
  placeOn(anchor: string): OrreryRecipeBuilder {
    return this.#derive({ anchor: checkAnchor(anchor) });
  }

  /** Apply a named material (the descriptor's style term). */
  material(name: string): OrreryRecipeBuilder {
    return this.#derive({
      style: checkMaterial(name),
      styleSourcePath: "intent.material",
    });
  }

  /** Override one parameter with a unit-tagged finite value. */
  param(name: string, tagged: OrreryParamValue): OrreryRecipeBuilder {
    checkOverride(name, tagged);
    return this.#derive({
      overrides: { ...this.#state.overrides, [name]: { ...tagged } },
    });
  }

  /** Freeze this builder state as the expanded orrery plan. */
  plan(): OrreryPlan {
    return buildPlan(this.#state, this.#binder);
  }
}

/**
 * Start the explicit orrery recipe form (SAI-150 AC8):
 * `sai.recipe("orrery", { seed: 7n }).hold(...).camera(...)`.
 * Unknown recipe names fail here, offering the installed one.
 */
export function orreryRecipe(
  params?: { readonly seed?: Seed },
  binder?: OrreryPlanBinder,
): OrreryRecipeBuilder {
  return new OrreryRecipeBuilder(defaultState(params?.seed ?? 0n), binder);
}

/**
 * Plan the short direct form (SAI-150 AC8) from the same
 * descriptor and the same builder state as the explicit form,
 * so both expanded plans are identical by construction.
 */
export function planOrreryDirect(intent: OrreryDirectIntent, binder?: OrreryPlanBinder): OrreryPlan {
  if (intent === null || typeof intent !== "object" || intent.scene !== "orrery") {
    throw new SaiakeraPlanError(
      `unknown scene "${String((intent as { scene?: unknown } | null)?.scene)}"; permitted choices: orrery`,
    );
  }
  let builder = new OrreryRecipeBuilder(defaultState(intent.seed), binder);
  if (intent.style !== undefined) {
    builder = builder.material(intent.style);
  }
  for (const [name, tagged] of Object.entries(intent.parameters ?? {})) {
    builder = builder.param(name, tagged);
  }
  return builder.plan();
}
