# SAI-059 certification report — current cinematic core

Date: 2026-12-18 · Worktree: `.worktrees/sai-059` · Branch: `agent/sai-059`
Worker role: certification engineer (delegated, PREPARE_MINIMAL one pass).

## Revisions and toolchain

| Item | Value |
|---|---|
| Base revision (start) | `b0e54006fe0fad42c4465198666099ffd17ba3af` (`origin/main` at start) |
| Fixed code revision | `a068ddbbc76256787aba16b02759a6a3b42c5b69` (see Commits) |
| `origin/main` at end | `aee6997` — moved during this run (5 docs/metadata commits, see below); **not certified** |
| rustc | `rustc 1.99.0 (b940084d7 2026-09-28)` |
| cargo | `cargo 1.99.0 (5f94df478 2026-08-27)` |
| ffmpeg / ffprobe | `9.0.2` (`/usr/bin`) |

This report is added by the chore commit immediately after `a068ddb`; it
changes no code. Evidence attributed below to `a068ddb` is that code revision.

`origin/main` advanced `b0e5400 -> aee6997` while certification ran
(`b5e9693`, `ce48b77`, `c267efc`, `0b11fe6`, `aee6997`): `Cargo.toml`
metadata, `README.md`, `docs/DISTRIBUTION.md`, `docs/MANUAL.es.md` and two
evidence files only. No overlap with `src/cinematic_project.rs`,
`src/academy.rs`, `src/creative_proposal.rs`, `src/narrative_continuity.rs`,
`src/main.rs` or `tests/sai053_project.rs`. Certification of `aee6997` is
NOT_RUN; the supervisor must re-verify after integrating onto it.

Environment: every command ran with `CARGO_TARGET_DIR=$PWD/target` and
`TMPDIR=$PWD/target/.tmp` inside the worktree (the gates script sets its
own equivalents). No build artifacts were written to `/tmp` (`/tmp` was
observed at 50% use at start, despite the briefing note). Raw logs are
preserved, untracked, in `target/cert-logs/*.log` (gitignored directory).

## Results at base `b0e5400`

| # | Command | Exit | Duration | Result |
|---|---|---:|---:|---|
| 1 | `cargo fmt -- --check` | 1 | 0.97 s | FAIL |
| 2 | `cargo clippy --locked --all-targets -- -D warnings` | 0 | 56.75 s | PASS |
| 3 | `cargo build --locked` | 0 | 40.25 s | PASS |
| 4 | `cargo build --locked --features mcp` | 0 | 26.79 s | PASS |
| 5 | `cargo test --release --locked` | 101 | 167.85 s | FAIL (1 test, ETXTBSY flake) |

Test detail at base (command 5): lib 271 passed / 1 ignored, bin 91,
discovery 7, mcp_stdio 0, sai023_sdk 3 passed; `sai053_project`
3 passed / 1 failed —
`init_from_copied_binary_creates_a_usable_project` panicked at
`tests/sai053_project.rs:43` with `ExecutableFileBusy` ("Text file busy")
when spawning the freshly copied binary. Cargo stopped there
(`error: test failed, to rerun pass --test sai053_project`).

Reproduction at base: the failing test alone passed 3/3; the full
`sai053_project` file passed 4 of 5 runs and failed 1 of 5 with the same
ETXTBSY error (a different test that time). A standalone probe
(8 threads × 30 rounds of copy-binary-then-exec on this btrfs
filesystem) reproduced ETXTBSY 6/240 times with no other error. Root
cause: executing a binary immediately after `fs::copy` races under the
four parallel test threads. Fixed in `a068ddb` (below); the probe
scratch was removed after use.

### fmt drift at base (precise, deliberately not reformatted)

`cargo fmt -- --check` reports 31 hunks in 5 files:

| File | Hunks |
|---|---:|
| `src/cinematic_project.rs` | 17 |
| `src/narrative_continuity.rs` | 7 |
| `src/creative_proposal.rs` | 4 |
| `src/academy.rs` | 2 |
| `src/main.rs` (hunk at line 3677 only) | 1 |

`examples/cinematic_project.rs` (8 lines) is **not** drifted:
`rustfmt --edition 2024 --check examples/cinematic_project.rs` exits 0.
Per supervisor instruction, cinematic/academy files were not
mass-reformatted (the owner is actively editing them on `main`); only
the file touched by the root-cause fix was formatted. fmt therefore
remains an explicit open FAIL (see Blockers).

## Fix

Commit `a068ddb` — `fix: retry copied-binary spawn on ETXTBSY in sai053 tests`
(`tests/sai053_project.rs`, +21/−5): the `run()` spawn helper retries
only `ErrorKind::ExecutableFileBusy` up to 20 times with 50 ms sleeps,
then panics as before. No assertion, test, gate or contract was weakened
or removed. The touched file passes
`rustfmt --edition 2024 --check`. With the fix, the full
`sai053_project` file passed 6/6 consecutive runs at base+fix.

