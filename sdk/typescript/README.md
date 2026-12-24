# Saiakera TypeScript SDK

Typed access to the locally installed `saiakera` binary from a
short Node program — no Rust checkout, GPU, sandbox or API key
is needed at use time, only the binary and the document paths
you choose to read (SAI-147).

```ts
import { createSaiakeraClient, montageFrame } from "@saiakera/sdk";

const sai = createSaiakeraClient({
  binaryPath: "/path/to/saiakera",
  filmPath: "film.json",
});

const card = await sai.describe("clock-range");
const range = await sai.clockRange({
  start: montageFrame(41),
  end: montageFrame(56),
});
```

## Quickstart

Build the SDK once (requires a TypeScript compiler; no package
is downloaded — the SDK has zero dependencies):

```bash
tsc -p tsconfig.json          # emits dist/
tsc -p tsconfig.check.json    # typechecks src + compile fixtures
```

Run the executable minimal consumer against a built engine:

```bash
SAIKERA_BIN=/path/to/saiakera node examples/minimal-consumer.mjs
```

Install into a clean consumer project from this folder
(`npm install /path/to/sdk/typescript`); it needs no network
because there are no dependencies to fetch.

### Offline starter: first two takes from a clean install

`examples/offline-starter.mjs` (SAI-155) is the smallest
end-to-end consumer: from two locally prepared artifacts
(the extracted release archive's binary and this SDK folder,
installed offline with `npm install --offline`) it routes a
short two-camera brief, expands the published orrery intent
with `await sai.direct({ scene: "orrery", seed: 7n })`,
evaluates both editable candidates with
`await film.findBestTakes(2)`, and — only after checking the
compare status is `review` — previews coverage and inspects
one returned still reference. A mismatched catalog term
fails planning locally with the permitted choices (zero host
calls, nothing downloaded), and an absent optional finish
returns its limitation plus the native wet-night route. The
product quickstart carries the same flow for archive users
(`docs/QUICKSTART.md`, section 6); the repository verifier
`./scripts/verify-offline-starter.sh` runs the starter in a
temporary consumer outside the checkout with the network off
and records PASS/FAIL/NOT_RUN with durations per guarantee:

```bash
node examples/offline-starter.mjs /path/to/saiakera   # from this folder, after tsc
./scripts/verify-offline-starter.sh                    # from the repo root, full proof
```

## One authority per decision

Rust owns the catalog, validation, units, clock arithmetic,
measurement and limits. This SDK owns only compile-time handle
distinctions and transport:

- Types in `src/generated.ts` are generated from the published
  JSON Schemas (`saiakera schema`). Edit them only by
  regenerating (below).
- `src/brands.ts` brands the three frame domains (montage,
  local, world), degrees vs radians, base vs effective revision
  handles, and film/shot/actor/take identifiers. Passing a
  `LocalFrame` where a `MontageFrame` belongs, a `Degree` where
  a `Radian` belongs, or a base revision where an effective one
  belongs is a compile error (see `fixtures/`). Constructors
  check only TypeScript representability; every domain rule
  (empty/reversed/oversized/out-of-assembly ranges, document
  shapes) is rejected by Rust with its stable code.
- `src/discovery-types.ts` types the capabilities, topic,
  describe and version reports. `scripts/check-contracts.mjs`
  verifies those shapes, the limits vocabulary and the
  clock-range signature against the live binary.

Each client method is one domain call and one transport run —
a clock range is never fetched frame by frame. The transport
is injectable (`createSaiakeraClient({ transport })`); the
default `CliTransport` spawns the binary directly with an
argument array (no shell).

## Errors and exit codes

One typed model on every surface (`src/errors.ts`):

- `SaiakeraInputError` — the engine rejected the input (exit
  1); `code`, `message` and `path` are Rust's, verbatim.
- `SaiakeraTransportError` — the binary could not be run or
  understood. Never raised for a measured failure.
- `SaiakeraCancelledError` — your `AbortSignal` fired; code
  `operation_cancelled`, nothing published.
- `modules` exit 2 with a valid report is a measured negative
  observation: `measureModules` returns it as a typed
  `ModulesReport` with `measurement.passed === false`. It is
  never retried as a transport failure.

Advertised limits (byte caps, the 256-frame clock-range bound,
the shared operation budget, every stable code) are read from
`capabilities().limits` and from each describe card — never
hard-coded for enforcement here.

