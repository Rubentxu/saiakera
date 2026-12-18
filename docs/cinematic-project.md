# Cinematic project framework — staged delivery

Status: candidate, runtime NOT_RUN. The project is the authority; the skill interprets; the engine verifies; the director approves.

1. Local composition: versioned project manifest, typed references, bounded reads, deterministic compilation to existing rehearsal JSON. No new dependencies.
2. Context: expose selected scene, referenced definitions, revision and unknowns. Keep identity separate from instance state.
3. Continuity: structural checks first; narrative state transitions, protected takes, impact and explicit proposals are follow-up work. Do not equate geometry with narrative.
4. Skill: progressive discovery, infer reversible choices, ask on material ambiguity, preserve approved work.
5. Academy: migrate one vertical slice then remaining lessons, verify actual render and user pilot.
6. Distribution: package native command after API review, reuse existing release workflow.

Acceptance: missing references and duplicate actor IDs fail; no silent overrides; same input produces same output; legacy examples unchanged; compiled rehearsal validated by existing engine. Future work: typed assets, environments, props, actions, styles, state transitions and package licensing. No registry or database required.

Planning authority remains saiakera-home. This document describes architecture, not a second tracker. Reconcile tasks through official Backlog.md CLI before execution; no task IDs invented.

## Phase 3 initial slice

The shared core narrative_continuity compares declared actor state in explicitly ordered scenes. Missing fields are unknown; changes to wardrobe or inventory require a nonempty declared reason; character identity changes conflict. Reports retain previous scene and values. This does not verify reasons, spatial continuity, world time, rendered appearance or approved takes. The experimental cargo example exposes --continuity TIMELINE.json; exit 2 signals conflict. Tests and runtime NOT_RUN.

## Phase 4 initial slice

creative_proposal provides revision-bound JSON snapshots, read-only candidate preview and inverse proposals. The experimental adapter exposes --propose, --preview-proposal and --reverse-proposal. No publication or take acceptance occurs. Protection is a caller-supplied policy in the core, not integrated with the take store. Cross-scene impact analysis, durable approval and atomic publication remain pending. Runtime NOT_RUN.

## Phase 5 skill consolidation

The authoring skill now separates director workflow from capability routing and uses the existing runtime discovery registry when available. The academy capstone exercises partial prompts, shared resources, narrative conflict and stale proposals. Native CLI/MCP exposure of experimental composition, automatic impact analysis and real agent evaluation remain pending. No new memory store or capability registry introduced.

## Phase 6 academy consolidation

The course manifest indexes nine lessons and a final production with a shared catalog, narrative timeline, visual intent and evidence template. The station and road compositions are reused, not duplicated. The course manifest and visual bible are educational documents, not native engine inputs. Runtime validation, integrated montage and pilot remain NOT_RUN.

## Phase 8 verification

At revision 94529096, independent JSON reconstruction of eight academy compositions matched their originals after sorting instance IDs and object keys (8/8). This is structural evidence only; ordering may affect rendering and engine validation was not run. Added a Rust parity regression, output bound, malformed inverse rejection and local gate `bash scripts/verify-cinematic-academy.sh`. Cargo/rustc unavailable in review environment; remote git checkout network unavailable. Build, tests, video and agent pilot NOT_RUN. No release or backlog mutation. Remaining gaps: typed composition SDK, MCP, automatic impact, approved-take integration, full montage and release verification.

## SAI-060 typed composition and folder catalog

The pure domain core moved to `src/cinematic_composition.rs`; the CLI in `src/cinematic_project.rs` only wires arguments to it. Former shared shapes split into distinct concepts, JSON v1 keys unchanged (SAI-045 rename/alias discipline):

| Legacy (private) | Now (public) | Wire |
|---|---|---|
| `Project` | `Catalog` | `version`, `characters`, `props`, `cameras` preserved; `vehicles`, `environments`, `actions` optional |
| `Character` (definitions) | `CharacterDef`, `PropDef`, `VehicleDef` | `{size, description}` each |
| `Camera` values in `cameras` | `CameraRigDef` (transparent over `Camera`) | identical camera object |
| `Actor` placements | `ActorPlacement` (`character`), `PropPlacement` (`prop`), `VehiclePlacement` (`vehicle`) | legacy placement keys; optional `action` |
| untyped trajectory JSON | `modules::Trajectory` | `keys`/`claves` aliases both read; compiled output uses v1 primary keys |
| — | `EnvironmentDef` + composition `environment` | road must match `scene.road`, else ambiguous |
| — | `ActionDef` + placement `action` | named trajectory template; inline + action is ambiguous |
| — | `VisualIntent` + composition `visual_intent` | descriptive only: validated, never written into the rehearsal |

Typed references (`CharacterRef`, `PropRef`, `VehicleRef`, `EnvironmentRef`, `CameraRigRef`, `ActionRef`, `PlacementId`) are transparent string wrappers, so v1 documents read and write with the same keys. JSON Schemas are exposed by the `schema` command as `cinematic_catalog` and `cinematic_composition`.

`src/cinematic_catalog.rs` adds the optional folder layout — `characters/`, `props/`, `vehicles/`, `environments/`, `cameras/`, `actions/`, one `<id>.json` definition per file — with a deterministic resolver (`catalog_file_path` / `FolderCatalogResolver`): valid ids only (no separators or dots), lexical containment plus canonical containment on load (a symlink escaping the root is `path_out_of_scope`), sorted loading, one shared-budget unit per file. `merge_catalogs` rejects any id declared on both sides. The CLI form is `cinematic --catalog-folder DIR COMPOSITION OUTPUT`.

Rejections carry stable codes in `CompositionError` (`duplicate_key`, `duplicate_id`, `unknown_reference`, `ambiguous_override`, `invalid_geometry`, `invalid_catalog`, `invalid_composition`, `unsupported_version`, `path_out_of_scope`, `input_too_large`, `output_too_large`, plus propagated `operation_cancelled` / `operation_budget_exceeded` from SAI-048). Inputs and outputs stay bounded at 1 MiB; composition charges the shared operation context per catalog entry, placement, camera assignment and trajectory key, and the CLI runs it with the default budget. Publication still goes through `publish` (SAI-049); document revision and fingerprints (SAI-047) are untouched because compiled rehearsals keep the same typed semantics.

Declaration order is preserved: pre-existing instances, then actors, props and vehicles in declared order. The eight academy compositions now compare equal to their originals after typed validation with no instance sorting, which is stronger evidence than the Phase 8 sorted comparison: same document, same order, same render inputs.
