# SAI-072 — Bevy headless adapter promoted to optional renderer

**Verdict: the existing Bevy 0.19/wgpu 29 headless spike is promoted,
in place, to the optional GPU renderer.** It now consumes product-core
types directly — SAI-069 generated meshes and SAI-070 resolved world
affines at an explicit frame — renders a lit RGB pass with a
shadow-casting directional light plus the proven integer-ID and
linear-depth passes, and reports tolerance-bounded parity against the
live CPU oracle. The default `saiakera` build, its lockfile and the
musl CPU binary are untouched: this change lives entirely in `spike/`,
which remains its own package/workspace.

| AC (task record) | Verdict |
|---|---|
| #1 Resolved scene + explicit frame clock; integer ID/depth passes; bounded readback | **PASS** — `resolve_at(assembly, 72)` affines + `meshgen` meshes; SAI-025 `ProbeMaterial` reused; single polled readback buffer |
| #2 RGB with materials, normals, lighting, shadows + lossless masks/depth; unsupported explicit | **PASS** — `StandardMaterial` RGB, shadow toggle diff 9 376 px, `unknown_px = 0`; transparency/textures/MSAA declared unsupported |
| #3 Puerto 12×120 parity re-run on real GPU; tolerance + device reported; animated parity separate | **PASS** for Puerto (valid set, choice and failures identical to SAI-025); animated/deforming parity **NOT_RUN** (separate, per AC) |
| #4 No silent CPU fallback; capability discovery; portable core functional without GPU | **PASS** — `capabilities` mode (no device), forced-absent and panic paths exit 2 with a limitation row, core diff empty |

Exact pixel equality against the CPU raycast is **NOT_RUN**: parity is
reported in pixels, percentage points and centimetres, as in
SAI-024/025.

- Base: `c90e79f` (`origin/main`), branch `agent/sai-072`.
- Device for every GPU run below: NVIDIA GeForce RTX 4060 Ti,
  driver 620.85.02, Vulkan, DiscreteGpu (wgpu `AdapterInfo` in each
  startup row; vendor 4318 = 0x10de, PCI `0000:85:00.0` in stderr logs).

## Promotion design

### Where the adapter lives

`spike/` stays the declared successor location of the SAI-024/025
probe: same package (`sai024-bevy-spike`, binary name unchanged so
existing reproduction commands keep working), same standalone
`[workspace]`, same trimmed Bevy feature set, same `spike/Cargo.lock`
offline pinning. No root `Cargo.toml` feature was added — the task
record does not prescribe one, and a separate package wired by
contract keeps the default build bit-identical (root `Cargo.toml`/
`Cargo.lock` show no diff). If integration later wants the adapter
inside the product crate, the move is `contract.rs` + `procedural.rs`
behind one optional feature; nothing measured here depends on the
package boundary.

New structure:

| File | Role |
|---|---|
| `spike/src/contract.rs` | Renderer-independent seam: `AdapterItem`, `AffineSpec`, validation, affine baking, capability matrix |
| `spike/src/procedural.rs` | Generic Bevy renderer (`procedural` mode) over any contract item set |
| `spike/src/main.rs` | Puerto probe (SAI-024/025 modes, unchanged behavior) + dispatch for `procedural`/`capabilities` + live CPU-oracle columns |

### Feature gating (isolation)

- The spike is **not** a workspace member of the root crate and the
  root crate does not depend on it; building/running the default
  binary never compiles Bevy.
- The spike gained two dependencies: `saiakera = { path = ".." }`
  (the consumer direction is spike → core, never core → spike) and
  `glam = "0.30"` (the core's glam instance; see the version split
  below). Both resolve offline from the already-cached registry; no
  new network dependency was introduced.
- `spike/Cargo.lock` regenerated offline (adds the core's existing
  dependency set). Root `Cargo.lock` untouched.

### Contract surface

Producer side (product core, unchanged):

