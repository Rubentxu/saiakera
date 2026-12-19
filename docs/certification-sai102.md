# Certification — Cross-surface regression (SAI-102, final task)

Real runtime execution evidence for the integrated tree at
`0aaae66`: Puerto/F72, legacy JSON, motion bake/replay,
articulated fall + bullet, FK/IK order independence, CPU vs
GPU spike parity, CLI/SDK/MCP coherence, portable musl clean
consumer (baseline + physics), SAI-099 gate lanes, and academy
reproducibility under a clean shell. The audit that commissioned
this task left its whole table `NOT_RUN`; every row below ran.
This document records commands, exit codes and measured numbers
only. It certifies no human perception, no photorealism, and no
published release. Numerical evidence and visual/media evidence
are kept in separate rows; nonzero exits are shown verbatim.

| Field | Value |
|---|---|
| Base revision | `0aaae668dbf7b3c408667cdea0f2ce79547e924c` (`origin/main`, SAI-101) |
| Branch | `agent/sai-102` (worktree `.worktrees/sai-102`); evidence-only commit on top of base |
| Binary | `saiakera 0.1.0`, build revision `0aaae66…` (`version --json` from the packaged musl binary, item 7) |
| Environment | Gates-style on every cargo run: `CARGO_TARGET_DIR=$PWD/target TMPDIR=$PWD/target/tmp`; academy spot subset rerun under `env -i` clean shell (item 10) |
| Host / toolchain | Linux 7.3.6 (Bazzite) x86_64, 64 cores; `rustc 1.99.0 (b940084d7 2026-09-28)`, `cargo 1.99.0`; `ffmpeg`/`ffprobe` 9.0.2; NVIDIA GeForce RTX 4060 Ti, driver 620.85.02, Vulkan DiscreteGpu (`vulkaninfo` + spike startup row) |
| Engine code changed | None. No `src/**`, `spike/**`, bake/contact/transition internals, `Cargo.toml`/lock, or script behavior was edited. This record and one summary section in `docs/DISTRIBUTION.md` are the only changes; no integration-test addition was needed (every required check already had an executable) |
| Placement note | This record sits at `docs/certification-sai102.md`, not inside `docs/examples/action-cinema/`: that tree is embedded verbatim by `src/academy.rs` and the SAI-065 export test pins `embedded == on-disk + 1`, so a new file there would require an allowlist edit in `src/` (outside this task's write scope). The supervisor may relocate + allowlist it at integration if desired |

Pre-existing declared issues are recorded verbatim where they
appear and are not new failures: `g0` fmt-prong FAIL (owner
drift in `src/cinematic_project.rs` / `src/main.rs`), shot-B
`package --validate` `keyframe_out_of_range` on `time_mapping`
shots (SAI-094 gap), and `course.json` locked at 9 lessons.

## Regression table (all items executed)

| # | Check | Verdict |
|---|---|---|
| 1 | Puerto F72 inspect/plan + repair→check-film correspondence | PASS |
| 2 | Legacy JSON compatibility (pre-evolutive fixtures + nine-lesson starters) | PASS with declared surface already documented |
| 3 | Motion bake/replay equality, camera-only reuse, invalid ingress (SAI-097) | PASS |
| 4 | Articulated fall + bullet (SAI-094 tests, ffprobe, package A; package B declared gap) | PASS with one declared gap |
| 5 | FK/IK order independence (scrambled/repeated queries) | PASS |
| 6 | CPU vs GPU spike resolved parity + forced-no-device row | PASS |
| 7 | CLI/SDK/MCP coherence from the packaged binary | PASS with one declared known behavior |
| 8 | Portable musl clean consumer, freshly built baseline + physics | PASS (rollback guarantee NOT_RUN: no fixture supplied) |
| 9 | Gates: `g0` + lanes default/parry/rapier/gpu-media | FAIL on `g0` fmt prong only (declared); all lanes PASS |
| 10 | Academy reproducibility, clean-shell (`env -i`) subset | PASS |

### Item 1 — Puerto F72 + repair → check-film (SAI-096)

Binary: `target/release/saiakera` (default features, locked).

- `inspect examples/puerto.json` → exit **2**: `end_cm 200`,
  `failed_frames 48`, `first_failure [72, "occluded"]`
  (by `pier`, 8696 px), `reveal_min_pct 14.358873350403782` at
  frame 72. Expected failure by design.
- `plan examples/puerto.json` → exit **0** (2.9 s): patch
  `set_camera_end puerto-01`, `end_cm = 550`.
- `diagnose examples/puerto.json examples/near.json` → exit
  **2**: first failure frame 72 `occluded`, 9312 isolated /
  8268 visible px, 88.78865979381443 % vs 90 % threshold,
  1 failed frame. Exact SAI-091-era invariant numbers.
- `repair examples/film-repara-libre.json B 250,300,350,400,450,500,550,600,650,700,800`
  → exit **0**, `status proposed`, patch `set_camera_end B ->
  450`, expected `reveal_min_pct 96.68780061215567`,
  `failed_frames 0`, `visibility_passed true`.
- `check-film examples/film-repara-libre.json <patch> B <same ends>`
  → exit **0**: `passed: true`, `measures_match: true`,
  expected == actual bit-for-bit (`96.68780061215567`). This is
  the SAI-096 `float_roundtrip` correspondence: the serialized
  f64 parses back exactly, so repair and the independent check
  agree on every digit.
- Declared behavior, recorded not a failure:
  `repair examples/film-repara.json B …` (the same film with
  `continuity.preserve_direction: true`) → exit **2**,
  `status conflict`, no patch (every candidate discards as
  `direction_not_certified`/`subject_covered`). Feeding the
  resulting null patch to `check-film` → exit **1**
  `invalid_patch` ("The patch is not a repair patch"). This is
  the documented SAI-083 behavior of the directed fixture.

### Item 2 — Legacy JSON compatibility

- `examples/puerto.json`, `examples/near.json`,
  `examples/film-repara.json` parse and behave as before
  (items 1/8 exercise them end to end).
- `film examples/film-repara-libre.json` → exit **0**,
  `saiakera.film.v1`, 120 frames, 5 s.
- Lesson 01 starter/solution (Puerto-shaped scenes):
  `inspect starter.json` → exit **2** (`end_cm 200`, 48 failed,
  first `[72, occluded]`); `inspect solution.json` → exit
  **0** (`end_cm 550`, 0 failed, `passed true`).
- Film-shaped starters (lessons 02/06) are not Puerto scenes:
  `inspect …/02-time-study/starter.json` → exit **1**
  `invalid_input` ("unknown field `name`, expected one of …"
  Puerto-scene fields) — the correct refusal for the wrong
  verb. Through their own surface they work:
  `cinematic docs/examples/action-cinema/project.json
  …/02-time-study/starter.composition.json <out>` → exit **0**.
- `docs/examples/action-cinema/course.json` still declares
  exactly **9 lessons** (`01-pillar-reveal` …
  `09-final-production`) — locked at 9 as declared (SAI-065
  test); the articulated-motion module stands beside the
  course, uncovered by the manifest, as SAI-094 declared.

### Item 3 — Motion bake/replay (default + rapier lane)

- Default build: `cargo test --release --locked --lib
  motion::bake::` → exit **0**, **29 passed** (1m44s wall
  including the release test build). Decisive rows inside:
  `physics_bake_replay_matches_direct_simulation` (feature-off
  explicit variant), `directed_bake_matches_fk_and_header_stamp`,
  `replay_after_reload_steps_nothing`,
  `reverse_slow_freeze_mapped_replay_reads_stored_samples`,
  `interpolation_is_linear_translation_and_slerp_orientation`.
- Rapier lane (item 9): `motion::bake::` **34 passed** with
  `--features rapier-backend`; the directed one-shot
  `cargo test --features rapier-backend --lib --
  motion::transition:: motion::bake::` → exit **0**, **52
  passed** (the earlier mistyped invocation without `--`
  exited 1 with a cargo usage error before running anything;
  recorded here only to keep the log honest — it tested no
  code).
- Camera-only reuse hit: `store_hit_returns_identical_track_
  camera_only_reinsert_is_hit` → exit **0**, 1 passed. A
  reinsert differing only in camera returns the identical
  stored track (hit, no rebake).
- Invalid ingress refusals (SAI-097 codes, resealed hostile
  tracks still refused): `cargo test --lib ingress_` → exit
  **0**, **6 passed**: `ingress_oversized_shape_rejected_
  under_consumer_limits`, `ingress_duplicate_body_ids_
  rejected_even_when_resealed`,
  `ingress_bad_quaternion_norm_rejected_even_when_resealed`,
  `ingress_inconsistent_steps_taken_rejected_even_when_
  resealed`, `ingress_oversized_shape_rejected_on_load`,
  `store_budget_composes_with_bake_limits_ingress_first`.
  Digest integrity alone never admits a semantically invalid
  track.

### Item 4 — Articulated fall + bullet

- `cargo test --release --locked --test sai094_academy` →
  exit **0**, **7 passed** (20 s wall). Measured again on
  this tree: IK reached residual `1.686e-7` m (bound 1e-4 m),
  unreachable residual `1.000000` m (`TooFar`, no stretch);
  fall: 73 samples, bake-vs-direct `0.0`, max segment error
  `1.192e-7` m, fore drop `0.9100` m, settled clearance
  `0.000000` m — identical to the SAI-094 record.
- Transition fall fixture (rapier lane):
  `stylized_fall_settles_with_contact_and_bounded_joints` →
  exit **0**, 1 passed, inside the lane's 18 transition tests.
- Media evidence (separate from the numbers above):
  `ffprobe -count_frames …/05-freeze-orbit/bullet.mp4` →
  h264, 576×324, 24/1 fps, **120 frames, 5.000000 s**,
  31,898 bytes — byte-size and facts identical to SAI-094.
- `package --validate …/05-freeze-orbit/package-a` → exit
  **0**: `valid: true`, `integrity_valid: true`, schema
  `saiakera.package-validate.v1`, status `ensayo`, freshness
  `unverified`.
- Declared gap, verbatim (not a new failure):
  `package …/bullet-film.json B <fresh>` → exit **0**, then
  `package --validate <fresh>` → exit **2** with
  `keyframe_out_of_range`: "Image critical (frame 84) does
  not match shot 48's interval [120, B)" (and the same for
  frame 119). The validator's interval check is not
  mapping-aware for `time_mapping` shots (SAI-094 gap,
  unchanged). No shot-B package is claimed as validated.

