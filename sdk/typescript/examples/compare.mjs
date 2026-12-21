#!/usr/bin/env node
// Intent-aware camera comparison consumer (SAI-152): the
// published orrery sweep through `film.findBestTakes(2)`,
// checked against the explicit `sai.compare` invocation.
// One transport run evaluates the whole sweep natively;
// no image is encoded.
//
// Usage (from sdk/typescript, after `npm run build`):
//   node examples/compare.mjs /path/to/saiakera

import assert from "node:assert/strict";
import { createSaiakeraClient } from "../dist/index.js";

const binaryPath = process.argv[2];
if (binaryPath === undefined) {
  console.error("usage: node examples/compare.mjs /path/to/saiakera");
  process.exit(2);
}

const sai = createSaiakeraClient({ binaryPath });
const film = await sai.direct({ scene: "orrery", seed: 7n });
const viaFacade = await film.findBestTakes(2);
const explicit = await sai.compare(film, { limit: 2 });
assert.deepEqual(viaFacade, explicit, "facade and explicit call agree");

assert.equal(viaFacade.status, "review");
assert.equal(viaFacade.totals.viewChecks, 1428, "17 views x 84 samples");
assert.equal(viaFacade.totals.worldInstantsResolved, 48);
assert.equal(viaFacade.picks[0].id, "yaw+0");
assert.deepEqual(viaFacade.picks[0].goals, ["show-transit"]);
assert.equal(viaFacade.picks[1].id, "yaw+135");
assert.deepEqual(viaFacade.picks[1].goals, ["clear-subject"]);
const zero = viaFacade.candidates["yaw+0"].fact;
assert.equal(zero.occludedFrames, 11);
assert.equal(zero.worstFrame, 19);
assert.equal(zero.frames[19].isolatedPx, 6648);
assert.equal(zero.frames[19].occludedPx, 1068);

console.log(
  JSON.stringify(
    {
      status: viaFacade.status,
      seed: viaFacade.seed.toString(),
      viewChecks: viaFacade.totals.viewChecks,
      worldInstantsResolved: viaFacade.totals.worldInstantsResolved,
      picks: viaFacade.picks.map((pick) => ({
        id: pick.id,
        goals: pick.goals,
        worstFrame: pick.worstFrame,
        worstFraction: pick.worstFraction,
      })),
    },
    null,
    2,
  ),
);
