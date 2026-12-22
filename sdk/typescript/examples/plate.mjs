// SAI-166 runnable check: plan the first-check mounting
// plate (0.6 x 0.26 m, 0.05 m thick, 0.035 m hole offset
// 0.12 m from the center) and print its hole anchor and
// recipe document shape. Pure planning (no binary call);
// Rust builds the mesh when the document is resolved.
//
//   node examples/plate.mjs

import { geometry, holeCenter, meters } from "../dist/index.js";

const plate = geometry.plate({
  size: [meters(0.6), meters(0.26)],
  thickness: meters(0.05),
  hole: { center: holeCenter(meters(0.12), meters(0)), radius: meters(0.035) },
});

console.log(`plate "${plate.id}": size [${plate.size.join(", ")}] m, thickness ${plate.thickness} m`);
console.log(
  `hole: center [${plate.holeCenter.join(", ")}] m, radius ${plate.holeRadius} m, ${plate.holeSegments} segments`,
);
console.log(`hole anchor: ${plate.holeAnchorId} (ligament ${plate.minClearance()} m)`);
const document = plate.toRecipeDocument();
console.log(`recipe part kind: ${Object.keys(document.parts[0])[0]}`);
console.log(`hole radius literal: ${document.parts[0].plate.template.hole.through.radius.literal} m`);
