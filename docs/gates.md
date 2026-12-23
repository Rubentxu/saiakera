# Quality and cost gates (SAI-038; measured and tuned in SAI-050; feature-aware lanes in SAI-099; separate GPU guarantees in SAI-105; evidence reuse and impact routing in SAI-106; impact map corrected in SAI-111; empty-selection guards and direct/union routing in SAI-118; one executed plan and fast gate regressions in SAI-141; SDK/native-schema/recipe routing in SAI-175; feature-bound inventory routing in SAI-204; grouped lane-mcp invocations measured in SAI-222)

Reproducible mechanism: [`scripts/gates.sh`](../scripts/gates.sh).
Each gate prints `STEP-RESULT`/`GATE-RESULT` lines with `cold`,
`duration_s` (clock `date +%s%N`, nothing invented) and
`result`. Exit: `0` PASS, `1` FAIL, `3` NOT_RUN.
Each `cargo test` step also prints one `TEST-RESULT` line per
target (`lib`, `bin`, `sai023_sdk`, `mcp_stdio`, `doc`) with
`passed/failed/ignored/measured/filtered_out` and `exec_s`
(cargo's own `finished in`, pure execution; compile time stays
in the step's `duration_s`).
`CARGO_TARGET_DIR` is set to `$PWD/target` and `TMPDIR` to
`target/.tmp` (with `/tmp` full, `cc` dies writing temporaries).
Since SAI-099, `g0` and the `lane` commands additionally print one
`SELECTED gate=… filter=… count=…` line per filter (plus a
`SELECTED-RESULT` timing for the `--list` compile): a filter matching
zero tests fails the gate instead of passing vacuously. Since
SAI-118 the same guard covers caller-supplied `g1` filters
(aggregate across all targets; a misspelled selector is named with
`count=0`), and `g1`/`g2` also print an `EXECUTED-RESULT` line and
FAIL when cargo exits 0 but the aggregate passed+failed across every
binary is zero. Individual empty binaries never fail a selection
whose aggregate matches every requested selector. Since
SAI-106 the reusable lanes (`g0`, `lane default`, `lane parry`,
`lane rapier`, `lane media`) may reuse a prior `PASS` record keyed by
the lane's exact inputs (see the SAI-106 section below); every other
entrypoint — `g1`, `g2`, `g3`, `all` and the `gpu-capability` /
`gpu-render-parity` / `gpu-media` lanes — always executes, and a
`FAIL`/`NOT_RUN` is never stored or reused. Cargo's own fingerprint
freshness may still skip recompiling unchanged inputs on an executed
lane.
Since SAI-105 the GPU lanes print one `GUARANTEE-RESULT guarantee=…
result=…` line per guarantee in scope and carry a `guarantee=…` field
on `GATE-RESULT`: a verdict line never claims more than the guarantee
it names, and a `PASS` in one guarantee says nothing about the others
(see the lane table and the SAI-105 section below).

**Cold** = no `.fingerprint` of the profile in the target before
the gate (compiles that profile from scratch); **warm** =
artifacts already present. The method to reproduce cold is
`rm -rf target` before the first run.

## AC ↔ previous-state contrast (audit 2026-12-18)

| AC | Already existed | Was missing | Done by SAI-038 |
|---|---|---|---|
| 1. Separate pure/integration/multimedia | Separate Cargo targets: unit in `src/` (lib+bin), external integration `tests/sai023_sdk.rs`, `tests/mcp_stdio.rs` (empty without `mcp` feature); `repetir-sai020.sh` repeated the SAI-020 CLI | Single level, multimedia as gate, Puerto as gate, durations | g0–g3 levels in `scripts/gates.sh` without moving tests |
| 2. Duration and result per gate, cold vs warm | Nothing (`repetir-sai020.sh` does not time) | Everything | `STEP/GATE-RESULT` with clock and declared cold method |
| 3. Keep F72 in integration | F72 tests in `src/tests.rs`, `src/main.rs`, `src/film.rs`; `f72` case in `repetir-sai020.sh`; commands in `PUERTO.md` | F72 with Puerto codes inside the integration gate | Puerto regression in g2 (below) |

## Levels

| Gate | What runs | When |
|---|---|---|
| `g0` Development | `cargo fmt -- --check`; `cargo clippy --locked --all-targets -- -D warnings`; pure `--lib` tests in debug (historical modules + SAI-099 pure motion/procedural/geometry, see below), each filter selection-guarded | Work loop |
| `g1 [FILTER...]` Task | `cargo test --release --locked -- <filters>` (no filter: full) | Suite affected by the task |
| `g2` CPU integration | `cargo test --release --locked` + `cargo build --release --locked` + Puerto regression | Close/integration |
| `g3` Multimedia | Release build + `film two-views` + `guide --sound` + `sound` with artifact verification (ffprobe/WAV) | If ffmpeg exists; else NOT_RUN |
| `all` | g0 + g2 + g3 | Full pre-delivery |

### Feature lanes (SAI-099)

`scripts/gates.sh lane <name>` runs one feature/capability lane in
debug `--lib` (except the media lanes, which reuse the `g3` media
body, and `gpu-render-parity`, which builds and executes the spike).
Each lane declares its capability needs; a missing capability prints
`GATE-RESULT … result=NOT_RUN` and exits `3` — distinct from `PASS`
(`0`) and `FAIL` (`1`), following the existing `g3` vocabulary. The
`g0`–`g3` entrypoints and the `g2` full release gate are unchanged in
name and contract.

| Lane | Capability needs | Runs (selection-guarded) | Guarantee scope (PASS claims only this) |
|---|---|---|---|
| `lane default` | Locked default build only | The `g0` pure subset (below) without fmt/clippy | Pure debug subset |
| `lane parry` | Locked `parry-backend` deps resolvable offline (`parry3d` in tree) | `--features parry-backend`, `motion::contact::` + marker `parry_backend_agrees_with_analytic` | Parry feature tests |
| `lane rapier` | Locked `rapier-backend` deps resolvable offline (`rapier3d` in tree) | `--features rapier-backend`, `motion::physics::` + `motion::bake::` + `motion::transition::` + markers `reproducibility_bit_identical`, `physics_bake_replay_matches_direct_simulation`; since SAI-204 also `tests/sai169_evade_fall.rs` simulated-mode cases by full name (executed ≥ 9; the integration case always executes, the `--lib` part may reuse) | Rapier feature tests + sai169 simulated transfer |
| `lane combined-backend` (SAI-118) | Locked `parry-backend` **and** `rapier-backend` deps resolvable offline (both probed) | `--features parry-backend,rapier-backend`, marker `parry_backend_agrees_on_resting_contact` (selection-guarded) | Resting-contact cross-backend contract; the portable default build is untouched |
| `lane mcp` (SAI-118) | Locked `mcp` tree resolvable offline | `--features mcp`: `mcp::` unit tests + `tests/mcp_stdio.rs` clients in ONE grouped run (SAI-204: one selection list, four independently required names, executed ≥ 4); since SAI-204 also `tests/sai174_oracle.rs` (`mcp,opensandbox`, ≥ 4, release profile — AC6 exceeds its 600 s allowance in debug), `tests/sai180_overlay_journey.rs` offline cases incl. its MCP stdio case plus the live guest case labelled `kind=live` (≥ 7 total), `tests/sai157_opensandbox.rs` offline + live-labelled (≥ 6), `tests/sai158_offline.rs` (≥ 10), `tests/sai158_codemode.rs` live-labelled (≥ 7), and the single `mcp` cases in `tests/sai064_surfaces.rs` / `tests/sai144_discovery.rs` (≥ 1 each). Live cases exercise the real service only with their endpoint env set; without it they assert the `NOT_RUN` diagnosis (offline check, never live evidence). Each target is selection-guarded by full name and execution-validated with its required minimum; always executes, never reuses | MCP stdio surface + feature-bound journeys |
| `lane vector` (SAI-099; inventory completed SAI-204) | Locked `vector-render` deps resolvable offline (`vello_cpu`, `kurbo`, `peniko`, `skrifa` in tree) | `--features vector-render`: `vector::` unit tests + marker `vector_probe_declares_cpu_device`, plus `tests/sai179_vector.rs` integration cases by full name (executed ≥ 6; the integration case always executes, the `--lib` part may reuse). In the certification/unknown full sets since SAI-204; no PipelineK stage exists yet, so routed script runs select it via `plan`/`plan-has` | Headless vector rasterizer (unit + integration) |
| `lane sdk` (SAI-147, routed by SAI-175) | `node` + `npm` + resolvable `tsc` + cargo release build (offline; zero npm deps) | Release build + `tsc -p tsconfig.json` + `tsconfig.check.json` (positive/negative brand fixtures) + `check-contracts.mjs --self-test` (regenerated-types byte-compare, schema fingerprint, limits/describe vocabulary, with its intentional-rename self-test) + `node --test` suite incl. clean consumer (15 tests; SAI-175 empty-suite guard prints `SDK-EXECUTED-RESULT` and fails a zero-named-test run); always executes, never reuses, never collapses into `g2` | Typed SDK consumer contracts: generated types vs live schemas |
| `lane direct` (SAI-118) | Locked default deps resolvable offline | Release `--lib`: `lab::tests::` + `modules::tests::` + `diagnose::tests::` + `academy::tests::` (selection-guarded; exact-key reuse like `lane media`) | Direct lab/modules/camera/manual contracts |
| `lane media` (SAI-105) | `ffmpeg` + `ffprobe` on PATH | Shared `g3` body: release build + film/guide/sound with ffprobe/WAV artifact checks | `media` — encode + AV artifacts; no GPU claim |
| `lane gpu-capability` (SAI-105) | Hardware Vulkan device: render node + `vulkaninfo` reporting a discrete/integrated/virtual GPU (llvmpipe CPU does not count) | Probe only: device/driver/API/type + revision evidence. Executes no render, produces no media | `gpu-capability` — device present; no render, no media claim |
| `lane gpu-render-parity` (SAI-105) | Hardware Vulkan device + `cargo` + locked spike deps resolvable offline | Builds the spike offline, then really executes `resolved` (GPU) and `resolved-cpu`, plus the forced-no-device probe; parses exact CPU/GPU agreement metrics | `gpu-render-parity` — real render parity on this host; no media claim |
| `lane gpu-media` (alias) | `ffmpeg`/`ffprobe` **and** the hardware Vulkan device above | Union of `lane media` + `lane gpu-capability` with separate `GUARANTEE-RESULT` lines; `FAIL` (media) dominates `NOT_RUN` (capability) | `media+gpu-capability` — **never** render parity |

Marker filters name feature-gated tests, so a lane whose feature
silently compiled its gated tests out fails the selection guard
instead of passing on the pure subset alone (proven by probe in the
SAI-099 section below). `lane gpu-media` is kept as a compatibility
alias (the SAI-099 name) for exactly the first two guarantees: its
`PASS` means the media checks ran green and a hardware GPU device
was probed present, with each verdict also printed separately as
`GUARANTEE-RESULT guarantee=media` / `guarantee=gpu-capability`. It
never executed the Bevy spike and still does not. Real render
execution is certified only by `lane gpu-render-parity`, which runs
the spike under `spike/` as-is (run-only: its logic and tracked
`spike/evidence/` files are never rewritten by a lane) and records
the agreement metrics ([DISTRIBUTION.md](DISTRIBUTION.md),
`spike/RESULTADO-091.md`).

`g0` prongs are independent since SAI-099: a failing prong (for
example the pre-existing `cargo fmt --check` drift in
`src/cinematic_project.rs` and `src/main.rs`, present at `6a57900`)
fails the gate but no longer short-circuits clippy/tests, so every
prong's verdict stays visible in the output. While the drift stands,
`g0` reports `FAIL` with clippy and the test subset still measured —
previously the fmt step hid them and SAI-084/095 had to re-run those
steps directly to prove them.

Filtered `g1` examples (filters are test-name substrings):
`g1 f72` (frame-72 integration tests), `g1 scene::`,
`g1 film::`, `g1 planner` (planner sweep in release).
Unfiltered `g1` repeats the `g2` test step exactly; prefer
`g2` then, which adds the Puerto regression.

Declared trap: tests with `cfg_attr(debug_assertions, ignore)`
(`src/film.rs`, `src/planner.rs`, `src/takes.rs`) measure full
frames/assemblies and only run in release. g0 (debug) is fast
but **not** the full suite; g2 is.

### Puerto regression (g2, AC3)

Against the `PUERTO.md` contract, with the release binary:

- `inspect examples/puerto.json` → **2** (the original take fails by design)
- `plan examples/puerto.json` → **0** and `patch != null`
- `diagnose examples/puerto.json examples/near.json` → **2** and
  `first_failure.frame == 72` (F72 kept, not just the code)
- `diagnose examples/puerto.json examples/near.json 72` → **2**, `frame.frame == 72`
- `film examples/two-views.json` → **0**; `frame ... 59` and `frame ... 60` → **0**
- `still examples/puerto.json 72 examples/near.json` → non-empty JPEG

## Real measurements (SAI-050, 2026-12-18)

Method: before = commit `72787ad` (unchanged `gates.sh`),
after = the SAI-050 script, same machine and commands.
Linux x86_64, 64 cores, `rustc 1.99.0 (b940084d7 2026-09-28)`,
`cargo 1.99.0`. Cold = `rm -rf target` first; warm = immediate
rerun. Durations are the script's clock. The machine was
shared and loaded during the whole session (1-minute
`loadavg` between 27 and 83 on 64 cores, falling over the
session), so cold-compile figures vary widely between runs;
execution counts are exact and identical before/after.
Antecedents: SAI-038 measured on `0a63828` (g0 cold 47.95 s /
warm 7.80 s; g2 cold 168.39 s / warm 81.87 s, before the
SAI-044 single-core unification); see
[core-baseline.md](core-baseline.md) for the SAI-044 counts.

### Before / after per gate

| Gate | Mode | Before | After |
|---|---|---|---|
| g0 | Cold | 109.27 s PASS — fmt 0.92, clippy 51.85, tests 56.47; lib 60 passed / 10 ignored / 178 filtered | 64.91 s PASS — fmt 0.79, clippy 23.70, tests 40.33; lib **82 passed** / 14 ignored / 152 filtered |
| g0 | Warm | 6.97 s, 6.85 s PASS (exec 5.51, 5.30) | 6.32 s, 6.42 s PASS (exec 4.96, 5.12) |
| g1 `f72` | Warm | 18.01 s PASS — lib 3 + bin 2 tests, lib exec 13.40 s | 11.45 s PASS — same 5 tests, lib exec 9.02 s |
| g1 `scene::` | Warm | 5.62 s PASS — lib 26 tests, exec 0.00 s | — (same selection; TEST-RESULT lines added) |
| g2 | Cold | 230.66 s PASS — tests 174.59 (compile ≈110 + exec ≈61), build 50.83, Puerto ≈4.9 | 145.41 s PASS — tests 120.62 (exec lib 47.83 + bin 4.89 + sdk 0.42), build 20.17, Puerto ≈4.6 |
| g2 | Warm | 100.06 s, 80.51 s PASS (lib exec 64.11, 66.79) | 66.98 s, 59.67 s PASS (lib exec 54.09, 46.01) |
| g3 | Warm | 8.27 s PASS — guide 6.63 s; MP4 120 frames / 5.0 s, WAV 240000 samples | 6.72 s PASS — guide 5.69 s, same artifacts |
| MCP target* | First / warm | 52.01 s wall (compile 51.66 + exec 0.26), 1 passed | unchanged by SAI-050; warm rerun 0.40 s wall |

\* Not part of g0–g3: `cargo test --release --locked
--features mcp --test mcp_stdio`, measured directly.

The after-cold figures are lower, but the change cannot claim
that: it only widens the g0 filter and adds output plumbing.
Load fell during the session and page caches warmed; treat
cold compile time on this machine as variable (±40%) and
execution time as the comparable figure — g0 exec is
unchanged (5.51 s before, 5.51 s cold / 4.96–5.12 s warm
after) despite 22 more tests.

### Per-target counts and execution (release, g2)

| Target | Passed | Ignored | exec_s (before cold / warm) | exec_s (after cold / warm) |
|---|---|---|---|---|
| lib (`src/lib.rs`) | 247 | 1 | 55.42 / 64.11, 66.79 | 47.83 / 54.09, 46.01 |
| bin (`src/main.rs`) | 84 | 0 | 5.13 / 17.30, 4.96 | 4.89 / 4.73, 5.51 |
| `sai023_sdk` | 3 | 0 | 0.44 / 0.71, 0.46 | 0.42 / 0.42, 0.43 |
| `mcp_stdio` (no feature) | 0 | 0 | 0.00 / 0.00 | 0.00 / 0.00 |
| doc-tests | 0 | 0 | 0.00 / 0.00 | 0.00 / 0.00 |

Unique executed set, identical before and after: **334
passed + 1 ignored** (207+84+3 = 294 in the SAI-044
post-unification baseline; the lib has grown by 40 tests
since then, to today's 247). With `--features mcp`,
`mcp_stdio` adds **1 passed** (exec 0.26–0.27 s).

### g0 subset attribution (debug, warm, per module)

Measured module by module on 2026-12-18 (SAI-050):

| Filter | Passed | Ignored | exec_s | In g0 before SAI-050? |
|---|---|---|---|---|
| `scene::` | 26 | 0 | 0.01 | yes |
| `film::` | 27 | 10 | 5.50 | yes |
| `style::` | 4 | 0 | 0.80 | no — filter was `estilo::` (0 tests) |
| `sound::` | 7 | 0 | 1.33 | no — filter was `sonido::` (0 tests) |
| `render::` | 7 | 0 | 1.67 | yes |
| `processing::` | 10 | 0 | 5.13 | no — filter was `tramite::` (0 tests) |
| `takes::` | 1 | 4 | 0.06 | no — filter was `tomas::` (0 tests) |

Debug lib listing is 248 tests both before and after
(70 selected = 60+10 ignored, 178 filtered out → 96 selected
= 82+14 ignored, 152 filtered out). The restored 22 passed
tests already ran in g2 (release lib 247 includes them; the
4 debug-ignored `takes::` tests run in release), so the
unique set across g0+g1+g2 is unchanged — only g0's own
coverage was repaired.

### Tuning decisions, tied to the measurements

- **g0 filters fixed to the real module names.**
  `estilo:: sonido:: tramite:: tomas::` matched 0 tests
  each (verified by running them), so g0 silently covered
  60 tests instead of the documented 82. Warm cost of the
  restoration: none measurable (tests run in parallel;
  `film::`/`processing::` at ~5 s dominate the wall).
- **TEST-RESULT instrumentation added.** Cargo already
  prints per-target results, but nothing in the gate output
  contract attributed cost/counts per target; the parsing
  was redone by hand from logs for this measurement. Test
  steps now tee cargo output and emit one `TEST-RESULT` per
  target (see header). Gate semantics, exit codes and
  selection unchanged except the g0 fix above.
- **No `Cargo.toml` profile change.** Warm targets are met
  without one (below); a profile change taxes every cold
  compile for all users. Revisit only if warm g0 exec —
  dominated by `film::` (5.50 s) and `processing::` (5.13 s)
  in debug — grows past target.
- **g2 structure left alone.** Warm g2 is execution-bound
  (lib exec 46–67 s of a 55–90 s test step; build step
  0.11–1.65 s, Puerto regression ≈4–6 s of which `plan`
  ≈3–5 s). Cold g2 is compile-bound (~110 s test compile +
  ~51 s plain-binary recompile before). The plain
  `cargo build --release` recompiles the `saiakera` crate
  because the test build enables `test-support` through
  the dev-dependency (SAI-044) — a different fingerprint,
  inherent and cold-only. Removing it would mean touching
  the SAI-044 design, out of scope here.
- **g0 cold clippy duplication kept.** Cold g0 compiles
  twice (clippy `--all-targets` 23.70–51.85 s, then the
  test profile 40.33–56.47 s) because clippy artifacts are
  not reused by `cargo test`. Warm clippy is 0.20–0.24 s,
  so this costs nothing where the target applies;
  dropping `--all-targets` would weaken lint coverage of
  tests and binary.

### Warm targets (initial budget)

| Gate | Target (warm) | Measured warm (this session) | Verdict |
|---|---|---|---|
| g0 | 15 s | 6.32–6.42 s after (6.85–6.97 s before, with less coverage) | met |
| g1 (filtered) | 60 s | 11.45 s (`f72`); 5.62 s (`scene::`, before) | met for filtered runs |
| g2 | 180 s | 59.67–100.06 s across before/after warm runs | met |

Unfiltered `g1` equals the g2 test step (55–90 s warm here)
and can exceed 60 s on a loaded machine; that is the full
suite's execution cost, not overhead to trim. Use filters
for task runs, `g2` for the full pass. No coverage was cut
to meet any target.

Discarded with measurement (SAI-038, still valid): the full
debug suite as g0 — cold it cost 339.65 s in PASS (lib 127
passed/20 ignored in 100.22 s; bin 243/24 in 146.25 s on the
pre-SAI-044 tree). That is why g0 selects the pure subset
above: `guide` (61.42 s), `package` (71.53 s), `modules`
(30.60 s) and `received` (28.40 s) in debug generate media
or sweep full rehearsals and belong to g2/g3.

## Feature-aware lanes and expanded g0 (SAI-099, 2026-12-19)

Method: base revision `6a57900` (parallel `src/motion/bake` /
`src/motion/contact` work was **not** merged at measurement time;
every lane/filter below is correct-by-construction against current
main and verified by its `SELECTED` counts in this section). Same
host throughout: Linux x86_64, 64 cores, `rustc 1.99.0
(b940084d7 2026-09-28)`, `cargo 1.99.0`; the machine was shared
(1-minute `loadavg` 20–48 during the session), so wall times are
ranges and execution counts are exact. Cold = `rm -rf target`
before the single gate run, with the log kept outside the package
tree (under `target/` or `/tmp`): a log file at the repo root is a
package file whose continuous appends retrigger `build.rs`
(no `rerun-if-changed` directive) and spurious recompiles — one
discarded cold run showed exactly that (+38.80 s), rerun clean
below. Warm = immediate rerun in the same target. Compile vs
execution split: a step's `duration_s` minus its `TEST-RESULT`
`exec_s` (cargo's `finished in`); the selection `list` compile is
its `SELECTED-RESULT duration_s`. The first run after editing
`scripts/gates.sh` also recompiled the crate for the same
`build.rs` reason; warm figures are reruns after that.

### Before / after (same base, same session)

| Gate | Mode | Before (old `gates.sh`) | After (SAI-099) |
|---|---|---|---|
| `g0` script | Warm | 1.65 s FAIL — fmt prong only; clippy/tests short-circuited and hidden | 13.95 s FAIL — fmt 1.63 FAIL, clippy 0.24 PASS, list 0.27, tests 11.73 (exec 11.61); FAIL is the fmt prong alone |
| `g0` test step (direct `cargo test`) | Warm | 98 passed / 16 ignored, exec 10.34–10.56 s | 237 passed / 16 ignored, exec 10.06–10.24 s (direct) |
| `lane default` | Warm | — (did not exist) | 12.83 s PASS (list 0.12, exec 12.47 this run; exec range across runs 10.06–12.60 under load) |
| `lane parry` | Warm | — | 0.45 s PASS, 14 passed / exec 0.00 s |
| `lane rapier` | Warm | — | 14.99 s PASS, 42 passed / exec 14.42 s (debug sim cost) |
| `lane gpu-media` | Warm | — (`g3` alone: 7.01 s PASS after) | 8.20 s PASS (guide 6.26 s; GPU probe AVAILABLE) |
| `g2` (preserved) | Warm-ish | — | 104.59 s PASS, lib 526 passed / 1 ignored (exec 58.49 s) + Puerto/F72; `g2` code untouched |

The warm `g0` script total is not comparable before/after as a
speed figure (before skipped two prongs; after runs all of them):
the comparable test-step exec is unchanged (the 139 added tests
cost no measurable wall time — parallel harness, `film::` tail
dominates). Against the SAI-099 proposal (`<30 s` warm `g0`):
**met** — 13.95 s warm including fmt + clippy + selection list,
verdict `FAIL` only because the pre-existing fmt prong fails. It
also meets the SAI-050 warm target (15 s) on a tree whose debug
lib listing has grown from 248 tests (SAI-050) to 527.

### Per-filter attribution (debug `--lib`, warm, this session)

Historical filters re-measured on the current tree (exec_s):

| Filter | Passed | Ignored | exec_s |
|---|---|---|---|
| `scene::` | 32 | 0 | 0.01 |
| `film::` | 36 | 12 | 9.42 |
| `style::` | 4 | 0 | 0.69 |
| `sound::` | 7 | 0 | 1.14 |
| `render::` | 7 | 0 | 1.62 |
| `processing::` | 10 | 0 | 4.68 |
| `takes::` | 2 | 4 | 0.06 |

SAI-099 pure additions (each ≤0.12 s exec; entered `g0` /
`lane default`):

| Filter | Passed | Ignored | exec_s |
|---|---|---|---|
| `motion::rig::` | 13 | 0 | 0.00 |
| `motion::ik::` | 14 | 0 | 0.00 |
| `motion::clip::` | 16 | 0 | 0.00 |
| `motion::contact::` | 13 | 0 | 0.00 |
| `motion::bake::` | 10 | 0 | 0.02 |
| `motion::transition::` | 11 | 0 | 0.03 |
| `procedural::` | 31 | 0 | 0.05 |
| `geometry::` | 21 | 0 | 0.04 |
| `modules::transforms::` | 10 | 0 | 0.12 |

Left out deliberately, with counts: `motion::physics::` (2 listed
in the default build — the feature-off honesty tests; the module
is the Rapier seam, covered by `g2` and the rapier lane) and the
rest of `modules::` (58 listed incl. the rehearsal/sweep tests
SAI-038 measured at 30.60 s in debug; they stay in `g2`/`g3`).
Feature lanes on this host: parry `motion::contact::` = 14
(13 pure + marker 1), 14 passed; rapier `motion::physics::` = 11,
`motion::bake::` = 15, `motion::transition::` = 16 (markers 1+1),
42 passed. Debug lib totals listed: default 527, parry 528,
rapier 546.

### Cold vs warm (compile / execution split)

| Gate | Cold total | Compile part | Execution part | Warm total (above) |
|---|---|---|---|---|
| `g0` | 92.99 s FAIL (fmt) | fmt 1.47 FAIL + clippy 34.90 + list 46.35 | exec 10.07 (step wall 10.19) | 13.95 s FAIL (fmt only) |
| `lane default` | 57.99 s PASS | list 48.16 | exec 9.63 (step wall 9.76) | 12.83 s PASS |
| `lane parry` | 54.92 s PASS | list 54.46 | exec 0.00 | 0.45 s PASS |
| `lane rapier` | 67.70 s PASS | list 53.12 | exec 13.96 (step wall 14.26) | 14.99 s PASS |
| `lane gpu-media` | 44.12 s PASS | release build 36.88 (`cold=true`) | guide 5.67 + film/sonido ≈0.02 + probe | 8.20 s PASS |

Baseline comparison (SAI-038/050 numbers above): SAI-050 cold
`g0` was 64.91 s and warm 6.32–6.42 s on the then-248-test tree
(82 passed in the subset, exec ≈5.1 s, `film::` 5.50 s). On the
current 527-test tree the old filters alone now yield 98 passed
with a 9.42 s `film::` debug tail — the warm growth is tree
growth, not SAI-099 overhead (expanded exec 10.06–10.24 s direct,
same session). Cold figures are compile-bound and load-sensitive
on both sides; the comparable invariant is execution, which the
expansion did not measurably change. The SAI-038 full-debug-suite
cold figure (339.65 s) is why `g0` still selects a subset: the
selection grew from 98 to 237 passed, it did not become the
whole suite. `lane gpu-media` on this host: media PASS (guide
MP4 120 frames / 5.0 s, WAV 240000 samples — same artifacts as
SAI-050 `g3`) and `GPU-PROBE result=AVAILABLE NVIDIA GeForce
RTX 4060 Ti`; on a host without a hardware Vulkan device the
lane reports `NOT_RUN` (exit 3) by construction — probe-proven
below, not by removing this host's GPU.

### Negative probes (selection guard + NOT_RUN paths)

Run against a throwaway copy of `gates.sh` with deliberate
breakages (copy deleted after; the committed file was never
modified for these):

- Typo filter `motion::rig_typo_probe::` in `lane default` →
  `SELECTED … count=0`, gate `FAIL` exit 1, test step skipped
  (no `TEST-RESULT`): zero-selection can no longer pass.
- Rapier lane with its feature swapped away (markers compiled
  out; pure counts still 2/10/11) → both markers `count=0`,
  gate `FAIL` exit 1.
- Parry package renamed to a missing name → `CAPABILITY …
  result=NOT_RUN`, `GATE-RESULT … NOT_RUN`, exit 3, no compile.
- `ffmpeg`/`vulkaninfo` forced missing → `GPU-PROBE
  result=NOT_RUN`, `lane-gpu-media` `NOT_RUN` exit 3; standalone
  `g3` under the same probe `NOT_RUN` exit 3 (contract preserved).

Decisions recorded: the selection guard covers `g0` + lanes
(our controlled filters) and deliberately not caller-supplied
`g1` filters (entrypoint compatibility; `g2` is unfiltered). The
feature capability probe is locked offline tree resolution;
a compile/test failure after `AVAILABLE` is a `FAIL` (code
verdict), only unavailable deps are `NOT_RUN`. No result-reuse
caching was implemented (default per SAI-099 preserve clause).

## Separate GPU guarantees (SAI-105, 2026-12-19)

Before SAI-105, `lane gpu-media` fused the `g3` media checks with a
Vulkan device probe: its `PASS` read as GPU certification although
it never executed the Bevy renderer and never compared CPU/GPU
output. SAI-105 splits that fused lane into three independently
verdicted guarantees (table above), each printing
`GUARANTEE-RESULT guarantee=<name> result=…` and carrying
`guarantee=<name>` on its `GATE-RESULT` line:

- `media` — encode + AV artifacts (the unchanged `g3` body via
  `run_media_checks`): release `film`/`guide --sound`/`sound` runs
  plus ffprobe frame/duration and WAV format verification.
- `gpu-capability` — device/driver/Vulkan probe as before
  (`gpu_device_available`), now reporting device name, driver,
  API version and device type (`GPU-PROBE`) plus the tree revision
  (`GPU-EVIDENCE`). Executes nothing.
- `gpu-render-parity` — real Bevy execution: offline spike build,
  `resolved` (GPU) and `resolved-cpu` runs captured under the
  gate's `$TMP` (tracked `spike/evidence/` files are never
  rewritten; `spike/` logic is executed as-is), a
  forced-no-device honesty probe, and an exact-agreement parser.
  `PASS` requires both summaries to pass, the forced probe to exit
  2 with a `device_absent` row, and every metric exact on this
  fixture: ID-buffer disagreement 0, unknowns 0/0, actor-mask
  disagreement 0, skin delta 0 and union mismatch 0. A
  `device_absent` exit 2 from the GPU run is `NOT_RUN` (capability
  lost — never `FAIL`-by-ambiguity); missing device, toolchain or
  locked spike deps are likewise `NOT_RUN` exit 3, checked before
  any build. A build/test failure after capabilities resolve is
  `FAIL`, mirroring the SAI-099 feature lanes.
  SAI-119: the parser also binds the evidence to the actual
  renderer run before trusting any metric. The GPU `startup`
  adapter must name a hardware Vulkan device (Discrete,
  Integrated or Virtual GPU — never `Cpu`/`Other`) with a
  non-empty name and driver, every GPU row must carry
  `mode=resolved` and the CPU summary `mode=resolved-cpu`, no
  required row may repeat, every required count must be a
  present JSON integer (`null`, strings, floats, bools and
  negatives are invalid evidence), totals must equal their
  parts and be non-zero, skin counts must be non-empty with
  `delta_px == gpu_skin_px - cpu_skin_px`, and every ratio
  must be finite, within `0..=1` and consistent with its
  counts within the spike's `{:.6}` print rounding (`1e-6`).
  Any contradiction is `FAIL` (an invalid measurement), never
  `NOT_RUN`; `NOT_RUN` stays reserved for an unavailable GPU.
  `scripts/gates-parity-regression.sh` exercises this parser
  contract on synthetic JSONL on CPU; it executes no render
  and claims no hardware parity — only the real lane above
  records an attributable parity run on equipped hardware.
  SAI-133: the parser also validates the full producer-shaped
  log when those rows are present, against the producer's own
  contract — mask totals must fit the frame total and hero/pier
  parts must sum to it with agreeing deltas, skin whole-buffer
  counts must be feasible (`max(cpu,gpu) <= union <= cpu+gpu`,
  union within the frame, the
  intersection/disagreement identity intact, whole-buffer
  disagreement zero, GPU unknowns zero), and the `skin_gate` /
  `rgb` rows must carry `mode=resolved` with a true gate. An
  impossible union, a mask total breaking the frame, divergent
  hero deltas or a false skin gate is `FAIL` with a
  field-specific reason, never a pass by minimal shape; the
  audit probe's minimal valid log (no mask agree/ratio, no
  skin union) still passes, as the regression pins.

Decision recorded: `lane gpu-media` is **kept as a compatibility
alias**, not removed. It maps to the union of `media` and
`gpu-capability` only — exactly what its `PASS` ever meant — with
the SAI-099 precedence preserved (`FAIL` dominates `NOT_RUN`) and
with the two verdicts now also printed as separate
`GUARANTEE-RESULT` lines (`guarantee=media+gpu-capability` on the
gate line). It never runs the spike; parity is claimed only by
`lane gpu-render-parity`. Callers that quoted the alias keep
working; callers that need render evidence must request the
parity lane (or its `SAIAKERA_LANE_GPU_RENDER_PARITY=1` pipeline
stage) explicitly.

Measured on this host (RTX 4060 Ti, driver 620.85.02, Vulkan API
1.4.357 via `vulkaninfo`, revision
`aae297a9c5de6e7e52dca723ab20b96cd35c8680` throughout; gates env
`CARGO_TARGET_DIR=$PWD/target`). Cold spike build alone:
4m31s (`cargo build --release --offline --manifest-path
spike/Cargo.toml`). Lane figures are the script's own
`duration_s` clock; the first `media` run's build step waited on
the cargo lock behind that parallel spike build, so its wall time
is an upper bound, not the compile cost.

| Lane | Run | Verdict lines (verbatim) |
|---|---|---|
| `lane gpu-capability` | Warm, 0.75 s | `GPU-PROBE result=AVAILABLE device="NVIDIA GeForce RTX 4060 Ti" driver="620.85.02" api="1.4.357" type=PHYSICAL_DEVICE_TYPE_DISCRETE_GPU`; `GUARANTEE-RESULT guarantee=gpu-capability result=PASS`; `GATE-RESULT gate=lane-gpu-capability cold=false duration_s=0.75 result=PASS guarantee=gpu-capability` |
| `lane media` | Cold, 196.12 s (build step 189.51 s incl. lock wait; guide 5.69 s) | MP4 903375 bytes, `ffprobe guia.mp4: 120 fotogramas, 5.000000s`, WAV 960044 bytes / 240000 samples — same artifacts as SAI-050 `g3`; `GATE-RESULT gate=lane-media cold=false duration_s=196.12 result=PASS guarantee=media` |
| `lane gpu-render-parity` | First lane run 37.01 s (build step 35.02 s recompiling `saiakera`+spike after the product build; `resolved` 0.96 s, `resolved-cpu` 0.03 s); warm rerun 2.13 s (build 0.34 s, `resolved` 0.91 s) | `PARITY-RESULT guarantee=gpu-render-parity result=PASS id_agree=186624 id_disagree=0 id_total=186624 id_ratio=1.0 id_unknown_cpu=0 id_unknown_gpu=0 mask_disagree=0 skin_cpu=2032 skin_gpu=2032 skin_delta=0 skin_union_mismatch=0 skin_ratio=0.0 device="NVIDIA GeForce RTX 4060 Ti" driver="620.85.02" backend=Vulkan device_type=DiscreteGpu revision=aae297a9… problems=none`; forced probe `PARITY-LIMITATION forced_no_device_rc=2 kind=device_absent confirmed=true` |
| `lane gpu-media` (alias) | Warm, 7.06 s (guide 5.47 s) | `GUARANTEE-RESULT guarantee=media result=PASS` + `GUARANTEE-RESULT guarantee=gpu-capability result=PASS`; `GATE-RESULT gate=lane-gpu-media cold=false duration_s=7.06 result=PASS guarantee=media+gpu-capability` |

The parity numbers reproduce SAI-091/102 exactly (ID agreement
186624/186624, ratio 1.000000 in the spike's own JSONL formatting;
skin 2032=2032). Negative probes (same farm `PATH` without
`vulkaninfo`/`ffmpeg`/`cargo`, removed after): `lane
gpu-capability` → `GPU-PROBE result=NOT_RUN`, gate `NOT_RUN`,
exit 3; `lane gpu-render-parity` → gate `NOT_RUN`, exit 3 (no
build attempted); `lane media` → `NOT_RUN lane-media:
ffmpeg/ffprobe not on PATH`, gate `NOT_RUN`, exit 3. Direct
forced run `SAI091_FORCE_NO_DEVICE=1 sai024-bevy-spike resolved`
prints `{"row":"limitation","kind":"device_absent","status":
"simulated_absent",…}` and exits 2 — the honesty seam the parity
lane re-checks on every run. Pipeline stages for all three
guarantees are opt-in in both PipelineK pipelines
(`SAIAKERA_LANE_MEDIA` / `_GPU_CAPABILITY` /
`_GPU_RENDER_PARITY=1`, `whenEnvPresent` pattern as in SAI-099);
unrequested stages are declared `NOT_RUN` by omission, never
counted `PASS`. `g0` re-spot-checked at this revision: `FAIL` on
the pre-existing fmt prong only (clippy `PASS`, all 16 filters
`SELECTED` > 0, lib 263 passed / 16 ignored) — SAI-099 behaviour
unchanged. No product source changed (`src/`, manifests and
lockfiles untouched; the lanes only execute their commands).

## Evidence reuse and impact routing (SAI-106, 2026-12-19)

### Reuse keys: existing digests only, fail-closed

A reusable lane first computes a key manifest (under `target/.gates-tmp-*`,
then hashed) and looks for `target/.gates-reuse/<lane>-<key>.record`
containing exactly that key and `result=PASS`. Only `PASS` is ever
stored (atomic rename); a `FAIL` deletes any record for the key.
SAI-113: a forced run with reuse off still computes its key, so its
`FAIL` deletes the stored `PASS` for that key (it never stores one);
an earlier success can therefore never be resurrected for the same
key, while records under different keys are untouched.
`SAIAKERA_GATE_REUSE=0` (or any other value) disables reuse and the
lane executes. Any unavailable component — no git revision, missing
`git`/`rustc`/`cargo`/`sha256sum`, a missing SAI-047 semantic
constant, an unreadable input file — prints
`REUSE-RESULT state=unavailable` and executes normally. Records live
in the gitignored target dir and die with it; no product evidence
format is created (the certification/`bytes-manifest` schemas are
unchanged and are not written by gates).

Key components, all reusing digests the project already records: the
gate-side manifest schema line (`saiakera.gate-reuse-key.v1`), lane,
profile and the exact command string (features + filters), the git
`HEAD` revision (the same `build_revision` recorded in `VERSION.json`
and in `saiakera.certification-evidence.v1` manifests), `rustc -vV`,
`cargo --version`, `uname -srm`, the four SAI-047 semantic-version
constants that `build_provenance()` reports
(`DOCUMENT_REVISION_VERSION`, `MEASURER_SEMANTIC_VERSION`,
`EVALUATOR_SEMANTIC_VERSION`, `RENDERER_SEMANTIC_VERSION`), SHA-256 of
`Cargo.lock`/`Cargo.toml`/`build.rs`/`scripts/gates.sh`, any
`rust-toolchain*`/`.cargo/config*` file present, per-lane extras, and
per-file SHA-256 lines (the same digest style as the bytes-manifest
and certification artifact digests) over the lane's input paths.
`build_provenance().source_fingerprint` is deliberately **not** the
key: it covers only `scene.rs`/`planner.rs`/`film.rs` and its own
documentation states it never invalidates anything, so keying a lane
on it alone would reuse across changes it cannot see. The per-document
SAI-047 fingerprints (document revision, geometry, evaluation,
render) are runtime outputs of executing the binary on a document,
so the gate instead hashes the input documents' bytes — any byte
change misses (a canonical-equivalent reformat also misses; safe),
and no product code changes. Keying a stored lane record on a
*future* product manifest field remains a separate seam, not
implemented here.

Per-lane input enumeration (everything the outcome can depend on):

| Lane | Key inputs beyond the common components | Reuse? |
|---|---|---|
| `g0` | `src tests examples fixtures docs/examples docs/MANUAL.es.md standard` (`tests/` because clippy `--all-targets` + fmt cover it; the manual is enumerated explicitly because `src/academy.rs` embeds it outside `docs/examples` — SAI-113); extras `rustfmt --version`, `cargo clippy --version`; cmd = fmt + clippy + pure-subset filters | yes, PASS only |
| `lane default` | `src examples fixtures docs/examples docs/MANUAL.es.md standard tests/fixtures` (the `--lib` sources plus everything they embed/read: `examples/*.json` via `include_str!`, `docs/examples/**` and `docs/MANUAL.es.md` embedded by `src/academy.rs`, `tests/fixtures` by `src/budget.rs`); cmd = pure-subset filters | yes, PASS only |
| `lane parry` | same paths as `default`; cmd carries `--features parry-backend` + run/marker filters; capability probe still runs before any hit, so a now-missing dependency reports `NOT_RUN` | yes, PASS only |
| `lane rapier` | same paths as `default`; cmd carries `--features rapier-backend` + filters; probe first, as above | yes, PASS only |
| `lane media` | same paths as `default` (the release binary embeds `docs/examples` and reads `examples/*.json`); extras = first lines of `ffmpeg -version` / `ffprobe -version` (attempted only when both exist, so missing tools still reach the `NOT_RUN` path with a different, never-stored key) | yes, PASS only |
| `g1` | caller-supplied filters are the task surface; unfiltered `g1` repeats `g2` | **no** |
| `g2` / `all` | release authority (SAI-099 `g2`-equivalent): full suite + Puerto regression execute on every invocation | **no** |
| `g3` | release multimedia variant; `lane media` is its reusable task-level form | **no** |
| `lane gpu-capability` | the probe *is* the lane (~1 s measured); a stored PASS would claim a device present without probing | **no** |
| `lane gpu-render-parity` | live-device execution is the guarantee; probe facts cannot exhaustively key live driver/kernel state, and the warm lane is already ~2 s (SAI-105) | **no** |
| `lane gpu-media` | union of the media body and the capability probe; reusing it would need both sub-keys and would still skip the probe that is its second half | **no** |

On a hit the lane prints `REUSE-RESULT gate=… state=hit` and its
normal `GATE-RESULT … result=PASS` (with `duration_s` = key
computation + lookup, no `TEST-RESULT`: nothing executed, and the
line says so). The selection guard is not re-run on a hit: it passed
when the stored PASS was earned on byte-identical inputs (filters are
in the key). Executed runs are unchanged in output shape.

### Impact routing

`scripts/gates.sh impact [--base REV]` classifies the changed paths
(`git diff --name-only --no-renames <base>` plus untracked files;
base = `--base`, else `SAIAKERA_IMPACT_BASE`, else `origin/main`,
else `HEAD^`) and prints `IMPACT-RESULT class=… lanes=…`.
`routed [--base REV]` runs only the selected lanes (all of them even
after a `FAIL`; `FAIL` dominates `NOT_RUN`) and prints a
`ROUTED-RESULT … scope=impact-subset` line — a routed `PASS` is a
subset verdict, never a release verdict. Since SAI-118, known
classes compose by **union** (each lane runs once, under
`class=mixed`): inert `docs-only`/`packaging` companions are set
aside and never escalate a known change (`README.md` + `src/lab.rs`
selects exactly what `src/lab.rs` alone selects). Any unknown path,
empty diff or scan failure stays `unknown` with the full lane set.

| Class | Eligible paths (every path must match) | Routed lanes |
|---|---|---|
| `docs-only` | `*.md`, `LICENSE*`, `docs/**` — except `docs/examples/**`, which the binary embeds (`src/academy.rs`) and is therefore `unknown` | none |
| `camera-only` | `examples/camera.json`, `docs/examples/action-cinema/procedural/catalog-folder/cameras/*.json` (camera declarations only; the SAI-089 bake discipline — a camera never enters a bake input digest — is the product analogue) | `lane default`, `lane direct` (diagnose over `camera.json`), `lane media` |
| `physics-engine` (SAI-111: narrowed) | solver backends behind contracts defined elsewhere, plus their tests: `src/motion/physics/rapier_backend.rs`, `src/motion/physics/tests.rs`, `src/motion/contact/parry_backend.rs`, `src/motion/contact/tests.rs` (SAI-106 routed all of `src/motion/**` here; new files under `physics/`/`contact/` are `unknown`) | `lane default`, `lane parry`, `lane rapier`, `lane combined-backend` (SAI-118) |
| `motion-contract` (SAI-111: new) | public pose/track contracts: `src/motion/rig/**`, `src/motion/ik/**`, `src/motion/clip/**`, `src/motion/bake/**` (MotionTrack format/seal/digests), `src/motion/transition/**`, `src/motion/evade_fall/**` (SAI-204), `src/motion/physics/mod.rs`, `src/motion/contact/mod.rs`, `src/motion/mod.rs`, `tests/sai169_evade_fall.rs` (SAI-204) | `lane default`, `lane parry`, `lane rapier` (incl. the sai169 simulated-mode step, SAI-204), `lane combined-backend` (SAI-118), `lane gpu-render-parity` |
| `render-resolution` (SAI-111: new) | renderer-adjacent resolution and the spike contract surface: `src/lab.rs`, `src/render.rs`, `src/modules.rs`, `src/modules/**`, `spike/src/**`, `spike/Cargo.toml` — never `none` | `lane default`, `lane direct` (SAI-118: lab/modules direct tests), `lane media`, `lane gpu-render-parity` |
| `certification` (SAI-111: new) | what defines certification: `pipelines/certification.pipeline.kts`, `scripts/gates.sh`, `scripts/gates-reuse-regression.sh`, `scripts/gates-routing-regression.sh`, `scripts/gates-parity-regression.sh` (SAI-119), `scripts/verify-cinematic-academy.sh`, `scripts/release-pipeline.sh` (the shared runner also dispatches certification) | `g0`, `g2`, `lane parry`, `lane rapier`, `lane combined-backend`, `lane mcp` (SAI-118), `lane media`, `lane gpu-capability`, `lane gpu-render-parity`, `lane sdk` (SAI-175), `lane vector` (SAI-204) (full set, as `unknown`; `lane direct`'s tests already run inside `g2` here) |
| `academy-manual` (SAI-118: new) | the embedded Academy manual only: `docs/MANUAL.es.md` (bytes embedded by `src/academy.rs`, so never inert `docs-only`) | `lane direct` (`academy::tests::`) |
| `mcp-contract` (SAI-118: new) | `src/mcp.rs`, `src/mcp/**`, `tests/mcp_stdio.rs`, `tests/sai174_oracle.rs` (SAI-204) | `lane mcp`, `lane sdk` (SAI-175) |
| `sandbox-contract` (SAI-204: new) | `src/sandbox.rs`, `src/codemode.rs`, `tests/sai180_overlay_journey.rs`, `tests/sai157_opensandbox.rs`, `tests/sai158_codemode.rs`, `tests/sai158_offline.rs` | `lane mcp` (now selects their named offline + live-labelled inventories; no schema published here, so no `lane sdk`) |
| `vector-contract` (SAI-204: new) | `src/vector.rs`, `src/vector/**`, `tests/sai179_vector.rs`, `examples/orbita-vector.json` | `lane vector` |
| `mixed` (SAI-118: new) | union of two or more known non-inert classes (inert companions excluded); an inert-only mix (`docs-only`+`packaging`) is also `mixed` with `lanes=none` | union of the member lane sets, each lane once, canonical order |
| `packaging` (SAI-111: narrowed to publication) | `pipelines/release.pipeline.kts`, `scripts/package-release.sh`, `scripts/publish-release.sh`, `scripts/release-bytes-manifest.py` (packaging is verified by the release pipeline's package/manifest/verify stages, not by a gate lane) | none |
| `unknown` | everything else, incl. `Cargo.toml`/`Cargo.lock`, `build.rs`, planner/scene/film sources, `standard/**`, embedded example trees, `spike/evidence/**`, `scripts/verify-clean-consumer.sh`, any unknown path in the set, empty diffs, any git/base failure | `g0`, `g2`, `lane parry`, `lane rapier`, `lane combined-backend`, `lane mcp` (SAI-118), `lane media`, `lane gpu-capability`, `lane gpu-render-parity`, `lane sdk` (SAI-175), `lane vector` (SAI-204) (full coverage; `lane default`'s subset is inside `g0`, `lane direct`'s tests inside `g2`) |

In both PipelineK pipelines an always-run `impact` stage (after
`preflight`) calls `scripts/gates.sh impact-check <declared>`,
cross-checking an optional plan-time `SAIAKERA_IMPACT_CLASS`
declaration (`SAIAKERA_IMPACT_BASE` selects the base) against the
computed class and failing on mismatch — so plan-time lane
pre-selection (physics-engine ⇒ parry+rapier+combined-backend,
motion-contract ⇒ parry+rapier+combined-backend+gpu-render-parity,
render-resolution ⇒ direct+media+gpu-render-parity, camera-only ⇒
direct+media, mcp-contract ⇒ mcp, academy-manual ⇒ direct,
certification/unknown/mixed ⇒ every lane stage) can never silently
under-select. The bridges were compared lane-by-lane against
`impact_lanes_for` for SAI-118 (see the SAI-118 section below);
declared `mixed` requests every lane stage as a conservative
superset of the script's exact computed union. The
release pipeline's `gates` stage remains the unconditional `g2` in
every class; certification stages are likewise never removed.
See [RELEASE-PIPELINE.md](RELEASE-PIPELINE.md). The SAI-111
correction section below justifies each lane set per contract
family and records its probes; the SAI-106 session tables that
follow it remain the historical record of the superseded map.

### One executed plan and the fast gate regressions (SAI-141)

`scripts/gates.sh plan [--base REV]` prints the declared impact
lanes plus the one executed plan for the change set, and
`plan-has <lane>` exits 0 iff a lane is in that executed plan.
The executed plan collapses only lanes whose execution is
equivalent to a superset lane in the same selection, on every
axis (revision, inputs, features, profile, target, execution
evidence):

| Collapsed lane | Subsumed by | Equivalence |
|---|---|---|
| `lane default` | `g0` | Identical debug `--lib` filters (`G0_PURE_FILTERS`), no features either way; `g0` adds fmt/clippy and carries the same SAI-127 lib execution evidence |
| `lane direct` | `g2` | `g2` executes the full unfiltered release suite, which includes every `DIRECT_FILTERS` lib test (same features: none, profile: release, target: `lib`); a direct-test failure fails `g2` |

Different-profile pairs never collapse. Each collapse prints a
`PLAN-COLLAPSE lane=<x> replaced_by=<y>` line and is counted in
`PLAN-RESULT … executed_count=<n> reused_count=<m>` and in
`ROUTED-RESULT … executed_lanes=… collapsed=…`; `routed`
dispatches the executed plan, so a collapsed lane never
re-executes. No other merging exists: reuse still follows the
SAI-106 exact-key contract per lane.

`scripts/gates.sh regressions [--serial|--jobs N]` runs the
three fast shell suites (`gates-parity-regression.sh`,
`gates-reuse-regression.sh`, `gates-routing-regression.sh`)
together in isolated processes with bounded parallelism
(default and cap: all three; `SAIAKERA_GATE_REGRESSION_JOBS`
bounds it, `--serial` / `SAIAKERA_GATE_REGRESSION_SERIAL=1` /
`--jobs 1` is the identical-output serial fallback). Every
suite's output is retained and replayed in canonical order
after all children finish, per-suite `SUITE-RESULT` lines and
a final `REGRESSIONS-RESULT` report `executed=3 reused=0`
(the suites are evidence generators and always execute; the
reuse suite's own hit/miss assertions stay inside its
retained output); any child failure propagates (`FAIL`
dominates `NOT_RUN`).
`routed` runs it first for the `certification`/`unknown`
classes — the gate-definition change path — unless
`SAIAKERA_GATE_REGRESSIONS=0`, and both PipelineK pipelines
run it as a `gate-regressions` stage right after `impact`
and before academy/`g2` in both pipelines (SAI-195), so a
broken gate selection fails before heavy compilation starts,
failure-loud.

Bash/PipelineK agreement: declared `mixed` still plans every
lane stage in both pipelines (the conservative plan-time
superset), but each impact-derived lane stage consults
`plan-has` at execution time and runs only when its lane is
in the executed plan (`PLAN-SKIP` otherwise), so a broad
mixed pipeline branch executes exactly the Bash guarantees —
e.g. manual+MCP runs `mcp` plus the direct contracts (inside
`g2` in the pipelines), render+physics runs
`default,parry,rapier,combined-backend,direct,media,gpu-render-parity`
equivalents, and uncertain Git state keeps the full plan
including `g2` and the device lanes. Explicit
`SAIAKERA_LANE_*=1` requests (and the release physics-profile
rapier request) still force their lane. In the pipelines the
impact-derived `lane-direct` stage is collapsed into the
unconditional `g2` stage (same equivalence as above); every
mandatory release step (preflight, impact, `g2`, package,
manifest, verify-candidate, certified) is untouched.

### SDK, native-schema and recipe boundaries (SAI-175, 2026-12-21)

SAI-147 landed `lane sdk` and the `sdk-contract` class, but the
selector did not yet complete the routing: a Rust schema change
fell to `unknown` and ran the nine-lane full set **without** the
typed compatibility check, a mixed SDK+schema change did the
same, neither PipelineK pipeline had a `lane-sdk` stage, and
`impact-check` rejected `sdk-contract` as a declared class.
SAI-175 completes the existing selector (no second CI policy, no
production-gate change):

| Boundary | Paths | Class → lanes |
|---|---|---|
| SDK package | `sdk/typescript/**` except its README | `sdk-contract` → `sdk` |
| Native schema seam/types | `src/discovery.rs` (`schema_values()`, limits, fingerprint, describe index) and the schema-only type modules (`planner`, `diagnose`, `package`, `takes`, `request`, `budget`, `authorization`, `processing`, `style`, `creative_proposal`, `narrative_continuity`, `cinematic_context`, `cinematic_composition`, `cinematic_catalog`, `procedural`) | `native-schema-contract` → `g2,mcp,sdk` |
| MCP transport | `src/mcp.rs`, `src/mcp/*`, `tests/mcp_stdio.rs` | `mcp-contract` → `mcp,sdk` (was `mcp`) |
| Render resolution | `src/lab.rs`, `src/render.rs`, `src/modules.rs`, `src/modules/*`, spike | `render-resolution` → `default,direct,media,gpu-render-parity,sdk` (sdk added: `modules::Assembly` is a published schema inside this class) |
| Procedural recipes | `docs/examples/action-cinema/procedural/catalog-folder/*/*.json` except cameras (already `camera-only`) | `recipe-contract` → `direct` |
| Full sets | `certification`, `unknown` | existing nine lanes + `sdk` |

`native-schema-contract` rationale: `g2` executes the full
release suite (module and discovery tests, Puerto regression),
`mcp` re-publishes the same schema map over the stdio transport,
and `sdk` proves typed compatibility (regenerated types,
fingerprint, limits/describe vocabulary). No media or GPU lane
reads schema bytes, so none is selected. Dual-role publishers
keep their broader treatment: `src/modules.rs` stays
`render-resolution` (now with `sdk`), while `src/film.rs` and
`src/main.rs` (binary note types merged over the shared map)
ride the conservative `unknown` fallback, whose full set now
includes `sdk`. `camera-only` deliberately excludes `sdk`:
camera data changes no published schema. Lane `sdk` never
collapses (no superset lane executes node/tsc/contract checks)
and never reuses evidence, like lane `mcp`.

Prose vs executable examples: `sdk/typescript/README.md` and any
Markdown under `docs/examples/` are inert `docs-only`
(`lanes=none`); the runnable consumer example
`sdk/typescript/examples/minimal-consumer.mjs` and the lesson /
catalog JSON inputs stay executable classes (`sdk-contract`,
`recipe-contract`, or `unknown` for other lesson data). A routed
docs-only change executes no step at all (`ROUTED-SKIP`), so it
starts zero gate, sandbox or GPU processes.

PipelineK parity: both pipelines gain the `lane-sdk` stage
(`SAIAKERA_LANE_SDK=1` bridge, plan-gated for impact-derived
requests, explicit requests forced) and declare the three new
classes at plan time (`native-schema-contract` also requests
the `lane-mcp` stage; `recipe-contract` requests no stage
because its direct contracts execute inside the unconditional
`g2` stages). Every plan-gated stage now distinguishes
`plan-has` exit 1 (not in plan → `PLAN-SKIP`) from exit ≥ 2
(selector failure → stage `FAIL`): a failed selector can no
longer yield a silently skipped — hence green — lane.

Failure probes (focused lane, this session, worktree restored
after each): appending a comment to `sdk/typescript/src/
generated.ts` (stale schema) fails `lane sdk` at the contract
check byte-compare; appending invalid TypeScript (broken
generated type) fails it at the `tsc` step; replacing the node
suite with an empty file fails it at the new
`SDK-EXECUTED-RESULT` guard (`tests=1` file-level point,
`named_pass=0` — node counts the bare file as one passing test,
which is why the guard also requires named per-test pass
lines). Each probe exits 1 with `GATE-RESULT … result=FAIL`.

Before/after measurement (same fixture probe driving the real
`plan` over representative change sets; lane figures are the
script's `duration_s` clock):

| Change set | Before | After |
|---|---|---|
| SDK binding (`transport.ts`) | `sdk-contract`, 1 lane executed | unchanged |
| Rust schema seam/type (`discovery.rs`, `planner.rs`) | `unknown`, 9 lanes, **no sdk check** | `native-schema-contract`, `g2,mcp,sdk` (3, sdk included) |
| Mixed SDK + schema | `unknown`, 9 lanes, **no sdk check** | `mixed`, `g2,mcp,sdk` (union once, no collapse) |
| MCP transport (`src/mcp.rs`) | `mcp` only | `mcp,sdk` |
| Recipe data (`catalog-folder/recipes/boat.json`) | `unknown`, 9 lanes | `recipe-contract`, `direct` only |
| SDK README / examples prose | `sdk` lane / `unknown` full | `docs-only`, executed none |
| Render (`src/lab.rs`) | 4 lanes | 5 lanes (`+sdk`; modules schema cover) |
| `lane sdk` itself | cold 78.15 s PASS (build 76.38 s; tsc 0.24 s, contract 0.18 s, node 1.11 s; 15 tests, 39 schemas) | cold-after 34.51 s PASS (`rm -rf target`; build 32.46 s — cold compile is load-sensitive, the execution steps are identical: tsc 0.27 s, contract 0.18 s, node 1.25 s); warm PASS 26.90–43.49 s across probe-touch reruns (pre-existing `build.rs` rerun-after-touch recompile), `named_pass=15` |
| `lane mcp` (transport boundary, unchanged body) | first-run cold feature compile | 163.74 s PASS cold (13 lib + 2 stdio executed) in this worktree |

The routing regression (`scripts/gates-routing-regression.sh`
part 4, SAI-175) pins every row above plus `impact-check`
acceptance/cross-check of the new classes and the routed
docs-only zero-execution property; the reuse/parity suites are
unchanged and green (all three together via
`scripts/gates.sh regressions`: 11.37 s parallel PASS).

### Measured savings, probes and coverage accounting (SAI-106 session)

Method: base `99b0f4c`, this worktree's `target/` only
(`CARGO_TARGET_DIR=$PWD/target`). Cold = `rm -rf target` first;
warm = immediate rerun. "Before" for reuse is the same lane forced
with `SAIAKERA_GATE_REUSE=0` on the warm target (identical executed
assertions); "after" is the exact-key hit. Durations are the
script's `duration_s` clock. First executions after a probe file
touch pay cargo rebuilds (the SAI-099 `build.rs` re-run effect);
the comparable execution figures are the `TEST-RESULT exec_s`
values quoted alongside.

| Lane / run | Cold (execute) | Warm execute (`REUSE=0`) | Warm reuse hit |
|---|---|---|---|
| `lane default` | 94.94 s PASS (list 84.72, exec 9.81; 266 passed) | 10.17 s (list 0.13, exec 9.84) | **0.20–0.21 s** |
| `lane parry` | 94.71 s PASS first feature compile (list 94.05, exec 0.01; 19 passed) | ~0.47 s (exec 0.01) | **0.27–0.31 s** |
| `lane rapier` | 105.12 s PASS first feature compile (list 92.00, exec 12.49; 66 passed) | 13.02 s (list 0.14, exec 12.58) | **0.28 s** |
| `lane media` | 83.05 s PASS release-cold (build 75.72, guide 5.57) | ~7–8 s warm guide-dominated (SAI-105 warm `gpu-media` 7.06 s) | **0.81 s** (includes `ffmpeg`/`ffprobe -version` probes) |
| `g0` | — (see below) | FAIL on the pre-existing fmt prong; clippy/tests PASS (exec 9.20) | never stored while fmt fails |

Selection-guard (`--list`) overhead, audited as requested before
extending the guard: warm `SELECTED-RESULT` is 0.12–0.13 s
(`lane default`, three forced runs), 0.14 s (rapier), 0.27 s (g0) —
under 2% of the warm executed lanes. Cold, the same `--list` pays
the test-harness compile: 84.72 s in this session's cold
`lane default` (SAI-099 measured 46.35 s for the g0 list on the
then-tree; the machine was shared, so cold compile varies widely).
A reuse hit skips `--list` entirely (0.20–0.31 s total, hashing
included). No further guard widening was added: the existing
per-filter zero-selection guard already covers every routed lane,
and impact-check mismatch is the only new refusal.

Impact-routed runs (probes against an ephemeral base commit of the
implementation tree, so each probe diff is exactly one class):

| Class probe | Routed wall | Executed | Skipped vs full |
|---|---|---|---|
| docs-only (scratch `docs/*.md`) | 0.17 s | nothing (`ROUTED-SKIP lanes=none`) | all lanes incl. `g2` |
| packaging (comment in `pipelines/release.pipeline.kts`) | 0.11 s | nothing (`ROUTED-SKIP lanes=none`) | all lanes incl. `g2` |
| camera-only (`examples/camera.json` byte added) | 109.02 s first-after-touch (default 62.57 incl. rebuild, media 46.42 incl. release rebuild; exec 10.05 + guide 7.73) | `lane default`, `lane media` (both key-miss → execute) | `g0` fmt/clippy, `g2`, parry, rapier, GPU lanes |
| physics-engine (orphan file under `src/motion/physics/`) | 192.41 s first-after-touch (three feature rebuilds; exec 14.10 + 0.01 + 15.34) | `lane default`, `lane parry`, `lane rapier` (all key-miss → execute) | `g0`, `g2`, media, GPU lanes |
| mixed camera+docs, empty diff, no-git | classification only | `class=unknown` (full lane set declared) | nothing |

Full-release proof (coverage preserved): `g2` executed unchanged
this session — **241.10 s PASS, zero `REUSE` lines**, 738 passed +
1 ignored across all targets (lib 555/1, bin 93, plus the 19
integration targets) + Puerto/F72 regression; the test step's
209.52 s includes recompiles after the session's probes (pure
execution ≈81 s by `exec_s`). The same executed assertion set is
what the release pipeline's unconditional `g2` stage runs after
SAI-106; reuse never substitutes for it.

Coverage accounting (executed assertions; reused = exact-key PASS
only, never for `g2`):

| Check | Full (`unknown`/release) | docs-only | packaging | camera-only | physics-engine |
|---|---|---|---|---|---|
| `g0` fmt+clippy+pure subset (266) | executed | not run (subset) | not run (subset) | not run (subset) | not run (subset) |
| `g2` full suite (738) + Puerto/F72 | executed (authority) | not run (subset; release pipeline still runs it) | not run (subset; release pipeline still runs it) | not run (subset) | not run (subset) |
| `lane default` (266) | inside `g0` | reused if key matches, else executed | reused/executed | executed (camera doc in key) | executed (source in key) |
| `lane parry` (19) | executed | reused/executed | reused/executed | not run | executed |
| `lane rapier` (66) | executed | reused/executed | reused/executed | not run | executed |
| `lane media` (guide 120 frames/WAV) | executed | reused/executed | reused/executed | executed | not run |
| `lane gpu-capability` | executed (probe) | not run | not run | not run | not run |
| `lane gpu-render-parity` | executed (live spike) | not run | not run | not run | not run |

Negative/invalidation probes (all against throwaway copies or
reverted touches; committed tree untouched by probes): a
typo-filter copy of `gates.sh` FAILed twice (`SELECTED count=0`,
`state=miss` both times — FAIL is never reused) and `g0` at this
base executed twice (fmt `FAIL`, clippy/tests `PASS`, totals
68.16 s then 12.22 s warm) with no record stored; `lane media`
with ffmpeg/ffprobe removed from `PATH` reported `NOT_RUN` twice
(miss with the ffmpeg-less key, never stored); `lane parry` with
git removed from `PATH` printed `state=unavailable
reason=missing-tool:git` and executed `PASS` (19 passed);
`SAIAKERA_GATE_REUSE=bogus` printed `state=unavailable
reason=reuse-invalid` and executed; `impact-check docs-only`
against the mixed implementation change set exited 1 (declared ≠
computed `unknown`); reverting `examples/camera.json` restored
the prior key exactly (content-keyed, not mtime-keyed), and editing
`docs/gates.md` itself left `lane default` on a hit (0.18 s — docs
are not a `--lib` input). After the first commit, both remaining
gaps were also executed at that revision: `lane gpu-render-parity`
**PASS** (281.52 s with cold spike build 279.02 s; `resolved` 0.99 s;
`PARITY-RESULT … id_agree=186624 id_disagree=0 … skin_cpu=2032
skin_gpu=2032 … problems=none`, forced-no-device probe confirmed)
and one routed PipelineK release run (PipelineK 0.103.0, run
`61a06560-59b2-40f6-9202-e59c695a3c49`, wall 438.75 s, exit 0):
`impact` classified the change set `unknown` (mixed
docs/packaging/gate-logic/physics paths vs the then-current
`origin/main`), undeclared-class lane stages stayed skipped
(`NOT_RUN` by omission), and `gates` executed `g2` unconditional
(**PASS**, 291.09 s under concurrent-load) through package,
manifest, verify-candidate and `CERTIFIED`, with `publish`
skipped. Routed `unknown` therefore executed end-to-end through
the release pipeline; a standalone `gates.sh routed` unknown run
(which would additionally repeat `g0` + every lane incl. parity)
remains **NOT_RUN** by design cost, its lane set proven per-lane
above.

Proposals measured against, not relaxed: SAI-099's warm budgets
(`g0` <30 s) and SAI-050's (15 s) still describe executed runs —
reuse hits (0.2–0.8 s) are a different, explicitly-labelled mode
(`REUSE-RESULT state=hit`, no `TEST-RESULT`), never silently
counted as executions.

### Impact map correction (SAI-111)

Finding (re-checked at `aae297a`): the SAI-106 map sent **any**
`src/motion/*` change to `physics-engine` (`default,parry,rapier`
only) and **any** `pipelines/*.kts` change to `packaging`
(`lanes=none`). Rig, bake and transition feed pose resolution and
rendering guarantees — the SAI-091 spike parity subject consumes
rig FK worlds, clip fixtures and bake `ResolvedFrame`s directly,
the SAI-092 Director evidence consumes rig/bake/transition/ik
contracts in `src/lab.rs`, and SAI-104/109 bake work owns the
`MotionTrack` format — so a rig/bake/transition regression could
pass a routed run that never executed a rendering lane. Likewise
conflating the certification pipeline (which defines what gets
certified) with publication hid certification-definition changes
behind `lanes=none`. The corrected map is the table in the Impact
routing section above; per-family lane justification:

- `physics-engine` (narrowed to solver backends + their tests):
  Rapier stepping lives in `physics/rapier_backend.rs` behind the
  public types of `physics/mod.rs` (no Rapier type crosses the API),
  and the Parry dispatcher in `contact/parry_backend.rs` must answer
  the analytic `PairReport` contract of `contact/mod.rs`. Their
  measured claims — reproducibility, physics-bake replay vs direct
  simulation, analytic-vs-Parry agreement — are exactly the
  `rapier`/`parry` lane assertions. Physical-correctness changes
  alter baked samples, but CPU/GPU parity metrics compare both
  renderers over the *same* resolved transforms, so parity adds no
  signal for stepping numerics; the contract files that define
  snapshots, configs and digests are `motion-contract`, below. New
  files under `physics/` or `contact/` fall to `unknown`.
- `motion-contract` (`default,parry,rapier,gpu-render-parity`):
  rig FK (`RigWorld`), clip sampling, bake replay
  (`MotionTrack::sample_exact`/`sample_mapped`, `ResolvedFrame`),
  transition stitching through the bake seam, ik solutions feeding
  poses, and the `physics/mod.rs`/`contact/mod.rs` contract types
  feeding bake input digests are the spike `resolved` subject's
  inputs, so parity is routed. `media` is deliberately excluded:
  the media fixture path (film/guide/sonido over
  `examples/two-views.json`) imports no motion contract — verified
  by import search (`film.rs`/`guide.rs`/`main.rs` contain no
  `motion::` use) — so its artifacts cannot change with pose/track
  bytes; the release-binary compile it adds is already covered by
  the `default` `--lib` build (which includes `lab`) and by the
  spike build inside parity. `gpu-capability` is not listed
  separately because the parity lane probes the device itself.
  Director/academy evidence (`lab`, academy script) is not a gate
  lane and is never claimed by a routed subset verdict: the
  pipelines' unconditional `g2`/academy stages remain its
  authority. By construction `src/modules.rs` work (SAI-108) is
  `render-resolution` and `src/motion/bake/**` work (SAI-109) is
  `motion-contract`.
- `render-resolution` (`default,media,gpu-render-parity`, never
  `none`): `modules` assembly/resolution feeds both the media
  guide frames and the spike's `Resolved` inputs; `lab`/`render`
  feed the product rendering path exercised by `media`; spike
  sources are the parity subject itself (parity builds them from
  the tree). `spike/evidence/**` and `spike/Cargo.lock` stay
  `unknown`.
- `certification` (full set, as `unknown`): the certification
  pipeline, `scripts/gates.sh` lane definitions, the academy gate
  script and the shared `release-pipeline.sh` runner (it also
  dispatches certification) define what any verdict means; a
  subset would trust the very definitions under change. PipelineK
  `validate` plus the always-run `impact` cross-check verify the
  wiring; the full lane set verifies the definitions execute.
- `packaging` (publication only, `lanes=none`): the release
  pipeline and package/publish scripts. A routed `none` never
  removes the release pipeline's unconditional `g2` stage.

Reuse keys are unchanged (SAI-106 components verbatim): the class
selects lanes, each lane still keys on its own inputs, and
`scripts/gates.sh` bytes were already in every key — so this
correction itself misses soundly on first use. Pipeline `.kts`
bytes are not lane inputs (no lane reads them), so a
pipeline-only change can still hit a reusable lane soundly;
parity/capability/gpu-media never reuse, as before.
SAI-111 reuse probes (this worktree, base `7d6bb26`): `lane
default` cold execute **124.19 s PASS** (269 passed, key
`82e8bd…`, `REUSE-STORED`), immediate rerun **hit 0.18 s** (same
key), touch `docs/gates.md` → **hit 0.18 s** (docs are not a
`--lib` input), touch `src/motion/bake/mod.rs` → **miss** (new key
`03ad3c…`, execute 96.55 s PASS incl. rebuild), revert the touch →
**hit on the original key** (0.19 s). Content-keyed miss-on-change
and restore are therefore demonstrated, not assumed.

Per-class classification probes (single-path touches vs base
`HEAD`, each reverted; `IMPACT-RESULT` lines verbatim, trimmed):

| Probe | IMPACT-RESULT (class … lanes=…) |
|---|---|
| `src/motion/bake/mod.rs` only | `class=motion-contract … lanes=default,parry,rapier,gpu-render-parity` |
| `src/motion/physics/rapier_backend.rs` only | `class=physics-engine … lanes=default,parry,rapier` |
| `src/motion/physics/mod.rs` only (boundary) | `class=motion-contract … lanes=default,parry,rapier,gpu-render-parity` |
| `src/motion/rig/mod.rs` only | `class=motion-contract … lanes=default,parry,rapier,gpu-render-parity` |
| `pipelines/certification.pipeline.kts` only | `class=certification … lanes=g0,g2,parry,rapier,media,gpu-capability,gpu-render-parity` |
| `pipelines/release.pipeline.kts` only | `class=packaging … lanes=none` |
| `scripts/package-release.sh` only | `class=packaging … lanes=none` |
| untracked `docs/*.md` only | `class=docs-only … lanes=none` |
| `src/modules.rs` only | `class=render-resolution … lanes=default,media,gpu-render-parity` |
| `src/planner.rs` only | `class=unknown … lanes=g0,g2,parry,rapier,media,gpu-capability,gpu-render-parity` |
| mixed docs+packaging | `class=unknown reason=mixed-or-unclassified:… lanes=g0,g2,…` (full) |

Declared-class cross-check: against a bake-only touch,
`impact-check docs-only` exited 1 (declared ≠ computed
`motion-contract`, refused before any lane), `impact-check
motion-contract` exited 0, and an invalid class exited 1.
PipelineK 0.103.0 `validate` passed for both pipelines
(`VALIDATION SUCCESSFUL`), including fresh compiles of the
corrected `.kts` bridges; a full routed PipelineK run was not
executed this session (**NOT_RUN**, declared: the SAI-106 routed
release run already exercised the same stage shapes end-to-end,
and the corrected bridges only widen plan-time lane selection,
which `validate` compiles).

Savings vs the SAI-106 baseline (same-lane warm figures from the
SAI-106 session table above; classification itself is ~0.1 s):

| Routed class | SAI-106 routed | SAI-111 routed | Δ coverage |
|---|---|---|---|
| bake/rig/transition/clip/ik contract | `default,parry,rapier` (parity skipped — the defect) | `default,parry,rapier,gpu-render-parity` (+~2 s warm spike execution after first build) | parity evidence gained; nothing lost |
| physics solver backend only | `default,parry,rapier` | unchanged | none (same set, now provably backend-only paths) |
| certification pipeline/gate definitions | `none` (as packaging) or `unknown` for `gates.sh` | full set incl. `g2` | certification evidence gained |
| publication pipeline/package scripts | `none` | unchanged `none` | none |
| docs-only / camera-only | `none` / `default,media` | unchanged | none |
| unknown/mixed/git failure | full set | unchanged full set | none |

Mandatory release gate (zero coverage loss): `g2` executed
unchanged after the correction, twice with the same assertions —
cold **381.08 s PASS** (741 passed + 1 ignored across all targets;
lib 558/1, bin 93) and a clean warm rerun **212.08 s PASS, exit 0,
zero `REUSE` lines**. Reuse never applies to `g2`, and both
pipelines still run it unconditionally. Per-lane spots this
session (all `REUSE-STORED` on execute): `lane media` execute
9.08 s PASS, rerun hit 1.07 s; `lane parry` 99.56 s PASS (19
passed, first feature compile); `lane rapier` 134.81 s PASS (69
passed). `g0`'s pre-existing fmt-prong FAIL is preserved exactly
(owner drift in `src/cinematic_project.rs` and `src/main.rs:3747`,
not addressed here): this session `g0` exited 1 in 116.09 s with
fmt `FAIL`, clippy `PASS`, pure subset `PASS` (269 passed) — no
record stored, so routed `certification`/`unknown` runs still
report `g0` FAIL honestly while clippy/tests stay visible. A
standalone routed execution of the new `motion-contract` /
`render-resolution` / `certification` cases was **NOT_RUN** by
cost (parity spike cold build); their lane sets are proven by the
classification probes above plus the per-lane executions, and
`bash -n` + `shellcheck` are clean.

### Empty selections and direct/union routing (SAI-118, 2026-12-20)

Findings (audit probes re-run on the SAI-113 base): an unmatched
`g1` filter PASSed with zero executed tests; the debug pure subset
selected 0 of the lab (22), modules (36), diagnose (12) and mcp (11)
unit tests, the embedded manual routed `docs-only`/`none`, MCP
routed `unknown` without ever enabling the `mcp` feature, and the
resting-contact test existed in no lane (it needs both physics
features in one build); a note next to a known change escalated to
the full lane set. Fixes, per defect (exact commands and outcomes
at the SAI-118 revision; machine shared/loaded, execution counts
exact, wall times are ranges):

| Defect | Before | After (command → outcome) |
|---|---|---|
| Unmatched `g1` filter | `cargo test` exit 0 with 0 passed → `GATE-RESULT gate=g1 result=PASS` | `bash scripts/gates.sh g1 parry_backend_agrees_on_resting_contact` (featureless build) → `SELECTED gate=g1 filter=parry_backend_agrees_on_resting_contact count=0`, `result=FAIL`, exit 1, test step skipped |
| Mixed valid+misspelled `g1` | PASS (valid filter's tests ran; misspelling invisible) | `g1 scene:: fantasma_inexistente::` → `scene:: count=32`, `fantasma_inexistente:: count=0`, `FAIL` exit 1 |
| Valid `g1` with empty binaries | PASS (correct, unguarded) | `g1 scene::` → lib 32 passed, 22 other binaries 0, `EXECUTED-RESULT gate=g1 passed=32 failed=0 executed=32 targets=23`, `PASS` exit 0 (aggregate rule) |
| Zero executed despite listing | PASS when cargo exited 0 | Regression case 1.4/1.5 (`scripts/gates-routing-regression.sh`): list matches, run executes 0 → `EXECUTED-RESULT … executed=0`, `FAIL` exit 1 |
| lab/modules/camera/manual direct tests | Routed subsets executed none of them (only full `g2` did) | `lane direct` (release): `SELECTED lab::tests:: count=22`, `modules::tests:: count=36`, `diagnose::tests:: count=12`, `academy::tests:: count=1`; `TEST-RESULT … passed=71`, `PASS`. Routed via `render-resolution`/`camera-only`/`academy-manual` |
| MCP stdio | No lane enabled `mcp`; `src/mcp.rs` was `unknown` | `lane mcp`: `mcp:: count=11` (11 passed) + `cliente_real_negocia_diagnostica_y_cancela count=1` (1 passed), `PASS`; `cargo test --locked --features mcp --test mcp_stdio` → 1 passed |
| Resting contact (both features) | In no lane (single-feature lanes compile it out) | `lane combined-backend`: both probes `AVAILABLE`, `parry_backend_agrees_on_resting_contact count=1`, 1 passed, `PASS`; `cargo test --locked --lib --features parry-backend,rapier-backend parry_backend_agrees_on_resting_contact` → 1 passed. Routed by `physics-engine`/`motion-contract` |
| Inert note + known change | `README.md` + `src/lab.rs` → `class=unknown`, full lanes | Same change set → `class=render-resolution`, `lanes=default,direct,media,gpu-render-parity` (identical to `src/lab.rs` alone); regression cases 2.2/2.10 |
| Known + known | `unknown` (full set) | Union once under `class=mixed`, e.g. lab+physics → `lanes=default,parry,rapier,combined-backend,direct,media,gpu-render-parity`; regression case 2.9 |
| Unknown / empty / scan failure | Full set | Unchanged (conservative): any unknown path, empty diff (`reason=no-changes`), git/base/diff failure → `class=unknown` full lanes incl. `g2`+`combined-backend`+`mcp`; regression cases 2.12/2.13 |

Measurements (same host/revision for old vs new where comparable):
the 71 direct tests cost **361.49 s exec in debug vs 27.99 s in
release** (`cargo test --locked --lib` vs `--release --locked
--lib` over `DIRECT_FILTERS`), which is why they run in the release
`lane direct` and deliberately stay out of the debug `g0` subset
(whose selection is unchanged: no coverage removed anywhere, and
`g2` still runs the full suite unfiltered). `lane direct` first
execute: `duration_s=105.07` (incl. `--list` compile after the
`gates.sh` edit; pure exec `29.68`); five warm reruns on the same
revision all hit exact-key reuse (**0.24–0.29 s** each, same key).
`lane combined-backend` warm execute: 0.92 s (1 test, exec 0.11 s).
`lane mcp` execute: 120.02 s wall under load (exec 61.93 s lib +
4.86 s stdio; it never reuses, by design). Unavailable-feature
behavior is unchanged in kind: `lane combined-backend`/`lane mcp`
probe first and report `NOT_RUN` exit 3 when locked deps cannot
resolve offline — never `PASS` — and the portable default build
(`g0`/`lane default`/`g1`/`g2`) needs no optional feature.

Regression coverage: `scripts/gates-routing-regression.sh`
(synthetic fixture + mock cargo, real `g1`/impact functions) covers
cases 1.1–1.5 and 2.1–2.13 above and passes; the SAI-113
`scripts/gates-reuse-regression.sh` still passes unchanged (reuse
keys, forced-FAIL invalidation and the embedded-manual keying are
untouched; `g1` never reuses, `lane direct`/`combined-backend`
reuse only exact-key `PASS` over `REUSE_LIB_PATHS`, `lane mcp`
never reuses). Both PipelineK bridges were updated to the script's
lane sets (new `SAIAKERA_LANE_COMBINED_BACKEND` / `_MCP` /
`_DIRECT` stages; `mixed` ⇒ every lane stage) and
`pipelinek validate` passes for both pipelines
(`VALIDATION SUCCESSFUL`, PipelineK 0.103.0). A standalone routed
end-to-end run of the `unknown`/`mixed` sets was **NOT_RUN** by
cost (it would repeat `g0`+`g2`+every lane incl. spike parity);
their lane sets are proven by the classification regression plus
the per-lane executions above, as in SAI-111. Parity-parser
behavior is out of scope here (SAI-119).

## Dependency audit (SAI-050)

Sources actually inspected on 2026-12-18: `Cargo.lock`
(38 locked packages), `cargo tree --locked`, and
`cargo metadata --locked` (license/source fields), all
offline against the local lockfile; plus `cargo audit`
against the RustSec advisory DB (below). Nothing here
invents advisories: items that could not be checked offline
are listed as such.

**Counts:** 38 locked packages = `saiakera` itself + 37
external. Direct external dependencies: **8**. Transitive
only: **29**. Every registry package in the lock carries a
checksum. One crate resolves in two major versions:
`syn` 2.0.119 (via `gltf-derive`) and `syn` 3.0.10 (via
`serde_derive`/`schemars_derive`/`ref-cast-impl`) — the
usual proc-macro duplication; it costs compile time, not
runtime surface.

Direct dependencies at their locked versions:

| Crate | Locked | Role here |
|---|---|---|
| `blake3` | 1.8.9 | content hashing (revisions) |
| `glam` | 0.30.10 | vectors/matrices |
| `serde` | 1.0.230 | (de)serialization, `derive` |
| `serde_json` | 1.0.157 | JSON reading/writing |
| `schemars` | 1.2.3 | JSON Schema generation |
| `gltf` | 1.4.1 | GLB loading, `default-features = false`, `utils` only |
| `jpeg-encoder` | 0.6.1 | JPEG `still` output |
| `base64` | 0.22.1 | base64 transport |

Transitive only (29): `arrayvec` 0.7.9, `byteorder` 1.5.1,
`cc` 1.14.0, `cfg-if` 1.0.5, `constant_time_eq` 0.6.2,
`cpufeatures` 0.3.2, `dyn-clone` 1.0.20, `find-msvc-tools`
0.1.18, `gltf-derive` 1.4.1, `gltf-json` 1.4.1,
`inflections` 1.1.1, `itoa` 1.0.19, `lazy_static` 1.5.1,
`libc` 0.2.191, `memchr` 2.8.4, `proc-macro2` 1.0.107,
`quote` 1.0.47, `ref-cast` 1.0.27, `ref-cast-impl` 1.0.27,
`rustversion` 1.0.23, `schemars_derive` 1.2.3,
`serde_core` 1.0.230, `serde_derive` 1.0.230,
`serde_derive_internals` 0.30.0, `shlex` 2.0.1,
`syn` 2.0.119, `syn` 3.0.10, `unicode-ident` 1.0.27,
`zmij` 1.0.23.

Risk notes from the inspected metadata only:

- **Licenses:** every `cargo metadata` license field is in
  the permissive MIT/Apache-2.0 family; no GPL/copyleft
  appears in the resolved set. Non-standard spellings to
  keep in view: `jpeg-encoder` `(MIT OR Apache-2.0) AND
  IJG`, `unicode-ident` `(MIT OR Apache-2.0) AND
  Unicode-3.0`, `blake3` `CC0-1.0 OR Apache-2.0 OR
  Apache-2.0 WITH LLVM-exception`. License *texts* were not
  read crate by crate.
- **Build-time surface:** `cc` (compiles C/asm for `blake3`
  via `cpufeatures`/`libc`) and the proc-macro set
  (`serde_derive`, `schemars_derive`, `gltf-derive`,
  `ref-cast-impl`, `syn`×2, `proc-macro2`, `quote`,
  `unicode-ident`, `rustversion`) execute at compile time;
  that is the normal Rust build model, listed here so the
  trusted-build set is explicit.
- **Network surface:** none in the runtime tree — no HTTP
  client crate is resolved, and `gltf` is taken without its
  default features (`utils` only: no network loaders, no
  image/data-URI import), matching the local-files-only
  design. `find-msvc-tools`/`shlex`/`cc` are build-only.
- **Advisories:** `cargo audit` run 2026-12-18 against the
  RustSec DB (1662 advisories loaded, fetched that day)
  scanned the 38 locked packages and exited 0 with no
  vulnerabilities reported. Offline reruns need a local
  advisory DB present (`~/.cargo/advisory-db`); without
  one, the audit is NOT_RUN, never implicitly clean.
- **Not checked:** yanked status, maintainer activity and
  release cadence, each crate's MSRV, and full license
  texts — none are determinable from the lockfile offline.
  `zmij` (via `serde_json`) and the duplicated `syn`
  majors are the entries to re-examine first if a future
  update touches them; no defect is claimed for either.
- Guard is informative only and CogniCode is on demand:
  neither was run for SAI-050; the gates above are the
  evidence for this change.

## When to run which gate

- **g0** — every work-loop iteration: formatting, clippy
  with `-D warnings`, and the pure debug subset (rule/clock/
  parsing tests that need no rendering; render-heavy and
  media-generating modules stay out by selection, not by
  execution cost tricks). Since SAI-099 the subset also carries
  the pure motion/procedural/geometry modules and every prong
  reports independently: a fmt FAIL fails `g0` but no longer
  hides the clippy/test verdicts.
- **Feature lanes** — when the touched surface is feature-gated:
  `lane parry` for `motion::contact` cross-checks, `lane rapier`
  for `motion::physics`/`bake`/`transition`, `lane default`
  for the pure subset alone. Since SAI-105 the GPU surface has
  three lanes with separate guarantees: `lane media` for media
  formats/artifacts, `lane gpu-capability` for device presence,
  `lane gpu-render-parity` for executed render agreement; the
  `lane gpu-media` alias covers only the first two. A lane whose
  capability is missing on the host reports `NOT_RUN` (exit 3),
  never `PASS`; run it where the capability exists instead of
  quoting a local `NOT_RUN` as coverage.
- **g1 with filters** — the task-affected release subset
  while working on a task (e.g. `g1 f72`, `g1 scene::`).
  Always name the filters; unfiltered `g1` is the full
  suite and belongs to `g2`.
- **g2** — before closing any change to lib/bin behavior,
  CLI/SDK contracts or the planner/film/scene core: full
  CPU suite **and** the Puerto/F72 regression. A missing
  `g2` means the CPU-integration ACs are NOT_RUN.
- **g3** — only when multimedia guarantees change
  (`guide`/`sound`/`film` artifact formats, encoders, WAV/
  MP4 structure). Without `ffmpeg`/`ffprobe` on PATH it
  prints `NOT_RUN` and exits 3 — explicit, never PASS.
  Routine logic changes do not need it.
- **MCP target** — only when the MCP surface changes
  (`src/mcp.rs`, its tests, or cancellation plumbing
  exercised through MCP):
  `cargo test --release --locked --features mcp --test mcp_stdio`.
  It is not wired into g0–g3; until run, MCP ACs are
  NOT_RUN (the no-feature build compiles it empty, 0 tests).
- **GPU / provider gates:** the product binary is CPU-only
  with no AI-provider calls. Since SAI-105 GPU certification is
  three separate guarantees (see the lane table and the SAI-105
  section): `lane media` (artifacts, no GPU claim), `lane
  gpu-capability` (device probe, executes nothing) and `lane
  gpu-render-parity` (really executes the optional Bevy spike
  under `spike/` run-only and compares CPU/GPU agreement).
  `NOT_RUN` when the capability is absent — see the lane table.
  Any future gate must report explicit NOT_RUN until actually
  run; there is no closure with a missing AC.

## Limits and NOT_RUN

- g3 without `ffmpeg`/`ffprobe` on PATH: `NOT_RUN` (exit 3),
  never PASS. The MCP `#[cfg(feature)]` test target is
  empty (0 tests) in g0–g3 as designed; see above.
- Lanes without their capability: `lane parry`/`lane rapier`
  when the locked feature tree cannot resolve offline;
  `lane media` without `ffmpeg`/`ffprobe`; `lane
  gpu-capability` without a provable hardware Vulkan device
  (`llvmpipe` CPU device does not count); `lane
  gpu-render-parity` without that device, without `cargo`, or
  without the spike's locked deps offline (a `device_absent`
  exit 2 from the GPU run itself is likewise `NOT_RUN`); and
  the `lane gpu-media` alias when either of its two guarantees
  is unprovable (overall `NOT_RUN`, per-guarantee lines kept):
  `NOT_RUN` (exit 3), never PASS. In `g0`/lanes a
  filter selecting zero tests is `FAIL` (exit 1) via the
  `SELECTED` guard; caller-supplied `g1` filters are
  deliberately not guarded (entrypoint compatibility).
- The Puerto regression verifies codes,
  `first_failure.frame == 72` and that `still` emits a JPEG; it
  does not compare pixels against `evidence/*.jpg`.
- Cold/warm is per profile and per `.fingerprint`: after g0 in
  debug, g2 is still cold in release inside the same target (as
  measured).
- A `cargo test` step that fails to compile emits no
  `TEST-RESULT` lines; its `STEP-RESULT ... result=FAIL` is
  the evidence.
- Durations depend on the machine and its load; they serve
  as observed cost here, not as a portable budget across
  teams. Re-measure cold with `rm -rf target` and warm with
  an immediate rerun, and record load when quoting figures.

`repetir-sai020.sh` stays green as is (with `TMPDIR` redirected
to the target and `SAIAKERA_BIN` to the release binary): the
precedent is not replaced.



### Feature-bound routing (SAI-204, 2026-12-23)

SAI-204 measured the selector over fourteen sampled paths: eleven
reached the full `unknown` plan (ten of them without any reason
beyond not being enumerated) and the three that routed narrowly
still missed guarantees, because no lane enabled the features
their integration cases need (`sai174_oracle` is
`cfg(all(mcp, opensandbox))`, the sai180 MCP case needs `mcp`, and
`sai169_ac3_ac4_simulated_transfer_once` needs `rapier-backend` —
none ran anywhere before). The fix keeps the lane set closed and
extends the lanes that own those features:

- `lane mcp` now runs the `tests/mcp_stdio.rs` clients as ONE
  grouped cargo run (one selection list, four independently
  required names, executed ≥ 4), plus named inventories for
  `sai174_oracle` (`mcp,opensandbox`, ≥ 4, in release: its AC6
  bake parity exceeds its internal 600 s allowance in debug —
  observed FAIL at 712 s — and its harness documents the release
  invocation), `sai180_overlay_journey`
  offline cases incl. its MCP stdio case and the live guest case
  labelled `kind=live` (≥ 7), `sai157_opensandbox` offline +
  live-labelled (≥ 6), `sai158_offline` (≥ 10), `sai158_codemode`
  live-labelled (≥ 7), and the single `mcp` cases inside
  `sai064_surfaces` / `sai144_discovery`. `run_mandatory_target`
  prints an `EVIDENCE-KIND` line per target; live groups exercise
  the real service only with their endpoint env set and otherwise
  assert the `NOT_RUN` diagnosis — an offline check, never
  reported as live evidence.
- `lane rapier` adds the `sai169_evade_fall` simulated-mode
  inventory (9 named cases, executed ≥ 9; the directed-fallback
  case stays in the default builds inside `g2`).
- `lane vector` adds the `sai179_vector` integration inventory
  (6 named cases, executed ≥ 6) beside its `vector::` unit subset.
- `assert_targets_executed` accepts `target=N` required minimums:
  a filtered, renamed, ignored or partially executed named
  inventory FAILs even when some cases ran (fail closed).
- Routing: new `sandbox-contract` (`src/sandbox.rs`,
  `src/codemode.rs`, sai180/sai157/sai158 suites → `lane mcp`) and
  `vector-contract` (`src/vector.rs`, `src/vector/**`,
  `tests/sai179_vector.rs`, `examples/orbita-vector.json` →
  `lane vector`); `tests/sai174_oracle.rs` joins `mcp-contract`;
  `src/motion/evade_fall/**` and `tests/sai169_evade_fall.rs` join
  `motion-contract`. `lane vector` joins the certification/unknown
  full sets (11 lanes), so truly unknown paths stay conservative.
  Of the fourteen sampled paths only `Cargo.toml` still selects
  the full set, deliberately (a manifest change can invalidate
  any lane).

Honest limits: the PipelineK pipelines have no `lane vector`
stage yet, so PipelineK runs select vector only through the
script's `plan`/`plan-has` (declared `vector-contract` is accepted
by `impact-check`); `tests/sai064_surfaces.rs` and
`tests/sai144_discovery.rs` stay `unknown` at file level because
their non-`mcp` cases still belong to the full suite (their single
`mcp` cases run whenever `lane mcp` runs); `src/glb.rs` /
`src/lesson.rs` stay `unknown` → full set (no dedicated lane);
the sai169 directed-fallback mode is exercised by the `g2`
default builds, not by the routed rapier step. No time-based
shortcut was added: narrow plans select fewer guarantees, never
shorter timeouts, and the grouped stdio run removes three
redundant cargo invocations without dropping any named case.

### Grouped lane-mcp invocations (SAI-222, 2026-12-23)

SAI-222 compared the current selector with the SAI-204 evidence
above and removed the one remaining class of redundant cargo
invocations with identical inventories: `lane mcp` ran eleven
`--list` + test pairs. It now runs three grouped invocations
(names and per-target minimums unchanged, `assert_targets_executed`
still validates every target at the end):

- Group A (`mcp`, debug): `mcp::` lib tests + `tests/mcp_stdio.rs`
  + the `mcp` cases in `tests/sai064_surfaces.rs` /
  `tests/sai144_discovery.rs`, one invocation (libtest ORs the
  filters per binary, so each binary runs only its own cases).
- `sai174_oracle` stays separate: release profile (its AC6 bake
  parity exceeds its 600 s allowance in debug, SAI-204).
- Group B (`mcp,opensandbox`, debug): `sai180_overlay_journey` +
  `sai157_opensandbox` + `sai158_offline` + `sai158_codemode`,
  offline and live-labelled inventories in one invocation under
  their own `EVIDENCE-KIND` lines (`run_mandatory_group`).
  `sai157`/`sai158` moved from `opensandbox`-only to
  `mcp,opensandbox`: `sai158_*` gate on `opensandbox` alone and
  `sai157_opensandbox` on no feature, and neither file holds a
  `cfg(mcp)` case (verified by grep and by identical passed
  counts below), so their selected inventories are unchanged.
  The test profile already unifies `opensandbox` through the
  dev-dependency, so group B reuses the group-A lib instead of
  paying a third debug lib build.

Method: base `c12b644`; before = unmodified selector, after =
this change on `c12b644`. Same host throughout (Linux x86_64,
64 cores, `rustc 1.99.0 (b940084d7)`, `cargo 1.99.0`), shared
with a parallel worker: 1-minute `loadavg` ranged ~3 to ~27
across the session, so cold compile walls are load-dominated
(SAI-050 already warned ±40%; same-code cold list compiles
below varied 79.18–156.83 s run to run). `scripts/gates.sh`
forces `CARGO_TARGET_DIR=$PWD/target` (worktree-local; verified
unset in the environment), so cold = `rm -rf target` in this
worktree (`GATE-RESULT cold=true`); shared across worktrees are
only the `~/.cargo` registry sources and the page cache, not
compiled artifacts — cold means a fresh target on a warm
machine. Warm = immediate rerun in the same target, with no
tree touches between the after cold/warm pair. Build vs
execution split: a step's compile part is its `duration_s`
minus its `TEST-RESULT exec_s` values (they print after each
`STEP-RESULT`); cold compiles land mostly in the preceding
`SELECTED-RESULT` lists because `assert_selected` builds first
(cargo's compile output for lists is captured, not shown).
First failure: none on PASS runs; the negative control below
gives the failing figure.

| Run | Gate | Lists | Steps (exec Σ / overhead Σ) | Passed |
|---|---|---|---|---|
| before cold | 1112.75 s PASS | 11, Σ385.64 s | 11, 724.02 / 1.59 s | 67/0 |
| before warm | 816.43 s PASS | 11, Σ104.26 s* | 11, 709.81 / 1.50 s | 67/0 |
| after cold | 836.67 s PASS | 3, Σ129.31 s | 3, 706.41 / 0.43 s | 67/0 |
| after warm | 710.26 s PASS | 3, Σ0.43 s | 3, 709.09 / 0.43 s | 67/0 |

\* Before-warm lists include first-touch rebuilds (lib list
66.16 s, sai174 list 35.39 s; the other nine lists sum 2.71 s)
triggered by a `pipelinek validate` run during the before-cold
run (the documented build.rs rerun-after-touch effect); the
after pair had no intervening touch and shows none. Cold gate
delta observed: −276.08 s; warm gate delta observed: −106.17 s.
Neither total delta is claimed as the saving: cold walls are
load variance (see the list-compile range above), and the warm
delta is mostly those before-warm first-touch rebuilds.
Executed time is unchanged within noise (warm exec Σ
709.81 → 709.09 s; per-target PASS counts identical in all
four runs: lib 27, mcp_stdio 4, sai174 4, sai180 7, sai157 6,
sai158_offline 10, sai158_codemode 7, sai064 1, sai144 1).

Attributable savings (load-independent):

- Cargo invocations in `lane mcp`: 22 (11 lists + 11 runs) →
  6 (3 + 3). Sixteen invocations eliminated, zero tests
  removed: every named filter array and every per-target
  minimum in `lane_mcp` is byte-identical before/after; only
  the call grouping changed. Selected-vs-full inventory from
  the runs' `SELECTED … count=` / `<total>` lines: group A
  lists 914 tests (lib 902 incl. `mcp::` 27, mcp_stdio 6,
  sai064 3, sai144 3), sai174 lists 5, group B lists 35;
  selected counts per filter are 1 (27 for `mcp::`) before
  and after.
- Debug lib feature-variants compiled cold in this lane:
  2 → 1. Before, the first `opensandbox`-only invocation
  (sai157 offline list) paid the second variant's lib compile
  (71.93 s list vs ≤11.68 s for every other non-first list;
  that list also includes the sai157 harness, so the lib
  portion is bounded above by 71.93 s, not split further).
  After, no `opensandbox`-only invocation exists and the
  group-B cold list is 1.61 s (lib hit). The exact rescued
  seconds are load-dependent; the eliminated compile is
  structural.
- Warm steady-state invocation overhead (lists excluding
  first-touch rebuilds + step overheads): 4.21 s → 0.86 s,
  ≈3.35 s per warm lane run (≈0.5 % of the warm gate).

Negative control (throwaway edit, reverted before commit): a
`panic!` inserted as the first line of
`sai064_surfaces::mcp_cinematic_tools_agree_with_cli_and_mutate_nothing`
made group A fail exactly as required — `STEP-RESULT …
result=FAIL` (133.05 s), target line `passed=0 failed=1`,
cumulative first failure ≈207.85 s (74.80 s rebuild-paying
list + 133.05 s step), gate `FAIL` rc=1 at 814.19 s, with the
remaining groups still executed and reported. Cargo's
fail-fast within one invocation meant `sai144_discovery`
(later binary, same invocation) did not execute and is named
`evidence=absent result=FAIL` — conservative, never a masked
PASS; on PASS runs every binary executes (four runs above).
`scripts/gates.sh regressions` PASS on the final code
(15.76 s), including routing scenarios 1.8 (passing lib cannot
mask ignored mcp_stdio), 1.9 (absent evidence), 1.10d (failing
grouped stdio, rc=101) and 1.10f (partial execution) against
the grouped mocks. Unknown-path probe: an untracked
`sai222-probe-unknown.txt` classified `unknown` with
`reason=unclassified-paths:…`, plan executed all 11 lanes,
collapsed none (full set incl. `g2`); probe removed. Missing
evidence remains fail-closed (`assert_targets_executed`
unchanged) and both PipelineK pipelines are untouched
(`pipelinek validate`: VALIDATION SUCCESSFUL ×2), so release
certification is intact.

Examined and rejected, with measurements: cross-profile
duplicates (g0 debug pure subset ∩ g2 release; sai157/sai158/
sai179 debug lanes ∩ their release executions inside g2 via
the dev-dependency features) are profile coverage by design —
SAI-141 never collapses different profiles, and dropping
either side would reduce required coverage. The g2
`cargo build --release` step after `cargo test` produces the
release binary the Puerto regression runs (test-build
fingerprint differs through `test-support`, SAI-044/050);
required. The g0 cold clippy `--all-targets` duplication is
kept from SAI-050 (dropping `--all-targets` weakens lint
coverage; warm clippy is 0.20–0.24 s). Capability `cargo tree`
probes measured 0.08 s warm each (incl. lane vector's double
probe of `vello_cpu`): even summed across a routed full set
they stay sub-second, so probe memoization was not worth the
complexity — declared residual. Per-stage `plan-has`
recomputation in PipelineK is git-only and sub-second class;
caching a plan across stages risks stale-selection bugs —
declared residual, unmeasured. The academy ∩ g2 overlap in
the certification pipeline belongs to
`verify-cinematic-academy.sh` (SAI-066 bundle guarantees),
outside this change's scope; the pipelines are unchanged.

Honest limits: if a future `cfg(mcp)` case lands in
`sai157_opensandbox.rs`/`sai158_*.rs`, group B will execute it
too (counts grow, never shrink; minimums are `≥`). Within a
grouped invocation, cargo fail-fast truncates later binaries
on failure (named `evidence=absent`, gate FAIL) — evidence is
less complete on the failure path only. Cold wall deltas are
reported as observed with load context; only the structural
counts above are claimed.