## Authoring plans (`direct` and `film().scene()`)

Two authoring forms compile against one typed plan root
(`src/authoring.ts`). Planning is pure local work — zero host
calls, renders, jobs or writes — and submission stays Rust's
call:

```ts
const descriptor = await sai.descriptor("clock-range");
const plan = await sai.direct(
  {
    operation: "clock-range",
    start: montageFrame(41),
    end: montageFrame(56),
    effectiveRevision: inspected.effectiveRevision,
  },
  descriptor,
);
const derived = plan.withArgs({ end: 60 }); // source preserved
const reading = await sai.submitPlan(plan); // one Rust call
```

- `direct(intent, descriptor)` plans an installed preset
  (`clock-range`, `rehearsal`) against its loaded descriptor.
  The immutable plan carries effective arguments, per-field
  provenance (`intent` vs preset/client defaults), the recipe
  (operation) identity, its version (descriptor revision) and
  the descriptor cache key. Misspelled/unknown fields, missing
  required inputs and descriptor mismatches fail planning with
  `SaiakeraPlanError` before any evaluation.
- `sai.film(intent).scene(...)` composes the long form: each
  `scene()` returns a new immutable builder (source preserved);
  `.plan()` freezes the same root and `.toFilmDocument()`
  compiles a generated `Film`. Conflicting `durationFrames`
  vs interval, duplicate shots, empty intervals and misspelled
  scene fields fail locally; mixed clocks fail at compile time
  through the branded frame types.
- `.look(name)` (SAI-170) derives a builder carrying a named
  look — `dusk` (the existing dry case) or `wet-night` (the
  wet surface style) — without touching the prepared scenes:
  the plan records the look with intent provenance, and Rust
  resolves material and lighting defaults from the shared
  `saiakera::look` descriptor at submission. Unknown names
  fail planning listing the permitted choices. A wet surface
  style is not a rain simulation and carries no measured
  reflections; the Rust resolution reports both as
  unsupported explicitly.
- `submitPlan(plan)` runs clock-range/rehearsal plans through
  the existing typed calls (Rust validates authoritatively);
  film plans compile to documents that Rust validates when
  read through the CLI/MCP film surfaces.

Declared limits: describe cards publish no per-input defaults
today, so effective values are intent fields plus the preset's
declared extras (`seed` for rehearsal) — provenance marks each
field's source honestly instead of inventing defaults. Only
the two installed presets above have submission paths wired;
other operations can be described and called directly, but
planning them through `direct` is not yet offered.

### The orrery preset (`direct({ scene })` and `recipe()`)

The seeded mechanical orrery (SAI-150, Orbe v2.1) is the first
scene preset: one installed descriptor (`ORRERY_DESCRIPTOR`
in `src/orrery.ts`, mirrored from the Rust original and
cross-checked against its generated fixture) drives both
forms, and both expand to the same immutable plan — same
version, root (`orrery`), subject (`sol`), exact `seed`
(`7n` travels as decimal text), resolved defaults with
provenance and source paths, goals, freeze, camera and pivot
anchor:

```ts
const direct = await sai.direct({ scene: "orrery", seed: 7n });
const explicit = sai
  .recipe("orrery", { seed: 7n })
  .hold({ from: local(24), until: local(60) })
  .camera("orbit-rise")
  .plan();
```

The recipe builder is immutable (`.hold`, `.camera`,
`.placeOn`, `.material`, `.param` each return a new builder;
call order cannot change the exported subject) and parameter
values are unit-tagged (`{ value: 1.6, unit: "meter" }`):
unknown recipes, scenes, cameras, anchors, materials and
parameters fail planning offering the permitted choices, and
non-finite, wrong-unit, out-of-range or over-cap values are
rejected before any evaluation. Planning stays pure — the
expanded native document is produced and validated in Rust
from the same descriptor. Runnable offline example:
`node examples/orrery.mjs`.

### The evade-and-fall recipe (`recipe("evade-and-fall")`)

SAI-169 adds one action recipe on the same pattern: a brief
call expands from the installed descriptor
(`EVADE_FALL_DESCRIPTOR` in `src/evade-fall.ts`, mirrored
from the Rust fixture `tests/fixtures/sai169/descriptor.json`)
to the same plan as the explicit recipe form:

