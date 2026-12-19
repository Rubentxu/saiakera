# Certification — Articulated-motion lessons (SAI-094)

Real execution evidence for the articulated-motion extension
module. This document records commands, exit codes and measured
numbers only. It certifies no human perception, no photorealism,
and no published release.

| Field | Value |
|---|---|
| Base revision | `c6c3a236fd0d1b8d0a067cb0907c27d4f09f7075` (`origin/main`) |
| Binary | `saiakera 0.1.0`, build revision `c6c3a23…` (`capabilities --json`) |
| Environment | Gates-style: `CARGO_TARGET_DIR=$PWD/target TMPDIR=$PWD/target/tmp` on every cargo run; documented CLI commands rerun under `env -i` clean shell (see Gates) |
| Tools | `ffmpeg`/`ffprobe` on PATH (`doctor` checks) |
| Engine code changed | Only `src/academy.rs` allowlist appends (32 new `include_bytes!` entries, no logic change) plus the new test file `tests/sai094_academy.rs`. No other engine code, no `spike/**`, no `Cargo.toml`/lock |

## Preservation of originals

SHA-256 of all 110 baseline course files was recorded on the
pristine tree at `c6c3a23` before any edit and recomputed on the
final tree: [original-hashes-sai094.txt](original-hashes-sai094.txt).

- 109 files: `SAME` (byte-identical).
- 1 file: `APPENDED` — the course index `README.md` gained one
  append-only pointer section (SAI-083 pattern; no baseline line
  altered).

Final course tree: 142 files (110 baseline + 32 new). The new
module is **not** added to `course.json`'s `lessons` array: the
SAI-065 export test locks that manifest at nine lessons, so the
module stands as an extension tree beside the course (declared
in the [module overview](README.md)).

## Step evidence (measured numbers)

Library steps run via `cargo test --release --locked --test
sai094_academy <step> -- --nocapture`, exit 0 each, from the
committed JSON fixtures. Bounds are the engine's own tolerances
where they exist; every measured value carries margin over its
bound on this platform.

| Step | Surface | Measured (printed by the test) | Bound |
|---|---|---|---|
| 01 FK | library (SAI-085) | rest effector `(2,0,0)`; bent `(1,1,0)`; segment err 1.192e-7 m; over-limit (3.0 rad) clamped to 170° → `(0.01519, 0.17365, 0)` | segment ≤ 1e-5 m (`LENGTH_TOLERANCE`) |
| 02 IK | library (SAI-086) | reached: j1 = 0°, j2 = 90°, residual 1.686e-7 m, FK round-trip residual 1.686e-7 m; unreachable `(3,0,0)`: `TooFar`, residual 1.000000 m, no stretch | reached residual ≤ 1e-4 m (`POSITION_TOLERANCE`) |
| 03 Contact | library (SAI-087) | capsule (r = 0.09 m) clearances: airborne 0.35 m, touching 0.0 m, penetrating −0.02 m (`penetrating: true`) | asserted within 1e-6 m |
| 04 Fall | library (SAI-075+089) | directed bake: 73 samples; bake-vs-direct 0.0; max segment err 1.192e-7 m over all samples; fore drop 0.91 m; settled clearance 0.000000 m | segment/settled ≤ 1e-3 m (directed cross-platform tolerance 1e-4 m declared in header) |
| 05 Freeze (library half) | library (SAI-089 mapped replay) | rate-0 freeze: locals 0–9 all return stored sample 30 bodies verbatim | exact equality (pure read) |
| 06 Multi-camera | library | same sample under identity vs 40°-yaw cameras: max inter-body distance delta 1.192e-7 m at viewpoint move 3.0176 m; re-reads identical in any order | delta ≤ 1e-5 m |
| 07 Mechanism | library (SAI-085 prismatic) | crane piston: rest `(2,0,0)`, +0.25 m → `(2.25,0,0)`, 9 m request clamps to `(2.4,0,0)`; folded tip `(1.7, 0.7, 0)`, chain 0.9 m (= 0.5 + 0.4 travel), boom segment err ≤ 1e-5 m | exact extension, clamped travel |

