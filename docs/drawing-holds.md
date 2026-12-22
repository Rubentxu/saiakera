# Drawing holds on twos and threes (SAI-184)

Animation holds drawings for two or three film frames while the
world — camera, background, cuts, narration — keeps running at
the full output rate. SAI-184 makes that a typed, preflighted
schedule instead of a slower global frame rate: changing the
output rate would retime every cut and narration cue, so the
recipe reuses the shared film clock (`24/1` in the installed
descriptor) and only the exposition changes.

## The installed first check

`hold-drawings` (descriptor `drawing-holds`, schema
`saiakera.drawing-holds.v1`) exposes twelve drawings on twos
over outputs F0..24 and eight on threes over F24..48:

- `F` in `[0, 24)` exposes drawing `floor(F / 2)`;
- `F` in `[24, 48)` exposes drawing `12 + floor((F - 24) / 3)`.

That is 20 unique drawings, 48 ordered outputs at 24 fps and
48 distinct camera positions. Sampling is a pure function of
the recipe and the frame integer (the SAI-179/SAI-183
discipline), so repeated and backward seeks coincide.

Declared demonstrators ride the same schedule:

- `drawing-11` is the anticipation drawing, held on twos at
  F22..23 immediately before the action;
- `drawing-13` carries a pivot squash-and-stretch (pivot
  `[64, 128]`, scale `[1.25, 0.7]`) over its threes span
  F27..29 — the pivot stays fixed, the affine is reversible
  through its inverse, and it applies nowhere else;
- the camera speed accent `[24, 30)` measures 14 px/frame
  against the surrounding 2 px/frame while drawings stay on
  threes; the background offset (camera × parallax 0.5)
  advances on every output, held or not.

Only a declared exposure span may change the exposed drawing.
Inside a hold the camera and the continuous background keep
moving.

## Preflight (before any frame is published)

`plan()` refuses, with stable codes and exact field paths:
missing atlas slices (`missing_atlas_slice`), invalid slice
dimensions (`invalid_slice_dimensions`), zero holds
(`invalid_exposure_duration`), overflowing or undershooting
exposition sums (`exposure_overflow` / `exposure_underflow`,
with checked accumulation), excessive decoded bytes over the
referenced slices (`decoded_bytes_exceeded`, budget 64 MiB),
and identifiers that look like remote references
(`remote_reference_not_allowed`). The atlas is a bounded
local descriptor of ids and rectangles; the module performs
no I/O and opens nothing remote — the counters record
`remote_resources_opened: 0`.

## Schedule, work and replacement

The plan returns the run-length schedule (drawing, start,
hold) and the estimated work per drawing reference: unique
drawings decode once, composites are estimated per output,
reused outputs are counted (28 of 48 in the installed
schedule). Replacing one held drawing
(`HoldPlan::replace_span`) returns a revised recipe as a new
value plus its staleness report: replacing `drawing-13` on
threes stales exactly F27..29 and reuses the other 45
outputs. `host_launches` stays 0 — there is no per-frame host
launch; this is an offline playback sample, not a renderer.

## Surfaces

- Rust: `saiakera::drawing_holds` (`plan`, `HoldPlan::sample`,
  `schedule`, `estimate`, `replace_span`, `diff`,
  `installed_recipe`, `source_revision`), reusing
  `VectorClock`/`Affine2` from SAI-179 read-only.
- MCP recipe `hold-drawings` via `saiakera_run_recipe`
  (typed `frame`, `images` must be 0, optional
  `expected_revision`): compact sample, schedule and
  counters under the published 8 KiB cap; domain refusals
  keep their stable codes. No per-frame host argument exists.
- Example: `cargo run --release --locked --example
  sai184_drawing_holds` prints the AC1–AC4 verdicts, the
  negative controls, the counters and the elapsed time.

Not run: pixel decoding and rasterized playback. The
descriptor bounds decoded bytes by preflight, but no host
decodes or composites frames in this increment.
