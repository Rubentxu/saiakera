# Certification — Film Academy requalification (SAI-083)

Real execution evidence for the procedural requalification of lessons
01/02/04 and the new harbor lesson. This document records commands,
exit codes and measured numbers only. It certifies no human
perception, no photorealism, and no published release.

| Field | Value |
|---|---|
| Base revision | `cbb2febfe5733583c08e414373623a355f57d794` (`origin/main`) |
| Binary | `saiakera 0.1.0`, build revision `cbb2feb…` (`version --json`) |
| Environment | Gates-style: `CARGO_TARGET_DIR=$PWD/target TMPDIR=$PWD/target/tmp` on every cargo run; lesson commands rerun under `env -i` clean shell (see Gates) |
| Tools | `ffmpeg`/`ffprobe` 9.0.2 on PATH (doctor: all checks pass) |
| Engine code changed | None. `git diff` touches only four course READMEs (43 insertions, 0 deletions); everything else is new files under `docs/examples/action-cinema/` |

## Preservation of originals

SHA-256 of every baseline file (40 course files + `examples/film-repara.json`)
was recorded on the pristine tree before any edit and recomputed on the
final tree: [original-hashes.txt](original-hashes.txt).

- 37 files: `SAME` (all JSON fixtures, compositions, `project.json`,
  `course.json`, production files, `examples/film-repara.json`).
- 4 files: `APPENDED` — the course README and lesson 01/02/04 READMEs
  gained append-only pointer sections (`git diff --numstat`: 9/10/12/12
  insertions, 0 deletions). No baseline line was altered.

New files are additive only (variants, folder catalog, harbor lesson,
evidence, pilot artifacts, this certification). Final course tree:
110 files (40 baseline + 70 new).

## Lesson variants (single-variable proofs)

Each diff below is the complete JSON diff against its baseline
(semantic, key-order independent):

| Variant | Baseline | Complete diff | Commands → observed |
|---|---|---|---|
| `01-pillar-reveal/variant-500cm.json` | `solution.json` | `camera_end_cm: 550 -> 500` (1 field) | `diagnose` exit 2: F72 `occluded`, 88.79 % visible vs 90 % threshold, 1 failed frame; `inspect` exit 2 |
| `02-time-study/variant-freeze.json` | `solution.json` | shot B `time_mapping` added (1 field): segments rate 1/1 then 0/1 (freeze at world 48), `hold` | `modules --rehearsal` exit 0; `frame` on extracted `.film`: montage 71→world 47, 72/80/95→world 48 (frozen) |
| `02-time-study/variant-orbit.json` | `solution.json` | camera B `mode: travelling -> orbital`, `eye[1]`/`eye_end[1]: 3 -> 2` (endpoints re-expressed relative to anchor; same start/end points) | `modules --rehearsal` exit 0; manifest shot B `modo: orbital` |
| `04-station-duel/variant-humanoid.composition.json` | `solution.composition.json` | actors `traveller->traveller-humanoid`, `rival->rival-humanoid` (2 fields) | folder compose exit 0; compiled diff vs baseline compiled: only both instance sizes `0.6,1.7,0.5 -> 0.46,1.75,0.30`; render exit 0 |
| `04-station-duel/variant-station.composition.json` | `solution.composition.json` | `environment` added; props replaced by 5 station columns + bench (SAI-074 defaults: count 5, spacing 4.5 from −9, z −1.4, grounded adaptation declared) | folder compose exit 0 (road agreement enforced); compiled diff: only the prop set (3→8 instances); render exit 0 |

Humanoid/station honesty: recipe documents (`recipes/humanoid.json`,
`recipes/station.json`, byte copies of `standard/**`) are validated on
folder-catalog load, but no CLI command resolves them to geometry.
Typed sizes are declared placement proxies derived from recipe
extents. A negative probe confirms the guard is real: corrupting
`crown_y` default to 99.0 (range −0.2…3.0) in a scratch catalog copy
makes compose exit 1 with `invalid_catalog` naming the parameter and
range — even though `--context` coverage counts omit the `recipes`
kind (known surface gap, declared in the guides).

## Harbor lesson — renders (ffprobe, `-count_frames`)

