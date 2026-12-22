#!/usr/bin/env node
// Offline starter (SAI-155): the first two Orbe takes from a
// clean installation. One short typed program over the locally
// installed binary — no Rust checkout, GPU, sandbox, external
// service or secret, and no download at any point: the SDK is
// installed from its local folder (zero dependencies) and the
// binary comes from the extracted release archive.
//
// Flow (brief: two cameras over the published orrery intent):
//   1. route the brief to its authoring lens (one host call),
//   2. `await sai.direct({ scene: "orrery", seed: 7n })`
//      expands the published intent locally (zero host calls),
//   3. `await film.findBestTakes(2)` evaluates both editable
//      candidates in one transport run,
//   4. only when the compare status is `review` does the
//      starter inspect a returned still reference (`no_match`
//      and `incomplete` publish their gaps/next step instead
//      and nothing is inspected),
//   5. a mismatched catalog term fails planning locally with
//      the permitted choices — zero host calls, so nothing is
//      fetched as a replacement,
//   6. an absent optional finish (lens flare / rain) returns
//      its limitation plus the native wet-night route instead
//      of failing the run.
//
// Usage:
//   In a consumer project after `npm install ./sdk` (offline):
//     node offline-starter.mjs /path/to/extracted/bin/saiakera
//   From this repository after `tsc -p tsconfig.json`:
//     node examples/offline-starter.mjs /path/to/saiakera
// The verifier `scripts/verify-offline-starter.sh` runs the
// consumer form outside the checkout with the network off.

import assert from "node:assert/strict";
import { CliTransport, createSaiakeraClient } from "../dist/index.js";

const binaryPath = process.argv[2] ?? process.env.SAIKERA_BIN;
if (binaryPath === undefined) {
  console.error("usage: node offline-starter.mjs /path/to/saiakera");
  process.exit(2);
}

// Counting transport: proves which steps start zero host calls
// (planning, and the mismatched-catalog refusal below).
let runs = 0;
const counting = {
  run(request) {
    runs += 1;
    return new CliTransport(binaryPath).run(request);
  },
};
const sai = createSaiakeraClient({ transport: counting });

// Installed-build identity (exact supported versions are read
// from the binary itself, never assumed here).
const version = await sai.version();

// 1. Brief -> lens. The camera brief follows the direct path.
const route = await sai.route("orbit around the orrery and show the transit");
assert.equal(route.lens, "camera");
assert.equal(route.operation, "compare");
assert.equal(route.path, "direct");
assert.equal(route.decision_required, false);
assert.match(route.next_action, /findBestTakes\(2\)/);

// 2. Published orrery intent. Pure local expansion.
const runsBeforeDirect = runs;
const film = await sai.direct({ scene: "orrery", seed: 7n });
assert.equal(runs, runsBeforeDirect, "direct() starts zero host calls");
assert.equal(film.recipe, "orrery");
assert.equal(film.seed, "7");
assert.equal(film.camera, "orbit-rise");
assert.deepEqual([...film.goals], ["show-transit", "clear-subject"]);

// 3. Both editable candidates in exactly one transport run.
const best = await film.findBestTakes(2);
assert.equal(runs, runsBeforeDirect + 1, "findBestTakes is one transport run");

