# Creative package guide — `portrait-sd15` v1 (SAI-240)

This file is the instruction half of the package. The
executable half is `recipe.json`; the two are kept apart
on purpose (SAI-240 AC2): an agent reads this guide to
decide what to do, and hands `recipe.json` to the SAI-231
recipe door unchanged. Nothing in this package is a
script, and nothing here may be executed as one.

## What this package makes

A character portrait from a short semantic request: the
SAI-231 `character-portrait` v1 recipe over the
`comfy-image-v1` capability (the approved built-in SD1.5
workflow of SAI-225), pinned by an SAI-235 creative model
lock to the SD1.5 checkpoint digest, with its SAI-229
blueprint retained beside the recipe.

## Files

| File | Role |
| --- | --- |
| `manifest.json` | Typed manifest (`saiakera.creative-package.v1`): recipe/blueprint/model-lock/preview/guide references with Blake3 digests, runtime requirements, dependency-lock references, license inventory. Start here. |
| `recipe.json` | Executable recipe (`saiakera.comfy-media-recipe.v1`): typed inputs/outputs, workflow template + digest, declared requirements. Pure data — no instructions. |
| `blueprint.json` | SAI-229 blueprint of the same graph (`saiakera.comfy-blueprint.v1`): verbatim source beside the compiled prompt. |
| `model-lock.json` | SAI-235 creative model profile (`saiakera.model-creative-profile.v1`): the checkpoint pinned by Blake3 + size + license. References bytes; embeds none. |
| `preview-request.json` | Typed SAI-231 authoring request for a first preview (prompt, checkpoint, seed, steps, cfg, size). |
| `GUIDE.md` | This file. |

## For a clean agent consumer (AC4)

No registry exists and none is needed: copy this whole
directory anywhere (a temp dir is fine) and work only
inside the copy.

1. **Discover, bounded.** List the directory. A valid
   package holds exactly the six inventoried files above.
   Anything else — extra files, subdirectories, symlinks,
   model-weight suffixes — means the copy is not this
   package; stop and say so.
2. **Validate, offline.**
   `saiakera media package validate DIR` re-hashes every
   inventoried file, re-derives the recipe/blueprint/
   model-lock bindings, proves license coverage for every
   component and reports the runtime as `not_observed`.
   Validation touches no network and installs nothing.
3. **Preview, offline.**
   `saiakera media package preview DIR [--catalog=FILE|none]`
   compiles `preview-request.json` into a declarative
   SAI-231 plan and reports readiness (`unknown` without
   a catalog snapshot; `ready`/`blocked` are only ever
   judged against an observed snapshot). Preview never
   executes: its report says `execution: not_run`.
4. **Provision, only through typed plans.** A real
   render needs a ComfyUI runtime this package does not
   carry. Provision it exclusively with the existing
   typed routes, in this order:
   - `saiakera media install plan` / `media install apply`
     (SAI-232, P02): private headless install from a
     pinned, grant-bound plan.
   - `saiakera media deps lock` (SAI-230, P03): capture
     the aggregate runtime lock for your platform; the
     manifest's runtime-lock reference is honestly
     unpinned until you do, and that is expected — do not
     invent or copy a lock digest.
   - Obtain the checkpoint by digest through the shared
     model store (SAI-233, `media models …`) under its
     CreativeML OpenRAIL-M license acceptance. The bytes
     are never downloaded by this package and never
     committed to a repository.
5. **Execute through the recipe door.**
   `saiakera media recipe plan …` then
   `saiakera media recipe run …` (SAI-231), or the same
   plan through the job contract. A stale, unauthorized
   or model-missing plan refuses before any submission.

## Honest limits

- **Runtime absent is reported, not fatal.** Steps 2–3
  succeed with no ComfyUI anywhere; their reports say
  `not_observed` / `not_run` instead of implying a render.
- **Fake backends are labelled MOCK.** Tests execute this
  package against a deterministic fake ComfyUI; that leg
  is evidence about the seams, never about an image. A
  real-server leg is NOT_RUN until someone runs steps
  4–5 against an adopted endpoint.
- **No private assets.** This package contains zero model
  bytes and zero private files; every external byte is a
  digest reference an owner supplies under its own terms.
- **No scripts, ever.** If a future package variant grows
  a `script`-shaped manifest key, validation refuses it
  (`comfy_package_script_forbidden`). Installation is a
  reviewed typed plan (SAI-232/SAI-230), not a shell
  string an SDK runs.

## License inventory (summary)

Full per-component entries with redistribution decisions
live in `manifest.json` (`licenses`). In short: package
data files are MIT OR Apache-2.0 and ship in-package; the
SD1.5 checkpoint is CreativeML OpenRAIL-M and
**reference-only** (obtained by the consumer, never
redistributed here); the runtime-lock reference is
`unknown` license, reference-only, until a consumer
captures its own lock under SAI-230.
