# Saiakera · Camera rehearsal

Independent prototype in Rust. An external agent can examine a
shot, request a constrained proposal, verify it and see the
critical frame. The planner performs a bounded exhaustive
search. There is no embedded AI model nor service calls. The
initial Cargo build needs crates.io dependencies or a local
cache.

**To start without compiling**, open [the proposed take](evidence/guide.mp4)
or compare frame 72 in [the original take](evidence/before.jpg),
[the alternative that fails by one frame](evidence/near.jpg) and
[the proposal](evidence/after.jpg). The product proposal and its
full evidence are read on the private Home Repo board of the
workspace (`saiakera-home`, document `doc-001`), which separates
implemented functions from proposed ones.

## Run

Verified with Rust 1.99.0 on Linux x86_64. From the unzipped
root, in a Bash terminal with Cargo installed and the default
build directory, run the following.

```bash
cargo test --release --locked
cargo build --release --locked
bin=./target/release/saiakera
"$bin" plan examples/puerto.json
"$bin" check examples/puerto.json examples/camera.json
"$bin" lab examples/puerto.json ensayo.html
```

Open the local report with JavaScript enabled. The viewer is
generated at a new path and embeds all images. It no longer
requires a failing original camera nor a valid proposal: if the
original take complies, it opens a conservation view without
inventing a second camera nor a patch; if the search is
exhausted, it shows the failed alternatives and explains that
the list was exhausted without relaxing any rule. The example
runs on CPU and needs no browser to compute the measurements.

## CLI contract

Legacy Spanish spellings remain accepted; English aliases
delegate to the same implementation (SAI-045).

| Command after the binary name | Output |
|---|---|
| `schema` | JSON schemas of the structure: scene, patch, diagnosis and diagnosis error. Semantic validation runs in Rust |
| `inspect SCENE` | Revision and full measures of the original take |
| `plan SCENE` | Status, candidate summary and optional patch |
| `check SCENE PATCH` | Provenance revision, permissions and re-measurement of the alternative |
| `diagnose SCENE [PATCH] [F]` | One-line compact diagnosis: first failure or requested frame, with its image reference. Admits `--subject NAME` |
| `still SCENE F [PATCH]` | JPEG to stdout. Admits authorized alternatives that fail the rule so the cause can be seen |
| `rgb SCENE [PATCH]` | RGB24 stream at 576 × 324. With patch requires it to have passed all checks |
| `lab SCENE DESTINATION.html` | Local interactive report, no external dependencies |
| `film SCENE` | Assembly: shots, intervals, world origins and query of both sides of each cut |
| `frame SCENE F` | Query of one assembly frame: shot, local frame, world time and subject measure |

Exit codes. **0** indicates success. **2** keeps the JSON report
of a failed evaluation or of a search with no solution in the
allowed set. **1** indicates invalid input, stale revision,
forbidden destination or another execution error. The error goes
to stderr. The original take's failure is intentional.

The `diagnose` error carries inside `error` a stable code
(`stale_revision`, `end_not_allowed`, `frame_out_of_range`,
`invalid_scene`, `invalid_patch`, `invalid_argument`) and a
readable message, so a client does not have to interpret the
text.

`diagnose` answers with a single JSON line and without embedding
images nor the full sample list: the revision, the subject, the
first frame that breaches with its reason, the threshold, the
visible pixels over the isolated ones and a recoverable reference
(`still SCENE F [PATCH]`) to obtain the image. The exit code is
the take's, **2** if the take breaches and **0** if it complies.
With `F` a single frame is diagnosed and the order between patch
and frame does not matter. The subject is the scene's shot
identifier, or the name received with `--subject`.

The patch allows a single operation, `set_camera_end`. The
revision binds the deserialized document and the geometry and
planning code. If you modify the scene or those modules, extract
the new patch from `plan`. It is a concurrency aid, not a
signature nor an isolation mechanism. If used as an agent tool,
the host must keep the original specification and permissions
outside the agent's control.

## Two-view assembly

A camera change does not restart the world. A film declares its
shots in order and each shot carries its output interval
`[start, end)`, its origin in the world clock and its camera.
The camera may change at the cut; the subject follows the world
clock, so the last frame of A and the first of B are queried
with the same clock.

A film's input is its own document, distinct from v1's:

```json
{
  "version": 1,
  "film": "puerto-corte",
  "fps": 24,
  "shots": [
    { "id": "A", "start": 0, "end": 60, "world_origin": 0, "camera_end_cm": 200 },
    { "id": "B", "start": 60, "end": 120, "world_origin": 60, "camera_end_cm": 400 }
  ]
}
```

`examples/two-views.json` is that example, editable by hand.
From the repository root:

```bash
bin=./target/release/saiakera
"$bin" film examples/two-views.json      # structure and both sides of the cut
"$bin" frame examples/two-views.json 59   # A59, world 59
"$bin" frame examples/two-views.json 60   # B0, world 60
```

