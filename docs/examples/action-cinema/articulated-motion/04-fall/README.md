# 04 — Fall: one directed clip, baked once

**Surface: library-level** (SAI-075 clips + SAI-089 directed bake).
The fall is directed keyframe motion resolved once into an
immutable track, then read back by pure sampling. It is not a
physics simulation; the physics twin (SAI-090
`stylized_fall_spec`, behind the optional `rapier-backend`
feature) is named at the end and NOT_RUN in the default build.
Return to the [module overview](../README.md).

## Read the fixture first

[fall-clip.json](fall-clip.json) drives the step-01 rig for
1.2 s: bent stand (j1 = 90°, j2 = −90°), topple at 0.6 s, settled
at 1.2 s with the clip-owned root sunk so the fore capsule
(radius 0.09 m, from step 03) rests exactly on `y = 0`. Stylized
only: a two-segment chain folding to the floor, no injury
realism.

Predict: the fore origin ends about 0.91 m lower than it starts,
every stored sample keeps both segments at 1.000 m, and the
final ground clearance is 0 within the directed tolerance.

## Run it

```sh
export CARGO_TARGET_DIR=$PWD/target TMPDIR=$PWD/target/tmp
cargo test --release --locked --test sai094_academy step04 -- --nocapture
```

Expected: exit 0, `1 passed`, one measured line:

```text
sai094 step04 fall: samples=73 bake_vs_direct=0.000e0 max_seg_err=1.192e-7 fore_drop=0.9100 settled_clearance=0.000000
```

Reading the numbers: 73 stored samples (1.2 s at 1/60 s); the
bake matches direct clip+FK evaluation exactly at t = 0
(stored, not re-derived); the worst segment-length error over
all samples is 1.192e-7 m against a 1e-3 m lesson bound; the
settled clearance measures 0.000000 m. Directed bakes store
zero velocities by construction — FK reports none, and the
engine does not invent them.

## The physics route (NOT_RUN here)

With the optional feature, the engine's own stylized fall
resolves a kinematic held lean into a dynamic fall and settle
with a residual report (its recorded joint error max is
8.5e-6 m against a 1e-3 m bound). That build is feature-gated
and was not run for this lesson; run it yourself only if you
want it:

```sh
cargo test --release --locked --features rapier-backend stylized_fall -- --nocapture
```

Expected there: exit 0 with the transition test passing. Do not
quote physics numbers in the default build — label them NOT_RUN.

Next: [05 — Freeze/orbit](../05-freeze-orbit/README.md).
