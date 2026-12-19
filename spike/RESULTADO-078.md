# SAI-078 — Cinematic look and procedural atmosphere

**Verdict: the cinematic look layer exists as bounded typed
catalog data consumed by the promoted Bevy adapter, strictly
separate from measurement.** Material and lighting presets
(`standard/materials/**`, `standard/lighting/**`) resolve
deterministically in `spike/src/look.rs` (SAI-071 catalog
discipline: exact ids, duplicate-safe registration, seeded
fingerprints). The GPU adapter applies them through
`StandardMaterial`, `DirectionalLight`/`AmbientLight` and
`DistanceFog` — no custom look shader (the only WGSL in the
spike remains the pre-existing SAI-025 ID/depth probe).
Procedural waves, fog and key-light sweep are pure functions
of an explicit `(seed, time_s)`. Unsupported requests
(transparency, textures, custom shaders, unknown fields,
out-of-bounds values) reject explicitly and are never
silently dropped. The CPU path is untouched: `git diff HEAD
-- src/ Cargo.toml Cargo.lock` is empty at the delivered
revision, and the root gate passes unchanged.

| AC (task record) | Verdict |
|---|---|
| #1 Industrial night and neutral profiles; material color, roughness, lights and shadows | **PASS** — `neutral` and `industrial-night` lighting profiles with key/ambient/shadows; 6 material presets carrying base color, roughness, metallic and emissive; GPU A/B diff 105 642 px (below) |
| #2 Procedural waves, fog and sweeping light with explicit time and seed; unsupported transparency disclosed | **PASS** — `wave_height`/`water_grid`, exponential `DistanceFog` and azimuth sweep are pure `(seed, time_s)` functions (unit-proven); alpha < 1 rejects `unsupported_transparency` in catalog validation, and the capability matrix declares transparent appearance unsupported |
| #3 RGB look changes do not silently alter geometry evidence; revalidate if silhouette/visibility changes | **PASS** — baked-geometry bytes, geometry fingerprint, CPU-oracle numbers and GPU ID counts are identical across looks (unit test + GPU rows below); a look cannot express silhouette change at all (it has no geometry input), so no revalidation path is reachable; the only fingerprint that rotates is the look/render pair, as SAI-047 permits |

Mission acceptance (bounded typed presets resolving through
the catalog, visible A/B toggle with declared metrics,
appearance-invariance proof, explicit unsupported rejection,
short declared GPU runs) is covered by the same evidence.

## Look contract

### Data model (`standard/materials/*.json`, `standard/lighting/*.json`)

One `<id>.json` per preset; file stem must equal the declared
`id` (`look_id_mismatch` otherwise). Parsing is strict
(`deny_unknown_fields`):

| Preset | Fields | Bounds (rejection kind `look_out_of_bounds`) |
|---|---|---|
| Material | `base_color_srgb[4]`, `roughness`, `metallic`, `emissive_srgb[3]`, `emissive_intensity` | colors 0..=1 finite; roughness/metallic 0..=1; emissive intensity 0..=10; **alpha must be exactly 1.0** (`unsupported_transparency`) |
| Lighting | `key_light{color_srgb, illuminance_lux, azimuth_deg, elevation_deg, shadows}`, `ambient{color_srgb, brightness}`, `fog{color_srgb, density_per_m}`, `sweep{enabled, period_s, amplitude_deg}`, `waves{enabled, amplitude_m, wavelength_m, speed_mps, level_m}` | illuminance 0..=200 000 lux; azimuth -180..=180; elevation -90..=90; ambient brightness 0..=1000; fog density 0..=0.25 /m; sweep period 0.5..=3600 s, amplitude 0..=90 deg; wave amplitude 0..=1 m, wavelength 0.5..=100 m, speed 0..=10 m/s, level -10..=10 m |

Catalog content: materials `default`, `steel`,
`painted-metal`, `concrete`, `water`, `beacon-amber`;
profiles `neutral` (white 10 000 lx key with shadows,
ambient 40, no fog/sweep/waves) and `industrial-night`
(warm 2 600 lx key with shadows, cool ambient 14,
exponential fog 0.03 /m, 24 s sweep of ±25°, waves
0.06 m / 2.5 m / 0.8 m/s at level 0.03 m).

### Resolution (`spike/src/look.rs`)

`resolve_look(catalog, LookRequest{lighting_id,
assignments[item -> material id], seed, time_s}, known_items)`
is a pure function of catalog + request. Unknown lighting
(`unknown_lighting`), material (`unknown_material`) or item
(`unknown_item`) references, a missing `default` fallback
for unassigned items, and `time_s` outside 0..=86 400
(`look_invalid_time`) are explicit rejections. The resolved
look carries a Blake3 fingerprint (domain
`saiakera:look:v1` + `LOOK_SEMANTICS_VERSION` + resolved
values + seed + time bits), in the SAI-071/047 discipline:
equal inputs fingerprint equally on every run; any value,
seed or time change rotates it — and nothing else.

