# Executable domain glossary (SAI-043)

What each Saiakera concept means, which Rust type represents it
and what responsibility it carries. Types live in `src/film.rs`
(identifiers, clocks and intervals) and `src/scene.rs` (length
units); conversions are proven by the cited tests, not just
documented.

## Identifiers

In v1 every identifier was a bare `String`. Today each concept
carries its transparent wrapper: in JSON it remains the same
string (`#[serde(transparent)]`), and shape validation does not
change (it stays in `Film::validate`, `Assembly::validate` and
`valid_take_id` in `takes`). Wrapping distinguishes; validating
remains `validate`'s job.

| Concept | Type | Where | Responsibility |
|---|---|---|---|
| Film | `FilmId` | `film::Film.film`, reports | Names the whole assembly (`"puerto-corte"`); not a shot nor a take |
| Actor (subject) | `ActorId` | `film::Film.subject`, `FilmEvent.subject`, `FilmVerdict.subject` | The stable subject that rules and events watch (`"probe"` in Puerto) |
| Shot | `ShotId` | `film::Shot.id`, cuts, diagnoses, `FilmPatch` | Unique among a film's shots (`"A"`, `"B"`) |
| Event | `EventId` | `film::FilmEvent.id`, `ResolvedEvent.id` | Unique among declared events |
| Take | `TakeId` | `takes::TakeRecord`, `Selection`, reports | Blake3 of the content (64 hex); names an immutable store file |

Still `String` in v1, on purpose, and the glossary names them so
nobody confuses them with the above: `modules::Instance`'s
instance and parent, `modules::Assembly`/`Camera`'s `subject` and
`target_actor` (the actor in the editable scene), `scene::Subject`'s
`id`, and `planner::Brief`'s `shot` (the single-shot surface; its
selection logic belongs to another wave). At the seams with the
assembly they convert via `to_string()` / `From` without changing
the document.

## Clocks

There are three coordinates for the same frame, and they are not
interchangeable. `film::Clock` (`World` / `Montage`) declares
which clock a rule or event belongs to; the wrappers below type
the position in each clock.

| Concept | Type | Meaning |
|---|---|---|
| Montage | `MontageFrame` | Output frame: the one `Film::frames`, `Shot.start/end` and the CLI `frame` argument count |
| World | `WorldFrame` | Frame of the shared action: `Shot.world_origin`'s; moving a cut does not move it |
| Local (of the shot) | `LocalFrame` | Frame inside the shot: 0 at the first, `len - 1` at the last; the one that moves that shot's camera |

`film::Placement::locate` resolves a montage frame to shot +
local + world; `Placement::montage/local/world()` return that
same frame already typed. Conversions live in `Shot` and return
`None` outside the shot — never silently clamp:

- `local_of_montage` / `montage_of_local` — inside the montage,
  shifted by `start`.
- `world_of_local` / `local_of_world` — shifted by `world_origin`.
- `montage_of_world` — composes the two above.
- `montage_interval()` / `world_interval()` — the shot's interval
  in each clock.

## Intervals

Every frame interval is half-open `[start, end)`: `end` is the
first frame **outside**. So are `Shot.start/end`, the `FilmRules`
windows (`[0, keep_hidden_until)` hidden, `[show_from, …)`
reveal) and `film::FrameInterval`
(`len = end - start`, `contains(f) = start <= f < end`). An
interval with `end <= start` is empty and `Film::validate`
rejects it with `empty_interval` (proven at the edges: F0 belongs
to the first shot, frame `end` already belongs to the next).

## Units

| Magnitude | Declared (JSON v1) | World (Rust) | Conversion |
|---|---|---|---|
| Camera travel (`camera_end_cm`, `end_cm`) | integer centimeters, rail 0–900 | meters (`f32`) | `scene::Centimeter::to_meters` = `cm × 0.01`; inverse `from_meters` rounds to the centimeter |
| Positions and sizes (`position`, `size`, `eye`…) | meters | meters | no conversion |
| Occlusion depth (`depth_cm`) | integer centimeters | — | same `0.01` factor into meters |
| Frame rate | integer `fps` (v1) or rational `frame_rate` | exact seconds (`TimeFraction`) | `FrameRate::time_at`: `f × denominator / numerator`, reduced without floats |

The cm→m seam lives in one place: `View::build` in
`src/scene.rs` (and `Shot::camera_end_m()` in `src/film.rs` for
library consumers). The serialized field remains v1's integer
centimeters.

## Times

Frame `n` starts at instant `n` times the effective rate's
period (`Film::rate()`: the declared rational or the integer
`fps` as `fps/1`). `FrameRate::time_at` returns the exact reduced
fraction — at `24000/1001`, frame 24000 starts at `1001/1`
seconds —; `TimeFraction::to_f64` is only for feeding the view
and the legacy field, never for comparing times (proven at 24/1,
25/1 and 24000/1001 and 30000/1001).

## Provenance and fingerprints (SAI-047)

Five identities that used to be conflated are now hashed separately.
Each is a pure function of its semantic inputs plus a version
constant; none mixes source bytes, so a comment-only or rename-only
refactor rotates none of them.

| Identity | Hashes | Rotates when |
|---|---|---|
| Document revision (`Brief::revision`, `Film::revision`) | domain + `DOCUMENT_REVISION_VERSION` + canonical document JSON | Declared content changes (shots, clocks, rules, thresholds) |
| Geometry fingerprint (`measure_cache::measure_key`, the SAI-019 cache key; aggregated per shot by `lab::shot_fingerprint`) | measurer semantic version + resolution + camera eye + subject + opaque layout | Geometry or measurer semantics change |
| Evaluation fingerprint (`Brief::evaluation_fingerprint`) | Samples + declared constraints + raster + evaluator semantic version | Observations, thresholds or evaluator semantics change |
| Render fingerprint (`render_fingerprint_for`) | Geometry fingerprint + appearance fields + renderer semantic version | Imaged geometry, visual grade or renderer semantics change |
| Build provenance (`build_provenance`) | The four version constants + hash of the participating source bytes | Any source edit — traceability only, invalidates nothing |

