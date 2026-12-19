# 10 — Harbor reveal (SAI-083)

An original harbor scene built only from real Saiakera surfaces: a boat
crosses stylized waves while a sea creature rises and is revealed. The
lesson teaches the full current loop end to end — folder-catalog
composition, rehearsal render, measurable reveal repair, package
manifest, Director View contact sheets, and assembly montage. It is
deliberately stylized (typed boxes, flat light): no photorealism is
claimed, and no audience-perception claim is made without observation
evidence (see Limits).

**Duration orientativa:** 45 min. **Prerequisites:** lessons 01, 02 and
04, plus the [procedural requalification](../procedural/README.md)
(catalog folder, gaps). Run every command from the repository root;
every destination must be new.

## The scene in one paragraph

Shot A (montage 0–60, world 0–60): wide harbor, boat entering from the
left, creature still low in the water, waves bobbing. Shot B
(montage 60–120, world 30–90): the creature rises until, at world 72,
the reveal window opens; the camera travels across the harbor. The
measured reveal belongs to the legacy film surface (`film.json`,
stable subject `probe`, world-clock rules: hidden before world 24 at
most 5 %, reveal from world 72 at least 90 % visible and 3 % on
screen). The rendered harbor geometry belongs to the rehearsal surface
(`harbor.composition.json` compiled through the folder catalog). The
two surfaces share shot ids and timing; the docs never merge them into
one claim.

## Step 1 — Compose and render the harbor geometry

```sh
saiakera cinematic --catalog-folder docs/examples/action-cinema/procedural/catalog-folder docs/examples/action-cinema/harbor/harbor.composition.json harbor-compiled.json
saiakera modules harbor-compiled.json --rehearsal harbor-check.mp4
ffprobe -v error -count_frames -select_streams v:0 -show_entries stream=codec_name,width,height,avg_frame_rate,nb_read_frames -show_entries format=duration harbor-check.mp4
```

Observed (certification): both commands exit 0. The rehearsal manifest
reports the creature `clear` at the sampled frame (16,054 isolated px,
0 occluded) and the A→B cut `preserved`. ffprobe: h264, 576×324,
24/1 fps, 120 frames, 5.000 s. The committed
[harbor.mp4](harbor.mp4) is this render, produced by the same commands
(the manifest sidecar `harbor.manifest.json` sits next to it).

What to verify with your own eyes is limited to the render itself:
boxes are placement proxies (boat ≈ 7.5×5.5×2.4 m from the SAI-074 boat
recipe extents; creature ≈ 7.2×2.8×2.6 m from the sea-creature recipe).
There is no executed-wave simulation; waves are slabs on bobbing
trajectories. Recipe geometry resolution via CLI is NOT_RUN (see the
procedural README gaps).

## Step 2 — Measure the reveal: repair and independent check

`film.json` ships shot B at `camera_end_cm` 400, which fails. Repair
tries your candidate ends and reports, per alternative, the minimum
reveal visibility, failed-frame count and first failure:

```sh
saiakera repair docs/examples/action-cinema/harbor/film.json B 250,300,350,400,450,500,550,600,650,700,800 > harbor-repair.json
```

Observed: exit 0, `status: proposed`. Reveal minimum rises with the
camera end — 250 cm: 40.95 % (18 failed frames, first failure montage
102 = world 72, `occluded`); 300: 57.95 %; 350: 73.61 %; 400 (current):
86.92 % (2 failed, same first failure); **450: 96.69 %, 0 failed —
smallest eligible**; 500+ saturate at 100 %. Eligibility here also
requires the film's declared continuity stance:
`preserve_direction: false` (the A→B cut repeats world time, so screen
direction across it is deliberately not certified — the report says
`indeterminate`/`subject_covered` and the patch records
`continuity_certified` for the visibility-only decision). With
`preserve_direction: true` every candidate is discarded as
`direction_not_certified` and repair ends in `conflict` — try it on a
copy to see the guard work; never weaken a rule silently to force a
pass.

Extract the patch verbatim and verify it on the independent path:

```sh
python3 -c "import json; d=json.load(open('harbor-repair.json')); json.dump(d['patch'], open('harbor-patch.json','w'), indent=2)"
saiakera check-film docs/examples/action-cinema/harbor/film.json harbor-patch.json B 250,300,350,400,450,500,550,600,650,700,800
```

Observed: `check-film` exit 0, `passed: true`, `measures_match: true`,
expected reveal 96.68780061215567 % reproduced exactly. The committed
evidence copies are [evidence/repair.json](evidence/repair.json),
[evidence/patch.json](evidence/patch.json) and
[evidence/check-film.json](evidence/check-film.json). The original film
file is never written; `film-repaired.json` in this directory is a
separate copy with shot B at 450 cm, used only for Director comparison
below.

## Step 3 — Package shot B and validate the manifest

