# Articulated motion (SAI-094 extension module)

An additive extension beside the nine-lesson course: one progressive
path from rig forward kinematics to a held-pose freeze/orbit shot,
plus the same motion seen from two cameras and a non-humanoid
mechanism rig proving the infrastructure is generic. Every original
course fixture is preserved byte-for-byte except the appended
pointer at the end of the course index
([../README.md](../README.md)); proof with SHA-256 before/after
values lives in [original-hashes-sai094.txt](original-hashes-sai094.txt)
and the measured evidence in
[certification-sai094.md](certification-sai094.md).

This module is deliberately **not** a tenth entry in `course.json`:
the certified export test locks that manifest at nine lessons, and
changing the manifest is outside this task's write scope. The steps
below are the lesson sequence; start at step 01 and keep going.

## What is real, what is library-only (read first)

| Surface | Route | Label |
|---|---|---|
| Freeze/orbit film, renders, `frame` probes, `package`, `lab --director` | CLI (`modules`, `frame`, `package`, `lab`) | CLI-real: step 05 commands run from the binary alone |
| Rig FK + joint limits (SAI-085), analytic IK (SAI-086), contact queries (SAI-087), directed clip + bake (SAI-075/089) | committed Rust test `tests/sai094_academy.rs` over the JSON fixtures in steps 01–04, 06–07 | Library-level: there is no CLI Film↔MotionTrack binding today, so no CLI verdict is claimed for these steps |
| Physics fall transition (SAI-090 `stylized_fall_spec`) | behind the optional `rapier-backend` feature | NOT_RUN in the default build; step 04 names the exact command and does not claim its numbers |

Determinism, declared exactly as the engine declares it:
same-platform evaluation is bit-identical; cross-platform physics
tolerance is 1e-3 m and directed tolerance 1e-4 m. Cross-platform
bit-identity is never claimed. Everything here is stylized boxes
and capsules; no injury realism and no audience-comprehension claim
(no audience was observed).

## The progression

1. [01 — FK: pose a rig, measure segments](01-fk/README.md) — library
2. [02 — IK: solve for a target, read the residual](02-ik/README.md) — library
3. [03 — Contact: touch the ground, measure clearance](03-contact/README.md) — library
4. [04 — Fall: one directed clip, baked once](04-fall/README.md) — library
5. [05 — Freeze/orbit: hold the pose, move the camera](05-freeze-orbit/README.md) — CLI-real
6. [06 — One motion, two cameras](06-multi-camera/README.md) — library + CLI artifacts from step 05
7. [07 — Generic rig: a crane piston, no humanoid](07-mechanism-rig/README.md) — library

All commands run from the repository root. The binary is `saiakera`
on PATH, or `./target/release/saiakera` after
`cargo build --release --locked`. Every output destination must be
new: the engine refuses to overwrite, so pick a fresh name or
delete your own earlier check files first. Library steps run with
the gates-style environment used by the certification:
`CARGO_TARGET_DIR=$PWD/target TMPDIR=$PWD/target/tmp`.
