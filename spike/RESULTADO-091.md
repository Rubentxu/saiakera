# SAI-091 — Both renderers consume identical resolved transforms

**Verdict: PASS on all three ACs, measured on the real GPU of
this host.** The spike gains a resolved-transform boundary
(`spike/src/resolved.rs`): the CPU proxy rasterizer and the
Bevy GPU adapter consume the same converted parts built from
core-resolved output (SAI-085 FK worlds, SAI-089 track replay
frames, SAI-070 resolved instances) as data. Rigid
attachments bake verbatim; Bevy `SkinnedMesh` GPU skinning
runs only behind the compatibility gate (joint
count/names/order and bind pose vs the core rig), with
explicit rejections and no fallback. Actor masks aggregate
parts with `measure_group` union semantics and are verified
as their own metric, separately from RGB. The product core
is untouched (empty diff under `src/`, root manifests and
lockfiles), so the Puerto baseline is preserved by
construction and re-proven by the product gate below.

| AC | Verdict | Decisive numbers (evidence files below) |
|---|---|---|
| #1 Identical resolved input, backend never steps; parity proved | **PASS** | Rigid ID buffers: agree 186 624 / 186 624 px, disagree 0, ratio 1.000000, unknowns 0/0. FK-vs-track worlds differ by 6e-8 (max element). |
| #2 Rigid first, then gated Bevy skinning | **PASS** | Gate: compatible skin accepted (bind errors 0.0 / 0.0), 6 mutations rejected with their declared kinds. GPU skin: CPU 2 032 px = GPU 2 032 px, union mismatch 0 (ratio 0.0). |
| #3 Actor masks aggregate parts; mask metric separate; Puerto preserved | **PASS** | Mask: hero iso/vis and pier iso/vis Δ0 CPU-vs-GPU; collapsed agreement 1.000000. CPU proxy vs core oracle at rest: Δ−1 px (iso and vis). Product suite green; Puerto invariants exact. |

Device for every GPU run below: NVIDIA GeForce RTX 4060 Ti,
driver 620.85.02, Vulkan, DiscreteGpu (wgpu `AdapterInfo` in
each startup row; vendor 4318, PCI `0000:85:00.0` in stderr
logs, same host as SAI-072).

- Base: `4966ff9` (`origin/main`), branch `agent/sai-091`.
- Gates env for every cargo run:
  `CARGO_TARGET_DIR=$PWD/target TMPDIR=$PWD/target/tmp`
  (plain cargo in a fresh worktree trips an environmental
  symlink-escape test failure; with the gates env the
  product suite is fully green, including that test).

## Design: one resolved boundary, two renderers

### Where it lives

| File | Role |
|---|---|
| `spike/src/resolved.rs` (new) | SAI-091 boundary: `PartSpec`/`ResolvedScene` converters (FK, track frame, SAI-070), CPU proxy rasterizer, actor-mask aggregation/metrics, skinning gate + reference LBS, shared fixture, `resolved-cpu` runner |
| `spike/src/procedural.rs` | Bevy side: optional `SkinnedMesh` entity (joint roots at resolved worlds, bind-space mesh, inverse-bind asset), `show_id_set` pass sets, `run_resolved` GPU runner |
| `spike/src/contract.rs` | Capability matrix: new `resolved_transform_input`, `rigid_attachments`, `actor_mask_aggregation`, `gpu_skinning` rows; `skeletal_or_deforming_animation` now supported via the gate |
| `spike/src/main.rs` | `resolved` / `resolved-cpu` dispatch with the same explicit-device guards as `procedural` |
| `spike/evidence/sai091-resolved{,-cpu}.jsonl` | Run evidence (one JSON object per line) |

No new dependency was added: `SkinnedMesh` and
`SkinnedMeshInverseBindposes` live in `bevy_mesh` 0.19,
already pulled by the spike's trimmed `bevy_pbr` feature
set (verified in the vendored sources:
`bevy_mesh-0.19.0/src/skinning.rs`); the skinning vertex
chunk rides the default mesh vertex shader the
`ProbeMaterial` already uses (pipeline key from the joint
attributes, `bevy_pbr-0.19.0/src/render/mesh.rs`). Root and
spike manifests/lockfiles show no diff.

### AC1 — identical resolved transforms, no stepping

The converters are the only resolution boundary:

- `ResolvedScene::from_fk(&RigWorld, ...)` copies each
  bone/attachment world affine verbatim
  (`AffineSpec::from_core`); attachments inherit their
  bone's actor (rigid path, no skinning).
