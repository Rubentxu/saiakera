# SAI-112 — Final certification from the distributed binary

Final certification run (SAI-112) on branch `agent/sai-112`, base
`68cec09`. Everything below was driven through the built binary
(`target/release/saiakera`, `cargo build --release --locked` with
`CARGO_TARGET_DIR=$PWD/target TMPDIR=$PWD/target/tmp`); no library
shortcuts were used for journey steps. MP4 artifacts stay in the
worktree under `target/sai112/` (not versioned); this document
records their paths, sizes and probe output. No director/human
acceptance is claimed anywhere: there is no director acceptance in
this run, and blind/audience claims are `NOT_RUN`.

## AC1 — Authoring → motion → render → evidence journey

### Capability reachability (`capabilities --json`, exit 0)

Declared articulation block (SAI-107): `pose_sources`
`["clip", "motion_track"]`, `scene_fields` `["rig", "clip",
"motion_track"]`, surfaces `cli: implemented`, `sdk: implemented`,
`render: implemented`, `mcp: partial`, plus three `not_run` reasons
(mcp resolves no modules Assembly; rapier-backend verdicts off by
default; lab motion diagnostics stay `not_run` from the CLI).

Observed in the default binary:

| Surface | Declared | Observed | Verdict |
|---|---|---|---|
| CLI | implemented | 39 commands dispatch; journey below driven end to end | PASS |
| SDK | implemented | library exercised by `cargo test --release --locked` (exit 0, see Verification) | PASS |
| Render | implemented | `modules --rehearsal` MP4s and `package` guide/keys produced | PASS |
| MCP | partial | `mcp.available: false`, `tools: []`; `doctor` reports `feature_enabled: false` (status pass, explained); `mcp --root .` exits 1 by design | PASS as declared (not_run) |

`doctor --json` exit 0, overall pass (ffmpeg/ffprobe found on PATH).
`version --json` exit 0: `saiakera 0.1.0`, build revision
`68cec091e286229e8f4a26adc0a750a0209d12a0`. `schema` exit 0.

### Articulated walk (clip-driven) through the binary

Fixture: `tests/fixtures/sai107/walk-scene.json` (rig + 1.2 s walk
clip at 30 fps) and `tests/fixtures/sai107/walk-rehearsal.json`
(same scene under `escena` with film/cameras/samples).

| Command | Exit | Artifact / notes |
|---|---|---|
| `inspect tests/fixtures/sai107/walk-scene.json` | 1 | `invalid_input`: a modules Assembly is not a planner Brief (see AC3) |
| `film tests/fixtures/sai107/walk-scene.json` | 1 | `invalid_scene`: not a Film document |
| `modules tests/fixtures/sai107/walk-scene.json --preview target/sai112/walk-preview.html` | 0 | resolved-scene JSON on stdout; preview HTML 8,4K |
| `modules tests/fixtures/sai107/walk-scene.json --rehearsal target/sai112/walk-rehearsal.mp4` | 1 | `--rehearsal` consumes a rehearsal document, not a bare scene |
| `modules tests/fixtures/sai107/walk-rehearsal.json --rehearsal target/sai112/walk-rehearsal.mp4` | 0 | MP4 62K (62,719 bytes) |
| `modules tests/fixtures/sai107/walk-scene.json --frame=0,9,18,27` | 0 each | per-frame resolved worlds + actor measurement |

Continuous body animation (binary `--frame` output, `world`
positions in metres; the thigh origin itself is the hip pivot, so
its descendants carry the swing):

| Part | frame 0 | frame 9 | frame 18 |
|---|---|---|---|
| `i-shin-l` | [-0.11, 0.580, 0.171] | [-0.11, 0.554, 0.061] | [-0.11, 0.572, -0.148] |
| `i-foot-l` | [-0.11, 0.117, 0.299] | [-0.11, 0.075, 0.033] | [-0.11, 0.176, -0.419] |
| `i-fore-r` | [0.24, 1.184, 0.116] | [0.24, 1.173, -0.051] | [0.24, 1.179, -0.096] |
| `i-head` | [0.0, 1.810, 0.017] | [0.0, 1.810, 0.0] | [0.0, 1.810, -0.017] |

