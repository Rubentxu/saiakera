# SAI-174 — Real agent effort per accepted procedural shot (measurement report)

Revision measured: `cbba08c7b301dde2387c009cafac43c9608bb454`. Oracle binary record: `target/release/saiakera`.

## Reproducible commands

```text
cargo build --release --locked --features mcp,opensandbox --bin saiakera
cargo run --release --locked --features opensandbox --example sai174_measure -- \
  --oracle --bin target/release/saiakera --rounds 2 --out target/sai174-oracle.json
SAI157_OPENSANDBOX_ENDPOINT=http://127.0.0.1:18099 \
  cargo run --release --locked --features opensandbox --example sai174_measure -- \
  --oracle --live --bin target/release/saiakera --out target/sai174-oracle.json
cargo test --release --locked --features mcp,opensandbox --test sai174_oracle -- --nocapture
cargo run --release --locked --features opensandbox --example sai174_measure -- \
  --report --oracle-file target/sai174-oracle.json --model-dir target/sai174-model \
  --tokens-file target/sai174-model-tokens.json \
           --out-doc docs/sai174-measurement.md
```

Tokens: no per-run token telemetry was exposed by the runtime for these runs; every token field below is NOT_RUN and no byte-to-token estimate was made. Bytes are never equated with tokens.

## Deterministic oracle (scripted driver, no model)

| Route | Brief | Kind | n | Accepted | Failed | Incapable | NOT_RUN | Turns med (range) | Req B med | Resp B med | Elapsed ms range | Host ops | Enc | Images |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| mcp-direct | actor | cold | 2 | 2 | 0 | 0 | 0 | 3 (3..3 (n=2)) | 376 | 4505 | 0..2 (n=2) | 1 | 0 | 0 |
| mcp-direct | actor | warm | 2 | 2 | 0 | 0 | 0 | 1 (1..1 (n=2)) | 376 | 4505 | 0..0 (n=2) | 1 | 0 | 0 |
| mcp-direct | clock | cold | 2 | 2 | 0 | 0 | 0 | 2 (2..2 (n=2)) | 210 | 2223 | 0..0 (n=2) | 2 | 0 | 0 |
| mcp-direct | clock | warm | 2 | 2 | 0 | 0 | 0 | 1 (1..1 (n=2)) | 210 | 2223 | 0..0 (n=2) | 2 | 0 | 0 |
| mcp-direct | orbe | cold | 2 | 2 | 0 | 0 | 0 | 3 (3..3 (n=2)) | 183 | 4379 | 30971..34454 (n=2) | 1 | 0 | 0 |
| mcp-direct | orbe | warm | 2 | 2 | 0 | 0 | 0 | 1 (1..1 (n=2)) | 183 | 4379 | 27052..33447 (n=2) | 1 | 0 | 0 |
| recipe | actor | cold | 2 | 2 | 0 | 0 | 0 | 2 (2..2 (n=2)) | 376 | 4505 | 0..1 (n=2) | 1 | 0 | 0 |
| recipe | actor | warm | 2 | 2 | 0 | 0 | 0 | 1 (1..1 (n=2)) | 376 | 4505 | 0..0 (n=2) | 1 | 0 | 0 |
| recipe | clock | cold | 2 | 0 | 0 | 2 | 0 | 1 (1..1 (n=2)) | 126 | 2709 | 13..20 (n=2) | 0 | 0 | 0 |
| recipe | clock | warm | 2 | 0 | 0 | 2 | 0 | 1 (1..1 (n=2)) | 126 | 2709 | 10..18 (n=2) | 0 | 0 | 0 |
| recipe | orbe | cold | 2 | 2 | 0 | 0 | 0 | 2 (2..2 (n=2)) | 183 | 4379 | 24696..36818 (n=2) | 1 | 0 | 0 |
| recipe | orbe | warm | 2 | 2 | 0 | 0 | 0 | 1 (1..1 (n=2)) | 183 | 4379 | 25759..28677 (n=2) | 1 | 0 | 0 |
| ts-sandbox | actor | cold | 2 | 0 | 0 | 2 | 0 | 1 (1..1 (n=2)) | 73 | 2416 | 48..77 (n=2) | 1 | 0 | 0 |
| ts-sandbox | actor | warm | 2 | 0 | 0 | 2 | 0 | 1 (1..1 (n=2)) | 73 | 2416 | 49..66 (n=2) | 1 | 0 | 0 |
| ts-sandbox | clock | cold | 2 | 0 | 0 | 2 | 0 | 1 (1..1 (n=2)) | 73 | 2416 | 60..88 (n=2) | 1 | 0 | 0 |
| ts-sandbox | clock | warm | 2 | 0 | 0 | 2 | 0 | 1 (1..1 (n=2)) | 73 | 2416 | 60..90 (n=2) | 1 | 0 | 0 |
| ts-sandbox | orbe | cold | 2 | 0 | 2 | 0 | 0 | 4 (4..4 (n=2)) | 1134 | 7220 | 12645..12866 (n=2) | 8 | 0 | 0 |
| ts-sandbox | orbe | warm | 2 | 0 | 2 | 0 | 0 | 4 (4..4 (n=2)) | 1134 | 7220 | 11898..14300 (n=2) | 8 | 0 | 0 |

