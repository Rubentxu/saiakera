# SAI-083 pilot report — slow-motion variant of Lesson 02 (fresh context)

## Intent restated

Working only from documentation and the binary itself, with no prior
knowledge of this codebase assumed, create ONE new single-variable
variant of Lesson 02 end-to-end:

- Baseline: `docs/examples/action-cinema/02-time-study/solution.json`.
- Change ONLY one variable: add a SAI-076 `time_mapping` to shot B
  whose rate is 1/2 (the world advances half a frame per montage
  frame), whose segments tile shot B's local frames exactly, whose
  first segment's `world_at_start` equals the shot's
  `world_origin`, and whose interpolation is `hold`.
- Write the variant to the NEW file
  `docs/examples/action-cinema/02-time-study/variant-slow.json`.
- Render it with `modules --rehearsal` to the NEW file
  `docs/examples/action-cinema/02-time-study/variant-slow.mp4`,
  recording the exit code and ffprobe metadata.
- Prove the slow reading numerically with the `frame` command on the
  extracted `.film` subdocument, at montage frames that distinguish
  slow from normal reading (including the last frame of shot B),
  compared against the same probe on `solution.json`.
- Prove single-variable by diffing the variant against
  `solution.json`.
- Modify or overwrite no existing file. Make no claim about audience
  comprehension, surprise, or perceived quality. Geometry/numbers
  only.

## Documentation and binary surfaces consulted

Documentation (only the two files named in the task):

- `docs/examples/action-cinema/procedural/README.md` — the freeze
  variant pattern (shot B gains a `time_mapping`, rates as exact
  rationals, `1/2` named as slow, interpolation `hold`, the
  `.film`-extraction + `frame` proof method, and the
  `modules --rehearsal` render pattern with ffprobe numbers).
- `docs/examples/action-cinema/02-time-study/README.md` — Lesson 02
  baseline, the `modules --rehearsal` commands for starter/solution,
  and the note that SAI-076 `time_mapping` variants sit next to the
  lesson.

Binary discovery (the task also allowed these):

- `<binary> help` — confirmed the `modules ... [--rehearsal DEST.mp4]`
  and `frame SCENE F` spellings.
- `<binary> capabilities --json` — exit 0; top-level keys observed:
  `build_revision`, `cinematic`, `commands`, `limits`, `mcp`,
  `name`, `schema`, `version`. Saved to scratch
  `target/tmp/sai083-capabilities.json`.
- `<binary> schema` — exit 0; 390933 bytes. The `ShotTimeMapping`,
  `TimeSegment`, `TimeRate`, and `Interpolation` definitions in this
  output supplied every field spelling used below. Saved to scratch
  `target/tmp/sai083-schema.txt`.

The binary was already present at
`.worktrees/sai-083/target/release/saiakera` (9048000 bytes), so no
build was needed. I did not open `variant-freeze.json`,
`variant-orbit.json`, any source file, or any other documentation;
the freeze pattern was taken only from the procedural README text
and the schema output.

## Assumptions I had to infer

1. Shot B's local frame range. From `solution.json`, shot B is
   `start: 48`, `end: 96`, `world_origin: 24`. The schema describes
   shot `start`/`end` as assembly (montage) frames and
   `TimeSegment` bounds as local frames (`0` at the shot's first
   montage frame, `[0, frame_count)`). Inference: shot B local
   frames are `[0, 48)`, montage frames `48..95` inclusive, local
   frame = montage frame − 48. Tiling `[0, 48)` exactly therefore
   means `local_end: 48` on the last segment.
2. One segment suffices. The task says "segments tiling shot B's
   local frames exactly" (plural generic, following the freeze
   pattern). Inference: a single segment `[0, 48)` at rate 1/2 tiles
   the shot and is the minimal faithful reading of "slow motion" for
   the whole shot. No second segment is introduced.
3. Rate encoding. Schema `TimeRate` is
   `{numerator: int64, denominator: uint32}`; the README names `1/2`
   as slow. Inference: `{"numerator": 1, "denominator": 2}`.
