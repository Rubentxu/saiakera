# 05 — Freeze/orbit: hold the pose, move the camera

**Surface: CLI-real** (SAI-076 time mapping + orbital camera).
Everything on this page runs from the binary alone. The library
half (the same freeze read back from a baked track) is one test
at the end. Return to the [module overview](../README.md).

## The original sequence

Your own choreography, shot in stylized boxes
([bullet.json](bullet.json), film in
[bullet-film.json](bullet-film.json)):

- **Shot A (montage 0–47):** the leaper runs in from x = −3 and
  launches; by world 48 it is at the leap apex area, rising.
- **Shot B (montage 48–119):** three mapped beats. Local 0–11
  play at rate 1 (world 48→59); local 12–47 freeze at world 60
  (rate 0, `hold`) while the orbital camera sweeps 61.93° around
  the held pose; local 48–71 release at rate 1 (world 60→83) and
  the figure completes its fall and settles by world 84.
- Camera B is `orbital` about the frozen subject position
  (anchor `[0.73, 1.08, 0]`, within 0.0033 m of the exact
  world-60 trajectory point `(0.7333, 1.0833, 0)`). Start/end
  radii from the anchor: 8.8284 m → 8.8916 m (Δ 0.0632 m);
  azimuth +30.96° → −30.96°; elevation 7.81° → 10.37°. Against
  a straight travelling chord between the same endpoints, the
  arc midpoint sits 1.2487 m away from the chord midpoint —
  same endpoints, measurably different path.

## Render and probe it

```sh
saiakera modules docs/examples/action-cinema/articulated-motion/05-freeze-orbit/bullet.json --rehearsal bullet-check.mp4
saiakera frame docs/examples/action-cinema/articulated-motion/05-freeze-orbit/bullet-film.json 59
saiakera frame docs/examples/action-cinema/articulated-motion/05-freeze-orbit/bullet-film.json 60
saiakera frame docs/examples/action-cinema/articulated-motion/05-freeze-orbit/bullet-film.json 95
saiakera frame docs/examples/action-cinema/articulated-motion/05-freeze-orbit/bullet-film.json 119
ffprobe -v error -select_streams v:0 -count_frames -show_entries stream=width,height,r_frame_rate,nb_read_frames -show_entries format=duration bullet-check.mp4
```

Expected: `modules` exit 0 (it also writes
`bullet-check.manifest.json`; shot B reports `modo: orbital`,
the A→B cut verdict `preserved`). Frame probes exit 0 with
`world_frame` 59, 60, 60, 83 — montage 95 still reads world 60:
the pose is held while the camera moves. ffprobe: 576×324,
24/1 fps, 120 frames, 5.000 s, matching the committed
[bullet.mp4](bullet.mp4) and [bullet.manifest.json](bullet.manifest.json).
The manifest's shot-B `world_end` is the mapped end (84,
exclusive: one past the last sampled world frame, 83), and
every attributed frame follows the source mapping — the
`sai138_freeze_orbit_clock` test compares all 120 frames
against it. `frame` probes and the Director sheet apply the
same mapping.

## Package it

```sh
saiakera package docs/examples/action-cinema/articulated-motion/05-freeze-orbit/bullet-film.json A package-a-check
saiakera package --validate package-a-check
saiakera package docs/examples/action-cinema/articulated-motion/05-freeze-orbit/bullet-film.json B package-b-check
saiakera package --validate package-b-check
```

Expected: package A exit 0 and validate exit 0 with
`valid: true`, `integrity_valid: true` (the committed copy is
[package-a](package-a/package.json), validate output in
[evidence/package-validate-a.json](evidence/package-validate-a.json)).
Package B **generates and validates** (both exit 0; its
keyframes are mapping-aware: frame 84 ↔ world 60). Since
SAI-112 the manifest interval declares the shot's
`time_mapping` and the validator recomputes keyframe world
frames through it, instead of demanding the identity shift.
A shot-B package written before that declaration existed
carries no declared mapping and still validates exit 2 with
`keyframe_out_of_range` — regenerate it; see
`docs/certification-sai112.md` in the repository (plain path
reference: the exported course must stay self-contained).

## Director sheet

```sh
saiakera lab --director docs/examples/action-cinema/articulated-motion/05-freeze-orbit/bullet-film.json director-check.html
```

Expected: exit 0, JSON report on stdout, sheet written (the
committed copy is [evidence/director.html](evidence/director.html)
with [evidence/director.json](evidence/director.json)). The
sheet reports shot B's mapped world interval 48–84 correctly,
and its `motion_diagnostics` honestly stay `not_run` with note
`no_motion_producer_supplied`: the CLI director has no motion
producer, so no joint/contact verdict is claimed from it.

## Library half of the same idea

```sh
export CARGO_TARGET_DIR=$PWD/target TMPDIR=$PWD/target/tmp
cargo test --release --locked --test sai094_academy step05 -- --nocapture
```

Expected: exit 0. A rate-0 freeze mapping over the step-04
baked track returns stored sample 30 verbatim for every frozen
local frame — pure reading, no re-simulation. The test also
checks the committed manifests (120 frames, shot B `orbital`)
and MP4 container headers without needing ffmpeg.

Next: [06 — One motion, two cameras](../06-multi-camera/README.md).
