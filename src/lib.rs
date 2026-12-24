//! Public contract of Saiakera for external consumers (SAI-023).
//!
//! A Rust consumer outside the binary (for example
//! `examples/sai023_puente.rs`) builds scenes and films with the
//! types of this library and emits the JSON the CLI already opens,
//! without recompiling the engine, without GPU and without an AI
//! provider.
//!
//! Since SAI-044 there is a single core: this library declares all
//! domain modules and the binary (`src/main.rs`) is thin — it
//! consumes the `saiakera` crate and keeps only the CLI wiring
//! (flags, bounded readers, director-note types) and its wiring
//! tests. CLI and SDK thus share a single type identity, without
//! redeclaring modules. The `pub(crate)` items that previously
//! forced the double declaration do not cross the boundary: the
//! planner and cache tests (`src/tests.rs`) now live in this
//! library, in the same crate that defines them, and the
//! `split_cache` test lives in the binary next to its function,
//! with the same name and the same assertions. The MCP surface
//! lives behind the `mcp` feature, as before.
//!
//! SAI-036 mechanically added `authorization`, `style`,
//! `request`, `budget` and `processing`: the processing composes
//! those four modules and needs their public types on the same
//! surface. Its CLI wiring (`processing execute|state` in the
//! binary, over the same source file) arrived after integrating
//! SAI-030, with `TransportSimulator` as the only adapter.
//!
//! Minimal surface exercised by the example:
//!
//! - [`film`]: the editable film (`Film`, `Shot`, `FrameRate`,
//!   `Clock`), its validation ([`film::Film::validate`]), its
//!   revision ([`film::Film::revision`]) and the frame query
//!   ([`film::Film::query`]). Since SAI-043 identifiers are concept
//!   types (`FilmId`, `ActorId`, `ShotId`, `EventId`, `TakeId`),
//!   frames are typed by clock (`MontageFrame`, `WorldFrame`,
//!   `LocalFrame`) and intervals are `[start, end)`
//!   (`FrameInterval`); the full glossary is in `docs/domain.md`
//!   and JSON v1 reading does not change.
//! - [`modules`]: the editable scene (`Assembly`, `Instance`,
//!   `Camera`), its validation ([`modules::Assembly::validate`])
//!   with stable codes and pose resolution
//!   ([`modules::resolve`]). SAI-070 extends the resolver in
//!   [`modules::transforms`]: local TRS with explicit pivots and
//!   semantic actor/part identity separated from renderable
//!   parts, composing deterministically over the legacy
//!   translation-only documents. SAI-145 adds resolved rehearsal
//!   sampling without rasterization
//!   ([`modules::rehearsal::PreparedRehearsal`]): shot and
//!   montage/local/world indices, exact supported times, the
//!   effective camera (up and vertical FOV included), the
//!   appearance instant, id-keyed transforms and a pose digest,
//!   prepared once and read in any order over the same
//!   resolution path the encoder draws.
//! - [`planner`]: the shot brief (`Brief`) and its revision,
//!   plus the SAI-077 shot-evidence semantics
//!   ([`planner::evidence`]): per-shot subject declarations,
//!   per-subject observations and applicability-aware verdicts
//!   that never coerce `Unknown`/`Inapplicable` into a pass.
//! - [`scene`]: Puerto's geometry and the measurable subject.
//! - [`operation`] (SAI-048): the shared per-operation cancellation
//!   token and cumulative frame budget threaded through the long
//!   operations; the plain entry points delegate with an unlimited
//!   context.
//! - the `sandbox` module (SAI-157, feature `opensandbox`):
//!   optional OpenSandbox adapter — one pinned, immutable recipe in
//!   a real disposable session with verified digest, non-root
//!   guest, read-back network denial, finite limits and confirmed
//!   cleanup; absent infrastructure reports `NOT_RUN` and offline
//!   recipes stay available. See `docs/opensandbox-local-setup.md`.
//! - [`codemode`] (SAI-158, feature `opensandbox`): isolated Code
//!   Mode — model TypeScript runs inside the pinned guest and may
//!   call only the granted SDK subset through the host broker,
//!   which validates every envelope against grant, revision,
//!   session generation, schema and one shared parent budget; the
//!   host never evaluates guest code and returns no paths, pixels
//!   or images. See `docs/sai158-codemode.md`.
//! - [`procedural::gallery`] (SAI-167): shared-prototype
//!   galleries — up to 256 identifiable instances (linear
//!   bays or radial ticks) over one resident prototype,
//!   each with a stable key, its own transform and
//!   material binding, a separated resident/logical
//!   budget accounting, an on-demand expansion to the
//!   resolved-part form, and a native (device-free) view —
//!   with GPU batching left to a device consumer.
//! - [`cinematic_composition`] (SAI-060): the typed cinematic
//!   catalog and placements (Character, Actor, Prop, Vehicle,
//!   Environment, CameraRig, Action, visual intent), their pure
//!   composition into a rehearsal document and bounded loaders;
//!   [`cinematic_catalog`] is the optional folder layout and
//!   deterministic reference resolver over the same catalog.
//! - [`cinematic_context`] (SAI-061): the revision-bound project
//!   context and scoped impact queries derived on demand from
//!   explicit catalog/composition references — exact coverage,
//!   missing references, declared-vs-inferred provenance, and
//!   bounded traversal over the shared operation context.
//! - [`narrative_continuity`] (SAI-062): declared narrative and
//!   spatial continuity diagnostics over a timeline, with
//!   intentional cuts kept distinct from conflicts and
//!   undeclared state reported `unknown`, never verified.
//! - [`concept_sheet`] (SAI-181): reproducible station
//!   concept sheet — three palettes against two roof
//!   silhouettes over the SAI-151 batch and SAI-170 looks,
//!   explicit framing rule, at most three picks and
//!   image-free thumbnails, one reversible selection.
//! - [`compare`] (SAI-152): intent-aware camera comparison —
//!   one request over discrete yaw candidates reusing shared
//!   resolved worlds, director-goal policies judging retained
//!   native measures, and an honest review/no-match/incomplete
//!   status bound to the document revision.
//! - [`review`] (SAI-153): decisive-review selection and
//!   reversible correction — eight event-derived still
//!   references (or an explicit ordered frame list) with
//!   sampling/projection/encoding counters, image-free
//!   selected events, a pure clock read, and a
//!   revision-bound camera patch that approves nothing.
//! - [`animatic`] (SAI-182): storyboard playback as a
//!   labelled animatic — a validated range manifest over
//!   `[0, total)` published before encoding, held-still
//!   retiming with undo, exact rational output mapping,
//!   zero new scene renders on a warm board, and a job
//!   backend whose cancellation preserves the last
//!   complete version; never continuous-action evidence.
//! - [`storyboard`] (SAI-177): editable eight-panel
//!   storyboard and printable page over the SAI-153 review
//!   references — image-free manifest with zero encodes,
//!   per-panel materialization cached by identity keys,
//!   caption edits that invalidate only their panel and the
//!   page, and an offline sheet that approves no take.
//! - [`comic`] (SAI-188): two-page comic layout over the
//!   storyboard panels — typed page recipe reusing the
//!   board's stable panel/subject/still identities, crop
//!   transforms, gutters, explicit reading order and an
//!   ordered transcript; dialogue tails anchored to the
//!   declared speaker in page coordinates with glyph, bleed
//!   and protected-face checks (bounded alternatives or a
//!   located overflow, text intact), single-balloon edits
//!   reflowing only their page at zero new renders, and an
//!   ink/halftone treatment that certifies no source fact.
//! - [`narration`] (SAI-190): local narration mix and
//!   synchronized WebVTT over an existing cut — cues resolved
//!   from absolute montage positions on the SAI-015 sample clock
//!   (holds and cuts cannot shift them), declared-gain voice and
//!   pulse mixing with counted saturation, a priming-accounted
//!   AAC mux over the copied guide video checked within one
//!   frame, and text-only subtitle correction that leaves the
//!   muxed streams byte-identical.
//! - [`lesson`] (SAI-189): one typed brief becomes a 60 s /
//!   24 fps narrated Kubernetes request-path lesson — an
//!   anchored vector diagram, one traced request to one
//!   eligible Pod (alternatives shown separately, never a
//!   fan-out or a guaranteed order), an inert highlighted code
//!   excerpt, zero-encode cue/bounds planning, a bounded
//!   `[480, 600)` text correction, and explicit local-job
//!   delivery of the video plus a portable SAI-190 cue
//!   manifest.
//! - [`creative_proposal`] (SAI-063): reversible,
//!   revision-bound proposals over one declared document —
//!   scoped diff preview (read-only) and acceptance behind the
//!   approved-take authority.
//! - [`discovery`] (SAI-052, SAI-064): the single registry every
//!   surface derives from — CLI commands and legacy aliases,
//!   MCP tools with their CLI mirrors and read-only flag, the
//!   cinematic operations, the shared limits/error vocabulary
//!   and the shared schema map. An external consumer needs no
//!   CLI subprocess to compose, query context/impact or check
//!   continuity with these types alone.
//! - [`project`] (SAI-053): portable `init`/`demo` scaffolding
//!   from examples embedded in the binary (SAI-052's sibling
//!   discovery surface, extended with `init` and `demo`).
//! - [`geometry`] (SAI-069): procedural shape descriptors
//!   (box/sphere v1 plus capsule, cylinder, cone/frustum,
//!   ellipsoid and bounded indexed mesh) with typed units and
//!   deterministic bounded mesh generation, rod/extrusion and
//!   repeat/mirror operations. SAI-162 adds read-only
//!   inspection ([`geometry::inspect`]): bounds, topology and
//!   volume evidence for a declared closed solid or open
//!   surface, with compact/full views and no mutation.
//! - [`procedural`] (SAI-071): typed procedural recipes —
//!   bounded declarative parameters resolving deterministically
//!   to SAI-069 geometry plus SAI-070 parts and anchors, with
//!   domain-separated fingerprints and a reusable recipe
//!   catalog alongside the SAI-060 kinds. SAI-151 adds the
//!   bounded variant evaluator ([`procedural::batch`]): one
//!   base recipe and invocation, many named deltas, one
//!   shared-budget host operation with per-item observations
//!   and revision-bound detail handles.
//! - [`motion::rig`] (SAI-085): the typed rig layer over
//!   SAI-070 — bones naming host instances, fixed/revolute/
//!   spherical joints (prismatic only for mechanism fixtures)
//!   with explicit axes, typed swing/twist limits and rigid
//!   attachments, plus pure deterministic forward kinematics
//!   that preserves segment lengths; no second scene graph.
//! - [`motion::contact`] (SAI-087): geometric queries over
//!   physical proxies — box/capsule/sphere colliders derived
//!   from SAI-069 descriptors placed by SAI-070 affines, with
//!   deterministic signed-distance, penetration and ground
//!   contact answers; Parry is an optional feature-gated
//!   cross-check backend, never a default dependency.
//! - [`motion::clip`] (SAI-075): deterministic poses and
//!   procedural action clips over typed rigs — timed keyframe
//!   tracks sampled as a pure function of world time (no
//!   playback state), with explicit interpolation, looping
//!   and root-motion ownership, the seven standard presets
//!   (idle/walk/run/turn/look/crouch/evade) as catalog data,
//!   and explicit SAI-086 refinement of sampled poses.
//! - [`motion::physics`] (SAI-088): optional bounded Rapier
//!   simulation over SAI-085 rigs and SAI-087 colliders —
//!   fixed-step rigid bodies and joints (multibody by
//!   default, impulse compared and kept) publishing resolved
//!   states; off by default behind `rapier-backend`, with
//!   measured determinism scope and structural caps.
//! - [`motion::bake`] (SAI-089): revision-bound motion
//!   tracks — resolve physics or directed clips once into
//!   immutable bounded tracks identified by physical-input
//!   digest, then replay by pure reading (SAI-076
//!   frozen/slow/reverse sampling over stored samples);
//!   camera-only edits reuse the track, physical changes
//!   invalidate it; determinism class recorded, not assumed.
//! - [`motion::transition`] (SAI-090): explicit
//!   kinematic/dynamic ownership per interval and body —
//!   exactly-once pose/velocity handoff at boundaries with
//!   structured failures for impossible transfers,
//!   unresolved into one SAI-089 track plus a residual
//!   report (joint, ground-contact and replay residuals);
//!   includes the original stylized fall fixture.
//! - [`motion::evade_fall`] (SAI-169): one recipe for an
//!   original evade, impact and settled fall — brief intent
//!   to typed descriptor, authored clip over the existing
//!   humanoid rig, a single SAI-090 transfer at the impact
//!   (directed fallback explicitly labelled when Rapier is
//!   absent), tolerances declared before evaluation as five
//!   guide constraints over SAI-168 contact intervals, one
//!   film root with the 144/96 hold clock and SAI-149 orbit,
//!   rigid replay verification and pure-reading hand anchors
//!   with explicit planar absence.
//! - [`effects`] (SAI-172): time-aware trails and
//!   atmosphere — a typed brass/cool lighting binding with
//!   a world-clock trail and seeded sparse particles over
//!   the same SAI-169 bake, output-clock mist through the
//!   hold, pre-render budgets, separate style/time
//!   invalidations, beat evidence that keeps translucent
//!   effects unverified, and an honest NOT_RUN device-route
//!   (Hanabi candidate) declaration.
//! - [`quality_profile`] (SAI-173): native quality-profile
//!   measurement — the portable CPU path vs the optional
//!   Bevy GPU 3D path over one declared gallery workload,
//!   with per-phase latency/memory facts, capacity-bounded
//!   recommendation and a declared NOT_RUN registry; the
//!   device half lives in the spike adapter (`spike/`).
//! - [`headless_encode`] (SAI-178): bounded headless encode
//!   job binding — typed profile (range, pixel format, clock,
//!   encoder) digested into the existing job identity,
//!   hardware-device assessment that refuses software
//!   fallbacks, encoder discovery over the external ffmpeg,
//!   bounded readback slots, padded-row stripping and
//!   in-order reassembly, with the device session itself in
//!   the optional Bevy adapter (`spike/`).
//! - [`character2d`] (SAI-183): reusable 2D character
//!   pose — one original layered biped with local pivots,
//!   bounded beat tracks (neutral/anticipated/evasive),
//!   SAI-169 semantic hand anchors (`leftHand`/`rightHand`)
//!   stable by identity across shots and scales, and
//!   expression data swapped into the eye/mouth slots
//!   without touching limb keys; per-part failures with
//!   exactly one corrected-still request, session undo,
//!   and a hand-off to the SAI-179 vector pipeline.
//! - [`parallax`] (SAI-185): four procedural layers
//!   (sky 0.1, mountains 0.3, vegetation 0.6,
//!   foreground 1.2) under one seeded pan, an
//!   anchored subject with measured readability,
//!   fixed screen-space labels, per-layer scoped
//!   reseeds, a bounded framing report before
//!   preview, and one flat plate mapped to a
//!   declared plane inside a bounded viewing
//!   cone with no unseen-side or volumetric claim.
//! - [`toon`] (SAI-186): typed cartoon-ink look — three
//!   ordered light bands and a centered ink silhouette
//!   over the same baked performance, with final-pass
//!   hand re-measurement that declines certification
//!   instead of copying a neutral verdict; the GPU half
//!   lives in the spike adapter (`spike/`).
//! - [`focus`] (SAI-187): typed face-focus night preset —
//!   named face anchor in explicit metres, bounded
//!   aperture, sRGB declaration, EV exposure, HDR bloom
//!   and wet-night grade resolved before any job, with
//!   portable sharpness/halo/coverage measurement over
//!   measured frames; the device half (persistent Bevy
//!   session over 24 recorded samples) lives in the spike
//!   adapter (`spike/`), and no transport is exposed.
//! - [`drawing_holds`] (SAI-184): drawing holds on twos
//!   and threes at the full output rate — an indexed
//!   exposure track over a bounded local atlas with an
//!   independent camera track, declared anticipation,
//!   pivot squash-and-stretch and camera speed accent,
//!   run-length schedule and per-reference work
//!   estimates, replacement staleness accounting, and
//!   zero host launches per frame.
//! - [`finish_publication`] (SAI-192): the published
//!   finish-visibility evaluation — one typed request over
//!   the SAI-171 fixture (per-sample rail placements) shared
//!   by the CLI `finish` command, the `finish-visibility`
//!   MCP recipe and the TypeScript SDK, returning identical
//!   verdicts, counts, evidence keys and rejection codes on
//!   every transport.
//! - [`media_comfy`] (SAI-225): headless ComfyUI image
//!   adapter over the existing job contract — read-only
//!   loopback adoption, version-probed prompt/history API,
//!   deterministic client-id reconciliation instead of blind
//!   resubmission, scoped cancellation with no global
//!   interrupt, and verified artifact plus receipt through
//!   [`jobs`]; absence of the server degrades to a precise
//!   diagnosis, never to a base-install failure. SAI-227 adds
//!   bounded catalog discovery over the same endpoint: one
//!   pure snapshot type behind SDK, CLI (`media catalog`) and
//!   MCP search/describe under a canonical catalog revision,
//!   with separated presence axes and verbatim custom types.
//!   SAI-229 adds blueprint import and composition over the
//!   same snapshot: API prompts and visual workflows import
//!   separately with verbatim sources, expanded subgraphs and
//!   explicit refusal of unsupported frontend-only behavior,
//!   and two fragments compose through named ports under
//!   stable remapped ids with a retained dependency manifest.
//!   SAI-230 adds dependency resolution over the same
//!   seams: node mapping delegates to comfy-cli
//!   `deps-in-workflow` compared against the catalog,
//!   Python resolution delegates to `uv`, and the native
//!   lock is captured by digest into the aggregate
//!   runtime lock — never invented; incompatible pins are
//!   attributed conflicts, never silent choices.
//! - [`media_recipe`] (SAI-231): versioned media recipes over
//!   that capability — a typed descriptor (`character-portrait`
//!   v1) with separated capability identity, a declarative
//!   digest-bound plan compiled from typed inputs with the
//!   shared graph-requirements shape, readiness without
//!   installing anything, and pre-effect refusals for stale
//!   plans, missing models and unauthorized paid nodes; the
//!   same describe/plan operation publishes through the CLI,
//!   the TypeScript SDK and MCP discovery, and execution
//!   reuses the job contract unchanged.
//! - [`vector`] (SAI-179): typed vector title cards — clipped
//!   Bézier paths with gradient fill and stroke, ellipses and
//!   tracked captions over the shared film clock, planned
//!   portably (bounds, baselines, layer ids, clocks, estimated
//!   cost, reuse diffs) with no graphical dependency; the
//!   optional `vector-render` feature adds one headless CPU
//!   rasterizer ([`vector::render`]) behind the same boundary.
//! - [`media_install`] (SAI-232): private headless
//!   ComfyUI installation from a pinned, grant-bound
//!   plan — pinned comfy-cli over an explicit private
//!   workspace with a sanitized environment (no global
//!   venv, global Python or implicit recent workspace),
//!   SAI-215-shaped staged commit (version, active,
//!   history) with crash recovery, real SAI-225 probe of
//!   the staged tree, declared download/disk budgets,
//!   and the SAI-226 adapter over retained manifests.
//! - [`media_models`] (SAI-233): the shared verified
//!   model store — one immutable digest-pinned blob
//!   under the ComfyUI cache reused by compatible
//!   runtime profiles through a generated
//!   `extra_model_paths.yaml`, user-owned external
//!   models registered read-only in place, bounded
//!   resumable downloads verified before atomic
//!   publication with declared license acceptance,
//!   and a fail-closed GC dry-run/apply respecting
//!   profile bindings, project pins, live job leases
//!   and external ownership.
//! - [`media_provenance`] (SAI-239): media provenance
//!   recovery — one typed report over an inspected
//!   artifact plus its independent receipts, with every
//!   field attributed `declared` / `measured` /
//!   `observed_historical` (SAI-246: lock/provision model
//!   digests observed at capture, never a fresh
//!   measurement; SAI-254: lock environment values
//!   observed at capture likewise) / `unknown`: embedded PNG prompt/workflow metadata
//!   recovered when present (explicit `unknown` when
//!   stripped, the independent receipt still standing),
//!   requested-vs-effective workflow, versions, seed,
//!   origin refs, output digest and reported
//!   measurements, linked to the observed runtime lock
//!   and the provisioning receipt; no bitwise claim and
//!   never a cinematic approval.
//! - creative model profiles (SAI-235): one pinned
//!   manifest resolving model roles/versions, custom
//!   node-pack pins, Python requirements and recipe
//!   dependencies against that store and the exact
//!   SAI-230 platform lock, resolved offline with
//!   missing/incompatible resources reported and
//!   unknown hashes/licenses kept unknown; immutable
//!   retained revisions roll back without installs or
//!   weight loading in Rust.
//! - [`media_package`] (SAI-240): reusable creative
//!   packages for a clean agent consumer — one typed
//!   manifest binding the SAI-231 recipe, its SAI-229
//!   blueprint, the SAI-235 model lock by digest (never
//!   model bytes), a typed preview request, runtime
//!   requirements, SAI-230/235 lock references and a
//!   per-component license inventory, validated offline
//!   under bounded directory discovery with script-shaped
//!   manifest keys refused; installation runs only
//!   through the typed SAI-232/SAI-230 plan routes.
//! - [`media_update`] (SAI-234): managed ComfyUI runtime
//!   update and rollback over those seams — reconcile
//!   interrupted operations, stage the candidate
//!   separately, verify catalog and portrait-recipe smoke
//!   plus the capability diff before the shared atomic
//!   activation, preserve the previous generation (and
//!   every job bound to it), and roll back offline to a
//!   generation's exact environment references with no
//!   global interrupt and no external mutation.
//! - [`provider_lifecycle`] (SAI-226): the shared provider
//!   lifecycle contract (discover, read-only plan, verify,
//!   activate, rollback) naming the concrete SAI-214/215/216
//!   seams, with desired profiles kept separate from
//!   observed instances; the FFmpeg provider delegates to
//!   the existing scans unchanged and a future optional
//!   Media provider implements the same adapter seam.
pub mod academy;
pub mod animatic;
pub mod authorization;
pub mod budget;
pub(crate) mod calendar;
pub mod character2d;
pub mod cinematic_catalog;
pub mod cinematic_composition;
pub mod cinematic_context;
pub mod cinematic_project;
pub mod comic;
pub mod compare;
pub mod concept_sheet;
pub mod creative_proposal;
pub mod diagnose;
pub mod discovery;
pub mod drawing_holds;
pub mod effects;
pub mod film;
pub mod finish;
pub mod finish_publication;
pub mod focus;
pub mod geometry;
#[allow(clippy::useless_conversion)]
pub mod guide;
pub mod headless_encode;
pub mod jobs;
pub mod lab;
pub mod lesson;
pub mod look;
#[cfg(feature = "mcp")]
pub mod mcp;
pub mod media_comfy;
pub mod media_deps;
pub mod media_install;
pub mod media_models;
pub mod media_package;
pub mod media_provenance;
pub mod media_recipe;
pub mod media_update;
pub mod modules;
pub mod motion;
pub mod narration;
pub mod narrative_continuity;
pub mod operation;
pub mod package;
pub mod parallax;
pub mod planner;
pub mod procedural;
pub mod processing;
pub mod project;
pub mod provider_lifecycle;
pub mod publish;
pub mod quality_profile;
pub mod received;
pub mod rehearsal_exchange;
pub mod render;
pub mod request;
pub mod review;
pub mod scene;
#[cfg(feature = "opensandbox")]
pub mod codemode;
#[cfg(feature = "opensandbox")]
pub mod sandbox;
pub mod sound;
pub mod storyboard;
pub mod style;
pub mod takes;
pub mod toon;
pub mod vector;

#[cfg(test)]
mod tests;
