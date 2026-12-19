# 03 — Contact: touch the ground, measure clearance

**Surface: library-level** (SAI-087 contact queries). A capsule
fitted to the posed fore segment is measured against the ground
plane `y = 0` at three root heights. Rig and pose fixtures:
[../01-fk/leg-arm-rig.json](../01-fk/leg-arm-rig.json) and
[../01-fk/poses.json](../01-fk/poses.json). Return to the
[module overview](../README.md).

## The setup

In the `fore_bent_90` pose the fore segment is vertical. A capsule
of radius 0.09 m is laid along it from FK output (no hand-placed
numbers), then the whole rig is lifted by a root placement:

- height 0.44 m → 0.35 m of air under the capsule;
- height 0.09 m → exactly touching (clearance 0);
- height 0.07 m → 0.02 m of penetration, reported as such.

Predict all three before running; the middle case is the one
people get wrong by forgetting the radius.

## Run it

```sh
export CARGO_TARGET_DIR=$PWD/target TMPDIR=$PWD/target/tmp
cargo test --release --locked --test sai094_academy step03 -- --nocapture
```

Expected: exit 0, `1 passed`, one measured line:

```text
sai094 step03 contact: airborne=0.350000 touching=0.000000 penetrating=-0.020000 (bound 1e-6)
```

Negative clearance means penetration, and only the third case
reports `penetrating: true`. Bounds here are exact arithmetic on
the placed capsule (asserted within 1e-6 m), not a solver
tolerance.

## Your turn

Explain why height 0.09 — not 0 — is "touching" for a 0.09 m
radius capsule, in one sentence you could say out loud on set.
Next: [04 — Fall](../04-fall/README.md).
