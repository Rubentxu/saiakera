# Procedural requalification (SAI-083)

This tree requalifies three baseline lessons (01, 02, 04) with the
procedural surfaces and adds an original harbor scene
([harbor lesson](../harbor/README.md)). Everything here is additive:
every original fixture file is preserved byte-for-byte (SHA-256 list in
[original-hashes.txt](original-hashes.txt), proof in
[certification-sai083.md](certification-sai083.md)). Each variant changes
exactly one variable against its baseline and says so in its section.

All commands run from the repository root with a Saiakera binary on PATH
as `saiakera` (or `cargo run --release --locked -- ...` in a checkout).
Every output destination must be new: the engine refuses to overwrite.

## What is real, what is not (read first)

- **Procedural recipes** (`standard/**`, copied into
  `catalog-folder/recipes/`) are validated when a folder catalog loads,
  but **no CLI command resolves a recipe to geometry**. Recipe
  resolution/rendering is library-only, so a recipe verdict via the CLI
  is **NOT_RUN**. What the CLI composes and renders is the typed
  placement layer: `CharacterDef`/`PropDef`/`VehicleDef` box sizes plus
  a composition. Sizes in this catalog derived from recipe extents say
  so in their `description`; the full recipe document sits next to them
  in `recipes/` for provenance. Never claim the CLI rendered recipe
  geometry.
- **Director View** (`lab --director`) measures a film's camera ends
  over the fixed Puerto probe layout. Declared per-shot subjects other
  than the film's stable subject stay `unknown` on this surface (the
  CLI accepts no supplied subject observations). Unknown is never a
  pass; the harbor sheets say so explicitly.
- **`cinematic --context` coverage counts omit the `recipes` kind.**
  Recipes are still validated on load: an out-of-range recipe default
  aborts composition with `invalid_catalog` naming the parameter and
  its range (proven in the certification).
- **Embedded academy export:** `cinematic --academy` exports an
  explicit allowlist (`src/academy.rs`). This requalification lives in
  the checkout under `docs/examples/action-cinema/`; it is not part of
  the embedded export until that allowlist is extended engine-side
  (out of scope for this docs-only change). Consequently
  `tests/sai065_academy.rs` — which asserts the on-disk course tree
  equals the export allowlist — fails on count while this material is
  present. The pristine baseline passes; see the certification for the
  exact numbers. This is a declared integration gap, not a silent pass.

## Lesson 01 variant — near-miss camera end (single variable)

`01-pillar-reveal/variant-500cm.json` is `solution.json` with only
`camera_end_cm` changed, 550 → 500. Predict first: the reveal should
fail at exactly one frame.

```sh
saiakera diagnose docs/examples/action-cinema/01-pillar-reveal/variant-500cm.json
saiakera inspect docs/examples/action-cinema/01-pillar-reveal/variant-500cm.json
```

Observed (certification): `diagnose` exit 2, first failure F72
`occluded`, 88.79 % visible against the 90 % threshold, 1 failed frame;
`inspect` exit 2. The lesson point stands: lowering the threshold does
not fix the camera; 550 cm passes (baseline solution).

## Lesson 02 variants — freeze and orbit (single variable each)

Both variants start from `02-time-study/solution.json`.

### Freeze: hold the world still (`variant-freeze.json`)

One added field: shot B gains a `time_mapping` (SAI-076) with two
segments — rate 1/1 from local 0, then rate 0/1 (freeze) from local 24
at world 48, interpolation `hold`. Rates are exact rationals (world
frames read per montage frame): `1` normal, `0` freeze, `1/2` slow,
negative reverse. The last local frame still reads world 48 while the
travelling camera keeps moving.

```sh
saiakera modules docs/examples/action-cinema/02-time-study/variant-freeze.json --rehearsal freeze-check.mp4
python3 -c "import json; d=json.load(open('docs/examples/action-cinema/02-time-study/variant-freeze.json')); json.dump(d['film'], open('freeze-film.json','w'), indent=2)"
saiakera frame freeze-film.json 71
saiakera frame freeze-film.json 80
saiakera frame freeze-film.json 95
```

Observed: montage 71 → world 47; montage 72, 80, 95 → world 48
(frozen). The extracted `.film` subdocument is the input `frame`
expects; feeding the rehearsal wrapper itself is a contract mismatch.
Render: 576×324, 24 fps, 96 frames, 4.0 s (ffprobe).