- `ResolvedScene::from_track_frame(&ResolvedFrame, ...)`
  places bodies by `ResolvedFrame::affine_of` — SAI-089
  pure replay reading; a body without declared identity
  rejects as `unknown_body`, never defaults.
- `ResolvedScene::from_core_resolved(&[Resolved], ...)`
  is the SAI-070 path the Puerto smoke already used.

Nothing takes a `Pose`, a clip or a physics world: the
signatures accept finished resolutions and copy `Copy`
affines out. The snapshot test pins it: re-evaluating FK
at a different pose cannot move converted parts.

Parity metric (named in the rows): `id_buffer_pixel_agreement`
over the 576×324 part-ID buffers built from **identical
baked geometry** — the CPU proxy rasterizes the exact
`BakedMesh` arrays the adapter uploads, through the core's
own `ResolvedCamera` basis. Cross-source agreement is
separate evidence: FK worlds vs directed-track endpoint
worlds differ by at most 6e-8 (max element difference;
tolerance 1e-4 declared in the rows), and converted FK
parts differ from their source worlds by exactly 0.

### AC2 — rigid first, gated skinning second

Rigid subjects (procedural parts, bones, attachments)
never touch skinning: they bake resolved affines through
the proven SAI-072 path.

For GLB-style skins, `check_skin_compatibility` requires,
in fixed order: equal joint/bone counts, no duplicate
joint names, per-index name equality with core bone ids
in declaration order, finite and invertible inverse bind
matrices, and a bind pose (inverse of each IBM) matching
the core rest-pose FK worlds within 1e-4 m / 1e-4 linear.
Each failure is a stable kind (`skin_joint_count_mismatch`,
`skin_duplicate_joint`, `skin_joint_name_mismatch`,
`skin_nonfinite_inverse_bind`, `skin_singular_inverse_bind`,
`skin_bind_pose_mismatch`); vertex rows additionally reject
out-of-range joints and non-positive/negative weights.
There is no fallback: a rejected skin produces a limitation
row and exit 2, never a rigid or guessed-order render.

The accepted skin runs two ways from the same resolved
joint worlds: GPU `SkinnedMesh` entities (joint roots at
the resolved rigid worlds — TRS decomposition is exact for
FK/track rotations) and the CPU reference LBS
(`skin_vertices`, weights normalized by sum, glTF
`JOINTS_0`/`WEIGHTS_0` semantics). At bind pose every skin
matrix is the identity (measured error 0.0), so bind
identity is a theorem of the gate, not an assumption.

### AC3 — actor masks aggregate parts, verified separately

Every part carries its SAI-070 `(actor, part)` identity.
Collapsing the part-ID buffer through the part→actor map
(sorted actor render ids) reproduces `measure_group`
union semantics exactly (isolated = union once, visible =
frontmost part of the actor), which is also the
classification the lab `actor_mask_rgb` counts through
`View::sample` (read as evidence, not called: it is
private and Puerto-view specific). The mask metric is
`collapsed_actor_buffer_agreement` plus per-actor
isolated/visible deltas — reported in its own row, never
mixed with the RGB pass (whose row is statistics only; no
CPU RGB oracle exists for arbitrary meshes, so no RGB
parity is claimed).

## Evidence

Fixture: hero actor (torso bone, arm bone on a revolute
Z joint, rigid tool attachment) swung −35°, a pier
occluder between the Puerto F72@500 camera and the hero,
and a two-joint skinned limb (torso/arm) with an elbow
weight band. Resolved by FK, by directed track endpoint
(t = 0.5 s, sample 10) and by SAI-070 at rest.

### GPU run — `spike/evidence/sai091-resolved.jsonl`

| Row | Result |
|---|---|
| `rgb` | rigid lit pass only: content 5 318 px, 350 colors, mean luminance 3.308 (skinned mesh is ID-pass only; declared in-row) |
| `cpu_gpu_id_parity` | **agree 186 624 / 186 624, disagree 0, ratio 1.000000**; per part Δ0 (torso 507, arm 527, tool 0/0 fully occluded on both sides, pier 4 284); unknowns 0/0 |
| `actor_mask_agreement` | **collapsed agreement 1.000000 (disagree 0)**; hero iso 3 175 = 3 175, vis 1 034 = 1 034; pier iso/vis 4 284 = 4 284; all deltas 0 |
| `skin_gate` | compatible accepted; bind translation/linear errors 0.0 / 0.0; all 6 mutation probes rejected with expected kinds |
| `skin_cpu_gpu_parity` | **CPU 2 032 px = GPU 2 032 px, Δ0; union mismatch 0 / 2 032 (ratio 0.0)**; unknowns 0. The posed silhouette matches CPU LBS exactly, which also proves the GPU vertex shader applied the skin (the bind silhouette is a different, straight limb) |
| `summary` | pass, exit 0 |

