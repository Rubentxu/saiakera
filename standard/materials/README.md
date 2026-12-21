# Standard materials (SAI-078)

Bounded, data-only material presets for the optional Bevy GPU
renderer (`spike/`). One `<id>.json` file per preset; the file
stem is the catalog id and must equal the `id` field.

| Field | Meaning | Bounds |
|---|---|---|
| `base_color_srgb` | sRGB RGBA, components 0..=1 | alpha must be exactly 1.0 (see below) |
| `roughness` | perceptual roughness | 0..=1 |
| `metallic` | metallic fraction | 0..=1 |
| `emissive_srgb` | sRGB emissive color | components 0..=1 |
| `emissive_intensity` | emissive multiplier | 0..=10 |

Unknown fields are rejected, never dropped: textures, custom
shaders and transparency have no measurement support in the
opaque integer-ID/depth passes, so requesting them is an
explicit error (`unsupported_feature` / `unsupported_transparency`),
not a silent degradation. Materials carry appearance only: they
never enter geometry fingerprints, CPU observations or verdicts
(SAI-047 render fingerprint is the only fingerprint a look
change rotates).

The `wet-concrete` and `wet-steel` presets (SAI-170) are the
wet-night look's low-roughness surfaces: dark base colours with
roughness 0.28/0.22 instead of the dry `concrete` (0.95) and
`steel` (0.35). Low roughness here declares a glossy wet
*appearance* for the optional renderer; it is not a measured
reflection and implies no rain simulation (see `src/look.rs`).