`LookError` kinds: `look_parse_error`,
`unsupported_feature` (any undeclared JSON field at any
level, e.g. `texture`, `shader`), `unsupported_transparency`,
`look_out_of_bounds`, `look_invalid_color`, `look_invalid_id`,
`look_id_mismatch`, `duplicate_look_id`, `unknown_material`,
`unknown_lighting`, `unknown_item`, `look_invalid_time`,
`look_io_error`. Each renders as the spike's standard JSON
limitation row. There is no fallback look.

### Atmosphere scope

- **Fog**: `bevy_pbr::DistanceFog` with
  `FogFalloff::Exponential` on the camera, density/color
  from the profile; density 0 removes the component.
- **Sweeping light**: azimuth += amplitude ·
  sin(2π·t/period + phase(seed)); phase from splitmix64.
  Direction convention: azimuth 0 = +Z toward +X,
  elevation 90 = overhead; vector points toward the light.
- **Waves**: two sine components (half amplitude each,
  seeded phases, f64 phase math) over an appearance-only
  CPU grid (48×32 cells, analytic finite-difference
  normals). The grid is never an `AdapterItem`, is hidden
  in ID/depth passes, and its heights satisfy
  `|height| <= amplitude_m` by construction.

Custom shaders were not needed: fog, sweep and waves are
all expressible with pinned Bevy 0.19 materials/lights plus
CPU-displaced appearance geometry, so the record's
"materials/lights before custom shaders" order holds.

## Measurement-separation proof

Three independent layers, all in evidence:

1. **Unit (CPU)**: `look::tests::appearance_never_alters_cpu_observations`
   resolves both looks around the SAI-072 smoke scene and
   asserts byte-identical baked meshes, identical geometry
   fingerprint (`geometry_fingerprint_items`, Blake3 over
   actor ids + baked buffers), identical `measure_view`
   sentence (iso/vis/occlusion = 9312/8268/pier@549 cm),
   while look and core SAI-047 render fingerprints rotate.
   `look_resolution_never_touches_recipe_fingerprints`
   resolves the SAI-071 `bench` recipe fingerprint before
   and after both look resolutions: unchanged.
2. **GPU**: the `look` mode renders the ID pass under both
   looks; per-actor counts are identical
   (1:8268, 2:57348, 3:599, 4:6222, 5:25503, 6:2994, 7:4354;
   background 81 336; unknown 0) and the isolated subject
   count equals the live CPU oracle (9312).
3. **Scope**: a look has no geometry input — no field can
   move a vertex of a measured item — so the AC3
   "revalidate if silhouette changes" case is unreachable
   by construction rather than by runtime check. The wave
   surface is the only look-driven geometry and it is
   excluded from every measurement pass by entity
   visibility management in `show_id`.

## GPU evidence (declared; every run short and bounded)

Binary: `cargo build --release --offline --manifest-path
spike/Cargo.toml` (exit 0). Device for every GPU run:
NVIDIA GeForce RTX 4060 Ti, driver 620.85.02, Vulkan,
DiscreteGpu (startup row; vendor 4318, device 10245).
All runs used `CARGO_TARGET_DIR`/`TMPDIR` inside the
worktree `target/`; stderr logs kept in `target/tmp/`
(not versioned). No network use (offline builds).

| # | Command | Wall | Exit | Result |
|---|---|---|---|---|
| 1 | `sai024-bevy-spike capabilities` | 0.007 s | 0 | capability matrix incl. 5 new SAI-078 rows; **no device created** |
| 2 | `sai024-bevy-spike look` | 1.79 s (first) / 1.09 s (final binary) | 0 | `spike/evidence/sai078-look.jsonl`: A/B diff **105 642 px**, mean luminance 86.618 → 24.330, distinct colors 5332 → 3173, night content 105 642 px (+354 px of wave surface), ID counts identical across looks, unknown 0, summary `pass` |
| 3 | `sai024-bevy-spike procedural` (regression) | 0.96 s | 0 | identical to SAI-072 evidence: content 105 288, distinct 2799, luminance 64.301, shadow diff 9 376, parity Δ 0/0 px |
| 4 | `SAI078_FORCE_NO_DEVICE=1 sai024-bevy-spike look` | instant | 2 | `device_absent`/`simulated_absent` limitation row; no device created, no fallback image |

Total GPU wall ≈ 4 s. Look-mode metrics per profile are
declared in the `look_rgb` row (content/distinct/luminance
for both looks plus `ab_diff_px`); geometry invariance in
the `look_geometry` + `look_id_invariance` rows (geometry
fingerprint `5a68c704…`, look fingerprints `f43dce81…` /
`371d202f…`, core render fingerprints `9eab1a88…` /
`bdd0277c…` at seed 78, time 3 s).

## Verification gates (at delivered HEAD)

All commands from the worktree root with
`CARGO_TARGET_DIR=$PWD/target TMPDIR=$PWD/target/tmp`
(gates-style env), offline where applicable.

