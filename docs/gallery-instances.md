# Shared-prototype galleries (SAI-167)

Identifiable instances without copying the prototype mesh:
up to 256 copies of one resident mesh, each addressed by a
stable key and carrying only its own transform and material
binding. The expanded form (SAI-069 `repeat`, recipe
`repeat` operations) remains the compatibility route; a
gallery expands back to it on demand.

## The brief recipe

A gallery is a seed, a count, and a spacing form
(`saiakera::procedural::gallery::GallerySpec`):

- `linear(seed, count, step)` — linear bays: instance `i`
  is translated by `step * i` meters (the repeat
  placement, kept as a transform).
- `radial(seed, count, radius)` — radial ticks about Y:
  instance `i` sits at angle `2*pi*i/count` with that yaw,
  on the circle of the given radius centered at the
  origin (or at `center` when declared). Indices stop
  before one full turn, so there is never a duplicate
  copy at 360 degrees.

Counts run from 1 to 256 (`MAX_GALLERY_INSTANCES`, the
SAI-069 repeat cap). The seed frames the gallery id
together with spacing, count, naming and the prototype
content id; identical copies are identical by design, so
the seed never jitters placement and never enters an
instance key.

## What a gallery exposes

- **Prototype**: one mesh retained under `Arc`
  (`Gallery::prototype`), built once by the chosen
  constructor. `Gallery::prototype_builds` counts builds
  performed by gallery constructors (1 for a descriptor
  constructor, 0 when an `Arc` is supplied or shared);
  per-instance edits never rebuild it.
- **Stable instance keys**: `<namespace>/<part>-<index>`
  (`<part>-<index>` at the root), a pure function of
  naming and index. Surviving keys do not change when a
  material is edited or a final bay is appended
  (`Gallery::with_count`).
- **Per-instance transform**: one `Affine3` per copy in
  gallery space (`Gallery::move_instance` edits exactly
  one).
- **Material binding**: per-instance `MaterialBinding`
  (name + base color), separate from the prototype
  (`Gallery::set_instance_material` edits exactly one).

## Budgets and measures, kept separate

`Gallery::report` returns resident geometry bytes (the
prototype counted once), logical triangles and logical
expansion bytes (prototype × count) on separate fields.
The logical expansion must fit `Budget::max_total_triangles`
at build — `total_triangle_budget_exceeded` — even though
residency is one prototype: sharing admits nothing the
expanded form rejects.

Preparation work is charged through the shared operation
context (one unit per instance transform, plus one when a
descriptor constructor generates the prototype); expansion
work (`expand_parts_with_context`) charges separately.
Callers read `OperationContext::used` around each call.

## Expansion and the native view

`Gallery::expand_parts(placement)` materializes the
expanded compatibility form: one baked `ResolvedPart` per
instance under the shared placement, each offset baked
exactly once. For linear galleries the expanded mesh ids
reuse the SAI-069 repeat formula, so when the prototype is
the descriptor's generated base mesh the expanded meshes
are bit-identical to the legacy `repeat` output. Tests
compare world vertices, native-view IDs/RGB/depth and
picks between the placed and expanded forms under a
rotated parent, including a marker behind the run.

`Gallery::render_native` draws the resident prototype
under each instance affine through the device-free CPU
mesh view (`modules::meshview`), shaded by each instance's
material color; `GalleryFrame::pick` resolves a pixel to
its stable instance key. The draw report
(`GalleryDrawReport`) counts only native evidence
(subjects, logical triangles offered, pixels drawn) and
names the backend `native_cpu_meshview`.

## Not claimed

GPU batching and GPU draw counts belong to a future device
consumer and are not measured or claimed here (NOT_RUN).
A full 256-subject native raster is likewise not part of
the evidence: the native view is proven on a small fixture
and the 256-instance evidence is at build/report level.

## Try it

```bash
cargo run --release --locked --example sai167_gallery
cargo test --release --locked --test sai167_gallery
```
