# Release pipeline: PipelineK local authority (SAI-055)

PipelineK is the only release automation for this repository. There is
no GitHub Actions workflow and none must be created; the pipeline below
builds, gates, packages and verifies a release candidate locally, and
publishes only behind an explicit, interactive authorization gate.

Status: pipeline, publish gate and recovery behaviour are implemented
and exercised locally. **Nothing has been published.** Publishing the
verified candidate to GitHub Releases is still NOT_RUN and requires
explicit user authorization (exact operator steps at the end).

## Tool identity (discovered, not assumed)

| Fact | Value |
|---|---|
| Command | `/home/rubentxu/.asdf/shims/pipelinek` |
| Real binary | `/home/rubentxu/.asdf/installs/pipelinek/0.103.0/bin/pipelinek` (via `asdf which pipelinek`) |
| Version | `pipeline 0.103.0`, `version --json` buildCommit `2df4497a2737bb660f3543182cc832877ddaec46` |
| Doctor | JDK 25.0.4.1 (Eclipse Adoptium), Linux x86_64, script-cache outside the repo |

The wrapper script prints this identity on every invocation; a run
credited to any other binary/version is `IDENTITY_MISMATCH`, not evidence.

## Discovered DSL (PipelineK 0.103.0, verified by experiment)

Signatures were read with `pipelinek dsl describe <name>` /
`pipelinek dsl index` and then proven with throwaway pipelines under
`/tmp` before the real pipeline was written. Compile-only validation
(`validate --compile-only`) proves compilation, not behaviour; every
mechanism below was additionally run.

- `pipeline { environment {}; stages { stage(...) { steps {} } } }`,
  `sh(String)`, `echo(String)`, `timeout(time, unit) {}` wrappers.
- `whenEnvPresent(name)` / `whenEnvIs(name, value)` gate a stage, but
  they evaluate against the pipeline `environment {}` map — **not**
  the process environment (proven: an `sh` step saw the variable while
  the gate reported it unset). The supported bridge is plan-time
  Kotlin: `val v = env("NAME") ?: ""` inside `pipeline {}`, forwarded
  with `environment { env("NAME", v) }`. Consequence: changing the
  variable needs a new run (`--rerun` or a fresh state root); a resume
  adopts the original plan and never flips the gate silently.
- `input(message, ok, timeoutSeconds) {}` blocks the run at an
  `InputRequested` event until a human answers interactively; piping
  answers to stdin does not answer it. The gated body does not execute
  before the answer (proven with a marker file that was never written).
- `withCredentials(StepSpec.CredentialsBinding.string(id, VAR)) {}`
  injects the credential as an environment variable inside the block
  only; events record bound/used/unbound by credential id, and the
  value never appears in events or console output (proven with a
  synthetic 36-byte token in a throwaway store: zero hits).
- `archiveArtifacts(artifacts = "<one glob>", fingerprint = true)`
  copies matching workspace files into
  `<control-root>/artefacts/<runId>/<stage>/`. The argument is a
  single glob — comma-separated lists do not split — so the pipeline
  uses one call per pattern. Archiving is retention, never publication.
- Kotlin string templates swallow `$name`/`$(...)`; shell code inside
  `sh("...")` must avoid `$` expansions or escape them as `${'$'}name`.
  Complex shell therefore lives in `scripts/`, not inline.