| Artifact | Bytes | Codec | Size | fps | Frames | Duration |
|---|---|---|---|---|---|---|
| `harbor/harbor.mp4` (modules rehearsal) | 46,446 | h264 | 576×324 | 24/1 | 120 | 5.000 s |
| `harbor/package-b/guide.mp4` (package) | 915,741 | h264 | 576×324 | 24/1 | 120 | 5.000 s |
| `harbor/final-montage.mp4` (assembly export) | 54,704 | h264 | 576×324 | 24/1 | 216 (96+120) | 9.000 s |
| `04-station-duel/variant-humanoid.mp4` | 8,182 | h264 | 576×324 | 24/1 | 96 | 4.000 s |
| `04-station-duel/variant-station.mp4` | 9,031 | h264 | 576×324 | 24/1 | 96 | 4.000 s |
| `02-time-study/variant-orbit.mp4` | 23,306 | h264 | 576×324 | 24/1 | 96 | 4.000 s |
| `02-time-study/variant-freeze.mp4` | 30,272 | h264 | 576×324 | 24/1 | 96 | 4.000 s |
| `02-time-study/variant-slow.mp4` (pilot) | 30,654 | h264 | 576×324 | 24/1 | 96 | 4.000 s |

Harbor rehearsal manifest: creature `clear` at the sampled frame
(16,054 isolated px, 0 occluded, not clipped), A→B cut `preserved`
(certified), no warnings. First render attempt exited 2 (frame-0
subject partially occluded by a wave slab); wave placement was fixed
in the composition and the rerun above is the committed evidence.
Stylized boxes only; waves are bobbing slabs, no fluid simulation.

## Harbor lesson — measurable reveal (repair / check-film)

`repair harbor/film.json B 250,300,350,400,450,500,550,600,650,700,800`
→ exit 0, `proposed` (film declares `continuity.preserve_direction:
false`; with `true` all candidates discard as
`direction_not_certified` and repair ends `conflict` — verified):

| end_cm | reveal_min_pct | failed_frames | eligible | first_failure |
|---|---|---|---|---|
| 250 | 40.95 | 18 | discarded (`visibility_failed`) | montage 102 (world 72, `occluded`) |
| 300 | 57.95 | 18 | discarded | montage 102 |
| 350 | 73.61 | 9 | discarded | montage 102 |
| 400 (current) | 86.92 | 2 | discarded | montage 102 |
| **450** | **96.69** | **0** | **eligible — patch selected** | none |
| 500–800 | 100.00 | 0 | eligible | none |

Patch (`evidence/patch.json`): `set_camera_end` B→450,
expected reveal 96.68780061215567 %. `check-film film.json patch.json B
<ends>` → exit 0, `passed: true`, `measures_match: true`, expected =
actual. Full outputs: `evidence/repair.json`, `evidence/check-film.json`.

## Harbor lesson — package, Director View, assembly

- **Package:** `package film.json B package-b 450 --patch patch.json`
  exit 0; `package --validate package-b` exit 0:
  `valid: true`, `integrity_valid: true`, schema
  `saiakera.package-validate.v1`, status `ensayo`, freshness
  `unverified` (no expected revision given). Manifest
  `saiakera.package.v1` with `package.json`, `guide.mp4`, three key
  images, `mediciones.json` (`evidence/package-validate.json`).
- **Director before** (`lab --director film.json`): HTML 274,058 B,
  JSON 246,312 B (`evidence/director-before.*`). Exit 0 (sheet
  generated). Legacy verdict fails: first failure montage 102 (shot B
  local 42, world 72, `occluded`), 2 failed frames. Evidence: shot A
  `inapplicable`, shot B `unknown`. `scope.subjects_unknown` =
  `A:sea-creature, B:boat, B:sea-creature`; `subjects_measured` empty;
  charged 249 frames. Contact frames: shot starts 0/60 + first
  failure 102 (synced RGB/top-view/actor-mask).
- **Director compare** (film 400 vs repaired copy 450): HTML 522,756 B,
  JSON 502,027 B (`evidence/director-compare.*`). Exit 0. Before:
  legacy fail (F102, 86.92 %); after: legacy pass, 0 failed; F102
  sample delta +9.77 points (+708 px). Affected shots: B only.
  Harbor subjects remain `unknown` in both revisions — never a pass.
- **Guide:** `guide harbor/film.json <dest>.mp4` exit 0 (probe-layout
  film guide; package guide above is the committed copy).
- **Assembly:** `assembly build harbor/assembly-declaration.json
  harbor/montage-manifest.json` exit 0 (segments station 96 + harbor
  120 frames, measured); `assembly export` exit 0 →
  `final-montage.mp4` (table above) with
  `final-montage.montaje-export.json` sidecar.

## Agent pilot (AC3)

One fresh-context subagent, given only the procedural/harbor guides,
sandboxed to new files, created a new Lesson 02 slow-motion variant
end to end. Full report: [pilot-sai083.md](pilot-sai083.md).

- Created `02-time-study/variant-slow.json` (rate 1/2 `time_mapping`,
  one segment `[0,48)`, `world_at_start` 24): independently re-verified
  — complete diff vs `solution.json` is the single added field.
- Render exit 0; ffprobe 576×324, 96 frames, 4.000 s (table above).
- `frame` probes (independently spot-verified): montage 95 slow →
  world 47 (exact 95/2) vs solution → world 71. Odd locals floor
  under `hold` exactly as predicted.