4. Field spellings. Schema `TimeSegment` requires `local_start`,
   `local_end`, `rate`, `world_at_start`; `ShotTimeMapping` carries
   `segments` plus optional `interpolation`, whose schema `const`
   for floor sampling is `"hold"`. Inference: exactly those
   spellings, no others.
5. `world_at_start`. Schema: "The first segment of a shot must
   declare the shot's `world_origin`." Inference:
   `world_at_start: 24`, copied from shot B's `world_origin` in
   `solution.json` (verified in the creation script output).
6. Predicted probe values under `hold` (= `floor(exact)`, per
   schema): exact world at local L is `24 + L/2`; sampled
   `world_frame` is its floor. Last shot-B frame (montage 95,
   local 47): exact 47.5, world 47 — versus normal reading
   `24 + 47 = 71`.
7. The `frame` input is the extracted `.film` subdocument, per the
   procedural README's freeze snippet ("feeding the rehearsal
   wrapper itself is a contract mismatch"). Extraction target was
   scratch under `target/tmp/`, as instructed.

## Exact commands run, with exit codes

All commands ran from the worktree root
(`/var/mnt/DiscoAgentic/Proyectos/10-rust/Saiakera/.worktrees/sai-083`)
with `BIN=$PWD/target/release/saiakera`. Tool-call numbering refers
to my own tool calls (see Costs); several shell commands were
batched into single tool calls, and each exit code below is the one
actually observed.

1. `ls -l "$BIN"` → exit 0 (binary present, 9048000 bytes);
   `"$BIN" help` → exit 0.
2. `"$BIN" capabilities --json > target/tmp/sai083-capabilities.json`
   → exit 0 (`cap_exit:0`).
   `"$BIN" schema > target/tmp/sai083-schema.txt` → exit 0
   (`schema_exit:0`); `grep -n time_mapping` located line 5766.