### Item 5 — FK/IK order independence

- `random_access_replay_is_order_independent` (rapier build)
  → exit **0**; `motion::ik::` suite → exit **0**, **14
  passed**; SAI-094 step 06 (same track, two cameras,
  re-reads identical in any order, delta `1.192e-7` m) →
  passed inside item 4's run.
- CLI scrambled queries on `bullet-film.json`, requested in
  the order 119, 47, 95, 60, 96, 59 — every query exit **0**
  with the frozen-clock mapping intact (47→world 47,
  59→59, 60→60, **95→60 frozen**, 96→60 release beat,
  119→83). Repeating 60/95/119 afterwards produced
  **byte-identical** JSON (`cmp` clean): no query mutates
  replay state.

### Item 6 — CPU vs GPU spike parity (SAI-091, rerun)

Spike built cold: `cargo build --release --offline
--manifest-path spike/Cargo.toml` (gates env) → exit **0**
(4m37s wall; Bevy 0.19). The three decisive modes from
`spike/RESULTADO-091.md`, rerun on the RTX 4060 Ti:

- `sai024-bevy-spike resolved-cpu` → exit **0** (0.03 s):
  `track_fk_max_diff 6e-8`, FK parts vs source `0.0`, hero
  iso/vis 3175/1034, proxy-vs-core Δ−1 px, skin gate 6/6
  probes match, bind identity error `0.0`.
