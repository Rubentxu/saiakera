# SAI-057 evidence: Rust SDK distribution readiness for crates.io

- Branch: `agent/sai-057`; base `origin/main`
  `b0e54006fe0fad42c4465198666099ffd17ba3af`.
- Package runs below at revision
  `ce48b77a8272d1d3cfa171bc568c49b6eaf9ea47` (Cargo metadata +
  decision section). This evidence file is the only later change
  and lives under the excluded `evidence/` tree, so the package
  built at that revision is unchanged by it.
- Toolchain: cargo 1.99.0, rustc 1.99.0 (2026-08-27 / 2026-09-28).
- All commands ran from the repository root with
  `CARGO_TARGET_DIR=$PWD/target` and `TMPDIR=$PWD/target/.tmp`
  (worktree-local artifacts; nothing in `/tmp`).
- Decision record: `docs/DISTRIBUTION.md`, section
  "Rust SDK channel decision (SAI-057)". `publish = false` is
  unchanged in `Cargo.toml`; a real publish is NOT_RUN (below).

## Gate results

| Gate | Result | Note |
|---|---|---|
| `cargo package --list` (clean tree) | PASS exit 0 | 136 files; no evidence/notes/spike/target |
| `cargo package` (verify build) | PASS exit 0 | `.crate` 614,384 bytes |
| `cargo publish --dry-run` in place | FAIL exit 101 (by design) | `publish = false` guard |
| `cargo publish --dry-run` on scratch copy | PASS exit 0 | flag flipped in the copy only |
| Machine-path scan of packaged files | PASS | 0 matches (grep exit 1) |
| External consumer vs packaged `.crate` | PASS exit 0 | film/plan/check bridge, see below |
| `cargo test --release --locked --lib --test sai023_sdk` | PASS exit 0 | lib 271 passed / 1 ignored; sai023_sdk 3 passed |
| `cargo doc --no-deps --locked` | PASS exit 0 | 6 pre-existing warnings, untouched |
| `cargo clippy --locked --lib -- -D warnings` | PASS exit 0 | |
| `cargo fmt --check` | FAIL exit 1 (pre-existing) | 31 hunks in 5 files SAI-057 did not touch |
| Full `cargo test --release --locked` (bin/mcp/doc targets) | NOT_RUN | subset above; no Rust source changed |
| `./scripts/gates.sh` as a script | NOT_RUN | explicit equivalents above, same target discipline |
| Real `cargo publish` | NOT_RUN | needs explicit owner confirmation; out of scope |

Metadata-only scope: versus the base, only `Cargo.toml`
(+12 lines: `documentation`, `exclude`) and `docs/DISTRIBUTION.md`
(+50 lines: decision section) changed before these runs. No
Rust source changed, so fmt/clippy/doc findings are pre-existing
by construction (verified with `git diff --stat <base>..HEAD`).

## Package list and contents

```text
$ cargo package --list   # clean tree, no --allow-dirty
EXIT:0   (136 files)
```

Assertions on the list (all hold): no `evidence/*`, no
`conversacion-sai020.md` / `receta-agente.md` /
`repetir-sai020.sh`, no `spike/` (nested package, omitted by
cargo), no `target/`, no `.env*`. Compile-time embeds are
present: `docs/MANUAL.es.md`,
`docs/examples/action-cinema/README.md`, `examples/puerto.json`,
`examples/near.json`, `examples/two-views.json`,
`tests/fixtures/catalogo-happywan-ref-2026-12.json`,
`tests/fixtures/presupuesto-simulado-40-160-12.json`,
`fixtures/paso/guion.json`.

```text
$ cargo package
Packaged 136 files, 2.5MiB (600.0KiB compressed)
Compiling saiakera v0.1.0 (.../target/package/saiakera-0.1.0)
Finished `dev` profile [...] in 53.51s
EXIT:0
$ sha256sum target/package/saiakera-0.1.0.crate
23ef993d01d7ecea8cdb6a00ab9b0171f4c55ab3487444c50a4647e5f5d75d1a
```

Baseline before the `exclude` (same dry-run probe on the base
tree): 150 files, 3.8MiB (1.5MiB compressed), including the
`evidence/` tree. The packaged `Cargo.toml` still declares
`publish = false` and now also `documentation` and `exclude`.