Exact agreement here is a property of this fixture and
camera (closed core meshes, no MSAA, deterministic
rasterization at pixel centers, Δ0 also against the core
oracle's Puerto counts in the `procedural` regression
below). It is reported as measured, mirroring SAI-072's
discipline; the contract still declares tolerance-based
parity in general (`exact_pixel_parity_with_cpu` stays
unsupported).

### CPU run — `spike/evidence/sai091-resolved-cpu.jsonl`

| Row | Result |
|---|---|
| `resolved_input` | track/FK max diff 6e-8; FK parts vs source worlds 0.0; track parts vs FK parts 6e-8 |
| `actor_mask_cpu` | hero (3 parts): iso 3 175, vis 1 034, occluded 2 141; pier: iso/vis 4 284 |
| `cpu_vs_core_measure` | at SAI-070 rest vs `measure_actor` oracle, same scene/camera: proxy iso 2 888 vs core 2 889 (**Δ−1**), vis 1 034 vs 1 035 (**Δ−1**) |
| `skin_gate` | same battery as GPU run, all probes match |
| `skin_lbs` | bind identity error 0.0 m; posed displacement max 0.7316 m, mean 0.3658 m |
| `summary` | pass, exit 0 |

### Explicit-device failure (no fallback)

`SAI091_FORCE_NO_DEVICE=1 sai024-bevy-spike resolved`
prints the `device_absent` / `simulated_absent` limitation
row and exits 2 without creating a device — the same
shape as every other GPU mode. No CPU image is ever
substituted for a GPU verdict; the `resolved-cpu` mode is
a separately named, device-free evidence path.

## Verification gates

| Gate | Command | Result |
|---|---|---|
| Spike unit tests | `cargo test --offline --manifest-path spike/Cargo.toml` (gates env) | **PASS 34/34** (23 pre-existing + 11 new in `resolved.rs`: FK verbatim worlds, snapshot/no-stepping, track-vs-FK + unknown-body rejection, rasterizer occlusion, mask union, proxy-vs-core measure, gate accept/reject battery, LBS bind/pose, vertex validation, buffer metrics, matrix inverse) |
| Spike clippy | `cargo clippy --offline --manifest-path spike/Cargo.toml --all-targets -- -D warnings` | **PASS**, no warnings |
| Spike release build | `cargo build --release --offline --manifest-path spike/Cargo.toml` | **PASS** exit 0 |
| GPU resolved run | `./target/release/sai024-bevy-spike resolved` | **PASS** exit 0 (table above) |
| CPU resolved run | `./target/release/sai024-bevy-spike resolved-cpu` | **PASS** exit 0 |
| Puerto regression (spike) | `./target/release/sai024-bevy-spike procedural` | **PASS**, counts identical to SAI-072 (content 105 288, shadow diff 9 376, ID counts 1:8268 2:57348 …, parity Δ0 at F72@500, occluder depth 548.6 vs 549 cm) |
| Product gate | `cargo test --release --locked` (gates env) | **PASS 686 passed, 0 failed, 1 ignored**, exit 0 |
| Puerto invariant: inspect | `saiakera diagnose examples/puerto.json examples/near.json 72` | **exit 2**, F72 `occluded`, 9312/8268 — exact |
| Puerto invariant: plan | `saiakera plan examples/puerto.json` | **exit 0**, `patch.end_cm = 550`, candidate 550 selected passing |
| Scope | `git diff HEAD -- src/ Cargo.toml Cargo.lock spike/Cargo.toml spike/Cargo.lock` | **empty**; only `spike/**` changed |

Formatting: `rustfmt --edition 2024` applied to
`resolved.rs`, `contract.rs` and `procedural.rs`
(`rustfmt --check` clean on all three). `main.rs` keeps
its pre-existing formatting outside the SAI-091 hunks
(whole-file rustfmt on the legacy probe file is churn
from earlier promotions; the new dispatch block follows
the surrounding style).

## Limits and NOT_RUN

