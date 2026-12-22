# Time-aware trails and atmosphere (SAI-172)

`src/effects.rs` binds a typed style to the SAI-169
evade-and-fall bake without touching it: a brass or cool
lighting preset, a world-space trail behind one hand
anchor, sparse seeded particles, and output-clock mist.
Running example:

```bash
cargo run --release --locked --example sai172_time_effects
cargo run --release --locked --example sai172_time_effects -- --images-dir /tmp/sai172-images
```

## Clocks

Each effect declares its clock once (`EffectKind::clock`).
Trail and particles run on the world clock: they emit and
move only when the world frame advances, so during the
48-output hold (local 36..84 reading world 36) the trail
adds no points after the arrival emission at local 36 and
the dust freezes with the pose. Mist runs on the output
(local) clock — camera atmosphere — and keeps advancing
through the hold. Lighting values are preset constants.

## Budgets before rendering

`EffectBudget` caps concurrent particles, retained trail
points, estimated plan memory and temporal samples.
`plan_effects` validates the binding against the budget
first; an over-budget binding rejects with
`effect_budget_exceeded` naming the permitted bound. Equal
particle seeds reproduce placements exactly; placements
are a pure function of `(seed, index, world_seconds)`.

## Style vs time invalidation

`EffectsBinding::disable` is a reversible clone edit: the
prior binding, bake and artifacts stay valid.
`invalidations(before, after, motion_before, motion_after)`
reports `style_changed` and `time_changed` separately. A
style-only edit recomputes `effects` + `composite` and
preserves the motion track; a time edit also recomputes
`motion-sampling`.

## Evidence honesty

Trail, particles and mist are translucent. Following
SAI-171, beat evidence (dodge face/hand, impact contact,
settle) keeps the original opaque observation and marks
the styled side `NotRun` with `transparency` unverified
and visual review required. Two native beat images
(dodge, impact) carry tracked hand-anchor markers painted
over the same pose track.

## Device route

The announced candidate is Hanabi. It is declared
(`device_route`), budgeted and **not run**: no GPU
dispatch executes in this crate, parity is `NOT_RUN`,
and the declared seek behaviour is replay (re-emit world
steps `0..world`), not random access. The authored CPU
route seeks analytically, so its seek equals its replay —
a CPU fact that never certifies GPU parity. A disabled
emitter budgets and dispatches zero on both sides.
