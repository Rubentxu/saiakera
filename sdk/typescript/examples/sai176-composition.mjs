#!/usr/bin/env node
// SAI-176 composition consumer: the exact Lur evade-and-fall
// intent and the orrery starter intent, planned offline
// from the installed SDK, with a reversible parameter edit
// and a deliberate miss. Planning is pure (zero host calls);
// the optional binary argument adds the one-transport
// `film.findBestTakes(2)` compare over the same orrery plan.
//
// Usage:
//   From this repository after `tsc -p tsconfig.json`:
//     node examples/sai176-composition.mjs [/path/to/saiakera]
// Print one deterministic JSON summary plus a PASS line, so
// two equivalent cold runs can be diffed field by field.

import assert from "node:assert/strict";
import { createSaiakeraClient } from "../dist/index.js";

const binaryPath = process.argv[2] ?? process.env.SAIKERA_BIN;
const sai = createSaiakeraClient(
  binaryPath === undefined ? {} : { binaryPath },
);

// 1. The exact Lur intent: brief and recipe forms expand to
// the same plan (builder immutability keeps both honest).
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
assert.deepEqual(direct, explicit, "Lur direct and recipe forms expand identically");

// 2. Reversible edit on the orrery builder: deriving a new
// builder never mutates the source plan or the direct form.
const directOrrery = await sai.direct({ scene: "orrery", seed: 7n });
const base = sai.recipe("orrery", { seed: 7n });
const original = base.plan();
assert.deepEqual(original, directOrrery, "recipe form equals the direct form");
const jade = original.parameters.find((p) => p.name === "jade_distance");
assert.ok(jade !== undefined, "jade_distance is a declared orrery parameter");
const edited = base
  .param("jade_distance", { value: Number(jade.value) + 1, unit: String(jade.unit) })
  .plan();
assert.notDeepEqual(edited, original, "the edit changes the plan");
assert.deepEqual(base.plan(), original, "the source builder still plans the original");
assert.deepEqual(
  await sai.direct({ scene: "orrery", seed: 7n }),
  original,
  "the direct form recovers the original plan after the edit",
);

// 3. Deliberate miss: an unknown look term refuses at
// planning, naming the permitted choice. Nothing is fetched.
let miss = null;
try {
  await sai.direct({
    scene: "rooftop",
    actor: "Lur",
    action: "evade-and-fall",
    camera: "bullet-time",
    look: "bogus-look",
    duration: 6,
    constraints: ["continuous-camera"],
  });
  assert.fail("an unknown look term must fail planning");
} catch (error) {
  miss = { code: error.code, message: error.message };
}
assert.match(miss.message, /wet-night/, "the miss names the permitted look");

// 4. Optional installed-binary compare over the same plan.
let best = null;
if (binaryPath !== undefined) {
  const found = await directOrrery.findBestTakes(2);
  best = {
    status: found.status,
    picks: found.picks.map((pick) => ({ id: pick.id, goals: [...pick.goals] })),
    deferredGoals: [...found.deferredGoals],
    totals: {
      viewChecks: found.totals.viewChecks,
      worldInstantsResolved: found.totals.worldInstantsResolved,
    },
  };
}

console.log(
  JSON.stringify(
    {
      evade: {
        recipe: direct.descriptor.recipe,
        root: direct.filmRoot.root,
        actor: direct.filmRoot.actor,
        look: direct.filmRoot.look,
        camera: direct.filmRoot.camera,
        hold: { from: Number(direct.hold.from), until: Number(direct.hold.until) },
        beats: direct.beats.map((b) => ({ name: b.name, world: Number(b.world) })),
        timeMapping: direct.timeMapping,
        constraints: [...direct.intent.constraints],
      },
      orrery: {
        recipe: directOrrery.recipe,
        seed: directOrrery.seed,
        camera: directOrrery.camera,
        goals: [...directOrrery.goals],
        freeze: directOrrery.freeze,
        frames: directOrrery.frames,
        fps: directOrrery.fps,
        parameters: directOrrery.parameters.length,
        editedJadeDistance: edited.parameters.find((p) => p.name === "jade_distance").value,
        reversibleEdit: true,
      },
      best,
      miss,
    },
    null,
    2,
  ),
);
console.log(
  "SAI176 COMPOSITION PASS lur-direct=recipe orrery-edit-reversible miss=permitted-choices" +
    (binaryPath === undefined ? " best=not_run(no-binary)" : " best=findBestTakes(2)"),
);