```ts
const direct = await sai.direct({
  scene: "rooftop", actor: "Lur", action: "evade-and-fall",
  camera: "bullet-time", look: "wet-night", duration: 6,
  constraints: ["continuous-camera", "natural-body-motion",
                "visible-hands", "grounded-feet", "remain-grounded"],
});
const explicit = sai.recipe("evade-and-fall", { impactWorldFrame: 48 });
```

Unknown scene/actor/action/camera/look/outfit/constraint
terms fail planning naming their permitted choices;
unsupported settings (a duration other than the 6 s fixture,
a rooftop other than the authored 30 m, an impact outside
{44, 48, 52}, a height outside [1.2, 2.2] m) fail precisely.
The plan carries the declared tolerances, the one explicit
film-root binding (rooftop / urban-rooftop / Lur /
evade-and-fall / bullet-time / wet-night) and the capability
absences verbatim: rigid parts only (no skinning), the
outfit is a preset with no cloth simulation, and no planar
cutout mapping is declared — `evadeFallAnchorSupport()`
states the pure-reading anchor support without starting
physics. Runnable offline example:
`node examples/evade-fall.mjs`.

The same recipe is registered in discovery and on the MCP
surface (SAI-191): topic search and targeted describe
resolve `evade-and-fall`, and the one `saiakera_run_recipe`
tool runs it by typed id over the brief intent (or the
explicit parameters above) — never program text. The
result is the closed `saiakera.recipe-result.v1` envelope
wrapping the compact `saiakera.evade-fall.v1` plan facts
(descriptor, resolved intent, beats, hold, orbit, declared
tolerances and capability absences) under the published
`recipe_evade_compact_max_bytes` cap (2048) with zero
encoded images; unknown terms, unsupported settings,
unexpected fields and a stale `expected_revision` refuse
with the same stable codes this SDK mirror raises:

```json
{"recipe_id": "evade-and-fall", "arguments": {"intent": {"scene": "rooftop", "actor": "Lur", "action": "evade-and-fall", "camera": "bullet-time", "look": "wet-night", "duration": 6}}}
```

### Variant batches (`planBatch`, `batchFromAxes`)

Twenty widths of one procedural object are one batch
(SAI-151, Orbe v2.1): the base recipe travels once with an
explicit id per delta. `sai.planBatch(...)` validates the
list locally — duplicate or invalid ids, an empty list and
over-cap lists fail planning with Rust's stable codes — and
`batchFromAxes(...)` builds the same request from a bounded
product of named axes, rejecting an overflowing product
from axis lengths before any identity exists. Generated
axis ids (`width-m3f19999a_height-m3ecccccd`) are identical
to Rust's f32-bit tags. Planning is pure; Rust's
`evaluate_batch` resolves every delta under one shared
budget and returns the bounded summary that
`parseBatchReport` types per item — observations at full
precision (never rounded here), located per-item failures,
aggregate totals and revision-bound detail handles.
Runnable offline example: `node examples/batch.mjs`.

### Camera comparison (`compare`, `findBestTakes`)

Two camera alternatives that respect the director's intent
are one compare (SAI-152, Orbe v2.1): `sai.compare(film,
options)` carries the installed orrery plan once in a single
transport run (`compare -`, plan wire on stdin) and Rust
measures every yaw view over every output sample against
shared resolved worlds — 17 views x 84 samples = 1,428 view
checks over 48 world instants for the published sweep, with
no image encoded. `film.findBestTakes(limit)` delegates
once to `sai.compare` with the plan profile (declared
goals, published yaw axis). Goals are `show-transit` (one
interior occlusion band of 5-12 frames peaking at 10-18 %)
and `clear-subject` (zero occlusion); ranking is absolute
yaw, then signed yaw, then id, so input order and seed
cannot change the picks. The report status is honest:
`review` (one or two qualified picks), `no_match` (complete
evaluation, zero eligible picks) or `incomplete` (coverage
gaps, zero certified picks) — returned as values, while
typed refusals (invalid limit, stale revision, exhausted
budget) keep Rust's stable codes. Runnable example:
`node examples/compare.mjs /path/to/saiakera`.

### Decisive review (`preview`, `inspect`)