## Step 05 sequence — renders (ffprobe, `-count_frames`)

Original choreography (authored for this module): shot A runs
in and launches; shot B plays 12 frames, freezes world 60 for
36 montage frames under an orbital camera, then releases into
the fall/settle (world 84). Stylized boxes only.

| Artifact | Bytes | Codec | Size | fps | Frames | Duration |
|---|---|---|---|---|---|---|
| `05-freeze-orbit/bullet.mp4` | 31,898 | h264 | 576×324 | 24/1 | 120 | 5.000 s |
| `05-freeze-orbit/bullet-wide.mp4` | 30,538 | h264 | 576×324 | 24/1 | 120 | 5.000 s |
| `05-freeze-orbit/package-a/guide.mp4` | 645,222 | h264 | 576×324 | 24/1 | 120 | 5.000 s |

Frame-mapping proof (`frame` on
`05-freeze-orbit/bullet-film.json`, exit 0 each): montage
47→world 47, 59→59, 60→60, **95→60 (frozen)**, 96→60 (release
beat), 119→83. Rehearsal manifest: shot B `modo: orbital`,
48+72 = 120 frames, no warnings, A→B cut `preserved` /
`certified: true`. Known summary wrinkle (SAI-083 pilot,
re-confirmed): manifest shot-B `world_end` reports the legacy
identity end (120), not the mapped end (84); `frame` probes
and the Director sheet are mapping-aware.

Camera continuity numbers (computed from the committed
fixture geometry, anchor `[0.73, 1.08, 0]` — within 0.0033 m
of the exact frozen subject point `(0.7333, 1.0833, 0)`):

| Quantity | Value |
|---|---|
| Start / end eye | `(5.23, 2.28, 7.5)` / `(−3.77, 2.68, 7.5)` |
| Radius from anchor | 8.8284 m → 8.8916 m (Δ 0.0632 m) |
| Azimuth span | +30.96° → −30.96° (61.93°) |
| Elevation span | 7.81° → 10.37° (2.55°) |
| Arc vs chord midpoint separation | 1.2487 m (same endpoints, different path) |

## Package and Director (step 05/06)

- **Package A:** `package bullet-film.json A package-a` exit 0;
  `package --validate package-a` exit 0: `valid: true`,
  `integrity_valid: true` (output committed as
  `evidence/package-validate-a.json`; manifest
  `saiakera.package.v1`, status `ensayo`, freshness
  `unverified` — no expected revision given).
