// Evade-and-fall recipe planning (SAI-169).
//
// One typed descriptor (`EVADE_FALL_DESCRIPTOR`, mirrored
// byte-for-byte against the Rust fixture
// `tests/fixtures/sai169/descriptor.json`) serves the brief
// SDK form:
//
//   await sai.direct({
//     scene: "rooftop", actor: "Lur", action: "evade-and-fall",
//     camera: "bullet-time", look: "wet-night", duration: 6,
//     constraints: ["continuous-camera", "natural-body-motion",
//                   "visible-hands", "grounded-feet", "remain-grounded"],
//   });
//
// and the expanded editable form `sai.recipe("evade-and-fall",
// { actorHeightM: 1.82, impactWorldFrame: 48, outfit: "long-jacket" })`.
// Planning is pure local composition: term validation mirrors
// the Rust descriptor (unknown terms name their permitted
// choices; unsupported settings fail precisely), and the
// expanded native document (clip, bake, film root) stays
// Rust's to produce and validate. Nothing here starts
// physics, and nothing labels a directed bake a simulation:
// the plan carries the declared tolerances and the explicit
// capability absences (no skinning, no cloth simulation, no
// planar cutout mapping) exactly as the descriptor states
// them. Hand-anchor readings are pure readings of a baked
// track on the Rust side; a planar-art consumer can ask for
// the support declaration here without starting anything.

import { SaiakeraError } from "./errors.js";
import {
  LocalFrame,
  WorldFrame,
  localFrame,
  worldFrame,
} from "./brands.js";

/** Tolerances declared before evaluation (AC2), meters/rad/s. */
export interface EvadeFallTolerances {
  support_gap_m: number;
  penetration_m: number;
  segment_error_m: number;
  pose_step_m: number;
  joint_limit_tolerance_rad: number;
  settle_speed_mps: number;
  settle_drift_m: number;
  camera_step_m: number;
  hand_visible_fraction_min: number;
  impact_gap_m: number;
}

/** One named beat of the world timeline. */
export interface EvadeFallBeat {
  name: string;
  world: number;
}

/** The authored orbit ruling the camera during the hold. */
export interface EvadeFallOrbit {
  from: number;
  until: number;
  yaw_deg: number;
  radius_m: number;
  height_m: number;
  easing: string;
}

/** Capability declarations: absences are explicit data. */
export interface EvadeFallCapabilities {
  skin_deformation: string;
  cloth_simulation: boolean;
  planar_cutout_rig: boolean;
  planar_mapping: string;
  dynamic_solver_feature: string;
}

/** The one public typed recipe descriptor (AC1). */
export interface EvadeFallDescriptor {
  version: number;
  recipe: string;
  root: string;
  scene: string;
  environment: string;
  actor: string;
  action: string;
  camera: string;
  look: string;
  outfit_presets: string[];
  fps: number;
  local_frames: number;
  world_frames: number;
  hold: { from: number; until: number };
  beats: EvadeFallBeat[];
  orbit: EvadeFallOrbit;
  constraints: string[];
  tolerances: EvadeFallTolerances;
  rig_bones: string[];
  rig_joints: string[];
  hand_anchors: Record<string, string>;
  actor_height_m: number;
  rooftop_size_m: number;
  capabilities: EvadeFallCapabilities;
}

/** Installed descriptor, mirrored from the Rust fixture. */
export const EVADE_FALL_DESCRIPTOR: EvadeFallDescriptor =
{
  "version": 1,
  "recipe": "evade-and-fall",
  "root": "rooftop",
  "scene": "rooftop",
  "environment": "urban-rooftop",
  "actor": "Lur",
  "action": "evade-and-fall",
  "camera": "bullet-time",
  "look": "wet-night",
  "outfit_presets": [
    "long-jacket",
    "none"
  ],
  "fps": 24,
  "local_frames": 144,
  "world_frames": 96,
  "hold": {
    "from": 36,
    "until": 84
  },
  "beats": [
    {
      "name": "anticipation",
      "world": 0
    },
    {
      "name": "dodge",
      "world": 36
    },
    {
      "name": "hold",
      "world": 36
    },
    {
      "name": "impact",
      "world": 48
    },
    {
      "name": "settle",
      "world": 84
    },
    {
      "name": "rest",
      "world": 95
    }
  ],
  "orbit": {
    "from": 36,
    "until": 84,
    "yaw_deg": 180.0,
    "radius_m": 4.0,
    "height_m": 1.3,
    "easing": "smooth"
  },
  "constraints": [
    "continuous-camera",
    "natural-body-motion",
    "visible-hands",
    "grounded-feet",
    "remain-grounded"
  ],
  "tolerances": {
    "support_gap_m": 0.02,
    "penetration_m": 0.01,
    "segment_error_m": 0.001,
    "pose_step_m": 0.3,
    "joint_limit_tolerance_rad": 0.01,
    "settle_speed_mps": 0.1,
    "settle_drift_m": 0.05,
    "camera_step_m": 0.5,
    "hand_visible_fraction_min": 0.25,
    "impact_gap_m": 0.05
  },
  "rig_bones": [
    "pelvis",
    "torso",
    "thigh-l",
    "shin-l",
    "foot-l",
    "thigh-r",
    "shin-r",
    "foot-r",
    "upper-l",
    "fore-l",
    "upper-r",
    "fore-r"
  ],
  "rig_joints": [
    "waist",
    "hip-l",
    "knee-l",
    "ankle-l",
    "hip-r",
    "knee-r",
    "ankle-r",
    "shoulder-l",
    "elbow-l",
    "shoulder-r",
    "elbow-r"
  ],
  "hand_anchors": {
    "leftHand": "fore-l",
    "rightHand": "fore-r"
  },
  "actor_height_m": 1.82,
  "rooftop_size_m": 30.0,
  "capabilities": {
    "skin_deformation": "unsupported_rigid_part_pose_mapping_only",
    "cloth_simulation": false,
    "planar_cutout_rig": false,
    "planar_mapping": "absent",
    "dynamic_solver_feature": "rapier-backend"
  }
}