### Orbit: same endpoints, curved path (`variant-orbit.json`)

One variable: camera B's path law. `mode` travelling → `orbital`
(SAI-076), with `eye`/`eye_end` re-expressed relative to the anchor
(target `[0,1,0]`), so start/end points match the solution's travelling
rig exactly and only the path between them changes (straight chord vs
constant-radius arc, radius/azimuth/elevation interpolated).

```sh
saiakera modules docs/examples/action-cinema/02-time-study/variant-orbit.json --rehearsal orbit-check.mp4
```

Observed: exit 0; rehearsal manifest reports shot B `modo: orbital`;
576×324, 96 frames, 4.0 s. Compare against the solution render: same
endpoints, different mid-shot framing. (Wire spelling here is `mode`,
as in the baseline fixtures; the published schema also reads `modo`.)

## Lesson 04 variants — humanoid sizes, station dressing

Both variants start from `04-station-duel/solution.composition.json`
and compile through the shared folder catalog in
`procedural/catalog-folder/` (folder layout: `characters/`, `props/`,
`vehicles/`, `environments/`, `cameras/`, `recipes/`, one
`<id>.json` per definition). The baseline single-document route
(`project.json`) is untouched.

### Humanoid-derived characters (`variant-humanoid.composition.json`)

One variable: both actors reference `traveller-humanoid` /
`rival-humanoid` instead of the baseline character definitions. The
humanoid sizes `[0.46, 1.75, 0.30]` are placement proxies derived from
the SAI-073 humanoid recipe extents (1.75 m adult); positions, cameras
and the column are unchanged.

```sh
saiakera cinematic --catalog-folder docs/examples/action-cinema/procedural/catalog-folder docs/examples/action-cinema/04-station-duel/variant-humanoid.composition.json humanoid-compiled.json
saiakera modules humanoid-compiled.json --rehearsal humanoid-check.mp4
```

### Station dressing from SAI-074 defaults (`variant-station.composition.json`)

One variable: the set dressing. The single baseline column is replaced
by five `station-column` props at the station recipe's default count
(5), spacing (4.5 m from x0 = −9) and z (−1.4), plus one `bench`; the
composition also declares `environment: station`, whose road must
agree with the scene road or composition fails. Declared adaptation:
the recipe stands columns on its 1.1 m platform (`column_center_y`
2.4); the variant grounds them at the scene floor (centre y = 1.3).
Camera rigs and character sizes are the baseline solution's.

```sh
saiakera cinematic --catalog-folder docs/examples/action-cinema/procedural/catalog-folder docs/examples/action-cinema/04-station-duel/variant-station.composition.json station-compiled.json
saiakera modules station-compiled.json --rehearsal station-check.mp4
```

Recognizable station means: repeated column rhythm, bench, declared
station environment, machine-checked road agreement. It does not mean
rendered canopy/platform geometry — recipe geometry stays library-only
(NOT_RUN via CLI, see the gaps above). All renders are stylized boxes;
no photorealism is claimed anywhere in this course.

## The folder catalog at a glance

| Kind | Files | Notes |
|---|---|---|
| characters | traveller, rival (baseline copies), traveller-humanoid, rival-humanoid, sea-creature | humanoid/creature sizes derived from recipe extents, declared per file |
| vehicles | boat | derived from SAI-074 boat recipe extents |
| props | column (baseline), station-column, bench, wave, quay | wave/quay are original stylized harbor dressing (no standard recipe) |
| environments | station, harbor | road bounds only; reference validates, never rewrites |
| cameras | station-solution-A/B/C, harbor-wide, harbor-reveal | harbor-reveal is a travelling rig |
| recipes | humanoid, station, boat, sea-creature | byte copies of `standard/**` originals, validated on load |

There is deliberately no `actions/` folder: the standard clips in
`standard/actions/` are motion-library documents (pose keyframes for
the rig), not catalog `ActionDef` trajectory templates, so they cannot
be pasted into a folder catalog. Variants use inline trajectories,
exactly like the baseline lessons.

Handy checks while you work: `saiakera capabilities --json` lists the
real operations; `saiakera schema` prints every public document schema
(select the one top-level key you need). Discover spellings from the
binary every run; do not trust memory — including this README.
