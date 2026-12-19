# 06 — One motion, two cameras

**Surfaces: library-level + CLI artifacts.** The same resolved
motion is measured from two viewpoints twice: once inside the
bake (library test), once as two CLI renders whose scene, film
and samples are identical and whose cameras differ (step 05
artifacts). Return to the [module overview](../README.md).

## Library: one stored sample, two rigid cameras

The step-04 fall is baked once. Sample 36 (mid-fall) is placed
under camera A (identity) and camera B (40° yaw plus translation
`(1.5, 0.4, −2.0)`). A rigid camera move must preserve every
inter-body distance while actually moving the viewpoint;
sampling is pure reading, so re-reading sample 36 after touching
samples 5 and 70 returns identical stored values.

```sh
export CARGO_TARGET_DIR=$PWD/target TMPDIR=$PWD/target/tmp
cargo test --release --locked --test sai094_academy step06 -- --nocapture
```

Expected: exit 0, `1 passed`, one measured line:

```text
sai094 step06 multi-camera: max_cross_camera_distance_delta=1.192e-7 max_viewpoint_move=3.0176
```

Distance delta 1.192e-7 m (bound 1e-5 m) at a viewpoint move of
3.0176 m: the data did not change, only where it is seen from.

## CLI: the same sequence from a second camera rig

[../05-freeze-orbit/bullet-wide.json](../05-freeze-orbit/bullet-wide.json)
is [../05-freeze-orbit/bullet.json](../05-freeze-orbit/bullet.json)
with only the cameras changed (wide fixed A; travelling B —
scene, film, samples byte-equal, machine-checked in the
certification). Render it to a **new** destination:

```sh
saiakera modules docs/examples/action-cinema/articulated-motion/05-freeze-orbit/bullet-wide.json --rehearsal bullet-wide-check.mp4
ffprobe -v error -select_streams v:0 -count_frames -show_entries stream=width,height,r_frame_rate,nb_read_frames -show_entries format=duration bullet-wide-check.mp4
```

Expected: exit 0; ffprobe 576×324, 24/1 fps, 120 frames,
5.000 s — same duration and frame mapping as
[../05-freeze-orbit/bullet.mp4](../05-freeze-orbit/bullet.mp4),
different pixels (committed
[../05-freeze-orbit/bullet-wide.mp4](../05-freeze-orbit/bullet-wide.mp4),
ffprobe table in the
[certification](../certification-sai094.md)). The shared
`frame` probes on
[../05-freeze-orbit/bullet-film.json](../05-freeze-orbit/bullet-film.json)
give identical world numbers for both renders, because the film
— not the camera — owns the mapping.

Honest limit: there is still no CLI path that renders a baked
`MotionTrack` directly. The CLI half proves one *film* from two
camera rigs; the library half proves one *track* under two
cameras. Neither is dressed up as the other.

Next: [07 — Generic rig](../07-mechanism-rig/README.md).
