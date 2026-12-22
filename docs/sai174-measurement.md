# SAI-174 — Real agent effort per accepted procedural shot (measurement report)

Revision measured: `dc694b8ea7b88516c093aa7f5f6626def25f962e`. Oracle binary record: `target/release/saiakera`.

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

Tokens: token counts come from the supplied telemetry file: the runtime's own per-call usage records summed per driver run (target/sai174-model-tokens.json); oracle runs carry no model and no token claim. Bytes are never equated with tokens.

## Deterministic oracle (scripted driver, no model)

| Route | Brief | Kind | n | Accepted | Failed | Incapable | NOT_RUN | Turns med (range) | Req B med | Resp B med | Elapsed ms range | Host ops | Enc | Images |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| mcp-direct | actor | cold | 2 | 2 | 0 | 0 | 0 | 3 (3..3 (n=2)) | 376 | 4505 | 0..0 (n=2) | 1 | 0 | 0 |
| mcp-direct | actor | warm | 2 | 2 | 0 | 0 | 0 | 1 (1..1 (n=2)) | 376 | 4505 | 0..0 (n=2) | 1 | 0 | 0 |
| mcp-direct | clock | cold | 2 | 2 | 0 | 0 | 0 | 2 (2..2 (n=2)) | 210 | 2223 | 0..0 (n=2) | 2 | 0 | 0 |
| mcp-direct | clock | warm | 2 | 2 | 0 | 0 | 0 | 1 (1..1 (n=2)) | 210 | 2223 | 0..0 (n=2) | 2 | 0 | 0 |
| mcp-direct | orbe | cold | 2 | 2 | 0 | 0 | 0 | 3 (3..3 (n=2)) | 183 | 4379 | 20582..20990 (n=2) | 1 | 0 | 0 |
| mcp-direct | orbe | warm | 2 | 2 | 0 | 0 | 0 | 1 (1..1 (n=2)) | 183 | 4379 | 20841..21171 (n=2) | 1 | 0 | 0 |
| recipe | actor | cold | 2 | 2 | 0 | 0 | 0 | 2 (2..2 (n=2)) | 376 | 4505 | 0..0 (n=2) | 1 | 0 | 0 |
| recipe | actor | warm | 2 | 2 | 0 | 0 | 0 | 1 (1..1 (n=2)) | 376 | 4505 | 0..0 (n=2) | 1 | 0 | 0 |
| recipe | clock | cold | 2 | 0 | 0 | 2 | 0 | 1 (1..1 (n=2)) | 126 | 2709 | 9..10 (n=2) | 0 | 0 | 0 |
| recipe | clock | warm | 2 | 0 | 0 | 2 | 0 | 1 (1..1 (n=2)) | 126 | 2709 | 7..7 (n=2) | 0 | 0 | 0 |
| recipe | orbe | cold | 2 | 2 | 0 | 0 | 0 | 2 (2..2 (n=2)) | 183 | 4379 | 21122..21624 (n=2) | 1 | 0 | 0 |
| recipe | orbe | warm | 2 | 2 | 0 | 0 | 0 | 1 (1..1 (n=2)) | 183 | 4379 | 20920..21850 (n=2) | 1 | 0 | 0 |
| ts-sandbox | actor | cold | 2 | 0 | 0 | 2 | 0 | 1 (1..1 (n=2)) | 73 | 2416 | 35..36 (n=2) | 1 | 0 | 0 |
| ts-sandbox | actor | warm | 2 | 0 | 0 | 2 | 0 | 1 (1..1 (n=2)) | 73 | 2416 | 35..38 (n=2) | 1 | 0 | 0 |
| ts-sandbox | clock | cold | 2 | 0 | 0 | 2 | 0 | 1 (1..1 (n=2)) | 73 | 2416 | 36..36 (n=2) | 1 | 0 | 0 |
| ts-sandbox | clock | warm | 2 | 0 | 0 | 2 | 0 | 1 (1..1 (n=2)) | 73 | 2416 | 35..35 (n=2) | 1 | 0 | 0 |
| ts-sandbox | orbe | cold | 2 | 0 | 2 | 0 | 0 | 4 (4..4 (n=2)) | 1134 | 7220 | 9828..9829 (n=2) | 8 | 0 | 0 |
| ts-sandbox | orbe | warm | 2 | 0 | 2 | 0 | 0 | 4 (4..4 (n=2)) | 1134 | 7220 | 9924..10144 (n=2) | 8 | 0 | 0 |