- `sai024-bevy-spike resolved` → exit **0** (~1.1 s): startup
  row names RTX 4060 Ti / Vulkan / DiscreteGpu / driver
  620.85.02; `cpu_gpu_id_parity` **agree 186 624 / 186 624,
  disagree 0, ratio 1.000000**, unknowns 0/0;
  `actor_mask_agreement` collapsed 1.000000 (hero iso/vis
  3175/1034 both sides, pier 4284); `skin_cpu_gpu_parity`
  CPU 2032 px = GPU 2032 px, union mismatch 0. Every SAI-091
  number reproduced exactly.
- `SAI091_FORCE_NO_DEVICE=1 sai024-bevy-spike resolved` →
  exit **2**: `{"row":"limitation","kind":"device_absent",
  "status":"simulated_absent","detail":"no rendering device
  (simulated probe); no verdict issued"}` — no CPU image is
  ever substituted for a GPU verdict.

### Item 7 — CLI/SDK/MCP coherence (packaged binary)

Source: the freshly packaged musl MCP binary extracted by
the item 8 clean-consumer run (`bin/saiakera`, 14,164,976 B,
build revision `0aaae66…`).

- `version --json` → exit **0**: `saiakera.version.v1`,
  `0.1.0`, `build_revision 0aaae668…`, 4 keys (no `features`
  key — discovery honesty, below).