Consequences, by construction:

- A **threshold-only** change rotates the document revision and the
  evaluation fingerprint (a new judgment, so the previous patch
  goes stale) but reuses every cached measure and image.
- A **geometry** change (camera, subject, layout, resolution)
  invalidates exactly the affected cache entries; a **visual-only**
  change (appearance grade) rotates only the render fingerprint.
- A semantic **measurer** bump (`MEASURER_SEMANTIC_VERSION` in
  `src/planner/measure_cache.rs`) invalidates cached measures; a
  semantic **evaluator** bump (`EVALUATOR_SEMANTIC_VERSION`) rotates
  evaluation fingerprints over the same measures. Version constants
  bump **only** on semantic change — never for comments, renames or
  equivalent restructuring.
- `Brief::rule_fingerprint` is the constraints part of the
  evaluation fingerprint. Content hashes that identify files or
  artifacts (take files, package manifest entries, GLB resources
  and posed-pose hashes) are a different layer and are unchanged.

**Migration stance.** The published `base_revision` field keeps its
name with the new document-only semantics. Revisions minted before
SAI-047 ("`saiakera:puerto:v1`" / "`saiakera:film:v1`" plus source
bytes) never match a new revision: old single-shot and film patches
are rejected with `stale_revision`, and old cache entries are
orphaned (a miss recomputes and republishes). Old evidence JSON
stays readable as a historical record — its revision fields are
opaque strings on read — and is never regenerated to hide a
regression. Stored takes keep the identifiers derived from their
historical base revisions; accepting a new patch over the new
revision derives a new take identifier. The example patches in
`examples/` were refreshed to the new document revisions through
`plan`; `examples/diagnose-stale.json` deliberately keeps a stale
revision.

## What stays out

- `planner::Brief` and its `shot: String` intact: the parallel
  selection wave (SAI-037) is not touched.
- The manifests of `guide`, `lab`, `package`, `rehearsal`,
  `style` and `sound` keep their `String` fields: they are the
  published shape of their reports; conversion happens when
  filling them.
- No new crates: everything comes from already-present
  `serde`/`schemars`.

## Tests that execute this

- `film::tests::typed_ids_read_v1_and_serialize_transparent` —
  real fixtures (`two-views`, `film-relojes`), JSON shape and
  schema unchanged.
- `film::tests::intervals_and_clocks_at_boundaries` — F0, cut
  boundary and shifted world, in both directions.
- `film::tests::exact_times_at_rate_limits` — 24, 25 and rational
  rates at the exact frame.
- `film::tests::shot_centimeters_in_meters` and
  `scene::subject_tests::centimeters_and_meters_at_the_limits` —
  cm↔m round trip over the whole 0–900 rail.

## Compatibility exceptions (SAI-045)

SAI-045 made the code, its comments, rustdoc, test names and the
canonical technical documentation English. The published v1
contract is preserved instead of translated:

- **JSON keys and enum values** keep their v1 Spanish spellings
  on the wire (`#[serde(rename = "<v1>", alias = "<english>")]`):
  deserializing accepts both, serializing emits v1. Schema
  property names are therefore unchanged; only `$defs` type names
  and descriptions follow the renamed Rust types.
- **Schema identifiers** (`saiakera.estilo.v1`, `saiakera.tramite.v1`,
  …), **file names** (`autorizacion.json`, `tramite.json`,
  `clasificacion.json`, `mediciones.json`, blind-package file
  names, `.entorno*.json`, `.montaje-export.json`) and **hash
  domain separators** (`b"saiakera:estilo-camara:v1"`,
  `b"saiakera:puerto:v1"`, …) are published bytes: renaming them
  would rotate hashes and break stored records, so they stay.
  SAI-047 is the deliberate exception for the brief, film and
  measure separators (see *Provenance and fingerprints* above):
  old revisions, patches and cache keys become stale historical
  values — rejected or ignored, never silently accepted.
- **Stable error codes** are values, not prose: Spanish codes
  (`fondos_insuficientes`, `permiso_denegado`, …) keep their
  spelling; free-text messages are English. Exit codes never
  changed.
- **CLI**: legacy Spanish subcommands and flags
  (`autorizacion`, `presupuesto`, `recibida`, `montaje`,
  `tramite`, `ciego`, `estilo`, `peticion`, `entorno`, `--sonido`,
  `--fecha`, `--vista`, …) keep working; English aliases
  (`authorization`, `budget`, `received`, `assembly`,
  `processing`, `blind`, `style`, `request`, `environment`,
  `--sound`, `--date`, `--view`, …) delegate to the same
  implementation. The `help` text is English and documents the
  legacy spellings inline.
- **MCP**: tool names and the protocol were already English
  (`saiakera_discover`, `saiakera_diagnose`, …); descriptions are
  English. Nothing on that surface changed name.
- **Content, not identifiers**: the blind viewer's
  `QUESTIONS_TEXT`, cinematic scripts (`fixtures/paso/`,
  `el-paso-ensayo.json` aesthetic notes) and proper names
  (Puerto, El paso) stay as authored in any language.
- **Rust SDK**: this crate is `publish = false`; the breaking
  rename has no alias layer, and in-repo consumers were updated
  in the same commits.