Percentiles are not estimated: small samples are reported as ranges with n. Bytes are transport bytes, never tokens.

## Discovery and startup (oracle, separate lines)

| Route | Brief | Kind | n | Discovery req B med | Discovery resp B med | Startup med ms |
|---|---|---|---|---|---|---|
| mcp-direct | actor | cold | 2 | 259 | 13856 | 2 |
| mcp-direct | actor | warm | 2 | 0 | 0 | 2 |
| mcp-direct | clock | cold | 2 | 100 | 725204 | 2 |
| mcp-direct | clock | warm | 2 | 0 | 0 | 2 |
| mcp-direct | orbe | cold | 2 | 258 | 13754 | 2 |
| mcp-direct | orbe | warm | 2 | 0 | 0 | 2 |
| recipe | actor | cold | 2 | 132 | 2143 | 2 |
| recipe | actor | warm | 2 | 0 | 0 | 2 |
| recipe | clock | cold | 2 | 0 | 0 | 2 |
| recipe | clock | warm | 2 | 0 | 0 | 2 |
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
| mcp-direct | actor | model | 1 | 1 | 0 | 0 | 0 | 11 (11..11 (n=1)) | 868 | 18706 | 19..19 (n=1) | 3 | 0 | 0 |
| mcp-direct | clock | model | 1 | 1 | 0 | 0 | 0 | 8 (8..8 (n=1)) | 515 | 727710 | 32..32 (n=1) | 2 | 0 | 0 |
| mcp-direct | orbe | model | 1 | 1 | 0 | 0 | 0 | 13 (13..13 (n=1)) | 729 | 18480 | 21277..21277 (n=1) | 3 | 0 | 0 |
| recipe | actor | model | 1 | 1 | 0 | 0 | 0 | 8 (8..8 (n=1)) | 697 | 730528 | 31..31 (n=1) | 1 | 0 | 0 |
| recipe | orbe | model | 1 | 1 | 0 | 0 | 0 | 14 (14..14 (n=1)) | 559 | 730402 | 21675..21675 (n=1) | 1 | 0 | 0 |
| ts-sandbox | orbe | model | 1 | 0 | 1 | 0 | 0 | 1 (1..1 (n=1)) | 0 | 147 | 15678..15678 (n=1) | 5 | 0 | 0 |

Percentiles are not estimated: small samples are reported as ranges with n. Bytes are transport bytes, never tokens.

## Cost per accepted outcome (failures included)

| Route | Brief | Attempts | Accepted | Elapsed ms total | ms per accepted | Bytes (req+resp) per accepted | Outcome |
|---|---|---|---|---|---|---|---|
| mcp-direct | actor | 5 | 5 | 20 | 4 | 13466 | accepted |
| mcp-direct | clock | 5 | 5 | 32 | 6 | 437713 | accepted |
| mcp-direct | orbe | 5 | 5 | 104861 | 20972 | 13096 | accepted |
| recipe | actor | 5 | 5 | 32 | 6 | 151060 | accepted |
| recipe | clock | 4 | 0 | 34 | undefined | undefined | no accepted outcome (never divided) |
| recipe | orbe | 5 | 5 | 107190 | 21438 | 151397 | accepted |
| ts-sandbox | actor | 4 | 0 | 144 | undefined | undefined | no accepted outcome (never divided) |
| ts-sandbox | clock | 4 | 0 | 142 | undefined | undefined | no accepted outcome (never divided) |
| ts-sandbox | orbe | 5 | 0 | 55403 | undefined | undefined | no accepted outcome (never divided) |

## Token telemetry (model runs, genuine per-call records)

Source: the runtime's own per-call usage records inside each driver session log, summed per run (input_tokens includes the cached subset as reported by the runtime). Oracle (scripted) runs have no model and therefore no token lines.

| Route | Brief | Run | Input tokens | Cached (subset) | Output tokens | Calls |
|---|---|---|---|---|---|---|
| mcp-direct | actor | 0 | 578963 | 545520 | 6484 | 12 |
| mcp-direct | clock | 0 | 468593 | 436244 | 6079 | 9 |
| mcp-direct | orbe | 0 | 672856 | 644440 | 5915 | 14 |
| recipe | actor | 0 | 411951 | 389012 | 4766 | 9 |
| recipe | orbe | 0 | 744018 | 711628 | 9466 | 15 |
| ts-sandbox | orbe | 0 | 410383 | 391828 | 4215 | 9 |

