# Quality and cost gates (SAI-038)

Reproducible mechanism: [`scripts/gates.sh`](../scripts/gates.sh).
Each gate prints `STEP-RESULT`/`GATE-RESULT` lines with `cold`,
`duration_s` (clock `date +%s%N`, nothing invented) and
`result`. Exit: `0` PASS, `1` FAIL, `3` NOT_RUN.
`CARGO_TARGET_DIR` is set to `$PWD/target` and `TMPDIR` to
`target/.tmp` (with `/tmp` full, `cc` dies writing temporaries).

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
| `g0` Development | `cargo fmt -- --check`; `cargo clippy --locked --all-targets -- -D warnings`; pure `--lib` tests in debug (`scene:: film:: style:: sound:: render:: processing:: takes::`) | Work loop |
| `g1 [FILTER...]` Task | `cargo test --release --locked -- <filters>` (no filter: full) | Suite affected by the task |
| `g2` CPU integration | `cargo test --release --locked` + `cargo build --release --locked` + Puerto regression | Close/integration |
| `g3` Multimedia | Release build + `film two-views` + `guide --sound` + `sound` with artifact verification (ffprobe/WAV) | If ffmpeg exists; else NOT_RUN |
| `all` | g0 + g2 + g3 | Full pre-delivery |

Declared trap: 24 tests carry `cfg_attr(debug_assertions, ignore)`
(`src/film.rs`, `src/planner.rs`): they measure full frames and
only run in release. g0 (debug) is fast but **not** the full
suite; g2 is.

### Puerto regression (g2, AC3)

Against the `PUERTO.md` contract, with the release binary:

- `inspect examples/puerto.json` → **2** (the original take fails by design)
- `plan examples/puerto.json` → **0** and `patch != null`
- `diagnose examples/puerto.json examples/near.json` → **2** and
  `first_failure.frame == 72` (F72 kept, not just the code)
- `diagnose examples/puerto.json examples/near.json 72` → **2**, `frame.frame == 72`
- `film examples/two-views.json` → **0**; `frame ... 59` and `frame ... 60` → **0**
- `still examples/puerto.json 72 examples/near.json` → non-empty JPEG

## Real measurements

2026-12-18, Linux x86_64, `rustc 1.99.0 (b940084d7 2026-09-28)`, on
the script commit (`0a63828`); this document is added in the
next commit without changing the script. Durations are the
script's own clock, not the harness's.

| Gate | Mode | duration_s | Result (evidence) |
|---|---|---|---|
| g0 | Cold (`rm -rf target`) | 47.95 | PASS — fmt 1.25, clippy 21.88, tests 24.80; 64 passed, 13 ignored |
| g0 | Warm | 7.80 | PASS — fmt 1.24, clippy 0.23, tests 6.30 |
| g2 | Cold release | 168.39 | PASS — suite 163.95 (lib 146 + bin 266 + sai023_sdk 3, 2 ignored), build 0.10, Puerto regression ≈4.1 |
| g2 | Warm | 81.87 | PASS — same suite without compiling |
| g1 `f72` (usage example) | Warm | 18.37 | PASS — 6 tests with `f72` filter in release |
| g3 | Warm | 6.77 | PASS — guide 5.74 s; MP4 120 frames/5.0 s (ffprobe), WAV 240000 PCM s16le 48 kHz stereo samples |

Discarded with measurement: the full debug suite as g0 — cold it
cost 339.65 s in PASS (lib 127 passed/20 ignored in 100.22 s;
bin 243/24 in 146.25 s). That is why g0 selects the pure subset
above: `guide` (61.42 s), `package` (71.53 s), `modules`
(30.60 s) and `received` (28.40 s) in debug generate media or
sweep full rehearsals and belong to g2/g3.

`repetir-sai020.sh` stays green as is (with `TMPDIR` redirected
to the target and `SAIAKERA_BIN` to the release binary): the
precedent is not replaced.

## Limits and NOT_RUN

- g3 without `ffmpeg`/`ffprobe` on PATH: `NOT_RUN` (exit 3),
  never PASS.
- No gate runs with `--features mcp`: `tests/mcp_stdio.rs`
  compiles empty without the feature and stays out of these
  measurements.
- The Puerto regression verifies codes,
  `first_failure.frame == 72` and that `still` emits a JPEG; it
  does not compare pixels against `evidence/*.jpg`.
- Cold/warm is per profile and per `.fingerprint`: after g0 in
  debug, g2 is still cold in release inside the same target (as
  measured).
- Durations depend on the machine; they serve as observed cost
  here, not as a portable budget across teams.