Semantic subject measurement (same binary runs, actor union):
`measurement.subject = "walker"`, diagnostic `clear`, `passed:
true` on every sampled frame; `isolated_px` moves with the pose
(frame 0: 9671, frame 9: 10792), so the silhouette is measured from
the articulated union, not a rest box.

`ffprobe` on `target/sai112/walk-rehearsal.mp4` (exit 0):
`codec_name=h264 width=576 height=324 r_frame_rate=30/1
avg_frame_rate=30/1 nb_frames=72 duration=2.400000 size=62719`.

Stored-motion-track variant: **NOT_RUN via the binary**. No CLI
bake surface exists (`bake` does not appear in `src/main.rs`) and
`tests/fixtures/sai107/` ships no track-backed scene; producing
one needs the SDK `bake_directed`. SDK replay is covered by the
passing unit test `sai107_motion_track_replay_matches_clip_resolution`
(`src/modules.rs:5258`), which asserts track replay matches clip
resolution within 1e-4 m — recorded as SDK evidence, not a binary
journey step.

### Academy journey

`saiakera cinematic --academy target/sai112/academy` → exit 0 in
0.54 s, stdout verbatim:

```json
{"files":143,"validation":"not_run"}
```

Output directory: 4.9M on disk. The `validation: "not_run"` is
declared by the tool itself; no Academy validation is claimed.

### Bullet Time (existing articulated fixture, no new generator)

Fixtures searched: `tests/fixtures/` (only `sai107/walk-*`),
`examples/*.json`, and
`docs/examples/action-cinema/articulated-motion/05-freeze-orbit/`
(`bullet.json`, `bullet-film.json`, `bullet-wide.json`). The
freeze-orbit scene is runnable, so it is the Bullet Time
demonstration; the walk fixture above remains the single
articulated fixture covering resolution + animation + contact +
identity + evidence.

| Command | Exit | Evidence |
|---|---|---|
| `modules …/05-freeze-orbit/bullet.json --rehearsal target/sai112/bullet-rehearsal.mp4` | 0 | MP4 32K (31,898 bytes) |
| `frame …/bullet-film.json 59` | 0 | `world_frame 59`, shot B |
| `frame …/bullet-film.json 60` | 0 | `world_frame 60`, shot B |
| `frame …/bullet-film.json 95` | 0 | `world_frame 60`, shot B (pose held under rate-0 freeze) |
| `frame …/bullet-film.json 119` | 0 | `world_frame 83`, shot B (released) |
| `lab --director …/bullet-film.json target/sai112/bullet-director.html` | 0 | sheet 189K; shot B `world_interval [48, 84)`; `motion_diagnostics.notes = ["no_motion_producer_supplied"]`, samples empty |

`ffprobe` on `target/sai112/bullet-rehearsal.mp4` (exit 0):
`codec_name=h264 width=576 height=324 r_frame_rate=24/1
nb_read_frames=120 duration=5.000000 size=31898` — continuous
montage (120 frames) whose world reading freezes at world 60 for
montage 60–95 and releases to world 83 by montage 119: motion
continuity with an honest hold, proven by the frame probes.

### Puerto sanity spot-check (from the binary)

- `inspect examples/puerto.json` → exit **2** (`passed: false`,
  `end_cm 200`, first failure `[72, "occluded"]` by `pier`).
- `plan examples/puerto.json` → exit **0**, `status: proposed`,
  selected candidate `end_cm = 550` (550/600/650/700/800 pass;
  550 is the first passing candidate).

Both match the expected spot-check exactly.

### Epistemology chain per artifact

Declared → Resolved → Observed → Measured → Evaluated, kept
distinct; nothing below claims Approved/human acceptance.