| Gate | Command | Result |
|---|---|---|
| Spike unit tests (no GPU) | `cargo test --offline --manifest-path spike/Cargo.toml` | **PASS** 23/23 (15 pre-existing + 8 new look tests), exit 0 |
| Spike clippy | `cargo clippy --offline --manifest-path spike/Cargo.toml --all-targets` | **PASS** no warnings, exit 0 |
| Spike release build | `cargo build --release --offline --manifest-path spike/Cargo.toml` | **PASS** exit 0 |
| GPU runs | table above | **PASS** runs 1–4 as declared |
| Root product gate | `cargo test --release --locked` | **PASS** exit 0 — 653 passed, 0 failed, 1 ignored across suites (incl. 465 lib tests) |
| Scope | `git diff HEAD -- src/ Cargo.toml Cargo.lock` | **empty** — CPU path, root manifest and root lockfile untouched |
| Formatting | `rustfmt --edition 2024` | new file `look.rs` and all SAI-078 regions fmt-clean; remaining `--check` diffs are pre-existing regions of `main.rs`/`procedural.rs` deliberately left untouched (no unrelated churn, DoD #2) |

`spike/Cargo.lock` changes by +3 dependency edges only
(`blake3`, `serde`, `serde_json` — already locked in the
spike lockfile through the core path dependency; no new
crate, no network fetch). Root `Cargo.lock` untouched.

## Limits and NOT_RUN

- **Rendered animation sequence: NOT_RUN.** Sweep/waves are
  proven as pure functions over time/seed in unit tests and
  rendered at the single declared instant (seed 78,
  t = 3 s) in the GPU A/B. No multi-frame look video was
  rendered; temporal coherence beyond the functions'
  determinism is not claimed.
- **Human visual judgment: NOT_RUN.** The A/B difference is
  established by pixel metrics (105 642 px differ,
  luminance 86.6 → 24.3), not by a viewed still. Whether
  industrial-night "looks cinematic" is an aesthetic call
  this record does not make.
- **One device/driver/OS:** RTX 4060 Ti + NVIDIA 620.85.02
  + Vulkan on Linux x86_64, same host as SAI-072. Other
  devices follow the SAI-072 capability/startup-row
  discovery path; no claim made here.
- **Transparency/textures/custom shaders: unsupported by
  declaration**, rejected at catalog parse with the kinds
  above — including the measurement disclosure for alpha
  (AC2). Rendering them correctly would be a new contract
  decision, not a fallback.
- **Core render fingerprint mapping:** the spike feeds the
  core `render_fingerprint_for` with the profile id as
  appearance view, fog density, key-light color ×255 as
  amber, waves-enabled as `simple_water`. This is a
  spike-evidence mapping for reporting; core documents and
  the CPU `render::Appearance` grade are unchanged.
- **Exact RGB equality across devices/backends: NOT_RUN**
  (same stance as SAI-072 tolerance parity).

## Reproduce (offline, this host)

```bash
cd .worktrees/sai-078   # branch agent/sai-078 on 586fbd1
CARGO_TARGET_DIR=$PWD/target TMPDIR=$PWD/target/tmp \
  cargo test --offline --manifest-path spike/Cargo.toml
CARGO_TARGET_DIR=$PWD/target TMPDIR=$PWD/target/tmp \
  cargo build --release --offline --manifest-path spike/Cargo.toml
./target/release/sai024-bevy-spike capabilities   # no device
./target/release/sai024-bevy-spike look           # GPU A/B, ~1-2 s
./target/release/sai024-bevy-spike procedural     # GPU regression, ~1 s
SAI078_FORCE_NO_DEVICE=1 ./target/release/sai024-bevy-spike look  # exit 2
CARGO_TARGET_DIR=$PWD/target TMPDIR=$PWD/target/tmp \
  cargo test --release --locked                   # root gate, exit 0
```

Evidence versioned in `spike/evidence/sai078-look.jsonl`.

## Files changed

- `standard/materials/{default,steel,painted-metal,concrete,water,beacon-amber}.json` (new) — material presets.
- `standard/materials/README.md`, `standard/lighting/README.md` (new) — catalog contracts and bounds.
- `standard/lighting/{neutral,industrial-night}.json` (new) — lighting/atmosphere profiles.
- `spike/src/look.rs` (new) — typed look model, strict catalog loading, deterministic resolution + fingerprint, sweep/wave functions, geometry-fingerprint helper, 8 unit tests.
- `spike/src/procedural.rs` — `apply_look` (materials/lights/fog/waves on the existing renderer), appearance-only water entity, `run_look` A/B mode, `build_scene`/`look_assignments` crate-visible for the invariance test.
- `spike/src/contract.rs` — 5 new capability rows (look catalog, fog, sweep/waves, transparent appearance, custom shaders/textures).
- `spike/src/main.rs` — `mod look;` + `look` dispatch with the existing device guards (SAI-078 regions only; pre-existing formatting untouched).
- `spike/Cargo.toml` / `spike/Cargo.lock` — direct `serde`, `serde_json`, `blake3` (already locked; +3 lock edges).
- `spike/evidence/sai078-look.jsonl`, `spike/RESULTADO-078.md` (new) — run evidence and this record.

No core source (`src/**`), root manifest/lockfile, backlog,
motion, planner or script file was modified. No push, merge
or remote operation was performed.
