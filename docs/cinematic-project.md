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