## AC6 — six-plus-two conformance case (separate denominators)

- Verdict (offline broker vs trusted host replay): **PASS**
- Parity: search spaces batch1/batch2 equal = true/true, picks equal = true, evidence refs equal = true (8 refs)
- Bake: same content digest = true, additional physics steps = 0 (steps_taken 95 -> 95, source "DirectedFallback { missing_capability: \"backend_disabled\", solver_feature: \"rapier-backend\" }")
- Aggregate work: 1 outer invocation(s), 2 inner compare(s), 8 variants, 864 view checks batch1, 288 batch2, pause pairs 384, part observations 1152, images returned 0
- Face/hands on [36,84) (threshold 0.25): hard-accepted = Array []; genuine miss = true
- Live guest (orbe) verdict PASS; startup cold-start 2347 ms separate from run 11009 ms; cleanup "confirmed"; sessions 0 -> 0
- Live guest (ac6) verdict PASS; startup cold-start 2326 ms separate from run 180001 ms; cleanup "confirmed"; sessions 0 -> 0

## AC verdicts (clause by clause)

- AC1 (same briefs/model/tools/criteria/budget, alternating, cold/warm labelled, failures and n retained): oracle matrix complete in the tables above; model cells = 6 run(s). Verdict: PASS for the oracle matrix; model coverage as tabled.
- AC2 (telemetry tokens, turns, corrective prompts, internal calls, I/O bytes, successes, elapsed, total cost per accepted incl. failures): tokens clause **measured from runtime session telemetry: recipe median input 577984 vs mcp-direct baseline 625910 = 7.7% reduction (target 50%: NOT MET); ts-sandbox median input 410383 vs mcp-direct baseline 625910 = 34.4% reduction (target 50%: NOT MET)**; all other quantities are tabled from recorded runs. Bytes are not equated with tokens.
- AC3a (50% input-token reduction): **measured from runtime session telemetry: recipe median input 577984 vs mcp-direct baseline 625910 = 7.7% reduction (target 50%: NOT MET); ts-sandbox median input 410383 vs mcp-direct baseline 625910 = 34.4% reduction (target 50%: NOT MET)**.
- AC3b (median <= 2 turns on compound tasks): measured median 11 over 5 model runs (range 1..14 (n=5); target median <= 2: NOT MET). Scripted-oracle turns are driver steps, not model turns, and are not used for this clause.
- AC3c (parity of all hard constraints): per-brief acceptance in the tables; a route with no accepted outcome on a brief is recorded as such, never averaged away.
- AC3d (only recommend a route that preserves quality and improves observed cost): see Recommendation; it rests only on measured turns/calls/bytes/time/parity.
- AC4 (compact comparison + reproducible commands; missing measurements NOT_RUN): this document; NOT_RUN is written inline wherever a quantity was not measured.
- AC5 (discovery and sandbox startup separate; repeated ops and generated images counted even on handle-only replies; unmeasured baseline explicit): discovery exchanges and cold-start latencies are separate lines/fields; internal counters are tabled per run including handle-only TS replies; incapable cells keep an explicit baseline of zero accepted outcomes with the measured reason.
- AC6: see the conformance section above (kept out of the three denominators).
- AC7 (per accepted outcome: host ops, variants, unique world samples, projections, encodes, attached bytes, repeated physics; retries and handle-only replies attributed): fields in the oracle/model records and the cost table; repeated physics = 0 on every compare/recipe path measured (no physics step exists outside the one-time prepared bake, whose steps_taken delta across AC6 routes is 0).

## Recommendation (measured basis only)

On measured transport bytes (work + discovery) per accepted compound outcome (failures included in the numerator), `mcp-direct` is lowest at ~13281 B/accepted over 10 accepted outcome(s), with hard constraints tabled above. Token telemetry is reported in the token table and AC3a clause above; this recommendation rests on transport bytes, turns, times and hard-constraint parity only, and does not extend past the briefs that route actually resolved.

## Limits

- Small samples: ranges with n are reported; p50/p95 are not estimated from n<20 runs and no percentile is claimed.
- Wall times are single-host measurements under whatever load the host carried.
- The TS route's default grant profile (±180° yaws) is a deployment fact (SAI-158); its orbe outcome measures that profile, not every configurable profile.
- Model-driver turns and corrective prompts are driver-declared counts from the runtime subagent sessions; transport bytes are harness-counted.
- No private scenes, private reasoning or credentials were collected; no external spending occurred.