- **Skinned RGB: NOT_RUN.** The GPU skin is verified on
  the ID pass (silhouette-exact vs CPU LBS). A lit
  `StandardMaterial` skinned pass would ride the same
  vertex path, but no RGB skin evidence was captured;
  the summary row declares `skinned_rgb` unsupported.
- **No GLB file is loaded by the spike.** `GlbSkinSpec`
  is the adapter-side data shape (joint order + inverse
  binds), mirroring the core reader's skin shape in
  `src/glb.rs` (SAI-081: joint list order, identity when
  the accessor is absent). End-to-end file-to-GPU
  skinning through a real `.glb` asset is NOT_RUN; the
  gate, bind check and LBS/GPU agreement are proven on
  fixture data authored from core rest worlds.
- **General exact pixel equality: NOT_RUN** as a blanket
  claim (see Evidence). This fixture measured Δ0 on
  every buffer; other scenes/devices may differ at edges
  and must be measured with the same named metrics.
- **One device/driver/OS:** RTX 4060 Ti + NVIDIA
  620.85.02 + Vulkan on Linux x86_64, as in SAI-072.
- **CPU proxy limits:** triangles with any vertex
  at/behind the eye plane are skipped whole, and normals
  in the CPU skinned reference are blended approximations
  used only for mesh completeness (the ID buffers never
  read them). Fixture geometry renders well inside the
  frustum on both renderers.
- **Joint count ceiling:** Bevy 0.19 caps a skin at 256
  joints (`MAX_JOINTS`); core rigs cap at 64 bones, so
  the gate's domain is always inside the GPU limit.

## Core seam findings (not edited, per write scope)

1. **Public skin descriptor.** `src/glb.rs` keeps its
   validated skin (`SkinData`: joint node order + bind
   inverses) private. A public read-only descriptor —
   joint names in skin order plus inverse binds, exactly
   the spike's `GlbSkinSpec` — would let the adapter
   consume file skins without mirroring the layout, and
   would make the AC2 gate a direct core-to-adapter check.
2. **Track body identity.** A `MotionTrack` stores body
   ids but not their `(actor, part, instance)` identity;
   the spike reconstructs it from the rig
   (`identity_from_rig`). Exposing that map from the bake
   header (or a `Rig::body_identity` helper) would keep
   one definition of body semantics.
3. **Generic actor-mask collapse.** The lab mask
   classification (`actor_mask_rgb`) is private and
   Puerto-view specific; the spike mirrors its semantics
   through `measure_group` counting. A small public
   collapse/count helper in the core would unify the lab
   view, the evidence layer and renderer masks.

No core change was required to land SAI-091: every anchor
(SAI-070/072/077/081/085/089) was already public and
sufficient from the spike side.

## Reproduce (offline, this host)

```bash
cd .worktrees/sai-091   # branch agent/sai-091 on 4966ff9
export CARGO_TARGET_DIR=$PWD/target TMPDIR=$PWD/target/tmp
cargo build --release --offline --manifest-path spike/Cargo.toml
./target/release/sai024-bevy-spike resolved-cpu   # no device
./target/release/sai024-bevy-spike resolved       # GPU, ~1-2 s after startup
./target/release/sai024-bevy-spike procedural     # Puerto regression smoke
cargo test --offline --manifest-path spike/Cargo.toml
cargo clippy --offline --manifest-path spike/Cargo.toml --all-targets -- -D warnings
cargo test --release --locked                     # product gate
```

Evidence versioned in
`spike/evidence/sai091-resolved{,-cpu}.jsonl` (each row
valid JSON, one object per line). Bevy stderr logs are not
versioned.

## Files changed

- `spike/src/resolved.rs` (new) — resolved boundary, CPU
  proxy rasterizer, actor-mask aggregation, skinning gate
  and reference LBS, fixture, CPU runner, 11 tests.
- `spike/src/procedural.rs` — optional skinned entity and
  joint roots, `show_id_set` pass sets (`show_id`
  delegates, Puerto/look behavior unchanged), `run_resolved`
  GPU runner, stale `skeletal_animation` summary entries
  removed.
- `spike/src/contract.rs` — SAI-091 capability rows and
  matrix test.
- `spike/src/main.rs` — `resolved` / `resolved-cpu` dispatch.
- `spike/evidence/sai091-{resolved,resolved-cpu}.jsonl` (new)
  — run evidence.
- `spike/RESULTADO-091.md` (new) — this record.

No core source, root or spike manifest/lockfile, backlog
or sibling-worktree file was modified. No push, merge or
remote operation was performed.

