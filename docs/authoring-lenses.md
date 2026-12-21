# Short briefs by lens (SAI-154, Orbe v2.1)

One short creative brief routes to **one lens**, loads **one
descriptor** and takes **one bounded next action**. Routing
is product-owned discovery vocabulary over the same
operation registry every surface publishes
(`saiakera::discovery`) — no separate skill, catalog or
vocabulary to install.

```bash
saiakera capabilities --route "orbit around the orrery and show the transit"
saiakera capabilities --route "put a person in the shot"
saiakera capabilities --route "add lens flare and rain reflections to the finish"
```

```ts
const orbit = await sai.route("orbit around the orrery and show the transit");
// { lens: "camera", operation: "compare", path: "direct", decision_required: false }
const card = await sai.describe(orbit.descriptor); // exactly one descriptor
```

## The four lenses

| Lens | Descriptor | Shortest permitted path | When it is not callable |
|---|---|---|---|
| `camera` | `compare` (`review` for a board or selected render) | `sai.direct({ scene: "orrery", seed: 7n })`, then `film.findBestTakes(2)` | — (plan wire travels as data in every build) |
| `biped` | `rehearsal` | Name the actor and its action, then measure the Assembly with `modules` | Schema without `rig`: measure a rig-free static instance; declare a rig and clip for the articulated pose |
| `environment` | `cinematic-compose-preview` | Preview the composed background from the fixed catalog pair | No `mcp` feature: compose with `saiakera cinematic PROJECT.json COMPOSITION.json OUTPUT.json` |
| `finish` | `look` | `sai.film(intent).scene(...).look("wet-night").plan()` | Lens flare, rain simulation and measured reflections: named limitation plus the native wet-night surface route |

A board or selected-render request follows the capability
link from the camera lens to `review` (decisive stills are
evidence about a take, not a new camera search):

```ts
const board = await sai.route("show a board of the selected render");
const topic = await sai.topic("board selected render"); // <= 5 results, <= 2048 bytes
const card = await sai.describe(board.descriptor); // the review card, only
```

A new rule under a matching grant is the one exception to
the direct path: `path: "isolated-composition"` appears
only when the brief asks for a new/custom rule **and** the
grant fixed a cinematic catalog and composition. Without
that grant the direct route stays permitted and the answer
names the missing grant (`composition_limitation`).

## Decisions: asked only when material

`decision_required: true` appears in exactly two cases:

- no lens matches the brief (`"zzqxwobble"`): the answer
  asks which lens changes — guessing would route wrong;
- a biped brief that does not name both the actor and the
  action (`"put a person in the shot"`): the answer asks
  *"Which actor, doing what action?"* and nothing else
  runs — no catalog fetch, no upload, no repeated
  conversation. Answer once (`"the actor walks across the
  yard"`) and the same brief routes on.

Routine revisions never ask: a derived plan edits one
parameter and preserves the source (see the reversible
edit in the example below).

## Budgets preserved

Routing reuses the SAI-144 topic budgets unchanged:
`topic_max_results: 5`, `topic_max_bytes: 2048`. A route
answer advertises both and stays within the byte budget
for any brief (the echoed brief is truncated). Unavailable
profiles are reported with `available: false` and a reason
— never listed as executable — and a missing capability
carries `missing_capabilities` plus the native route.

## Runnable example

```bash
node examples/lenses.mjs /path/to/saiakera   # from sdk/typescript, after npm run build
```

It runs the three fresh prompts above against the
installed binary, expands the orbit brief through
`sai.direct(...)` (equal to the explicit
`sai.recipe("orrery", ...)` expansion, with descriptor
defaults visible), takes two picks with
`film.findBestTakes(2)`, and makes one reversible edit
(`sun_radius` → 0.6 m on a derived plan; the original plan
keeps the descriptor default).

## Adoption note for the existing authoring skill

For `saiakera-authoring` (agent-skills repository): route
the opening brief with `sai.route(brief)` (CLI:
`saiakera capabilities --route BRIEF`) before loading any
descriptor. Load only the returned descriptor, follow the
single `next_action`, and ask the user only when
`decision_required` is true. Keep operation and lens names
exactly as published here — one vocabulary across CLI, SDK,
MCP and skill. External skill text stays with that
repository's owner; this note is the product-side contract
it links to. No additional skill installation is needed or
offered.