Percentiles are not estimated: small samples are reported as ranges with n. Bytes are transport bytes, never tokens.

## Discovery and startup (oracle, separate lines)

| Route | Brief | Kind | n | Discovery req B med | Discovery resp B med | Startup med ms |
|---|---|---|---|---|---|---|
| mcp-direct | actor | cold | 2 | 259 | 13856 | 6 |
| mcp-direct | actor | warm | 2 | 0 | 0 | 6 |
| mcp-direct | clock | cold | 2 | 100 | 725204 | 5 |
| mcp-direct | clock | warm | 2 | 0 | 0 | 5 |
| mcp-direct | orbe | cold | 2 | 258 | 13754 | 3 |
| mcp-direct | orbe | warm | 2 | 0 | 0 | 3 |
| recipe | actor | cold | 2 | 132 | 2143 | 4 |
| recipe | actor | warm | 2 | 0 | 0 | 4 |
| recipe | clock | cold | 2 | 0 | 0 | 3 |
| recipe | clock | warm | 2 | 0 | 0 | 3 |
| recipe | orbe | cold | 2 | 131 | 3757 | 2 |
| recipe | orbe | warm | 2 | 0 | 0 | 2 |
| ts-sandbox | actor | cold | 2 | 0 | 0 | NOT_RUN |
| ts-sandbox | actor | warm | 2 | 0 | 0 | NOT_RUN |
| ts-sandbox | clock | cold | 2 | 0 | 0 | NOT_RUN |
| ts-sandbox | clock | warm | 2 | 0 | 0 | NOT_RUN |
| ts-sandbox | orbe | cold | 2 | 0 | 0 | NOT_RUN |
| ts-sandbox | orbe | warm | 2 | 0 | 0 | NOT_RUN |

Live sandbox startup (cold-start latency, separate from run duration) is in the live lines below; offline broker cells report startup NOT_RUN_OFFLINE_BROKER.

## Model runs (same runtime model as driver-agent on every route)

| Route | Brief | Kind | n | Accepted | Failed | Incapable | NOT_RUN | Turns med (range) | Req B med | Resp B med | Elapsed ms range | Host ops | Enc | Images |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|

Percentiles are not estimated: small samples are reported as ranges with n. Bytes are transport bytes, never tokens.

Model evidence: NOT_RUN — no driver JSONL was found in the model directory for this regeneration. Historical SAI-174 model numbers are not reproduced here because the raw evidence files are not in this repository checkout; no model run was invented for this report.

## Acceptance gates (predeclared, observable)

- `clock` (non-visual): accepted iff read worlds for montage [41,56) equal [41,42,42,42,42,42,42,42,42,42,42,42,42,42,43], the single pause is [42,54) at world 42 shot B, and no image is attached (`images_attached == 0`). Protected cue: the world/pause sequence itself. Renders on this brief: 0 by gate.
- `orbe` (visual): accepted iff status is `review`, exactly 2 picks are returned and `images_encoded == 0`. Protected cue recorded per run: internal `projections` (oracle gate value 1428 = 17 views x 84). Guarantee not observed on benchmark routes: face/hands visibility on [36,84) — measured only by the separate AC6 conformance case; recorded here as an unobserved guarantee alongside cost.
- `actor` (visual): accepted iff hold is [36,84), actor is Lur and `images_encoded == 0`. Protected cue recorded per run: `constraints[0]` in the outcome (first declared constraint). Guarantee not observed on benchmark routes: face/hands visibility on [36,84) — AC6 conformance only; recorded here as an unobserved guarantee alongside cost.
- `ac6` conformance (not a benchmark brief): 6+2 policy parity vs trusted host replay; never an acceptance counted for any route above.

## Cost per accepted outcome (failures included)

| Route | Brief | Source | Attempts | Accepted | Elapsed ms total | ms per accepted | Bytes (req+resp+discovery) per accepted | Outcome |
|---|---|---|---|---|---|---|---|---|
| mcp-direct | actor | oracle | 4 | 4 | 3 | 1 | 11938 | accepted |
| mcp-direct | clock | oracle | 4 | 4 | 2 | 0 | 365085 | accepted |
| mcp-direct | orbe | oracle | 4 | 4 | 125924 | 31481 | 11568 | accepted |
| recipe | actor | oracle | 4 | 4 | 2 | 0 | 6018 | accepted |
| recipe | clock | oracle | 4 | 0 | 61 | undefined | undefined | no accepted outcome (never divided) |
| recipe | orbe | oracle | 4 | 4 | 115950 | 28987 | 6506 | accepted |
| ts-sandbox | actor | oracle | 4 | 0 | 240 | undefined | undefined | no accepted outcome (never divided) |
| ts-sandbox | clock | oracle | 4 | 0 | 297 | undefined | undefined | no accepted outcome (never divided) |
| ts-sandbox | orbe | oracle | 4 | 0 | 51708 | undefined | undefined | no accepted outcome (never divided) |