- Walk scene: Declared (`walk-scene.json` rig+clip) → Resolved
  (`modules --preview` JSON: resolved camera, 12 unions) →
  Observed (preview HTML, rehearsal MP4) → Measured (`--frame`
  world positions, actor-union `measurement`, ffprobe) →
  Evaluated (`measurement.passed: true` per sampled frame;
  `inspect`/`film` rejections are contract verdicts, exit 1).
- Bullet film: Declared (`bullet-film.json` + shot-B
  `time_mapping`) → Resolved (`frame` placements, director sheet
  world interval) → Observed (rehearsal MP4, director HTML) →
  Measured (ffprobe 120 frames/5.000 s; world 59/60/60/83 probes)
  → Evaluated (director sheet generated exit 0; its
  `motion_diagnostics` honestly stay `not_run`).
- Packages: Declared (manifest interval + keyframes) → Resolved
  (generation placements) → Observed (guide MP4 + key JPGs on
  disk) → Measured (Blake3 rehash in `package --validate`) →
  Evaluated (`valid: true/false` + stable error codes).
- Academy: Declared (curriculum files) → Observed (143 files
  written) → Measured/Evaluated: `NOT_RUN` (declared by the tool).

## Package-B: `package --validate` on a `time_mapping` shot (fixed)

Reproduction on the pre-fix binary (base `68cec09`):

```sh
saiakera package docs/examples/action-cinema/articulated-motion/05-freeze-orbit/bullet-film.json B <pkg-b>
# exit 0
saiakera package --validate <pkg-b>
# exit 2, valid: false, integrity_valid: false
# keyframe_out_of_range: "Image critical (frame 84) does not match shot 48's interval [120, B)"
# keyframe_out_of_range: "Image last (frame 119) does not match shot 48's interval [120, B)"
```

Package A (identity shot) generated and validated exit 0 as
control. Root cause: generation is mapping-aware —
`keyframe_plan` (`src/package.rs:678`) resolves placements
through `Film::locate`, so the critical/last keys carry mapped
world frames (84↔60, 119↔83) — but the manifest interval did not
declare the shot's mapping, and the validator
(`run_validate`, `src/package.rs:1040`) demanded the legacy
identity equality `world_frame == world_origin + local_frame`.
Generation and validation therefore disagreed by construction.
The error text also printed its format arguments in the wrong
order ("shot 48's interval [120, B)").

Fix (minimal, inside `src/package.rs` only; `time_mapping`
itself untouched):

- `PackageInterval` gains an additive optional `time_mapping`
  field (`src/package.rs:180`, serde-defaulted, omitted when
  absent), declared by generation from the shot
  (`src/package.rs:925`).
- The validator recomputes each keyframe's expected world frame
  through the declared mapping (`sampled_at`,
  `src/package.rs:1162`) when present, and keeps the identity
  check otherwise; the swapped message arguments are corrected.
- Regression test `a_time_mapped_shot_package_validates_with_mapped_keyframes`
  (`src/package.rs:1320`): packages a freeze-mapped shot B,
  asserts the critical keyframe carries the frozen world frame
  and validates; a tampered world frame is still rejected with
  `keyframe_out_of_range`.

Post-fix binary evidence: fresh package B validates exit **0**
(`valid: true`, `integrity_valid: true`, `errors: []`); package A
still validates exit 0. A pre-fix package-B manifest (no declared
mapping) still validates exit 2 — correctly formatted now
("shot B's interval [48, 120)") — because a manifest-only
validator cannot recompute a mapping it was never given;
regenerate such packages. The manifest `world_end` remains the
legacy identity end (120, not the mapped 84); that declared
wrinkle is unchanged and out of scope here.

## Verification (code changed)

- `cargo test --release --locked` → exit **0** (572 library
  tests passed, 1 ignored; all integration suites passed).
