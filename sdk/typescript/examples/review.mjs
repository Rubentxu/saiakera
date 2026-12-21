#!/usr/bin/env node
// Decisive-review consumer (SAI-153): the eight
// event-derived still references of the original Orbe
// take through `sai.preview`, then one still inspected
// through `sai.inspect`. References travel by default;
// no image is encoded and no payload is attached.
//
// Usage (from sdk/typescript, after `npm run build`):
//   node examples/review.mjs /path/to/saiakera

import assert from "node:assert/strict";
import { createSaiakeraClient } from "../dist/index.js";

const binaryPath = process.argv[2];
if (binaryPath === undefined) {
  console.error("usage: node examples/review.mjs /path/to/saiakera");
  process.exit(2);
}

const sai = createSaiakeraClient({ binaryPath });
const film = await sai.direct({ scene: "orrery", seed: 7n });
const report = await sai.preview(film);

assert.deepEqual(
  report.events.map((event) => event.montage),
  [0, 13, 19, 23, 24, 42, 60, 83],
  "the eight decisive frames, derived from clock and occlusion",
);
assert.equal(report.events[1].reason, "occlusion-onset");
assert.equal(report.events[2].reason, "occlusion-peak");
assert.equal(report.counters.worldsResolved, 48);
assert.equal(report.counters.projections, 84);
assert.equal(report.counters.encodings, 0);
assert.equal(report.counters.bytesAttached, 0);
assert.equal(report.coverage.completeIntervalCheck, false);

const detail = await sai.inspect(report.stills[2].ref);
assert.equal(detail.event.montage, 19);
assert.equal(detail.fact.occludedPx, 1068);

const one = await sai.preview(film, { frames: [42] });
assert.equal(one.stills.length, 1, "one still requested, only that still");
assert.equal(one.stills[0].encoded, false);

console.log(
  JSON.stringify(
    {
      montages: report.events.map((event) => event.montage),
      reasons: report.events.map((event) => event.reason),
      counters: report.counters,
      inspected: { montage: detail.event.montage, reason: detail.event.reason },
    },
    null,
    2,
  ),
);
