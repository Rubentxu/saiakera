#!/usr/bin/env node
// Finish-visibility consumer (SAI-192): one typed call
// measures the native opaque rail fixture with the rail
// behind the subject (rear) and in front of it (front).
// The rear rail leaves the judged visibility unchanged;
// the front rail is a finish-only failure at the first
// sample. Both reports carry the full evidence keys Rust
// stamps — the same request through the CLI (`finish -`)
// or the `finish-visibility` MCP recipe returns the same
// verdicts, counts and keys.
//
// Usage (from sdk/typescript, after `npm run build`):
//   node examples/finish.mjs /path/to/saiakera

import assert from "node:assert/strict";
import { createSaiakeraClient } from "../dist/index.js";

const binaryPath = process.argv[2];
if (binaryPath === undefined) {
  console.error("usage: node examples/finish.mjs /path/to/saiakera");
  process.exit(2);
}

const sai = createSaiakeraClient({ binaryPath });

const rear = await sai.finishVisibility({ finishPlacements: ["rear"] });
assert.equal(rear.baselineVerdict, "pass");
assert.equal(rear.finishVerdict, "pass");
assert.equal(rear.firstDivergentIndex, null);
assert.equal(rear.directorSummary.finishOnlyFailure, false);

const front = await sai.finishVisibility({ finishPlacements: ["front"] });
assert.equal(front.baselineVerdict, "pass");
assert.equal(front.finishVerdict, "fail");
assert.equal(front.directorSummary.finishOnlyFailure, true);
assert.equal(front.directorSummary.firstDivergentIndex, 0);
assert.equal(front.finishFrames[0].occluders[0].by, "rail-1");
assert.equal(
  front.baselineKeys[0].camera,
  front.finishKeys[0].camera,
  "both sides share the camera digest",
);

console.log(
  JSON.stringify(
    {
      rear: rear.directorSummary,
      front: front.directorSummary,
      front_finish_frame: front.finishFrames[0],
      baseline_key: rear.baselineKeys[0],
      front_key: front.finishKeys[0],
    },
    null,
    2,
  ),
);
