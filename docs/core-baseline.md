# Single CLI/SDK core (SAI-044): build and test baseline

Measurement prior to unification (SAI-044), without touching the
structure: the binary redeclared the domain modules in
`src/main.rs` and the library declared them in `src/lib.rs`
(double compilation of the same files, double type identity).
This document records the **before** with a real clock and,
after the change, the **after** under the same conditions.

## Method (identical before and after)

- Environment: `CARGO_TARGET_DIR=$PWD/target`,
  `TMPDIR=$PWD/target/.tmp` (with `/tmp` full, `cc` dies writing
  temporaries; nothing in `/tmp`).
- **Cold**: `rm -rf target` and `cargo build --release --locked`.
- **Warm**: immediate repetition of the same
  `cargo build --release --locked` without changes (artifacts
  present; does not recompile).
- **Tests**: `cargo test --release --locked` (full suite in
  release, same targets) and, for the feature,
  `cargo test --release --locked --features mcp --test
  mcp_stdio`. Counts come from the `test result` lines of the run
  itself; the first test pass's duration includes compiling the
  test binaries over the warm build.

## Before (double declaration)

- Date: 2026-12-18T17:19:52+01:00. Linux x86_64, 64 cores.
- `rustc 1.99.0 (b940084d7 2026-09-28)`, `cargo 1.99.0`.
- Base commit: `1ca8f4f` (branch `feat/sai-044`), no structural
  changes.

| Measure | Measured value |
|---|---|
| Cold release build (`rm -rf target`) | 73.56 s |
| Warm release build (immediate) | 0.19 s |
| `cargo test --release --locked` (total duration) | 160.16 s |

| Target (release, no features) | Passed | Ignored |
|---|---|---|
| `--lib` (`src/lib.rs`) | 161 | 1 |
| `--bin saiakera` (`src/main.rs`, incl. `src/tests.rs`) | 291 | 1 |
| `--test sai023_sdk` (external consumer) | 3 | 0 |
| `--test mcp_stdio` (without `mcp` feature: compiles empty) | 0 | 0 |
| Doc-tests | 0 | 0 |
| **Total run** | **455** | **2** |

Feature `mcp` **before**: `cargo test --release --locked
--features mcp --test mcp_stdio` compiles (70.72 s with the
feature compilation) but the only integration test **already
fails in the baseline**: `cliente_real_negocia_diagnostica_y_cancela`
expects `diag["first_failure"]["frame"] == 72` and receives
`Null` (line 105). Cause verified without touching code: the
hardcoded revision in `tests/mcp_stdio.rs` (`9b425d0f…`, from
SAI-021) no longer matches the current Puerto shot revision
(`f8154ff8…`, verified with `plan examples/puerto.json` on the
unchanged binary), because `planner.rs`/`scene.rs` changed
afterwards (SAI-041/042/043). It is a pre-existing fixture
failure, unrelated to SAI-044; the same result is expected after
the change (intact harness, preserved behavior).

## After (single core)

Design applied: `src/lib.rs` declares all domain modules
(including `diagnose` and `lab`, and `mcp` behind the feature)
and `src/main.rs` remains as a thin binary consuming the
`saiakera` crate. The planner/cache tests (`src/tests.rs`) moved
to the library (same crate as the `pub(crate)` items they use);
the `split_cache` test stayed in the binary next to its
function, same name and assertions. The GLB test writers
(`scene::glb`) went from `#[cfg(test)] pub(crate)` to
`#[cfg(any(test, feature = "test-support"))] pub`, enabled in
test builds by an internal dev-dependency (`Cargo.toml`); in
normal builds they do not exist. Without touching
`src/planner.rs` nor `src/scene.rs`.

Measured 2026-12-18T17:29:09+01:00, same machine and toolchain,
same method. Puerto's revision remains `f8154ff8…` (no rotation:
the hashed files were not touched) and `schema` is byte-for-byte
identical to `evidence/schema.json`.

| Measure | Before | After |
|---|---|---|
| Cold release build (`rm -rf target`) | 73.56 s | **50.19 s** (−23.37 s) |
| Warm release build (immediate) | 0.19 s | 0.14 s |
| `cargo test --release --locked` (total duration) | 160.16 s | 204.80 s |

| Target (release, no features) | Before (p/i) | After (p/i) |
|---|---|---|
| `--lib` | 161/1 | 207/1 |
| `--bin saiakera` | 291/1 | 84/0 |
| `--test sai023_sdk` | 3/0 | 3/0 |
| `--test mcp_stdio` (without feature) | 0/0 | 0/0 |
| Doc-tests | 0/0 | 0/0 |
| Sum per target | 455/2 | 294/1 |
| **Unique run** | **291 unit + 3 SDK, 1 ignored** | **291 unit + 3 SDK, 1 ignored** |

The "before" sum counted the library subset twice (161 tests +
the single unconditional `#[ignore]` in `src/`,
`modules::blind::exercise_el_paso`, ran in `--lib` and in
`--bin`). After, each test runs once: 207 + 84 = 291 unit tests
passed, the same as the previous full binary; the single ignored
one is preserved. The total duration of the test pass rose
between both measurements (execution is now concentrated in the
library binary: 113.50 s of lib + 7.47 s of bin, versus
41.40 + 46.73 before); machine load between passes is not
controlled, so this figure is recorded as observed, not as an
attributable effect. The measured structural gain is the cold
compilation (the domain compiles once) and the disappearance of
duplicated runs.

Feature `mcp` **after**: `cargo check --locked --features mcp
--all-targets` passes and the harness behaves as in the
baseline: `cargo test --release --locked --features mcp --test
mcp_stdio` gives the same single pre-existing failure (`Null`
versus `72` at line 105, 57.19 s including feature compilation).
Nothing changed there.
