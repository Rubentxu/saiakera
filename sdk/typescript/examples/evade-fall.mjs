#!/usr/bin/env node
// Evade-and-fall recipe consumer (SAI-169 AC1): the brief
// direct form and the explicit recipe form expand from one
// installed descriptor to the same plan — offline, with no
// engine call (planning is pure; Rust expands, bakes and
// validates the native track and film root from the same
// descriptor).
//
// Usage (from sdk/typescript, after `npm run build`):
//   node examples/evade-fall.mjs

import { createSaiakeraClient, evadeFallAnchorSupport } from "../dist/index.js";
import assert from "node:assert/strict";

const sai = createSaiakeraClient({ binaryPath: process.env.SAIKERA_BIN ?? "saiakera" });

const direct = await sai.direct({
  scene: "rooftop",
  actor: "Lur",
  action: "evade-and-fall",
  camera: "bullet-time",
  look: "wet-night",
  duration: 6,
  constraints: [
    "continuous-camera",
    "natural-body-motion",
    "visible-hands",
    "grounded-feet",
    "remain-grounded",
  ],
});
const explicit = sai.recipe("evade-and-fall");

assert.deepEqual(direct, explicit, "both forms expand to the same plan");

const summary = {
  recipe: direct.descriptor.recipe,
  root: direct.filmRoot.root,
  environment: direct.filmRoot.environment,
  actor: direct.filmRoot.actor,
  camera: direct.filmRoot.camera,
  hold: { from: Number(direct.hold.from), until: Number(direct.hold.until) },
  beats: direct.beats.map((b) => ({ name: b.name, world: Number(b.world) })),
  timeMapping: direct.timeMapping,
  capabilities: direct.capabilities,
  anchorSupport: evadeFallAnchorSupport(),
};
console.log(JSON.stringify(summary, null, 2));
console.log("CONSUMER PASS direct({scene:'rooftop',actor:'Lur',action:'evade-and-fall',camera:'bullet-time',look:'wet-night',duration:6}) equals recipe('evade-and-fall')");
