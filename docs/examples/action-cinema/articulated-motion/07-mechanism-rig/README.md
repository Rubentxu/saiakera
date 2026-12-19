# 07 — Generic rig: a crane piston, no humanoid

**Surface: library-level** (SAI-085 rig, prismatic fixture joint).
If the rig layer only worked for limbs, this step would fail:
here the same bones/joints/FK drive a crane-style mechanism —
base → boom → stick → piston — whose last joint slides
(prismatic, declared fixture-only in the engine: character rigs
use revolute/spherical joints). Return to the
[module overview](../README.md).

## Read the fixture first

[mechanism-rig.json](mechanism-rig.json): boom rest 0.8 m,
stick rest 0.7 m, piston rest 0.5 m, piston travel limited to
0…0.4 m along the stick's +X axis.

Predict: rest piston tip at `(2.0, 0, 0)`; a 0.25 m displacement
puts it at `(2.25, 0, 0)`; 9 m of requested travel clamps to
0.4 m; folded (boom +90°, stick −90°) with full travel, the tip
lands at `(1.7, 0.7, 0)`.

## Run it

```sh
export CARGO_TARGET_DIR=$PWD/target TMPDIR=$PWD/target/tmp
cargo test --release --locked --test sai094_academy step07 -- --nocapture
```

Expected: exit 0, `1 passed`, one measured line:

```text
sai094 step07 mechanism: rest_piston=Vec3(2.0, 0.0, 0.0) extended=Vec3(2.25, 0.0, 0.0) clamped=Vec3(2.4, 0.0, 0.0) folded_piston=Vec3(1.7000002, 0.70000005, 0.0) extension=0.900000
```

The prismatic joint is the one deliberate exception to segment
preservation: chain length becomes 0.5 + displacement (0.9 m at
full travel), while the revolute boom segment stays 0.7 m
within the 1e-5 m length tolerance. Same validation, same FK,
same clamping — different machine. A jaw, a suspension arm or
any other declared chain reuses this exact path; nothing in
steps 01–06 was humanoid-specific either.

## Close the loop

You can now say, with numbers: pose by angles (01), solve for a
target (02), touch a ground plane (03), bake a fall (04), hold
the pose while the camera orbits (05), reuse one motion from
two cameras (06), and drive a non-humanoid mechanism (07).
Evidence for every number above:
[certification-sai094.md](../certification-sai094.md).