- Geometry: `saiakera::geometry::meshgen::generate(descriptor,
  &Budget)` → `geometry::Mesh` (`[f32; 3]` positions/normals in
  meters, `u32` indices, no UVs).
- Poses: `saiakera::modules::resolve_at(scene, frame)` →
  `Resolved::world_affine()` (`modules::transforms::Affine3`,
  rotation-with-scale + translation, pivots/hierarchy folded).
- Frame clock: the explicit integer `frame` argument; the crane/bob
  adopt the same `seconds = frame / fps` reduction the core
  `scene::View` uses.
- Oracle: `saiakera::planner::measure_view(&scene::View, frame)`.

Adapter side (`contract.rs`):

| Item | Meaning |
|---|---|
| `AdapterItem { actor_id, mesh, world, base_color_srgb, transparent }` | one renderable; `actor_id` 1..=2^24−1 (0 = background) |
| `AffineSpec` | row-major affine in plain arrays — the glam-version bridge (below) |
| `validate_items` / `bake` | explicit `AdapterError` kinds: `transparent_actor`, `actor_id_out_of_range`, `duplicate_actor_id`, `triangle_budget_exceeded` (50 000 tris/asset, the SAI-024 condition), `invalid_mesh`, `singular_transform`, `non_finite_transform`, `invalid_color` |
| `capabilities()` / `capabilities_json()` | static support matrix, printed without a device |

Two design decisions worth recording:

1. **Affines are baked, not entity transforms.** Each item's world
   affine is applied to its vertices (positions directly, normals by
   the inverse-transpose) before upload; entities sit at identity.
   A composed hierarchy can contain shear (non-uniform child scale
   under a rotated parent), which Bevy's translation/rotation/scale
   `Transform` cannot represent. Baking is exact for every
   non-singular affine; singular/non-finite affines are rejected.
2. **Plain arrays cross the seam.** Verified in the vendored
   manifests: Bevy 0.19.0 depends on glam 0.32
   (`bevy_math-0.19.0/Cargo.toml`, `[dependencies.glam] version =
   "0.32.0"`) while the core uses glam 0.30 (root `Cargo.toml`), so
   their `Vec3`/`Mat3` types are distinct. `AffineSpec::from_core`
   converts once at the boundary; the Bevy side converts arrays to
   its own vectors at upload. No glam type is ever passed across.

## Bevy 0.19 capabilities verified in the pinned sources

Every API below was read in the vendored registry sources of the
pinned lockfile before use (`~/.cargo/registry/src/*/…-0.19.0/`);
nothing was assumed from other versions.

| Capability | Verified source | Use in this promotion |
|---|---|---|
| `Mesh::new(PrimitiveTopology::TriangleList, RenderAssetUsages)`, `with_inserted_attribute(ATTRIBUTE_POSITION/NORMAL, Vec<[f32;3]>)`, `with_inserted_indices(Indices::U32)` | `bevy_mesh-0.19.0/src/mesh.rs` doc example (lines 155–186) and `Mesh::new` (line 341) | `procedural::bevy_mesh` — direct upload of baked SAI-069 arrays |
| `StandardMaterial { base_color, perceptual_roughness, metallic, .. }`, `Default` (white, roughness 0.5) | `bevy_pbr-0.19.0/src/pbr_material.rs` struct (line 26) and `Default` (line 851) | RGB pass per item: sRGB `base_color`, roughness 0.85, metallic 0 |
| `MeshMaterial3d<StandardMaterial>` via `MaterialPlugin::<StandardMaterial>` | registered by `DefaultPlugins` in 0.19 — adding it again panics (observed, GPU run 2) | no explicit plugin add for StandardMaterial; `MaterialPlugin::<ProbeMaterial>` still added explicitly |
| `DirectionalLight { color, illuminance, shadow_maps_enabled, .. }`; **default `shadow_maps_enabled: false`** | `bevy_light-0.19.0/src/directional_light.rs` struct (line 73), field docs (lines 88–93), `Default` (lines 147–161) | spawned with `shadow_maps_enabled: true` explicitly; toggled off for the shadow-diff render |
| `AmbientLight { color, brightness, affects_lightmapped_meshes }`, default brightness 80 | `bevy_light-0.19.0/src/ambient_light.rs` (line 12, `Default` line 32) | camera component at brightness 40 |
| Custom `Material` + WGSL (`ProbeMaterial`, u24le ID/depth) | unchanged from SAI-025, already proven on this pin | reused verbatim for ID (`kind=0`) and depth (`kind=1`) passes |
| glam 0.32 (Bevy) vs glam 0.30 (core) | `bevy_math-0.19.0/Cargo.toml` `[dependencies.glam]` | array bridge in `AffineSpec` (above) |

