# SAI-179 — Vector title card: evidence record

Base revision `d7e965d` (branch `feat/sai-179`, changes left
uncommitted in the worktree for supervisor integration).
Reference plate: `examples/orbita-vector.json` plus the
licensed fixture font `fixtures/fonts/LiberationSans-Regular.ttf`
(SIL OFL 1.1, text in `fixtures/fonts/OFL.txt`); text
"Órbita · 2 s", 48 frames at 24/1 fps, canvas 640x360.

## Preferred bridge check (AC5 inputs)

- `bevy_vello`: **NOT_RUN**. The crate (and the GPU `vello`
  crate) are absent from the local registry cache
  (`~/.cargo/registry/cache` holds `vello_cpu`/`vello_common`
  only); the delegation forbade forcing network resolution
  for uncached build dependencies, and the published
  `bevy_vello` line targets older Bevy releases than the
  spike's pinned Bevy 0.19, so the pairing is unverified.
- Shipped fallback (single justified implementation):
  `vello_cpu` 0.2.0 (CPU sibling of Vello) + `kurbo` 0.13.1 +
  `peniko` 0.6.1 + `skrifa` 0.44.0, all resolved `--offline`
  from the local cache (24.0 s scratch-crate probe before any
  product code). Licences: `Apache-2.0 OR MIT` (vello_cpu,
  kurbo, peniko), `MIT OR Apache-2.0` (skrifa) — verified in
  each crate manifest.
- Default build independence: `cargo tree --offline -e no-dev`
  without the feature contains **0** vello/kurbo/peniko/skrifa
  packages; with `--features vector-render` the resolved tree
  is exactly the four above (+ `vello_common` 0.2.0).
- Declared device: `vello-cpu` / `cpu-rasterizer` (honest CPU
  surface, deterministic settings: baseline SIMD level, f32
  pipeline, single thread). A GPU adapter receipt is
  **NOT_RUN** — no GPU bridge was resolved in this environment.

## First check (F0/F23/F47, both directions)

`cargo run --offline --release --example vector_orbita`:

- 1x digests (Blake3 of premultiplied RGBA):
  F0 `a6be8965…ffff`, F23 `ce325130…a025`, F47 `428e25be…17a9`;
  reverse-order seeks reproduce each digest byte-identically.
- 2x (1280x720) digests: F0 `c15ebbf8…b400d`,
  F23 `16a44ad7…cc7e86a`, F47 `a31ffc43…e10af`.
- 48 frames render in 128.7 ms (2.7 ms/frame, this host).
- Anchor: projected ellipse centre (320, 170); stroke-core
  bbox centre measured (320.5, 170.0) continuous at 1x
  (error 0.5 output px); the ≤1.0 px bound is asserted at 1x
  and 2x in `tests/sai179_vector.rs`.

## Gates executed (existing selector)

| Command | Result | Duration | Evidence |
|---|---|---|---|
| `./scripts/gates.sh lane vector` | PASS | 93.58 s cold | 4 `vector::` unit tests selected; all 4 deps AVAILABLE offline |
| `./scripts/gates.sh g1 sai179` | PASS | 217.21 s | 6 integration tests selected and executed |
| `./scripts/gates.sh lane sdk` | PASS | 81.60 s | contract check vs live binary (regenerated `generated.ts`, limits vocabulary) + 21 node tests pass |
| `./scripts/gates.sh lane mcp` | PASS | 141.12 s | MCP stdio surface incl. discover over the same schema map |
| `./scripts/gates.sh lane default` (reuse off) | PASS | 25.06 s | executed, not reused |
| `./scripts/gates.sh g2` | PASS | 122.28 s warm | full release suite + Puerto/F72 regression |
| `cargo clippy --offline --lib --features vector-render --tests` | PASS on touched code | — | only warning is pre-existing `src/main.rs:3828` (`useless_format`, untouched file, base code under rustc 1.99 clippy) |
| `cargo check --offline --lib` (default features) | PASS | — | portable planner compiles with no graphical dependency |

Live-binary descriptor check (release binary):
`schema` publishes `vector_recipe`, `vector_reuse_report`,
`vector_cost_estimate`; `capabilities --json` limits carry
`vector_schema=saiakera.vector.v1`, `vector_max_frames=100000`,
`device_unavailable_code=device_unavailable`, etc.

## Per-criterion verdicts

- AC1 (compose + portable exposure): PASS — test
  `sai179_plan_composes_transforms_bounds_baselines_clock_and_cost`
  (composed parent transform restated independently, 2 clips,
  baseline y=308 centred at x=320, tracking = 11×6 px over
  summed advances, exact clock fractions, exact cost fields).
- AC2 (48-frame offscreen render + probes): PASS on the
  declared CPU device (receipt per frame asserted); GPU
  device NOT_RUN (see bridge note). Anchor ≤1 px at 1x/2x,
  clipping pixel, draw-order crossing, per-glyph coverage,
  alpha-edge count (background-less variant), seek stability
  — all asserted in
  `sai179_render_48_frames_anchor_clipping_order_glyphs_and_alpha`.
- AC3 (interpolation + rejections): PASS — hand-checked
  midpoint; `incompatible_topology` at `layers[1].morph.to`,
  `cyclic_group` at `groups[0].children[2]`,
  `subdivision_limit_exceeded` at `layers[1].path`,
  `missing_font` at `layers[3].font_id` with device
  allocations unchanged, `missing_glyph` at `layers[3].text`;
  previous version replans byte-identically.
- AC4 (caption window [12,16) reuse): PASS — affected
  frames `[12,13,14,15]`, 4 affected outputs, reused layers
  `[bg, orbit-path, orbit-ring]`, `new_world_simulation_steps=0`,
  glyph sets (added `3`, reused all 10 base glyphs); render
  cache counters 11 hits / 1 miss on the variant frame;
  `UnavailableDevice` double yields `device_unavailable` at
  `device`; stub-measurer plan proves the portable path.
- AC5 (resolution/licences/receipt; fallback): PASS for the
  fallback record above; `bevy_vello` itself NOT_RUN.
- DoD1 (typed consumer + negative controls, recorded):
  PASS — integration suite is the clean consumer; every
  rejection above is its negative control; revision,
  commands, durations and counters recorded here and in gate
  logs. PASS/FAIL/NOT_RUN separated per criterion.
- DoD2 (shared descriptor + bounded result): PASS locally —
  `vector_recipe`/`vector_reuse_report`/`vector_cost_estimate`
  in `discovery::schema_values()` (the one map CLI `schema`
  and MCP discover both publish; `src/mcp.rs` discover path
  read-rerun), limits vocabulary added, bounded result types
  capped by the recipe budgets, SDK contract regenerated and
  lane sdk green against the live binary. Code Mode
  signature projection: **NOT_RUN** — no Code Mode surface
  exists in this repo (no matches under `src/`, `docs/`,
  `sdk/typescript/src/`, `scripts/`); transport-disabled
  absence is by the same map (capabilities has no vector
  tool; local library use verified), never counted as a live
  integration pass.
- DoD3 (English contracts + selector + portable paths):
  PASS — new docs/comments/schemas in English, reference
  plate + example updated, focused regression routed through
  the existing selector (`g1 sai179`, new `lane vector`
  mirroring `lane parry`); unaffected portable paths green
  via `lane default` + `g2`.

## Known pre-existing drift (not this change)

- `cargo fmt` under rustc 1.99 also reformats
  `src/cinematic_project.rs` on the base commit; reverted,
  untouched by SAI-179.
- Clippy warns `useless_format` at `src/main.rs:3828` on the
  base commit; untouched file.