/** Brief-form intent (doc-005): every term optional except
 * the scene discriminant; defaults are the descriptor's. */
export interface EvadeFallDirectIntent {
  scene: string;
  actor?: string;
  action?: string;
  camera?: string;
  look?: string;
  /** Shot duration in seconds; the fixture is 6 s. */
  duration?: number;
  /** Guide constraint names (subset of the five). */
  constraints?: string[];
  /** Actor height in meters (rig scales uniformly). */
  actorHeightM?: number;
  /** Outfit preset identifier (rigid part, no cloth sim). */
  outfit?: string;
  /** World frame of the second impact / transfer. */
  impactWorldFrame?: number;
  /** Rooftop size in meters (30 authored). */
  rooftopSizeM?: number;
  skyline?: boolean;
  antennas?: boolean;
  railings?: boolean;
}

/** Expanded editable recipe parameters. */
export interface EvadeFallRecipeParams {
  actorHeightM?: number;
  outfit?: string;
  impactWorldFrame?: number;
  rooftopSizeM?: number;
  skyline?: boolean;
  antennas?: boolean;
  railings?: boolean;
  constraints?: string[];
}

/** Anchor support declaration (AC9): pure readings exist on
 * the Rust side; planar mapping is absent, never implied. */
export interface EvadeFallAnchorSupport {
  anchors: string;
  planar_mapping: string;
  planar_cutout_rig: boolean;
  skin_deformation: string;
}

/** The expanded plan: descriptor plus resolved intent and
 * the one explicit film-root binding. */
export interface EvadeFallPlan {
  descriptor: EvadeFallDescriptor;
  intent: Required<Omit<EvadeFallDirectIntent, "duration">> & { duration: number };
  filmRoot: {
    root: string;
    scene: string;
    environment: string;
    actor: string;
    action: string;
    camera: string;
    look: string;
    outfit: string;
  };
  hold: { from: LocalFrame; until: LocalFrame };
  beats: { name: string; world: WorldFrame }[];
  orbit: EvadeFallOrbit;
  constraints: string[];
  tolerances: EvadeFallTolerances;
  capabilities: EvadeFallCapabilities;
  anchorSupport: EvadeFallAnchorSupport;
  timeMapping: {
    localFrames: number;
    worldFrames: number;
    holdLocalFrames: number;
    firstResumedLocal: number;
    firstNewWorldLocal: number;
    consecutiveDodgeReadings: number;
  };
}

const CONSTRAINT_NAMES = [
  "continuous-camera",
  "natural-body-motion",
  "visible-hands",
  "grounded-feet",
  "remain-grounded",
] as const;

function termError(field: string, value: unknown, allowed: string): SaiakeraError {
  return new SaiakeraError(
    "unsupported_evade_fall_term",
    `unknown ${field} "${String(value)}"; permitted choices: ${allowed} (intent.${field})`,
  );
}

function settingError(field: string, message: string): SaiakeraError {
  return new SaiakeraError("unsupported_evade_fall_setting", `${message} (intent.${field})`);
}

