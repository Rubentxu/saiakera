#!/usr/bin/env node
// Bounded variant batch consumer (SAI-151): one base recipe
// sent once with an explicit id per delta, and a 2 by 3
// named-axes product — offline, with no engine call
// (planning is pure; Rust's `evaluate_batch` resolves and
// validates the planned wire document).
//
// Usage (from sdk/typescript, after `npm run build`):
//   node examples/batch.mjs

import { batchFromAxes, paramLength, planBatch } from "../dist/index.js";
import assert from "node:assert/strict";

const explicit = planBatch({
  recipeId: "crate-box",
  variants: Array.from({ length: 20 }, (_, i) => ({
    id: `w-${String(60 + i).padStart(3, "0")}`,
    delta: { parameters: { width: paramLength((60 + i) / 100) } },
  })),
});
assert.equal(explicit.recipe_id, "crate-box");
assert.equal(explicit.variants.length, 20);
assert.equal(explicit.variants[0].id, "w-060");
assert.equal(explicit.variants[19].id, "w-079");

const axes = batchFromAxes({
  recipeId: "crate-box",
  axes: [
    { parameter: "width", values: [paramLength(0.6), paramLength(0.8)] },
    {
      parameter: "height",
      values: [paramLength(0.4), paramLength(0.5), paramLength(0.6)],
    },
  ],
});
assert.equal(axes.variants.length, 6);
assert.equal(axes.variants[0].id, "width-m3f19999a_height-m3ecccccd");

console.log(
  JSON.stringify(
    {
      explicit: {
        recipe: explicit.recipe_id,
        variants: explicit.variants.map((v) => v.id),
      },
      axes: { variants: axes.variants.map((v) => v.id) },
    },
    null,
    2,
  ),
);
