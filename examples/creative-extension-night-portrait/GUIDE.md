# Creative extension guide — `night-portrait-sd15` v1 (SAI-257)

This file is the instruction half of the package. The
executable half is `recipe.json`; the two are kept apart
on purpose: an agent reads this guide to decide what to
do, and hands `recipe.json` (or the parameters in
`preview-request.json`) to the existing SAI-231 recipe and
SAI-225 image doors unchanged. Nothing in this package is
a script, and nothing here may be executed as one.

This is a third-party-style creative extension, distinct
from the SAI-240 `portrait-sd15` example package: it has
its own package and recipe identity (`night-portrait`
v1), its own model-lock profile (`night-portrait-sd15`
v1, pinned by Blake3 digest), its own preview request,
and this guide. It is assembled only from contracts that
already existed before it: the SAI-231 recipe descriptor
shape, the SAI-229 blueprint of the approved built-in
SD1.5 workflow (referenced verbatim; same workflow
digest), the SAI-235 creative model profile pinning the
SD1.5 checkpoint by digest, and the SAI-231 typed preview
request. No engine change was needed to author it, and
none is needed to consume it (see the execution limit
below for the one registry gap found while consuming it).

## What this package makes

A night portrait from a short semantic request: a sitter
lit by a warm practical light (street lamp, window,
candle, doorway) against deep blue night shadows, with
gentle rim light separating the sitter from the dark.
The request in `preview-request.json` is the shipped
example ("a violinist under a single warm street lamp");
a consumer writes its own prompt in the same field and
keeps the rest of the typed request as the starting
point.

## Files

| File | Role |
| --- | --- |
| `manifest.json` | Typed manifest (`saiakera.creative-package.v1`): recipe/blueprint/model-lock/preview/guide references with Blake3 digests, runtime requirements, dependency-lock references, license inventory. Start here. |
| `recipe.json` | Executable recipe (`saiakera.comfy-media-recipe.v1`): typed inputs/outputs, workflow template + digest, declared requirements. Pure data — no instructions. Its `workflow_digest` is the approved built-in SD1.5 template shared with SAI-240; the specialization lives in the recipe identity, summary, preview request and guide. |
| `blueprint.json` | SAI-229 blueprint of the same graph (`saiakera.comfy-blueprint.v1`): verbatim source beside the compiled prompt, referenced unchanged from the existing composition. |
| `model-lock.json` | SAI-235 creative model profile (`saiakera.model-creative-profile.v1`): this package's own profile identity, bound to the `night-portrait` recipe and pinning the checkpoint by Blake3 + size + license. References bytes; embeds none. |
| `preview-request.json` | Typed SAI-231 authoring request for a first preview (night-portrait prompt, checkpoint, seed 257, steps, cfg, size). |
| `GUIDE.md` | This file. |

## For a clean consumer

No registry exists and none is needed: copy this whole
directory anywhere outside the repository it came from
(a fresh temp dir is fine) and work only inside the copy.
That copy is the install.

1. **Discover, bounded.** List the directory. A valid
   package holds exactly the six inventoried files above.
   Anything else — extra files, subdirectories, symlinks,
   model-weight suffixes — means the copy is not this
   package; stop and say so.
2. **Validate, offline, no network.**
   `saiakera media package validate DIR` re-hashes every
   inventoried file, re-derives the recipe/blueprint/
   model-lock bindings, proves license coverage for every
   component and reports the runtime as `not_observed`.
   Validation touches no network and installs nothing.
3. **Preview, offline.**
   `saiakera media package preview DIR --catalog=none`
   compiles `preview-request.json` through this package's
   own `recipe.json` into a declarative SAI-231 plan and
   reports readiness `unknown` snapshot-less. Preview
   never executes: its report says `execution: not_run`.
   With `--catalog=FILE` (a served `/object_info`
   document captured from a live endpoint) the same
   preview judges readiness `ready`/`blocked` against
   that observed snapshot.
4. **Check the runtime, honestly.**
   `saiakera media doctor --endpoint=URL` reports
   `available=false` / `comfy_backend_unavailable` as
   data when no ComfyUI answers; that is a report, not a
   fabricated success and not a silent fallback. A real
   render needs a ComfyUI runtime this package does not
   carry: provision it only through the existing typed
   routes (`media install plan|apply`, SAI-232), capture
   the runtime lock with `media deps lock` (SAI-230) on
   your platform — the manifest's runtime-lock reference
   is honestly unpinned until you do — and obtain the
   checkpoint by digest through the shared model store
   (SAI-233, `media models …`) under its CreativeML
   OpenRAIL-M license acceptance. The bytes are never
   downloaded by this package and never shipped in it.
5. **Execute through existing doors.** See the limit
   below: today that means the shipped
   `character-portrait` recipe door with this package's
   preview parameters, or `media image` with this
   package's workflow template. A stale, unauthorized or
   model-missing plan refuses before any submission.

## Execution limit found while consuming this package (SAI-257)

The CLI recipe registry ships only the built-in
`character-portrait` v1. Observed against the real
binary (SAI-257 evidence,
`evidence/sai257-creative-extension.json`):

- `saiakera media recipe plan --recipe=night-portrait …`
  refuses with `comfy_recipe_unknown` ("not shipped by
  this build"), and
- `saiakera media recipe run <night-portrait plan>`
  (the plan extracted from this package's offline
  preview) refuses with the same code before opening
  any job store or submitting anything.

So an external recipe can be authored, validated,
previewed and bound by this package today, but it cannot
yet be *run* under its own recipe id through the CLI:
registering external recipe descriptors is the missing
contract, recorded as a finding of SAI-257, not patched
here. The maximum reachable with existing contracts —
and the route this package's certification runs — is:

- `media recipe plan` / `media recipe run` over the
  shipped `character-portrait` recipe, passing the typed
  parameters from `preview-request.json` unchanged. The
  shipped recipe and this package's recipe share the
  identical workflow template digest, so the bound graph
  and the resulting image are the package's; only the
  recipe id recorded in the job evidence is the shipped
  one, and the certification says so plainly.
- or `media image --workflow=<recipe.json workflow>`
  with the same typed parameters, submitting this
  package's own template graph directly.

## Honest limits

- **Runtime absent is reported, not fatal.** Steps 2–3
  succeed with no ComfyUI anywhere; their reports say
  `not_observed` / `not_run` instead of implying a render.
- **The runtime-lock reference is honestly unpinned**
  (both digests empty, platform/python/torch `unknown`):
  an aggregate lock can only be captured by SAI-230 on
  the consumer's platform. Do not invent or copy one.
- **No private assets.** This package contains zero model
  bytes; every external byte is a digest reference an
  owner supplies under its own terms.
- **No scripts, ever.** If a manifest grows a
  `script`-shaped key, validation refuses it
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
`unknown` license, `reference_only`, until a consumer
captures its own lock under SAI-230.