Eight decisive images and one reversible correction start
here (SAI-153, Orbe v2.1): `sai.preview(film, options)`
carries the installed orrery plan once in a single
transport run (`review -`, plan wire on stdin) and Rust
returns references by default — the eight event-derived
stills of the original take (0, 13, 19, 23, 24, 42, 60,
83) with image-free events (shot, subject, montage, local,
world, reason, evidence reference), exact coverage that
never claims a full-interval check, and sampling,
projection, encoding and attached-byte counters kept
apart. An explicit ordered `frames` list returns exactly
those stills, deduplicated, with invalid indices refused
before anything is drawn; a small `limit` discloses hidden
events with a `cursor:` continuation. `images` may draw
and encode stills, but payloads are never attached — only
the digest travels. `sai.inspect(ref)` then resolves one
still handle against the retained report as a pure read.
Runnable example: `node examples/review.mjs /path/to/saiakera`.

### Short briefs by lens (`route`)

One-line creative briefs route to one authoring lens —
camera, biped, environment or finish — with one descriptor
to load and one bounded next action (SAI-154, Orbe v2.1):
`sai.route(brief)` is one transport run
(`capabilities --route`) over the same discovery registry
`topic`/`describe` read. The shortest permitted path is
`sai.direct(...)` then `film.findBestTakes(2)` on a known
recipe; a board or selected-render request follows the
link to the `review` descriptor under a filtered topic
(at most five results, 2,048 bytes, both unchanged).
Isolated composition is offered only for a new rule under
a matching cinematic grant. A decision is asked only when
a material constraint is missing (no lens, or a biped
brief naming neither actor nor action); an unavailable
profile is never listed as executable and carries its
native route or a specific limitation instead. Full table
and adoption note for the existing authoring skill:
[`docs/authoring-lenses.md`](../../docs/authoring-lenses.md).
Runnable example: `node examples/lenses.mjs /path/to/saiakera`.

### Authored cameras (`camera(orbit(...))`, `camera(fixed(...))`)

A shot camera with its direction and span declared explicitly
(SAI-149, Orbe v2.1) is one pure compile, no engine call:
`camera(orbit({ from, until, target, yawDeg, radius, height,
easing }))` and `camera(fixed({ target }))` return the
shot-camera body to spread into a `camaras` entry of a
rehearsal document (`{ id: "A", ...body }`). `yawDeg` is
signed — the sign is the direction — so a full revolution
(`±360`) sweeps the whole turn and returns to the start
position instead of collapsing to the shortest endpoint arc;
the endpoints hold outside the `[from, until)` local window.
Height is the eye's vertical offset over the target at the
given horizontal radius; easing is `smooth` (default, always
written) or `suave`. Planning checks only representability
(unknown fields, finite numbers, a non-empty window, a
permitted easing): the one-turn span, radius and elevation
bounds and the sampling itself stay Rust's, reported with
their stable codes when the document is read. Runnable
offline example: `node examples/camera.mjs`.

### Curved rails (`geometry.sweep`, `supports`, `scene.add`)

A handrail that follows a bend starts here (SAI-165, Orbe
v2.1): `geometry.sweep({ profile: circle(meters(0.04)), path })`
plans a bounded profile sweep along a meter path, and
`.supports({ every: meters(1.5) })` derives a NEW rail
carrying supports at travelled arcs 0, 1.5, 3.0, … — the
unsupplemented rail is preserved untouched. `createScene("perimeter").add(rail)`
publishes an immutable root holding the one rail and its
support ids (`rail/support_0`, …); the source scene is
preserved too. Stations depend only on travelled arc
length, so resampling an equivalent path keeps them, and
the end remainder (last support to path end) is exposed on
the rail. Planning rejects non-finite points, a zero-length
segment (located at `path[i]`) and non-positive pitches
before any evaluation; `rail.toRecipeDocument()` compiles
to the exact procedural document Rust resolves — where
parallel-transport framing (no flips at bends,
inflections or vertical tangents), flat end caps, cusps
and budgets are enforced authoritatively and the mesh is
built. Runnable example: `node examples/rail.mjs`.

### Mounting plates (`geometry.plate`)

A plate with a clean through-hole starts here (SAI-166):
`geometry.plate({ size: [meters(0.6), meters(0.26)], thickness: meters(0.05), hole: { center: holeCenter(meters(0.12), meters(0)), radius: meters(0.035) } })`
plans a centered rectangular plate whose circular hole cuts
through both faces; the plate is immutable, its inputs are
copied, and `holeAnchorId` (`plate/hole_center`) names the
stable anchor Rust generates at the hole axis mid-thickness.
Planning rejects non-finite or non-positive dimensions and a
hole that touches or crosses an edge (located by its
clearance in meters) before any evaluation;
`plate.toRecipeDocument()` compiles to the exact procedural
document Rust's plate operation consumes — where tangency,
invalid radii, blind cuts, budgets and the triangulated caps
are enforced authoritatively and the closed solid is built.
Runnable example: `node examples/plate.mjs`.