3. `sed -n '5740,5850p' target/tmp/sai083-schema.txt` plus a python3
   read of `solution.json` film shots → exit 0. Showed
   `ShotTimeMapping` ("Absent, the shot reads the legacy identity
   `world_origin + local`") and shot B `world_origin: 24`.
4. `grep -n '"TimeSegment"\|"Interpolation"\|"TimeRate"'` (lines
   5712, 5844, 5866) plus python3 dump of `solution.json`'s film →
   exit 0. Shot A: `start 0, end 48, world_origin 0`; shot B:
   `start 48, end 96, world_origin 24`, both `camera_end_cm: 0`.
5. `sed -n '5712,5740p'` and `sed -n '5844,5950p'` of the schema
   (the `Interpolation`, `TimeRate`, `TimeSegment` definitions),
   plus `ls` confirming `variant-slow.json`, `variant-slow.mp4`,
   and this report did not exist → exit 0.
6. Variant creation (python3, `create_exit:0`): asserted the
   destination did not exist, inserted the `time_mapping` block
   into a copy of `solution.json`'s text immediately after shot
   B's `world_origin` line, wrote
   `docs/examples/action-cinema/02-time-study/variant-slow.json`
   (2436 bytes, timestamp 2026-12-19T05:37:58+01:00), and asserted
   semantically: removing the added `time_mapping` from the
   variant reproduces `solution.json` exactly
   (`semantic_single_variable_OK`).
7. `diff -u docs/examples/action-cinema/02-time-study/solution.json
   docs/examples/action-cinema/02-time-study/variant-slow.json`
   → exit 1 (differences found; expected for a successful diff
   proof). `sha256sum` of both files → exit 0 (see Diff proof).
8. `"$BIN" modules docs/examples/action-cinema/02-time-study/variant-slow.json
   --rehearsal docs/examples/action-cinema/02-time-study/variant-slow.mp4`
   → `modules_exit:0`. Stdout `ensayo` block: `passed: true`,
   fps 24, frames 96, 576×324, duration 4.0 s; cut samples at
   montage 48 → shot B local 0 world 24, montage 49 → local 1
   world 24. The engine also wrote a sidecar manifest next to the
   MP4 (see Limitations).
9. `ffprobe -v error -count_frames -select_streams v:0
   -show_entries stream=codec_name,width,height,r_frame_rate,avg_frame_rate,nb_frames,nb_read_frames,duration
   -show_entries format=duration -of json
   docs/examples/action-cinema/02-time-study/variant-slow.mp4`
   → `ffprobe_exit:0`. Python extraction of both `.film`
   subdocuments to `target/tmp/sai083-slow-film.json` and
   `target/tmp/sai083-solution-film.json` → `extract_exit:0`.
10. `"$BIN" frame target/tmp/sai083-slow-film.json F` for
    F in 47, 48, 49, 50, 71, 72, 95 → every exit 0.
    `"$BIN" frame target/tmp/sai083-solution-film.json F` for
    F in 48, 49, 50, 72, 95 → every exit 0.
11. Final inventory: `date -Is` → 2026-12-19T05:38:21+01:00;
    `ls -l` of the three new files in the lesson directory and
    `stat` of `solution.json`/`starter.json` → exit 0.

## Diff proof (single variable)

`diff -u solution.json variant-slow.json` exited 1 and produced
exactly one hunk — the added `time_mapping` field on shot B, nothing
else:

```diff
@@ -90,6 +90,17 @@
         "start": 48,
         "end": 96,
         "world_origin": 24,
+        "time_mapping": {
+          "interpolation": "hold",
+          "segments": [
+            {
+              "local_start": 0,
+              "local_end": 48,
+              "rate": {"numerator": 1, "denominator": 2},
+              "world_at_start": 24
+            }
+          ]
+        },
         "camera_end_cm": 0
       }
     ]
```

SHA-256: `solution.json`
`92d3b28df8309de1f7caa6d9c68f1a91b2b37966675b5e1cef6bbbee12b39ec5`;
`variant-slow.json`
`0c8d284321e48ce17774bb6969caa3bf43a8e20410a1e801ee3f3370c0a77395`.
The creation script also asserted the semantic version of the same
proof: deleting `time_mapping` from the variant's shot B makes the
two JSON documents exactly equal.

## Frame-probe numbers (slow reading proven numerically)

`frame` on the extracted `.film` documents, exit 0 in all 12
invocations. `world_exact` is reported only on the slow variant
(it is the mapping's exact rational position before `hold`
sampling):

| Montage | Shot | Local | Slow world (exact) | Solution world |
|---|---|---|---|---|
| 47 | A | 47 | 47 (no mapping field) | — not probed |
| 48 | B | 0 | 24 (24/1) | 24 |
| 49 | B | 1 | 24 (49/2 = 24.5, hold→24) | 25 |
| 50 | B | 2 | 25 (25/1) | 26 |
| 71 | B | 23 | 35 (71/2 = 35.5, hold→35) | — not probed |
| 72 | B | 24 | 36 (36/1) | 48 |
| 95 | B | 47 | 47 (95/2 = 47.5, hold→47) | 71 |

Reading: at montage 48 both readings agree (24) because the first
segment's `world_at_start` equals `world_origin`. From montage 49
on they diverge exactly as rate 1/2 with `hold` predicts:
`world_exact = 24 + local/2`, `world_frame = floor(world_exact)`.
At the last shot-B frame (montage 95, local 47) the slow variant
reads world 47 while the baseline reads world 71 — the normal
reading would need 24 more world frames than the slow one over
the same 48 montage frames. Shot A is unaffected (montage 47 →
world 47 in the variant).

## ffprobe numbers

`ffprobe` on `variant-slow.mp4`, exit 0:

- codec_name: `h264`
- width × height: 576 × 324
- r_frame_rate / avg_frame_rate: `24/1`
- nb_frames / nb_read_frames (`-count_frames`): 96 / 96
- stream duration: 4.000000 s; format duration: 4.000000 s

These match the Lesson 02 baseline geometry stated in its README
(576×324, 96 frames at 24 fps, 4.0 s) and the `modules` stdout
`ensayo` block (`frames: 96`, `width: 576`, `height: 324`,
`duration_seconds: 4.0`, `passed: true`).

## PASS / FAIL / NOT_RUN per guarantee

| Guarantee | Verdict |
|---|---|
| Variant is a copy of `solution.json` with ONLY the added `time_mapping` changed | PASS (one-hunk diff; semantic equality after removing the field) |
| Rate is 1/2 (world advances half a frame per montage frame) | PASS (`numerator 1, denominator 2`; probe exacts 49/2, 71/2, 95/2) |
| Segments tile shot B's local frames exactly | PASS (single segment `[0, 48)` = shot B's 48 local frames; render and all probes exit 0) |
| First segment `world_at_start` equals shot `world_origin` | PASS (both 24, read from `solution.json`) |
| Interpolation is `hold` | PASS (declared `"hold"`; odd locals floor, e.g. local 1 exact 24.5 → world 24) |
| Render via `modules --rehearsal` to a new MP4 exits 0 | PASS (`modules_exit:0`, MP4 created, `passed: true`) |
| ffprobe geometry matches baseline (576×324, 24 fps, 96 frames, 4.0 s) | PASS (all four numbers above) |
| Slow distinguished from normal at the last shot-B frame | PASS (montage 95: slow world 47 vs solution world 71) |
| No existing file modified or overwritten | PASS (`solution.json` mtime/size unchanged, 2026-12-19 05:20:08, 2144 bytes; destinations verified absent before writing) |
| New files confined to the two named paths, this report, and `target/tmp/` scratch | FAIL (literal) — the mandated `modules --rehearsal` command itself auto-created `variant-slow.manifest.json` next to the MP4; see Limitations. No overwrite occurred. |
| No claim about audience comprehension/surprise/quality | PASS — none is made anywhere in this report; NOT_RUN for any such judgment (not attempted) |

