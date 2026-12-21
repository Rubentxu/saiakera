#!/usr/bin/env node
// Short briefs by lens (SAI-154, Orbe v2.1): three fresh
// one-line prompts against the installed binary — an orbit,
// an ambiguous actor request and an unavailable finish —
// plus the board/selected-render follow-up. Each prompt
// costs one route call (one descriptor to load next, one
// bounded next action); only the orbit brief proceeds to
// evaluation, through the shortest permitted path:
// `sai.direct(...)` expansion, then `film.findBestTakes(2)`.
//
// Usage (from sdk/typescript, after `npm run build`):
//   node examples/lenses.mjs /path/to/saiakera

import assert from "node:assert/strict";
import { CliTransport, createSaiakeraClient, local } from "../dist/index.js";

const binaryPath = process.argv[2];
if (binaryPath === undefined) {
  console.error("usage: node examples/lenses.mjs /path/to/saiakera");
  process.exit(2);
}

// Counting transport: proves the ambiguous prompt stops at
// the decision — one route run, no catalog fetch, no call.
let runs = 0;
const counting = {
  run(request) {
    runs += 1;
    return new CliTransport(binaryPath).run(request);
  },
};
const sai = createSaiakeraClient({ transport: counting });

// 1. Orbit brief: camera lens, direct path, no question.
const orbit = await sai.route("orbit around the orrery and show the transit");
assert.equal(orbit.lens, "camera");
assert.equal(orbit.operation, "compare");
assert.equal(orbit.descriptor, "compare");
assert.equal(orbit.path, "direct");
assert.equal(orbit.decision_required, false);
assert.match(orbit.next_action, /findBestTakes\(2\)/);

// Shortest permitted path: direct expansion equals the
// explicit recipe expansion, with visible defaults.
const film = await sai.direct({ scene: "orrery", seed: 7n });
const explicit = sai
  .recipe("orrery", { seed: 7n })
  .hold({ from: local(24), until: local(60) })
  .camera("orbit-rise")
  .plan();
assert.deepEqual(film, explicit, "direct and explicit expansions agree");
const sunRadius = film.parameters.find((entry) => entry.name === "sun_radius");
assert.equal(sunRadius.provenance.source, "descriptor-default");

// Two reviewable candidates from the one brief.
const report = await film.findBestTakes(2);
assert.equal(report.status, "review");
assert.equal(report.picks.length, 2);
assert.deepEqual(
  report.picks.map((pick) => pick.id),
  ["yaw+0", "yaw+135"],
);

// One reversible edit: a derived plan carries the change,
// the source plan is preserved untouched.
const edited = sai
  .recipe("orrery", { seed: 7n })
  .param("sun_radius", { value: 0.6, unit: "meter" })
  .plan();
assert.equal(
  edited.parameters.find((entry) => entry.name === "sun_radius").value,
  0.6,
);
assert.equal(
  film.parameters.find((entry) => entry.name === "sun_radius").value,
  sunRadius.value,
  "the original plan still carries the descriptor default",
);
assert.notDeepEqual(edited, film);

// 2. Board / selected render: filtered topic (at most five
// results inside the byte budget) and exactly one descriptor.
const board = await sai.route("show a board of the selected render");
assert.equal(board.lens, "camera");
assert.equal(board.operation, "review");
const topic = await sai.topic("board selected render");
assert.ok(topic.results.length <= 5, "at most five results");
assert.ok(
  JSON.stringify(topic).length <= orbit.topic_max_bytes,
  "topic answer inside the advertised byte budget",
);
assert.equal(topic.results[0].name, "review");
const reviewCard = await sai.describe(board.descriptor);
assert.equal(reviewCard.name, "review");
assert.equal(reviewCard.callable, true);

// 3. Ambiguous actor request: a decision is asked (actor
// and action are both material here) and nothing else runs.
const before = runs;
const actor = await sai.route("put a person in the shot");
assert.equal(actor.lens, "biped");
assert.equal(actor.operation, "rehearsal");
assert.equal(actor.decision_required, true);
assert.match(actor.decision_question, /actor/i);
assert.match(actor.decision_question, /action/i);
assert.equal(actor.next_action, "ask-decision");
assert.equal(runs, before + 1, "only the route call ran; no catalog, no evaluation");

// 4. Unavailable finish: specific limitation plus the
// working native wet-night route, no question asked.
const finish = await sai.route("add lens flare and rain reflections to the finish");
assert.equal(finish.lens, "finish");
assert.equal(finish.operation, "look");
assert.equal(finish.decision_required, false);
assert.match(finish.limitation, /cannot certify/);
assert.match(finish.native_route, /wet-night/);
const lookCard = await sai.describe(finish.descriptor);
assert.equal(lookCard.name, "look");
assert.ok(lookCard.errors.includes("unknown_look"));

// 5. Environment: whatever this build offers, an
// unavailable profile is never listed as executable; when
// the preview is not callable the CLI compose is the route.
const environment = await sai.route("change the background environment");
assert.equal(environment.lens, "environment");
if (!environment.available) {
  assert.equal(environment.callable, false);
  assert.match(environment.native_route, /saiakera cinematic/);
  assert.equal(environment.next_action, environment.native_route);
}

console.log(
  JSON.stringify(
    {
      orbit: {
        lens: orbit.lens,
        operation: orbit.operation,
        path: orbit.path,
        nextAction: orbit.next_action,
      },
      expansion: {
        recipe: film.recipe,
        version: film.version,
        subject: film.subject,
        seed: film.seed,
        camera: film.camera,
        freeze: film.freeze,
        goals: film.goals,
        visibleDefaults: film.parameters.length,
        sunRadius: { value: sunRadius.value, source: sunRadius.provenance.source },
      },
      picks: report.picks.map((pick) => ({ id: pick.id, goals: pick.goals })),
      reversibleEdit: {
        parameter: "sun_radius",
        from: sunRadius.value,
        to: 0.6,
        originalPreserved: true,
      },
      board: { lens: board.lens, operation: board.operation, topicTop: topic.results[0].name },
      ambiguousActor: {
        lens: actor.lens,
        decisionRequired: actor.decision_required,
        question: actor.decision_question,
        hostCallsAfterRoute: 0,
      },
      unavailableFinish: {
        lens: finish.lens,
        limitation: finish.limitation,
        nativeRouteHasWetNight: finish.native_route.includes("wet-night"),
      },
      environment: {
        lens: environment.lens,
        available: environment.available,
        nativeRoute: environment.native_route ?? null,
      },
    },
    null,
    2,
  ),
);
console.log("CONSUMER PASS three fresh prompts routed by lens; orbit brief reached two picks");