- Pilot-confessed literal deviation: `modules` auto-created
  `variant-slow.manifest.json` beside the MP4 (same pattern as the
  freeze/orbit variants); no overwrite occurred.
- Pilot-observed engine note: rehearsal manifest `world_end` for a
  `time_mapping` shot reports the legacy identity end (72), not the
  mapped end; cut samples and `frame` probes apply the mapping
  correctly. Recorded here as an observed summary-field limitation.
- **Costs (pilot-reported): 15 tool calls, ≈3 min estimated wall,
  tokens not reported.** No audience-comprehension claim was made;
  such judgment is NOT_RUN (not observed).

## Gates

- **Baseline (pristine `cbb2feb`, SAI-083 files moved aside):**
  `cargo test --release --locked` exit 0 (all test binaries pass).
- **With the SAI-083 tree:** `cargo test --release --locked` exit 101.
  Sole failure: `tests/sai065_academy.rs`
  `clean_export_contains_every_input_and_resolves_links` —
  assertion `left == right`, left 41 (embedded export count), right
  111 (110 course files on disk + 1). The other three academy tests
  pass; no engine code was changed. **Precise gap:** the embedded
  academy is an explicit allowlist in `src/academy.rs` (engine code,
  outside this task's write scope). Every course file added under
  `docs/examples/action-cinema/` must be appended there (and
  re-embedded) for the export and this test to agree again — the same
  sync SAI-065 performed for its evidence files. Until then:
  `cinematic --academy` export of the new material is NOT_RUN and the
  suite gate is FAIL for this one count coupling (not for behavior).
- **Clean-shell rerun** (`env -i`, binary symlinked onto PATH, fresh
  destinations in scratch): compose 0, render 0, repair 0, check-film
  `passed/match True`, package 0, `--validate` `True/True`, ffprobe
  120 frames / 5.000 s — every documented harbor command reproduces
  from the guides alone.
- **Package validate on committed package:** PASS (above).

## Per-AC verdicts

| AC | Verdict | Evidence |
|---|---|---|
| 1. Lessons 1/2/4 baseline retained + single-variable variants; humanoid + station surfaces; freeze/orbit as they really exist | PASS (artifacts/commands) | Hash proof (37 SAME, 4 README appends); variant diff table; freeze frame proof (world 48 held F72–F95); orbit manifest `modo: orbital`; humanoid/station compiled diffs; recipe-guard negative probe. Embedded-export inclusion: NOT_RUN (allowlist gap above) |
| 2. Original harbor scene (boat, creature, waves, reveal): real MP4, validated package, Director sheets, measurable constraints | PASS with declared surface limits | harbor.mp4 ffprobe; repair table (450 cm, 96.69 %, F102 named); check-film PASS; package `--validate` PASS; Director before/compare (legacy fail→pass, harbor subjects honestly `unknown`). Recipe-geometry rendering and harbor-subject Director verdicts: NOT_RUN (library/probe-layout gaps) |
| 3. Final montage via assembly contract; novice-rerunnable docs; fresh-agent pilot with costs; no unobserved audience claims | PASS | Assembly build/export (216 frames, 9.000 s); clean-shell rerun all exit 0 from guides alone; pilot report + independent reverification (15 tool calls, ≈3 min, tokens not reported). Audience comprehension/surprise: NOT_RUN (never observed) |

## NOT_RUN / gap list (complete)

1. CLI recipe→geometry resolution does not exist (library-only):
   recipe verdicts via CLI NOT_RUN; placements are typed proxies.
2. `lab --director` CLI accepts no supplied subject observations and
   measures the Puerto probe layout: non-legacy declared subjects
   stay `unknown` (by design here; never reported as pass).
3. `cinematic --context` coverage counts omit `recipes` (recipes are
   still validated; negative probe above).
4. Embedded academy export (`cinematic --academy`) does not contain
   SAI-083 material until `src/academy.rs` allowlist is extended;
   consequently `cargo test` is red on the single export-count
   assertion with this tree present (baseline green proven).
5. `modules` rehearsal summary `world_end` is not mapping-aware for
   `time_mapping` shots (pilot-observed; probes/samples correct).
6. No audience observation: comprehension/surprise NOT_RUN.
7. No in-browser rendering check of Director HTML sheets beyond
   generation + JSON report inspection (no browser was driven).

## Costs (implementer)

- Binary build (release, locked): ≈79 s once; test suites were run
  from cache thereafter (baseline full suite ≈2 min wall).
- All renders/packages/Director sheets were produced by the exact
  documented commands above; output sizes are in the tables.
- Pilot costs are reported in the pilot section (15 tool calls,
  ≈3 min estimated, tokens not reported).