`film` reports the assembly and queries both faces of each cut:
the previous shot's last frame and the next one's first, with
its shot, its local frame, its world time, the camera and probe
positions and the subject measure. `frame` queries a single
assembly frame with the same data. Querying the same frames in
a different order returns the same positions: the world advances
with the assembly, not with the query.

Assembly shots follow without gaps or overlaps and each has its
identifier. The world origin is free: it may shift an action
without moving the cut. The error goes to stderr with a stable
code: `invalid_scene`, `invalid_argument`, `frame_out_of_range`,
`gap_in_timeline`, `overlapping_shots` and `duplicate_shot_id`.
The exit code is 1.

The film does not alter v1 reading nor the current revision,
because it does not touch the geometry nor the planner.
`schema` publishes both inputs separately.

## Reproducing the research

```bash
bin=./target/release/saiakera
"$bin" inspect examples/puerto.json > medidas.json || test "$?" -eq 2
"$bin" check examples/puerto.json examples/near.json > casi.json || test "$?" -eq 2
"$bin" diagnose examples/puerto.json examples/near.json || test "$?" -eq 2
"$bin" diagnose examples/puerto.json examples/near.json 72
"$bin" still examples/puerto.json 72 examples/near.json > casi.jpg
"$bin" still examples/puerto.json 72 examples/camera.json > elegida.jpg
"$bin" plan examples/fine.json
"$bin" plan examples/late.json
```

- `puerto.json` contains the base test. Verify the 120 frames of
  the twelve variants, including the original. Choose the least
  absolute displacement from the original end and break ties by
  the least value in centimeters.
- `fine.json` allows ends between 500 and 520 cm in 1 cm steps,
  plus the original. It keeps the deadline. The nearest valid
  camera of this set ends at 506 cm.
- `late.json` is another editorial decision. It allows showing
  the probe from F73 instead of F72. It serves a 500 cm travel.
  The three revisions are incompatible by design.
- `valida.json`, `agotada.json` and `temprana.json` are viewer
  rehearsal scenes: a take that already complies with all rules,
  a search exhausted by the 100 % minimum screen and a take that
  fails before its reveal deadline.
- `margen.json` faces three camera ends (500, 506 and 550 cm)
  with the F72 deadline. Without preference the planner chooses
  506 cm, the minimal change; with `"preference": "one_frame_margin"`
  in the scene it chooses 550 cm, which keeps the reveal if the
  deadline moves one frame earlier. Preference is an optional
  field of the scene document and its absence keeps the previous
  tie-break. The plan reports the worst value of each candidate,
  the frame where it occurs and the available margin frames, and
  points out from which frame an alternative that fails today
  would be viable.
- `evidence/` includes the generated reports, the schema,
  measurements, three JPEGs and a silent MP4. The viewer is
  generated with `lab`.

To generate a new patch with jq and export this example's guide
with FFmpeg, use the frequency declared in the scene.

```bash
set -eo pipefail
bin=./target/release/saiakera
scene=examples/puerto.json
"$bin" plan "$scene" | jq -e '.patch' > propuesta.json
"$bin" check "$scene" propuesta.json > comprobacion.json
"$bin" rgb "$scene" propuesta.json | ffmpeg -v error -f rawvideo \
    -video_size 576x324 -pixel_format rgb24 -framerate "$(jq -r '.fps' "$scene")" \
    -i - -c:v libx264 -preset fast -crf 17 -pix_fmt yuv420p -movflags +faststart -an guia.mp4
```

## Brief instruction for an agent with CLI access

> Analyze the shot of examples/puerto.json without modifying
> the original. Run plan, identify the first failure and explain
> which alternative complies with the least authorized change.
> Verify its patch with check. Use diagnose to request the first
> failure in one line, with its reason and the image reference,
> instead of reading the whole report. Request with still the
> failure frame before and after and evaluate whether the
> composition is understood. Distinguish measures from your
> opinion. If there is no solution, enumerate the preventing
> constraint and what decision the director needs. Do not change
> the thresholds.

## Scope

Geometry is defined in Rust for this scene. JSON modifies
duration, frequency, limits and candidates. The two-shot
assembly with a common world clock lives in the `film` input,
described in "Two-view assembly"; it does not yet admit
arbitrary actors, more than two shots, direct text
interpretation, GPU, credit management, MCP or external
generation. Analysis compares rays against a sphere and an
opaque pillar; in each ray the nearest object rules under an
explicit tie convention, and the report names the obstacle and
its depth. It does not evaluate occlusions of generic geometry,
reflections nor artistic intention.

Thirty-two cases have been tested with
`cargo test --release --locked` and Clippy has been run with
warnings treated as errors. The full-sweep test is skipped in
debug mode. Bit-for-bit reproducibility across different
architectures is out of scope.