- `cargo clippy --locked --all-targets -- -D warnings` → exit **0**.
- `rustfmt --edition 2024 src/package.rs` → exit 0.

## AC3 — Authoring experience, observed

Costs measured with `/usr/bin/time -f` / shell `time` (real
elapsed) on this worktree; steps without a timer are marked as
such.

| Step | Wall clock | Exit |
|---|---|---|
| `cargo build --release --locked` (cold) | 1m21s | 0 |
| `inspect examples/puerto.json` | 0.25s | 2 |
| `plan examples/puerto.json` | 3.06s | 0 |
| `modules walk-scene.json --preview …` | 0.09s | 0 |
| `modules walk-rehearsal.json --rehearsal …mp4` | 8.06s | 0 |
| `modules walk-scene.json --frame=N` ×4 | untimed (interactive, sub-second each) | 0 |
| `cinematic --academy DIR` | 0.54s | 0 |
| `modules bullet.json --rehearsal …mp4` | 1.79s | 0 |
| `frame bullet-film.json {59,60,95,119}` | untimed (interactive) | 0 |
| `lab --director bullet-film.json …html` | 0.38s | 0 |
| `package bullet-film.json A` / `B` | 6.05s / 5.91s (pre-fix), 5.80s (post-fix B) | 0 |
| `package --validate` (A / B post-fix) | untimed (interactive, <1s) | 0 / 0 |
| `cargo clippy --locked --all-targets -- -D warnings` | 48s | 0 |
| `cargo test --release --locked` (full) | 4m11s | 0 |

What an agent/user **could** do through the shipped surfaces:
author an articulated scene purely as JSON (rig + clip) and
render it without code; sample any frame's resolved pose and
actor measurement from the CLI; declare freeze/slow time read
without a second timeline and prove the hold with `frame`
probes; run Academy generation in one command; create and
validate packages end to end from the CLI alone.

What they **could not** do, or paid friction for:

- `inspect`/`film`/`plan` reject a modules Assembly scene
  (different contracts by design), and the errors name the
  expected fields but not the `modules` command that accepts
  the document — one probe each to learn the surface split.
- `modules SCENE --rehearsal DEST` reads as "render this scene"
  but consumes a rehearsal *document*; feeding it the bare
  scene costs one failed probe (exit 1).
- No CLI bakes clip → stored `motion_track` although
  `capabilities` declares it a pose source: that authoring step
  is SDK-only, so the binary journey cannot exercise track
  replay (NOT_RUN above).
- MCP is absent from the default binary (feature-gated);
  `capabilities` declares this honestly as `partial`.
- Pre-fix, the package validator rejected its own generator's
  `time_mapping` output (fixed here for newly generated
  packages); pre-fix package-B manifests remain unvalidatable
  and must be regenerated.
- Academy truthfully declares `validation: "not_run"` in its
  own output; there is no CLI path to upgrade that verdict.

## NOT_RUN list

- Stored-motion-track variant through the binary (no bake CLI,
  no track fixture; SDK replay proven by unit test instead).
- MCP tool execution (default binary built without `mcp`).
- Rapier-backend solver verdicts (feature off by default;
  directed clip FK / stored-track replay only, as declared).
- Lab motion diagnostics verdicts from the CLI (director sheet
  reports `no_motion_producer_supplied`; no producer supplied).
- Blind/audience protocol and any human/director approval
  (no real protocol run staged; none claimed).
- Validation of pre-fix package-B manifests (no declared
  mapping in those manifests; regenerate).
- Academy validation (declared `not_run` by the tool).

## Out-of-scope findings (observed, untouched)

- Manifest `world_end` is the legacy identity end (120), not
  the mapped end (84), for `time_mapping` shots — the known
  SAI-083/094 wrinkle; `frame` probes and the director sheet
  already read the mapped interval correctly.
- The Brief/Film vs modules-Assembly contract split and the
  `--rehearsal` flag's document-kind expectation (above) are
  argued as discoverability friction, not changed here.
