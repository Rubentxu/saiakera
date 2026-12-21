#!/usr/bin/env node
// Orrery preset consumer (SAI-150 AC4/AC8): the short direct
// form and the explicit recipe form expand from one installed
// descriptor to the same immutable plan — offline, with no
// engine call (planning is pure; Rust expands and validates
// the native document from the same descriptor).
//
// Usage (from sdk/typescript, after `npm run build`):
//   node examples/orrery.mjs

import { createSaiakeraClient, local } from "../dist/index.js";
import assert from "node:assert/strict";

const sai = createSaiakeraClient({ binaryPath: process.env.SAIKERA_BIN ?? "saiakera" });

const direct = await sai.direct({ scene: "orrery", seed: 7n });
const explicit = sai
  .recipe("orrery", { seed: 7n })
  .hold({ from: local(24), until: local(60) })
  .camera("orbit-rise")
  .plan();

assert.deepEqual(direct, explicit, "both forms expand to the same plan");

const summary = {
  recipe: direct.recipe,
  version: direct.version,
  root: direct.root,
  subject: direct.subject,
  seed: direct.seed,
  anchor: direct.anchor,
  camera: direct.camera,
  freeze: direct.freeze,
  frames: direct.frames,
  fps: direct.fps,
  goals: direct.goals,
  parameters: direct.parameters.length,
};
console.log(JSON.stringify(summary, null, 2));
console.log("CONSUMER PASS direct({scene:'orrery',seed:7n}) equals recipe('orrery').hold().camera()");
