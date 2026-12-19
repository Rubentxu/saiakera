# 01 — FK: pose a rig, measure segments

**Surface: library-level** (SAI-085 rig). No CLI command evaluates a
rig pose today; this step runs through the committed test over two
JSON fixtures you can edit. Return to the
[module overview](../README.md).

## Read the fixtures first

- [leg-arm-rig.json](leg-arm-rig.json): three bones
  (`root → upper → fore`), two revolute joints about Z (`j1`, `j2`)
  limited to ±170°. The fore bone rests 1 m along +X from the upper
  bone; the effector point used below is `(1,0,0)` in the fore
  frame, one more metre out.
- [poses.json](poses.json): `rest`, `fore_bent_90` (j2 = 90°), and
  `over_limit` (j2 = 3.0 rad, beyond the limit on purpose).

Predict before running: rest effector `(2,0,0)`; bent effector
`(1,1,0)`; over-limit must clamp to 170°, not stretch.

## Run it

```sh
export CARGO_TARGET_DIR=$PWD/target TMPDIR=$PWD/target/tmp
cargo test --release --locked --test sai094_academy step01 -- --nocapture
```

Expected: exit 0, `1 passed`, and one measured line like:

```text
sai094 step01 fk: rest_eff=Vec3(2.0, 0.0, 0.0) bent_eff=Vec3(0.9999999, 1.0000001, 0.0) seg_err=1.192e-7 clamped_eff=Vec3(0.015192151, 0.1736483, 0.0)
```

What it proves, in numbers: the bent segment keeps its 1 m length
(error 1.192e-7 m, inside the engine's 1e-5 m segment tolerance),
and the over-limit pose lands at the 170° clamp point
`(0.01519, 0.17365, 0)` — limits clamp at evaluation, they never
stretch a segment.

## Your turn

Change `fore_bent_90` to j2 = 45° (`0.78539816` rad), rerun, and
check the effector against `(1+cos45°, sin45°, 0)` before reading
the output. Then restore the fixture. Next:
[02 — IK](../02-ik/README.md).