## Results at fixed revision `a068ddb`

| # | Command | Exit | Duration | Result |
|---|---|---:|---:|---|
| 6 | `cargo fmt -- --check` | 1 | 1.61 s | FAIL (same 31 hunks; see Blockers) |
| 7 | `cargo clippy --locked --all-targets -- -D warnings` | 0 | 142.84 s | PASS |
| 8 | `cargo build --locked` | 0 | 38.80 s | PASS |
| 9 | `cargo build --locked --features mcp` | 0 | 45.58 s | PASS |
| 10 | `cargo test --release --locked` | 0 | 163.69 s | PASS |
| 11 | `./scripts/gates.sh g0` | 1 | 0.91 s | FAIL (fmt step only; see below) |
| 12 | `./scripts/gates.sh g1` | 0 | 65.62 s | PASS (warm) |
| 13 | `bash scripts/verify-cinematic-academy.sh` (`TMPDIR` in worktree) | 0 | 84.08 s | PASS |

Command 10 detail: lib 271 passed / 1 ignored (48.57 s exec), bin 91,
discovery 7, mcp_stdio 0, sai023_sdk 3, sai053_project 4, doc 0 —
376 passed, 0 failed, 1 ignored. No `FAILED` lines.

Command 11 detail: `GATE-RESULT gate=g0 cold=false duration_s=0.88
result=FAIL`. The g0 script short-circuits after the fmt step: its
clippy and `--lib` debug-test steps are NOT_RUN inside g0. Those same
checks were run directly above (commands 6–10) with clippy PASS.

Command 12 detail (`TEST-RESULT` per target, all failed=0):
lib 271 passed / 1 ignored, bin 91, discovery 7, mcp_stdio 0,
sai023_sdk 3, sai053_project 4, doc 0.

Command 13 detail: script ran against the binary it builds itself
(`cargo build --release --locked --features mcp` ->
`target/release/saiakera`): lib filters passed
(`cinematic_project` 3, `narrative_continuity` 3, `creative_proposal` 3,
`academy` 2 passed, rest filtered out), `capabilities --json`, academy
extraction and all 8 lesson/variant cinematic runs, continuity starter
correctly exiting 2, production timeline continuity, and the
propose → preview → reverse → preview round-trip. ffmpeg/ffprobe are
present, so the video branch also ran (`modules --rehearsal` MP4 plus
`ffprobe` stream dump in the log). Final line:
`Selected checks completed; human/agent pilot and full regression not covered.`
Full log preserved at `target/cert-logs/17-verify-cinematic-academy.log`.

## NOT_RUN declarations

- `./scripts/gates.sh g2` and `g3`: NOT_RUN (not in the SAI-059 command
  list; g1 without filter already re-ran the full release suite).
- `cargo build --locked --features test-support` as a standalone build:
  NOT_RUN. The feature is exercised in every `cargo test` build through
  the internal dev-dependency (`Cargo.toml`), all of which passed above.
- Certification of `origin/main` at `aee6997`: NOT_RUN (see Revisions).
- Real provider calls, publication, pushes, GitHub Actions: none, by design.

## Blockers (explicit, open)

1. **fmt FAIL at `b0e5400` and `a068ddb`.** 31 rustfmt hunks in
   `src/cinematic_project.rs` (17), `src/narrative_continuity.rs` (7),
   `src/creative_proposal.rs` (4), `src/academy.rs` (2) and `src/main.rs`
   (1, line 3677). Left unfixed per supervisor instruction to avoid
   mass-reformatting files the owner is editing on `main`. Consequence:
   gate g0 FAILs at its first step. Owner/supervisor decision needed:
   run `cargo fmt` on those files in a dedicated change.
2. **Certification does not cover `aee6997`.** Re-verify after integrating
   `a068ddb` onto current `origin/main` (expected clean: no file overlap).

No other failures. Compilation passes with default features and with
`--features mcp`; clippy `-D warnings` passes on `--all-targets`; the
full release suite (376 passed / 1 ignored), gate g1 and
`verify-cinematic-academy.sh` pass at the fixed revision.

## Commits on `agent/sai-059`

| Commit | Message | Files |
|---|---|---|
| `a068ddb` | `fix: retry copied-binary spawn on ETXTBSY in sai053 tests` | `tests/sai053_project.rs` (+21/−5) |
| (this report) | `chore: record SAI-059 certification evidence` | `certification-sai059.md` (new) |

No backlog edits, no pushes, no merges, no acceptance criteria marked.
Supplied verification commands were run in the worktree only.