Machine-path scan over the extracted package
(`grep -rn "/var/mnt|/home/rubentxu|DiscoAgentic"`): no matches.

## Publish dry-run

In place, the guard fires as intended (the real flag stays
`false`):

```text
$ cargo publish --dry-run
error: `saiakera` cannot be published.
`package.publish` must be set to `true` or a non-empty list in Cargo.toml to publish.
EXIT:101
```

On a scratch copy of the same revision (`git archive HEAD`,
`publish = true` flipped in the copy only, upload aborted by
`--dry-run`):

```text
$ cargo publish --dry-run --allow-dirty
Packaged 136 files, 2.5MiB (600.0KiB compressed)
Compiling saiakera v0.1.0 (.../scratch-target/package/saiakera-0.1.0)
Finished `dev` profile [...] in 43.95s
warning: aborting upload due to dry run
EXIT:0
```

Registry probes 2026-12-18 (informational, not a reservation):
`GET /api/v1/crates/saiakera` -> "crate `saiakera` does not
exist"; `command-line-interface` is a valid category slug in
`GET /api/v1/categories`. A dry run proves neither name
availability nor slug acceptance at real publish time.

## External consumer proof

Scratch crate under `target/sai057-consumer/consumer/` (deleted
after the run; reproducible from the commands here), depending
only on the packaged artifact extracted from the `.crate`:

```toml
saiakera = { path = "../pkg/saiakera-0.1.0" }
serde_json = "1"
```

Extraction: `tar -xzf target/package/saiakera-0.1.0.crate -C
target/sai057-consumer/pkg` (no `.git` inside). The consumer
builds an `Assembly`, a `Film`, a `Brief` and a diagnose patch
entirely in its own source. First run failed in the consumer
itself (missing `eye_end` for tracking mode, exit 101); after
fixing the consumer source the packaged artifact was unchanged
and the rerun passed:

```text
$ cargo run --release
Compiling saiakera v0.1.0 (.../target/sai057-consumer/pkg/saiakera-0.1.0)
CONSUMER-MODULES-OK instances=2 beacon_world=[-6.0, 0.90000004, 1.0]
CONSUMER-FILM-OK shots=2 query60=0/30 revision=478d4d0f8ac719d9f1c569293a27907c40ea8bdc4d6261b3dd5511b92337de58
CONSUMER-PLAN-OK shot=puerto-01 revision=9bcc7cf2f7c390d50bb0ff93989ce53ad37bd6110441f8911a301b7fd59a784b
CONSUMER-CHECK-OK passed=false failed_frames=1 first_failure=72 reason=Some("occluded") end_cm=500 source=patch
CONSUMER-BRIDGE-OK
EXIT:0
```

Corroboration: the consumer `Brief` revision
`9bcc7cf2...784b` equals `base_revision` in
`examples/near.json`; the check result (first failure frame 72,
`occluded`, at 500 cm) equals the Puerto regression recorded in
`docs/DISTRIBUTION.md`. The consumer `Cargo.lock` entry for
`saiakera` has no registry source (path dependency on the
extracted package); the checkout source tree was not a
dependency. Scratch consumer, extraction and raw logs were
deleted after capture; this file is the retained record.

## NOT_RUN and pre-existing findings

- Real publish (flip `publish = true` + `cargo publish`):
  NOT_RUN. Requires explicit owner confirmation per the SAI-057
  decision criteria; this task does not have it.
- `cargo fmt --check` FAIL exit 1: 31 hunks in `src/academy.rs`,
  `src/cinematic_project.rs`, `src/creative_proposal.rs`,
  `src/main.rs`, `src/narrative_continuity.rs` — none touched by
  SAI-057. Separate formatting work, not fixed here.
- `cargo doc` warnings (6): unresolved links to
  `MASK_INTERIOR_THRESHOLD`, `TemporalCorrespondence`,
  `export_for_external_use`, `commit`; private-item link
  (`Interp` -> `smooth`); `write` name clash. Pre-existing.
- Full release test suite and `scripts/gates.sh`: NOT_RUN as
  whole-script gates; the release lib + SDK subset, doc build
  and lib clippy above cover every surface this metadata/docs
  change can affect (package verify also compiles lib+bin from
  the extracted artifact).