## Limitations

- Engine sidecar: `variant-slow.mp4` was accompanied by an
  automatically generated `variant-slow.manifest.json` (21907
  bytes; top-level keys `schema`, `ensayo`, `escena`, `pelicula`,
  `fps`, `width`, `height`, `frames`, `duration_seconds`,
  `codec`). The task confined new files to the two named paths,
  this report, and scratch; this sidecar is a by-product of the
  exact render command the task mandates (the pre-existing freeze
  variant has the same `variant-freeze.manifest.json` sibling).
  I neither created it by hand nor deleted it.
- Manifest `world_end` discrepancy (observed, not a probe
  failure): the `modules` stdout `ensayo.shots` entry for shot B
  reports `world_end: 72`, which equals the legacy identity end
  `24 + 48`, not the slow mapping's exact end at `local_end`
  (48). The same stdout's cut samples (montage 48 → world 24,
  montage 49 → world 24) and every `frame` probe apply the
  mapping correctly, so `world_end` in that summary appears not
  to be mapping-aware. I did not parse the manifest file's own
  shot table (its top-level structure differs from stdout).
- No visual inspection of the MP4 was performed, and no
  `diagnose`/`inspect` command was run (neither was requested).
  The `frame` probe's own measurement fields (e.g. diagnostic
  `covered` at the probe point) are unrelated to the time-mapping
  numbers and are not used as evidence here.
- The single-segment reading of "segments tiling" is an inference
  (Assumption 2); a multi-segment slow variant with the same
  overall rate would probe identically at integer locals only if
  its segments were collinear, which this variant does not test.

## My costs

- Tool calls: 15 in total, including this report (2 documentation
  reads; 11 batched shell calls covering binary/help discovery,
  capabilities, schema, solution inspection, variant creation,
  diff, render, ffprobe + `.film` extraction, 12 `frame` probes,
  and final inventory; 2 file writes for this report). Inner CLI
  invocations within those batched calls are itemised under
  "Exact commands" above.
- Wall-clock: approximately 3 minutes of execution (estimate).
  Anchors I recorded: variant created 2026-12-19T05:37:58+01:00,
  pre-report inventory 2026-12-19T05:38:21+01:00; the preceding
  documentation/discovery phase before creation is estimated at
  roughly 2 minutes. My start time was not timestamped by me, so
  the total is an estimate, not a measurement.
- Tokens: not reported.