Sources are never pooled: oracle rows are scripted-driver measurements and model rows are same-runtime-model attempts; conformance (AC6) attempts appear nowhere in this table.

## Token telemetry (model runs, genuine per-call records)

NOT_RUN — no per-run telemetry was joined by `attempt_id`; every token field in this report is NOT_RUN. Legacy telemetry rows without an `attempt_id` are never joined positionally (see join health below).

## Attempt join and denominator segregation (SAI-199)

- Join by `attempt_id` only: joined = 0 run(s); missing telemetry = 0; runs without `attempt_id` (legacy, unjoinable) = 0; duplicate model `attempt_id` values = 0; duplicate telemetry `attempt_id` values (ambiguous, unjoined) = 0; legacy telemetry rows without `attempt_id` (never joined) = 0; orphan telemetry rows = 0.
- Conformance attempts excluded from every benchmark denominator, token median, cost row and ranking: 0 model-file attempt(s) in this regeneration (AC6 offline case and any live AC6 lines are segregated by `cell_class`/`brief`, structurally, not by convention). Oracle attempts never add model successes and never enter route ranking.
- Historical evidence without `attempt_id` is preserved raw in the tables above with NOT_RUN tokens; it is re-joined only if a safe `attempt_id` mapping is supplied. No positional fallback join is performed.

## AC6 — six-plus-two conformance case (separate denominators)

- Verdict (offline broker vs trusted host replay): **PASS**
- Parity: search spaces batch1/batch2 equal = true/true, picks equal = true, evidence refs equal = true (8 refs)
- Bake: same content digest = true, additional physics steps = 0 (steps_taken 95 -> 95, source "DirectedFallback { missing_capability: \"backend_disabled\", solver_feature: \"rapier-backend\" }")
- Aggregate work: 1 outer invocation(s), 2 inner compare(s), 8 variants, 864 view checks batch1, 288 batch2, pause pairs 384, part observations 1152, images returned 0
- Face/hands on [36,84) (threshold 0.25): hard-accepted = Array []; genuine miss = true

## AC verdicts (clause by clause)

- AC1 (same briefs/model/tools/criteria/budget, alternating, cold/warm labelled, failures and n retained): oracle matrix complete in the tables above; model cells = 0 run(s). Verdict: PASS for the oracle matrix; model coverage as tabled.
- AC2 (telemetry tokens, turns, corrective prompts, internal calls, I/O bytes, successes, elapsed, total cost per accepted incl. failures): tokens clause **NOT_RUN (no per-run telemetry exposed; clause cannot be evaluated, nothing estimated)**; all other quantities are tabled from recorded runs. Bytes are not equated with tokens.
- AC3a (50% input-token reduction): **NOT_RUN (no per-run telemetry exposed; clause cannot be evaluated, nothing estimated)**.
- AC3b (median <= 2 turns on compound tasks): NOT_RUN (no model runs on compound briefs). Scripted-oracle turns are driver steps, not model turns, and are not used for this clause.
- AC3c (parity of all hard constraints): per-brief acceptance in the tables; a route with no accepted outcome on a brief is recorded as such, never averaged away.
- AC3d (only recommend a route that preserves quality and improves observed cost): see Recommendation; it rests only on measured turns/calls/bytes/time/parity.
- AC4 (compact comparison + reproducible commands; missing measurements NOT_RUN): this document; NOT_RUN is written inline wherever a quantity was not measured.
- AC5 (discovery and sandbox startup separate; repeated ops and generated images counted even on handle-only replies; unmeasured baseline explicit): discovery exchanges and cold-start latencies are separate lines/fields; internal counters are tabled per run including handle-only TS replies; incapable cells keep an explicit baseline of zero accepted outcomes with the measured reason.
- AC6: see the conformance section above (kept out of the three denominators).
- AC7 (per accepted outcome: host ops, variants, unique world samples, projections, encodes, attached bytes, repeated physics; retries and handle-only replies attributed): fields in the oracle/model records and the cost table; repeated physics = 0 on every compare/recipe path measured (no physics step exists outside the one-time prepared bake, whose steps_taken delta across AC6 routes is 0).

## Recommendation (measured basis only)

BLOCKED — no route recommendation: no model benchmark attempt was accepted on any brief, so cost per accepted outcome is undefined for every route.

## Limits

- Small samples: ranges with n are reported; p50/p95 are not estimated from n<20 runs and no percentile is claimed.
- Wall times are single-host measurements under whatever load the host carried.
- The TS route's default grant profile (±180° yaws) is a deployment fact (SAI-158); its orbe outcome measures that profile, not every configurable profile.
- Model-driver turns and corrective prompts are driver-declared counts from the runtime subagent sessions; transport bytes are harness-counted.
- No private scenes, private reasoning or credentials were collected; no external spending occurred.
