# 02 — IK: solve for a target, read the residual

**Surface: library-level** (SAI-086 bounded analytic IK). The
solver answers in joint angles plus an FK-measured residual;
unreachable targets are reported, never silently stretched.
Rig fixture: [../01-fk/leg-arm-rig.json](../01-fk/leg-arm-rig.json).
Return to the [module overview](../README.md).

## Read the fixture first

[ik-targets.json](ik-targets.json) declares two targets for the
two 1 m segments: `reached` at `(1,1,0)` and `unreachable` at
`(3,0,0)`, past full extension (maximum reach 2 m).

Predict: `(1,1,0)` needs j1 = 0°, j2 = +90° on the default branch;
`(3,0,0)` must report `TooFar` with a 1 m residual and both
segments still 1 m long.

## Run it

```sh
export CARGO_TARGET_DIR=$PWD/target TMPDIR=$PWD/target/tmp
cargo test --release --locked --test sai094_academy step02 -- --nocapture
```

Expected: exit 0, `1 passed`, one measured line:

```text
sai094 step02 ik: reached j1=-0.0000deg j2=90.0000deg residual=1.686e-7 fk_residual=1.686e-7 unreachable_residual=1.000000
```

Residual bounds: the reached target must measure at or below the
engine's `POSITION_TOLERANCE` of 1e-4 m — measured 1.686e-7 m,
both from the solver's own FK check and from a fresh FK
round-trip of the solved pose. The unreachable target reports
exactly the 1 m shortfall.

## Your turn

Add a third target inside reach, e.g. `(0.5, 0.5, 0)`, to a scratch
copy of the fixture and re-derive the angles by hand first
(equal segments: the elbow sits on the perpendicular bisector).
Next: [03 — Contact](../03-contact/README.md).