// 4. Status gate: inspect a returned reference only after the
//    compare result is known to be a reviewable selection.
let reviewSummary = null;
let inspected = null;
if (best.status === "review") {
  assert.equal(best.picks.length, 2, "two editable candidates");
  assert.deepEqual(best.picks.map((pick) => pick.id), ["yaw+0", "yaw+135"]);
  assert.deepEqual([...best.picks[0].goals], ["show-transit"]);
  assert.deepEqual([...best.picks[1].goals], ["clear-subject"]);
  assert.equal(best.totals.viewChecks, 1428, "17 views x 84 samples");
  assert.equal(best.totals.worldInstantsResolved, 48);

  const review = await sai.preview(film);
  assert.equal(review.coverage.checkedFrames, 84);
  assert.equal(review.coverage.totalFrames, 84);
  assert.equal(
    review.coverage.completeIntervalCheck,
    false,
    "coverage is honest: a selection check, never a full-interval claim",
  );
  assert.equal(review.counters.bytesAttached, 0, "references travel; no payload attached");
  const peak = review.stills.find((still) => still.montage === 19);
  assert.ok(peak !== undefined, "the occlusion-peak still is among the references");
  const detail = await sai.inspect(peak.ref);
  assert.equal(detail.event.montage, 19);
  assert.equal(detail.event.reason, "occlusion-peak");
  assert.equal(detail.fact.occludedPx, 1068);
  reviewSummary = {
    checkedFrames: review.coverage.checkedFrames,
    totalFrames: review.coverage.totalFrames,
    completeIntervalCheck: review.coverage.completeIntervalCheck,
    montages: review.events.map((event) => event.montage),
  };
  inspected = {
    montage: detail.event.montage,
    reason: detail.event.reason,
    occludedPx: detail.fact.occludedPx,
    isolatedPx: detail.fact.isolatedPx,
  };
} else {
  // no_match / incomplete: certify no pick, inspect nothing.
  assert.equal(best.picks.length, 0, "a non-review status certifies zero picks");
}

// 5. Mismatched catalog: an unknown parameter is refused at
//    planning with the permitted choices. Zero host calls run,
//    so no replacement catalog is downloaded or substituted.
const runsBeforeMismatch = runs;
let mismatch = null;
try {
  sai.recipe("orrery", { seed: 7n }).param("jade_orbit", { value: 1, unit: "meter" }).plan();
  assert.fail("an unknown orrery parameter must fail planning");
} catch (error) {
  mismatch = { code: error.code, message: error.message };
}
assert.equal(runs, runsBeforeMismatch, "the mismatch probe starts zero host calls");
assert.match(mismatch.message, /unknown orrery parameter "jade_orbit"/);
assert.match(mismatch.message, /permitted choices:.*jade_distance/, "permitted choices are offered");

// 6. Absent optional feature: the finish brief names what this
//    build cannot certify and hands back the native route.
const finish = await sai.route("add lens flare and rain reflections to the finish");
assert.equal(finish.lens, "finish");
assert.equal(finish.decision_required, false);
assert.match(finish.limitation, /cannot certify|not available/i);
assert.match(finish.native_route, /wet-night/, "an actionable next step is returned");

console.log(
  JSON.stringify(
    {
      version: {
        name: version.name,
        version: version.version,
        build_revision: version.build_revision,
      },
      route: {
        lens: route.lens,
        operation: route.operation,
        path: route.path,
        next_action: route.next_action,
      },
      plan: {
        recipe: film.recipe,
        version: film.version,
        root: film.root,
        subject: film.subject,
        seed: film.seed,
        camera: film.camera,
        goals: [...film.goals],
        parameters: film.parameters.length,
        hostCallsForDirect: 0,
      },
      best: {
        status: best.status,
        picks: best.picks.map((pick) => ({
          id: pick.id,
          goals: [...pick.goals],
          worstFrame: pick.worstFrame,
          worstFraction: pick.worstFraction,
        })),
        deferredGoals: [...best.deferredGoals],
        totals: {
          viewChecks: best.totals.viewChecks,
          worldInstantsResolved: best.totals.worldInstantsResolved,
        },
      },
      review: reviewSummary,
      inspected,
      inspectGate: best.status,
      mismatch: { ...mismatch, hostCallsDelta: 0 },
      optionalAbsent: {
        limitation: finish.limitation,
        nativeRoute: finish.native_route,
        nextAction: finish.next_action,
      },
      hostRuns: runs,
    },
    null,
    2,
  ),
);
console.log(
  "OFFLINE STARTER PASS two candidates, coverage and one inspected still from local artifacts only",
);