function resolveIntent(raw: EvadeFallDirectIntent): EvadeFallPlan["intent"] {
  const d = EVADE_FALL_DESCRIPTOR;
  if (raw.scene !== d.scene) {
    throw termError("scene", raw.scene, d.scene);
  }
  const actor = raw.actor ?? d.actor;
  if (actor !== d.actor) throw termError("actor", actor, d.actor);
  const action = raw.action ?? d.action;
  if (action !== d.action) throw termError("action", action, d.action);
  const camera = raw.camera ?? d.camera;
  if (camera !== d.camera) throw termError("camera", camera, d.camera);
  const look = raw.look ?? d.look;
  if (look !== d.look) throw termError("look", look, d.look);
  const outfit = raw.outfit ?? "long-jacket";
  if (!d.outfit_presets.includes(outfit)) {
    throw termError("outfit", outfit, d.outfit_presets.join(", "));
  }
  const constraints = raw.constraints ?? [...CONSTRAINT_NAMES];
  for (const name of constraints) {
    if (!(CONSTRAINT_NAMES as readonly string[]).includes(name)) {
      throw termError("constraints", name, CONSTRAINT_NAMES.join(", "));
    }
  }
  if (constraints.length === 0) {
    throw new SaiakeraError(
      "invalid_evade_fall_intent",
      "the intent must declare at least one constraint (intent.constraints)",
    );
  }
  const duration = raw.duration ?? 6;
  if (duration !== 6) {
    throw settingError("duration_seconds",
      `duration ${duration} s is not the authored 6 s fixture at 24 fps (144 outputs)`);
  }
  const rooftopSizeM = raw.rooftopSizeM ?? d.rooftop_size_m;
  if (rooftopSizeM !== d.rooftop_size_m) {
    throw settingError("rooftop_size_m",
      `rooftop size ${rooftopSizeM} m has no authored asset; the supported setting is ${d.rooftop_size_m} m`);
  }
  const actorHeightM = raw.actorHeightM ?? d.actor_height_m;
  if (!Number.isFinite(actorHeightM) || actorHeightM < 1.2 || actorHeightM > 2.2) {
    throw settingError("actor_height_m",
      `actor height ${actorHeightM} m is outside the rig's uniform-scale range [1.2, 2.2] m (authored at ${d.actor_height_m})`);
  }
  const impactWorldFrame = raw.impactWorldFrame ?? 48;
  if (![44, 48, 52].includes(impactWorldFrame)) {
    throw settingError("impact_world_frame",
      `impact world frame ${impactWorldFrame} is not authored; permitted choices: 44, 48, 52`);
  }
  return {
    scene: d.scene,
    actor,
    action,
    camera,
    look,
    duration,
    constraints: [...constraints],
    actorHeightM,
    outfit,
    impactWorldFrame,
    rooftopSizeM,
    skyline: raw.skyline ?? true,
    antennas: raw.antennas ?? true,
    railings: raw.railings ?? true,
  };
}

function buildPlan(intent: EvadeFallDirectIntent): EvadeFallPlan {
  const resolved = resolveIntent(intent);
  const d = EVADE_FALL_DESCRIPTOR;
  return {
    descriptor: d,
    intent: resolved,
    filmRoot: {
      root: d.root,
      scene: d.scene,
      environment: d.environment,
      actor: resolved.actor,
      action: resolved.action,
      camera: resolved.camera,
      look: resolved.look,
      outfit: resolved.outfit,
    },
    hold: { from: localFrame(d.hold.from), until: localFrame(d.hold.until) },
    beats: d.beats.map((b) => ({ name: b.name, world: worldFrame(b.world) })),
    orbit: { ...d.orbit },
    constraints: [...resolved.constraints],
    tolerances: { ...d.tolerances },
    capabilities: { ...d.capabilities },
    anchorSupport: evadeFallAnchorSupport(),
    timeMapping: {
      localFrames: d.local_frames,
      worldFrames: d.world_frames,
      holdLocalFrames: d.hold.until - d.hold.from,
      firstResumedLocal: d.hold.until,
      firstNewWorldLocal: d.hold.until + 1,
      consecutiveDodgeReadings: d.hold.until - d.hold.from + 1,
    },
  };
}

/**
 * Plans the evade-and-fall brief form (pure local, zero host
 * calls): `sai.direct({ scene: "rooftop", actor: "Lur",
 * action: "evade-and-fall", camera: "bullet-time",
 * look: "wet-night", duration: 6, constraints: [...] })`.
 */
export function planEvadeFallDirect(intent: EvadeFallDirectIntent): EvadeFallPlan {
  return buildPlan(intent);
}

/**
 * Plans the expanded editable form
 * `sai.recipe("evade-and-fall", { impactWorldFrame: 52 })`.
 */
export function evadeFallRecipe(params: EvadeFallRecipeParams = {}): EvadeFallPlan {
  return buildPlan({ scene: EVADE_FALL_DESCRIPTOR.scene, ...params });
}

/**
 * Anchor support declaration (AC9): hand anchors are pure
 * readings of a baked track (Rust `anchor_reading`); this
 * planning surface starts no physics and declares no planar
 * mapping and no cutout rig.
 */
export function evadeFallAnchorSupport(): EvadeFallAnchorSupport {
  const d = EVADE_FALL_DESCRIPTOR;
  return {
    anchors: "baked_track_pure_reading",
    planar_mapping: d.capabilities.planar_mapping,
    planar_cutout_rig: d.capabilities.planar_cutout_rig,
    skin_deformation: d.capabilities.skin_deformation,
  };
}

/**
 * World frame a local output reads under the fixture clock:
 * identity to 36, frozen at 36 over [36, 84), resuming at 36
 * from 84 on. `null` outside the 144 outputs.
 */
export function worldOfEvadeFallLocal(local: LocalFrame): WorldFrame | null {
  const d = EVADE_FALL_DESCRIPTOR;
  if (local >= d.local_frames) return null;
  if (local < d.hold.from) return worldFrame(local);
  if (local < d.hold.until) return worldFrame(d.hold.from);
  return worldFrame(d.hold.from + (local - d.hold.until));
}