- `capabilities --json` → exit **0**: 9 cinematic
  operations and **13 MCP tools** advertised
  (`saiakera_discover` first), `mcp.available: true`.
  Neither `rapier` nor `parry` appears anywhere in the
  document. That non-advertisement is the known declared
  behavior since SAI-093/095 (the `VERSION.json`
  `physics_profile` block is the declaration; the binary
  must not overclaim a compiled-in backend) — recorded,
  not failed as new. The clean-consumer guarantee
  `capability_discovery_honesty` proves the same in both
  profiles (item 8).
- `doctor --json` → exit **0**: all 5 checks `pass`
  (`binary_version`, `ffmpeg`, `ffprobe`,
  `mcp_configuration` with `feature_enabled: true`,
  `disk_space`).
- MCP stdio handshake, direct:
  `mcp --root $PWD --scene examples/puerto.json` →
  exit **0**; `initialize` → protocol `2024-11-05`, server
  `saiakera 0.1.0`; `tools/list` returns exactly the 13
  registry tools in capabilities order. The verify script's
  deeper MCP subchecks (discover + all 5 cinematic tools
  returning `structuredContent`) also PASS in item 8.
  Declared host contract, recorded: bare `mcp --root <dir>`
  without `--scene`/`--film`/`--timeline`/`--catalog`
  exits **1** ("mcp requires at least --scene, --film,
  --timeline, or --catalog fixed by the host") — the host
  fixes the project; there is no free-floating mode.
- SDK surface: no separate SDK binary exists; the library
  bridge is exercised by the full suite (item 9 gate) and
  the packaged schema (`schema_equality` PASS, 390,933 B
  byte-identical). No coherence gap found between CLI,
  capabilities registry and MCP tool list.

### Item 8 — Portable musl clean consumer (fresh candidates)

Built from this tree with the unmodified packager
(`bash -n` clean on all three scripts before any run):

- Baseline: `package-release.sh --target
  x86_64-unknown-linux-musl` → exit **0** (2m22s wall).
  Archive `saiakera-0.1.0-x86_64-unknown-linux-musl.tar.gz`,
  10,265,841 B, sha256
  `308e62b266db18775401bcdb78a9d13102cf035a1d1d7d57f62d3a82b03febc0`;
  binary 14,164,976 B, features `[mcp]`, static-pie musl.
  `verify-clean-consumer.sh <archive>` → exit **0** (1m05s):
  **26 guarantees PASS**, `rollback_restores_bytes NOT_RUN`
  (single archive supplied; no older fixture was provided
  to this task — declared, and the supervisor may rerun
  the baseline with a rollback fixture at integration).
  Includes `physics_profile_declaration` baseline row
  (`included=False`, `rapier_delta_vs_mcp=0B` by
  construction) and `capability_discovery_honesty`.
- Physics (feasible, so run): `package-release.sh
  --target x86_64-unknown-linux-musl --profile physics` →
  exit **0** (2m45s wall). Archive
  `saiakera-0.1.0-x86_64-unknown-linux-musl-physics.tar.gz`,
  10,269,414 B, sha256
  `094f54aa6b85a5abd1c6e94b3193505d694c28ac83114d6be2ffe79f1d927d4f`;
  binary 14,169,072 B, features `[mcp, rapier-backend]`,
  static linkage re-measured from extracted bytes.
  `verify-clean-consumer.sh <physics archive>` → exit
  **0** (1m48s): **26 PASS**, rollback NOT_RUN as above;
  `physics_profile_declaration` physics row
  (`included=True`, `rapier_delta_vs_mcp=4096B`,
  determinism `same_platform_bit_identical`, never
  cross-platform).
- Consumer discipline held in both runs by the script's
  construction: `env -i PATH=/usr/bin:/bin`, HOME/TMPDIR
  inside the simulation, cargo absent
  (`no_cargo_in_consumer_env PASS`). Candidates stay
  uncommitted under gitignored `dist/`; nothing was
  published.

### Item 9 — Gates (SAI-099 lanes, verbatim GATE-RESULT lines)

- `./scripts/gates.sh g0` → exit **1**:
  `GATE-RESULT gate=g0 cold=true duration_s=161.97 result=FAIL`
  (2m42s wall). The sole failing prong is formatting —
  the declared owner drift, unchanged:
  `Diff in …/src/cinematic_project.rs:94` (also :116, :123)
  and `Diff in …/src/main.rs:3747`;
  `STEP-RESULT gate=g0 cold=false duration_s=3.86 result=FAIL`.
  The other prongs are green and visible (no short-circuit):
  clippy `-D warnings` STEP PASS (77.09 s) and the pure
  subset STEP PASS (9.32 s) with the selection guard intact
  (16 filters, counts 32/48/4/7/7/10/6/13/14/16/18/29/13/31/
  21/10, total 553 — none zero).
- `./scripts/gates.sh lane default` → exit **0**:
  `GATE-RESULT gate=lane-default cold=false duration_s=9.51 result=PASS`
- `./scripts/gates.sh lane parry` → exit **0**:
  `CAPABILITY … result=AVAILABLE`;
  `GATE-RESULT gate=lane-parry cold=false duration_s=91.93 result=PASS`
  (contact 19 + marker 1).
- `./scripts/gates.sh lane rapier` → exit **0**:
  `GATE-RESULT gate=lane-rapier cold=false duration_s=115.66 result=PASS`
  (physics 11 + bake 34 + transition 18 + both markers 1/1).
- `./scripts/gates.sh lane gpu-media` → exit **0**:
  `GATE-RESULT gate=lane-gpu-media cold=false duration_s=33.62 result=PASS`
  (media steps PASS + hardware Vulkan device present —
  RTX 4060 Ti; `llvmpipe` alone would have been NOT_RUN).
- Own-tree gate: `cargo test --release --locked` → exit
  **0** (2m58s wall): lib 552 passed / 1 ignored, bin 93,
  sai094 7, and every integration/doc target green (735
  `ok` lines, 0 failed). No engine code changed, so this
  proves the certified baseline is the tested baseline.

### Item 10 — Academy reproducibility (clean shell)

`env -i PATH=<packaged musl binary>:​/usr/bin:/bin
HOME=<scratch>` from a fresh scratch directory (the copied
binary was the physics-profile musl build; both profiles
were verified in item 8 and differ only by the declared
rapier delta):

- Harbor: `package …/harbor/film.json B harbor-pkg` →
  exit **0**; `package --validate harbor-pkg` → exit **0**
  (`valid: true`, `integrity_valid: true`) — the SAI-083
  lesson reproduces from the packaged bytes alone.
- Articulated step: `frame …/bullet-film.json 95` → exit
  **0**, shot B local 47 → world **60** (frozen);
  `package …/bullet-film.json A bullet-pkgA` → exit **0**;
  `package --validate bullet-pkgA` → exit **0**
  (`valid/integrity_valid true`).
- Puerto spot-check in the same shell: `inspect
  examples/puerto.json` → exit **2** (expected), `plan` →
  exit **0** with `end_cm 550`.

## Per-item verdicts

| # | Verdict | Decisive evidence |
|---|---|---|
| 1 | PASS | inspect exit 2 F72 `occluded` 14.36 %; plan exit 0 `end_cm=550`; repair→check-film `passed/measures_match` exact at 96.68780061215567 % (450 cm) |
| 2 | PASS (declared surfaces) | Legacy fixtures behave as before; lesson-01 starter exit 2 / solution exit 0; film-shaped starters compile via `cinematic` (inspect refusal exit 1 is the correct wrong-verb behavior); `course.json` still 9 lessons (declared lock) |
| 3 | PASS | Bake default 29 passed; rapier bake 34 / transition 18 passed; camera-only reuse hit; 6 ingress refusals incl. resealed hostiles |
| 4 | PASS with declared gap | sai094 7/7 (IK 1.686e-7 m, fall seg err 1.192e-7 m); bullet.mp4 120f/5.000 s; package A validate PASS; package B validate exit 2 `keyframe_out_of_range` verbatim (SAI-094 gap, unchanged) |
| 5 | PASS | `random_access_replay_is_order_independent` ok; IK 14 passed; scrambled CLI frames keep frozen mapping, repeats byte-identical |
| 6 | PASS | resolved-cpu exit 0; GPU resolved exit 0, ID parity 186 624/186 624 (ratio 1.000000), skin 2032=2032; forced-no-device exit 2 limitation row |
| 7 | PASS with declared known behavior | version/capabilities/doctor exit 0 from packaged binary; MCP protocol 2024-11-05, 13/13 tools; no rapier/parry advertisement (declared since SAI-093/095); bare `mcp` without host-fixed project exit 1 (declared) |
| 8 | PASS (rollback NOT_RUN) | Fresh baseline + physics musl candidates built and clean-consumer verified exit 0, 26 PASS each; `rollback_restores_bytes NOT_RUN` (no fixture supplied) |
| 9 | FAIL `g0` fmt prong only (declared); lanes PASS | `GATE-RESULT gate=g0 … result=FAIL` on `cinematic_project.rs`/`main.rs:3747` drift only; clippy + pure subset PASS; lane default/parry/rapier/gpu-media all PASS verbatim above |
| 10 | PASS | Clean-shell harbor package+validate exit 0; bullet frame 95→world 60 exit 0; bullet package A validate exit 0; Puerto inspect 2 / plan 0 (550) |

## NOT_RUN / gap list (complete)

1. Clean-consumer `rollback_restores_bytes`: NOT_RUN in both
   profiles (single archive supplied; no older rollback
   fixture was part of this task). Exit 0 overall with the
   NOT_RUN declared by the script, never counted as PASS.
2. Cross-platform bit-identity: never claimed (determinism
   scope remains `same_platform_bit_identical`).
3. Shot-B `package --validate` on `time_mapping` films:
   FAIL exit 2 `keyframe_out_of_range` (item 4) — declared
   SAI-094 engine gap, unchanged, not fixed here (engine
   fixes are out of this task's scope by instruction).
4. `g0` fmt prong: FAIL (item 9) — pre-existing owner drift
   in `src/cinematic_project.rs` and `src/main.rs:3747`;
   untouched under this task.
5. `course.json` locked at 9 lessons; articulated module
   remains an extension tree beside the course (declared).
6. Capabilities/doctor/version advertise no rapier/parry
   backend in either profile (declared since SAI-093/095);
   physics verdicts remain library-level, with no CLI
   solver claim from the packaged binary.
7. No audience observation: comprehension/surprise NOT_RUN.
   No in-browser rendering check beyond generation +
   machine-readable reports.
8. Other platforms (arm64/macOS/Windows): NOT_RUN (see
   `docs/DISTRIBUTION.md` platform state).

## Costs (measured walls on this host)

| Item | Wall |
|---|---|
| Release build (default, cold) | 1m13s |
| Full `cargo test --release --locked` | 2m58s |
| Bake default lane run (incl. test build) | 1m44s |
| sai094 academy tests | 20s |
| Spike build (cold, Bevy) | 4m37s; resolved runs ≤1.1s |
| Baseline package / verify | 2m22s / 1m05s |
| Physics package / verify | 2m45s / 1m48s |
| `g0` / lane default / parry / rapier / gpu-media | 2m42s / 9.5s / 1m32s / 1m56s / 34s |
| Puerto plan | 2.9s |

## Summary

Every row of the audit's cross-surface table now carries a
real command, exit code and measured number on the
integrated `0aaae66` tree. The only FAILs are the three
pre-declared items (`g0` fmt drift, shot-B package validate
on `time_mapping`, rollback fixture absence recorded as
NOT_RUN), each reproduced verbatim and none widened. No
engine code changed; `cargo test --release --locked` exits
0 on this tree. Nothing was published.