```sh
saiakera package docs/examples/action-cinema/harbor/film.json B harbor-package 450 --patch harbor-patch.json
saiakera package --validate harbor-package
```

Observed: both exit 0; validation reports `valid: true`,
`integrity_valid: true`, status `ensayo`, freshness `unverified`
(no expected revision supplied — the check validates hashes and key
images, it does not invent freshness). The committed package is
[package-b/](package-b/) (`saiakera.package.v1` manifest `package.json`,
guide MP4 915,741 bytes, three key images inside the shot interval,
`mediciones.json`); its validation output is
[evidence/package-validate.json](evidence/package-validate.json). The
package guide renders the film's camera ends over the Puerto probe
layout — it is a distribution artifact for the measured film, not a
render of the harbor boxes. Say so whenever you hand it over.

## Step 4 — Director View: read the verdicts honestly

```sh
saiakera lab --director docs/examples/action-cinema/harbor/film.json director-before.html > director-before.json
saiakera lab --director --compare docs/examples/action-cinema/harbor/film.json docs/examples/action-cinema/harbor/film-repaired.json director-compare.html > director-compare.json
```

Observed before: sheet generated (exit 0), legacy verdict fails —
first failure montage 102 (shot B local 42, world 72, `occluded`),
2 failed frames. Declared harbor subjects
(`scope.subjects_unknown`: `A:sea-creature`, `B:boat`,
`B:sea-creature`) stay **unknown**: this CLI surface measures the probe
layout and accepts no supplied subject observations, so shot B's
evidence verdict is `unknown`, never a pass. Shot A is `inapplicable`
for its reveal-only constraint (world 0–60 never reaches the reveal
window). The compare sheet shows the repair's effect on the measured
surface: after, legacy `passed: true`, 0 failed frames, F102 sample
visibility delta +9.77 points (86.92 % → 96.69 %) — while the harbor
subjects remain unknown in both revisions. Committed sheets:
[evidence/director-before.html](evidence/director-before.html) and
[evidence/director-compare.html](evidence/director-compare.html) with
their JSON reports alongside. Contact frames sync RGB/top-view/
actor-mask of the same montage frame; inspect the images, do not trust
the HTML shell.

## Step 5 — Final montage through the assembly contract

The montage joins the station-dressing render (lesson 04 variant) and
the harbor render with `assembly build` → `assembly export` (measured
sources, versioned manifest, per-segment export report — declared
paths in [assembly-declaration.json](assembly-declaration.json)):

```sh
saiakera cinematic --catalog-folder docs/examples/action-cinema/procedural/catalog-folder docs/examples/action-cinema/04-station-duel/variant-station.composition.json station-compiled.json
saiakera modules station-compiled.json --rehearsal docs/examples/action-cinema/04-station-duel/variant-station.mp4
saiakera cinematic --catalog-folder docs/examples/action-cinema/procedural/catalog-folder docs/examples/action-cinema/harbor/harbor.composition.json harbor-compiled.json
saiakera modules harbor-compiled.json --rehearsal docs/examples/action-cinema/harbor/harbor.mp4
saiakera assembly build docs/examples/action-cinema/harbor/assembly-declaration.json harbor-montage-manifest.json
saiakera assembly export harbor-montage-manifest.json harbor-final-montage.mp4
```

(Regenerating the two committed source MP4s requires deleting them
first — destinations are never overwritten; that deletion is the one
sanctioned exception for your own work copies, never for originals.)
Observed: build and export exit 0; [final-montage.mp4](final-montage.mp4)
is 576×324, 24/1 fps, 216 frames (96 station + 120 harbor), 9.000 s,
with `final-montage.montaje-export.json` recording stream reuse per
segment. There is a hard cut and no transition, title or linking shot
between station and harbor — the relation is editorial, declared here,
not rendered.

## Limits and honest NOT_RUN list

- Recipe-to-geometry resolution via CLI: NOT_RUN (library-only).
  Boat/creature/waves in renders are typed placement boxes.
- Director harbor-subject verdicts: `unknown` by surface design;
  measurable reveal numbers come from repair/check-film over the
  probe layout. Do not present guide/package/Director images as
  harbor-geometry evidence.
- Audience comprehension or surprise: NOT_RUN unless a viewer is
  actually observed (blind protocol exists for that; it was not run
  here). Geometry passes are not perception passes.
- Embedded academy export of this lesson: NOT_RUN until the engine
  allowlist is extended (see procedural README).

## Self-check

1. Re-run Steps 1–5 into fresh destinations; every exit code above
   must match, and `package --validate` must print `valid: true`.
2. Change exactly one candidate end (e.g. drop 450 from the repair
   list): the patch must move to 500. Restore the full list.
3. Set `preserve_direction: true` on a copy of the film: repair must
   end in `conflict` with no patch. Explain why without editing rules.