- **Package B gap (observed, not a pass):** `package …
  bullet-film.json B …` exit 0 and its keyframes are
  mapping-aware (frame 84 ↔ world 60), but
  `package --validate` exits 2 with `keyframe_out_of_range`
  ("Image critical (frame 84) does not match shot 48's
  interval"). The validator's interval check is not
  mapping-aware for `time_mapping` shots. No shot-B package is
  committed as validated; the lesson teaches the gap verbatim.
- **Director:** `lab --director bullet-film.json
  evidence/director.html` exit 0 (HTML 192,772 B, JSON
  155,433 B committed). Shot B reports the mapped world
  interval 48–84 correctly. `motion_diagnostics` honestly
  stays `not_run` (`no_motion_producer_supplied`,
  `joint_limit_status: not_run`): the CLI director has no
  motion producer (SAI-092 library seam), and no joint/contact
  verdict is claimed from the sheet. Declared subjects: none
  declared in this film (`no_rules_declared_subjects_not_assessed`).
- **Multi-camera CLI half (step 06):** `bullet-wide.json`
  differs from `bullet.json` only in `cameras` (scene, film,
  samples machine-checked equal); both renders exit 0, same
  120-frame/5.000 s facts, different bytes (SHA-256 in the
  commit). There is no CLI Film↔MotionTrack binding, so the
  CLI half proves one *film* from two camera rigs and the
  library half proves one *track* under two cameras — labelled
  as such in the lessons, never conflated.

## Gates

- `cargo test --release --locked` (full suite, gates env):
  exit 0 on this tree, including `tests/sai065_academy.rs`
  clean-export test with the 32 appended allowlist entries and
  the new `tests/sai094_academy.rs` (7 tests).
- Allowlist reconciliation: 111 baseline entries + 32 new =
  **143 embedded files** = 142 on-disk course files + 1 manual
  (`docs/MANUAL.es.md`), exactly the `count == disk + 1`
  invariant the export test asserts; every new relative
  markdown link resolves inside the export (same test).
- `cargo clippy --release --locked --all-targets -- -D warnings`:
  exit 0 (see commit-run evidence; pre-existing owner drift
  elsewhere, if any, is untouched).
- Format: `src/academy.rs` additions and the new test file are
  `rustfmt`-clean; no other files were reformatted.
- Clean-shell rerun (`env -i`, binary on PATH, fresh
  destinations): every documented step-05/06 CLI command
  reproduces from the guides alone with the exit codes and
  frame numbers above (library steps rerun via the documented
  `cargo test` commands).

## Per-AC verdicts

| AC | Verdict | Evidence |
|---|---|---|
| 1. Prior fixtures retained; FK→IK→contact→fall→freeze/orbit progression runnable from docs alone | PASS | Hash proof (109 SAME, 1 APPENDED index pointer); steps 01–05 each with exact commands, expected exit codes and measured numbers in the table above; library-vs-CLI labels per step |
| 2. Original stylized bullet-time-inspired sequence: held pose, smooth camera move, final fall; MP4 + continuity numbers | PASS | bullet.mp4 ffprobe (576×324, 24 fps, 120 frames, 5.000 s); frame probes 95→world 60 frozen; orbital radius/azimuth/elevation and arc-vs-chord numbers; cut `preserved`/`certified` |
| 3. One baked/resolved motion from ≥2 cameras; generic-rig mechanism fixture; MP4s, validated manifests, Director sheets, novice instructions | PASS with one declared surface gap | Step-06 library two-camera numbers + bullet/bullet-wide CLI pair; step-07 crane-piston mechanism numbers; package A `--validate` PASS; shot-B package validate gap declared verbatim (exit 2, not a pass); Director sheet with honest `not_run` motion diagnostics |

## NOT_RUN / gap list (complete)

1. CLI Film↔MotionTrack binding does not exist (SAI-092/093
   findings): bake/IK/contact/transition steps are
   library-level via `tests/sai094_academy.rs`, labelled so in
   every lesson. No CLI verdict is claimed for them.
2. Physics fall transition (SAI-090 `stylized_fall_spec`) is
   behind `rapier-backend`; the directed fall (step 04) runs
   in the default build instead. Feature build NOT_RUN here.
3. `package --validate` rejects keyframes of `time_mapping`
   shots (`keyframe_out_of_range`, exit 2) although package
   generation is mapping-aware. Engine gap; shot A package is
   the validated deliverable.
4. Director `motion_diagnostics` stay `not_run` from the CLI
   (no motion producer supplied); joint/contact evidence for
   the academy comes from the library tests, not the sheet.
5. Rehearsal manifest shot-B `world_end` is not mapping-aware
   (legacy identity end); `frame` and Director are correct.
6. Module is not a `course.json` lesson (manifest locked at 9
   by the SAI-065 test; manifest edit outside write scope).
7. No audience observation: comprehension/surprise NOT_RUN.
   No in-browser rendering check of the Director HTML beyond
   generation + JSON inspection.
8. Bevy/GPU spike parity (SAI-091) is reference-only here; all
   academy artifacts are CPU/CLI-produced. Feature builds
   (`mcp`, `glb-interop`, `parry-backend`, `rapier-backend`)
   NOT_RUN.