Declared rendering choices carried over from the probe: no winit
feature (no window/event loop; `SubApps.update()` pumped by hand),
`WindowPlugin { primary_window: None, exit_condition: DontExit }`,
`RenderPlugin { synchronous_pipeline_compilation: true }`,
`Msaa::Off`, `Tonemapping::None`, 576×324 targets (`Rgba8Unorm`
linear for ID/depth so bytes round-trip exactly; `Rgba8UnormSrgb`
for RGB), one reused polled readback buffer per process.

## GPU runs (declared; every run short and bounded)

Binary: `cargo build --release --offline --manifest-path spike/Cargo.toml`
(exit 0). Runs executed on this host, RTX 4060 Ti as above. Wall
times are process wall time; startup (construct + first update +
3 preroll renders) is inside each GPU run and reported in its
startup row.

| # | Command | Wall | Exit | Result |
|---|---|---|---|---|
| 1 | `sai024-bevy-spike capabilities` | 0.007 s | 0 | capability matrix printed; **no device created** |
| 1b | `sai024-bevy-spike limitations` | instant | 0 | transparent-actor + simulated-absent rows; no device |
| 2 | `sai024-bevy-spike procedural` (first attempt) | 0.524 s | 2 | explicit `device_unavailable` limitation (duplicate `MaterialPlugin::<StandardMaterial>` panic caught by `catch_unwind`); no verdict, no fallback image |
| 3 | `sai024-bevy-spike procedural` | 1.342 s | 0 | smoke PASS except capsule out of frustum (`3:0`) — placement fixed |
| 4 | `SAI072_FORCE_NO_DEVICE=1 sai024-bevy-spike procedural` | instant | 2 | `simulated_absent` limitation; **no device created** |
| 5 | `sai024-bevy-spike procedural` | 1.009 s | 0 | smoke PASS, all 7 actors visible (evidence `sai072-procedural.jsonl` lineage; superseded by #8) |
| 6 | `sai024-bevy-spike sequential` | 0.848 s | 0 | Puerto F71–F73 × 500/550 with live CPU-oracle columns |
| 7 | `sai024-bevy-spike sweep12` | 10.481 s | 0 | Puerto 12×120 re-run (AC3) |
| 8 | `sai024-bevy-spike procedural` (final binary) | 1.594 s | 0 | current `sai072-procedural.jsonl` (identical counts to #5; JSON key quoting fixed) |
| 8b/8c | `sequential` / `sweep12` (formatted final build) | 1.380 s / 14.080 s | 0 | current `sai072-sequential.jsonl` / `sai072-sweep12.jsonl` |

Total GPU wall across the session ≈ 33 s, each run individually
bounded (worst: the 12×120 sweep). No long renders, no network
fetches (offline builds against the pinned caches), stderr logs
kept outside the repo (`/tmp/sai072-*-stderr.log`).

## Evidence

### Procedural smoke (AC1/AC2) — `spike/evidence/sai072-procedural.jsonl`

Scene at explicit frame 72: subject sphere (160×120, pose from
`resolve_at`), pier box (pose from `resolve_at`), ground box
(`resolve_at`), capsule tilted 65° about Z, cylinder tilted 25°
about X with ×1.25 non-uniform scale and a pivot offset, cone,
ellipsoid — every mesh from `meshgen::generate`, every pose a
core affine. Startup row carries per-item baked bounds, triangle
counts and signed volumes (all positive: sphere 7.4175,
pier 10.9395, capsule 0.5983, cylinder 1.1237 — determinant-scaled,
ground 19.2, cone 0.2725, ellipsoid 0.6382).

| Row | Result |
|---|---|
| `rgb` | 576×324, **content_px 105 288**, **2 799 distinct colors**, mean luminance 64.301 (0–255), **shadow_diff_px 9 376** (shadows-on vs shadows-off renders, nothing else changed) |
| `id_mask` | counts `{1:8268, 2:57348, 3:599, 4:6222, 5:25503, 6:2994, 7:4354}`, background 81 336, **unknown_px 0** |
| `depth` | min 518.2 cm, max 1670.8 cm, occluder (pier) min depth on subject silhouette **548.6 cm** |
| `parity` | CPU oracle (live `measure_view`): iso 9312 / vis 8268 / 88.7887 % / occluder 549 cm — **GPU deltas: 0 px, 0 px, 0.0000 pp, −0.4 cm** |

The parity sub-scene is the exact Puerto F72@500 arrangement
(camera from `scene::View`, subject/pier poses from the resolver),
so its counts must match the CPU oracle while the extra items
(capsule/cylinder/cone/ellipsoid/ground) prove generic descriptor
consumption in the same frame. Count equality at this frame is
reported as measured; it is not a claim of pixel-for-pixel equality
in general (see NOT_RUN).

### Puerto sequential with live oracle (AC3 spot-check) — `sai072-sequential.jsonl`

GPU vs live CPU (`planner::measure_view`) per pair: F71@500
Δiso/Δvis 0/0, depth 538.1 vs 538 cm; F72@500 0/0, 548.6 vs 549;
F73@500 −2/−2, 556.5 vs 556; F71@550 −4/−4, 581.8 vs 582;
F72@550 −4/−3, 589.8 vs 590; F73@550 −1/−1, 597.7 vs 598.
Maximum discrepancy 4 px / 0.0095 pp / 0.5 cm — identical to the
SAI-025 table, now with both sides computed in one process, and
`unknown = 0` on every render.

### Puerto sweep12 re-run (AC3) — `sai072-sweep12.jsonl`

12 ends × 120 frames on the real GPU (10.5–14.1 s): valid set
`{550, 600, 650, 700, 800}`, choice **550 cm**, 500 cm fails
exactly **1** frame (F72 `occluded`), reveal minima per end
identical to SAI-025 at 4 decimal places, `unknown_total = 0` for
all 12 ends. Device string in the startup row as declared above.

## Verification gates

| Gate | Command | Result |
|---|---|---|
| Spike unit tests (no GPU) | `cargo test --offline --manifest-path spike/Cargo.toml` | **PASS** 15/15 (4 pre-existing + 7 contract + 4 procedural stats) |
| Spike clippy | `cargo clippy --offline --manifest-path spike/Cargo.toml --all-targets` | **PASS** no warnings (one pre-existing SAI-025 test lint fixed in passing) |
| Spike release build | `cargo build --release --offline --manifest-path spike/Cargo.toml` | **PASS** exit 0 |
| Formatting (new files) | `rustfmt --edition 2024 spike/src/contract.rs spike/src/procedural.rs` | applied; follow-up runs above are on the formatted build |
| Default product gate | `cargo test --release --locked` (worktree root) | **347 passed, 1 failed, 1 ignored** — see pre-existing failure below |
| Default CLI smoke | `cargo run --release --locked -- diagnose examples/puerto.json examples/near.json 72` | **PASS** exit 2 (expected), `9312/8268`, F72 `occluded` — identical to base |
| Scope | `git status` / `git diff --stat` | only `spike/**` changed; `git diff HEAD -- src/ Cargo.toml Cargo.lock` empty |

Pre-existing failure, not caused by SAI-072:
`cinematic_catalog::tests::folder_rejects_symlink_escape` fails with
`io_error: No such file or directory` where `path_out_of_scope` is
expected, deterministically, including in isolation
(`cargo test --release --locked --lib … -- --exact`). SAI-072 changes
no core file (empty diff above), so this failure exists on base
`c90e79f` in this environment; it needs its own owner/task and was
not touched here.

## Limits and NOT_RUN

- **Animated/deforming mesh parity: NOT_RUN.** AC3's "animated mesh
  parity separate" is honored literally: no skeletal/deforming
  animation was rendered or compared in this promotion; capability
  `skeletal_or_deforming_animation` is declared unsupported.
- **Exact pixel equality: NOT_RUN** as a general claim. Counts at
  F72@500 happened to match the CPU oracle exactly (both in the
  procedural parity row and in earlier Puerto tables at some
  frames), but other frames differ by up to 4 px and depth by up to
  0.5 cm; the contract declares tolerance parity, not equality.
- **Shadow correctness beyond the toggle: NOT_RUN.** The
  shadows-on/off diff (9 376 px) proves the shadow maps affect the
  RGB image; no analytic shadow oracle was compared.
- **Frustum and indexed-mesh descriptors: NOT_RUN on GPU.** The
  smoke scene renders sphere, box, capsule, cylinder, cone and
  ellipsoid. Frustum/`IndexedMesh` are accepted by the same
  kind-agnostic bake path (`meshgen` covers them core-side) but no
  GPU frame in this promotion exercised them.
- **Transparency rendering: NOT_RUN.** Declared actors with
  `transparent: true` are rejected by the contract; the rendered
  transparency path does not exist.
- **One device/driver/OS:** RTX 4060 Ti + NVIDIA 620.85.02 + Vulkan
  on Linux x86_64, same host as SAI-024/025. No claim for llvmpipe,
  other ICDs, Windows or macOS; `capabilities` + the startup adapter
  row are the discovery surface on any other host.
- **Textures:** none. SAI-069 meshes carry no UVs, so materials are
  untextured by construction (declared), not by omission.
- **Per-asset triangle cap:** the adapter keeps the SAI-024 budget
  of 50 000 triangles/asset (stricter than the SAI-069 default
  65 536). Assets above it are rejected explicitly; raising the cap
  is an integration decision for the supervisor.

## Reproduce (offline, this host)

```bash
cd .worktrees/sai-072   # branch agent/sai-072 on c90e79f
cargo build --release --offline --manifest-path spike/Cargo.toml
./target/release/sai024-bevy-spike capabilities   # no device; use the global target-dir binary path on this host
./target/release/sai024-bevy-spike limitations    # no device
./target/release/sai024-bevy-spike procedural     # GPU smoke, ~1.5 s
./target/release/sai024-bevy-spike sequential     # GPU + live CPU oracle, ~1 s
./target/release/sai024-bevy-spike sweep12        # GPU 12x120, ~11-14 s
cargo test --offline --manifest-path spike/Cargo.toml
cargo test --release --locked                     # default gate (1 pre-existing failure, above)
```

Evidence versioned in `spike/evidence/sai072-{procedural,sequential,sweep12}.jsonl`
(each row valid JSON, one object per line). Bevy stderr logs are not
versioned.

## Files changed

- `spike/Cargo.toml` — core path dependency + glam 0.30, description.
- `spike/Cargo.lock` — regenerated offline for the two new deps.
- `spike/src/contract.rs` (new) — adapter contract, baking, capabilities, tests.
- `spike/src/procedural.rs` (new) — generic renderer + smoke scene, tests.
- `spike/src/main.rs` — module wiring, `procedural`/`capabilities` dispatch, live CPU-oracle columns in Puerto pair rows, shared items made `pub(crate)`.
- `spike/evidence/sai072-{procedural,sequential,sweep12}.jsonl` (new) — run evidence.
- `spike/RESULTADO-072.md` (new) — this record.

No core source, root manifest, backlog or sibling-worktree file was
modified. No push, merge or remote operation was performed.