### Editable storyboard (`board`, `editCaption`, `undoCaption`)

The same eight events arranged as a printable board
(SAI-177, Orbe v2.1): `sai.board(film, options)` carries
the installed orrery plan once in a single transport run
(`storyboard -`, plan wire on stdin) and Rust returns the
image-free manifest with zero encodes — per panel the
shot, subject, event, reason, declared camera, action,
exact shot duration, optional caller-declared `dialogue`
(keyed by event id) and the source revision, in SAI-153
order. `sai.editCaption(panel, caption, boardRevision)`
and `sai.undoCaption(boardRevision)` then mirror Rust's
caption edits locally over the retained board: same
checks and stable codes (`stale_board_revision`,
`invalid_caption`, `unknown_panel`, `nothing_to_undo`),
only the edited panel and the page invalidate, camera,
pose and still keys survive, and editing approves no
take. Materializing stills and exporting the printable
page stay with the host session and the `storyboard`
CLI (`storyboard REQUEST.json OUTPUT.html`); no payload
travels through this client.
Runnable example: `node examples/storyboard.mjs /path/to/saiakera`.

### Finish visibility (`finishVisibility`)

Whether the native finish changed subject visibility at
the same shot samples (SAI-192), over the installed
opaque rail fixture: `sai.finishVisibility(options)`
carries one typed request (per-sample `finishPlacements`
of `absent`/`rear`/`front`, `revision`, `material`,
`tolerancePct`, `requiredSamples`, declared
`transparent`/`blur` effects, `stylePreference`) in a
single transport run (`finish -`, request on stdin) and
Rust returns the judged report — baseline/finish
verdicts, divergences with both evidence references,
per-frame counts, the full attributed evidence keys and
the Director summary. The same request runs through the
CLI and the `finish-visibility` MCP recipe, so verdicts,
counts, keys and rejection codes are identical on every
transport; refusals keep Rust's stable code (for example
`incomplete_finish_attribution` for an empty revision).
Eight measured samples against a declared
`requiredSamples: 84` stay uncovered and uncertified.
Runnable example: `node examples/finish.mjs /path/to/saiakera`.

## Seeds

Rust seeds are `u64`; a JavaScript number rounds everything
past 2^53 (9007199254740993 becomes ...992). Seeds therefore
travel as `bigint` and decimal text (`src/seed.ts`):
`seedFromNumber` rejects unsafe numbers instead of rounding,
`seedToWire` renders `--seed=N`, and engine output is shielded
before `JSON.parse` so `appearance.semilla` reads back digit
for digit via `reportSeed`.

## Generated types and contract check

After any Rust contract change:

```bash
node scripts/generate-types.mjs --binary /path/to/saiakera
node scripts/check-contracts.mjs --binary /path/to/saiakera --self-test
```

The check regenerates the types from the live schemas and
requires a byte-identical match, a matching schema
fingerprint, the same limits vocabulary and the same
clock-range signature. `--self-test` proves the catcher by
mutating a schema copy in memory. On mismatch it exits 1 and
prints the compatibility action: regenerate, review the diff
as a contract change, update fixtures/tests, then re-check.

Local render jobs (SAI-159) ride the same transport, one run
per call, against a host-fixed jobs store directory
(`jobsDir` at construction or per call):

```ts
const submitted = await sai.submitJob(
  {
    idempotencyKey: "take-1",
    baseRevision: "revision-puerto-v1",
    backend: "fake-render-v1", // or "cpu-render-v1" for a real local render
    input: { frame: 72, count: 960, fps: 24, endCm: 550 },
    quota: { amount: 120, unit: "frames" },
    expiresOn: "2026-12-31",
  },
  { run: true, client: "alice", cap: { amount: 1000, unit: "frames" } },
);
const status = await sai.jobStatus(submitted.job.jobId, { client: "alice" });
const cancelled = await sai.cancelJob(submitted.job.jobId, "too_late", { client: "alice" });
```

