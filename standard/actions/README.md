# Standard action clips (SAI-075)

Reusable deterministic pose clips in the SAI-075 clip language
(`saiakera::motion::clip`) — bounded, data-only JSON, one
`<id>.json` file per clip; the file stem is the catalog id.
Sampling is a pure function of world time: no playback state,
so random access, sequential playback and reordered sampling
all give the identical pose. Joint limits are the rig's
(SAI-085): values outside a joint's limits are clamped at FK
evaluation, never by the clip.

| Clip | Mode | Root motion | Content |
|---|---|---|---|
| `idle` | loop, 2.4 s | external | Standing breathing loop (smoothstep) |
| `walk` | loop, 1.2 s | external | In-place walk gait, arms counter-swinging |
| `run` | loop, 0.8 s | external | In-place run cycle, tucked elbows, forward lean |
| `turn` | once, 1.0 s | clip-owned | 180° in-place turn (root yaw 0 → π) |
| `look` | once, 1.6 s | external | Head look-around (head-turn + neck) |
| `crouch` | once, 1.2 s | clip-owned | Crouch down (root sinks 0.34 m) |
| `evade` | once, 0.7 s | clip-owned | Backward duck/evade (root steps back 0.55 m) |
| `evade-and-fall` | once, 3.958 s (95 steps @24fps) | clip-owned | SAI-169 recipe clip (anticipation, dodge, impact, settled rest); loaded by the recipe module, not part of the seven-preset `STANDARD_CATALOG` |

## Conventions

- Times are seconds from the clip start; the first keyframe
  is at `0` and the last at exactly `duration`. Loop seams
  show the first keyframe, so looping clips author their
  closing key equal to their first.
- Keyframes declare their outgoing interpolation (`linear`,
  `smoothstep` or `step`); there is no hidden easing.
- `root_motion: "external"` clips carry no root track — the
  caller owns travel. `root_motion: "clip_owned"` clips carry
  a root translation/yaw track the caller composes exactly
  once. Never both: that would double-displace the root.
- Presets are authored for the SAI-073 humanoid rig's joint
  names (`waist`, `neck`, `head-turn`, `shoulder-l/r`,
  `elbow-l/r`, `wrist-l/r`, `hip-l/r`, `knee-l/r`,
  `ankle-l/r`). Against another rig, validate with
  `ClipDef::validate_against` first.
- Walk/run are in-place cycles: foot speed under a constant
  root is the foot-slide measure (`measure_bone_path`); a
  traveling placement owns the root, the clip owns the legs.

## Loading

```rust
use saiakera::motion::clip::{load_standard_clips, standard_catalog};
use saiakera::operation::OperationContext;

let embedded = standard_catalog()?;
let loaded = load_standard_clips(
    std::path::Path::new("standard"),
    &OperationContext::unlimited(),
)?;
```
