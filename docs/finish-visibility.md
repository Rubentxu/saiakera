# Native finish visibility (SAI-171)

A finish — the styled output a shot is delivered with — can
cover a subject its rehearsal showed clearly. This module
answers one question with the existing assessment: did the
finish change the measured visibility at the same shot
sample, and if so, where is the first divergent sample?

## What is measured

The native opaque fixture (`saiakera::finish`) draws a
1.2 x 1.2 m subject quad and a 1.2 x 0.5 m decorative rail
through the SAI-163 mesh view (`render_mesh_view`): opaque
indexed meshes under the resolved instances, with matching
subject ids, depth and camera. The subject alone gives the
isolated union count; the subject with the rail gives the
visible count and names the rail as occluder, with its
depth. Nothing is drawn from a primitive proxy: the mesh
drawn is the mesh measured.

Every frame carries a `FinishEvidenceKey` binding the
document revision, the actual renderer
(`cpu-meshview-native`), the representation (`baseline` or
`finish`), the pass (`geometry`, `appearance`,
`overlay-composite`), the resolution, the shot sample, the
material, the camera digest and a digest of the frame
(RGB, ids and depth). Judging reuses
`assess_shot_evidence` and `compare_representations`
unchanged; the finish layer only adds the attribution and
the comparison.

## Reading a comparison

- A **front** rail between camera and subject drops the
  visible share below the declared minimum: a finish-only
  failure (`baseline_verdict: pass`, `finish_verdict:
  fail`), reported with the first divergent index and both
  evidence references.
- A **rear** rail behind the subject changes nothing beyond
  tolerance: the shares agree and no sample diverges.
- `certified` requires a finish pass, full declared
  coverage and no unverified effect. Measuring eight
  samples of an 84-frame shot never certifies the interval.

## Limits, stated in the report

- **Counts** that cannot describe one frame reject instead
  of judging (visible beyond isolated, occluder shares
  beyond the occluded remainder, zero-pixel occluders).
- **Identity, revision and camera** must match across the
  compared sides; a mismatch is a typed error, never a
  comparison.
- **Resolution**: only the native 576 x 324 reference
  surface assesses. The assessment's screen share divides
  by that reference area, so a larger output would inflate
  it; other dimensions reject as incompatible instead of
  mixing areas. Zero or over-cap dimensions reject as
  invalid.
- **Transparency and blur** are not measured by the native
  opaque path. Declaring them reports them as explicitly
  unverified and blocks certification.
- **Style preference** is carried in the summary and
  judged nowhere: it cannot change the measured minimum
  declared in the windows.
- **Overlay captions**: an opaque caption over the subject
  is measured on its own composite evidence (representation
  `finish`, pass `overlay-composite`). A valid pre-overlay
  mask cannot certify the composite; without composite
  coverage the affected interval returns as unmeasured and
  the original observation is retained unchanged.

## Try it

```bash
cargo run --release --locked --example finish-visibility
cargo test --release --locked --test sai171_finish_visibility
```

The example prints the Director summary (`rear_rail`,
`front_rail`, divergences) as JSON. Publishing this
evidence through tool discovery is a separate step: the
discovery surface is owned by a parallel task, so no
discovery or MCP entry is added here.
