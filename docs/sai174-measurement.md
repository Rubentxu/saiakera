# SAI-174 — Real agent effort per accepted procedural shot (measurement report)

Revision measured: `9ef918fca39f5612d25906c5af6a73287ebf6723`. Oracle binary record: `/var/mnt/DiscoChino2-fast/cargo-targets/release/saiakera`.

## Reproducible commands

```text
cargo build --release --locked --features mcp,opensandbox --bin saiakera
cargo run --release --locked --features opensandbox --example sai174_measure -- \
  --oracle --bin target/release/saiakera --rounds 3 --out target/sai174-oracle.json
SAI157_OPENSANDBOX_ENDPOINT=http://127.0.0.1:18099 \
  cargo run --release --locked --features opensandbox --example sai174_measure -- \
  --oracle --live --bin target/release/saiakera --rounds 3 --out target/sai174-oracle.json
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
| cli | actor | cold | 3 | 0 | 0 | 3 | 0 | 1 (1..1 (n=3)) | 44 | 1143 | 12..13 (n=3) | 0 | 0 | 0 |
| cli | actor | warm | 3 | 0 | 0 | 3 | 0 | 1 (1..1 (n=3)) | 44 | 1143 | 11..12 (n=3) | 0 | 0 | 0 |
| cli | clock | cold | 3 | 3 | 0 | 0 | 0 | 2 (2..2 (n=3)) | 92 | 1677 | 2..2 (n=3) | 2 | 0 | 0 |
| cli | clock | warm | 3 | 3 | 0 | 0 | 0 | 1 (1..1 (n=3)) | 92 | 1677 | 2..2 (n=3) | 2 | 0 | 0 |
| cli | orbe | cold | 3 | 0 | 0 | 3 | 0 | 1 (1..1 (n=3)) | 43 | 968 | 11..12 (n=3) | 0 | 0 | 0 |
| cli | orbe | warm | 3 | 0 | 0 | 3 | 0 | 1 (1..1 (n=3)) | 43 | 968 | 11..12 (n=3) | 0 | 0 | 0 |
| mcp-direct | actor | cold | 3 | 3 | 0 | 0 | 0 | 3 (3..3 (n=3)) | 376 | 4505 | 0..0 (n=3) | 1 | 0 | 0 |
| mcp-direct | actor | warm | 3 | 3 | 0 | 0 | 0 | 1 (1..1 (n=3)) | 376 | 4505 | 0..0 (n=3) | 1 | 0 | 0 |
| mcp-direct | clock | cold | 3 | 3 | 0 | 0 | 0 | 2 (2..2 (n=3)) | 210 | 2223 | 0..0 (n=3) | 2 | 0 | 0 |
| mcp-direct | clock | warm | 3 | 3 | 0 | 0 | 0 | 1 (1..1 (n=3)) | 210 | 2223 | 0..0 (n=3) | 2 | 0 | 0 |
| mcp-direct | orbe | cold | 3 | 3 | 0 | 0 | 0 | 3 (3..3 (n=3)) | 183 | 4379 | 19883..19912 (n=3) | 1 | 0 | 0 |
| mcp-direct | orbe | warm | 3 | 3 | 0 | 0 | 0 | 1 (1..1 (n=3)) | 183 | 4379 | 19843..20100 (n=3) | 1 | 0 | 0 |
| recipe | actor | cold | 3 | 3 | 0 | 0 | 0 | 2 (2..2 (n=3)) | 376 | 4505 | 0..0 (n=3) | 1 | 0 | 0 |
| recipe | actor | warm | 3 | 3 | 0 | 0 | 0 | 1 (1..1 (n=3)) | 376 | 4505 | 0..0 (n=3) | 1 | 0 | 0 |
| recipe | clock | cold | 3 | 0 | 0 | 3 | 0 | 1 (1..1 (n=3)) | 126 | 3589 | 9..10 (n=3) | 0 | 0 | 0 |
| recipe | clock | warm | 3 | 0 | 0 | 3 | 0 | 1 (1..1 (n=3)) | 126 | 3589 | 7..7 (n=3) | 0 | 0 | 0 |
| recipe | orbe | cold | 3 | 3 | 0 | 0 | 0 | 2 (2..2 (n=3)) | 183 | 4379 | 19873..20219 (n=3) | 1 | 0 | 0 |
| recipe | orbe | warm | 3 | 3 | 0 | 0 | 0 | 1 (1..1 (n=3)) | 183 | 4379 | 19824..20350 (n=3) | 1 | 0 | 0 |
| ts-sandbox | actor | cold | 3 | 0 | 0 | 3 | 0 | 1 (1..1 (n=3)) | 73 | 2911 | 61..63 (n=3) | 1 | 0 | 0 |
| ts-sandbox | actor | warm | 3 | 0 | 0 | 3 | 0 | 1 (1..1 (n=3)) | 73 | 2911 | 61..63 (n=3) | 1 | 0 | 0 |
| ts-sandbox | clock | cold | 3 | 0 | 0 | 3 | 0 | 1 (1..1 (n=3)) | 73 | 2911 | 62..63 (n=3) | 1 | 0 | 0 |
| ts-sandbox | clock | warm | 3 | 0 | 0 | 3 | 0 | 1 (1..1 (n=3)) | 73 | 2911 | 62..63 (n=3) | 1 | 0 | 0 |
| ts-sandbox | orbe | cold | 3 | 0 | 3 | 0 | 0 | 4 (4..4 (n=3)) | 1134 | 7715 | 9610..9655 (n=3) | 8 | 0 | 0 |
| ts-sandbox | orbe | warm | 3 | 0 | 3 | 0 | 0 | 4 (4..4 (n=3)) | 1134 | 7715 | 9580..9660 (n=3) | 8 | 0 | 0 |

Percentiles are not estimated: small samples are reported as ranges with n. Bytes are transport bytes, never tokens.

## Discovery and startup (oracle, separate lines)

| Route | Brief | Kind | n | Discovery req B med | Discovery resp B med | Startup med ms |
|---|---|---|---|---|---|---|
| cli | actor | cold | 3 | 0 | 0 | 12 |
| cli | actor | warm | 3 | 0 | 0 | 12 |
| cli | clock | cold | 3 | 38 | 1056 | 2 |
| cli | clock | warm | 3 | 0 | 0 | 2 |
| cli | orbe | cold | 3 | 0 | 0 | 11 |
| cli | orbe | warm | 3 | 0 | 0 | 12 |
| mcp-direct | actor | cold | 3 | 259 | 14020 | 2 |
| mcp-direct | actor | warm | 3 | 0 | 0 | 2 |
| mcp-direct | clock | cold | 3 | 100 | 728886 | 2 |
| mcp-direct | clock | warm | 3 | 0 | 0 | 2 |
| mcp-direct | orbe | cold | 3 | 258 | 13918 | 2 |
| mcp-direct | orbe | warm | 3 | 0 | 0 | 2 |
| recipe | actor | cold | 3 | 132 | 2143 | 2 |
| recipe | actor | warm | 3 | 0 | 0 | 2 |
| recipe | clock | cold | 3 | 0 | 0 | 2 |
| recipe | clock | warm | 3 | 0 | 0 | 2 |
| recipe | orbe | cold | 3 | 131 | 3757 | 2 |
| recipe | orbe | warm | 3 | 0 | 0 | 2 |
| ts-sandbox | actor | cold | 3 | 0 | 0 | NOT_RUN |
| ts-sandbox | actor | warm | 3 | 0 | 0 | NOT_RUN |
| ts-sandbox | clock | cold | 3 | 0 | 0 | NOT_RUN |
| ts-sandbox | clock | warm | 3 | 0 | 0 | NOT_RUN |
| ts-sandbox | orbe | cold | 3 | 0 | 0 | NOT_RUN |
| ts-sandbox | orbe | warm | 3 | 0 | 0 | NOT_RUN |

Live sandbox startup (cold-start latency, separate from run duration) is in the live lines below; offline broker cells report startup NOT_RUN_OFFLINE_BROKER.

## Model runs (same runtime model as driver-agent on every route)

| Route | Brief | Kind | n | Accepted | Failed | Incapable | NOT_RUN | Turns med (range) | Req B med | Resp B med | Elapsed ms range | Host ops | Enc | Images |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|

Percentiles are not estimated: small samples are reported as ranges with n. Bytes are transport bytes, never tokens.

Model evidence: NOT_RUN — no driver JSONL was found in the model directory for this regeneration. Historical SAI-174 model numbers are not reproduced here because the raw evidence files are not in this repository checkout; no model run was invented for this report.

## Acceptance gates (predeclared, observable)

- `clock` (non-visual): accepted iff read worlds for montage [41,56) equal [41,42,42,42,42,42,42,42,42,42,42,42,42,42,43], the single pause is [42,54) at world 42 shot B, and no image is attached (`images_attached == 0`). Protected cue: the world/pause sequence itself. Renders on this brief: 0 by gate.
- `orbe` (visual): accepted iff status is `review`, exactly 2 picks are returned with marker pick ids [yaw+0, yaw+135] preserved (SAI-209) and `images_encoded == 0`. Protected cue recorded per run: internal `projections` (oracle gate value 1428 = 17 views x 84) and `marker_pick_ids_ok`. Guarantee not observed on benchmark routes: face/hands visibility on [36,84) — measured only by the separate AC6 conformance case; recorded here as an unobserved guarantee alongside cost.
- `actor` (visual): accepted iff hold is [36,84), actor is Lur, settled beats preserved (settle at 84, rest at 95; SAI-209) and `images_encoded == 0`. Protected cue recorded per run: `constraints[0]` in the outcome (first declared constraint) and `settled_ok`. Guarantee not observed on benchmark routes: face/hands visibility on [36,84) — AC6 conformance only; recorded here as an unobserved guarantee alongside cost.
- `ac6` conformance (not a benchmark brief): 6+2 policy parity vs trusted host replay; never an acceptance counted for any route above.

## Cost per accepted outcome (failures included)

| Route | Brief | Source | Attempts | Accepted | Elapsed ms total | ms per accepted | Bytes (req+resp+discovery) per accepted | Outcome |
|---|---|---|---|---|---|---|---|---|
| cli | actor | oracle | 6 | 0 | 73 | undefined | undefined | no accepted outcome (never divided) |
| cli | clock | oracle | 6 | 6 | 12 | 2 | 2316 | accepted |
| cli | orbe | oracle | 6 | 0 | 70 | undefined | undefined | no accepted outcome (never divided) |
| mcp-direct | actor | oracle | 6 | 6 | 2 | 0 | 12020 | accepted |
| mcp-direct | clock | oracle | 6 | 6 | 1 | 0 | 366926 | accepted |
| mcp-direct | orbe | oracle | 6 | 6 | 119502 | 19917 | 11650 | accepted |
| recipe | actor | oracle | 6 | 6 | 1 | 0 | 6018 | accepted |
| recipe | clock | oracle | 6 | 0 | 48 | undefined | undefined | no accepted outcome (never divided) |
| recipe | orbe | oracle | 6 | 6 | 120007 | 20001 | 6506 | accepted |
| ts-sandbox | actor | oracle | 6 | 0 | 373 | undefined | undefined | no accepted outcome (never divided) |
| ts-sandbox | clock | oracle | 6 | 0 | 374 | undefined | undefined | no accepted outcome (never divided) |
| ts-sandbox | orbe | oracle | 6 | 0 | 57749 | undefined | undefined | no accepted outcome (never divided) |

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
- Live guest (orbe) verdict PASS; startup cold-start 2307 ms separate from run 10378 ms; cleanup "confirmed"; sessions 0 -> 0
- Live guest (orbe) verdict PASS; startup cold-start 2309 ms separate from run 10425 ms; cleanup "confirmed"; sessions 0 -> 0
- Live guest (orbe) verdict PASS; startup cold-start 2256 ms separate from run 10372 ms; cleanup "confirmed"; sessions 0 -> 0
- Live guest (ac6) verdict PASS; startup cold-start 2269 ms separate from run 175371 ms; cleanup "confirmed"; sessions 0 -> 0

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
## SAI-209 lowest-effort route pilot (paired oracle, scripted driver)

Predeclared rule (published in the example output before any pilot round): acceptance — clock: worlds for montage [41,56) equal [41,42,42,42,42,42,42,42,42,42,42,42,42,42,43], pause [42,54) at world 42 shot B, no image attached, zero rendered frames (renders == 0) on every route; orbe: ok, status review, exactly 2 picks with marker pick ids [yaw+0, yaw+135] preserved, projections == 1428, images_encoded == 0; actor: ok, actor Lur, hold [36,84), settled beats preserved (settle at 84, rest at 95), images_encoded == 0. Paired gate: a directional per-cell recommendation requires >= 3 paired attempts per kind (same spawn rounds, same fixtures) and >= 1 acceptance on every compared route; otherwise the cell reports no directional recommendation with its reason. Stop condition: live Code Mode spend stops at the first failed Orbe probe (no verification profile, no further sessions); no extra oracle rounds are added beyond the declared rounds to reach the gate. Per-attempt limits: oracle rounds are fixed at spawn time (pilot: 3); live attempts capped at 3 Orbe runs + 1 verification profile + 1 AC6 conformance run = 5 sessions total, command timeout 300 s per live attempt; zero builds, installs or bespoke engines per attempt on the installed author path. Unsupported paths are recorded INCAPABLE from measured discovery and reported separately per cell, never ranked or simulated. Eligible compared cells: clock = CLI vs MCP direct; orbe/actor = MCP direct vs MCP recipe; typed Code Mode ranks only behind a clean verification profile (else BLOCKED). Driver/model: one scripted-oracle driver on every route; tokens NOT_RUN (no per-run provider telemetry exists for a scripted driver; bytes are never equated with tokens). Zero bespoke engines, installs or per-attempt builds on the installed author path (builds_per_attempt = 0 on every record).

Prior result retained (SAI-174, n=2 per kind, revision recorded in the header of the previous regeneration): cost per accepted outcome was mcp-direct actor 11938 B, clock 365085 B, orbe 11568 B; recipe actor 6018 B, orbe 6506 B, clock undefined (no accepted outcome); ts-sandbox undefined on every brief. Those numbers are not pooled or recomputed here. The SAI-209 delta is minimal and additive: a CLI route on the same fixtures, three paired rounds, live Code Mode attempts behind the stop condition, and the TTFU/glue/environment counters below.

Effort per cell (oracle; medians over the cell's attempts, counters summed):

| Route | Brief | Kind | n | Accepted | Failed | Incapable | Turns med | Bytes tot med | TTFU med ms | Setup med ms | Glue lines | Retries | Environments | Renders |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| cli | actor | cold | 3 | 0 | 0 | 3 | 1 | 1187 | 12 | 12 | 48 | 0 | 0 | 0 |
| cli | actor | warm | 3 | 0 | 0 | 3 | 1 | 1187 | 12 | 12 | 48 | 0 | 0 | 0 |
| cli | clock | cold | 3 | 3 | 0 | 0 | 2 | 2863 | 13 | 2 | 31 | 0 | 0 | 0 |
| cli | clock | warm | 3 | 3 | 0 | 0 | 1 | 1769 | 2 | 2 | 31 | 0 | 0 | 0 |
| cli | orbe | cold | 3 | 0 | 0 | 3 | 1 | 1011 | 11 | 11 | 48 | 0 | 0 | 0 |
| cli | orbe | warm | 3 | 0 | 0 | 3 | 1 | 1011 | 12 | 12 | 48 | 0 | 0 | 0 |
| mcp-direct | actor | cold | 3 | 3 | 0 | 0 | 3 | 19160 | 19 | 2 | 10 | 0 | 0 | 0 |
| mcp-direct | actor | warm | 3 | 3 | 0 | 0 | 1 | 4881 | 2 | 2 | 10 | 0 | 0 | 0 |
| mcp-direct | clock | cold | 3 | 3 | 0 | 0 | 2 | 731419 | 29 | 2 | 27 | 0 | 0 | 0 |
| mcp-direct | clock | warm | 3 | 3 | 0 | 0 | 1 | 2433 | 2 | 2 | 27 | 0 | 0 | 0 |
| mcp-direct | orbe | cold | 3 | 3 | 0 | 0 | 3 | 18738 | 19924 | 2 | 14 | 0 | 0 | 0 |
| mcp-direct | orbe | warm | 3 | 3 | 0 | 0 | 1 | 4562 | 19861 | 2 | 14 | 0 | 0 | 0 |
| recipe | actor | cold | 3 | 3 | 0 | 0 | 2 | 7156 | 12 | 2 | 21 | 0 | 0 | 0 |
| recipe | actor | warm | 3 | 3 | 0 | 0 | 1 | 4881 | 2 | 2 | 21 | 0 | 0 | 0 |
| recipe | clock | cold | 3 | 0 | 0 | 3 | 1 | 3715 | 11 | 2 | 22 | 0 | 0 | 0 |
| recipe | clock | warm | 3 | 0 | 0 | 3 | 1 | 3715 | 9 | 2 | 22 | 0 | 0 | 0 |
| recipe | orbe | cold | 3 | 3 | 0 | 0 | 2 | 8450 | 19896 | 2 | 21 | 0 | 0 | 0 |
| recipe | orbe | warm | 3 | 3 | 0 | 0 | 1 | 4562 | 19859 | 2 | 21 | 0 | 0 | 0 |
| ts-sandbox | actor | cold | 3 | 0 | 0 | 3 | 1 | 2984 | 63 | NOT_RUN_OFFLINE_BROKER | 50 | 0 | 0 | 0 |
| ts-sandbox | actor | warm | 3 | 0 | 0 | 3 | 1 | 2984 | 62 | NOT_RUN_OFFLINE_BROKER | 50 | 0 | 0 | 0 |
| ts-sandbox | clock | cold | 3 | 0 | 0 | 3 | 1 | 2984 | 62 | NOT_RUN_OFFLINE_BROKER | 50 | 0 | 0 | 0 |
| ts-sandbox | clock | warm | 3 | 0 | 0 | 3 | 1 | 2984 | 62 | NOT_RUN_OFFLINE_BROKER | 50 | 0 | 0 | 0 |
| ts-sandbox | orbe | cold | 3 | 0 | 3 | 0 | 4 | 8849 | 7258 | NOT_RUN_OFFLINE_BROKER | 53 | 0 | 0 | 0 |
| ts-sandbox | orbe | warm | 3 | 0 | 3 | 0 | 4 | 8849 | 7203 | NOT_RUN_OFFLINE_BROKER | 53 | 0 | 0 | 0 |

Cache splits (discovery response bytes, median; cold pays, warm reuses):

- cli/clock: cold 1056 B, warm 0 B
- mcp-direct/clock: cold 728886 B, warm 0 B
- mcp-direct/orbe: cold 13918 B, warm 0 B
- mcp-direct/actor: cold 14020 B, warm 0 B
- recipe/orbe: cold 3757 B, warm 0 B
- recipe/actor: cold 2143 B, warm 0 B

Per-cell directional recommendation (gate: >= 3 paired attempts per kind and >= 1 acceptance on every compared route; winner = lowest total bytes per accepted outcome, failures included):

- `clock`: lowest effort `cli` (cli ~2316 B/accepted, mcp-direct ~366926 B/accepted; paired n=3 per kind).
- `orbe`: lowest effort `recipe` (mcp-direct ~11650 B/accepted, recipe ~6506 B/accepted; paired n=3 per kind).
- `actor`: lowest effort `recipe` (mcp-direct ~12020 B/accepted, recipe ~6018 B/accepted; paired n=3 per kind).

Typed Code Mode (live disposable host):

- Live Orbe attempts: 3 session(s), 0 accepted (guest pick retained, cleanup confirmed); verification profile verdict PASS (projection state verified, callable true).
- BLOCKED for ranking: the live cell did not reach (probe pass + verified projection + >= 3 attempts with an acceptance); reasons are in the attempt and verification records above. No Code Mode route recommendation is made for any brief.

SAI-209 AC verdicts:

- AC1 (only applicable routes, same inputs/evidence/budget/driver; unsupported separate; >=3 paired before direction): per-cell lines above; unsupported reported per brief in the effort table (INCAPABLE) and the Code Mode block. Verdict: PASS for the gated cells as tabled.
- AC2 (median/range, acceptance rate, failed work, real usage, cache splits; setup, TTFU, calls, retries, glue, builds, environments, renders, interventions): effort + cache tables above (ranges in the deterministic-oracle table); usage tokens NOT_RUN (no telemetry for a scripted driver, nothing estimated); retries/interventions 0 on fixed sequences; builds 0 per attempt. Verdict: PASS with the tokens sub-clause NOT_RUN.
- AC3 (clock zero frames; Orbe marker preserved; Lur settled action; no ranking without comparable evidence; prior result kept, minimal delta): clock renders zero = PASS; orbe marker_pick_ids_ok on accepted = PASS; lur settled_ok on accepted = PASS. Verdict: PASS where tabled PASS, else the per-cell BLOCKED lines above stand.


## Limits

- Small samples: ranges with n are reported; p50/p95 are not estimated from n<20 runs and no percentile is claimed.
- Wall times are single-host measurements under whatever load the host carried.
- The TS route's default grant profile (±180° yaws) is a deployment fact (SAI-158); its orbe outcome measures that profile, not every configurable profile.
- Model-driver turns and corrective prompts are driver-declared counts from the runtime subagent sessions; transport bytes are harness-counted.
- SAI-209 pilot rows are scripted-oracle attempts (fixed sequences, retries/interventions 0 by construction), not model effort; token usage stays NOT_RUN and no model recommendation is implied.
- The Orbe marker pick ids and Lur settled beats are deterministic-fixture cues (seed 7 / brief intent); they verify the same accepted shot was measured, not a new visual-quality claim. Face/hands visibility remains unobserved on benchmark routes (AC6 only).
- No private scenes, private reasoning or credentials were collected; no external spending occurred.