Submission binds base revision, backend, input digest and
quota to one stable job id: replaying the same intention
returns the existing job, and a changed input under the same
idempotency key throws with Rust's `idempotency_conflict`.
States are `accepted`, `running`, `unknown`, `cancelled`,
`failed` and `complete`; publication is atomic with a verified
digest, a bounded-expiry handle and a matching receipt. A
grant held for status alone (another `client` is not the
owner) can never cancel. No remote or paid call occurs.

## ComfyUI catalog discovery (SAI-227)

Two read-only calls page through the adopted local ComfyUI
node/model catalog without ever loading the whole catalog
into one answer:

```ts
const page = await sai.comfyCatalogSearch({
  query: "sampler",
  kind: "node",
  limit: 20,
  requiredModels: ["v1-5-pruned-emaonly.safetensors"],
  authorized: ["KSampler"],
});
const card = await sai.comfyCatalogDescribe("KSampler", {
  expectedRevision: page.catalog_revision,
});
```

Each report carries the canonical `catalog_revision`
(blake3 of the sorted server document); a mismatched
`expectedRevision` throws with Rust's `comfy_catalog_stale`.
Presence axes stay separate per resource — `declared`,
`observed`, `installed`, `obtainable`, `compatible`,
`verified` (always false from presence alone) and
`authorized` — missing model/node/node-package requirements
arrive as bounded `diagnostics`, and unknown custom
node/input/output types are preserved verbatim. The MCP
mirror is `saiakera_discover` with `comfy_catalog_search` /
`comfy_catalog_describe` over the host-fixed endpoint.

## Comfy workflow composition and prompt validation (SAI-228)

Compose immutable graphs with named, typed ports — authoring
never executes anything:

```ts
import { ComfyGraphBuilder, textToImageGraph } from "@saiakera/sdk";

let b = ComfyGraphBuilder.fromBindings()
  .addNode("4", "CheckpointLoaderSimple", { ckpt_name: "pinned.safetensors" });
b = b.addNode("6", "CLIPTextEncode", {
  text: "a red cube",
  clip: b.node("4").output("clip"),
});
const graph = b.build(); // frozen; requirements beside it
const report = await sai.comfyValidatePrompt("workflow.json", {
  expectedRevision: graph.catalogRevision,
});
const submitted = await sai.comfySubmitImage(
  {
    workflowJson: graph.workflowJson(),
    prompt: "a red cube",
    model: "pinned.safetensors",
    seed: 42n,
    idempotencyKey: "cube-1",
    expiresOn: "2026-12-31",
  },
  { jobsDir: "./jobs" },
);
```

Bindings generate from the pinned observed catalog
(`scripts/generate-comfy-bindings.mjs`; `--check` fails on
drift) under its Rust catalog revision; `addNodeDynamic`
validates against live describe cards instead, and
`addNodeRaw` preserves an unobserved custom class verbatim
with `unknown` requirements. Seeds are exact `bigint` at
graph level (`workflowJson()` emits raw decimal tokens);
the v1 job submission path still caps seeds at
`0..=65535` in the seed's own generative field — declared,
never rounded, and independent of the cinematic `frame`
clock (SAI-252; legacy inputs without the field keep the
reading `seed <- frame` in the media backend only). The typed
submission seams enforce that cap before sending:
`comfySubmitImage` throws the stable `seed_out_of_range` and
`comfyRecipePlan` `comfy_recipe_invalid_request` locally,
with zero transport runs, while exact u64 seeds stay valid
for graph authoring and validation (`executableSeed`/
`EXECUTABLE_SEED_MAX` in `src/seed.ts` name the executable
contract; `ExecutableSeed` is a branded type there, so a
plain `Seed` does not type-check as one). See
`examples/comfy-workflow.mjs` for a runnable consumer.

## Comfy blueprint import and composition (SAI-229)

Import API prompts and visual (frontend) workflow JSON
separately — sources preserved verbatim, supported subgraphs
expanded, no frontend runtime and no execution:

```ts
import {
  comfySchemaSetFromObjectInfo,
  importVisualWorkflow,
  importApiPrompt,
  composeBlueprints,
} from "@saiakera/sdk";

const schemas = comfySchemaSetFromObjectInfo(revision, objectInfoDocument);
const blueprint = importVisualWorkflow(visualDocument, schemas);
const composed = composeBlueprints("left", left, "right", right, [
  {
    from_fragment: "left",
    from_port: "6#0",
    to_fragment: "right",
    to_node_id: "3",
    to_input: "positive",
  },
], schemas);
// composed.prompt is an ordinary API graph: submit it unchanged.
```

