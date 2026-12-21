#!/usr/bin/env node
// Authored shot cameras (SAI-149): camera(orbit({...})) and
// camera(fixed({...})) compile a director intent into the
// shot-camera body of a rehearsal document — offline, with no
// engine call (planning is pure shaping; Rust validates the
// bounds and resolves the arc when the document is read).
//
// Usage (from sdk/typescript, after `npm run build`):
//   node examples/camera.mjs

import { camera, fixed, local, orbit } from "../dist/index.js";
import assert from "node:assert/strict";

// A full revolution over local [36, 84): direction and span are
// explicit, so ±360° sweeps the whole turn instead of collapsing
// to the shortest endpoint arc (0°, ±180°, back to start).
const turn = camera(
  orbit({
    from: local(36),
    until: local(84),
    target: [0, 0, 0],
    yawDeg: 360,
    radius: 4,
    height: 1.3,
    easing: "smooth",
  }),
);
assert.equal(turn.camera.mode, "orbital");
assert.equal(turn.orbit.yaw_deg, 360);
assert.deepEqual(turn.camera.eye, [0, 1.3, 4], "base eye names the start position");

const still = camera(fixed({ target: [0, 0, 0] }));
assert.equal(still.camera.mode, "fija");
assert.equal("orbit" in still, false, "a fixed camera declares no orbit");

console.log(JSON.stringify({ turn, still }, null, 2));
console.log("CONSUMER PASS camera(orbit({yawDeg:360})) preserves the full turn");