- Resume semantics (`run --resume`, also plain re-`run` with the same
  inputs): the same `runId` is adopted, completed steps are replayed
  from the journal and **not** re-executed (proven with a counter file
  that stayed at one line). A step that was in flight when its process
  died cannot be reconciled ("no result was published and no heartbeat
  is fresh") and the run fails visibly; `--rerun` starts a deliberate
  new `runId`. `runs recover` reconciles a finished-but-unrecorded
  terminal without re-running effects; `runs cancel` closes a dead run.
  PASS is the conjunction of exit code, `RunFinished` outcome and the
  first causal failure event — never one alone.

## Layout in this repo

```text
pipelines/release.pipeline.kts   the release pipeline (only automation)
pipelines/certification.pipeline.kts  cinematic certification (SAI-066)
scripts/release-pipeline.sh      operator wrapper: identity + state root
scripts/release-bytes-manifest.py  bytes manifest generator (stdlib only)
scripts/publish-release.sh       gated GitHub Releases publisher
scripts/gates.sh                 existing proportional gates (reused as-is; SAI-099 adds `lane` subcommands)
scripts/package-release.sh       existing candidate packager (reused as-is)
scripts/verify-clean-consumer.sh existing clean-consumer verifier (reused)
scripts/verify-cinematic-academy.sh  academy certification gate (SAI-066 evidence)
```

Pipeline stages: `preflight` (identity + tracked tree must be clean,
so the candidate's embedded build revision is the packaged revision)
→ `impact` (SAI-106: `./scripts/gates.sh impact-check` classifies the
change set vs `SAIAKERA_IMPACT_BASE` and cross-checks an optional
declared `SAIAKERA_IMPACT_CLASS`; mismatch fails here, before any
lane or packaging stage — see the SAI-106 note below)
→ `gates` (`./scripts/gates.sh g2`: full locked release suite +
Puerto/F72 regression; the release lane of the proportional levels)
→ `lane-parry` / `lane-rapier` / `lane-gpu-media` (SAI-099 optional
feature lanes; skipped unless `SAIAKERA_LANE_*=1`, rapier also when
the physics profile is selected — see the SAI-099 note below)
→ `lane-media` / `lane-gpu-capability` / `lane-gpu-render-parity`
(SAI-105 separate GPU guarantees; skipped unless
`SAIAKERA_LANE_MEDIA|_GPU_CAPABILITY|_GPU_RENDER_PARITY=1`)
→ `package` (`package-release.sh --out dist/release`, once per run)
→ `manifest` (`release-bytes-manifest.py` + `archiveArtifacts`) →
`verify-candidate` (`verify-clean-consumer.sh` on the packaged archive)
→ `certified` → `publish` (gated, below). No stage reimplements
another script's logic in DSL, and no step masks failures
(no `|| true`, no pipefail-less pipes): a filtered subset would be
reported as SUBSET, never PASS.

The bytes manifest (`dist/release/bytes-manifest.json`, schema
`saiakera.bytes-manifest.v1`) records, from the actual bytes: archive
name/size/sha256, external `SHA256SUMS` size/sha256, the candidate's
`VERSION.json` identity (version, build_revision, target, features),
and every archive member's size and sha256. The generator exits
nonzero on any disagreement (not exactly one archive, sums mismatch,
missing `VERSION.json`), so a manifest is never emitted for bytes
that were not read.

## Cinematic certification pipeline (SAI-066)

One local PipelineK entrypoint certifies the cinematic academy by
reusing the existing gates; it adds no tracker and no publish stage:

```bash
./scripts/release-pipeline.sh certification validate
./scripts/release-pipeline.sh certification run
./scripts/release-pipeline.sh certification resume
./scripts/release-pipeline.sh certification rerun
# Direct gate (no PipelineK): ./scripts/verify-cinematic-academy.sh
```

| Stage | Mechanism reused | Verdict role |
|---|---|---|
| `preflight` | committed-revision check (as release) | refuses a dirty tracked tree |
| `impact` (SAI-106) | `scripts/gates.sh impact-check` | classifies vs `SAIAKERA_IMPACT_BASE`; declared-class mismatch fails here |
| `academy` | `scripts/verify-cinematic-academy.sh` | **required** certification |
| `full-regression` | `scripts/gates.sh g2` | full locked release suite + Puerto/F72, recorded separately |
| `g0-dev` | `scripts/gates.sh g0` | fmt/clippy/pure debug subset, recorded separately |
| `lane-parry` / `lane-rapier` / `lane-gpu-media` | `scripts/gates.sh lane …` | optional SAI-099 feature lanes; skipped unless `SAIAKERA_LANE_*=1` |
| `lane-media` / `lane-gpu-capability` / `lane-gpu-render-parity` | `scripts/gates.sh lane …` | optional SAI-105 separate GPU guarantees (`media` / `gpu-capability` / `gpu-render-parity` verdicts stay separate); skipped unless `SAIAKERA_LANE_MEDIA|_GPU_CAPABILITY|_GPU_RENDER_PARITY=1` |
| `certified` | echo only | reached only if every stage above passed |

Deliberate non-stages (no duplicate suites): unfiltered `g1` repeats
the `g2` test step (`docs/gates.md`: prefer `g2`), and the academy
script's filtered `--lib` runs are the task-level selection; `g3`
(guide/sound multimedia) stays a separate operator gate — the
academy's optional-video guarantee lives inside the academy script
(see below) rather than being duplicated as a blocking stage.

SAI-099 lane stages (both pipelines): `lane-parry`, `lane-rapier`
and `lane-gpu-media` call `scripts/gates.sh lane …` and are
**skipped by default** — an unrequested lane is declared `NOT_RUN`
by omission (the same skipped-stage semantics as `publish`), never
counted `PASS`. Set `SAIAKERA_LANE_PARRY=1`,
`SAIAKERA_LANE_RAPIER=1` or `SAIAKERA_LANE_GPU_MEDIA=1` to request
one; in the release pipeline a physics profile selection
(`physics`/`both`) also requests the rapier lane. A requested lane
runs before packaging/certification completes, and a missing
capability (feature deps unavailable, no GPU device) fails its
stage via the lane's exit 3 with an explicit `NOT_RUN` result —
requesting a lane is asking for its evidence. Lane verdicts stay
separate from the default-feature stages: no feature claim is
laundered through a default `PASS`.
SAI-105 stages (both pipelines, same semantics): `lane-media`,
`lane-gpu-capability` and `lane-gpu-render-parity` are separate
stages requested by `SAIAKERA_LANE_MEDIA=1`,
`SAIAKERA_LANE_GPU_CAPABILITY=1` and
`SAIAKERA_LANE_GPU_RENDER_PARITY=1` respectively, each carrying
only its own guarantee verdict (`GUARANTEE-RESULT` /
`guarantee=` in the lane output). `lane-gpu-media` remains the
compatibility alias stage for the union of the first two
guarantees (SAI-099 semantics, per-guarantee lines added) and
never implies the parity stage's evidence; requesting parity
means requesting its real spike execution, and a missing device,
toolchain or locked spike deps fail the stage via exit 3
`NOT_RUN` before anything is packaged.
SAI-106 impact stages (both pipelines, same plan-time bridge
pattern; class map corrected in SAI-111; union/direct routing in
SAI-118):
`SAIAKERA_IMPACT_BASE=<rev>` selects the change set and
`SAIAKERA_IMPACT_CLASS=<class>` optionally declares the expected
class at plan time (`camera-only` also requests `lane-direct` +
`lane-media`, `physics-engine` also requests `lane-parry` +
`lane-rapier` + `lane-combined-backend`, `motion-contract` also
`lane-parry` + `lane-rapier` + `lane-combined-backend` +
`lane-gpu-render-parity`, `render-resolution` also `lane-direct` +
`lane-media` + `lane-gpu-render-parity`, `mcp-contract` also
`lane-mcp`, `academy-manual` also `lane-direct`,
`certification`/`unknown`/`mixed` request every lane stage,
`docs-only`/`packaging` request none; inert docs/packaging
companions never escalate a declared known class). The
always-run `impact` stage recomputes the class
from git (`scripts/gates.sh impact-check`) and fails the pipeline
on a declared/computed mismatch, before academy or packaging, so
a stale declaration can never under-select silently. Routing
selects task lanes only: the release `gates` stage (`g2`) and the
certification stages are unconditional in every class, and lane
evidence reuse (exact-key `PASS`, SAI-106 in
[gates.md](gates.md)) never applies to `g2`. Neither impact
variable gates publication. Note on `g0-dev`: since
SAI-099 `g0`'s prongs are independent, so a fmt-drift `FAIL` still
fails the stage but clippy/test verdicts remain visible in its
output (historical run records below predate this and describe
the then-current short-circuit).

The academy gate verifies, in a clean export produced by the native
binary: targeted `--lib` unit filters; `capabilities --json` (incl.
`build_revision` = HEAD); the export byte-identical to the in-repo
course plus `docs/MANUAL.es.md`; lesson 01 (`inspect` starter exit 2
at F72 / solution exit 0, `plan` patch 550 cm); lessons 02–05 starter
and solution compositions; lesson 06 continuity (starter exit 2 with
`unexplained_change`+`lost_object`, solution exit 0); lesson 07
propose→preview==solution and reverse→restored==starter as JSON
values; lesson 08 `--context` schema; lesson 09 timeline
(`declared_transition`). Negative probes run inside the gate: a stale
proposal preview against the moved base exits 1 with `stale_proposal`,
and no-overwrite collisions (second `--academy` export, recompile into
an existing output, rehearsal into an existing MP4) exit nonzero and
leave the destination digest unchanged. Lesson 08's fresh-agent pilot
stays NOT_RUN (underlying commands certified; no session launched).

Verdicts are kept distinct in one `CERT-RESULT` line and in the
evidence manifest: `required` (the academy gate; exit 0 only if every
required step passes), `video` (optional: PASS when ffmpeg/ffprobe are
present and the rehearsal render, ffprobe checks and collision all
pass; NOT_RUN — never PASS, never a required failure — when either
tool is missing from PATH; FAIL when a present tool's check fails),
and `full_regression` (NOT_RUN inside the academy gate by design: it
is recorded separately by the pipeline's `full-regression` stage, or
by an operator's `gates.sh g2` run, and is never counted PASS here).

Stage order is evidence-driven: academy, then full regression, then
`g0` last. At the SAI-066 base, `cargo fmt --check` fails on
pre-existing drift in `src/cinematic_project.rs` and `src/main.rs`
(owner files; not reformatted here, and the check is not weakened).
Because no step masks failures, the pipeline's overall outcome is
FAIL at `g0-dev` while that drift stands — even when the academy
stage passes — but the academy and full-regression evidence already
exists by then, and the bundle keeps the verdicts separate. Once the
owner reformats those files, the same entrypoint certifies cleanly.

Evidence bundle (survives scratch cleanup): each academy run writes
`manifest.json` (schema `saiakera.certification-evidence.v1`:
revision, tracked-dirty flag, binary path/sha256/bytes, toolchain,
started/finished/elapsed, per-step command/expected/exit/duration/
result, per-guarantee PASS/FAIL/NOT_RUN, artifact paths/sizes/sha256),
`summary.md`, `logs/` and `artifacts/` (compiled documents, proposals,
captured outputs, rehearsal MP4) plus `export-manifest.tsv`, under
`$SAIAKERA_CERT_EVIDENCE`, else `$STATE/certification` where `$STATE`
is `$SAIAKERA_PIPELINE_STATE` or the SAI-055 default
`${XDG_STATE_HOME:-~/.local/state}/pipelinek/<sha256(worktree)[:16]>`
— the same outside-repo state root as the PipelineK journal, linked
from `latest/`. An evidence root inside the worktree is refused
(exit 2). Scratch stays in `target/.tmp` and is removed on exit; the
bundle is the durable record. Stage costs are the pipeline journal's
per-stage durations plus each step's `duration_s` in the manifest —
measure them per run; the SAI-038/050 warm budgets (`docs/gates.md`)
apply to `g0`/`g2` unchanged and are not relaxed here.

### Recorded certification run (SAI-066)

PipelineK 0.103.0 (real binary
`/home/rubentxu/.asdf/installs/pipelinek/0.103.0/bin/pipelinek`,
buildCommit `2df4497a2737bb660f3543182cc832877ddaec46`), journal and
evidence under the throwaway state root `/tmp/sai066-pipeline-state`
(`SAIAKERA_PIPELINE_STATE` override, synthetic empty credential store
— no real credential in this evidence), at clean revision
`67667e5c908d2272c4717793974186e3ffb4514d`. Run
`3c24f2dd-7b31-46b4-b18a-e6517ac30b84`, pipeline exit 1:

| Stage | Result | Measured cost |
|---|---|---|
| preflight | success (tracked tree clean) | — |
| academy | success | bundle elapsed 158.32 s (60 steps PASS; slowest `build-release-mcp` 83.41 s, `unit-cinematic_project` 63.53 s — revision-change recompiles) |
| full-regression | `g2` PASS | 255.14 s (test step 190.42 s, build 59.34 s, Puerto regression ≈5 s; 583 passed / 1 ignored across targets) |
| g0-dev | FAIL (declared) | 1.55 s — `cargo fmt --check` step only (3 hunks in `src/cinematic_project.rs`, 1 in `src/main.rs:3746`); clippy/lib steps NOT_RUN inside `g0` per `gates.sh` design |
| certified | not reached | `Finished: failure` |

Bundle
`certification/20261219T020815Z-67667e5c908d-2569862` (`latest/`):
revision `67667e5…`, dirty=false, binary sha256
`6d9cd437cad8e9be7744fc9414ab0eeb49b6bf00f717114a4f9273eddff7e458`
(8,785,624 bytes), `required=PASS video=PASS
full_regression=NOT_RUN`, 18 guarantees (16 PASS; `lesson08-pilot`
and `full-regression` NOT_RUN), 35 artifacts with digests, every step
with command/expected/exit/duration. Resume adopted the same runId
in 6 s wall, replaying completed stages without re-executing them
and without writing a new bundle; the journal outcome stays
`failed` (the g0 fmt step). Direct probes on the pre-commit tree:
gate PASS warm in 73.21 s (video PASS); with ffmpeg/ffprobe removed
from PATH (symlink farm), exit 0, `required=PASS video=NOT_RUN`, zero
FAIL steps; an in-worktree evidence root exits 2 creating nothing.

Costs against the SAI-038/050 budgets, honestly: this run's `g2`
(255.14 s) exceeds the 180 s warm target because the revision change
forced lib/test recompilation (`cold=false` tracks profile
fingerprints, not revision freshness; lib test exec was 49.50 s of it).
Warm comparables remain the `docs/gates.md` figures (g2 warm
59.67–100.06 s); no budget was relaxed. Two defects were caught by
the development runs and fixed before this recorded run: the step
`command` column was dropped from the manifest, and a cached binary
embedding an older `build_revision` failed the HEAD assertion — the
gate now forces a build-script rerun (mtime-only `touch build.rs`)
when the embedded revision differs from HEAD. This
recorded-evidence commit changes no compiled input except the
embedded build revision; rerun the entrypoint at the new HEAD to
re-attest it.

## Cinematic distribution requalification (SAI-068)

SAI-068 recertifies the cinematic surface added since SAI-054
from a clean consumer, reusing this pipeline unchanged in stages:
no second pipeline was created and the certification pipeline
above is untouched. What changed is inside the two existing
scripts: `package-release.sh` now also ships the candidate
binary's own academy export (41 files) and the standard catalog
documents (32 files) with both lists declared exactly in
`VERSION.json` (85-file allowlist; see
[DISTRIBUTION.md](DISTRIBUTION.md)), and
`verify-clean-consumer.sh` gained five guarantees —
`capabilities_cinematic`, `cinematic_academy_export`,
`cinematic_smoke`, `cinematic_catalog_folder`,
`director_view_lab` — plus a 13-tool MCP handshake rooted at the
packaged academy that calls the five cinematic MCP tools. The
`verify-candidate` stage therefore certifies the cinematic
distribution surface over the same candidate bytes; rollback
inside the pipeline stage stays NOT_RUN by design (single
archive), and the direct verifier run with `--rollback` on the
base-revision fixture is the rollback evidence.

Recorded run at revision
`f0a1d90e743fb5dab28f92bb0d005a7e8001947c`, PipelineK 0.103.0
(real binary
`/home/rubentxu/.asdf/installs/pipelinek/0.103.0/bin/pipelinek`),
journal/control and synthetic empty credential store under
`/tmp/sai068-pipeline-state2` (700 permissions; no real
credential in this evidence), run
`ba324c50-171d-45ed-8b4a-8d63beced074`, exit 0,
`Finished: success`, 433.24 s wall:

| Stage | Result |
|---|---|
| preflight | success (tracked tree clean) |
| gates | `g2` success (lib 480 passed / 1 ignored; all targets green) |
| package | success — archive 3,437,928 bytes, sha256 `d0b0c318…13d43` |
| manifest | success (85 members) |
| verify-candidate | PASS — 20 guarantees PASS, `rollback_restores_bytes` NOT_RUN (single archive, declared) |
| certified | success |
| publish | skipped (`SAIAKERA_PUBLISH` empty); never invoked |

Determinism evidence: a direct `./scripts/package-release.sh`
run at the same revision produced the identical archive sha256
before the pipeline run. The direct verifier run with
`--rollback` on the `8149958…` fixture archive passed all 21
guarantees including rollback A→B→A (56 s). Publication remains
NOT_RUN without explicit authorization; `publish = false` is
unchanged and no credential was used.

First pipeline launch attempt at this revision failed before any
stage (exit 1, credential-store POSIX permission enforcement on
a 755 `/tmp` store); the recorded run above is the retry with a
700 store. Compile-only validation of both pipelines exits 0.

## Guarantees: CERTIFIED is not PUBLISHED

- **CERTIFIED** (local): `gates`, `package`, `manifest` and
  `verify-candidate` passed for the exact candidate bytes of this
  revision. The per-guarantee evidence (help, version/schema equality,
  doctor, Puerto regression, lab, demo, guide, capabilities and
  cinematic academy/smoke/catalog-folder/Director-View checks,
  MCP handshake with the cinematic tools, internal sums,
  allowlist, update/uninstall/rollback where an older archive is
  supplied) is the `verify-clean-consumer.sh` output in the run console.
- **PUBLISHED** (remote): additionally, the `publish` stage ran and
  `publish-release.sh` read the GitHub Release back and matched both
  asset digests (archive + `SHA256SUMS`) against the manifest. The
  receipt is `dist/release/publish-receipt.txt`. Until then a release
  is, at most, CERTIFIED — `archiveArtifacts` does not change that.

## Publish gate and credentials

The `publish` stage executes only when both hold:

1. `SAIAKERA_PUBLISH` is set in the operator's environment, and
2. a human answers the stage's interactive `input` prompt.

`publish-release.sh` then branches on the same variable:

- unset / any other value: refuse, exit 2 (even if invoked directly);
- `dry-run`: re-verify the candidate, regenerate the manifest, print
  the exact `gh release create ...` command, exit 0. It invokes no
  `gh` command at all — nothing remote is created, updated or queried;
- `1`: real publish. Requires the `github-token` credential binding
  (below) and `gh`. If the tag's release already exists, assets are
  reconciled by digest: matches are adopted untouched, missing assets
  uploaded, mismatches refuse (never `--clobber` an immutable tag).
  PUBLISHED is printed only after the read-back matches.

Credentials never travel through argv or logs. Register the token
once, interactively, in the local PipelineK store (outside the repo):

```bash
printf '<token>' | pipelinek credentials add --kind secret-text --from-stdin github-token
pipelinek credentials list   # redacted; shows id/kind only
export PIPELINE_STORE_PASSPHRASE='<store passphrase>'   # env only, never committed
```

Runs force `PIPELINE_CREDENTIALS_MASKING=required`; with that posture
the runtime requires `PIPELINE_STORE_PASSPHRASE` at startup, so export
it (your own store) or point `PIPELINE_CREDENTIALS_STORE` at a
throwaway store for credential-free evidence runs, as was done for the
recorded runs below. The publish script reads `GH_TOKEN` from its
environment (supplied solely by the pipeline binding) and never prints it.

## State, journal and recovery

Journal and control root live outside the repo by construction.
`scripts/release-pipeline.sh` derives
`${XDG_STATE_HOME:-~/.local/state}/pipelinek/<sha256(canonical worktree)[:16]>`
(override: `SAIAKERA_PIPELINE_STATE`) and refuses any state root inside
the worktree. Recorded evidence runs used `/tmp` state roots because
the execution sandbox here cannot write the home state dir; the paths
below say so explicitly. Recovery commands:

```bash
./scripts/release-pipeline.sh resume    # adopt same runId; completed steps not re-run
./scripts/release-pipeline.sh rerun     # deliberate new runId (e.g. after changing SAIAKERA_PUBLISH)
pipelinek inspect <runId> --db <state>/run.sqlite --control-root <state>/control --state
pipelinek events  --db <state>/run.sqlite <runId>
pipelinek runs cancel  <runId> --db <state>/run.sqlite --control-root <state>/control --reason <why>
pipelinek runs recover <runId> --db <state>/run.sqlite --control-root <state>/control --dry-run
```

## Recorded evidence (SAI-055 runs)

All runs used PipelineK 0.103.0 (identity above) with journal/control
roots in throwaway `/tmp` state dirs (the execution sandbox here cannot
write the home XDG state dir) and a synthetic, empty credential store
(`PIPELINE_CREDENTIALS_STORE` under `/tmp` plus a synthetic
`PIPELINE_STORE_PASSPHRASE`): no real credential exists in any evidence
run. First launch without the passphrase env exited 3 before any stage
(`Passphrase required`) — that is the discovered prerequisite of the
forced `PIPELINE_CREDENTIALS_MASKING=required` posture; the retry with
the synthetic store adopted the same launch.

End-to-end run (negative publish test), revision `2e7c157`:
run `fbff93a6-7d40-4700-9485-c3562b2fe318`, state `/tmp/sai055-state-e2e`,
exit 0, `inspect --state` = `terminal outcome=succeeded`. Stages:
preflight success (tracked tree clean at `2e7c157…`); gates `g2` PASS
(243.18 s cold; lib 267 passed, bin 91, sdk/mcp/doc targets green,
Puerto/F72 regression PASS); package success; manifest success;
verify-candidate PASS (15 guarantees PASS, `rollback_restores_bytes`
NOT_RUN — single archive, declared); certified success. Candidate:
`saiakera-0.1.0-x86_64-unknown-linux-gnu.tar.gz`, 2,573,391 bytes,
sha256 `702ab9c90cdd9491c7e56214dd35df34fd40503566d2f99a613181ca1c6bb8ef`;
bytes manifest lists its 12 members (binary 6,938,392 bytes, sha256
`97c6229a…`). Publish gate: journal ends
`49 GateEvaluated → 50 StageSkipped → 51 RunFinished` with console
`[stage: publish] skipped: variable 'SAIAKERA_PUBLISH' is empty`, and
`dist/release/` contains no `publish-attempts.log` and no receipt:
without authorization the publish stage does not merely skip the
upload, `publish-release.sh` is never invoked.

Resume/adoption on that run: `./scripts/release-pipeline.sh resume`
relaunched the **same** runId `fbff93a6…`, replayed every stage to
success without re-executing steps, and the candidate archive kept the
identical sha256 and mtime — completed effects are adopted, not
duplicated. Throwaway-pipeline proofs behind this: a counter file
stayed at one line across resume, while a run killed mid-step adopted
its completed stage, failed the in-flight step visibly
(`could not be reconciled: no result was published and no heartbeat is
fresh`, `RunFinished` failure), and `--rerun` produced a new runId.

Positive gate test, attempt 1, revision `470c1de`:
run `6f06d097-be1b-4412-b59d-fb9a0b2df586`, state `/tmp/sai055-state-pos`.
It failed visibly before the gate: second verification in the same
worktree hit stale consumer-simulation output (`guide_ffmpeg` FAIL).
Fix `b9e9ffa` makes the pipeline remove `dist/consumer-sim` before
verifying, so retries verify candidate bytes, not leftovers.

Positive gate test, attempt 2, revision `b9e9ffa`:
run `2b967046-d046-41cb-aef7-a58e12096ca1`, state `/tmp/sai055-state-pos2`,
`SAIAKERA_PUBLISH=dry-run`. Gates `g2` PASS (230.09 s), package +
manifest + verify-candidate PASS (guide_ffmpeg PASS after the fix),
certified success; candidate 2,573,417 bytes, sha256
`9bb8801fba0724e0dbfe409fa02ae982c0f605f9327ea3688c3f6cd0e639b904`.
The publish stage was entered (`GateEvaluated` seq 46, stage started,
gate echo printed) and the journal's last event is
`52 InputRequested`; harness timeout (exit 124) stopped the run there,
awaiting a human. `publish-attempts.log` is absent: the stop boundary
is exactly the interactive `input` — before the credential binding,
before `publish-release.sh`, before any `gh` invocation. Answering
`input` from piped stdin or a PTY line discipline did not release the
gate in throwaway experiments (input echoed, no progress), so an
in-pipeline dry-run past the gate is NOT_RUN here; the dry-run logic
itself is proven directly:

Direct `publish-release.sh` checks (against the `702ab9…` candidate):
`SAIAKERA_PUBLISH=dry-run` exit 0, printing
`gh release create v0.1.0 dist/release/saiakera-0.1.0-x86_64-unknown-linux-gnu.tar.gz dist/release/SHA256SUMS --repo Rubentxu/saiakera --title "Saiakera 0.1.0" --notes-file dist/release/release-notes.md`
with no attempts log written; `SAIAKERA_PUBLISH=1` without a bound
token exits 1 before any `gh` call; unset or bogus mode exits 2;
dry-run with no candidate exits 1. (The dry-run initially caught a
real bug — `repository` lives under `[package]` in `Cargo.toml` —
fixed in `470c1de`.)

Credential plumbing proof (throwaway store, synthetic 36-byte token):
binding injected `GH_TOKEN` (present, correct length), events showed
only bound/used/unbound by id, and the token value had zero hits in
the run events and output plane.

`g0` disposition: `./scripts/gates.sh g0` at this base reports FAIL on
`cargo fmt --check` only — drift in `examples/cinematic_project.rs`,
`src/creative_proposal.rs` and `src/narrative_continuity.rs`, all
untouched by SAI-055 (`git diff HEAD` empty for them; last touched by
`fe89f04`/`7e413d4`/`e0c9c3c`). Per `gates.sh` design the clippy and
lib steps are then skipped, so they are NOT_RUN inside `g0`; the fmt
step is declared NOT_RUN for this increment (pre-existing, separate
owner work) rather than fixed here. The pipeline's `g2` evidence above
covers the full locked release suite independently.

After recording, `dist/` and `target/` build outputs were removed
from the worktree; journals remain only in the `/tmp` scratch states
named above (ephemeral, outside the repo by design).

## Publishing for real (NOT_RUN — needs explicit authorization)

1. Ensure a clean tracked tree at the release revision/tag.
2. Register/rotate the `github-token` credential (above) and export
   `PIPELINE_STORE_PASSPHRASE` in your shell only.
3. `SAIAKERA_PUBLISH=dry-run ./scripts/release-pipeline.sh run` —
   read the printed `gh` command at the gate; this run still builds
   and re-verifies a fresh candidate before reaching the gate.
4. Only with explicit user authorization for this exact candidate:
   `SAIAKERA_PUBLISH=1 ./scripts/release-pipeline.sh run` and answer
   the interactive prompt. Changing the variable requires this new
   run; a resume of the dry-run run keeps its original (skipped or
   dry) plan.
5. Confirm the PUBLISHED line and `publish-receipt.txt`, then download
   the remote assets and repeat `sha256sum -c` plus the minimal
   consumer checks from the downloaded bytes before calling the
   release done.

## Limits and NOT_RUN

- The real publish (step 4) has NOT_RUN: no GitHub Release was created
  or updated by this increment, and no real credential was used.
  Evidence stops at the interactive gate and at the script's dry-run.
- Pipeline `gates` stage is `g2` by design (release lane). `g0`'s
  `cargo fmt --check` step fails at the base revision on pre-existing
  formatting drift (details in Recorded evidence) and is declared
  NOT_RUN here rather than fixed as unrelated work; `g0`'s clippy/lib
  steps are skipped by `gates.sh` itself after a fmt failure. `g3`
  multimedia is not a pipeline stage; guide/demo/lab coverage comes
  from `verify-candidate` against the packaged bytes.
- Only the host target (`x86_64-unknown-linux-gnu`) is built and run
  here, matching `docs/DISTRIBUTION.md` platform states: arm64/macOS
  NOT TESTED, Windows NOT SUPPORTED.
- `input` answers require a genuinely interactive console; piped
  stdin does not answer the gate (proven). Unattended publish is
  therefore impossible by construction, which is the point.
- The journal proves what the local pipeline executed; it is not a
  signature or SLSA provenance. Integrity rests on the shipped
  `SHA256SUMS`/bytes manifest, exactly as stated in `DISTRIBUTION.md`.