Visual widgets map in served schema order (the generated
bindings are alphabetical and are not a widget order);
reroutes pass through the upstream conversion, and
`definitions.subgraphs` instances expand under stable
`"<instance>/<inner>"` ids with promoted widgets fed
directly. Unsupported frontend-only behavior (muted or
bypassed nodes, App Mode bindings, group nodes, unbound
subgraph ports) throws with Rust's stable
`comfy_blueprint_*` codes — fields are never dropped
silently, and classified presentation fields are named as
`unknown` diagnostics while the source keeps them.
Composition remaps ids stably (`"<fragment>/<original>"`),
records the map, and retains both sources with the merged
dependency manifest. Pure-TS records carry empty digests
(blake3 is Rust-computed, the SAI-228 precedent); the CLI
methods below publish the real ones:

```ts
const record = await sai.comfyBlueprintImport("workflow.json", {
  kind: "visual",
  catalogPath: "object-info.json",
});
const merged = await sai.comfyBlueprintCompose("left.json", "right.json", {
  names: ["left", "right"],
  connections: [/* ComfyBlueprintConnection[] */],
  catalogPath: "object-info.json",
});
```

See `examples/comfy-blueprint.mjs` for a runnable consumer.
Fixtures live in `fixtures/comfy-visual-workflow.json` and
`fixtures/comfy-blueprint.json`.

## Versioned media recipes (SAI-231)

A recipe is a typed, versioned parameterization of the
comfy-image capability — the two stay named apart
(`capability` vs `recipe_id`/`recipe_version`) in every
report. The shipped `character-portrait` v1 recipe turns a
short semantic request into a portrait over the approved
built-in workflow:

```ts
import { portraitRecipeRequest } from "@saiakera/sdk";

const request = portraitRecipeRequest({
  prompt: "portrait of a lighthouse keeper at dawn",
  model: "pinned.safetensors", // a checkpoint the server catalogs
  seed: 7,
});
const described = await sai.comfyRecipeDescribe({ catalogNone: true });
// described.recipe: typed inputs/outputs, template digest,
// declared requirements, paid classes; described.readiness:
// ready/blocked/unknown under the observed catalog.
const plan = await sai.comfyRecipePlan(request, { catalogPath: "object-info.json" });
// plan: declarative, digest-bound (plan_digest), with the
// bound workflow and saiakera.comfy-graph-requirements.v1.
```

`comfyRecipePlan` refuses a missing model
(`comfy_model_missing`), a stale expected revision
(`comfy_prompt_stale`) and an unauthorized paid node class
(`comfy_recipe_paid_node_unauthorized`) before compiling
anything. Execution stays a separate, gated step over the
exact plan file `media recipe plan` emitted (a plan object
round-tripped through JSON here loses exact-number typing
and Rust refuses it at decode):

```ts
const ran = await sai.comfyRecipeRun("portrait-plan.json", {
  idempotencyKey: "portrait-1",
  expiresOn: "2026-12-31",
}, { jobsDir: "/path/to/jobs-store" });
// ran.recipe: { recipeId, recipeVersion, capability, planDigest }
// ran.job / ran.handle / ran.receipt / ran.comfy: the job contract's evidence
```

A stale or unauthorized plan throws from Rust before any
store write or submission. The same describe/plan reports
publish through MCP discovery (`comfy_recipe_describe` /
`comfy_recipe_plan` fields over the host-fixed endpoint);
execution stays on these CLI-backed job transports. See
`examples/comfy-recipe.mjs` for a runnable consumer.

Note: `describe` reports availability under the current grant.
In a CLI build without the `mcp` feature the clock-range card
is present with full inputs and limits but `available: false`
(the MCP mirror needs the feature); the CLI `clock-range`
command itself works in every build, and this SDK calls it.

## Development

```bash
tsc -p tsconfig.json                                   # build dist/
tsc -p tsconfig.check.json                             # fixtures (positive + negative)
node scripts/check-contracts.mjs --binary <bin> --self-test
SAIKERA_BIN=<bin> node --test test/*.test.mjs          # unit + real-binary + clean-consumer
./scripts/gates.sh lane sdk                            # from the repo root; builds the binary too
```
