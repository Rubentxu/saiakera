# One distributed actor: author, render, evidence

One small editable actor — the SAI-107 walker (12 rig bones driven
by the 1.2 s walk clip, 14 instances under the `walker` actor
identity) — staged in a two-shot rehearsal with a freeze and a
visible cut. Everything here runs through the built binary; no
library calls, no code authoring.

Files:

- `walk-two-shot-rehearsal.json` — the rehearsal document: the
  walk scene (`tests/fixtures/sai107/walk-scene.json`) under
  `scene`, a two-shot `film` (A `[0,36)`, B `[36,60)`), one camera
  per shot, and declared samples. Shot B carries a `time_mapping`
  freeze: locals `[0,6)` rate 1, `[6,18)` rate 0 (the world holds
  at frame 42), `[18,24)` rate 1. The cut A→B at montage frame 36
  changes viewpoint (right camera → left camera).
- The scene alone is `tests/fixtures/sai107/walk-scene.json`.

Journey (binary surface, expected exits):

```sh
saiakera version --json                                             # 0
saiakera capabilities --json                                        # 0
saiakera modules tests/fixtures/sai107/walk-scene.json --frame=18   # 0
saiakera modules tests/fixtures/sai107/walk-scene.json --frame=36   # 0
saiakera modules tests/fixtures/sai107/walk-scene.json --frame=0    # 0
saiakera modules tests/fixtures/sai107/walk-scene.json --frame=18   # 0, identical to the first frame-18 run
saiakera modules tests/fixtures/sai107/walk-scene.json --preview preview.jpg  # 0
saiakera modules examples/one-actor/walk-two-shot-rehearsal.json --rehearsal walk-two-shot.mp4  # 0 (needs ffmpeg)
saiakera package examples/film-repara-libre.json B pkg              # 0 (needs ffmpeg)
saiakera package --validate pkg                                     # 0
```

What each step proves, before any encoding:

- Identity: `--frame` resolves the same world poses in any
  sampling order; the pelvis→torso segment keeps its rest length;
  `measurement.subject` is the actor (`walker`), the whole union
  is measured, and no walker part occludes another.
- Sample time: `frame` on the film part reads montage 54 as world
  42 (frozen), with the same `world_time` as montage 42.
- Projection/continuity: the rehearsal report and manifest record
  the A→B cut (montage 35→36) measured pre-codec. This walker is
  rooted in place, so the honest verdict is `indeterminate`
  (below threshold, `certified: false`) — recorded, not upgraded.
- Evidence scope: the rehearsal manifest (`*.manifest.json` next
  to the MP4) lists every frame's shot/world attribution, the
  freeze plateau (montage 42–54 all read world 42) and the key
  samples with projected subject positions.

## Scope by artifact (SAI-125)

| Command | Checks (this artifact only) | Does NOT check | Evidence kind |
|---|---|---|---|
| `inspect`/`plan`/`check` | the planner Brief shot | Film packages, Assembly scenes, rehearsals | brief verdict |
| `film`/`frame`/`repair`/`check-film` | the Film document (shot clock, camera patches) | Assembly resolution, rehearsal MP4s | Film evidence |
| `package` / `package --validate` | the Film package: guide, key images, measurements, manifest hashes/interval | rigs/clips, Assembly scenes, rehearsal MP4s/manifests | **Film evidence only** (`scope` field in both reports and in the manifest note) |
| `modules` (scene) | the Assembly scene pose + actor measurement | Film packages, patches, briefs | technical measurement |
| `modules --rehearsal` | the rehearsal document: pre-codec cut continuity + key samples | Film package integrity, director approval | **technical continuity only** (`scope` field + manifest note) |
| `assembly` (montaje) | the assembly manifest: edited sources, junctions, export | package hashes, rehearsal continuity | assembly record |

Assembly vs Rehearsal: `assembly` edits and exports declared
sources under a manifest; a `rehearsal` stages the scene in 3D and
renders a preview MP4. Neither validates the other, and neither
is a Film package. A valid `package --validate` exit 0 therefore
says nothing about this walker's rehearsal — run the rehearsal
command for that evidence, and read its `scope` field.

The committed regression for this journey is
`tests/sai125_actor_journey.rs` (drives the built binary; the two
encoding stages report `NOT_RUN` instead of passing silently when
ffmpeg is absent).
