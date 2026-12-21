// SAI-165 runnable check: plan a curved rail with supports
// every 1.5 m and publish it on the named perimeter scene.
// Pure planning (no binary call); Rust builds the mesh when
// the recipe document is resolved.
//
//   node examples/rail.mjs

import { circle, createScene, geometry, meters, point } from "../dist/index.js";

const path = [
  point(meters(0), meters(1), meters(0)),
  point(meters(2), meters(1), meters(0)),
  point(meters(2), meters(1), meters(2)),
];

const rail = geometry
  .sweep({ profile: circle(meters(0.04)), path })
  .supports({ every: meters(1.5) });

const scene = createScene("perimeter");
const root = scene.add(rail).root;

console.log(`scene "${root.name}": ${root.rails.length} rail(s)`);
for (const entry of root.rails) {
  console.log(`  rail ${entry.id}: support ids ${entry.supportIds.join(", ")}`);
  for (const station of entry.supports) {
    console.log(
      `    support_${station.index} arc=${station.arc} m at [${station.position.join(", ")}]`,
    );
  }
}
console.log(`source scene rails: ${scene.root.rails.length} (unchanged)`);
console.log(`rail end remainder: ${rail.endRemainder} m over ${rail.totalLength} m`);
const document = rail.toRecipeDocument();
console.log(`recipe part kind: ${Object.keys(document.parts[0])[0]}`);
