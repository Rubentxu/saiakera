#!/usr/bin/env node
// Editable storyboard consumer (SAI-177): the eight
// decisive events of the original Orbe take arranged as
// board panels through `sai.board`, with zero image
// encodes, then one caption edited and undone locally.
// Printing the page (materializing stills) is the host
// CLI's job; this consumer never draws.
//
// Usage (from sdk/typescript, after `npm run build`):
//   node examples/storyboard.mjs /path/to/saiakera

import assert from "node:assert/strict";
import { createSaiakeraClient } from "../dist/index.js";

const binaryPath = process.argv[2];
if (binaryPath === undefined) {
  console.error("usage: node examples/storyboard.mjs /path/to/saiakera");
  process.exit(2);
}

const sai = createSaiakeraClient({ binaryPath });
const film = await sai.direct({ scene: "orrery", seed: 7n });
const manifest = await sai.board(film, {
  dialogue: { "uno:occlusion-peak": "Hold on the probe." },
});

assert.deepEqual(
  manifest.panels.map((panel) => panel.montage),
  [0, 13, 19, 23, 24, 42, 60, 83],
  "the eight SAI-153 frames, in panel order",
);
assert.equal(manifest.counters.encodings, 0, "zero image encodes");
assert.equal(manifest.counters.bytesAttached, 0);
assert.equal(manifest.coverage.completeIntervalCheck, false);
assert.equal(manifest.approvesTake, false);
const peak = manifest.panels[2];
assert.equal(peak.eventId, "uno:occlusion-peak");
assert.equal(peak.dialogue, "Hold on the probe.");
assert.equal(peak.duration.frames, 84);

const edited = sai.editCaption(2, "The probe clears the pillar.", manifest.boardRevision);
assert.equal(edited.panels[2].caption, "The probe clears the pillar.");
assert.equal(edited.panels[2].stillRef, peak.stillRef, "still keys survive edits");
assert.equal(edited.panels[2].poseDigest, peak.poseDigest);
assert.deepEqual([...edited.invalidatedPanels], [2]);

const undone = sai.undoCaption(edited.boardRevision);
assert.equal(undone.boardRevision, manifest.boardRevision);
assert.equal(undone.panels[2].caption, peak.caption);

console.log(
  JSON.stringify(
    {
      montages: manifest.panels.map((panel) => panel.montage),
      counters: manifest.counters,
      boardRevision: manifest.boardRevision,
      panels: manifest.panels.map((panel) => ({
        panel: panel.index,
        montage: panel.montage,
        event: panel.eventId,
        reason: panel.reason,
        camera: panel.camera.mode,
        seconds: panel.duration.seconds,
        dialogue: panel.dialogue,
      })),
    },
    null,
    2,
  ),
);
