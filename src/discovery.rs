//! Capability-discovery registry (SAI-052): the single source of
//! truth for what this binary can do.
//!
//! Before SAI-052 the dispatchable surface existed only as a long
//! hand-written `if` chain in `src/main.rs` (English canonical names
//! plus legacy Spanish aliases since SAI-045) and, behind
//! `--features mcp`, as a hand-written tool list in `src/mcp.rs`.
//! A `capabilities` report written anywhere else would have been a
//! second, hand-maintained catalog free to drift from both.
//!
//! This module is the minimal seam both sides now consume:
//!
//! - the binary canonicalizes the invoked top-level name through
//!   [`canonical_command`] before dispatching, so legacy aliases
//!   (`sonido`, `ciego`, ...) resolve via this registry;
//! - `capabilities --json` is derived from [`COMMANDS`] and
//!   [`MCP_TOOLS`] (the MCP tools only when the `mcp` feature is on);
//! - the MCP surface derives its tool names and descriptions from
//!   [`MCP_TOOLS`], keeping only the input schemas in `mcp.rs`.
//!
//! The subcommand branches themselves stay where they were (the
//! dispatch was not rewritten); [`SubcommandSpec`] records their
//! canonical names and legacy aliases so the reported surface
//! matches the dispatchable one, and the parity tests pin registry
//! and output together.
//!
//! SAI-064 extends the same single source to the cinematic
//! surfaces: [`CINEMATIC_OPERATIONS`] records every `cinematic`
//! operation with its CLI form, whether it writes, and its MCP
//! mirror when one is advertised; [`limits_value`] is the one
//! limits vocabulary both `capabilities` and the MCP
//! `saiakera_discover` tool publish; and [`schema_values`] is the
//! one schema map both the CLI `schema` command (which only adds
//! its binary-local note types) and the MCP surface serialize.
//! No parallel catalog is maintained anywhere else.

use crate::headless_encode::CapabilityEvidence;
use serde_json::{Value, json};

/// Package (binary) name, as published by Cargo.
pub const PACKAGE_NAME: &str = env!("CARGO_PKG_NAME");
/// Package version (`CARGO_PKG_VERSION` from `Cargo.toml`).
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
/// Build revision: the git HEAD commit captured by `build.rs` at
/// build time, or `unknown` when no repository was available. It is
/// a source-provided value, never fabricated.
pub const BUILD_REVISION: &str = match option_env!("SAIAKERA_BUILD_REVISION") {
    Some(revision) => revision,
    None => "unknown",
};

/// One dispatchable suboperation of a command family.
#[derive(Debug, Clone, Copy)]
pub struct SubcommandSpec {
    /// Canonical (English) name.
    pub name: &'static str,
    /// Legacy Spanish spellings accepted by the dispatch.
    pub aliases: &'static [&'static str],
}

/// One dispatchable top-level CLI command.
#[derive(Debug, Clone, Copy)]
pub struct CommandSpec {
    /// Canonical (English) name.
    pub name: &'static str,
    /// Legacy spellings accepted by the dispatch, flags included
    /// (`--help`, `--version`).
    pub aliases: &'static [&'static str],
    /// One-line English summary for `capabilities` and onboarding.
    pub summary: &'static str,
    /// Dispatchable suboperations, empty for leaf commands.
    pub subcommands: &'static [SubcommandSpec],
}

/// Maximum bytes of one general JSON/text input document,
/// bounded before parsing (SAI-039/SAI-048). This registry is
/// the single source: the CLI reader and the MCP fixed-document
/// reader alias it, so neither surface can drift from the other.
pub const MAX_INPUT_BYTES: u64 = 16 * 1024 * 1024;
/// Maximum bytes of one MCP stdio message (one JSON-RPC line),
/// excluding the newline (SAI-048).
pub const MAX_MESSAGE_BYTES: usize = 1024 * 1024;

/// One tool of the MCP surface (only served with `--features mcp`).
#[derive(Debug, Clone, Copy)]
pub struct McpToolSpec {
    /// Tool name as negotiated in `tools/list`.
    pub name: &'static str,
    /// Description shown to the MCP client and reported by
    /// `capabilities`.
    pub description: &'static str,
    /// CLI operation this tool mirrors; its structured content
    /// is that operation's result, unchanged.
    pub mirrors: &'static str,
    /// Whether the tool only reads and computes (never writes,
    /// publishes, sends or spends). Every tool in [`MCP_TOOLS`]
    /// is read-only; the opt-in [`JOB_MCP_TOOLS`] carry their
    /// own flags. `tools/list` annotations derive from this.
    pub read_only: bool,
}

/// One `cinematic` operation of the CLI adapter, whether it
/// writes, and the MCP tool that mirrors it when one exists.
#[derive(Debug, Clone, Copy)]
pub struct CinematicOpSpec {
    /// Canonical operation name.
    pub name: &'static str,
    /// CLI form (`cinematic --context ...` and friends).
    pub cli: &'static str,
    /// One-line English summary.
    pub summary: &'static str,
    /// Whether the CLI operation writes files. Read-only
    /// operations are the only ones an MCP mirror may claim.
    pub read_only: bool,
    /// Advertised MCP tool mirroring this operation, if any.
    /// A compose preview mirrors the writing compose by
    /// computing the same document and writing nothing.
    pub mcp_tool: Option<&'static str>,
}

const BLIND_SUBCOMMANDS: &[SubcommandSpec] = &[
    SubcommandSpec {
        name: "build",
        aliases: &[],
    },
    SubcommandSpec {
        name: "rest",
        aliases: &["resto"],
    },
    SubcommandSpec {
        name: "response",
        aliases: &["respuesta"],
    },
    SubcommandSpec {
        name: "deliver",
        aliases: &["entregar"],
    },
    SubcommandSpec {
        name: "compare",
        aliases: &[],
    },
];
const STYLE_SUBCOMMANDS: &[SubcommandSpec] = &[
    SubcommandSpec {
        name: "preview",
        aliases: &[],
    },
    SubcommandSpec {
        name: "attach",
        aliases: &[],
    },
    SubcommandSpec {
        name: "compare",
        aliases: &[],
    },
];
const AUTHORIZATION_SUBCOMMANDS: &[SubcommandSpec] = &[
    SubcommandSpec {
        name: "open",
        aliases: &["abrir"],
    },
    SubcommandSpec {
        name: "authorize",
        aliases: &["autorizar"],
    },
    SubcommandSpec {
        name: "send",
        aliases: &["enviar"],
    },
    SubcommandSpec {
        name: "reconcile",
        aliases: &["conciliar"],
    },
    SubcommandSpec {
        name: "cancel",
        aliases: &["cancelar"],
    },
    SubcommandSpec {
        name: "state",
        aliases: &["estado"],
    },
];
const PROCESSING_SUBCOMMANDS: &[SubcommandSpec] = &[
    SubcommandSpec {
        name: "execute",
        aliases: &["ejecutar"],
    },
    SubcommandSpec {
        name: "state",
        aliases: &["estado"],
    },
];
/// `narration` suboperations (SAI-190): the local narration mix
/// over an existing cut (`mix`) and text-only subtitle correction
/// (`correct`, legacy: corregir).
const LESSON_SUBCOMMANDS: &[SubcommandSpec] = &[
    SubcommandSpec {
        name: "plan",
        aliases: &[],
    },
    SubcommandSpec {
        name: "cues",
        aliases: &[],
    },
    SubcommandSpec {
        name: "encode",
        aliases: &[],
    },
    SubcommandSpec {
        name: "verify",
        aliases: &[],
    },
];
const NARRATION_SUBCOMMANDS: &[SubcommandSpec] = &[
    SubcommandSpec {
        name: "mix",
        aliases: &[],
    },
    SubcommandSpec {
        name: "correct",
        aliases: &["corregir"],
    },
];
/// `job` suboperations (SAI-159): the local render-job controls
/// over the persistent jobs store. `run` executes or resumes.
const JOB_SUBCOMMANDS: &[SubcommandSpec] = &[
    SubcommandSpec {
        name: "submit",
        aliases: &["enviar"],
    },
    SubcommandSpec {
        name: "run",
        aliases: &["ejecutar"],
    },
    SubcommandSpec {
        name: "status",
        aliases: &["estado"],
    },
    SubcommandSpec {
        name: "cancel",
        aliases: &["cancelar"],
    },
];
/// `media` suboperations (SAI-225): read-only adoption doctor
/// and one headless ComfyUI image through the job store.
/// SAI-227 adds the bounded catalog door (`catalog search` /
/// `catalog describe`) over the same adopted endpoint.
const MEDIA_SUBCOMMANDS: &[SubcommandSpec] = &[
    SubcommandSpec {
        name: "doctor",
        aliases: &[],
    },
    SubcommandSpec {
        name: "image",
        aliases: &[],
    },
    SubcommandSpec {
        name: "catalog",
        aliases: &[],
    },
    SubcommandSpec {
        name: "blueprint",
        aliases: &[],
    },
    SubcommandSpec {
        name: "deps",
        aliases: &[],
    },
    SubcommandSpec {
        name: "recipe",
        aliases: &[],
    },
    SubcommandSpec {
        name: "models",
        aliases: &[],
    },
];
const RECEIVED_SUBCOMMANDS: &[SubcommandSpec] = &[
    SubcommandSpec {
        name: "import",
        aliases: &["importar"],
    },
    SubcommandSpec {
        name: "compare",
        aliases: &[],
    },
    SubcommandSpec {
        name: "classify",
        aliases: &["clasificar"],
    },
    SubcommandSpec {
        name: "reject",
        aliases: &["rechazar"],
    },
    SubcommandSpec {
        name: "viewer",
        aliases: &["visor"],
    },
    SubcommandSpec {
        name: "previous",
        aliases: &["previo"],
    },
];
const ASSEMBLY_SUBCOMMANDS: &[SubcommandSpec] = &[
    SubcommandSpec {
        name: "build",
        aliases: &[],
    },
    SubcommandSpec {
        name: "substitute",
        aliases: &["sustituir"],
    },
    SubcommandSpec {
        name: "revert",
        aliases: &["revertir"],
    },
    SubcommandSpec {
        name: "junctions",
        aliases: &["uniones"],
    },
    SubcommandSpec {
        name: "export",
        aliases: &["exportar"],
    },
];
const ENVIRONMENT_SUBCOMMANDS: &[SubcommandSpec] = &[
    SubcommandSpec {
        name: "compose",
        aliases: &["componer"],
    },
    SubcommandSpec {
        name: "export",
        aliases: &["exportar"],
    },
];

/// Every dispatchable top-level command, in reporting order. The
/// `capabilities` report is derived from this list; the binary
/// canonicalizes invoked names (and legacy aliases) through it.
pub const COMMANDS: &[CommandSpec] = &[
    CommandSpec {
        name: "version",
        aliases: &["--version", "-V"],
        summary: "Print the package version and build revision",
        subcommands: &[],
    },
    CommandSpec {
        name: "capabilities",
        aliases: &[],
        summary: "List the dispatchable commands (and MCP tools, when the mcp feature is on) derived from the command registry",
        subcommands: &[],
    },
    CommandSpec {
        name: "doctor",
        aliases: &[],
        summary: "Report read-only environment checks (binary, ffmpeg/ffprobe, MCP configuration, disk space) with no side effects; --for GUIDE.mp4 [--verify] also verifies the exact guide encoder (and, with --verify, a tiny synthetic encode in private temporary storage, removed on exit)",
        subcommands: &[],
    },
    CommandSpec {
        name: "init",
        aliases: &[],
        summary: "Create a new project directory from an embedded template (no source checkout needed)",
        subcommands: &[],
    },
    CommandSpec {
        name: "demo",
        aliases: &[],
        summary: "Run the embedded Puerto and two-view examples into a new output directory, declaring any step that cannot run (guide video without ffmpeg) instead of faking it",
        subcommands: &[],
    },
    CommandSpec {
        name: "cinematic",
        aliases: &[],
        summary: "Compose a cinematic project, inspect context, check declared continuity and preview reversible proposals",
        subcommands: &[],
    },
    CommandSpec {
        name: "schema",
        aliases: &[],
        summary: "Print the JSON Schemas of the public data contracts",
        subcommands: &[],
    },
    CommandSpec {
        name: "mcp",
        aliases: &[],
        summary: "Serve the local MCP surface over stdio (only with --features mcp)",
        subcommands: &[],
    },
    CommandSpec {
        name: "help",
        aliases: &["--help", "-h"],
        summary: "Print the CLI help text",
        subcommands: &[],
    },
    CommandSpec {
        name: "film",
        aliases: &[],
        summary: "Report a Film document's assembly (shots, cuts, verdict); does not accept a modules Assembly scene",
        subcommands: &[],
    },
    CommandSpec {
        name: "guide",
        aliases: &[],
        summary: "Encode the guide video, optionally with its sound sidecar track",
        subcommands: &[],
    },
    CommandSpec {
        name: "sound",
        aliases: &["sonido"],
        summary: "Publish a guide WAV track with exact mark onsets (legacy: sonido)",
        subcommands: &[],
    },
    CommandSpec {
        name: "narration",
        aliases: &[],
        summary: "Mix local narration and pulses over an existing cut and export a synchronized WebVTT sidecar (mix, correct)",
        subcommands: NARRATION_SUBCOMMANDS,
    },
    CommandSpec {
        name: "lesson",
        aliases: &[],
        summary: "Plan, export cues, encode and verify the 60 s narrated Kubernetes Service lesson from one typed brief (plan, cues, encode, verify)",
        subcommands: LESSON_SUBCOMMANDS,
    },
    CommandSpec {
        name: "modules",
        aliases: &["modulos"],
        summary: "Measure a modules Assembly scene, preview it, or render its rehearsal MP4; does not check Film packages or briefs (legacy: modulos)",
        subcommands: &[],
    },
    CommandSpec {
        name: "frame",
        aliases: &[],
        summary: "Query one frame of a Film document (shot-clock placement); does not resolve a modules Assembly",
        subcommands: &[],
    },
    CommandSpec {
        name: "clock-range",
        aliases: &[],
        summary: "Read a bounded montage range of a Film document's clock (montage, local and world indices plus declared pauses) in one call, drawing nothing",
        subcommands: &[],
    },
    CommandSpec {
        name: "repair",
        aliases: &[],
        summary: "Propose a camera repair patch for a shot",
        subcommands: &[],
    },
    CommandSpec {
        name: "check-film",
        aliases: &[],
        summary: "Verify a repair patch against a film",
        subcommands: &[],
    },
    CommandSpec {
        name: "accept",
        aliases: &[],
        summary: "Save a verified proposal as a take in the local store",
        subcommands: &[],
    },
    CommandSpec {
        name: "takes",
        aliases: &[],
        summary: "List the takes of the local store",
        subcommands: &[],
    },
    CommandSpec {
        name: "open-take",
        aliases: &[],
        summary: "Reopen a saved take and recheck it",
        subcommands: &[],
    },
    CommandSpec {
        name: "select",
        aliases: &[],
        summary: "Select a take (or --original) in the local store",
        subcommands: &[],
    },
    CommandSpec {
        name: "diagnose",
        aliases: &[],
        summary: "Compact diagnosis of a brief with an optional patch (first failure, frame detail)",
        subcommands: &[],
    },
    CommandSpec {
        name: "compare",
        aliases: &[],
        summary: "Compare camera yaw alternatives against director goals in one bounded request (JSON file or stdin with -)",
        subcommands: &[],
    },
    CommandSpec {
        name: "review",
        aliases: &[],
        summary: "Select the decisive review stills of a take and preview a reversible camera correction in one bounded request (JSON file or stdin with -)",
        subcommands: &[],
    },
    CommandSpec {
        name: "storyboard",
        aliases: &[],
        summary: "Arrange the decisive review events as an editable eight-panel storyboard and export its printable page in one bounded request (JSON file or stdin with -)",
        subcommands: &[],
    },
    CommandSpec {
        name: "animatic",
        aliases: &[],
        summary: "Publish the validated animatic range manifest of a storyboard, or encode its held stills as a labelled animatic movie with zero new scene renders (JSON file or stdin with -)",
        subcommands: &[],
    },
    CommandSpec {
        name: "comic",
        aliases: &[],
        summary: "Lay out two comic pages over a storyboard with anchored dialogue tails, protected faces and an ordered transcript, or export the self-contained pages (JSON file or stdin with -)",
        subcommands: &[],
    },
    CommandSpec {
        name: "finish",
        aliases: &[],
        summary: "Measure whether the native finish changes subject visibility at the same shot samples (rail fixture placements as JSON file or stdin with -): verdicts, counts, full evidence keys and the Director summary in one bounded report",
        subcommands: &[],
    },
    CommandSpec {
        name: "package",
        aliases: &[],
        summary: "Create or validate a sealed Film package (guide, key images, hashes); Film evidence only, it does not check a modules rehearsal",
        subcommands: &[],
    },
    CommandSpec {
        name: "note",
        aliases: &[],
        summary: "Turn a director's note into bounded, verified camera options",
        subcommands: &[],
    },
    CommandSpec {
        name: "glb",
        aliases: &[],
        summary: "Measure a declared subject (box or self-contained GLB), optionally at a sampled instant",
        subcommands: &[],
    },
    CommandSpec {
        name: "blind",
        aliases: &["ciego"],
        summary: "Run the blind protocol over a rehearsal (legacy: ciego)",
        subcommands: BLIND_SUBCOMMANDS,
    },
    CommandSpec {
        name: "style",
        aliases: &["estilo"],
        summary: "Preview, attach or compare declared visual appearance (legacy: estilo)",
        subcommands: STYLE_SUBCOMMANDS,
    },
    CommandSpec {
        name: "request",
        aliases: &["peticion"],
        summary: "Prepare a request plan against a provider catalogue (legacy: peticion)",
        subcommands: &[],
    },
    CommandSpec {
        name: "budget",
        aliases: &["presupuesto"],
        summary: "Evaluate a budget offer against a request (legacy: presupuesto)",
        subcommands: &[],
    },
    CommandSpec {
        name: "authorization",
        aliases: &["autorizacion"],
        summary: "Manage a local (simulated) spending authorization ledger (legacy: autorizacion)",
        subcommands: AUTHORIZATION_SUBCOMMANDS,
    },
    CommandSpec {
        name: "processing",
        aliases: &["tramite"],
        summary: "Execute or inspect a declared processing with a simulated provider (legacy: tramite)",
        subcommands: PROCESSING_SUBCOMMANDS,
    },
    CommandSpec {
        name: "job",
        aliases: &["trabajo"],
        summary: "Submit, run or resume, inspect and cancel local render jobs without duplicating work (legacy: trabajo)",
        subcommands: JOB_SUBCOMMANDS,
    },
    CommandSpec {
        name: "media",
        aliases: &[],
        summary: "Adopt a local ComfyUI endpoint read-only, discover its node and model catalog in bounded pages, validate composed prompt graphs against the catalog revision without executing, import API/visual blueprints with preserved sources and expanded subgraphs, compose two fragments through explicit ports, resolve workflow dependencies by delegating node mapping to comfy-cli and Python resolution to uv into a native-lock-referenced aggregate lock, run versioned media recipes (typed descriptor and readiness, declarative digest-bound plan, gated execution) over that capability, and render headless images through the existing job contract (doctor, image, catalog search, catalog describe, prompt validate, blueprint import, blueprint compose, deps plan, deps lock, recipe describe, recipe plan, recipe run, models plan, models download, models register-external, models bind, models unbind, models map, models status, models gc, profiles resolve, profiles save, profiles rollback, profiles active)",
        subcommands: MEDIA_SUBCOMMANDS,
    },
    CommandSpec {
        name: "received",
        aliases: &["recibida"],
        summary: "Import, compare, classify, reject or inspect a received take (legacy: recibida)",
        subcommands: RECEIVED_SUBCOMMANDS,
    },
    CommandSpec {
        name: "assembly",
        aliases: &["montaje"],
        summary: "Build, substitute, revert, review junctions or export an assembly (legacy: montaje)",
        subcommands: ASSEMBLY_SUBCOMMANDS,
    },
    CommandSpec {
        name: "environment",
        aliases: &["entorno"],
        summary: "Compose a new background keeping the interior, or export a composition (legacy: entorno)",
        subcommands: ENVIRONMENT_SUBCOMMANDS,
    },
    CommandSpec {
        name: "inspect",
        aliases: &[],
        summary: "Evaluate a brief's base shot (pass/fail per rule)",
        subcommands: &[],
    },
    CommandSpec {
        name: "plan",
        aliases: &[],
        summary: "Plan a camera patch that satisfies a brief",
        subcommands: &[],
    },
    CommandSpec {
        name: "check",
        aliases: &[],
        summary: "Check a patch against a brief",
        subcommands: &[],
    },
    CommandSpec {
        name: "lab",
        aliases: &[],
        summary: "Write the HTML rehearsal sheet, compare two report revisions with --compare, or write the Director View with --director",
        subcommands: &[],
    },
    CommandSpec {
        name: "still",
        aliases: &[],
        summary: "Render one frame of a brief as JPEG to stdout",
        subcommands: &[],
    },
    CommandSpec {
        name: "rgb",
        aliases: &[],
        summary: "Stream the raw RGB frames of a brief to stdout",
        subcommands: &[],
    },
];

/// Every `cinematic` operation, in adapter order (SAI-064).
/// `capabilities` reports this list; the parity tests pin each
/// advertised MCP mirror to a tool in [`MCP_TOOLS`] and each
/// read-only MCP mirror to a read-only operation (the compose
/// preview computes the writing compose's document and writes
/// nothing, so its result agrees with the file the CLI writes).
pub const CINEMATIC_OPERATIONS: &[CinematicOpSpec] = &[
    CinematicOpSpec {
        name: "compose",
        cli: "cinematic PROJECT.json COMPOSITION.json OUTPUT.json",
        summary: "Compose catalog and composition into a rehearsal document written to OUTPUT.json",
        read_only: false,
        mcp_tool: Some("saiakera_cinematic_compose_preview"),
    },
    CinematicOpSpec {
        name: "context",
        cli: "cinematic --context PROJECT.json COMPOSITION.json",
        summary: "Revision-bound project context: coverage, missing references and provenance",
        read_only: true,
        mcp_tool: Some("saiakera_cinematic_context"),
    },
    CinematicOpSpec {
        name: "impact",
        cli: "cinematic --impact PROJECT.json COMPOSITION.json TARGET [--scope=...] [--max-depth=N] [--max-nodes=N]",
        summary: "Scoped impact of a catalog or composition node over the derived graph",
        read_only: true,
        mcp_tool: Some("saiakera_cinematic_impact"),
    },
    CinematicOpSpec {
        name: "continuity",
        cli: "cinematic --continuity TIMELINE.json",
        summary: "Declared narrative and spatial continuity diagnostics for a timeline",
        read_only: true,
        mcp_tool: Some("saiakera_cinematic_continuity"),
    },
    CinematicOpSpec {
        name: "propose",
        cli: "cinematic --propose BEFORE.json AFTER.json INTENT",
        summary: "Build a reversible, revision-bound proposal from two documents",
        read_only: true,
        mcp_tool: None,
    },
    CinematicOpSpec {
        name: "preview-proposal",
        cli: "cinematic --preview-proposal CURRENT.json PROPOSAL.json",
        summary: "Preview a proposal against the current document, returning the candidate",
        read_only: true,
        mcp_tool: Some("saiakera_cinematic_preview_proposal"),
    },
    CinematicOpSpec {
        name: "reverse-proposal",
        cli: "cinematic --reverse-proposal PROPOSAL.json",
        summary: "Reverse a proposal (after back to before) with the same binding",
        read_only: true,
        mcp_tool: None,
    },
    CinematicOpSpec {
        name: "catalog-folder",
        cli: "cinematic --catalog-folder DIR COMPOSITION.json OUTPUT.json",
        summary: "Compose from a folder catalog and write the rehearsal document",
        read_only: false,
        mcp_tool: None,
    },
    CinematicOpSpec {
        name: "academy",
        cli: "cinematic --academy DIR",
        summary: "Export the embedded academy assets into DIR",
        read_only: false,
        mcp_tool: None,
    },
];

/// The MCP tools, in `tools/list` order. Served only in builds with
/// the `mcp` feature; `mcp.rs` derives its names and descriptions
/// from here (the input schemas stay with the serving code).
/// SAI-064 appends the read-only cinematic mirrors at the end, so
/// the pre-existing prefix of `tools/list` is unchanged.
pub const MCP_TOOLS: &[McpToolSpec] = &[
    McpToolSpec {
        name: "saiakera_discover",
        description: "Discover the project fixed by the host: scene and film, their revisions, the selected take and the saiakera schema schemas; with topic, a compact shortlist of at most five operations, with describe, one operation's inputs, outputs, units, limits, effects and errors, with projection film, the bounded (2048-byte) current film revision and selected take a clock-range call needs, without the full schema sweep, and with comfy_catalog_search or comfy_catalog_describe, one bounded paginated page or one card of the host-adopted local ComfyUI node/model catalog under its catalog revision (declared, observed, installed, obtainable, compatible, verified and authorized stay separate; unknown custom types are preserved verbatim), and with comfy_recipe_describe or comfy_recipe_plan, the versioned media-recipe descriptor with runtime requirements and readiness or a compiled declarative recipe plan over the host-fixed adopted endpoint (the comfy-image capability stays distinct from the recipe; execution stays on the CLI/SDK job transports), and with media_provenance, the bounded attributed provenance summary by emitted reference (host-fixed candidate digests from topic provenance_digests, job:<job_id>:<digest> handles and candidate:<candidate_id> references resolved at call time against host-fixed stores, so artifacts produced during the session inspect without reconfiguring; SAI-247/255; measured, declared, observed_historical and unknown stay separate, never approval, never a client-supplied path; absent any host-fixed candidate or store the operation is unavailable). Read-only.",
        mirrors: "capabilities + schema",
        read_only: true,
    },
    McpToolSpec {
        name: "saiakera_diagnose",
        description: "Compact diagnosis of the fixed scene (mirror of diagnose): verdict, first failure and queried frame. With end_cm and base_revision it evaluates the proposal like the CLI patch.",
        mirrors: "diagnose",
        read_only: true,
    },
    McpToolSpec {
        name: "saiakera_film_report",
        description: "Report of the effectively selected assembly (mirror of film): shots, cuts and verdict with its first failure. Read-only.",
        mirrors: "film",
        read_only: true,
    },
    McpToolSpec {
        name: "saiakera_repair",
        description: "Proposes a camera repair for a shot (mirror of repair): returns candidates and proposed patch without writing the film.",
        mirrors: "repair",
        read_only: true,
    },
    McpToolSpec {
        name: "saiakera_check_film",
        description: "Verifies a repair patch (mirror of check-film) via the independent route, writing nothing. The patch travels as data.",
        mirrors: "check-film",
        read_only: true,
    },
    McpToolSpec {
        name: "saiakera_list_takes",
        description: "Lists the fixed store's takes and which is selected (mirror of takes). Read-only.",
        mirrors: "takes",
        read_only: true,
    },
    McpToolSpec {
        name: "saiakera_open_take",
        description: "Reopens a take by its identifier (mirror of open-take): rebuilds the assembly and rechecks what was saved on acceptance. Read-only.",
        mirrors: "open-take",
        read_only: true,
    },
    McpToolSpec {
        name: "saiakera_read_frame",
        description: "Reads the authorized frame as a JPEG image: in scene, the CLI still; in film, a frame of the selected assembly (original or take), requiring its current revision. Never accepts paths.",
        mirrors: "still / frame",
        read_only: true,
    },
    McpToolSpec {
        name: "saiakera_read_clock_range",
        description: "Reads a bounded montage range [start, end) of the selected film's clock in one call (mirror of clock-range): ordered montage, shot, local and world indices plus the declared pauses intersecting the range, with no image drawn. Requires the effective selected revision. Read-only.",
        mirrors: "clock-range",
        read_only: true,
    },
    McpToolSpec {
        name: "saiakera_cinematic_context",
        description: "Revision-bound context of the host-fixed catalog and composition (mirror of cinematic --context): coverage, missing references and provenance. Read-only; documents are fixed by the host inside the root.",
        mirrors: "cinematic --context",
        read_only: true,
    },
    McpToolSpec {
        name: "saiakera_cinematic_impact",
        description: "Scoped impact of a target node over the host-fixed catalog and composition (mirror of cinematic --impact), with the same scope syntax and traversal caps. Read-only.",
        mirrors: "cinematic --impact",
        read_only: true,
    },
    McpToolSpec {
        name: "saiakera_cinematic_continuity",
        description: "Declared continuity diagnostics of the host-fixed timeline (mirror of cinematic --continuity): scope, diagnostics, conflict and visual_validation not_run. Read-only.",
        mirrors: "cinematic --continuity",
        read_only: true,
    },
    McpToolSpec {
        name: "saiakera_cinematic_compose_preview",
        description: "Compose the host-fixed catalog and composition and return the rehearsal document the CLI compose would write, without writing it (preview of cinematic PROJECT COMPOSITION OUTPUT). Read-only.",
        mirrors: "cinematic PROJECT COMPOSITION OUTPUT",
        read_only: true,
    },
    McpToolSpec {
        name: "saiakera_cinematic_preview_proposal",
        description: "Preview a reversible proposal against the current document (mirror of cinematic --preview-proposal): returns the candidate document. Current and proposal travel as data, never as paths; writes and approves nothing. Read-only.",
        mirrors: "cinematic --preview-proposal",
        read_only: true,
    },
    // SAI-156: the one recipe door, appended after the
    // pre-existing fourteen so the baseline prefix of
    // `tools/list` is unchanged. Every reviewed recipe
    // (compare, review, inspect) runs through this single
    // tool by typed id; adding a recipe changes only the
    // [`RECIPES`] discovery data, never this list.
    McpToolSpec {
        name: "saiakera_run_recipe",
        description: "Run one reviewed shot recipe by typed id over typed arguments, never program text: orrery-compare finds intent-aware camera takes with zero encoded images, orrery-review previews decisive still references, orrery-inspect resolves one retained detail or still reference without redrawing, and evade-and-fall plans the installed rooftop evade, impact and settled fall with zero encoded images. Current and plan travel as data, never as paths; commits and approves nothing. Read-only.",
        mirrors: "compare / review recipes",
        read_only: true,
    },
];

/// The opt-in local render-job tools (SAI-159), in `tools/list`
/// order for the separately enabled jobs endpoint. They are
/// deliberately **not** part of [`MCP_TOOLS`]: the read-only
/// server's advertised surface stays read-only, and these
/// tools appear only when the host enabled the jobs endpoint
/// at startup (`mcp --jobs DIR`). `submit` and `cancel` write
/// the local jobs store; `status` only reads it. Each mirrors
/// the CLI `job` subcommand of the same name.
pub const JOB_MCP_TOOLS: &[McpToolSpec] = &[
    McpToolSpec {
        name: "saiakera_job_submit",
        description: "Submit a local render job intention (mirror of job submit --run): binds base revision, backend, input digest and quota to one stable job id, runs it locally to completion and returns its status, artifact handle and publication receipt. Replaying the same intention returns the existing job; a changed input under the same idempotency key conflicts. Only on the host-enabled jobs endpoint; never a remote or paid call.",
        mirrors: "job submit",
        read_only: false,
    },
    McpToolSpec {
        name: "saiakera_job_status",
        description: "Status of a local render job by id (mirror of job status): state (accepted, running, unknown, cancelled, failed, complete), bound intention fields, fencing generation and draft/handle evidence. Read-only.",
        mirrors: "job status",
        read_only: true,
    },
    McpToolSpec {
        name: "saiakera_job_cancel",
        description: "Explicitly cancel a local render job by id (mirror of job cancel): repeated cancellation is a safe no-op and a completed job keeps its artifact. Only on the host-enabled jobs endpoint with the cancel action granted.",
        mirrors: "job cancel",
        read_only: false,
    },
];

/// Names of the opt-in job tools, in advertised order.
pub fn job_mcp_tool_names() -> Vec<&'static str> {
    JOB_MCP_TOOLS.iter().map(|tool| tool.name).collect()
}

/// The registry entry for a canonical name or a legacy alias.
pub fn lookup_command(name: &str) -> Option<&'static CommandSpec> {
    COMMANDS
        .iter()
        .find(|spec| spec.name == name || spec.aliases.contains(&name))
}

/// The canonical name for an invoked top-level name or legacy
/// alias, or `None` when the registry does not dispatch it.
pub fn canonical_command(name: &str) -> Option<&'static str> {
    lookup_command(name).map(|spec| spec.name)
}

/// Canonical names of every dispatchable command, in registry order.
pub fn command_names() -> Vec<&'static str> {
    COMMANDS.iter().map(|spec| spec.name).collect()
}

/// Names of the MCP tools declared by the registry, in
/// `tools/list` order. Meaningful for serving only in `mcp`
/// feature builds; `capabilities` reports them iff the feature
/// that compiled this library is on.
pub fn mcp_tool_names() -> Vec<&'static str> {
    MCP_TOOLS.iter().map(|tool| tool.name).collect()
}

/// Whether this build serves the MCP surface.
pub const MCP_FEATURE_ENABLED: bool = cfg!(feature = "mcp");

/// Whether this build compiled the headless vector rasterizer
/// (SAI-213): the `vector-render` feature gate, read from the
/// actual compilation. A binary built without it still plans
/// lessons and exports cues, but every lesson encode refuses
/// with the shared `device_unavailable` code; this constant is
/// how shared discovery says so before any font or encoder is
/// probed.
pub const VECTOR_RENDER_FEATURE_ENABLED: bool = cfg!(feature = "vector-render");

/// Operation key of the lesson encode readiness assessment
/// (SAI-213): the `doctor --for lesson.encode` question —
/// can this installed build rasterize and encode the lesson?
pub const LESSON_ENCODE_OPERATION: &str = "lesson.encode";

/// Schema of the lesson encode doctor assessment (SAI-213).
pub const LESSON_DOCTOR_SCHEMA: &str = "saiakera.lesson-doctor.v1";
/// Doctor check code: the compiled `vector-render` build support.
pub const LESSON_BUILD_CHECK: &str = "lesson_build_support";
/// Doctor check code: the local font the encode rasterizes with.
pub const LESSON_FONT_CHECK: &str = "lesson_font";
/// Doctor check code: the exact libx264 encoder the encode needs.
pub const LESSON_ENCODER_CHECK: &str = "lesson_encoder";
/// Doctor reason: no font file was supplied or found (SAI-213).
/// The value is the shared vector `missing_font` code the
/// encode itself refuses with, so doctor and encode agree.
pub const LESSON_FONT_MISSING: &str = "missing_font";
/// Doctor reason: a font file is present but its bytes do not
/// parse as a usable TrueType/OpenType face (SAI-213).
pub const LESSON_FONT_UNUSABLE: &str = "font_unusable";

/// What the caller learned about the lesson font (SAI-213):
/// `Missing` when no file backs the declared font id,
/// `Unusable` when bytes are present but do not parse or carry
/// no usable glyphs, `Usable` only after a real parse. The
/// doctor assessment keeps the three apart so an absent font
/// stays its own actionable failure instead of being folded
/// into the build or encoder verdicts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LessonFontState {
    /// A local font parsed and measured successfully.
    Usable,
    /// No font file is present for the encode.
    Missing,
    /// A font file is present but broken or unusable.
    Unusable,
}

impl LessonFontState {
    fn as_str(self) -> &'static str {
        match self {
            Self::Usable => "usable",
            Self::Missing => "missing",
            Self::Unusable => "unusable",
        }
    }
}

/// Stable `version --json` report (`saiakera.version.v1`).
pub fn version_value() -> Value {
    json!({
        "schema": "saiakera.version.v1",
        "name": PACKAGE_NAME,
        "version": VERSION,
        "build_revision": BUILD_REVISION,
    })
}

/// One-line plain version: `saiakera 0.1.0 (<revision>)`, with the
/// parenthetical omitted when the revision is `unknown`.
pub fn plain_version() -> String {
    if BUILD_REVISION == "unknown" {
        format!("{PACKAGE_NAME} {VERSION}")
    } else {
        format!("{PACKAGE_NAME} {VERSION} ({BUILD_REVISION})")
    }
}

/// The one limits and stable-error-code vocabulary (SAI-064),
/// derived from the constants that enforce each bound. Both
/// `capabilities --json` and the MCP `saiakera_discover` tool
/// publish this exact object, so a client can check that CLI
/// and MCP agree on results and limits before calling anything.
pub fn limits_value() -> Value {
    let mut value = json!({
        "max_input_bytes": MAX_INPUT_BYTES,
        "max_document_bytes": MAX_INPUT_BYTES,
        "max_message_bytes": MAX_MESSAGE_BYTES,
        "operation_budget_frames": crate::operation::DEFAULT_OPERATION_BUDGET,
        "operation_parent_calls": crate::operation::DEFAULT_PARENT_CALLS,
        "operation_parent_variants": crate::operation::DEFAULT_PARENT_VARIANTS,
        "operation_parent_pixels": crate::operation::DEFAULT_PARENT_PIXELS,
        "operation_parent_result_bytes": crate::operation::DEFAULT_PARENT_RESULT_BYTES,
        "operation_parent_time_ms": crate::operation::DEFAULT_PARENT_TIME.as_millis() as u64,
        "operation_deadline_exceeded_code": crate::operation::OPERATION_DEADLINE_EXCEEDED,
        "clock_range_max_frames": crate::film::MAX_CLOCK_RANGE_FRAMES,
        "cinematic_document_bytes": crate::cinematic_composition::MAX_DOCUMENT_BYTES,
        "cinematic_max_placements": crate::cinematic_composition::MAX_PLACEMENTS,
        "context_default_max_depth": crate::cinematic_context::DEFAULT_MAX_DEPTH,
        "context_default_max_nodes": crate::cinematic_context::DEFAULT_MAX_NODES,
        "continuity_max_scenes": crate::narrative_continuity::MAX_SCENES,
        "continuity_max_actors_per_scene": crate::narrative_continuity::MAX_ACTORS_PER_SCENE,
        "proposal_max_bytes": crate::creative_proposal::MAX_PROPOSAL_BYTES,
        "proposal_max_diff_paths": crate::creative_proposal::MAX_DIFF_PATHS,
        "message_too_large_code": "message_too_large",
        "input_too_large_code": "input_too_large",
        "operation_cancelled_code": crate::operation::OPERATION_CANCELLED,
        "operation_budget_exceeded_code": crate::operation::OPERATION_BUDGET_EXCEEDED,
        "stale_context_code": crate::cinematic_context::STALE_CONTEXT,
        "ambiguous_reference_code": crate::cinematic_context::AMBIGUOUS_REFERENCE,
        "invalid_scope_code": crate::cinematic_context::INVALID_SCOPE,
        "traversal_bound_exceeded_code": crate::cinematic_context::TRAVERSAL_BOUND_EXCEEDED,
        "articulation_max_bones": crate::motion::rig::MAX_BONES,
        "articulation_max_frames_per_second": crate::modules::MAX_FRAMES_PER_SECOND,
        "invalid_rig_code": crate::motion::rig::INVALID_RIG,
        "invalid_clip_code": crate::motion::clip::INVALID_CLIP,
        "invalid_bake_code": crate::motion::bake::INVALID_BAKE,
        "stale_proposal_code": crate::creative_proposal::STALE_PROPOSAL,
        "invalid_proposal_code": crate::creative_proposal::INVALID_PROPOSAL,
        "invalid_timeline_code": crate::narrative_continuity::INVALID_TIMELINE,
    });
    // SAI-179 vector vocabulary, inserted after the macro:
    // limits_value's json! is already at the macro recursion
    // limit, and these keys must not push it over.
    let obj = value
        .as_object_mut()
        .expect("limits serialize as an object");
    for (key, v) in [
        ("vector_schema", json!(crate::vector::SCHEMA)),
        ("vector_max_layers", json!(crate::vector::MAX_LAYERS)),
        ("vector_max_groups", json!(crate::vector::MAX_GROUPS)),
        (
            "vector_max_path_commands",
            json!(crate::vector::MAX_PATH_COMMANDS),
        ),
        (
            "vector_max_text_chars",
            json!(crate::vector::MAX_TEXT_CHARS),
        ),
        ("vector_max_frames", json!(crate::vector::MAX_FRAMES)),
        (
            "invalid_vector_recipe_code",
            json!(crate::vector::INVALID_VECTOR_RECIPE),
        ),
        ("cyclic_group_code", json!(crate::vector::CYCLIC_GROUP)),
        (
            "incompatible_topology_code",
            json!(crate::vector::INCOMPATIBLE_TOPOLOGY),
        ),
        (
            "subdivision_limit_code",
            json!(crate::vector::SUBDIVISION_LIMIT_EXCEEDED),
        ),
        ("missing_font_code", json!(crate::vector::MISSING_FONT)),
        ("missing_glyph_code", json!(crate::vector::MISSING_GLYPH)),
        (
            "device_unavailable_code",
            json!(crate::vector::DEVICE_UNAVAILABLE),
        ),
        // SAI-156 recipe transport caps and codes, from the
        // constants that enforce them.
        (
            "recipe_compare_compact_max_bytes",
            json!(RECIPE_COMPARE_COMPACT_MAX_BYTES),
        ),
        (
            "recipe_review_compact_max_bytes",
            json!(RECIPE_REVIEW_COMPACT_MAX_BYTES),
        ),
        (
            "recipe_evade_compact_max_bytes",
            json!(RECIPE_EVADE_COMPACT_MAX_BYTES),
        ),
        (
            "recipe_concept_compact_max_bytes",
            json!(RECIPE_CONCEPT_COMPACT_MAX_BYTES),
        ),
        (
            "recipe_character2d_compact_max_bytes",
            json!(RECIPE_CHARACTER2D_COMPACT_MAX_BYTES),
        ),
        (
            "recipe_drawing_holds_compact_max_bytes",
            json!(RECIPE_DRAWING_HOLDS_COMPACT_MAX_BYTES),
        ),
        (
            "recipe_parallax_compact_max_bytes",
            json!(RECIPE_PARALLAX_COMPACT_MAX_BYTES),
        ),
        // SAI-192 finish-visibility publication caps, from
        // the constants that enforce them.
        (
            "recipe_finish_compact_max_bytes",
            json!(RECIPE_FINISH_COMPACT_MAX_BYTES),
        ),
        (
            "finish_max_samples",
            json!(crate::finish_publication::MAX_FINISH_SAMPLES),
        ),
        (
            "recipe_lesson_compact_max_bytes",
            json!(RECIPE_LESSON_COMPACT_MAX_BYTES),
        ),
        (
            "recipe_toon_compact_max_bytes",
            json!(RECIPE_TOON_COMPACT_MAX_BYTES),
        ),
        ("recipe_detail_max_bytes", json!(RECIPE_DETAIL_MAX_BYTES)),
        (
            "recipe_text_fallback_max_bytes",
            json!(RECIPE_TEXT_FALLBACK_MAX_BYTES),
        ),
        ("unknown_recipe_code", json!(UNKNOWN_RECIPE)),
        (
            "program_text_not_allowed_code",
            json!(PROGRAM_TEXT_NOT_ALLOWED),
        ),
        ("result_too_large_code", json!(RESULT_TOO_LARGE)),
        ("foreign_reference_code", json!(FOREIGN_REFERENCE)),
        ("no_retained_result_code", json!(NO_RETAINED_RESULT)),
        // SAI-213: whether this compilation can rasterize a
        // lesson at all, and the doctor operation key that
        // asks the ordered build/font/encoder question.
        (
            "vector_render_feature_enabled",
            json!(VECTOR_RENDER_FEATURE_ENABLED),
        ),
        ("lesson_encode_operation", json!(LESSON_ENCODE_OPERATION)),
        // SAI-231 media-recipe vocabulary, from the constants
        // that enforce it (capability stays distinct from recipe).
        (
            "comfy_media_recipe_schema",
            json!(crate::media_recipe::COMFY_MEDIA_RECIPE_SCHEMA),
        ),
        (
            "comfy_recipe_plan_schema",
            json!(crate::media_recipe::COMFY_RECIPE_PLAN_SCHEMA),
        ),
        (
            "comfy_recipe_stale_plan_code",
            json!(crate::media_recipe::COMFY_RECIPE_STALE_PLAN),
        ),
        (
            "comfy_recipe_paid_unauthorized_code",
            json!(crate::media_recipe::COMFY_RECIPE_PAID_UNAUTHORIZED),
        ),
        (
            "comfy_recipe_unknown_code",
            json!(crate::media_recipe::COMFY_RECIPE_UNKNOWN),
        ),
        (
            "comfy_recipe_invalid_request_code",
            json!(crate::media_recipe::COMFY_RECIPE_INVALID_REQUEST),
        ),
        // SAI-267 media validation bounds, from the constants
        // that enforce them (the SDK generates its mirrored
        // constants from these keys; see generate-types.mjs).
        // The executable seed max is deliberately absent:
        // it is already published as the job schema's seed
        // `maximum`, the canonical contract the generator
        // reads for it.
        (
            "comfy_image_min_dimension_px",
            json!(crate::jobs::MEDIA_MIN_DIMENSION_PX),
        ),
        (
            "comfy_image_max_dimension_px",
            json!(crate::jobs::MEDIA_MAX_DIMENSION_PX),
        ),
        ("comfy_cfg_min", json!(crate::media_comfy::COMFY_CFG_MIN)),
        ("comfy_cfg_max", json!(crate::media_comfy::COMFY_CFG_MAX)),
        // SAI-247 media-provenance vocabulary, from the
        // constants that enforce it (the granted surfaces
        // publish only the bounded summary, never the full
        // report unbounded).
        (
            "media_provenance_summary_schema",
            json!(crate::media_provenance::PROVENANCE_SURFACE_SCHEMA),
        ),
        (
            "media_provenance_surface_max_bytes",
            json!(crate::media_provenance::PROVENANCE_SURFACE_MAX_BYTES),
        ),
        (
            "provenance_foreign_reference_code",
            json!(crate::media_provenance::PROV_FOREIGN_REFERENCE),
        ),
        (
            "provenance_stale_reference_code",
            json!(crate::media_provenance::PROV_STALE_REFERENCE),
        ),
        (
            "provenance_unavailable_code",
            json!(crate::media_provenance::PROV_UNAVAILABLE),
        ),
        (
            "provenance_candidate_max_count",
            json!(crate::media_provenance::MAX_GRANTED_CANDIDATES),
        ),
    ] {
        obj.insert(key.to_string(), v);
    }
    value
}

/// The one schema map of the public data contracts (SAI-064):
/// every library type both surfaces publish. The CLI `schema`
/// command merges its binary-local note types over this map, so
/// every key shared with the MCP surface serializes identically
/// on both. Legacy Spanish keys keep their published spellings.
pub fn schema_values() -> serde_json::Map<String, Value> {
    use crate::diagnose;
    use crate::film::{self, Film, FilmPatch};
    use crate::planner::{Brief, Patch};
    use crate::{authorization, budget, modules, package, processing, request, style, takes};
    let mut schemas = serde_json::Map::new();
    let mut insert = |name: &str, value: Value| {
        schemas.insert(name.to_string(), value);
    };
    macro_rules! schema {
        ($name:literal, $ty:ty) => {
            insert(
                $name,
                serde_json::to_value(schemars::schema_for!($ty))
                    .expect("a generated schema serializes"),
            )
        };
    }
    schema!("brief", Brief);
    schema!("patch", Patch);
    schema!("diagnose", diagnose::Report);
    schema!("diagnose_error", diagnose::ErrorResponse);
    schema!("film", Film);
    schema!("film_patch", FilmPatch);
    schema!("film_clock_range", film::ClockRange);
    schema!("repair_report", film::RepairReport);
    schema!("check_report", film::CheckReport);
    schema!("package_manifest", package::PackageManifest);
    schema!("take", takes::TakeRecord);
    schema!("selection", takes::Selection);
    schema!("accept_report", takes::AcceptReport);
    schema!("takes_report", takes::TakesReport);
    schema!("selection_report", takes::SelectionReport);
    schema!("modulos", modules::Assembly);
    schema!("estilo_declaracion", style::Declaration);
    schema!("estilo_manifest", style::StyleManifest);
    schema!("peticion_catalogo", request::ProviderCatalog);
    schema!("peticion_solicitud", request::Request);
    schema!("peticion_plan", request::RequestPlan);
    schema!("presupuesto_oferta", budget::BudgetOffer);
    schema!("presupuesto_solicitud", budget::ComparisonRequest);
    schema!("presupuesto_informe", budget::ComparisonReport);
    schema!("autorizacion_intencion", authorization::IntentionIdentity);
    schema!("autorizacion_libro", authorization::SimulatedLedger);
    schema!("autorizacion_informe", authorization::PublicReport);
    schema!("tramite_informe", processing::ProcessingReport);
    schema!("tramite_estado", processing::PersistedState);
    schema!("job_intention", crate::jobs::JobIntention);
    schema!("job_ledger", crate::jobs::JobsLedger);
    schema!("job_report", crate::jobs::JobView);
    schema!("job_artifact_handle", crate::jobs::ArtifactHandle);
    schema!("job_receipt", crate::jobs::PublishReceipt);
    schema!("comfy_doctor_report", crate::media_comfy::ComfyDoctorReport);
    schema!("comfy_evidence", crate::media_comfy::ComfyEvidence);
    schema!(
        "comfy_catalog_search_report",
        crate::media_comfy::ComfyCatalogSearchReport
    );
    schema!(
        "comfy_catalog_describe_report",
        crate::media_comfy::ComfyCatalogDescribeReport
    );
    schema!(
        "comfy_prompt_validation_report",
        crate::media_comfy::ComfyPromptValidationReport
    );
    schema!(
        "comfy_graph_requirements",
        crate::media_comfy::ComfyGraphRequirements
    );
    schema!(
        "comfy_blueprint",
        crate::media_comfy::ComfyBlueprint
    );
    schema!(
        "comfy_composed_blueprint",
        crate::media_comfy::ComfyComposedBlueprint
    );
    schema!("comfy_deps_plan", crate::media_deps::ComfyDepsPlan);
    schema!(
        "comfy_runtime_lock",
        crate::media_deps::ComfyRuntimeLock
    );
    schema!(
        "comfy_media_recipe",
        crate::media_recipe::MediaRecipeDescriptor
    );
    schema!(
        "comfy_recipe_describe",
        crate::media_recipe::MediaRecipeDescribeReport
    );
    schema!("comfy_recipe_plan", crate::media_recipe::ComfyRecipePlan);
    schema!("comfy_install_plan", crate::media_install::ComfyInstallPlan);
    schema!(
        "comfy_install_receipt",
        crate::media_install::ComfyInstallReceipt
    );
    schema!("comfy_install_status", crate::media_install::ComfyInstallStatus);
    schema!("comfy_update_plan", crate::media_update::ComfyUpdatePlan);
    schema!(
        "comfy_update_receipt",
        crate::media_update::ComfyUpdateReceipt
    );
    schema!(
        "comfy_update_rollback",
        crate::media_update::ComfyUpdateRollbackReceipt
    );
    schema!(
        "comfy_install_reconcile",
        crate::media_install::ComfyReconcileReport
    );
    schema!(
        "comfy_model_download_plan",
        crate::media_models::ModelDownloadPlan
    );
    schema!(
        "comfy_model_download_receipt",
        crate::media_models::ModelDownloadReceipt
    );
    schema!(
        "comfy_model_status",
        crate::media_models::ModelStoreStatus
    );
    schema!("comfy_model_gc_plan", crate::media_models::ModelGcPlan);
    schema!(
        "comfy_model_creative_profile",
        crate::media_models::CreativeModelProfile
    );
    schema!(
        "comfy_model_creative_resolution",
        crate::media_models::CreativeProfileResolutionReport
    );
    schema!(
        "comfy_model_creative_receipt",
        crate::media_models::CreativeProfileReceipt
    );
    // SAI-247: the bounded granted-surface summary. The
    // full report stays library/CLI-only by design, so no
    // full-report schema is published here.
    schema!(
        "media_provenance_summary",
        crate::media_provenance::ProvenanceSurfaceSummary
    );
    schema!("cinematic_catalog", crate::cinematic_composition::Catalog);
    schema!(
        "cinematic_composition",
        crate::cinematic_composition::Composition
    );
    schema!(
        "cinematic_context",
        crate::cinematic_context::ProjectContext
    );
    schema!("cinematic_impact", crate::cinematic_context::ImpactReport);
    schema!("cinematic_timeline", crate::narrative_continuity::Timeline);
    schema!("creative_proposal", crate::creative_proposal::Proposal);
    schema!("proposal_preview", crate::creative_proposal::PreviewReport);
    // SAI-179: the typed vector recipe (input), its bounded
    // reuse report and cost estimate (results). The sampled
    // frame plan is a Serialize-only reading like the film
    // clock range (it carries `TimeFraction`), so it has no
    // schema here by the same precedent.
    // SAI-177: the bounded board manifest and editable view.
    // The wire request itself carries the orrery plan wire,
    // which publishes no schema of its own (SAI-153
    // precedent), so only the results are mapped here.
    schema!("storyboard_manifest", crate::storyboard::BoardManifest);
    schema!("storyboard_board_view", crate::storyboard::BoardView);
    // SAI-188: the bounded two-page comic layout result.
    schema!("comic_layout", crate::comic::ComicLayout);
    // SAI-192: the attributed finish evidence key every
    // published finish-visibility report carries verbatim.
    schema!("finish_evidence_key", crate::finish::FinishEvidenceKey);
    schema!("vector_recipe", crate::vector::VectorRecipe);
    schema!("vector_reuse_report", crate::vector::ReuseReport);
    schema!("vector_cost_estimate", crate::vector::CostEstimate);
    schemas
}

/// Stable `capabilities --json` report (`saiakera.capabilities.v1`),
/// derived entirely from [`COMMANDS`], [`MCP_TOOLS`],
/// [`CINEMATIC_OPERATIONS`] and [`limits_value`], plus the
/// SAI-125 `scope_by_artifact` block: for each artifact family
/// (brief, film, package, modules scene, rehearsal, assembly
/// manifest) the artifact it checks, what it does not check and
/// what kind of evidence its verdict is — so a Film package
/// success is never read as a rehearsal certification. The MCP
/// tools are listed iff this build has the `mcp` feature; the `mcp`
/// command itself is always listed, with `available` declaring
/// whether it can be served.
pub fn capabilities_value() -> Value {
    let commands: Vec<Value> = COMMANDS
        .iter()
        .map(|spec| {
            json!({
                "name": spec.name,
                "aliases": spec.aliases,
                "summary": spec.summary,
                "subcommands": spec.subcommands.iter().map(|sub| json!({
                    "name": sub.name,
                    "aliases": sub.aliases,
                })).collect::<Vec<_>>(),
            })
        })
        .collect();
    let tools: Vec<Value> = if MCP_FEATURE_ENABLED {
        MCP_TOOLS
            .iter()
            .map(|tool| {
                json!({
                    "name": tool.name,
                    "description": tool.description,
                    "mirrors": tool.mirrors,
                    "read_only": tool.read_only,
                })
            })
            .collect()
    } else {
        Vec::new()
    };
    json!({
        "schema": "saiakera.capabilities.v1",
        "name": PACKAGE_NAME,
        "version": VERSION,
        "build_revision": BUILD_REVISION,
        "commands": commands,
        "cinematic": {
            "operations": CINEMATIC_OPERATIONS.iter().map(|op| json!({
                "name": op.name,
                "cli": op.cli,
                "summary": op.summary,
                "read_only": op.read_only,
                "mcp_tool": op.mcp_tool,
            })).collect::<Vec<_>>(),
        },
        "articulation": {
            "scene_fields": ["rig", "clip", "motion_track"],
            "pose_sources": ["clip", "motion_track"],
            "surfaces": {
                "sdk": "implemented",
                "cli": "implemented",
                "mcp": "partial",
                "render": "implemented",
            },
            "not_run": [
                {
                    "surface": "mcp",
                    "reason": "no MCP tool resolves a modules Assembly (the host-fixed scene is a planner Brief); the cinematic compose preview preserves the fields in the returned document but never resolves them",
                },
                {
                    "surface": "cli",
                    "reason": "rapier-backend solver verdicts are not computed by the default binary (the rapier-backend feature is off by default); articulated resolution is directed clip FK or stored-track replay only",
                },
                {
                    "surface": "cli",
                    "reason": "lab motion diagnostics stay not_run from the CLI: no track producer is supplied on that path (SAI-092/093)",
                },
            ],
        },
        "scope_by_artifact": {
            "brief": {
                "artifact": "planner Brief (inspect, plan, check, diagnose, still, rgb)",
                "checks": "shot visibility rules over the brief",
                "does_not_check": "Film packages, modules Assembly scenes and rehearsals",
                "evidence": "brief verdict",
            },
            "film": {
                "artifact": "Film document (film, frame, repair, check-film, accept, takes)",
                "checks": "shot-clock placements and camera-end patches",
                "does_not_check": "modules Assembly resolution and rehearsal MP4s",
                "evidence": "Film evidence",
            },
            "package": {
                "artifact": "Film package directory (package, package --validate)",
                "checks": "manifest paths and hashes, key images inside the shot interval, freshness only with --expected-revision",
                "does_not_check": "articulated rigs/clips, modules Assembly scenes and rehearsal MP4s or manifests",
                "evidence": "Film evidence",
            },
            "modules": {
                "artifact": "modules Assembly scene (modules, optional --preview/--frame)",
                "checks": "resolved pose, actor-union visibility measurement and projection at the sampled frame",
                "does_not_check": "Film packages, check-film patches and Puerto briefs",
                "evidence": "technical measurement, not director approval",
            },
            "rehearsal": {
                "artifact": "rehearsal document and MP4 with manifest (modules --rehearsal)",
                "checks": "pre-codec cut continuity and key samples of the staged scene",
                "does_not_check": "Film package integrity and director approval",
                "evidence": "technical continuity, not director approval",
            },
            "assembly": {
                "artifact": "assembly manifest (assembly build, substitute, revert, junctions, export)",
                "checks": "declared edited sources, junctions and export compatibility",
                "does_not_check": "Film package hashes and rehearsal continuity",
                "evidence": "assembly manifest record",
            },
        },
        "discovery": {
            "cache_key": discovery_cache_key(&DiscoveryGrant::cli()),
            "schema_fingerprint": schema_fingerprint(),
            "topic_max_results": TOPIC_MAX_RESULTS,
            "topic_max_bytes": TOPIC_MAX_BYTES,
            "operations": OPERATIONS.iter().map(|op| op.name).collect::<Vec<_>>(),
        },
        "limits": limits_value(),
        "mcp": {
            "feature": "mcp",
            "available": MCP_FEATURE_ENABLED,
            "tools": tools,
            // SAI-156: the reviewed recipe registry, derived
            // from the same RECIPES data topic, describe and
            // invocation read.
            "recipes": RECIPES.iter().map(|recipe| json!({
                "id": recipe.id,
                "summary": recipe.summary,
                "operation": recipe.operation,
                "descriptor": recipe.descriptor,
                "read_only": true,
            })).collect::<Vec<_>>(),
        },
    })
}

/// Maximum relevant operations one topic query may return
/// (SAI-144): a topic answer is a shortlist, never the catalog.
pub const TOPIC_MAX_RESULTS: usize = 5;
/// Maximum bytes of one compact topic answer (SAI-144), so a
/// pilot-scale client can budget the targeted discovery call
/// without transferring the full schema map.
pub const TOPIC_MAX_BYTES: usize = 2048;
/// Stable error code: a cached discovery result no longer
/// matches the effective build, schema, grant or features.
pub const STALE_DISCOVERY: &str = "stale_discovery";
/// Stable error code: no published operation matches a name.
pub const UNKNOWN_OPERATION: &str = "unknown_operation";
/// Stable error code: an operation requires a capability the
/// effective schema or grant does not offer.
pub const MISSING_CAPABILITY: &str = "missing_capability";
/// Maximum bytes of the compact domain JSON of one recipe
/// comparison (SAI-156 AC2): candidate summaries ride as
/// tuples, full frame facts stay behind detail references.
pub const RECIPE_COMPARE_COMPACT_MAX_BYTES: usize = 2048;
/// Maximum bytes of the compact domain JSON of one recipe
/// review preview (SAI-156 AC3): lean events and still
/// references; frame facts stay behind still references.
pub const RECIPE_REVIEW_COMPACT_MAX_BYTES: usize = 4096;
/// Maximum bytes of the compact domain JSON of one recipe
/// evade-and-fall plan (SAI-191): descriptor facts and the
/// resolved brief intent as lean tuples/fields, with no
/// encoded image and no frame-by-frame scene data.
pub const RECIPE_EVADE_COMPACT_MAX_BYTES: usize = 2048;
/// Maximum bytes of the compact domain JSON of one recipe
/// concept sheet (SAI-181): lean candidate rows (identity,
/// fingerprints, bounds, framing verdict), picks, image-free
/// thumbnail references and counters; full assets stay behind
/// bounded detail references in the session. Six rows with
/// two fingerprints and one bounded reference each need more
/// than the review cap, so the published cap is 8 KiB.
pub const RECIPE_CONCEPT_COMPACT_MAX_BYTES: usize = 8192;
/// Maximum bytes of the compact domain JSON of one 2D
/// character pose (SAI-183): lean per-part rows (pivot,
/// angle, draw order), projected hand anchors, beat and
/// expression resolution and counters; geometry stays in
/// the typed recipe and no image travels. Seventeen part
/// rows at two coordinates each need the 8 KiB cap.
pub const RECIPE_CHARACTER2D_COMPACT_MAX_BYTES: usize = 8192;
/// Maximum bytes of the compact domain JSON of one
/// drawing-holds sample (SAI-184): one sampled output
/// frame (exposed drawing, slice rectangle, camera and
/// background positions, speed accent, squash), the
/// 20-entry run-length schedule and the work counters;
/// no pixels travel and no host is launched per frame.
pub const RECIPE_DRAWING_HOLDS_COMPACT_MAX_BYTES: usize = 8192;
/// Maximum bytes of the compact domain JSON of one
/// finish-visibility report over MCP (SAI-192): full
/// evidence keys for both series (admitted at most
/// [`crate::finish_publication::MAX_FINISH_SAMPLES`]
/// samples a side), per-frame counts, divergences with
/// both evidence references and the Director summary;
/// nothing else travels and no image is encoded.
pub const RECIPE_FINISH_COMPACT_MAX_BYTES: usize = 16384;
/// Maximum bytes of the compact domain JSON of one
/// parallax-landscape evaluation (SAI-185): one
/// row per named layer (factor, exact shift,
/// coverage gaps, fingerprint), the anchored
/// subject with its measured readability, fixed
/// screen labels, the flat-plate declaration and
/// reuse counters; element anchors stay in the
/// typed report and no image travels.
pub const RECIPE_PARALLAX_COMPACT_MAX_BYTES: usize = 8192;
/// Maximum bytes of the compact domain JSON of one
/// k8s-service-lesson plan (SAI-189): beats, resolved cue
/// endpoints, bounds verdicts and arrow endpoints as lean
/// rows; the full report, the video encode and the cue
/// manifest export stay on the local CLI/library surface.
pub const RECIPE_LESSON_COMPACT_MAX_BYTES: usize = 8192;
/// Maximum bytes of the compact domain JSON of one
/// cartoon-ink toon evaluation (SAI-193): the style
/// delta, capability requirements, effective settings
/// and fingerprint, pass plan and device-run account of
/// the portable pass over the canonical gradient
/// fixture, plus one still reference by digest;
/// measuring a real frame and any device run stay on
/// the library/adapter surface.
pub const RECIPE_TOON_COMPACT_MAX_BYTES: usize = 8192;
/// Maximum bytes of one resolved recipe detail (SAI-156
/// AC3/AC5): a detail fetch returns retained facts only,
/// bounded before it travels.
pub const RECIPE_DETAIL_MAX_BYTES: usize = 65536;
/// Maximum bytes of the text fallback of a recipe result
/// (SAI-156 AC5), derived from the same structured content
/// the result carries.
pub const RECIPE_TEXT_FALLBACK_MAX_BYTES: usize = 2048;
/// Stable error code: no published recipe matches an id.
pub const UNKNOWN_RECIPE: &str = "unknown_recipe";
/// Stable error code: supplied program text where typed
/// recipe arguments belong (SAI-156 AC6).
pub const PROGRAM_TEXT_NOT_ALLOWED: &str = "program_text_not_allowed";
/// Stable error code: a recipe result exceeds its published
/// compact or detail cap (SAI-156 AC3).
pub const RESULT_TOO_LARGE: &str = "result_too_large";
/// Stable error code: a reference no retained result minted
/// and no published prefix claims (SAI-156 AC3).
pub const FOREIGN_REFERENCE: &str = "foreign_reference";
/// Stable error code: a detail fetch in a session that has
/// retained no result of that kind yet (SAI-156 AC3).
pub const NO_RETAINED_RESULT: &str = "no_retained_result";

/// Enforcement tokens this build recognizes in a sidecar
/// `enforcementMode` string (SAI-203): the mode is parsed as
/// `+`-joined tokens and every token must be recognized — a
/// substring inside an unrecognized word (`foonft`, `dnsnft`)
/// never counts as packet-level enforcement, however the
/// string happens to spell it.
pub const RECOGNIZED_ENFORCEMENT_TOKENS: &[&str] = &["dns", "nft"];

/// Parse an `enforcementMode` string into its recognized
/// tokens (SAI-203): ASCII-lowercased, split on `+`, no empty
/// or duplicate or unrecognized token. `None` for anything
/// else, including the empty string — unknown evidence is
/// denied, never approximated by substring.
pub fn recognized_enforcement_tokens(mode: &str) -> Option<Vec<String>> {
    let lowered = mode.trim().to_ascii_lowercase();
    if lowered.is_empty() {
        return None;
    }
    let mut tokens: Vec<String> = Vec::new();
    for token in lowered.split('+') {
        if token.is_empty()
            || !RECOGNIZED_ENFORCEMENT_TOKENS.contains(&token)
            || tokens.iter().any(|seen| seen == token)
        {
            return None;
        }
        tokens.push(token.to_string());
    }
    Some(tokens)
}

/// Last-verified isolation evidence for the isolated route
/// (SAI-203): a summary of one real disposable-host verification
/// (session created under the requested stance, egress policy
/// read back and admitted, cleanup confirmed) recorded by the
/// host adapter. The projection rechecks every field before
/// it may report `verified` — recognized enforcement tokens
/// for the stance, a digest-pinned image, a strict target/port
/// pair, confirmed cleanup, freshness — so unknown, incomplete
/// or stale evidence is denied even when an endpoint string
/// merely contains reassuring words. Carries no secret and no
/// host path; the endpoint is operator-side configuration the
/// projection matches against but never publishes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IsolatedVerification {
    /// Endpoint the disposable host was verified against,
    /// normalized like the grant's configured endpoint.
    pub endpoint: String,
    /// Guest image pinned by digest at verification time.
    pub image_by_digest: String,
    /// Recipe selection digest that was admitted.
    pub recipe_digest: String,
    /// Verified stance: `deny_all` or `broker_only`.
    pub stance: String,
    /// Broker-only destination IP the single egress rule named;
    /// empty for the deny-all stance.
    pub target_ip: String,
    /// Broker-only port the read-back proved; `0` outside that
    /// stance (and never valid inside it).
    pub port: u16,
    /// Sidecar read-back `mode` recorded at verification.
    pub policy_mode: String,
    /// Sidecar `enforcementMode` recorded at verification.
    pub enforcement_mode: String,
    /// Diagnostics backend type recorded at verification.
    pub backend_type: String,
    /// Whether the verification session's cleanup was
    /// confirmed gone before the evidence was recorded.
    pub cleanup_confirmed: bool,
    /// Verification time, seconds since the Unix epoch.
    pub verified_unix_secs: u64,
}

/// How long a last-verified record stays current (SAI-203):
/// past this age the evidence is stale and the isolated route
/// falls back to `authorized`, never silently stays verified.
pub const ISOLATED_VERIFICATION_TTL_SECS: u64 = 24 * 60 * 60;

/// The effective grant a discovery answer is computed under
/// (SAI-144): which compiled feature serves MCP, which
/// documents the host fixed, which optional features are on,
/// which schema capabilities the effective schema offers and
/// the revisions of the fixed documents. Two answers computed
/// under different grants are different answers; the cache key
/// below makes that detectable instead of silently stale.
///
/// SAI-201 extends the grant with the two facts a bounded
/// clock client needs and the job inventory must agree with:
/// the effective selected film revision and selected take
/// (when a film is fixed), and whether this grant offers the
/// opt-in local jobs surface with each granted action. The
/// CLI grant ([`DiscoveryGrant::cli`]) offers local jobs (the
/// CLI dispatches them over an explicit store directory) and
/// names no session film, so CLI-published answers are
/// unchanged; an MCP session grant carries its endpoint state.
#[derive(Debug, Clone, Default)]
pub struct DiscoveryGrant {
    /// This build serves the MCP surface (`--features mcp`).
    pub mcp_feature: bool,
    /// The host fixed a planner scene document.
    pub scene_fixed: bool,
    /// The host fixed a film document.
    pub film_fixed: bool,
    /// The host fixed both cinematic catalog and composition.
    pub cinematic_pair_fixed: bool,
    /// The host fixed a continuity timeline.
    pub timeline_fixed: bool,
    /// Optional compiled features in effect (for example
    /// `glb-interop`), sorted by the caller or not: the cache
    /// key sorts a copy.
    pub features: Vec<String>,
    /// Capabilities the effective schema offers (for example
    /// `rig` when the published scene schema declares it).
    pub scene_fields: Vec<String>,
    /// Revisions of the host-fixed documents, when known.
    pub document_revisions: Vec<String>,
    /// Whether this grant offers the opt-in local jobs
    /// surface at all (SAI-201): the host-enabled MCP jobs
    /// endpoint, or the CLI/library jobs dispatch under the
    /// CLI grant. Closed, every job operation is reported
    /// unavailable instead of callable.
    pub jobs_enabled: bool,
    /// The host grant allows submitting (and running) jobs.
    pub job_submit: bool,
    /// The host grant allows reading job status.
    pub job_status: bool,
    /// The host grant allows cancelling jobs.
    pub job_cancel: bool,
    /// Effective selected-assembly film revision when the
    /// host fixed a film and its selection resolved
    /// (SAI-201): the exact `base_revision` a clock-range
    /// call must present, published by the bounded topic,
    /// describe and film-projection answers.
    pub film_revision: Option<String>,
    /// Take ruling in the fixed store, or `None` when the
    /// original assembly rules (SAI-201). Scopes the cache
    /// key beside the revision it produces.
    pub selected_take_id: Option<String>,
    /// The isolated (Code Mode) route is compiled into this
    /// build (SAI-203): the `opensandbox` feature gate. Without
    /// it the broker cannot run here at all, however the
    /// environment is configured.
    pub isolated_compiled: bool,
    /// Operator-configured isolated-route endpoint
    /// (`SAI157_OPENSANDBOX_ENDPOINT`, normalized), when one is
    /// set (SAI-203). Presence is configuration only: no server
    /// is contacted to learn it, and it proves nothing about
    /// the runtime behind it.
    pub isolated_endpoint: Option<String>,
    /// Last-verified disposable-host evidence for the isolated
    /// route (SAI-203), recorded by a real verification run.
    /// `None` means never verified under this grant; the
    /// projection rechecks the record before trusting it.
    pub isolated_verification: Option<IsolatedVerification>,
    /// The host fixed one media-provenance artifact for this
    /// session (SAI-247): MCP `--provenance`, or the CLI
    /// operator naming an artifact per call. Closed, the
    /// `media-provenance` operation is reported unavailable
    /// (describe-only) because no digest reference could
    /// resolve; open, it is callable by digest reference.
    pub provenance_fixed: bool,
    /// Blake3 digest of the host-fixed provenance artifact
    /// (SAI-247), when the session fixed one: the exact
    /// reference a granted inspection call must present.
    /// `None` on the CLI grant, where the operator names
    /// the path per call instead.
    pub provenance_digest: Option<String>,
    /// Blake3 digests of every host-fixed provenance
    /// candidate of this session (SAI-255), in fix order
    /// and bounded by
    /// [`crate::media_provenance::MAX_GRANTED_CANDIDATES`]:
    /// each digest is a reference one granted call may
    /// present without reconfiguring the session. The
    /// first entry mirrors [`Self::provenance_digest`]
    /// when both are set. Empty on the CLI grant.
    pub provenance_digests: Vec<String>,
}

impl DiscoveryGrant {
    /// The CLI grant: every CLI operation is dispatchable by
    /// the binary that compiled this library, MCP mirrors only
    /// when the feature is on, and the published scene schema
    /// offers the articulation fields. Local jobs dispatch
    /// over an explicit store directory, so they are offered
    /// with every action; no session film is named.
    pub fn cli() -> Self {
        Self {
            mcp_feature: MCP_FEATURE_ENABLED,
            scene_fixed: true,
            film_fixed: true,
            cinematic_pair_fixed: true,
            timeline_fixed: true,
            features: enabled_features(),
            scene_fields: ["rig", "clip", "motion_track"]
                .iter()
                .map(|field| field.to_string())
                .collect(),
            document_revisions: Vec::new(),
            jobs_enabled: true,
            job_submit: true,
            job_status: true,
            job_cancel: true,
            film_revision: None,
            selected_take_id: None,
            isolated_compiled: cfg!(feature = "opensandbox"),
            isolated_endpoint: isolated_endpoint_from_env(),
            isolated_verification: None,
            // SAI-247: the CLI operator names the artifact
            // per call, so provenance inspection is always
            // offered here (no session digest is named).
            provenance_fixed: true,
            provenance_digest: None,
            provenance_digests: Vec::new(),
        }
    }
}

/// The operator endpoint named by `SAI157_OPENSANDBOX_ENDPOINT`,
/// normalized exactly as the sandbox adapter normalizes it
/// (trimmed, no trailing slash, non-empty) — read, never
/// contacted, so discovery stays a pure projection (SAI-203).
pub fn isolated_endpoint_from_env() -> Option<String> {
    std::env::var("SAI157_OPENSANDBOX_ENDPOINT")
        .ok()
        .map(|value| value.trim().trim_end_matches('/').to_string())
        .filter(|value| !value.is_empty())
}

/// Compiled optional features in effect, in a stable order.
pub fn enabled_features() -> Vec<String> {
    let mut features = Vec::new();
    if cfg!(feature = "mcp") {
        features.push("mcp".to_string());
    }
    if cfg!(feature = "glb-interop") {
        features.push("glb-interop".to_string());
    }
    if cfg!(feature = "parry-backend") {
        features.push("parry-backend".to_string());
    }
    if cfg!(feature = "rapier-backend") {
        features.push("rapier-backend".to_string());
    }
    // SAI-213: the vector rasterizer is part of the same
    // compiled-feature surface, so a lesson-capable build is
    // visible in discovery exactly as mcp/rapier builds are.
    if cfg!(feature = "vector-render") {
        features.push("vector-render".to_string());
    }
    features
}

/// Lesson encode readiness assessment (SAI-213): the ordered
/// build → font → encoder verdict behind
/// `doctor --for lesson.encode`.
///
/// The order is the contract. Build support is read from the
/// actual compilation (`vector_render_compiled`; production
/// callers pass [`VECTOR_RENDER_FEATURE_ENABLED`]) and is
/// identified *before* the font or the encoder is checked: when
/// it fails, both later checks report `not_checked` — never a
/// pass, never a guessed failure — with the shared
/// `device_unavailable` reason the lesson encode itself
/// refuses with. Only a rasterizer-capable build reaches the
/// font leg, where an absent font (`font_missing`) and broken
/// font bytes (`font_unusable`) stay separate actionable
/// failures, and only a usable font reaches the encoder leg
/// (the exact `libx264` name in the selected ffmpeg).
///
/// Every failed check carries the exact local recovery command
/// for its own component; `next_action` repeats the first
/// failure's remedy so a consumer executes one command, fixes
/// one component, and re-asks. The portable plan and cue
/// export need none of the three legs and stay available in
/// every build (`portable`), which the assessment states
/// instead of implying the whole lesson surface is down.
/// Pure: probes nothing, writes nothing, needs no feature.
pub fn lesson_encode_doctor_value(
    vector_render_compiled: bool,
    font: LessonFontState,
    encoder_listed: bool,
) -> Value {
    let build_remedy = format!(
        "install the lesson CPU bundle (tar -xzf saiakera-{VERSION}-x86_64-unknown-linux-gnu-lesson.tar.gz) or rebuild it with: cargo build --release --locked --features mcp,vector-render"
    );
    let font_remedy = "supply a local TrueType/OpenType font file and pass it explicitly, e.g. install -m 0644 /path/to/LiberationSans-Regular.ttf ./LiberationSans-Regular.ttf (SIL OFL 1.1; Saiakera never downloads fonts) and retry with --font=./LiberationSans-Regular.ttf";
    let font_unusable_remedy = "replace the font file with a valid TrueType/OpenType font (confirm with: file <font> reports TrueType/OpenType data), then retry; Saiakera never repairs or downloads font bytes";
    let encoder_remedy = "install ffmpeg providing the exact libx264 encoder on PATH (e.g. dnf install ffmpeg or apt-get install ffmpeg), then confirm with: ffmpeg -hide_banner -encoders | grep libx264";
    let mut checks: Vec<Value> = Vec::with_capacity(3);
    let mut first_failure: Option<&'static str> = None;
    let mut next_action: Option<String> = None;
    // Leg 1: compiled build support, always assessed first.
    if vector_render_compiled {
        checks.push(json!({
            "code": LESSON_BUILD_CHECK,
            "status": "pass",
            "required": true,
            "reason": Value::Null,
            "message": "this build compiled the vector-render rasterizer (vello_cpu CPU backend)",
            "remedy": Value::Null,
        }));
    } else {
        checks.push(json!({
            "code": LESSON_BUILD_CHECK,
            "status": "fail",
            "required": true,
            "reason": crate::vector::DEVICE_UNAVAILABLE,
            "message": "this build did not compile the vector-render rasterizer; lesson planning and cue export still work, lesson encode refuses with device_unavailable",
            "remedy": build_remedy,
        }));
        first_failure = Some(LESSON_BUILD_CHECK);
        next_action = Some(build_remedy.clone());
    }
    // Leg 2: the local font, reached only on a capable build.
    if first_failure.is_some() {
        checks.push(json!({
            "code": LESSON_FONT_CHECK,
            "status": "not_checked",
            "required": true,
            "reason": Value::Null,
            "message": "not checked: build support failed first",
            "state": font.as_str(),
            "remedy": Value::Null,
        }));
    } else {
        match font {
            LessonFontState::Usable => checks.push(json!({
                "code": LESSON_FONT_CHECK,
                "status": "pass",
                "required": true,
                "reason": Value::Null,
                "message": "the supplied local font parsed and measured usable",
                "state": "usable",
                "remedy": Value::Null,
            })),
            LessonFontState::Missing => {
                checks.push(json!({
                    "code": LESSON_FONT_CHECK,
                    "status": "fail",
                    "required": true,
                    "reason": LESSON_FONT_MISSING,
                    "message": "no local font file backs the lesson encode; the font is operator-supplied and never downloaded",
                    "state": "missing",
                    "remedy": font_remedy,
                }));
                first_failure = Some(LESSON_FONT_CHECK);
                next_action = Some(font_remedy.to_string());
            }
            LessonFontState::Unusable => {
                checks.push(json!({
                    "code": LESSON_FONT_CHECK,
                    "status": "fail",
                    "required": true,
                    "reason": LESSON_FONT_UNUSABLE,
                    "message": "a font file is present but its bytes do not parse as a usable TrueType/OpenType face",
                    "state": "unusable",
                    "remedy": font_unusable_remedy,
                }));
                first_failure = Some(LESSON_FONT_CHECK);
                next_action = Some(font_unusable_remedy.to_string());
            }
        }
    }
    // Leg 3: the exact encoder, reached only past build + font.
    if first_failure.is_some() {
        checks.push(json!({
            "code": LESSON_ENCODER_CHECK,
            "status": "not_checked",
            "required": true,
            "reason": Value::Null,
            "message": "not checked: an earlier leg failed first",
            "remedy": Value::Null,
        }));
    } else if encoder_listed {
        checks.push(json!({
            "code": LESSON_ENCODER_CHECK,
            "status": "pass",
            "required": true,
            "reason": Value::Null,
            "message": "the selected ffmpeg lists the exact libx264 encoder",
            "remedy": Value::Null,
        }));
    } else {
        checks.push(json!({
            "code": LESSON_ENCODER_CHECK,
            "status": "fail",
            "required": true,
            "reason": crate::headless_encode::ENCODER_UNAVAILABLE,
            "message": "the selected ffmpeg does not list the exact libx264 encoder the lesson profile requires",
            "remedy": encoder_remedy,
        }));
        first_failure = Some(LESSON_ENCODER_CHECK);
        next_action = Some(encoder_remedy.to_string());
    }
    json!({
        "schema": LESSON_DOCTOR_SCHEMA,
        "operation": LESSON_ENCODE_OPERATION,
        "vector_render_compiled": vector_render_compiled,
        "overall": if first_failure.is_none() { "ready" } else { "blocked" },
        "ready": first_failure.is_none(),
        "checks": checks,
        "first_failure": first_failure,
        "next_action": next_action,
        "portable": { "plan": true, "cues": true },
    })
}

/// One named input of a discoverable operation (SAI-144).
#[derive(Debug, Clone, Copy)]
pub struct InputSpec {
    /// Argument or field name, exactly as dispatched.
    pub name: &'static str,
    /// JSON-ish type as the dispatcher accepts it.
    pub ty: &'static str,
    /// Physical unit when the value carries one (`cm`, `frame`).
    pub unit: Option<&'static str>,
    /// Whether the dispatcher requires the input.
    pub required: bool,
    /// Enforced bound in words, when the dispatcher has one.
    pub limits: Option<&'static str>,
}

/// One discoverable operation (SAI-144): the compact catalog
/// entry topic search ranks and `describe` expands. Names are
/// canonical; legacy aliases resolve here to the same entry,
/// so a describe answer can never drift between spellings.
#[derive(Debug, Clone, Copy)]
pub struct OperationSpec {
    /// Canonical operation name.
    pub name: &'static str,
    /// Alternative accepted spellings (legacy aliases, MCP and
    /// CLI mirror names).
    pub aliases: &'static [&'static str],
    /// One-line English summary.
    pub summary: &'static str,
    /// Topic keywords matched by discovery queries.
    pub keywords: &'static [&'static str],
    /// Artifact family the operation judges or reads.
    pub scope: &'static str,
    /// Surface that dispatches it: `cli`, `mcp` or `library`.
    pub surface: &'static str,
    /// Compiled feature required to dispatch, when any.
    pub requires_feature: Option<&'static str>,
    /// Host-fixed document required: `scene`, `film`,
    /// `cinematic`, `timeline` or `none`.
    pub requires_grant: &'static str,
    /// Schema capabilities the operation needs (for example
    /// `rig`); missing ones are reported before planning.
    pub required_capabilities: &'static [&'static str],
    /// Inputs the dispatcher accepts, with units and limits.
    pub inputs: &'static [InputSpec],
    /// Published output shapes, in words.
    pub outputs: &'static [&'static str],
    /// What the operation does to the world (`read-only`,
    /// `writes one new file`, ...).
    pub effects: &'static str,
    /// Stable error codes the operation can return.
    pub errors: &'static [&'static str],
    /// One runnable example reaching the operation.
    pub example: &'static str,
}

const fn input(
    name: &'static str,
    ty: &'static str,
    unit: Option<&'static str>,
    required: bool,
    limits: Option<&'static str>,
) -> InputSpec {
    InputSpec {
        name,
        ty,
        unit,
        required,
        limits,
    }
}

/// Canonical declaration of the one pilot operation family
/// (SAI-264, DT-05): `media-provenance` arguments are declared
/// exactly once, here. Discovery `describe` reads
/// [`MEDIA_PROVENANCE_INPUTS`] through the operation entry in
/// [`OPERATIONS`]; the MCP discovery door deserializes
/// [`MediaProvenanceCall`] and derives its published input
/// schema from the same inputs
/// ([`media_provenance_input_schema`]); the Code Mode broker
/// function deserializes the same struct and projects its
/// guest `MediaProvenanceArgs` interface from the same inputs
/// ([`media_provenance_guest_interface`]). Adding an optional
/// argument is this declaration plus its execution in
/// `crate::media_provenance` — no transport re-declares it.
/// Per-transport grants stay transport-owned (the MCP session
/// fixing, the Code Mode binding route) and are not declared
/// here. This pilot proves the pattern for one family only;
/// no generic registry framework is drawn from it.
pub const MEDIA_PROVENANCE_INPUTS: &[InputSpec] = &[
    input(
        "ref",
        "string",
        None,
        true,
        Some(
            "emitted reference of this session: 64 lowercase hex Blake3 digest of a host-fixed candidate (topic provenance_digests), or job:<job_id>:<digest> from a jobs handle, or candidate:<candidate_id> from the rehearsal candidate store; any other value, path-like and another session's reference included, is provenance_foreign_reference",
        ),
    ),
    input(
        "expected_digest",
        "string",
        None,
        false,
        Some(
            "when present must equal the freshly measured digest, else provenance_stale_reference",
        ),
    ),
    input(
        "fields",
        "array<string>",
        None,
        false,
        Some(
            "optional subset of bounded summary field names (MEDIA_PROVENANCE_FIELDS); absent or empty publishes the full summary, an unknown name refuses invalid_arguments; schema is always retained",
        ),
    ),
];

/// Field names of the bounded provenance summary a
/// `media-provenance` call may select with `fields` (SAI-264).
/// Pinned by test against the published summary schema.
pub const MEDIA_PROVENANCE_FIELDS: &[&str] = &[
    "schema",
    "artifact_digest",
    "artifact_bytes",
    "artifact_format",
    "width_px",
    "height_px",
    "embedded_status",
    "embedded_keywords",
    "prompt_graph_digest",
    "workflow_digest_requested",
    "backend",
    "job_id",
    "prompt_id",
    "server_version",
    "seed",
    "steps",
    "cfg",
    "sampler_name",
    "scheduler",
    "prompt_text",
    "negative_text",
    "model_name",
    "model_digest",
    "duration_ms",
    "artifact_digest_reported",
    "artifact_digest_matches_inspected",
    "size_matches_inspected",
    "origin_refs",
    "lock_digest",
    "lock_digest_matches_receipt",
    "provision_present",
    "visual_status",
    "cinematic_approval",
    "bitwise_deterministic_claim",
    "evidence_scope",
    "truncated_fields",
    "report_digest",
];

/// Arguments of the `media-provenance` operation (SAI-264
/// canonical declaration, SAI-247 semantics): the emitted
/// reference, never a path. Deserialized identically by the
/// MCP discovery door and the Code Mode broker function.
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MediaProvenanceCall {
    /// Emitted reference of this session (see
    /// [`MEDIA_PROVENANCE_INPUTS`]).
    #[serde(rename = "ref")]
    pub reference: String,
    /// Freshly measured digest the caller expects.
    #[serde(default)]
    pub expected_digest: Option<String>,
    /// Optional subset of bounded summary field names.
    #[serde(default)]
    pub fields: Vec<String>,
}

/// Refuse a `fields` selection naming no published summary
/// field (SAI-264). Empty is the full summary, never an error.
pub fn validate_media_provenance_fields(fields: &[String]) -> Result<(), String> {
    let unknown: Vec<&str> = fields
        .iter()
        .map(String::as_str)
        .filter(|name| !MEDIA_PROVENANCE_FIELDS.contains(name))
        .collect();
    if unknown.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "unknown media_provenance fields: {}; published fields: {}",
            unknown.join(", "),
            MEDIA_PROVENANCE_FIELDS.join(", ")
        ))
    }
}

/// JSON input schema of the `media-provenance` door, derived
/// from [`MEDIA_PROVENANCE_INPUTS`] (SAI-264): the MCP
/// discovery door publishes exactly this object.
pub fn media_provenance_input_schema() -> Value {
    let mut properties = serde_json::Map::new();
    let mut required = Vec::new();
    for input in MEDIA_PROVENANCE_INPUTS {
        properties.insert(
            input.name.to_string(),
            match input.ty {
                "array<string>" => json!({"type": "array", "items": {"type": "string"}}),
                _ => json!({"type": input.ty}),
            },
        );
        if input.required {
            required.push(json!(input.name));
        }
    }
    json!({
        "type": "object",
        "properties": properties,
        "required": required,
        "additionalProperties": false,
    })
}

/// Guest TypeScript `MediaProvenanceArgs` interface line
/// derived from [`MEDIA_PROVENANCE_INPUTS`] (SAI-264): the
/// Code Mode signature projection and guest shim publish
/// exactly this text.
pub fn media_provenance_guest_interface(export: bool) -> String {
    let parts: Vec<String> = MEDIA_PROVENANCE_INPUTS
        .iter()
        .map(|input| {
            let ty = match input.ty {
                "array<string>" => "string[]",
                other => other,
            };
            if input.required {
                format!("{}: {ty}", input.name)
            } else {
                format!("{}?: {ty}", input.name)
            }
        })
        .collect();
    format!(
        "{}interface MediaProvenanceArgs {{ {} }}",
        if export { "export " } else { "" },
        parts.join("; ")
    )
}

/// Every discoverable operation (SAI-144). This is the one
/// catalog `describe` and topic search read; the MCP tool list
/// and the CLI command registry keep their own entries above
/// and the parity tests pin the names that overlap.
pub const OPERATIONS: &[OperationSpec] = &[
    OperationSpec {
        name: "discover",
        aliases: &["saiakera_discover", "capabilities"],
        summary: "Full or compact discovery of this server: fixed documents, revisions, schemas and limits",
        keywords: &["discover", "capabilities", "schema", "catalog", "tools"],
        scope: "server discovery",
        surface: "mcp",
        requires_feature: Some("mcp"),
        requires_grant: "none",
        required_capabilities: &[],
        inputs: &[
            input(
                "topic",
                "string",
                None,
                false,
                Some("compact shortlist, at most 5 results and 2048 bytes"),
            ),
            input(
                "describe",
                "string",
                None,
                false,
                Some("one canonical or legacy operation name"),
            ),
            input(
                "projection",
                "string",
                None,
                false,
                Some("bounded projection name (film)"),
            ),
            input(
                "expected_cache_key",
                "string",
                None,
                false,
                Some("must equal the current discovery cache key"),
            ),
        ],
        outputs: &[
            "saiakera.mcp.discover.v1 (full)",
            "saiakera.discovery.topic.v1 (compact)",
            "saiakera.discovery.describe.v1 (one operation)",
            "saiakera.discovery.projection.v1 (bounded film projection)",
        ],
        effects: "read-only",
        errors: &["invalid_arguments", "stale_discovery", "unknown_operation"],
        example: "saiakera_discover {\"topic\": \"rehearsal actor rig\"}",
    },
    OperationSpec {
        name: "diagnose",
        aliases: &["saiakera_diagnose"],
        summary: "Compact diagnosis of the fixed scene: verdict, first failure and queried frame",
        keywords: &[
            "diagnose",
            "verdict",
            "first failure",
            "visibility",
            "probe",
        ],
        scope: "planner Brief",
        surface: "mcp",
        requires_feature: Some("mcp"),
        requires_grant: "scene",
        required_capabilities: &[],
        inputs: &[
            input("shot", "string", None, false, None),
            input(
                "end_cm",
                "integer",
                Some("cm"),
                false,
                Some("0..900; requires base_revision"),
            ),
            input("base_revision", "string", None, false, None),
            input("frame", "integer", Some("frame"), false, Some("0..65535")),
        ],
        outputs: &["diagnose report (verdict, first failure, optional frame detail)"],
        effects: "read-only",
        errors: &["invalid_arguments", "stale_revision", "frame_out_of_range"],
        example: "saiakera_diagnose {\"frame\": 72}",
    },
    OperationSpec {
        name: "film-report",
        aliases: &["saiakera_film_report", "film"],
        summary: "Report of the effectively selected film assembly: shots, cuts and verdict",
        keywords: &["film", "assembly", "shots", "cuts", "verdict"],
        scope: "Film document",
        surface: "mcp",
        requires_feature: Some("mcp"),
        requires_grant: "film",
        required_capabilities: &[],
        inputs: &[],
        outputs: &["film report (saiakera film report shape)"],
        effects: "read-only",
        errors: &["not_configured", "invalid_arguments"],
        example: "saiakera_film_report {}",
    },
    OperationSpec {
        name: "repair",
        aliases: &["saiakera_repair"],
        summary: "Propose a camera repair for one shot without writing the film",
        keywords: &["repair", "camera", "patch", "candidate ends"],
        scope: "Film document",
        surface: "mcp",
        requires_feature: Some("mcp"),
        requires_grant: "film",
        required_capabilities: &[],
        inputs: &[
            input("shot", "string", None, true, None),
            input(
                "candidate_ends_cm",
                "array<integer>",
                Some("cm"),
                true,
                Some("at most 24 ends, 0..65535"),
            ),
            input(
                "base_revision",
                "string",
                None,
                false,
                Some("must equal the effective selected revision"),
            ),
        ],
        outputs: &["repair report (candidates and proposed patch)"],
        effects: "read-only; computes a proposal, writes nothing",
        errors: &["invalid_arguments", "stale_revision", "unknown_reference"],
        example: "saiakera_repair {\"shot\": \"F59\", \"candidate_ends_cm\": [500, 550]}",
    },
    OperationSpec {
        name: "check-film",
        aliases: &["saiakera_check_film"],
        summary: "Verify a repair patch independently through the check-film route, writing nothing",
        keywords: &["check", "verify", "patch", "film"],
        scope: "Film document",
        surface: "mcp",
        requires_feature: Some("mcp"),
        requires_grant: "film",
        required_capabilities: &[],
        inputs: &[
            input(
                "patch",
                "object",
                None,
                true,
                Some("FilmPatch shape; travels as data, never a path"),
            ),
            input("shot", "string", None, true, None),
            input(
                "candidate_ends_cm",
                "array<integer>",
                Some("cm"),
                true,
                Some("at most 24 ends, 0..65535"),
            ),
        ],
        outputs: &["check report (pass/fail per rule)"],
        effects: "read-only",
        errors: &["invalid_arguments", "invalid_patch", "stale_revision"],
        example: "saiakera check-film FILM PATCH F59 500,550",
    },
    OperationSpec {
        name: "read-frame",
        aliases: &["saiakera_read_frame", "still", "frame"],
        summary: "Read one authorized frame as JPEG: the scene still, or a frame of the selected film assembly",
        keywords: &["frame", "image", "still", "jpeg", "read"],
        scope: "planner Brief or Film document",
        surface: "mcp",
        requires_feature: Some("mcp"),
        requires_grant: "film",
        required_capabilities: &[],
        inputs: &[
            input("surface", "string", None, false, Some("scene | film")),
            input(
                "frame",
                "integer",
                Some("frame"),
                true,
                Some(">= 0; inside the shot or assembly"),
            ),
            input(
                "end_cm",
                "integer",
                Some("cm"),
                false,
                Some("scene surface only, 0..900"),
            ),
            input(
                "base_revision",
                "string",
                None,
                true,
                Some("film surface: must equal the effective selected revision"),
            ),
        ],
        outputs: &["JPEG image content with saiakera.mcp.frame.v1 provenance"],
        effects: "read-only",
        errors: &[
            "invalid_arguments",
            "stale_revision",
            "frame_out_of_range",
            "end_not_allowed",
        ],
        example: "saiakera_read_frame {\"surface\": \"film\", \"frame\": 72, \"base_revision\": \"<effective revision>\"}",
    },
    OperationSpec {
        name: "clock-range",
        aliases: &["saiakera_read_clock_range"],
        summary: "Read a bounded montage range of the selected film clock in one call, drawing nothing",
        keywords: &["clock", "range", "montage", "frames", "pauses", "indices"],
        scope: "Film document",
        surface: "mcp",
        requires_feature: Some("mcp"),
        requires_grant: "film",
        required_capabilities: &[],
        inputs: &[
            input(
                "start",
                "integer",
                Some("frame"),
                true,
                Some("included; inside the assembly"),
            ),
            input(
                "end",
                "integer",
                Some("frame"),
                true,
                Some("excluded; at most 256 frames from start"),
            ),
            input(
                "base_revision",
                "string",
                None,
                true,
                Some("must equal the effective selected revision"),
            ),
        ],
        outputs: &[
            "saiakera.film.clock-range.v1 rows (montage, shot, local, world) plus declared pauses",
        ],
        effects: "read-only; draws nothing",
        errors: &["invalid_arguments", "stale_revision", "invalid_range"],
        example: "saiakera_read_clock_range {\"start\": 0, \"end\": 120, \"base_revision\": \"<effective revision>\"}",
    },
    OperationSpec {
        name: "rehearsal",
        aliases: &["modules", "modulos", "ensayo", "saiakera_rehearsal"],
        summary: "Measure a modules Assembly scene or render its rehearsal MP4 with manifest; resolves rig and clip poses",
        keywords: &[
            "rehearsal",
            "actor",
            "rig",
            "clip",
            "pose",
            "articulated",
            "assembly",
            "instance",
        ],
        scope: "modules Assembly scene or rehearsal document",
        surface: "cli",
        requires_feature: None,
        requires_grant: "none",
        required_capabilities: &["rig"],
        inputs: &[
            input(
                "scene",
                "string (path)",
                None,
                true,
                Some("Assembly scene or rehearsal document JSON"),
            ),
            input(
                "frame",
                "integer",
                Some("frame"),
                false,
                Some("--frame=N sampled world frame"),
            ),
            input(
                "rehearsal",
                "string (path)",
                None,
                false,
                Some("--rehearsal DEST.mp4; one camera per shot required"),
            ),
        ],
        outputs: &[
            "modules report (resolved pose, actor-union visibility, projection)",
            "rehearsal MP4 plus saiakera.ensayo-manifest.v1 sidecar",
        ],
        effects: "read-only measurement; --rehearsal writes one new MP4 and manifest",
        errors: &[
            "invalid_rig",
            "invalid_clip",
            "invalid_bake",
            "input_too_large",
        ],
        example: "saiakera modules SCENE.json --rehearsal rehearsal.mp4",
    },
    OperationSpec {
        name: "cinematic-context",
        aliases: &["saiakera_cinematic_context", "context"],
        summary: "Revision-bound project context: coverage, missing references and provenance",
        keywords: &["cinematic", "context", "catalog", "coverage", "references"],
        scope: "cinematic catalog and composition",
        surface: "mcp",
        requires_feature: Some("mcp"),
        requires_grant: "cinematic",
        required_capabilities: &[],
        inputs: &[],
        outputs: &["cinematic_context report with catalog and composition revisions"],
        effects: "read-only",
        errors: &["not_configured", "stale_context"],
        example: "saiakera_cinematic_context {}",
    },
    OperationSpec {
        name: "cinematic-impact",
        aliases: &["saiakera_cinematic_impact", "impact"],
        summary: "Scoped impact of a catalog or composition node over the derived graph",
        keywords: &["cinematic", "impact", "graph", "affected", "scope"],
        scope: "cinematic catalog and composition",
        surface: "mcp",
        requires_feature: Some("mcp"),
        requires_grant: "cinematic",
        required_capabilities: &[],
        inputs: &[
            input(
                "target",
                "string",
                None,
                true,
                Some("kind:id or bare node id"),
            ),
            input(
                "scope",
                "string",
                None,
                false,
                Some("project | instances:ID,... | shots:ID,..."),
            ),
            input("max_depth", "integer", None, false, Some(">= 0")),
            input("max_nodes", "integer", None, false, Some(">= 0")),
        ],
        outputs: &["cinematic_impact report (affected instances and shots)"],
        effects: "read-only",
        errors: &[
            "invalid_arguments",
            "invalid_scope",
            "ambiguous_reference",
            "traversal_bound_exceeded",
        ],
        example: "saiakera_cinematic_impact {\"target\": \"character:traveller\"}",
    },
    OperationSpec {
        name: "cinematic-continuity",
        aliases: &["saiakera_cinematic_continuity", "continuity"],
        summary: "Declared narrative and spatial continuity diagnostics for a timeline",
        keywords: &[
            "cinematic",
            "continuity",
            "timeline",
            "narrative",
            "teleportation",
        ],
        scope: "cinematic timeline",
        surface: "mcp",
        requires_feature: Some("mcp"),
        requires_grant: "timeline",
        required_capabilities: &[],
        inputs: &[],
        outputs: &["diagnostics with conflict flag; visual_validation not_run"],
        effects: "read-only",
        errors: &["not_configured", "invalid_timeline"],
        example: "saiakera_cinematic_continuity {}",
    },
    OperationSpec {
        name: "cinematic-compose-preview",
        aliases: &["saiakera_cinematic_compose_preview"],
        summary: "Compose catalog and composition and return the rehearsal document the CLI would write",
        keywords: &["cinematic", "compose", "preview", "rehearsal document"],
        scope: "cinematic catalog and composition",
        surface: "mcp",
        requires_feature: Some("mcp"),
        requires_grant: "cinematic",
        required_capabilities: &[],
        inputs: &[],
        outputs: &["rehearsal document (same bytes the CLI compose would write)"],
        effects: "read-only; computes and returns, never writes",
        errors: &["not_configured"],
        example: "saiakera_cinematic_compose_preview {}",
    },
    OperationSpec {
        name: "proposal-preview",
        aliases: &["saiakera_cinematic_preview_proposal", "preview-proposal"],
        summary: "Preview a reversible proposal against the current document, returning the candidate",
        keywords: &["proposal", "preview", "reversible", "candidate", "diff"],
        scope: "any JSON document pair",
        surface: "mcp",
        requires_feature: Some("mcp"),
        requires_grant: "none",
        required_capabilities: &[],
        inputs: &[
            input(
                "current",
                "object",
                None,
                true,
                Some("within proposal byte and diff-path limits"),
            ),
            input(
                "proposal",
                "object",
                None,
                true,
                Some("Proposal shape; travels as data"),
            ),
        ],
        outputs: &["proposal_preview report (candidate and diff)"],
        effects: "read-only; writes and approves nothing",
        errors: &["invalid_arguments", "invalid_proposal", "stale_proposal"],
        example: "saiakera_cinematic_preview_proposal {\"current\": {}, \"proposal\": {}}",
    },
    OperationSpec {
        name: "glb-measure",
        aliases: &["glb"],
        summary: "Measure a declared subject (box or self-contained GLB), optionally at a sampled instant",
        keywords: &["glb", "measure", "subject", "mesh", "asset"],
        scope: "declared subject",
        surface: "cli",
        requires_feature: Some("glb-interop"),
        requires_grant: "none",
        required_capabilities: &[],
        inputs: &[
            input(
                "subject",
                "string (path)",
                None,
                true,
                Some("subject declaration JSON"),
            ),
            input(
                "at",
                "number",
                Some("s"),
                false,
                Some(">= 0; sample an articulated instant"),
            ),
            input("clip", "integer", None, false, Some("requires at")),
        ],
        outputs: &["measure report, plus posed joint positions with --at"],
        effects: "read-only",
        errors: &["invalid_arguments"],
        example: "saiakera glb SUBJECT.json --at=0",
    },
    OperationSpec {
        name: "job-submit",
        aliases: &["saiakera_job_submit", "job submit"],
        summary: "Submit a local render job intention and run it locally: one stable job id per intention, quota reserved once, artifact published atomically with its handle and receipt",
        keywords: &["job", "render", "submit", "resume", "local"],
        scope: "local render job store",
        surface: "library",
        requires_feature: None,
        requires_grant: "none",
        required_capabilities: &[],
        inputs: &[
            input("idempotency_key", "string", None, true, None),
            input("base_revision", "string", None, true, None),
            input(
                "backend",
                "string",
                None,
                true,
                Some("fake-render-v1 or cpu-render-v1"),
            ),
            input("frame", "integer", Some("frame"), true, Some("0..65535")),
            input("count", "integer", Some("frame"), true, Some("1..65535")),
            input("fps", "integer", None, true, Some(">= 1")),
            input("end_cm", "integer", Some("cm"), true, Some("0..65535")),
            input(
                "seed",
                "integer",
                None,
                false,
                Some(
                    "0..65535 in v1 (generative seed field; required with the media flag set below, omitted on cinematic inputs, legacy flat identity when declared beside the cinematic flags)",
                ),
            ),
            input(
                "steps",
                "integer",
                None,
                false,
                Some(
                    ">= 1 (media domain alternative: steps/width/height/seed instead of frame/count/fps/end_cm)",
                ),
            ),
            input(
                "width",
                "integer",
                Some("px"),
                false,
                Some("16..8192 (media domain alternative)"),
            ),
            input(
                "height",
                "integer",
                Some("px"),
                false,
                Some("16..8192 (media domain alternative)"),
            ),
            input(
                "quota",
                "string AMOUNT:UNIT",
                None,
                true,
                Some("must fit the store cap"),
            ),
            input("expires_on", "string AAAA-MM-DD", None, true, None),
            input("date", "string AAAA-MM-DD", None, true, None),
        ],
        outputs: &[
            "saiakera.jobs-report.v1 (job view)",
            "job artifact handle with verified digest (when complete)",
            "publication receipt bound to the handle",
        ],
        effects: "writes the local jobs store; renders locally; never calls a remote or paid service",
        errors: &[
            "invalid_intencion",
            "idempotency_conflict",
            "insufficient_quota",
            "permiso_denegado",
            "project_mismatch",
        ],
        example: "saiakera job submit DIR --backend=cpu-render-v1 --idempotency-key=K --frame=72 --count=960 --fps=24 --end-cm=550 --quota=120:frames --expires=YYYY-MM-DD --date=YYYY-MM-DD --run",
    },
    OperationSpec {
        name: "job-status",
        aliases: &["saiakera_job_status", "job status"],
        summary: "Status of a local render job: accepted, running, unknown, cancelled, failed or complete, with its bound intention and evidence",
        keywords: &["job", "status", "state", "unknown", "resume"],
        scope: "local render job store",
        surface: "library",
        requires_feature: None,
        requires_grant: "none",
        required_capabilities: &[],
        inputs: &[input("job_id", "string", None, true, None)],
        outputs: &["saiakera.jobs-report.v1 (job view)"],
        effects: "read-only",
        errors: &["job_no_encontrado", "permiso_denegado"],
        example: "saiakera job status DIR JOB_ID",
    },
    OperationSpec {
        name: "job-cancel",
        aliases: &["saiakera_job_cancel", "job cancel"],
        summary: "Explicitly cancel a local render job; repeated cancellation is a safe no-op and a completed job keeps its artifact",
        keywords: &["job", "cancel", "stop"],
        scope: "local render job store",
        surface: "library",
        requires_feature: None,
        requires_grant: "none",
        required_capabilities: &[],
        inputs: &[
            input("job_id", "string", None, true, None),
            input("reason", "string", None, true, None),
            input("date", "string AAAA-MM-DD", None, true, None),
        ],
        outputs: &[
            "saiakera.jobs-report.v1 (job view)",
            "applied flag (false when already terminal)",
        ],
        effects: "writes the local jobs store (cancellation only); releases the quota once",
        errors: &["job_no_encontrado", "permiso_denegado", "invalid_state"],
        example: "saiakera job cancel DIR JOB_ID --reason=CODE --date=YYYY-MM-DD",
    },
    OperationSpec {
        name: "media-doctor",
        aliases: &["media doctor"],
        summary: "Probe an adopted local ComfyUI endpoint read-only (GET /system_stats + /object_info): report available, unavailable or incompatible with observed version, devices and checkpoint catalog; absence never affects the base installation",
        keywords: &[
            "comfyui",
            "media",
            "doctor",
            "probe",
            "endpoint",
            "read-only",
        ],
        scope: "existing local ComfyUI endpoint",
        surface: "library",
        requires_feature: None,
        requires_grant: "none",
        required_capabilities: &[],
        inputs: &[input(
            "endpoint",
            "string URL",
            None,
            false,
            Some("loopback HTTP origin; default SAIAKERA_COMFY_ENDPOINT or http://127.0.0.1:8188"),
        )],
        outputs: &["saiakera.comfy-doctor.v1 (doctor report)"],
        effects: "read-only GET probes over loopback HTTP; submits nothing, installs nothing, mutates nothing",
        errors: &["comfy_unprotected_transport"],
        example: "saiakera media doctor",
    },
    OperationSpec {
        name: "media-image",
        aliases: &["media image"],
        summary: "Submit and execute one headless ComfyUI image through the existing job store (quota, idempotency, grants, cancellation reused; no new scheduler): publish the verified artifact with its jobs receipt plus comfy evidence (server version, prompt id, workflow digest, duration)",
        keywords: &[
            "comfyui", "media", "image", "generate", "workflow", "headless",
        ],
        scope: "existing local ComfyUI endpoint over the job store",
        surface: "library",
        requires_feature: None,
        requires_grant: "none",
        required_capabilities: &[],
        inputs: &[
            input("prompt", "string", None, true, None),
            input("negative_prompt", "string", None, false, None),
            input(
                "model",
                "string",
                None,
                false,
                Some("checkpoint filename in the server catalog"),
            ),
            input("seed", "integer", None, false, Some("0..65535 in v1")),
            input("steps", "integer", None, false, None),
            input("cfg", "number", None, false, None),
            input("width", "integer", None, false, None),
            input("height", "integer", None, false, None),
            input("idempotency_key", "string", None, true, None),
            input("expires_on", "string AAAA-MM-DD", None, true, None),
        ],
        outputs: &[
            "saiakera.jobs-report.v1 (job view)",
            "job artifact handle with verified digest",
            "publication receipt bound to the handle",
            "comfy evidence (version, prompt id, workflow digest, duration)",
        ],
        effects: "writes the local jobs store; submits at most once to the adopted loopback ComfyUI and reconciles by client id instead of resending; never calls the global interrupt",
        errors: &[
            "comfy_backend_unavailable",
            "comfy_incompatible_backend",
            "comfy_model_missing",
            "comfy_prompt_rejected",
            "comfy_prompt_failed",
            "outcome_unknown",
            "idempotency_conflict",
            "insufficient_quota",
            "permiso_denegado",
        ],
        example: "saiakera media image STORE --prompt=TEXT --model=MODEL.safetensors --idempotency-key=K --expires=YYYY-MM-DD",
    },
    OperationSpec {
        name: "media-catalog-search",
        aliases: &["media catalog search"],
        summary: "Search the adopted local ComfyUI node and model catalog in one bounded page under its catalog revision: observed resources plus declared-but-missing requirements, with declared, observed, installed, obtainable, compatible, verified and authorized kept separate and unknown custom types preserved; the whole catalog is never returned in one answer",
        keywords: &[
            "comfyui",
            "media",
            "catalog",
            "search",
            "nodes",
            "models",
            "installed",
            "pagination",
        ],
        scope: "existing local ComfyUI endpoint catalog (read-only)",
        surface: "library",
        requires_feature: None,
        requires_grant: "none",
        required_capabilities: &[],
        inputs: &[
            input(
                "query",
                "string",
                None,
                false,
                Some("case-insensitive substring; empty matches all, paginated"),
            ),
            input("kind", "string enum node|model", None, false, None),
            input(
                "limit",
                "integer",
                None,
                false,
                Some("page size, clamped to 50; 0 means 20"),
            ),
            input("offset", "integer", None, false, None),
            input(
                "expected_revision",
                "string hex",
                None,
                false,
                Some("catalog revision from an earlier search; a mismatch is comfy_catalog_stale"),
            ),
            input(
                "required_models",
                "string list",
                None,
                false,
                Some("comma-separated on the CLI; missing models are bounded diagnostics"),
            ),
            input("required_nodes", "string list", None, false, None),
            input(
                "required_node_packages",
                "string list",
                None,
                false,
                Some("python_module prefixes; missing packages are bounded diagnostics"),
            ),
            input(
                "authorized",
                "string list",
                None,
                false,
                Some("resource ids the caller authorizes; presence alone never authorizes"),
            ),
            input(
                "endpoint",
                "string URL",
                None,
                false,
                Some(
                    "loopback HTTP origin; default SAIAKERA_COMFY_ENDPOINT or http://127.0.0.1:8188",
                ),
            ),
        ],
        outputs: &[
            "saiakera.comfy-catalog-search.v1 (one bounded page with catalog revision, totals, next offset and diagnostics)",
        ],
        effects: "read-only GET probes over loopback HTTP; submits nothing, installs nothing, mutates nothing; the server document is bounded and refused whole when oversized",
        errors: &[
            "comfy_backend_unavailable",
            "comfy_catalog_endpoint_absent",
            "comfy_catalog_oversized",
            "comfy_catalog_stale",
            "comfy_invalid_catalog_request",
            "comfy_incompatible_backend",
            "comfy_unprotected_transport",
        ],
        example: "saiakera media catalog search --query=ksampler --limit=20 --offset=0",
    },
    OperationSpec {
        name: "media-catalog-describe",
        aliases: &["media catalog describe"],
        summary: "Describe one observed ComfyUI node or model from the adopted endpoint catalog under its catalog revision: inputs and outputs with raw server type strings preserved verbatim (unknown custom types included), separated presence axes, and bounded missing-requirement diagnostics",
        keywords: &[
            "comfyui", "media", "catalog", "describe", "node", "model", "custom", "types",
        ],
        scope: "existing local ComfyUI endpoint catalog (read-only)",
        surface: "library",
        requires_feature: None,
        requires_grant: "none",
        required_capabilities: &[],
        inputs: &[
            input(
                "id",
                "string",
                None,
                true,
                Some("exact node class type or model filename"),
            ),
            input(
                "expected_revision",
                "string hex",
                None,
                false,
                Some("catalog revision from an earlier search; a mismatch is comfy_catalog_stale"),
            ),
            input("required_models", "string list", None, false, None),
            input("required_nodes", "string list", None, false, None),
            input("required_node_packages", "string list", None, false, None),
            input("authorized", "string list", None, false, None),
            input(
                "endpoint",
                "string URL",
                None,
                false,
                Some(
                    "loopback HTTP origin; default SAIAKERA_COMFY_ENDPOINT or http://127.0.0.1:8188",
                ),
            ),
        ],
        outputs: &[
            "saiakera.comfy-catalog-describe.v1 (one resource card with catalog revision and diagnostics)",
        ],
        effects: "read-only GET probes over loopback HTTP; submits nothing, installs nothing, mutates nothing",
        errors: &[
            "comfy_backend_unavailable",
            "comfy_catalog_endpoint_absent",
            "comfy_catalog_oversized",
            "comfy_catalog_stale",
            "comfy_invalid_catalog_request",
            "comfy_incompatible_backend",
            "comfy_node_unavailable",
            "comfy_unprotected_transport",
        ],
        example: "saiakera media catalog describe KSampler",
    },
    OperationSpec {
        name: "media-prompt-validate",
        aliases: &["media prompt validate"],
        summary: "Validate one composed ComfyUI API graph against the adopted server's authoritative catalog revision without executing anything: bounded diagnostics (unknown nodes, missing required inputs, dangling links, raw port-type mismatches as errors; unknown fields and dynamic sentinel values preserved as unknown) plus the declared node-package and model requirements emitted beside the workflow digest; graph-level integer seeds stay exact u64 while job submission keeps its v1 seed cap",
        keywords: &[
            "comfyui",
            "media",
            "prompt",
            "validate",
            "workflow",
            "graph",
            "ports",
            "requirements",
        ],
        scope: "existing local ComfyUI endpoint catalog (read-only authoring check)",
        surface: "library",
        requires_feature: None,
        requires_grant: "none",
        required_capabilities: &[],
        inputs: &[
            input(
                "workflow",
                "string path or -",
                None,
                true,
                Some(
                    "bounded API-format graph file (1 MiB), or - for stdin; saiakera sentinels allowed",
                ),
            ),
            input(
                "expected_revision",
                "string hex",
                None,
                false,
                Some(
                    "catalog revision the graph was authored against; a mismatch is comfy_prompt_stale",
                ),
            ),
            input(
                "endpoint",
                "string URL",
                None,
                false,
                Some(
                    "loopback HTTP origin; default SAIAKERA_COMFY_ENDPOINT or http://127.0.0.1:8188",
                ),
            ),
        ],
        outputs: &[
            "saiakera.comfy-prompt-validation.v1 (valid flag, bounded diagnostics, workflow digest and declared requirements)",
        ],
        effects: "read-only GET probes over loopback HTTP; submits nothing, executes nothing, mutates nothing; the graph file or stdin document is bounded and refused whole when oversized",
        errors: &[
            "comfy_backend_unavailable",
            "comfy_catalog_endpoint_absent",
            "comfy_catalog_oversized",
            "comfy_incompatible_backend",
            "comfy_invalid_workflow",
            "comfy_prompt_stale",
            "comfy_unprotected_transport",
        ],
        example: "saiakera media prompt validate workflow.json --expected-revision=HEX",
    },
    OperationSpec {
        name: "media-blueprint-import",
        aliases: &["media blueprint import"],
        summary: "Import one ComfyUI API prompt or visual workflow document separately into a blueprint record preserving the source verbatim beside the compiled API graph: visual widgets map in served schema order, reroutes pass through, supported subgraphs (definitions.subgraphs) expand under stable ids, and unsupported frontend-only behavior (muted/bypassed nodes, App Mode bindings, group nodes, unbound subgraph ports) refuses with bounded actionable diagnostics instead of dropping fields; declared node-package/model requirements ride beside the graph and unresolved dependencies stay unknown",
        keywords: &[
            "comfyui",
            "media",
            "blueprint",
            "import",
            "workflow",
            "visual",
            "subgraph",
            "ports",
            "requirements",
        ],
        scope: "existing local ComfyUI endpoint catalog or a served /object_info document file (read-only authoring conversion)",
        surface: "library",
        requires_feature: None,
        requires_grant: "none",
        required_capabilities: &[],
        inputs: &[
            input(
                "document",
                "string path or -",
                None,
                true,
                Some(
                    "bounded API prompt or visual workflow file (1 MiB), or - for stdin",
                ),
            ),
            input(
                "kind",
                "string enum",
                None,
                false,
                Some("api or visual; auto-detected from the document shape when omitted"),
            ),
            input(
                "catalog",
                "string path or none",
                None,
                false,
                Some(
                    "served /object_info document file, or none for snapshot-less import (requirements stay unknown); omitted fetches the adopted endpoint live",
                ),
            ),
            input(
                "expected_revision",
                "string hex",
                None,
                false,
                Some(
                    "catalog revision the compiled graph was authored against; a mismatch is comfy_prompt_stale",
                ),
            ),
        ],
        outputs: &[
            "saiakera.comfy-blueprint.v1 (preserved source, compiled prompt, workflow digest, explicit ports, declared requirements, classified diagnostics)",
        ],
        effects: "read-only GET probes when the catalog is fetched live; submits nothing, executes nothing, mutates nothing; the source document is bounded and refused whole when oversized",
        errors: &[
            "comfy_backend_unavailable",
            "comfy_blueprint_connection_invalid",
            "comfy_blueprint_dangling_reference",
            "comfy_blueprint_frontend_unsupported",
            "comfy_blueprint_invalid_source",
            "comfy_blueprint_widget_mismatch",
            "comfy_catalog_endpoint_absent",
            "comfy_catalog_oversized",
            "comfy_incompatible_backend",
            "comfy_prompt_stale",
            "comfy_unprotected_transport",
        ],
        example: "saiakera media blueprint import workflow.json --kind=visual --catalog=object-info.json",
    },
    OperationSpec {
        name: "media-blueprint-compose",
        aliases: &["media blueprint compose"],
        summary: "Compose two imported blueprint fragments through explicit named ports: node ids remap to stable fragment-prefixed forms recorded in the manifest, connections rewire named target inputs to named source ports, both sources stay retained verbatim beside digests, and the merged dependency requirements ride beside the executable composed prompt; unknown ports, duplicate targets and snapshot type mismatches refuse with bounded diagnostics",
        keywords: &[
            "comfyui",
            "media",
            "blueprint",
            "compose",
            "fragments",
            "ports",
            "manifest",
            "requirements",
        ],
        scope: "two saiakera.comfy-blueprint.v1 records plus an existing local ComfyUI endpoint catalog or a served /object_info document file (read-only authoring composition)",
        surface: "library",
        requires_feature: None,
        requires_grant: "none",
        required_capabilities: &[],
        inputs: &[
            input(
                "left",
                "string path",
                None,
                true,
                Some("first saiakera.comfy-blueprint.v1 record file"),
            ),
            input(
                "right",
                "string path",
                None,
                true,
                Some("second saiakera.comfy-blueprint.v1 record file"),
            ),
            input(
                "names",
                "string list",
                None,
                true,
                Some("the two fragment names, in positional order"),
            ),
            input(
                "connect",
                "string list",
                None,
                false,
                Some(
                    "connections FROMFRAG:FROMPORT>TOFRAG:TONODE.TOINPUT, comma-separated",
                ),
            ),
            input(
                "catalog",
                "string path or none",
                None,
                false,
                Some(
                    "served /object_info document file, or none to merge fragment manifests unchanged; omitted fetches the adopted endpoint live",
                ),
            ),
        ],
        outputs: &[
            "saiakera.comfy-blueprint-composition.v1 (merged executable prompt, retained sources, stable id map, applied connections, declared requirements)",
        ],
        effects: "read-only GET probes when the catalog is fetched live; submits nothing, executes nothing, mutates nothing",
        errors: &[
            "comfy_backend_unavailable",
            "comfy_blueprint_connection_invalid",
            "comfy_blueprint_dangling_reference",
            "comfy_blueprint_invalid_source",
            "comfy_blueprint_port_unknown",
            "comfy_catalog_endpoint_absent",
            "comfy_catalog_oversized",
            "comfy_incompatible_backend",
            "comfy_prompt_stale",
            "comfy_prompt_type_mismatch",
            "comfy_unprotected_transport",
        ],
        example: "saiakera media blueprint compose left.json right.json --names=left,right --connect=left:6#0>right:3.positive --catalog=object-info.json",
    },
    OperationSpec {
        name: "media-deps-plan",
        aliases: &["media deps plan"],
        summary: "Plan workflow dependency resolution without resolving anything: node mapping delegates to comfy-cli deps-in-workflow when the pinned tool is present, the declared requirements are compared against the actual catalog snapshot with dynamic requirements marked unknown, incompatible exact node pins are attributed conflicts with separate profiles proposed instead of a silent version choice, and the declared active environment is digested before and after; tool absence degrades the plan status instead of fabricating a mapping",
        keywords: &[
            "comfyui",
            "media",
            "dependencies",
            "deps",
            "comfy-cli",
            "uv",
            "lock",
            "conflict",
            "profiles",
            "requirements",
        ],
        scope: "workflow files plus explicitly named comfy-cli/uv binaries and a read-only catalog snapshot or file; noninteractive, staging-only writes",
        surface: "library",
        requires_feature: None,
        requires_grant: "none",
        required_capabilities: &[],
        inputs: &[
            input(
                "workflows",
                "string path list",
                None,
                true,
                Some("one or more workflow files; each is a profile attributed by file name"),
            ),
            input(
                "pins",
                "string list",
                None,
                false,
                Some("exact node-pack pins PACK@VERSION, comma-separated, applied to every profile"),
            ),
            input(
                "requirements",
                "string list",
                None,
                false,
                Some("declared Python requirements handed verbatim to uv at capture, comma-separated"),
            ),
            input(
                "catalog",
                "string path or none",
                None,
                false,
                Some("served /object_info document file or none; omitted compares against no catalog (not_compared)"),
            ),
            input(
                "comfy_cli",
                "string path",
                None,
                false,
                Some("comfy-cli binary to delegate deps-in-workflow to; omitted resolves the trusted comfy name on PATH"),
            ),
            input(
                "uv",
                "string path",
                None,
                false,
                Some("uv binary for capture; omitted resolves the trusted uv name on PATH"),
            ),
            input(
                "workspace",
                "string path",
                None,
                false,
                Some("ComfyUI workspace comfy-cli runs deps-in-workflow against"),
            ),
            input(
                "active_env",
                "string path",
                None,
                false,
                Some("active environment directory digested before and after; omitted leaves intactness unrecorded"),
            ),
        ],
        outputs: &[
            "saiakera.comfy-deps-plan.v1 (ready/conflict/degraded status, upstream mapping compared with the catalog, attributed conflicts with proposed profiles, tool observations, active-environment digests, plan digest, counters)",
        ],
        effects: "runs the named upstream tools noninteractively (stdin closed) with outputs only inside private staging directories; submits nothing, executes no workflow, installs nothing, mutates no active environment",
        errors: &[
            "comfy_deps_invalid_request",
        ],
        example: "saiakera media deps plan workflow.json --catalog=object-info.json --active-env=.venv",
    },
    OperationSpec {
        name: "media-deps-lock",
        aliases: &["media deps lock"],
        summary: "Capture the aggregate runtime lock for a reviewed deps plan: Python resolution delegates to upstream uv in staging, the native uv.lock bytes are referenced by exact digest and their wheel identities and hashes carried verbatim beside node pack versions, model digests or unknowns, Python/Torch/platform provenance and license status; a conflicted or stale plan, a missing uv or an unresolvable requirement set refuses with no lock and no chosen version",
        keywords: &[
            "comfyui",
            "media",
            "dependencies",
            "runtime-lock",
            "uv.lock",
            "comfy-cli",
            "capture",
            "wheels",
            "hashes",
        ],
        scope: "the same inputs as media deps plan plus the reviewed plan digest; staging-only resolution, no storage or activation",
        surface: "library",
        requires_feature: None,
        requires_grant: "none",
        required_capabilities: &[],
        inputs: &[
            input(
                "plan_digest",
                "string hex",
                None,
                true,
                Some("the saiakera.comfy-deps-plan.v1 plan digest reviewed by the operator; a mismatch is comfy_deps_stale_plan"),
            ),
            input(
                "workflows",
                "string path list",
                None,
                true,
                Some("the same workflow files the plan reviewed, in the same order"),
            ),
        ],
        outputs: &[
            "saiakera.comfy-runtime-lock.v1 (native uv.lock reference by digest, exact wheel identities, node packs with pins, model digests or unknowns, environment provenance, license status)",
        ],
        effects: "runs uv lock once in a private staging directory and discards it after capture; never invents or rewrites a uv.lock, never mutates the active environment (verified by digest), installs and activates nothing",
        errors: &[
            "comfy_deps_active_env_changed",
            "comfy_deps_conflict",
            "comfy_deps_invalid_request",
            "comfy_deps_stale_plan",
            "comfy_deps_tool_failed",
            "comfy_deps_tool_missing",
        ],
        example: "saiakera media deps lock workflow.json --plan-digest=HEX --requirements=packaging==24.2",
    },
    OperationSpec {
        name: "media-install-plan",
        aliases: &["media install plan"],
        summary: "Plan a private headless ComfyUI installation read-only: observe the pinned comfy-cli (version plus install help naming the uv route) and uv, and digest the approved minimal profile (pinned ComfyUI commit plus pinned checkpoint), the download/disk budgets and the target store, so an explicit maintenance grant at apply binds exactly what was reviewed; a missing tool or an unpinned comfy-cli degrades the plan with named unknowns and apply refuses it",
        keywords: &[
            "comfyui",
            "media",
            "install",
            "provision",
            "private",
            "pinned",
            "comfy-cli",
            "uv",
            "plan",
            "budget",
        ],
        scope: "the private store target only; read-only planning over installed tool help and versions",
        surface: "library",
        requires_feature: None,
        requires_grant: "none",
        required_capabilities: &[],
        inputs: &[
            input(
                "cache",
                "string path",
                None,
                false,
                Some("private store root the grant binds; default SAIAKERA_COMFY_CACHE or the per-user comfy cache"),
            ),
            input(
                "comfy_cli",
                "string path",
                None,
                false,
                Some("named comfy-cli binary; default resolves the trusted comfy name on PATH"),
            ),
            input(
                "uv",
                "string path",
                None,
                false,
                Some("named uv binary; default resolves the trusted uv name on PATH"),
            ),
            input(
                "download_budget",
                "u64 bytes",
                None,
                false,
                Some("grant-bound download budget in bytes; default the minimal-profile budget"),
            ),
            input(
                "disk_budget",
                "u64 bytes",
                None,
                false,
                Some("grant-bound expanded-disk budget in bytes; default the minimal-profile budget"),
            ),
        ],
        outputs: &[
            "saiakera.comfy-install-plan.v1 (ready/degraded status, pinned tool observations with install help, approved sources, budgets, target, required probe nodes, plan digest, counters)",
        ],
        effects: "bounded local version/help probes only; writes nothing, fetches nothing, installs nothing",
        errors: &[
            "comfy_install_invalid_request",
        ],
        example: "saiakera media install plan --cache=DIR --comfy-cli=PATH",
    },
    OperationSpec {
        name: "media-install-status",
        aliases: &["media install status"],
        summary: "Report the private ComfyUI store read-only: retained generations with their observed ComfyUI/Python/torch versions and checkpoint digests, the active selection, and honest unknowns for unverifiable manifests; an empty store is a report (installed=false), so the CPU baseline stays usable without Python",
        keywords: &[
            "comfyui",
            "media",
            "install",
            "status",
            "diagnostics",
            "generations",
            "manifest",
        ],
        scope: "the private store target only; no server launch, no catalog fetch",
        surface: "library",
        requires_feature: None,
        requires_grant: "none",
        required_capabilities: &[],
        inputs: &[
            input(
                "cache",
                "string path",
                None,
                false,
                Some("private store root to inspect; default SAIAKERA_COMFY_CACHE or the per-user comfy cache"),
            ),
        ],
        outputs: &[
            "saiakera.comfy-install-status.v1 (installed flag, active instance and version, generation summaries, unknowns)",
        ],
        effects: "reads store documents only; launches nothing, writes nothing",
        errors: &[
            "comfy_install_provision_failed",
        ],
        example: "saiakera media install status --cache=DIR",
    },
    OperationSpec {
        name: "media-update-plan",
        aliases: &["media update plan"],
        summary: "Plan a managed ComfyUI runtime update read-only (SAI-234): the nested pinned install plan for the candidate plus the current generation's exact environment references (ComfyUI commit, Python, torch, toolchain versions, catalog revision, checkpoint digests) and the desired-profile/recipe identities, under one reviewed plan digest an apply must present unchanged; apply itself reconciles interrupted operations, stages separately, verifies staged catalog and portrait-recipe smoke plus the capability diff, and only then activates atomically with the previous generation retained. Planning writes nothing and launches no server; a missing current runtime is reported as an unknown, never invented",
        keywords: &[
            "comfyui",
            "media",
            "update",
            "roll",
            "back",
            "rollback",
            "runtime",
            "smoke",
            "capability",
            "diff",
            "reconcile",
            "plan",
        ],
        scope: "the private store target only; read-only planning over installed tool help and stored manifests",
        surface: "library",
        requires_feature: None,
        requires_grant: "none",
        required_capabilities: &[],
        inputs: &[
            input(
                "cache",
                "string path",
                None,
                false,
                Some("private store root the grant binds; default SAIAKERA_COMFY_CACHE or the per-user comfy cache"),
            ),
            input(
                "comfy_cli",
                "string path",
                None,
                false,
                Some("named comfy-cli binary; default resolves the trusted comfy name on PATH"),
            ),
            input(
                "uv",
                "string path",
                None,
                false,
                Some("named uv binary; default resolves the trusted uv name on PATH"),
            ),
            input(
                "download_budget",
                "u64 bytes",
                None,
                false,
                Some("grant-bound download budget in bytes; default the minimal-profile budget"),
            ),
            input(
                "disk_budget",
                "u64 bytes",
                None,
                false,
                Some("grant-bound expanded-disk budget in bytes; default the minimal-profile budget"),
            ),
        ],
        outputs: &[
            "saiakera.comfy-update-plan.v1 (ready/degraded status, nested install plan, current instance and exact environment references, desired-profile digest, smoke recipe identity, plan digest, unknowns, counters)",
        ],
        effects: "bounded local version/help probes and manifest reads only; writes nothing, fetches nothing, stages nothing, activates nothing",
        errors: &[
            "comfy_install_invalid_request",
            "comfy_install_provision_failed",
        ],
        example: "saiakera media update plan --cache=DIR --comfy-cli=PATH",
    },
    OperationSpec {
        name: "media-models-plan",
        aliases: &["media models plan"],
        summary: "Plan one bounded model download read-only: digest the pinned descriptor (Blake3, filename, role, optional size, declared license with acceptance, single local-file or loopback-HTTP source), the download budget and the target store, and report required space, bytes already present (published blob or resumable partial) and the license position without fetching anything; apply re-derives the digest, resumes retained partials, verifies size+digest and publishes atomically",
        keywords: &[
            "comfyui",
            "media",
            "models",
            "download",
            "resume",
            "shared",
            "digest",
            "license",
            "plan",
            "budget",
        ],
        scope: "the private model store under the ComfyUI cache only; local fixture files and loopback HTTP sources (real HTTPS is NOT_RUN)",
        surface: "library",
        requires_feature: None,
        requires_grant: "none",
        required_capabilities: &[],
        inputs: &[
            input(
                "cache",
                "string path",
                None,
                false,
                Some("private store root the plan binds; default SAIAKERA_COMFY_CACHE or the per-user comfy cache"),
            ),
            input(
                "file",
                "string",
                None,
                true,
                Some("single-component model filename inside the role tree"),
            ),
            input(
                "role",
                "string",
                None,
                true,
                Some("compatible ComfyUI role: checkpoints|loras|vae|clip|unet|controlnet|embeddings"),
            ),
            input(
                "blake3",
                "64 lowercase hex",
                None,
                true,
                Some("pinned Blake3 of the exact artifact bytes; always re-verified before publication"),
            ),
            input(
                "size",
                "u64 bytes",
                None,
                false,
                Some("pinned exact size when known; re-verified before publication"),
            ),
            input(
                "license",
                "string",
                None,
                true,
                Some("license declared for this model (for example CreativeML OpenRAIL-M for SD1.5); recorded without secrets"),
            ),
            input(
                "license_accepted",
                "boolean flag",
                None,
                false,
                Some("explicit license acceptance; without it planning reports license_not_accepted and download refuses before any fetch"),
            ),
            input(
                "source_file_or_source",
                "string path or loopback URL",
                None,
                true,
                Some("exactly one approved source: --source-file=PATH (local fixture) or --source=URL (loopback HTTP with Range resume); credential authorities are refused"),
            ),
            input(
                "download_budget",
                "u64 bytes",
                None,
                false,
                Some("grant-bound download budget in bytes; default derives from a pinned --size"),
            ),
        ],
        outputs: &[
            "saiakera.model-download-plan.v1 (ready/already_present/license_not_accepted/degraded status, required/present/additional bytes, license position, source, budgets, plan digest, counters)",
        ],
        effects: "metadata/stat reads only; writes nothing, fetches nothing, connects nowhere",
        errors: &[
            "comfy_model_invalid_request",
            "comfy_model_source_not_approved",
        ],
        example: "saiakera media models plan --cache=DIR --file=v1-5-pruned-emaonly.safetensors --role=checkpoints --blake3=HEX --size=N --license=TEXT --license-accepted --source-file=PATH",
    },
    OperationSpec {
        name: "media-models-status",
        aliases: &["media models status"],
        summary: "Report the shared model store read-only: registered models by digest with role, size, license position, managed-vs-external origin and profile references, resumable partials, and honest unknowns (corrupt profiles, orphan blobs); external host paths stay in the private index and generated YAML, and an empty store is a report, not an error",
        keywords: &[
            "comfyui",
            "media",
            "models",
            "status",
            "shared",
            "external",
            "profiles",
            "partials",
        ],
        scope: "the private model store under the ComfyUI cache only; no hashing, no server launch",
        surface: "library",
        requires_feature: None,
        requires_grant: "none",
        required_capabilities: &[],
        inputs: &[
            input(
                "cache",
                "string path",
                None,
                false,
                Some("private store root to inspect; default SAIAKERA_COMFY_CACHE or the per-user comfy cache"),
            ),
        ],
        outputs: &[
            "saiakera.model-status.v1 (path-free model entries with origin/license/references/presence, profile ids, partials, unknowns)",
        ],
        effects: "reads store documents only; launches nothing, writes nothing, hashes nothing",
        errors: &[
            "comfy_model_store_invalid",
        ],
        example: "saiakera media models status --cache=DIR",
    },
    OperationSpec {
        name: "media-profiles-resolve",
        aliases: &["media profiles resolve"],
        summary: "Resolve one pinned creative model profile offline against the shared verified model store, the exact SAI-230 platform runtime lock it references, and an observed catalog snapshot file: model roles/versions, custom node-pack pins, Python requirements and recipe dependencies are reported per entry as ready, blocked or degraded with missing/incompatible resources named, unknown hashes and unknown licenses kept unknown, and nothing installed automatically or loaded in Rust",
        keywords: &[
            "comfyui",
            "media",
            "profiles",
            "models",
            "lock",
            "offline",
            "licenses",
            "drift",
        ],
        scope: "reads the pinned manifest file, the private model store under the ComfyUI cache, and optional captured lock/catalog files only; no network, no installs, no weight loading, no writes",
        surface: "library",
        requires_feature: None,
        requires_grant: "none",
        required_capabilities: &[],
        inputs: &[
            input(
                "profile-file",
                "string path",
                None,
                true,
                Some("pinned saiakera.model-creative-profile.v1 manifest to resolve offline"),
            ),
            input(
                "cache",
                "string path",
                None,
                false,
                Some("private model store root; default SAIAKERA_COMFY_CACHE or the per-user comfy cache"),
            ),
            input(
                "runtime-lock",
                "string path",
                None,
                false,
                Some("captured saiakera.comfy-runtime-lock.v1 document (SAI-230) the profile references; absent leaves lock state unobserved"),
            ),
            input(
                "catalog",
                "string path or none",
                None,
                false,
                Some("served /object_info document file, or none for snapshot-less resolution; never fetched live"),
            ),
        ],
        outputs: &[
            "saiakera.model-creative-resolution.v1 (overall ready/blocked/degraded, per-model verified/missing/mismatch/unknown_hash verdicts with separate license status, platform-lock and pin resolutions, recipe catalog drift, unknowns, counters, resolution digest)",
        ],
        effects: "reads store documents and re-hashes registered bytes in place; launches nothing, installs nothing, loads no weights, writes nothing",
        errors: &[
            "comfy_model_invalid_request",
            "comfy_model_conflict",
            "comfy_model_store_invalid",
        ],
        example: "saiakera media profiles resolve --profile-file=PROFILE.json --cache=DIR --runtime-lock=LOCK.json --catalog=object_info.json",
    },
    OperationSpec {
        name: "media-profiles-save",
        aliases: &["media profiles save"],
        summary: "Save one immutable creative-profile revision into the private store and activate it under a maintenance grant: earlier revisions stay retained for offline rollback, re-saving a version with different content is refused, and the receipt names the exact manifest digest now active",
        keywords: &[
            "comfyui",
            "media",
            "profiles",
            "save",
            "revision",
            "retained",
        ],
        scope: "the private creative-profile store under the ComfyUI cache only; no network, no installs, no weight loading",
        surface: "library",
        requires_feature: None,
        requires_grant: "maintenance",
        required_capabilities: &[],
        inputs: &[
            input(
                "profile-file",
                "string path",
                None,
                true,
                Some("pinned saiakera.model-creative-profile.v1 manifest to retain and activate"),
            ),
            input(
                "cache",
                "string path",
                None,
                false,
                Some("private store root; default SAIAKERA_COMFY_CACHE or the per-user comfy cache"),
            ),
            input(
                "date",
                "string date YYYY-MM-DD",
                None,
                false,
                Some("commit date recorded on the receipt; defaults to today (UTC)"),
            ),
        ],
        outputs: &[
            "saiakera.model-creative-receipt.v1 (kind save, previous and new versions, active manifest digest, retained revision count)",
        ],
        effects: "writes one immutable revision document and the active pointer under the store cache lock; downloads nothing, installs nothing",
        errors: &[
            "comfy_model_invalid_request",
            "comfy_model_conflict",
            "comfy_model_store_invalid",
            "permiso_denegado",
        ],
        example: "saiakera media profiles save --profile-file=PROFILE.json --maintenance-grant --cache=DIR",
    },
    OperationSpec {
        name: "media-profiles-rollback",
        aliases: &["media profiles rollback"],
        summary: "Roll a creative profile back to a retained immutable revision fully offline under a maintenance grant: only the active pointer moves, no revision is deleted, and a missing revision is refused with the active profile unchanged",
        keywords: &[
            "comfyui",
            "media",
            "profiles",
            "rollback",
            "revision",
            "offline",
        ],
        scope: "the private creative-profile store under the ComfyUI cache only; no network, no installs, no weight loading",
        surface: "library",
        requires_feature: None,
        requires_grant: "maintenance",
        required_capabilities: &[],
        inputs: &[
            input(
                "profile",
                "string",
                None,
                true,
                Some("creative profile identity whose retained revision becomes active"),
            ),
            input(
                "to",
                "string",
                None,
                true,
                Some("retained profile version to restore exactly"),
            ),
            input(
                "cache",
                "string path",
                None,
                false,
                Some("private store root; default SAIAKERA_COMFY_CACHE or the per-user comfy cache"),
            ),
            input(
                "date",
                "string date YYYY-MM-DD",
                None,
                false,
                Some("commit date recorded on the receipt; defaults to today (UTC)"),
            ),
        ],
        outputs: &[
            "saiakera.model-creative-receipt.v1 (kind rollback, previous and restored versions, restored manifest digest, retained revision count)",
        ],
        effects: "rewrites only the active pointer under the store cache lock; deletes nothing, downloads nothing, installs nothing",
        errors: &[
            "comfy_model_profile_revision_not_found",
            "comfy_model_store_invalid",
            "permiso_denegado",
        ],
        example: "saiakera media profiles rollback --profile=portrait-sd15 --to=1 --maintenance-grant --cache=DIR",
    },
    OperationSpec {
        name: "media-profiles-active",
        aliases: &["media profiles active"],
        summary: "Report the currently active creative-profile revision for one profile id from the private store, digest-checked against its pointer; no retained revision is reported as an explicit null, never as an invented profile",
        keywords: &["comfyui", "media", "profiles", "active", "status"],
        scope: "reads the private creative-profile store under the ComfyUI cache only; no network, no writes",
        surface: "library",
        requires_feature: None,
        requires_grant: "none",
        required_capabilities: &[],
        inputs: &[
            input(
                "profile",
                "string",
                None,
                true,
                Some("creative profile identity to report"),
            ),
            input(
                "cache",
                "string path",
                None,
                false,
                Some("private store root; default SAIAKERA_COMFY_CACHE or the per-user comfy cache"),
            ),
        ],
        outputs: &[
            "saiakera.model-creative-profile.v1 (the active retained manifest, or an explicit null document when none is retained)",
        ],
        effects: "reads store documents only; launches nothing, writes nothing",
        errors: &["comfy_model_store_invalid"],
        example: "saiakera media profiles active --profile=portrait-sd15 --cache=DIR",
    },
    OperationSpec {
        name: "media-recipe-describe",
        aliases: &["media recipe describe"],
        summary: "Describe one versioned media recipe (typed inputs and outputs, workflow template digest, declared runtime requirements in the shared graph-requirements shape, recipe-declared paid node classes) with its readiness under an observed catalog snapshot — ready, blocked or unknown with separated missing-model, missing-node and unauthorized-paid lists — without installing or running anything; the comfy-image capability the recipe parameterizes is named apart from the recipe identity",
        keywords: &[
            "comfyui",
            "media",
            "recipe",
            "portrait",
            "descriptor",
            "readiness",
            "requirements",
            "capability",
        ],
        scope: "existing local ComfyUI endpoint catalog, a catalog file, or no snapshot (read-only recipe assessment)",
        surface: "library",
        requires_feature: None,
        requires_grant: "none",
        required_capabilities: &[],
        inputs: &[
            input(
                "recipe",
                "string",
                None,
                false,
                Some("recipe id; default character-portrait; an unknown id is comfy_recipe_unknown"),
            ),
            input(
                "catalog",
                "string path or none",
                None,
                false,
                Some("served /object_info document file or none for snapshot-less readiness (unknown); omitted fetches the adopted endpoint live"),
            ),
            input(
                "model",
                "string",
                None,
                false,
                Some("checkpoint filename readiness is judged for; the portrait recipe requires one"),
            ),
            input(
                "authorized",
                "string list",
                None,
                false,
                Some("resource ids the caller authorizes; unauthorized paid node classes block readiness"),
            ),
            input(
                "endpoint",
                "string URL",
                None,
                false,
                Some(
                    "loopback HTTP origin; default SAIAKERA_COMFY_ENDPOINT or http://127.0.0.1:8188",
                ),
            ),
        ],
        outputs: &[
            "saiakera.comfy-media-recipe-describe.v1 (descriptor with typed inputs/outputs, template digest, declared requirements and paid classes, plus separated readiness)",
        ],
        effects: "read-only GET probes when the catalog is fetched live; submits nothing, installs nothing, mutates nothing",
        errors: &[
            "comfy_backend_unavailable",
            "comfy_catalog_endpoint_absent",
            "comfy_catalog_oversized",
            "comfy_incompatible_backend",
            "comfy_recipe_unknown",
            "comfy_unprotected_transport",
        ],
        example: "saiakera media recipe describe --catalog=object-info.json --model=MODEL.safetensors",
    },
    OperationSpec {
        name: "media-recipe-plan",
        aliases: &["media recipe plan"],
        summary: "Compile one typed recipe authoring request (short semantic prompt, checkpoint model, seed, steps, cfg, size, explicit authorizations, optional runtime-lock digest) into a declarative digest-bound plan: the bound workflow beside template and bound digests, derived requirements in the shared graph-requirements shape under the catalog revision it was authored against, and the paid node classes actually in use; a missing model, an invalid bound graph, a stale expected revision or an unauthorized paid node refuses compilation with nothing submitted",
        keywords: &[
            "comfyui",
            "media",
            "recipe",
            "portrait",
            "plan",
            "compile",
            "typed",
            "declarative",
            "digest",
        ],
        scope: "existing local ComfyUI endpoint catalog, a catalog file, or snapshot-less (read-only authoring compilation)",
        surface: "library",
        requires_feature: None,
        requires_grant: "none",
        required_capabilities: &[],
        inputs: &[
            input(
                "recipe",
                "string",
                None,
                false,
                Some("recipe id; default character-portrait"),
            ),
            input("prompt", "string", None, true, Some("short semantic request; at most 8192 bytes")),
            input("negative_prompt", "string", None, false, Some("at most 8192 bytes")),
            input(
                "model",
                "string",
                None,
                true,
                Some("checkpoint filename; refused with comfy_model_missing when an observed snapshot does not catalog it"),
            ),
            input("seed", "integer", None, false, Some("0..65535 in v1, generative seed field; default 42")),
            input("steps", "integer", None, false, Some("1..65535; default 20")),
            input("cfg", "number", None, false, Some("finite, 0..100; default 7.0")),
            input("width", "integer", Some("px"), false, Some("16..8192; default 512")),
            input("height", "integer", Some("px"), false, Some("16..8192; default 512")),
            input(
                "catalog",
                "string path or none",
                None,
                false,
                Some("served /object_info document file or none for snapshot-less compilation (requirements stay unknown); omitted fetches the adopted endpoint live"),
            ),
            input(
                "expected_revision",
                "string hex",
                None,
                false,
                Some("catalog revision the authoring targets; a mismatch is comfy_prompt_stale"),
            ),
            input(
                "authorized",
                "string list",
                None,
                false,
                Some("resource ids explicitly authorized; a paid node class in use without one is comfy_recipe_paid_node_unauthorized"),
            ),
            input(
                "runtime_lock_digest",
                "string hex",
                None,
                false,
                Some("optional saiakera.comfy-runtime-lock.v1 digest recorded verbatim in the plan"),
            ),
            input(
                "endpoint",
                "string URL",
                None,
                false,
                Some(
                    "loopback HTTP origin; default SAIAKERA_COMFY_ENDPOINT or http://127.0.0.1:8188",
                ),
            ),
        ],
        outputs: &[
            "saiakera.comfy-recipe-plan.v1 (typed inputs, bound workflow, template and bound digests, derived requirements beside the catalog revision, paid nodes, authorizations, plan digest)",
        ],
        effects: "read-only GET probes when the catalog is fetched live; submits nothing, executes nothing, mutates nothing",
        errors: &[
            "comfy_backend_unavailable",
            "comfy_catalog_endpoint_absent",
            "comfy_catalog_oversized",
            "comfy_incompatible_backend",
            "comfy_invalid_workflow",
            "comfy_model_missing",
            "comfy_prompt_stale",
            "comfy_recipe_invalid_request",
            "comfy_recipe_paid_node_unauthorized",
            "comfy_recipe_unknown",
            "comfy_unprotected_transport",
        ],
        example: "saiakera media recipe plan --prompt=\"portrait of a lighthouse keeper\" --model=MODEL.safetensors --catalog=object-info.json",
    },
    OperationSpec {
        name: "media-recipe-run",
        aliases: &["media recipe run"],
        summary: "Execute one compiled recipe plan through the existing job store after re-validating it before any effect: plan digest and recipe version, bound-workflow identity, paid node authorizations against the run-time caller list, and catalog-revision staleness, model presence and graph validity against the observed snapshot; a stale, unauthorized or model-missing plan refuses with no store writes and no submission, while a passing plan publishes the verified artifact with its jobs receipt plus comfy evidence exactly like media image",
        keywords: &[
            "comfyui",
            "media",
            "recipe",
            "portrait",
            "run",
            "execute",
            "plan",
            "stale",
            "paid",
        ],
        scope: "one saiakera.comfy-recipe-plan.v1 record over the job store and the adopted local ComfyUI endpoint",
        surface: "library",
        requires_feature: None,
        requires_grant: "none",
        required_capabilities: &[],
        inputs: &[
            input(
                "plan",
                "string path",
                None,
                true,
                Some("saiakera.comfy-recipe-plan.v1 record file written by media recipe plan"),
            ),
            input("store", "string path", None, true, Some("existing local job store directory (created only after every gate passes)")),
            input("idempotency_key", "string", None, true, None),
            input("expires_on", "string AAAA-MM-DD", None, true, None),
            input(
                "catalog",
                "string path or none",
                None,
                false,
                Some("served /object_info document file or none; omitted fetches the adopted endpoint live and gates against its revision"),
            ),
            input(
                "authorized",
                "string list",
                None,
                false,
                Some("run-time authorizations; every paid node class in the plan must appear here or execution refuses before effects"),
            ),
            input(
                "endpoint",
                "string URL",
                None,
                false,
                Some(
                    "loopback HTTP origin; default SAIAKERA_COMFY_ENDPOINT or http://127.0.0.1:8188",
                ),
            ),
        ],
        outputs: &[
            "recipe identity block (recipe id, version, capability, plan digest)",
            "saiakera.jobs-report.v1 (job view)",
            "job artifact handle with verified digest",
            "publication receipt bound to the handle",
            "comfy evidence (version, prompt id, workflow digest, duration)",
        ],
        effects: "writes the local jobs store only after every pre-effect gate passes; submits at most once to the adopted loopback ComfyUI and reconciles by client id instead of resending; never calls the global interrupt",
        errors: &[
            "comfy_backend_unavailable",
            "comfy_incompatible_backend",
            "comfy_invalid_workflow",
            "comfy_model_missing",
            "comfy_prompt_rejected",
            "comfy_prompt_failed",
            "comfy_recipe_invalid_request",
            "comfy_recipe_paid_node_unauthorized",
            "comfy_recipe_stale_plan",
            "comfy_recipe_unknown",
            "outcome_unknown",
            "idempotency_conflict",
            "insufficient_quota",
            "permiso_denegado",
        ],
        example: "saiakera media recipe run portrait-plan.json STORE --idempotency-key=K --expires=YYYY-MM-DD",
    },
    // SAI-247: media provenance inspection on the granted
    // agent surfaces. The same bounded summary
    // (saiakera.media-provenance-summary.v1) is published by
    // the CLI (`provenance --summary`, operator-named path),
    // the MCP discovery door and the Code Mode media broker
    // function — the latter two only over artifacts the
    // host fixed, referenced by their Blake3 digests.
    // SAI-255 fixes up to eight candidates per session;
    // discovery emits each digest and one call inspects
    // one candidate, with no reconfiguration between them.
    OperationSpec {
        name: "media-provenance",
        aliases: &[
            "media provenance",
            "saiakera_media_provenance",
            "provenance",
        ],
        summary: "Read-only media provenance inspection by emitted reference: a host-fixed candidate digest (up to eight per session), a job:<job_id>:<digest> handle reference, or a candidate:<candidate_id> reference resolved at call time against the host-fixed stores, so artifacts produced during this session inspect without reconfiguring (SAI-255): bounded attributed summary (measured, declared, observed_historical and unknown kept separate, report seal cited), never approval and never a client-supplied path",
        keywords: &[
            "comfyui",
            "media",
            "provenance",
            "artifact",
            "digest",
            "attribution",
            "receipt",
            "seed",
        ],
        scope: "the host-fixed media artifacts (at most eight per session) and their host-fixed generation receipts, plus artifacts resolved at call time from the host-fixed job and rehearsal candidate stores under this session grant; the full report stays on the library/CLI surfaces",
        surface: "library",
        requires_feature: None,
        requires_grant: "provenance",
        required_capabilities: &[],
        inputs: MEDIA_PROVENANCE_INPUTS,
        outputs: &[
            "saiakera.media-provenance-summary.v1 (bounded attributed summary of the one referenced candidate, at most 8192 compact bytes; the Code Mode view adds only its budget block)",
        ],
        effects: "read-only; resolves the emitted reference against the host-fixed candidates/stores under this session grant and inspects those bytes and receipt in memory, writes and mutates nothing",
        errors: &[
            "provenance_foreign_reference",
            "provenance_stale_reference",
            "provenance_unavailable",
            "invalid_arguments",
        ],
        example: "saiakera_discover {\"media_provenance\": {\"ref\": \"<candidate Blake3 from topic provenance_digests or discovery>\"}}",
    },
    // SAI-154: the Orbe v2.1 authoring operations join the same
    // catalog, so a filtered topic query and the lens route
    // below name the descriptors a short brief actually needs
    // (compare behind the camera lens, review behind a board
    // or selected-render request, look behind the finish lens).
    // All three run in every build: the plan wire travels as
    // data over the CLI (`compare -`, `review -`) and the SDK,
    // and look resolution is library-pure.
    OperationSpec {
        name: "compare",
        aliases: &["sai.compare", "findBestTakes", "find-best-takes"],
        summary: "Find up to two intent-aware camera takes for an installed orrery plan, measuring every yaw view over shared resolved worlds without encoding images",
        keywords: &[
            "compare",
            "camera",
            "yaw",
            "orbit",
            "alternatives",
            "takes",
            "best",
            "intent",
        ],
        scope: "installed orrery plan (plan wire as data)",
        surface: "library",
        requires_feature: None,
        requires_grant: "none",
        required_capabilities: &[],
        inputs: &[
            input(
                "plan",
                "object",
                None,
                true,
                Some("orrery plan wire; travels as data, never a path"),
            ),
            input("limit", "integer", None, false, Some("at most 2 picks")),
            input(
                "images",
                "integer",
                None,
                false,
                Some("must be 0; compare encodes no image"),
            ),
        ],
        outputs: &[
            "saiakera.camera-compare.v1 (status review/no_match/incomplete, picks, per-candidate facts, gaps)",
        ],
        effects: "read-only; computes and returns, never writes or encodes an image",
        errors: &[
            "invalid_limit",
            "images_not_supported",
            "invalid_goals",
            "invalid_yaw_axis",
            "empty_candidates",
            "stale_revision",
        ],
        example: "sai.direct({scene:\"orrery\",seed:7n}) then film.findBestTakes(2)",
    },
    OperationSpec {
        name: "review",
        aliases: &["sai.preview", "preview", "board"],
        summary: "Select the decisive stills of a take (the board) as references and preview a reversible camera correction, revision-bound",
        keywords: &[
            "review", "board", "decisive", "stills", "render", "selected", "still", "images",
        ],
        scope: "installed orrery plan (plan wire as data)",
        surface: "library",
        requires_feature: None,
        requires_grant: "none",
        required_capabilities: &[],
        inputs: &[
            input(
                "plan",
                "object",
                None,
                true,
                Some("orrery plan wire; travels as data, never a path"),
            ),
            input(
                "frames",
                "array<integer>",
                Some("frame"),
                false,
                Some("ordered; at most 64 distinct; validated before drawing"),
            ),
            input(
                "limit",
                "integer",
                None,
                false,
                Some("0 (all decisive events) or 1..8"),
            ),
            input(
                "images",
                "integer",
                None,
                false,
                Some("0..8; digests travel, payloads are never attached"),
            ),
        ],
        outputs: &[
            "saiakera.review.v1 (event-derived still references, image-free events, coverage, sampling/projection/encoding counters)",
        ],
        effects: "read-only by default; an explicit image count may draw and encode stills but attaches no payload",
        errors: &[
            "invalid_limit",
            "invalid_images",
            "invalid_frames",
            "frame_out_of_range",
            "invalid_cursor",
            "stale_revision",
        ],
        example: "sai.preview(film) then sai.inspect(ref)",
    },
    OperationSpec {
        name: "look",
        aliases: &["sai.film.look"],
        summary: "Resolve a named finish look (dusk or wet-night) from its shared descriptor: visible material, fog and light defaults with unsupported effects reported, never certified",
        keywords: &[
            "look",
            "finish",
            "wet-night",
            "dusk",
            "surface",
            "fog",
            "flare",
            "rain",
        ],
        scope: "prepared scene parts under a named look",
        surface: "library",
        requires_feature: None,
        requires_grant: "none",
        required_capabilities: &[],
        inputs: &[
            input("name", "string", None, true, Some("dusk | wet-night")),
            input(
                "post_processing",
                "string",
                None,
                false,
                Some("named lens effects are reported unsupported, never certified"),
            ),
        ],
        outputs: &[
            "resolved look (descriptor defaults plus reported substitutions and unsupported effects)",
        ],
        effects: "read-only; resolves defaults, writes nothing",
        errors: &["unknown_look"],
        example: "sai.film(intent).scene(...).look(\"wet-night\").plan()",
    },
    OperationSpec {
        name: "finish-visibility",
        aliases: &["sai.finishVisibility", "finish"],
        summary: "Measure whether the native finish changes subject visibility at the same shot samples over the installed opaque rail fixture: judged verdicts, per-frame counts, full attributed evidence keys and the Director summary, with the finish module's stable rejection codes",
        keywords: &[
            "finish",
            "visibility",
            "rail",
            "fixture",
            "evidence",
            "verdict",
            "divergence",
            "occluder",
        ],
        scope: "native finish fixture (typed placements as data)",
        surface: "cli",
        requires_feature: None,
        requires_grant: "none",
        required_capabilities: &[],
        inputs: &[
            input(
                "finish_placements",
                "array<string>",
                None,
                false,
                Some("per-sample absent | rear | front; default [rear]; at most 8 samples"),
            ),
            input(
                "revision",
                "string",
                None,
                false,
                Some("bound into every evidence key; default the SAI-171 fixture revision"),
            ),
            input(
                "material",
                "string",
                None,
                false,
                Some("bound into every evidence key; default concrete"),
            ),
            input(
                "tolerance_pct",
                "number",
                Some("percentage points"),
                false,
                Some("finite, non-negative; default 1.0"),
            ),
            input(
                "required_samples",
                "integer",
                Some("frame"),
                false,
                Some("declared interval to cover; default the measured series length"),
            ),
            input(
                "transparent",
                "boolean",
                None,
                false,
                Some("declared transparency stays explicitly unverified"),
            ),
            input(
                "blur",
                "boolean",
                None,
                false,
                Some("declared blur stays explicitly unverified"),
            ),
            input(
                "style_preference",
                "string",
                None,
                false,
                Some("carried in the report, never judged"),
            ),
        ],
        outputs: &[
            "saiakera.finish-visibility.v1 (baseline/finish verdicts, divergences with both evidence references, per-frame counts, full baseline and finish evidence keys, Director summary)",
        ],
        effects: "read-only; measures the native opaque fixture over the shared baseline, encodes nothing, writes nothing",
        // SAI-220: `invalid_input` is the CLI/SDK transport's
        // parse code (unknown keys, ill-typed fields, malformed
        // JSON) — reachable on this surface, so the card
        // advertises it; the MCP recipe card below keeps
        // `invalid_arguments` there, its transport's parse code.
        errors: &[
            "invalid_arguments",
            "invalid_input",
            "incomplete_finish_attribution",
            "incomplete_frame_coverage",
            "invalid_tolerance",
            "incompatible_measurement_dimensions",
            "invalid_resolution",
            "identity_mismatch",
            "revision_mismatch",
            "camera_mismatch",
        ],
        example: "sai.finishVisibility({ finishPlacements: [\"rear\", \"front\"] })",
    },
];

/// One reviewed shot recipe (SAI-156): a fixed, typed
/// invocation over an installed descriptor, discovered and
/// described through the same registry as [`OPERATIONS`] and
/// run through the one `saiakera_run_recipe` MCP tool.
/// Adding a visual recipe appends one entry here; no tool
/// per method or output format is ever added for it. The
/// recipe id and its argument vocabulary mirror the
/// TypeScript SDK registry (`sai.compare`, `sai.preview`
/// and the still/detail inspectors of SAI-152/153), so one
/// intent names the same invocation on every surface.
#[derive(Debug, Clone, Copy)]
pub struct RecipeSpec {
    /// Canonical typed recipe id (`orrery-compare`).
    pub id: &'static str,
    /// Alternative accepted spellings of the id.
    pub aliases: &'static [&'static str],
    /// One-line English summary.
    pub summary: &'static str,
    /// Topic keywords matched by discovery queries.
    pub keywords: &'static [&'static str],
    /// Discoverable operation this recipe invokes through
    /// the shared SDK operation (`compare`, `review`, or
    /// the detail resolution over both).
    pub operation: &'static str,
    /// Installed direction descriptor the recipe binds to
    /// (`orrery`, SAI-150); intent forms name it in `scene`.
    pub descriptor: &'static str,
    /// Typed arguments the invocation accepts, with units
    /// and limits. Program text is never an argument.
    pub inputs: &'static [InputSpec],
    /// Published output shapes, in words.
    pub outputs: &'static [&'static str],
    /// What the invocation does to the world.
    pub effects: &'static str,
    /// Stable error codes the invocation can return.
    pub errors: &'static [&'static str],
    /// One runnable example reaching the invocation.
    pub example: &'static str,
}

/// Every reviewed recipe, in registration order (SAI-156).
/// The defaults each recipe reads when a field is omitted
/// are the SDK plan defaults of SAI-152/153: plan goals,
/// the published orrery yaw axis, limit 2 for compare,
/// limit 8 / images 0 / look `neutral` for review.
pub const RECIPES: &[RecipeSpec] = &[
    RecipeSpec {
        id: "orrery-compare",
        aliases: &["orrery_compare"],
        summary: "Intent-aware camera comparison over an installed orrery plan: up to two qualified takes, zero encoded images, compact candidate facts",
        keywords: &[
            "orrery", "compare", "camera", "yaw", "orbit", "takes", "intent", "best",
        ],
        operation: "compare",
        descriptor: "orrery",
        inputs: &[
            input(
                "intent",
                "object",
                None,
                false,
                Some(
                    "exactly one of intent | orrery_plan; {scene: \"orrery\", seed: decimal string} reads the descriptor defaults",
                ),
            ),
            input(
                "orrery_plan",
                "object",
                None,
                false,
                Some(
                    "installed orrery plan wire as data, never a path; exactly one of intent | orrery_plan",
                ),
            ),
            input(
                "goals",
                "array<string>",
                None,
                false,
                Some("show-transit | clear-subject; default: the plan goals"),
            ),
            input(
                "yaw_axis",
                "object",
                Some("degree"),
                false,
                Some("default: the published orrery sweep (17 views)"),
            ),
            input("limit", "integer", None, false, Some("1..=2; default 2")),
            input(
                "images",
                "integer",
                None,
                false,
                Some("must be 0; compare encodes no image"),
            ),
            input(
                "expected_revision",
                "string",
                None,
                false,
                Some("must equal the plan revision or the call is refused stale"),
            ),
        ],
        outputs: &[
            "saiakera.recipe-result.v1 wrapping the compact saiakera.camera-compare.v1 (status, picks with retained refs, candidate tuples [worst_frame, worst_fraction, occluded_frames, measured_frames, satisfied_goals, eligible], totals)",
        ],
        effects: "read-only; measures natively, encodes nothing, writes nothing; retains the full report in this session for orrery-inspect",
        errors: &[
            "unknown_recipe",
            "program_text_not_allowed",
            "result_too_large",
            "invalid_limit",
            "images_not_supported",
            "invalid_goals",
            "invalid_yaw_axis",
            "empty_candidates",
            "stale_revision",
            "invalid_plan_wire",
        ],
        example: "saiakera_run_recipe {\"recipe_id\": \"orrery-compare\", \"arguments\": {\"intent\": {\"scene\": \"orrery\", \"seed\": \"7\"}}}",
    },
    RecipeSpec {
        id: "orrery-review",
        aliases: &["orrery_review"],
        summary: "Decisive-review preview over an installed orrery plan: event-derived still references, image-free by default, revision-bound",
        keywords: &[
            "orrery", "review", "board", "decisive", "stills", "still", "preview", "render",
        ],
        operation: "review",
        descriptor: "orrery",
        inputs: &[
            input(
                "intent",
                "object",
                None,
                false,
                Some(
                    "exactly one of intent | orrery_plan; {scene: \"orrery\", seed: decimal string} reads the descriptor defaults",
                ),
            ),
            input(
                "orrery_plan",
                "object",
                None,
                false,
                Some(
                    "installed orrery plan wire as data, never a path; exactly one of intent | orrery_plan",
                ),
            ),
            input(
                "frames",
                "array<integer>",
                Some("frame"),
                false,
                Some("ordered; at most 64 distinct; validated before drawing"),
            ),
            input("limit", "integer", None, false, Some("1..=8; default 8")),
            input(
                "images",
                "integer",
                None,
                false,
                Some("0..=8; payloads are never attached, digests travel"),
            ),
            input(
                "look",
                "string",
                None,
                false,
                Some("neutral | blue-night; default neutral"),
            ),
            input(
                "cursor",
                "integer",
                None,
                false,
                Some("continuation offset for the default selection"),
            ),
            input(
                "expected_revision",
                "string",
                None,
                false,
                Some("must equal the plan revision or the call is refused stale"),
            ),
        ],
        outputs: &[
            "saiakera.recipe-result.v1 wrapping the compact saiakera.review.v1 (lean events, still references, coverage, sampling/projection/encoding counters counted apart)",
        ],
        effects: "read-only; retains the report and any encoded stills in this session for orrery-inspect without attaching payloads; writes nothing",
        errors: &[
            "unknown_recipe",
            "program_text_not_allowed",
            "result_too_large",
            "invalid_limit",
            "invalid_images",
            "invalid_frames",
            "frame_out_of_range",
            "invalid_cursor",
            "stale_revision",
            "invalid_look",
            "invalid_plan_wire",
        ],
        example: "saiakera_run_recipe {\"recipe_id\": \"orrery-review\", \"arguments\": {\"intent\": {\"scene\": \"orrery\", \"seed\": \"7\"}}}",
    },
    RecipeSpec {
        id: "orrery-inspect",
        aliases: &["orrery_inspect", "inspect"],
        summary: "Resolve one opaque retained reference (a compare detail handle or a review still reference) to its retained facts, drawing and encoding nothing",
        keywords: &[
            "inspect",
            "detail",
            "reference",
            "ref",
            "still",
            "facts",
            "retained",
        ],
        operation: "inspect (compare detail and review stills)",
        descriptor: "orrery",
        inputs: &[input(
            "ref",
            "string",
            None,
            true,
            Some("opaque reference minted by orrery-compare or orrery-review in this session"),
        )],
        outputs: &[
            "saiakera.recipe-result.v1 wrapping the retained candidate fact or still detail, byte-bounded",
        ],
        effects: "read-only pure read; never redraws, re-encodes or advances any job; mutates nothing",
        errors: &[
            "unknown_recipe",
            "program_text_not_allowed",
            "result_too_large",
            "no_retained_result",
            "foreign_reference",
            "stale_detail_reference",
            "foreign_detail_reference",
            "stale_review_reference",
            "foreign_review_reference",
        ],
        example: "saiakera_run_recipe {\"recipe_id\": \"orrery-inspect\", \"arguments\": {\"ref\": \"<reference from a compare pick or review still>\"}}",
    },
    // SAI-191: the SAI-169 evade-and-fall descriptor joins
    // the same registry. The id is the descriptor's own
    // (`evade-and-fall`, RECIPE_ID in
    // `crate::motion::evade_fall`); the brief intent mirrors
    // the TypeScript SDK form (`sai.direct`/`sai.recipe`)
    // and resolves through the Rust validator, so both
    // surfaces name the same terms, settings and tolerances.
    RecipeSpec {
        id: "evade-and-fall",
        aliases: &["evade_and_fall", "biped-evade-fall"],
        summary: "Evade, frozen-hold orbit, impact and settled fall over the installed rooftop descriptor: compact typed plan facts and declared tolerances, zero encoded images",
        keywords: &[
            "evade",
            "fall",
            "dodge",
            "rooftop",
            "lur",
            "biped",
            "actor",
            "impact",
            "settle",
            "hold",
            "orbit",
            "bullet-time",
            "frozen",
            // SAI-202: Spanish brief forms (accent-folded).
            "esquiva",
            "esquivar",
            "caida",
            "azotea",
        ],
        operation: "evade-and-fall",
        descriptor: "rooftop",
        inputs: &[
            input(
                "intent",
                "object",
                None,
                false,
                Some(
                    "brief form: {scene: \"rooftop\", actor?, action?, camera?, look?, duration?, constraints?, actorHeightM?, outfit?, impactWorldFrame?, rooftopSizeM?, skyline?, antennas?, railings?}; omitted terms read the descriptor defaults",
                ),
            ),
            input(
                "actorHeightM",
                "number",
                Some("meter"),
                false,
                Some("1.2..=2.2 in the explicit form; default: the authored 1.82"),
            ),
            input(
                "outfit",
                "string",
                None,
                false,
                Some("long-jacket | none; default long-jacket (explicit form)"),
            ),
            input(
                "impactWorldFrame",
                "integer",
                Some("frame"),
                false,
                Some("44 | 48 | 52 in the explicit form; default 48"),
            ),
            input(
                "rooftopSizeM",
                "number",
                Some("meter"),
                false,
                Some("30 (the authored rooftop) in the explicit form"),
            ),
            input(
                "constraints",
                "array<string>",
                None,
                false,
                Some("subset of the five guide constraints (explicit form); default: all five"),
            ),
            input(
                "skyline",
                "boolean",
                None,
                false,
                Some("default true (explicit form)"),
            ),
            input(
                "antennas",
                "boolean",
                None,
                false,
                Some("default true (explicit form)"),
            ),
            input(
                "railings",
                "boolean",
                None,
                false,
                Some("default true (explicit form)"),
            ),
            input(
                "images",
                "integer",
                None,
                false,
                Some("must be 0; this recipe encodes no image"),
            ),
            input(
                "expected_revision",
                "string",
                None,
                false,
                Some("must equal the describe revision or the call is refused stale_revision"),
            ),
        ],
        outputs: &[
            "saiakera.recipe-result.v1 wrapping the compact saiakera.evade-fall.v1 (descriptor facts, resolved intent, beats [name, world] tuples, rig counts, hold, orbit, declared tolerances, capability absences and anchor support)",
        ],
        effects: "read-only; pure typed planning over the installed descriptor, starts no physics or bake, encodes nothing, writes nothing",
        errors: &[
            "unknown_recipe",
            "program_text_not_allowed",
            "result_too_large",
            "invalid_arguments",
            "stale_revision",
            "images_not_supported",
            "unsupported_evade_fall_term",
            "unsupported_evade_fall_setting",
            "invalid_evade_fall_intent",
        ],
        example: "saiakera_run_recipe {\"recipe_id\": \"evade-and-fall\", \"arguments\": {\"intent\": {\"scene\": \"rooftop\", \"actor\": \"Lur\", \"action\": \"evade-and-fall\", \"camera\": \"bullet-time\", \"look\": \"wet-night\", \"duration\": 6}}}",
    },
    // SAI-181: the station concept sheet joins the same
    // registry. The id is the descriptor's own
    // (`station-concept-sheet`, RECIPE_ID in
    // `crate::concept_sheet`); three palettes against two
    // roof silhouettes evaluate as one SAI-151 batch with
    // zero encoded images, and selection stays reversible
    // in the Rust session (select/undo/reopen).
    RecipeSpec {
        id: "station-concept-sheet",
        aliases: &["station_concept_sheet", "concept-sheet"],
        summary: "Reproducible station concept sheet: three palettes against two roof silhouettes in one native batch, explicit framing rule, at most three picks and image-free thumbnails, zero encoded images",
        keywords: &[
            "station",
            "concept",
            "sheet",
            "palette",
            "silhouette",
            "roof",
            "canopy",
            "variant",
            "selection",
            "thumbnail",
        ],
        operation: "concept-sheet",
        descriptor: "station",
        inputs: &[
            input(
                "seed",
                "integer",
                None,
                false,
                Some("base variation seed; default 0"),
            ),
            input(
                "limit",
                "integer",
                None,
                false,
                Some("display rows 1..=6; default 6; never reduces charged variation work"),
            ),
            input(
                "thumbnails",
                "integer",
                None,
                false,
                Some("image-free thumbnails requested 0..=3; default 0"),
            ),
            input(
                "frame_max_size_m",
                "array<number>",
                Some("meter"),
                false,
                Some("framing envelope [x, y, z] extents in meters; default [30, 7, 8]"),
            ),
            input(
                "images",
                "integer",
                None,
                false,
                Some("must be 0; this recipe encodes no image"),
            ),
            input(
                "expected_revision",
                "string",
                None,
                false,
                Some("must equal the station source revision or the call is refused stale"),
            ),
        ],
        outputs: &[
            "saiakera.recipe-result.v1 wrapping the compact saiakera.concept-sheet.v1 (status, lean candidates with fingerprints and measured bounds, picks with up to three reasons, image-free thumbnail references, omitted count, work counters, failed rule on no match)",
        ],
        effects: "read-only; evaluates six concepts in one shared-budget batch, palette copies reuse cached geometry, encodes nothing, writes nothing; selection and undo stay in the Rust session",
        errors: &[
            "unknown_recipe",
            "program_text_not_allowed",
            "result_too_large",
            "invalid_arguments",
            "invalid_display_limit",
            "invalid_thumbnails",
            "invalid_framing",
            "stale_source",
            "variant_product_overflow",
            "images_not_supported",
        ],
        example: "saiakera_run_recipe {\"recipe_id\": \"station-concept-sheet\", \"arguments\": {\"seed\": 7, \"thumbnails\": 3}}",
    },
    // SAI-183: the reusable 2D character joins the same
    // registry. The id is the descriptor's own
    // (`pose-2d-character`, RECIPE_ID in
    // `crate::character2d`); one whole-character call
    // poses a beat and optionally swaps the expression
    // as data, with semantic hand anchors projected and
    // zero encoded images. There is no per-joint field.
    RecipeSpec {
        id: "pose-2d-character",
        aliases: &["character2d", "pose-character"],
        summary: "Reusable 2D character pose: one layered biped with local pivots, bounded beats (neutral, anticipated, evasive), semantic hand anchors and replaceable expressions as data, zero encoded images",
        keywords: &[
            "character",
            "pose",
            "2d",
            "expression",
            "hand",
            "anchor",
            "biped",
            "cutout",
            "limb",
            "joint",
            "mouth",
            "eye",
        ],
        operation: "pose-character",
        descriptor: "character2d",
        inputs: &[
            input(
                "beat",
                "string",
                None,
                false,
                Some("beat name (neutral, anticipated, evasive); default neutral at its key frame"),
            ),
            input(
                "expression_id",
                "string",
                None,
                false,
                Some(
                    "expression id selected for the whole pose (neutral, smile, surprised); default the beat expression",
                ),
            ),
            input(
                "frame",
                "integer",
                None,
                false,
                Some(
                    "clock frame to sample INSTEAD of the beat key; beats interpolate between keys",
                ),
            ),
            input(
                "scale",
                "number",
                None,
                false,
                Some(
                    "uniform actor shot scale, positive; default 1; actor and anchor ids do not change with scale",
                ),
            ),
            input(
                "images",
                "integer",
                None,
                false,
                Some("must be 0; this recipe encodes no image"),
            ),
            input(
                "expected_revision",
                "string",
                None,
                false,
                Some(
                    "must equal the character2d descriptor revision or the call is refused stale_revision",
                ),
            ),
        ],
        outputs: &[
            "saiakera.recipe-result.v1 wrapping the compact saiakera.character2d.v1 (actor, resolved beat and expression, per-part pivots and angles in draw order, projected leftHand/rightHand anchors, contact not_inferred_3d, counters with zero encodings)",
        ],
        effects: "read-only; pure planar forward kinematics over the installed character, encodes nothing, writes nothing; one whole-character call per pose (no per-joint arguments), per-part failures stay in the Rust result",
        errors: &[
            "unknown_recipe",
            "program_text_not_allowed",
            "result_too_large",
            "invalid_arguments",
            "images_not_supported",
            "stale_revision",
            "invalid_character_recipe",
            "cyclic_parent",
            "unmapped_joint",
            "angle_out_of_range",
            "unsupported_viewpoint",
            "unknown_part",
            "unknown_expression",
            "unknown_beat",
            "frame_out_of_range",
        ],
        example: "saiakera_run_recipe {\"recipe_id\": \"pose-2d-character\", \"arguments\": {\"beat\": \"evasive\", \"expression_id\": \"smile\"}}",
    },
    // SAI-184: the twos-and-threes drawing holds join
    // the same registry. The id is the descriptor's own
    // (`hold-drawings`, RECIPE_ID in
    // `crate::drawing_holds`); one typed call samples
    // one output frame of the installed schedule — the
    // exposed drawing, slice rectangle, camera and
    // background positions, speed accent and squash —
    // with the run-length schedule and work counters,
    // zero encodings and zero host launches per frame.
    RecipeSpec {
        id: "hold-drawings",
        aliases: &["drawing-holds", "hold-twos-threes"],
        summary: "Drawing holds on twos and threes at the full output rate: twelve drawings on twos then eight on threes over a bounded local atlas, independent camera track, anticipation, pivot squash and speed accent as declared data, zero host launches per frame",
        keywords: &[
            "hold",
            "twos",
            "threes",
            "exposure",
            "drawing",
            "sprite",
            "atlas",
            "camera",
            "squash",
            "anticipation",
            "schedule",
        ],
        operation: "hold-drawings",
        descriptor: "drawing-holds",
        inputs: &[
            input(
                "frame",
                "integer",
                None,
                false,
                Some(
                    "output frame to sample in 0..48 (default 0); drawings map F0..24 by floor(F/2) and F24..48 by 12+floor((F-24)/3)",
                ),
            ),
            input(
                "images",
                "integer",
                None,
                false,
                Some("must be 0; this recipe encodes no image and launches no host per frame"),
            ),
            input(
                "expected_revision",
                "string",
                None,
                false,
                Some(
                    "must equal the drawing-holds descriptor revision or the call is refused stale_revision",
                ),
            ),
        ],
        outputs: &[
            "saiakera.recipe-result.v1 wrapping the compact saiakera.drawing-holds.v1 (sampled output frame with exposed drawing, slice rectangle, exposure window, camera and background positions, speed accent and squash, the run-length schedule, and counters with zero encodings, host launches and remote opens)",
        ],
        effects: "read-only; pure per-frame sampling of the installed twos-and-threes schedule over a bounded local atlas descriptor, encodes nothing, writes nothing, opens nothing remote and launches no host per frame",
        errors: &[
            "unknown_recipe",
            "program_text_not_allowed",
            "result_too_large",
            "invalid_arguments",
            "images_not_supported",
            "stale_revision",
            "invalid_drawing_holds_recipe",
            "missing_atlas_slice",
            "invalid_slice_dimensions",
            "invalid_exposure_duration",
            "exposure_overflow",
            "exposure_underflow",
            "decoded_bytes_exceeded",
            "remote_reference_not_allowed",
            "unknown_drawing",
            "invalid_camera_track",
            "invalid_squash",
            "frame_out_of_range",
        ],
        example: "saiakera_run_recipe {\"recipe_id\": \"hold-drawings\", \"arguments\": {\"frame\": 27}}",
    },
    RecipeSpec {
        id: "orrery-animatic",
        aliases: &["orrery_animatic", "animatic"],
        summary: "Animatic range manifest over an installed orrery board: held-panel ranges covering the film exactly once, exact rational output mapping, zero encoded images; the movie itself is local CLI/SDK only",
        keywords: &[
            "orrery",
            "animatic",
            "storyboard",
            "playback",
            "retime",
            "holds",
            "ranges",
            "offline",
            "preview",
            // SAI-202: Spanish brief forms (accent-folded).
            "animatica",
            "reproduccion",
            "paneles",
        ],
        operation: "animatic",
        descriptor: "orrery",
        inputs: &[
            input(
                "intent",
                "object",
                None,
                false,
                Some(
                    "exactly one of intent | orrery_plan; {scene: \"orrery\", seed: decimal string} reads the descriptor defaults",
                ),
            ),
            input(
                "orrery_plan",
                "object",
                None,
                false,
                Some(
                    "installed orrery plan wire as data, never a path; exactly one of intent | orrery_plan",
                ),
            ),
            input("limit", "integer", None, false, Some("1..=8; default 8")),
            input(
                "gap_policy",
                "string",
                None,
                false,
                Some("refuse | extend_previous | extend_next; default refuse"),
            ),
            input(
                "output_rate",
                "object",
                Some("fps"),
                false,
                Some("exact rational rate {numerator, denominator}; default the source rate"),
            ),
            input(
                "expected_revision",
                "string",
                None,
                false,
                Some("must equal the plan revision or the call is refused stale"),
            ),
        ],
        outputs: &[
            "saiakera.recipe-result.v1 wrapping the compact saiakera.animatic.v1 (held ranges with source montage and world, output ranges, exact rates and duration, fills disclosed, distinct stills and held frames; movie not encoded over this transport)",
        ],
        effects: "read-only; builds the board and validates the range manifest, encodes nothing, writes nothing; movie encoding is the local animatic CLI/SDK surface only and is never counted as this transport integrating it",
        errors: &[
            "unknown_recipe",
            "program_text_not_allowed",
            "result_too_large",
            "invalid_arguments",
            "invalid_limit",
            "stale_revision",
            "invalid_plan_wire",
            "invalid_animatic",
            "missing_first_frame",
            "range_gap",
            "range_overlap",
            "empty_hold",
            "invalid_source_panel",
        ],
        example: "saiakera_run_recipe {\"recipe_id\": \"orrery-animatic\", \"arguments\": {\"intent\": {\"scene\": \"orrery\", \"seed\": \"7\"}}}",
    },
    // SAI-185: the four-layer parallax landscape
    // joins the same registry. The id is the
    // descriptor's own (`parallax-landscape`,
    // RECIPE_ID in `crate::parallax`); one typed
    // call evaluates a frame at a pan — exact
    // per-layer shifts, strip coverage, the
    // anchored subject, fixed labels and the
    // flat-plate cone — with an optional
    // vegetation-scoped reseed, zero encodings.
    RecipeSpec {
        id: "parallax-landscape",
        aliases: &["parallax", "four-layer-landscape"],
        summary: "Four procedural parallax layers (sky 0.1, mountains 0.3, vegetation 0.6, foreground 1.2) under one seeded pan: exact design-pixel shifts, strip coverage at both pan limits, an anchored subject with measured readability, fixed screen labels, a bounded framing report and one flat plate inside its viewing cone, zero encoded images",
        keywords: &[
            "parallax",
            "landscape",
            "layers",
            "sky",
            "mountains",
            "vegetation",
            "foreground",
            "pan",
            "depth",
            "seed",
            "subject",
            "framing",
            "plate",
            // SAI-202: Spanish brief forms (accent-folded).
            "paisaje",
            "capas",
            "cielo",
            "montanas",
            "vegetacion",
        ],
        operation: "parallax-landscape",
        descriptor: "parallax",
        inputs: &[
            input(
                "frame",
                "integer",
                None,
                false,
                Some("clock frame for the subject track in 0..48 (default 0)"),
            ),
            input(
                "pan_x_px",
                "number",
                Some("design-pixel"),
                false,
                Some("-180..=180 design px; layer shifts are -factor * pan (default 0)"),
            ),
            input(
                "pan_y_px",
                "number",
                Some("design-pixel"),
                false,
                Some("-45..=45 design px; layer shifts are -factor * pan (default 0)"),
            ),
            input(
                "vegetation_seed",
                "integer",
                None,
                false,
                Some(
                    "reseed scoped to the vegetation layer only; the other three layers are reused (default: the installed seed 33)",
                ),
            ),
            input(
                "viewport_width_px",
                "integer",
                None,
                false,
                Some("viewport width in render px; default 960; pair with viewport_height_px"),
            ),
            input(
                "viewport_height_px",
                "integer",
                None,
                false,
                Some("viewport height in render px; default 540; scaling is height-anchored"),
            ),
            input(
                "plate_yaw_deg",
                "number",
                Some("degree"),
                false,
                Some("-18..=18 installed cone; views outside it are refused (default 0)"),
            ),
            input(
                "plate_pitch_deg",
                "number",
                Some("degree"),
                false,
                Some("-12..=12 installed cone; views outside it are refused (default 0)"),
            ),
            input(
                "images",
                "integer",
                None,
                false,
                Some("must be 0; this recipe encodes no image"),
            ),
            input(
                "expected_revision",
                "string",
                None,
                false,
                Some(
                    "must equal the parallax descriptor revision or the call is refused stale_revision",
                ),
            ),
        ],
        outputs: &[
            "saiakera.recipe-result.v1 wrapping the compact saiakera.parallax.v1 (per-layer factor/shift/coverage rows with fingerprints, anchored subject with readability and occlusion shares, fixed screen labels, flat-plate declaration with flat_plane_only claim, reuse counters with zero encodings)",
        ],
        effects: "read-only; pure typed projection over the installed seeded landscape, encodes nothing, writes nothing; a vegetation seed regenerates only that layer and reuses the other three fingerprints",
        errors: &[
            "unknown_recipe",
            "program_text_not_allowed",
            "result_too_large",
            "invalid_arguments",
            "images_not_supported",
            "stale_revision",
            "invalid_parallax_recipe",
            "invalid_pan",
            "view_outside_cone",
            "unknown_layer",
            "invalid_viewport",
            "frame_out_of_range",
            "duplicate_id",
        ],
        example: "saiakera_run_recipe {\"recipe_id\": \"parallax-landscape\", \"arguments\": {\"frame\": 24, \"pan_x_px\": 60}}",
    },
    // SAI-188: the two-page comic layout over the same
    // installed orrery board publishes the bounded layout
    // (pages, reading order, transcript) with zero encodes;
    // the exported HTML pages are the local CLI/SDK surface
    // only and are never counted as this transport
    // integrating the export.
    RecipeSpec {
        id: "orrery-comic-pages",
        aliases: &["orrery_comic_pages", "comic-pages", "comic"],
        summary: "Two-page comic layout over an installed orrery board: eight placed panels with crop transforms, gutters, explicit reading order and an ordered transcript, zero encoded images; the exported pages are local CLI/SDK only",
        keywords: &[
            "orrery",
            "comic",
            "pages",
            "layout",
            "dialogue",
            "balloon",
            "lettering",
            "transcript",
            "reading",
            "order",
        ],
        operation: "comic-pages",
        descriptor: "orrery",
        inputs: &[
            input(
                "intent",
                "object",
                None,
                false,
                Some(
                    "exactly one of intent | orrery_plan; {scene: \"orrery\", seed: decimal string} reads the descriptor defaults",
                ),
            ),
            input(
                "orrery_plan",
                "object",
                None,
                false,
                Some(
                    "installed orrery plan wire as data, never a path; exactly one of intent | orrery_plan",
                ),
            ),
            input("limit", "integer", None, false, Some("1..=8; default 8")),
            input(
                "expected_revision",
                "string",
                None,
                false,
                Some("must equal the plan revision or the call is refused stale"),
            ),
        ],
        outputs: &[
            "saiakera.recipe-result.v1 wrapping the compact saiakera.comic.v1 (pages with placed panels, crop transforms and gutters, reading order, balloons with anchored tails and collision verdicts, ordered transcript; exported pages not attached over this transport)",
        ],
        effects: "read-only; builds the board and lays out pages over its references, encodes nothing, writes nothing; page export is the local comic CLI/SDK surface only and is never counted as this transport integrating it",
        errors: &[
            "unknown_recipe",
            "program_text_not_allowed",
            "result_too_large",
            "invalid_arguments",
            "invalid_limit",
            "stale_revision",
            "stale_source_revision",
            "invalid_plan_wire",
            "insufficient_panels",
            "unsafe_external_resource",
            "unknown_speaker",
            "invalid_declaration",
        ],
        example: "saiakera_run_recipe {\"recipe_id\": \"orrery-comic-pages\", \"arguments\": {\"intent\": {\"scene\": \"orrery\", \"seed\": \"7\"}}}",
    },
    // SAI-192: the published finish-visibility evaluation
    // over the installed native opaque rail fixture. The
    // same typed request runs on the CLI (`finish`) and in
    // the SDK, so verdicts, counts, evidence keys and
    // rejection codes agree across transports by
    // construction; no image travels on this transport.
    RecipeSpec {
        id: "finish-visibility",
        aliases: &["finish_visibility", "finish"],
        summary: "Finish visibility over the installed native opaque rail fixture: per-sample rear/front placements judged against the absent baseline with full attributed evidence keys and the Director summary, zero encoded images",
        keywords: &[
            "finish",
            "visibility",
            "rail",
            "fixture",
            "evidence",
            "verdict",
            "divergence",
            "occluder",
            "front",
            "rear",
        ],
        operation: "finish-visibility",
        descriptor: "finish",
        inputs: &[
            input(
                "finish_placements",
                "array<string>",
                None,
                false,
                Some("per-sample absent | rear | front; default [rear]; at most 8 samples"),
            ),
            input(
                "revision",
                "string",
                None,
                false,
                Some("bound into every evidence key; default the SAI-171 fixture revision"),
            ),
            input(
                "material",
                "string",
                None,
                false,
                Some("bound into every evidence key; default concrete"),
            ),
            input(
                "tolerance_pct",
                "number",
                Some("percentage points"),
                false,
                Some("finite, non-negative; default 1.0"),
            ),
            input(
                "required_samples",
                "integer",
                Some("frame"),
                false,
                Some("declared interval to cover; default the measured series length"),
            ),
            input(
                "transparent",
                "boolean",
                None,
                false,
                Some("declared transparency stays explicitly unverified"),
            ),
            input(
                "blur",
                "boolean",
                None,
                false,
                Some("declared blur stays explicitly unverified"),
            ),
            input(
                "style_preference",
                "string",
                None,
                false,
                Some("carried in the report, never judged"),
            ),
            input(
                "images",
                "integer",
                None,
                false,
                Some("must be 0; this recipe encodes no image"),
            ),
        ],
        outputs: &[
            "saiakera.recipe-result.v1 wrapping the compact saiakera.finish-visibility.v1 (baseline/finish verdicts, divergences with both evidence references, per-frame counts, full baseline and finish evidence keys, Director summary; no encoded image attached over this transport)",
        ],
        effects: "read-only; measures the native opaque fixture over the shared baseline, encodes nothing, writes nothing",
        errors: &[
            "unknown_recipe",
            "program_text_not_allowed",
            "result_too_large",
            "images_not_supported",
            "invalid_arguments",
            "incomplete_finish_attribution",
            "incomplete_frame_coverage",
            "invalid_tolerance",
            "incompatible_measurement_dimensions",
            "invalid_resolution",
            "identity_mismatch",
            "revision_mismatch",
            "camera_mismatch",
        ],
        example: "saiakera_run_recipe {\"recipe_id\": \"finish-visibility\", \"arguments\": {\"finish_placements\": [\"rear\", \"front\"]}}",
    },
    // SAI-189: the narrated Kubernetes request-path lesson
    // joins the same registry. The id is the descriptor's own
    // (`k8s-service-lesson`, RECIPE_ID in `crate::lesson`);
    // the typed brief (labels, three eligible Pods, the traced
    // Pod, the inert excerpt, canvas, offsets, captions)
    // plans the 60 s / 24 fps lesson with zero encodes; the
    // video encode, preview rasterization and cue-manifest
    // export are the local CLI/library surface only and are
    // never counted as this read-only transport integrating
    // them.
    RecipeSpec {
        id: "k8s-service-lesson",
        aliases: &["k8s_service_lesson", "kubernetes-lesson", "k8s-lesson"],
        summary: "Narrated Kubernetes Service request-path lesson from one typed brief: 60 s at 24 fps (1,440 frames), one traced request to one eligible Pod with alternatives shown separately, resolved cue endpoints and safe-area verdicts, zero encoded images; video and cue export are local CLI/library only",
        keywords: &[
            "kubernetes",
            "k8s",
            "service",
            "pod",
            "lesson",
            "request",
            "trace",
            "selector",
            "endpoints",
            "caption",
            "cue",
            "diagram",
            // SAI-202: Spanish brief forms (accent-folded).
            "leccion",
            "peticion",
            "narrada",
        ],
        operation: "k8s-service-lesson",
        descriptor: "k8s-service-lesson",
        inputs: &[
            input(
                "brief",
                "object",
                None,
                true,
                Some(
                    "typed LessonBrief wire as data, never a path or program text: {client_label, service_label, pods[3]{label,eligible}, chosen_pod, code_lines, highlight_line, width_px (640|1280), height_px (360|720), node_offsets?[{id,dx_px,dy_px}], captions?[6 strings]}",
                ),
            ),
            input(
                "images",
                "integer",
                None,
                false,
                Some("must be 0; this recipe encodes no image"),
            ),
            input(
                "expected_revision",
                "string",
                None,
                false,
                Some(
                    "must equal the k8s-service-lesson descriptor revision or the call is refused stale_revision",
                ),
            ),
        ],
        outputs: &[
            "saiakera.recipe-result.v1 wrapping the compact saiakera.k8s-service-lesson.v1 (beats, cue endpoints [start_frame,end_frame,start_ms,end_ms], per-cue safe-area verdicts, arrow endpoints, canvas, chosen Pod, no-fan-out/no-round-robin declarations and zero-encode counters)",
        ],
        effects: "read-only; pure typed planning over the brief with the declared measurer, encodes nothing, writes nothing, starts no cluster or encoder; video encode and cue export are the local CLI/library surface only and are never counted as this transport integrating them",
        errors: &[
            "unknown_recipe",
            "program_text_not_allowed",
            "result_too_large",
            "invalid_arguments",
            "images_not_supported",
            "stale_revision",
            "invalid_brief",
            "invalid_pod_count",
            "pod_not_eligible",
            "chosen_pod_out_of_range",
            "invalid_canvas",
            "invalid_code_excerpt",
            "invalid_node_offset",
            "missing_font",
        ],
        example: "saiakera_run_recipe {\"recipe_id\": \"k8s-service-lesson\", \"arguments\": {\"brief\": {\"client_label\": \"client\", \"service_label\": \"Service\", \"pods\": [{\"label\": \"pod-1\", \"eligible\": true}, {\"label\": \"pod-2\", \"eligible\": true}, {\"label\": \"pod-3\", \"eligible\": true}], \"chosen_pod\": 1, \"code_lines\": [\"kind: Service\"], \"highlight_line\": 0, \"width_px\": 640, \"height_px\": 360}}}",
    },
    // SAI-193: the cartoon-ink toon look (SAI-186) joins
    // the same registry. The canonical id is the toon
    // core's own (`toon-ink`, RECIPE_ID in `crate::toon`,
    // the id its recipe result carries) and `cartoon-ink`
    // is its published alias (the one named look and the
    // descriptor id). Bounded typed settings as data
    // evaluate through the same `evaluate_toon_recipe`
    // the library publishes, over the canonical gradient
    // fixture at the reference size; no image byte and
    // no user shader text travels, and measuring a real
    // frame or running the GPU adapter stays on the
    // library/adapter surface only.
    RecipeSpec {
        id: "toon-ink",
        aliases: &["cartoon-ink", "cartoon_ink", "toon_ink"],
        summary: "Cartoon-ink toon look from typed settings: three ordered light bands and ink contours over the canonical gradient fixture at the 576x324 reference size, style delta and capability requirements with zero new simulation steps and zero encoded images; user shader text refuses typed, measured-frame and GPU runs are library/adapter surfaces only",
        keywords: &[
            "toon",
            "cartoon",
            "ink",
            "bands",
            "silhouette",
            "outline",
            "cel",
            "shading",
            "contour",
        ],
        operation: "toon-ink",
        descriptor: "cartoon-ink",
        inputs: &[
            input(
                "settings",
                "object",
                None,
                false,
                Some(
                    "typed ToonSettings wire as data, never program text: {look_id (cartoon-ink), ink_width_ref_px 0..=8, ink_srgb[3], palette_srgb[3][3] strictly luminance-ordered, band_thresholds[2] 0<=t1<t2<=1, light_dir[3] finite non-zero, crease_seams_enabled, part_seams_enabled, crease_cos_threshold -1..=1}; default the cartoon-ink settings; unknown fields refuse invalid_arguments",
                ),
            ),
            input(
                "capabilities",
                "array<string>",
                None,
                false,
                Some(
                    "requested passes among ink | bands | seams (ink_silhouette and toon_bands/toon_seams spellings admitted); halftone or shader names refuse unsupported_toon_setting",
                ),
            ),
            input(
                "images",
                "integer",
                None,
                false,
                Some("must be 0; this recipe encodes no image"),
            ),
            input(
                "expected_revision",
                "string",
                None,
                false,
                Some("must equal the describe revision or the call is refused stale_revision"),
            ),
        ],
        outputs: &[
            "saiakera.recipe-result.v1 wrapping the compact saiakera.toon.v1 (style delta ink_px/band_counts/subject_px/changed_px/palette_ordered/passes/buffers, capability_requirements, effective settings with fingerprint, pass plan, device_run not_run account, one gradient-fixture still reference by digest and zero simulation-step delta; no encoded image attached over this transport)",
        ],
        effects: "read-only; pure typed evaluation over the canonical gradient fixture at the reference size, encodes nothing, writes nothing, advances no solver; measuring real frames and device runs stay on the library/adapter surface only",
        errors: &[
            "unknown_recipe",
            "program_text_not_allowed",
            "result_too_large",
            "invalid_arguments",
            "images_not_supported",
            "stale_revision",
            "unknown_toon_look",
            "unsupported_toon_setting",
            "invalid_ink_width",
            "invalid_band_thresholds",
            "palette_not_ordered",
            "invalid_light_dir",
            "invalid_crease_threshold",
        ],
        example: "saiakera_run_recipe {\"recipe_id\": \"toon-ink\", \"arguments\": {\"capabilities\": [\"ink\", \"bands\"]}}",
    },
];

/// Resolve a canonical recipe id or alias to one recipe.
pub fn lookup_recipe(name: &str) -> Option<&'static RecipeSpec> {
    RECIPES
        .iter()
        .find(|recipe| recipe.id == name || recipe.aliases.contains(&name))
}

/// The recipe that invokes one discoverable operation, when
/// the operation has a reviewed recipe door.
pub fn recipe_for_operation(operation: &str) -> Option<&'static RecipeSpec> {
    RECIPES.iter().find(|recipe| recipe.operation == operation)
}

/// Scope sentence of one published recipe, as topic and
/// describe publish it. The orrery recipes keep their SAI-156
/// wording verbatim; a recipe over another installed
/// descriptor (SAI-191 evade-and-fall over `rooftop`) names
/// its own, so no entry claims an orrery plan it never reads.
fn recipe_scope(recipe: &RecipeSpec) -> &'static str {
    match recipe.descriptor {
        "rooftop" => {
            "installed evade-and-fall descriptor (brief intent or explicit typed parameters as data)"
        }
        "station" => {
            "installed station concept-sheet descriptor (three palettes against two roof silhouettes as typed arguments)"
        }
        "character2d" => {
            "installed character2d descriptor (layered biped pose, semantic hand anchors and expressions as typed arguments)"
        }
        "drawing-holds" => {
            "installed drawing-holds descriptor (twos-and-threes exposition over a bounded local atlas, independent camera track, typed frame argument)"
        }
        "parallax" => {
            "installed parallax descriptor (four seeded layers at fixed depth factors, anchored subject, bounded framing and flat-plate cone as typed arguments)"
        }
        "finish" => {
            "installed finish-visibility descriptor (native opaque rail fixture: per-sample placements, revision and material as typed arguments)"
        }
        "k8s-service-lesson" => {
            "installed k8s-service-lesson descriptor (typed lesson brief as data: diagram labels, three eligible Pods, traced Pod, inert excerpt, canvas and node offsets)"
        }
        "cartoon-ink" => {
            "installed cartoon-ink descriptor (bounded typed toon settings as data: three ordered bands, ink width at the reference size, seam switches; evaluated over the canonical gradient fixture)"
        }
        _ => "installed orrery plan (intent or plan wire as data)",
    }
}

/// Canonical ids of every published recipe, in registry order.
pub fn recipe_ids() -> Vec<&'static str> {
    RECIPES.iter().map(|recipe| recipe.id).collect()
}

fn recipe_score(recipe: &RecipeSpec, terms: &[String]) -> usize {
    let mut score = 0;
    for term in terms {
        if recipe.id == term {
            score += 10;
        } else if recipe.id.contains(term.as_str()) {
            score += 6;
        }
        if recipe.aliases.contains(&term.as_str()) {
            score += 9;
        }
        if recipe.keywords.iter().any(|keyword| keyword == term) {
            score += 5;
        } else if recipe
            .keywords
            .iter()
            .any(|keyword| keyword.contains(term.as_str()))
        {
            score += 3;
        }
        let summary = recipe.summary.to_lowercase();
        if summary.contains(term.as_str()) {
            score += 2;
        }
    }
    score
}

/// Whether one brief term names one recipe keyword (SAI-202):
/// exact, or a prefix either way on a keyword of at least four
/// chars, so `evades`/`falls`/`órbita` count for `evade`/
/// `fall`/`orbit` without letting short words match everything.
fn keyword_hit(keyword: &str, term: &str) -> bool {
    keyword == term
        || (keyword.len() >= 4 && term.starts_with(keyword))
        || (term.len() >= 4 && keyword.starts_with(term))
}

/// Distinct keywords of one recipe named by the brief terms
/// (SAI-202): the requested deliverable combined with its
/// applicable capability is two or more hits (`evade` +
/// `rooftop`, `kubernetes` + `pod`, `orrery` + `animatic`,
/// `parallax` + `landscape`); a lone broad word never is.
fn recipe_hit_count(recipe: &RecipeSpec, terms: &[String]) -> usize {
    recipe
        .keywords
        .iter()
        .filter(|keyword| terms.iter().any(|term| keyword_hit(keyword, term)))
        .count()
}

/// Whether the brief names this recipe as its deliverable
/// (SAI-202): its id or alias as a term, or at least two of
/// its registered keywords. Derived only from the registered
/// descriptor data -- no fixture matching, no extra model call.
fn recipe_named(recipe: &RecipeSpec, terms: &[String]) -> bool {
    terms
        .iter()
        .any(|term| term == recipe.id || recipe.aliases.contains(&term.as_str()))
        || recipe_hit_count(recipe, terms) >= 2
}

/// A recipe whose operation is itself a published generic
/// operation (`compare`, `review`, ...): its door is the
/// operation, so the routed operation keeps naming it and a
/// legitimate comparison/board request keeps its SAI-154 path.
fn recipe_is_generic_door(recipe: &RecipeSpec) -> bool {
    lookup_operation(recipe.operation).is_some()
}

/// The named recipe with the most keyword hits, then the
/// highest topic score, then registry order; plus the
/// runner-up when it ties on both (SAI-202 ambiguity).
fn best_named_recipe(
    terms: &[String],
) -> Option<(&'static RecipeSpec, Option<&'static RecipeSpec>)> {
    let mut ranked: Vec<(usize, usize, usize, &'static RecipeSpec)> = Vec::new();
    for (index, recipe) in RECIPES.iter().enumerate() {
        if recipe_named(recipe, terms) {
            ranked.push((
                recipe_hit_count(recipe, terms),
                recipe_score(recipe, terms),
                index,
                recipe,
            ));
        }
    }
    ranked.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.cmp(&a.1)).then(a.2.cmp(&b.2)));
    let (hits, score, _, winner) = *ranked.first()?;
    let tied = ranked
        .get(1)
        .filter(|(other_hits, other_score, _, _)| *other_hits == hits && *other_score == score);
    Some((winner, tied.map(|(_, _, _, recipe)| *recipe)))
}

/// Machine-readable description of one recipe (SAI-156):
/// the same card shape `describe` returns for operations,
/// with the recipe id, its operation, the installed
/// descriptor it binds to, typed inputs, outputs, effects,
/// stable errors, availability under the grant and one
/// runnable example. An unknown id fails with
/// `unknown_recipe` and a hint over published ids only.
pub fn describe_recipe(name: &str, grant: &DiscoveryGrant) -> Result<Value, DiscoveryError> {
    let Some(recipe) = lookup_recipe(name) else {
        return Err(DiscoveryError {
            code: UNKNOWN_RECIPE.to_string(),
            message: format!("No published recipe named '{name}'"),
            hint: Some(format!(
                "Try one of the published recipes ({}) over saiakera_run_recipe, or a topic query such as \"orrery compare\"",
                recipe_ids().join(", ")
            )),
        });
    };
    let available = grant.mcp_feature || grant.features.iter().any(|active| active == "mcp");
    let inputs: Vec<Value> = recipe
        .inputs
        .iter()
        .map(|input| {
            let mut entry = json!({
                "name": input.name,
                "type": input.ty,
                "required": input.required,
            });
            if let Some(unit) = input.unit {
                entry["unit"] = json!(unit);
            }
            if let Some(limits) = input.limits {
                entry["limits"] = json!(limits);
            }
            entry
        })
        .collect();
    let mut out = json!({
        "schema": "saiakera.discovery.describe.v1",
        "kind": "recipe",
        "name": recipe.id,
        "recipe_id": recipe.id,
        "aliases": recipe.aliases,
        "summary": recipe.summary,
        "scope": recipe_scope(recipe),
        "operation": recipe.operation,
        "descriptor": recipe.descriptor,
        "surface": "mcp",
        "available": available,
        "callable": available,
        "revision": BUILD_REVISION,
        "cache_key": discovery_cache_key(grant),
        "inputs": inputs,
        "outputs": recipe.outputs,
        "effects": recipe.effects,
        "errors": recipe.errors,
        "limits": limits_value(),
        "example": recipe.example,
    });
    if !available {
        out["unavailable_reason"] = json!("requires the mcp feature, not compiled in this build");
    }
    Ok(out)
}

/// Resolve a canonical name or legacy alias to one operation.
pub fn lookup_operation(name: &str) -> Option<&'static OperationSpec> {
    OPERATIONS
        .iter()
        .find(|op| op.name == name || op.aliases.contains(&name))
}

/// Capabilities an operation needs that the grant's effective
/// schema does not offer. An older schema lacking `rig` makes
/// this answer `["rig"]` for the rehearsal operation, which
/// callers surface before any planning call.
pub fn missing_capabilities(op: &OperationSpec, grant: &DiscoveryGrant) -> Vec<String> {
    op.required_capabilities
        .iter()
        .filter(|required| !grant.scene_fields.iter().any(|field| field == *required))
        .map(|required| required.to_string())
        .collect()
}

/// Whether a published schema value declares the `rig` scene
/// field: directly under `properties`, or in a `scene_fields`
/// list (the capabilities articulation block). Older schemas
/// without either answer `false`.
pub fn schema_has_rig(schema: &Value) -> bool {
    fn declares(value: &Value) -> bool {
        match value {
            Value::Object(map) => {
                if map.contains_key("rig") {
                    return true;
                }
                if map
                    .get("scene_fields")
                    .and_then(Value::as_array)
                    .is_some_and(|fields| fields.iter().any(|field| field.as_str() == Some("rig")))
                {
                    return true;
                }
                map.values().any(declares)
            }
            Value::Array(items) => items.iter().any(declares),
            _ => false,
        }
    }
    declares(schema)
}

/// Availability of one operation under a grant: a compiled
/// feature gate, a host-fixed document gate and the schema
/// capability gate, each named in the reason when closed.
/// Operations outside the grant are reported, never callable.
///
/// SAI-201: the local job operations additionally gate on the
/// jobs surface the grant offers. A session without the
/// host-enabled endpoint (or a grant denying the action a
/// status-only grant withholds) reports them unavailable
/// with the reason named, matching what dispatch refuses --
/// never callable while the call would be denied.
pub fn operation_availability(
    op: &OperationSpec,
    grant: &DiscoveryGrant,
) -> (bool, Option<String>) {
    if let Some(feature) = op.requires_feature
        && !grant.features.iter().any(|active| active == feature)
    {
        return (
            false,
            Some(format!(
                "requires the {feature} feature, not compiled in this build"
            )),
        );
    }
    let job_action = match op.name {
        "job-submit" => Some(("submit", grant.job_submit)),
        "job-status" => Some(("status", grant.job_status)),
        "job-cancel" => Some(("cancel", grant.job_cancel)),
        _ => None,
    };
    if let Some((action, granted)) = job_action {
        if !grant.jobs_enabled {
            return (
                false,
                Some(
                    "requires the host-enabled jobs endpoint (mcp --jobs DIR); this session does not offer local jobs"
                        .to_string(),
                ),
            );
        }
        if !granted {
            return (
                false,
                Some(format!(
                    "the host grant denies the {action} job action (--job-actions); only the granted actions are callable"
                )),
            );
        }
    }
    // SAI-247: the media-provenance operation is callable
    // only when the host fixed the artifact it inspects.
    // Without one, no digest reference can resolve, so
    // discovery reports it unavailable (describe-only)
    // instead of falsely advertising a call that would
    // refuse `provenance_unavailable`.
    if op.requires_grant == "provenance" && !grant.provenance_fixed {
        return (
            false,
            Some(
                "requires a host-fixed provenance candidate or store this session does not have (mcp --provenance REL, --jobs DIR or --candidate-store DIR)"
                    .to_string(),
            ),
        );
    }
    let fixed = match op.requires_grant {
        "scene" => grant.scene_fixed,
        "film" => grant.film_fixed,
        "cinematic" => grant.cinematic_pair_fixed,
        "timeline" => grant.timeline_fixed,
        _ => true,
    };
    if !fixed {
        return (
            false,
            Some(format!(
                "requires a host-fixed {} document this session does not have",
                op.requires_grant
            )),
        );
    }
    let missing = missing_capabilities(op, grant);
    if !missing.is_empty() {
        return (
            false,
            Some(format!(
                "the effective schema lacks {}; report before planning",
                missing.join(", ")
            )),
        );
    }
    (true, None)
}

/// Fingerprint of the published schema map: any contract
/// change, in any field or bound, changes it.
pub fn schema_fingerprint() -> String {
    let text = serde_json::to_string(&schema_values()).expect("schema map serializes");
    blake3::hash(text.as_bytes()).to_hex().to_string()
}

/// Cache key of a discovery answer under a grant (SAI-144):
/// build revision, package version, schema fingerprint,
/// enabled features, fixed-document set, offered capabilities
/// and fixed-document revisions. Changing any of them yields
/// a different key, so a cached answer can be checked for
/// staleness instead of trusted blindly. SAI-201 scopes the
/// key additionally to the jobs grant (endpoint offered and
/// each granted action) and to the film selection (effective
/// revision and ruling take), so a cached projection captured
/// under another configuration, take or grant is stale
/// instead of silently answering for the wrong session.
pub fn discovery_cache_key(grant: &DiscoveryGrant) -> String {
    let mut features = grant.features.clone();
    features.sort();
    let mut fields = grant.scene_fields.clone();
    fields.sort();
    let basis = json!({
        "build_revision": BUILD_REVISION,
        "version": VERSION,
        "schema_fingerprint": schema_fingerprint(),
        "features": features,
        "mcp_feature": grant.mcp_feature,
        "scene_fixed": grant.scene_fixed,
        "film_fixed": grant.film_fixed,
        "cinematic_pair_fixed": grant.cinematic_pair_fixed,
        "timeline_fixed": grant.timeline_fixed,
        "scene_fields": fields,
        "document_revisions": grant.document_revisions,
        "jobs_enabled": grant.jobs_enabled,
        "job_submit": grant.job_submit,
        "job_status": grant.job_status,
        "job_cancel": grant.job_cancel,
        "film_revision": grant.film_revision,
        "selected_take_id": grant.selected_take_id,
        "isolated_compiled": grant.isolated_compiled,
        "isolated_endpoint": grant.isolated_endpoint,
        "isolated_verification": grant.isolated_verification.as_ref().map(|v| json!({
            "endpoint": v.endpoint,
            "image_by_digest": v.image_by_digest,
            "recipe_digest": v.recipe_digest,
            "stance": v.stance,
            "target_ip": v.target_ip,
            "port": v.port,
            "policy_mode": v.policy_mode,
            "enforcement_mode": v.enforcement_mode,
            "backend_type": v.backend_type,
            "cleanup_confirmed": v.cleanup_confirmed,
            "verified_unix_secs": v.verified_unix_secs,
        })),
        // SAI-247: the provenance grant scopes the key too —
        // fixing, removing or replacing the host artifact
        // yields a different key, so a cached answer naming
        // another artifact's digest is stale, never trusted.
        "provenance_fixed": grant.provenance_fixed,
        "provenance_digest": grant.provenance_digest,
        // SAI-255: the fixed candidate set scopes the key
        // too — adding, removing or replacing a candidate
        // stales a cached answer naming the old digests.
        "provenance_digests": grant.provenance_digests,
    });
    blake3::hash(basis.to_string().as_bytes())
        .to_hex()
        .to_string()
}

/// Whether a cache key a client captured earlier still matches
/// the effective grant. A mismatch means the cached discovery
/// result is stale and must be refetched.
pub fn discovery_is_stale(expected: &str, grant: &DiscoveryGrant) -> bool {
    expected != discovery_cache_key(grant)
}

/// True when `image` is a digest pin (`name@sha256:<64 lowercase
/// hex>`): the syntactic recheck the verified-state projection
/// applies to recorded evidence (SAI-203), mirroring the
/// sandbox adapter's admission rule without contacting it.
fn image_is_digest_pinned(image: &str) -> bool {
    let Some((name, digest)) = image.split_once('@') else {
        return false;
    };
    let Some(hex) = digest.strip_prefix("sha256:") else {
        return false;
    };
    !name.trim().is_empty()
        && !name.chars().any(|c| c.is_whitespace())
        && hex.len() == 64
        && hex
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// Recheck one recorded verification against the current
/// grant (SAI-203): endpoint match, recognized enforcement
/// for the stance, recognized policy mode, strict target/port,
/// digest-pinned image, confirmed cleanup, freshness. Returns
/// the bounded denial reason when the evidence no longer
/// proves anything; `None` only when every check passes.
fn verification_denial(
    grant: &DiscoveryGrant,
    verification: &IsolatedVerification,
    now_unix_secs: u64,
) -> Option<String> {
    let deny = |why: &str| Some(format!("last-verified evidence denied: {why}"));
    let endpoint = grant.isolated_endpoint.as_deref().unwrap_or_default();
    fn normalized(value: &str) -> &str {
        value.trim().trim_end_matches('/')
    }
    if normalized(&verification.endpoint) != normalized(endpoint) || endpoint.is_empty() {
        return deny("recorded endpoint no longer matches the configured endpoint");
    }
    let tokens = recognized_enforcement_tokens(&verification.enforcement_mode);
    match verification.stance.as_str() {
        "deny_all" => {
            if verification.policy_mode != "deny_all" {
                return deny("recorded policy mode is not the recognized deny_all mode");
            }
            if !tokens.is_some_and(|tokens| tokens.iter().any(|token| token == "nft")) {
                return deny("recorded enforcement mode has no recognized nft packet enforcement");
            }
        }
        "broker_only" => {
            if verification.policy_mode != "enforcing" {
                return deny("recorded policy mode is not the recognized enforcing mode");
            }
            if tokens.is_none() {
                return deny("recorded enforcement mode is not recognized");
            }
            if verification.target_ip.parse::<std::net::IpAddr>().is_err() {
                return deny("recorded broker target is not a strict IP literal");
            }
            if verification.port == 0 {
                return deny("recorded broker port is not a valid TCP port");
            }
        }
        _ => return deny("recorded stance is not recognized"),
    }
    if !image_is_digest_pinned(&verification.image_by_digest) {
        return deny("recorded image is not pinned by digest");
    }
    if verification.recipe_digest.is_empty() {
        return deny("recorded recipe digest is missing");
    }
    if verification.backend_type.is_empty() {
        return deny("recorded backend type is missing");
    }
    if !verification.cleanup_confirmed {
        return deny("verification session cleanup was not confirmed");
    }
    if verification.verified_unix_secs > now_unix_secs.saturating_add(300) {
        return deny("verification timestamp is in the future");
    }
    if now_unix_secs.saturating_sub(verification.verified_unix_secs)
        > ISOLATED_VERIFICATION_TTL_SECS
    {
        return deny("verification is stale");
    }
    None
}

/// The one isolated-route projection (SAI-203), shared by the
/// CLI (`capabilities --route`/`--describe`) and MCP
/// (`saiakera_discover`): the ladder compiled -> configured ->
/// authorized -> verified, with `callable` true only at
/// verified. Compilation is the feature gate, configuration is
/// an operator endpoint being set, authorization is the host
/// grant fixing the cinematic pair the broker binds, and
/// verification is a real disposable-host run whose recorded
/// evidence still rechecks clean. A compiled broker with no
/// runtime, an endpoint configured but never verified, and a
/// denied guest therefore read as three different states, and
/// none of them reports an isolated run callable. Missing
/// prerequisites name the portable direct alternative; this
/// projection constructs no environment and contacts no host.
pub fn isolated_route_projection(grant: &DiscoveryGrant) -> Value {
    let now_unix_secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs())
        .unwrap_or(0);
    isolated_route_projection_at(grant, now_unix_secs)
}

/// [`isolated_route_projection`] at a caller-supplied clock,
/// so staleness is testable without sleeping.
pub fn isolated_route_projection_at(grant: &DiscoveryGrant, now_unix_secs: u64) -> Value {
    let compiled = grant.isolated_compiled;
    let configured = compiled && grant.isolated_endpoint.is_some();
    let authorized = configured && grant.cinematic_pair_fixed;
    let mut reason: Option<String> = None;
    let mut verified = false;
    if authorized && let Some(verification) = &grant.isolated_verification {
        match verification_denial(grant, verification, now_unix_secs) {
            None => verified = true,
            Some(denial) => reason = Some(denial),
        }
    }
    let state = if verified {
        "verified"
    } else if authorized {
        "authorized"
    } else if configured {
        "configured"
    } else if compiled {
        "compiled"
    } else {
        "not_compiled"
    };
    let reason = reason.unwrap_or_else(|| match state {
        "verified" => "disposable-host verification current under this grant".to_string(),
        "authorized" => {
            "endpoint configured and grant authorizes the pair, but no disposable-host verification is recorded; run the verification against the authorized host (offline this stays NOT_RUN)".to_string()
        }
        "configured" => {
            "endpoint configured, but the grant fixes no cinematic pair for a broker session; the portable direct route stays permitted".to_string()
        }
        "compiled" => {
            "broker compiled in, but no sandbox endpoint is configured; the portable direct route stays permitted".to_string()
        }
        _ => {
            "the isolated broker is not compiled into this build; the portable direct route stays permitted".to_string()
        }
    });
    let alternative = if verified {
        "isolated composition under the verified disposable-host profile"
    } else {
        "portable direct route (the routed operation over typed arguments, no environment construction)"
    };
    let mut out = json!({
        "schema": "saiakera.isolated-route.v1",
        "state": state,
        "compiled": compiled,
        "configured": configured,
        "authorized": authorized,
        "verified": verified,
        "callable": verified,
        "reason": reason,
        "alternative": alternative,
    });
    if let Some(verification) = &grant.isolated_verification {
        out["verification"] = json!({
            "stance": verification.stance,
            "target_ip": verification.target_ip,
            "port": verification.port,
            "policy_mode": verification.policy_mode,
            "enforcement_mode": verification.enforcement_mode,
            "backend_type": verification.backend_type,
            "cleanup_confirmed": verification.cleanup_confirmed,
            "verified_unix_secs": verification.verified_unix_secs,
            "recipe_digest": verification.recipe_digest,
        });
    }
    out
}

/// Fold one lowercased char for topic matching (SAI-202):
/// accented Latin letters read as their base letter, so a
/// Spanish brief (`animática`, `lección`, `montañas`) tokenizes
/// to the same terms its keywords publish instead of splitting
/// at every accent.
fn fold_term_char(c: char) -> Option<char> {
    Some(match c {
        'á' | 'à' | 'ä' | 'â' | 'ã' | 'å' => 'a',
        'é' | 'è' | 'ë' | 'ê' => 'e',
        'í' | 'ì' | 'ï' | 'î' => 'i',
        'ó' | 'ò' | 'ö' | 'ô' | 'õ' => 'o',
        'ú' | 'ù' | 'ü' | 'û' => 'u',
        'ñ' => 'n',
        'ç' => 'c',
        c if c.is_ascii_alphanumeric() || c == '-' || c == '_' => c,
        _ => return None,
    })
}

fn topic_terms(query: &str) -> Vec<String> {
    let mut terms: Vec<String> = Vec::new();
    let mut current = String::new();
    for c in query.to_lowercase().chars() {
        match fold_term_char(c) {
            Some(folded) => current.push(folded),
            None if !current.is_empty() => {
                terms.push(std::mem::take(&mut current));
            }
            None => {}
        }
    }
    if !current.is_empty() {
        terms.push(current);
    }
    terms
}

fn operation_score(op: &OperationSpec, terms: &[String]) -> usize {
    let mut score = 0;
    for term in terms {
        if op.name == term {
            score += 10;
        } else if op.name.contains(term.as_str()) {
            score += 6;
        }
        if op.aliases.contains(&term.as_str()) {
            score += 9;
        }
        if op.keywords.iter().any(|keyword| keyword == term) {
            score += 5;
        } else if op
            .keywords
            .iter()
            .any(|keyword| keyword.contains(term.as_str()))
        {
            score += 3;
        }
        let summary = op.summary.to_lowercase();
        if summary.contains(term.as_str()) {
            score += 2;
        }
    }
    score
}

/// Compact topic shortlist (SAI-144): at most
/// [`TOPIC_MAX_RESULTS`] relevant operations, each with name,
/// availability, scope, revision and permitted next actions,
/// serialized to at most [`TOPIC_MAX_BYTES`] bytes for the
/// supplied Orbe query. Full schemas are fetched individually
/// through [`describe_operation`]. One runnable example (the
/// top result's) travels with the answer; an unknown term
/// yields an empty shortlist plus a repair hint naming only
/// published operations, never a hidden capability.
pub fn topic_value(query: &str, grant: &DiscoveryGrant) -> Value {
    let terms = topic_terms(query);
    // SAI-156: operations and reviewed recipes share one
    // ranked shortlist, so a topic search that names the
    // compare operation also names the recipe door that
    // runs it. Ties keep registry order, operations first.
    let mut scored: Vec<(usize, usize, Value, String)> = Vec::new();
    for (index, op) in OPERATIONS.iter().enumerate() {
        let score = operation_score(op, &terms);
        if score == 0 {
            continue;
        }
        let (available, reason) = operation_availability(op, grant);
        let missing = missing_capabilities(op, grant);
        let mut entry = json!({
            "name": op.name,
            "available": available,
            "scope": op.scope,
            "revision": BUILD_REVISION,
            "next_actions": if available { json!(["describe", "call"]) } else { json!(["describe"]) },
        });
        if let Some(recipe) = recipe_for_operation(op.name) {
            entry["recipe_id"] = json!(recipe.id);
        }
        // SAI-201: a film operation in a session that fixed a
        // film names the effective selected revision and the
        // ruling take beside the build revision, so one
        // compact topic answer binds a following clock-range
        // call without the full discovery sweep. The byte
        // trimmer below still enforces TOPIC_MAX_BYTES.
        if op.requires_grant == "film"
            && let Some(film_revision) = &grant.film_revision
        {
            entry["film_revision"] = json!(film_revision);
            entry["selected_take_id"] = json!(&grant.selected_take_id);
        }
        // SAI-247: a provenance operation in a session that
        // fixed an artifact names its digest beside the
        // build revision, so one compact topic answer binds
        // the following inspection call (the digest is the
        // only reference the call accepts) without the full
        // discovery sweep. The byte trimmer still enforces
        // TOPIC_MAX_BYTES.
        if op.requires_grant == "provenance"
            && let Some(digest) = &grant.provenance_digest
        {
            entry["provenance_digest"] = json!(digest);
        }
        // SAI-255: a session that fixed several candidates
        // names every digest beside the build revision, so
        // one compact topic answer binds an inspection call
        // per candidate (each digest is that candidate's
        // only reference) without the full discovery sweep.
        // The byte trimmer still enforces TOPIC_MAX_BYTES.
        if op.requires_grant == "provenance" && !grant.provenance_digests.is_empty() {
            entry["provenance_digests"] = json!(grant.provenance_digests);
        }
        if let Some(reason) = reason {
            entry["unavailable_reason"] = json!(reason);
        }
        if !missing.is_empty() {
            entry["missing_capabilities"] = json!(missing);
        }
        scored.push((score, index, entry, op.example.to_string()));
    }
    let recipe_available = grant.mcp_feature || grant.features.iter().any(|active| active == "mcp");
    for (index, recipe) in RECIPES.iter().enumerate() {
        let mut score = recipe_score(recipe, &terms);
        if score == 0 {
            continue;
        }
        // SAI-202: a brief that names a deliverable recipe (its
        // id/alias, or its deliverable-plus-capability keywords)
        // ranks that recipe ahead of broad operations, so the
        // byte budget trimming tail results can never drop the
        // requested door. Generic operation doors (compare,
        // review) keep their plain score and SAI-154 order.
        if recipe_named(recipe, &terms) && !recipe_is_generic_door(recipe) {
            score += 12;
        }
        let entry = json!({
            "name": recipe.id,
            "kind": "recipe",
            "recipe_id": recipe.id,
            "operation": recipe.operation,
            "descriptor": recipe.descriptor,
            "available": recipe_available,
            "scope": recipe_scope(recipe),
            "revision": BUILD_REVISION,
            "next_actions": if recipe_available { json!(["describe", "call"]) } else { json!(["describe"]) },
        });
        scored.push((score, 1000 + index, entry, recipe.example.to_string()));
    }
    scored.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    let cache_key = discovery_cache_key(grant);
    let mut results: Vec<Value> = Vec::new();
    let mut example: Option<String> = None;
    for (_, _, entry, entry_example) in scored.iter().take(TOPIC_MAX_RESULTS) {
        if example.is_none() {
            example = Some(entry_example.clone());
        }
        results.push(entry.clone());
    }
    let mut out = json!({
        "schema": "saiakera.discovery.topic.v1",
        "query": query,
        "cache_key": cache_key,
        "build_revision": BUILD_REVISION,
        "results": results,
    });
    if let Some(example) = example {
        out["example"] = json!(example);
    } else {
        out["repair_hint"] = json!(format!(
            "No published operation matches '{query}'; try one word such as rehearsal, actor, clock or film, or list capabilities"
        ));
        out["results"] = json!([]);
    }
    // Enforce the byte budget: drop tail results first, then
    // the example, so the cap holds for any query length.
    while serde_json::to_string(&out).map_or(0, |text| text.len()) > TOPIC_MAX_BYTES {
        let shrunk = match out["results"].as_array() {
            Some(list) if list.len() > 1 => {
                let mut trimmed = list.clone();
                trimmed.pop();
                out["results"] = json!(trimmed);
                true
            }
            _ => {
                if out.get("example").is_some() {
                    out.as_object_mut().expect("topic object").remove("example");
                    true
                } else {
                    false
                }
            }
        };
        if !shrunk {
            break;
        }
    }
    out
}

/// How an operation depends on one external capability
/// (SAI-212): `required` (the operation cannot run without
/// it), `alternative` (a qualified way to run that profile;
/// a working fallback stays named) or `optional` (the
/// operation runs without it, at a loudly reported weaker
/// promise).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CapabilityEdgeKind {
    /// The operation cannot run without the capability.
    Required,
    /// One qualified way to run; absence degrades to the
    /// named fallback instead of blocking silently.
    Alternative,
    /// The operation runs without it, degraded.
    Optional,
}

impl CapabilityEdgeKind {
    /// Stable wire name of the edge kind.
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Required => "required",
            Self::Alternative => "alternative",
            Self::Optional => "optional",
        }
    }
}

/// One capability edge of the single registry (SAI-212):
/// `capability` stands in the named relation (`kind`) to
/// `operation` under `profile` (`None` = every profile, the
/// request key `default` when the caller names none), with
/// `fallback` the one viable alternative operation when
/// this edge blocks or degrades the request. The registry
/// is deliberately bounded to the media-production edges:
/// it is an explanation surface, never a machine inventory.
#[derive(Debug, Clone, Copy)]
pub struct CapabilityEdgeSpec {
    /// Capability name (`ffmpeg.libx264`, ...).
    pub capability: &'static str,
    /// Operation key the edge constrains. Guide-family keys
    /// name CLI commands; `rehearsal` is the OPERATIONS name.
    pub operation: &'static str,
    /// Request profile the edge applies to, when scoped.
    pub profile: Option<&'static str>,
    /// Required, alternative or optional relation.
    pub kind: CapabilityEdgeKind,
    /// Viable alternative operation offered when this edge
    /// is absent, when any.
    pub fallback: Option<&'static str>,
    /// Why the edge holds, in one line.
    pub note: &'static str,
}

/// Capability name: the ordinary H.264 guide encoder.
pub const CAPABILITY_LIBX264: &str = "ffmpeg.libx264";
/// Capability name: the lossless RGB master encoder.
pub const CAPABILITY_LIBX264RGB: &str = "ffmpeg.libx264rgb";
/// Capability name: the native AAC audio encoder.
pub const CAPABILITY_AAC: &str = "ffmpeg.aac";
/// Capability name: the independent ffprobe verifier.
pub const CAPABILITY_FFPROBE: &str = "verifier.ffprobe";
/// Capability name: a qualified Bevy GPU 3D pass.
pub const CAPABILITY_BEVY: &str = "bevy.gpu3d.qualified";

/// The one capability registry (SAI-212): every
/// required/alternative/optional edge between an external
/// capability and a media operation, in this one list.
/// `narration-correct` deliberately has no edge: the native
/// sidecar correction is pure Rust, so no missing encoder
/// can affect it — the reverse view proves that instead of
/// assuming it.
pub const CAPABILITY_EDGES: &[CapabilityEdgeSpec] = &[
    CapabilityEdgeSpec {
        capability: CAPABILITY_LIBX264,
        operation: "guide",
        profile: Some("default"),
        kind: CapabilityEdgeKind::Required,
        fallback: None,
        note: "the ordinary H.264 guide encodes through the exact libx264 name",
    },
    CapabilityEdgeSpec {
        capability: CAPABILITY_LIBX264RGB,
        operation: "guide",
        profile: Some("rgb-master"),
        kind: CapabilityEdgeKind::Required,
        fallback: Some("guide"),
        note: "a lossless RGB master needs the exact libx264rgb name; the ordinary H.264 guide does not, and the ordinary guide stays available without it",
    },
    CapabilityEdgeSpec {
        capability: CAPABILITY_AAC,
        operation: "narration-mix",
        profile: None,
        kind: CapabilityEdgeKind::Required,
        fallback: Some("guide"),
        note: "the narration mux encodes the mixed voice as AAC; a silent guide needs no audio encoder",
    },
    CapabilityEdgeSpec {
        capability: CAPABILITY_FFPROBE,
        operation: "guide",
        profile: None,
        kind: CapabilityEdgeKind::Optional,
        fallback: None,
        note: "independent verification prefers ffprobe; without it the ffmpeg decoder fallback is reported, never hidden",
    },
    CapabilityEdgeSpec {
        capability: CAPABILITY_FFPROBE,
        operation: "narration-mix",
        profile: None,
        kind: CapabilityEdgeKind::Required,
        fallback: None,
        note: "the mux alignment gate reads AAC priming through ffprobe",
    },
    CapabilityEdgeSpec {
        capability: CAPABILITY_LIBX264,
        operation: "rehearsal",
        profile: None,
        kind: CapabilityEdgeKind::Required,
        fallback: None,
        note: "the rehearsal MP4 encodes through the exact libx264 name on every render profile",
    },
    CapabilityEdgeSpec {
        capability: CAPABILITY_BEVY,
        operation: "rehearsal",
        profile: Some("bevy-gpu-3d"),
        kind: CapabilityEdgeKind::Alternative,
        fallback: Some("rehearsal"),
        note: "an unqualified Bevy pass leaves the portable rehearsal route available; requesting the Bevy profile without qualification degrades loudly to it",
    },
];

/// Schema of the bounded capability-impact view (SAI-212).
pub const CAPABILITY_IMPACT_SCHEMA: &str = "saiakera.capability-impact.v1";
/// How long capability evidence stays current in a view
/// (SAI-212): past this age the evidence is stale, the
/// operation reads `unknown`, and nothing authorizes
/// production from it.
pub const CAPABILITY_EVIDENCE_TTL_SECS: u64 = 60 * 60;
/// Stable reason: an optional capability is missing, so the
/// operation runs degraded (SAI-212).
pub const REASON_OPTIONAL_CAPABILITY_MISSING: &str = "optional_capability_missing";
/// Stable reason: the requested alternative is unavailable,
/// so the operation degrades to its named fallback (SAI-212).
pub const REASON_ALTERNATIVE_UNAVAILABLE: &str = "alternative_unavailable";
/// Stable reason: no evidence was supplied for a required
/// capability, so the operation is unknown (SAI-212).
pub const REASON_EVIDENCE_UNAVAILABLE: &str = "evidence_unavailable";
/// Stable reason: the supplied evidence is stale (SAI-212).
pub const REASON_EVIDENCE_STALE: &str = "evidence_stale";

/// Distinct capability names of the registry, in registry
/// order (SAI-212).
pub fn capability_names() -> Vec<&'static str> {
    let mut names: Vec<&'static str> = Vec::new();
    for edge in CAPABILITY_EDGES {
        if !names.contains(&edge.capability) {
            names.push(edge.capability);
        }
    }
    names
}

/// Distinct operation keys the capability view knows
/// (SAI-212): every operation named by an edge, plus
/// `narration-correct`, whose absence of edges is itself
/// the published fact. In registry order.
pub fn capability_operations() -> Vec<&'static str> {
    let mut operations: Vec<&'static str> = Vec::new();
    for edge in CAPABILITY_EDGES {
        if !operations.contains(&edge.operation) {
            operations.push(edge.operation);
        }
    }
    if !operations.contains(&"narration-correct") {
        operations.push("narration-correct");
    }
    operations
}

/// `(operation, profile key)` pairs of the bounded view
/// universe (SAI-212), in registry order: one pair per
/// scoped profile plus the unscoped default of each
/// operation, then the edgeless `narration-correct`.
fn capability_operation_pairs() -> Vec<(&'static str, &'static str)> {
    let mut pairs: Vec<(&'static str, &'static str)> = Vec::new();
    let push = |pairs: &mut Vec<(&'static str, &'static str)>, pair| {
        if !pairs.contains(&pair) {
            pairs.push(pair);
        }
    };
    for edge in CAPABILITY_EDGES {
        push(
            &mut pairs,
            (edge.operation, edge.profile.unwrap_or("default")),
        );
    }
    push(&mut pairs, ("narration-correct", "default"));
    pairs
}

/// Per-edge verdict inside one assessment (SAI-212).
#[derive(Clone, Copy, PartialEq, Eq)]
enum EdgeVerdict {
    Present,
    AbsentConclusive,
    UnknownStale,
    UnknownMissing,
    UnknownReplaced,
}

impl EdgeVerdict {
    fn as_str(&self) -> &'static str {
        match self {
            Self::Present => "present",
            Self::AbsentConclusive => "absent",
            _ => "unknown",
        }
    }
}

/// Evidence matching one edge: same capability, profile key
/// equal to the edge's scoped profile or `default` for an
/// unscoped edge (SAI-212). First match wins.
fn edge_evidence<'a>(
    evidence: &'a [CapabilityEvidence],
    edge: &CapabilityEdgeSpec,
) -> Option<&'a CapabilityEvidence> {
    let key = edge.profile.unwrap_or("default");
    evidence
        .iter()
        .find(|item| item.capability == edge.capability && item.profile == key)
}

fn verdict_of(evidence: Option<&CapabilityEvidence>, now_unix_secs: u64) -> EdgeVerdict {
    let Some(evidence) = evidence else {
        return EdgeVerdict::UnknownMissing;
    };
    if !evidence.conclusive {
        return EdgeVerdict::UnknownMissing;
    }
    if evidence.is_stale(now_unix_secs, CAPABILITY_EVIDENCE_TTL_SECS) {
        return EdgeVerdict::UnknownStale;
    }
    if evidence.recheck().is_err() {
        return EdgeVerdict::UnknownReplaced;
    }
    if evidence.present {
        EdgeVerdict::Present
    } else {
        EdgeVerdict::AbsentConclusive
    }
}

fn verdict_reason(verdict: EdgeVerdict, evidence: Option<&CapabilityEvidence>) -> String {
    match verdict {
        EdgeVerdict::Present => String::new(),
        EdgeVerdict::AbsentConclusive => evidence
            .and_then(|item| item.reason)
            .unwrap_or("capability_missing")
            .to_string(),
        EdgeVerdict::UnknownStale => REASON_EVIDENCE_STALE.to_string(),
        EdgeVerdict::UnknownMissing => REASON_EVIDENCE_UNAVAILABLE.to_string(),
        EdgeVerdict::UnknownReplaced => crate::headless_encode::PROVIDER_REPLACED.to_string(),
    }
}

fn state_rank(state: &str) -> u8 {
    match state {
        "ready" => 0,
        "degraded" => 1,
        "unknown" => 2,
        _ => 3,
    }
}

/// Assessment of one operation under supplied evidence
/// (SAI-212): state, stable reasons, per-edge verdicts and
/// the fallback/probe pointers the view publishes.
struct OperationAssessment {
    state: &'static str,
    reasons: Vec<String>,
    edges: Vec<(
        &'static CapabilityEdgeSpec,
        EdgeVerdict,
        Option<CapabilityEvidence>,
    )>,
    fallback: Option<&'static str>,
    first_missing_capability: Option<&'static str>,
}

fn assess_operation(
    operation: &str,
    profile_key: &str,
    evidence: &[CapabilityEvidence],
    now_unix_secs: u64,
) -> OperationAssessment {
    let mut state = "ready";
    let mut reasons: Vec<String> = Vec::new();
    let mut edges = Vec::new();
    let mut fallback: Option<&'static str> = None;
    let mut first_missing_capability: Option<&'static str> = None;
    for edge in CAPABILITY_EDGES.iter().filter(|edge| {
        edge.operation == operation && (edge.profile.is_none() || edge.profile == Some(profile_key))
    }) {
        let matched = edge_evidence(evidence, edge);
        let verdict = verdict_of(matched, now_unix_secs);
        if verdict != EdgeVerdict::Present
            && first_missing_capability.is_none()
            && edge.kind == CapabilityEdgeKind::Required
        {
            first_missing_capability = Some(edge.capability);
        }
        let edge_state: &str = match edge.kind {
            CapabilityEdgeKind::Required => match verdict {
                EdgeVerdict::Present => "ready",
                EdgeVerdict::AbsentConclusive => "blocked",
                _ => "unknown",
            },
            CapabilityEdgeKind::Alternative => {
                if verdict == EdgeVerdict::Present {
                    "ready"
                } else {
                    fallback = fallback.or(edge.fallback);
                    "degraded"
                }
            }
            CapabilityEdgeKind::Optional => {
                if verdict == EdgeVerdict::Present {
                    "ready"
                } else {
                    "degraded"
                }
            }
        };
        if verdict != EdgeVerdict::Present {
            if fallback.is_none()
                && matches!(edge.kind, CapabilityEdgeKind::Required)
                && let Some(edge_fallback) = edge.fallback
            {
                fallback = Some(edge_fallback);
            }
            let reason = match edge.kind {
                CapabilityEdgeKind::Required => verdict_reason(verdict, matched),
                CapabilityEdgeKind::Alternative => REASON_ALTERNATIVE_UNAVAILABLE.to_string(),
                CapabilityEdgeKind::Optional => REASON_OPTIONAL_CAPABILITY_MISSING.to_string(),
            };
            if !reasons.contains(&reason) {
                reasons.push(reason);
            }
        }
        if state_rank(edge_state) > state_rank(state) {
            state = edge_state;
        }
        edges.push((edge, verdict, matched.cloned()));
    }
    OperationAssessment {
        state,
        reasons,
        edges,
        fallback,
        first_missing_capability,
    }
}

/// Whether `operation` is dispatchable under the grant for
/// the capability view (SAI-212): operations of the shared
/// catalog gate exactly as `describe` reports them;
/// guide-family keys are CLI commands the catalog does not
/// carry, so the grant gate does not apply to them here.
fn capability_grant_available(operation: &str, grant: &DiscoveryGrant) -> bool {
    match lookup_operation(operation) {
        Some(op) => operation_availability(op, grant).0,
        None => true,
    }
}

fn capability_next_action(
    operation: &str,
    profile_key: &str,
    grant_available: bool,
    assessment: &OperationAssessment,
    evidence: &[CapabilityEvidence],
    now_unix_secs: u64,
) -> String {
    if !grant_available {
        return format!("describe {operation}");
    }
    match assessment.state {
        "ready" => format!("call {operation}"),
        "degraded" => format!("call {}", assessment.fallback.unwrap_or(operation)),
        "blocked" => match assessment.fallback {
            // A fallback naming the same operation is the
            // default profile of it (the RGB master falling
            // back to the ordinary guide); a different
            // operation entirely is its own fallback.
            Some(fallback_op)
                if (fallback_op != operation || profile_key != "default")
                    && matches!(
                        assess_operation(fallback_op, "default", evidence, now_unix_secs).state,
                        "ready" | "degraded"
                    ) =>
            {
                format!("call {fallback_op}")
            }
            _ => format!("describe {operation}"),
        },
        _ => match assessment.first_missing_capability {
            Some(capability) => format!("probe {capability}"),
            None => format!("describe {operation}"),
        },
    }
}

/// Bounded remaining-operations list (SAI-212): universe
/// pairs outside `exclude`, each with its assessed state.
/// The universe is the registry's own operation/profile
/// pairs, never a machine inventory.
fn remaining_operations(
    exclude_operation: &str,
    exclude_profile_key: &str,
    evidence: &[CapabilityEvidence],
    now_unix_secs: u64,
) -> Vec<Value> {
    capability_operation_pairs()
        .into_iter()
        .filter(|(operation, key)| *operation != exclude_operation || *key != exclude_profile_key)
        .map(|(operation, key)| {
            let assessment = assess_operation(operation, key, evidence, now_unix_secs);
            json!({
                "operation": operation,
                "profile": key,
                "state": assessment.state,
            })
        })
        .collect()
}

/// Operation-side capability view (SAI-212): whether
/// `operation` under `profile` is `ready`, `degraded`,
/// `blocked` or `unknown` given the supplied probe
/// evidence, with stable reasons, the evidence scope and
/// fingerprint per edge, the operations that remain, and
/// exactly one permitted next action. The grant gates the
/// action first: an operation the grant does not offer is
/// never answered `call`. Unknown (no evidence, stale
/// evidence, or a replaced provider at recheck) never
/// authorizes production; a missing required capability is
/// `blocked`, never a silent degradation. The answer
/// publishes no host path and no credential: only stable
/// reasons, scopes and fingerprints.
pub fn operation_capability_value(
    operation: &str,
    profile: Option<&str>,
    grant: &DiscoveryGrant,
    evidence: &[CapabilityEvidence],
    now_unix_secs: u64,
) -> Value {
    let profile_key = profile.unwrap_or("default");
    let known = capability_operations().contains(&operation)
        || lookup_operation(operation).is_some()
        || lookup_recipe(operation).is_some();
    let assessment = assess_operation(operation, profile_key, evidence, now_unix_secs);
    let grant_available = capability_grant_available(operation, grant);
    let (state, reasons) = if known {
        (assessment.state, assessment.reasons.clone())
    } else {
        ("unknown", vec![REASON_EVIDENCE_UNAVAILABLE.to_string()])
    };
    let production_authorized = grant_available && known && matches!(state, "ready" | "degraded");
    let view_assessment = OperationAssessment {
        state,
        reasons: reasons.clone(),
        edges: assessment.edges.clone(),
        fallback: assessment.fallback,
        first_missing_capability: assessment.first_missing_capability,
    };
    let next_action = if known {
        capability_next_action(
            operation,
            profile_key,
            grant_available,
            &view_assessment,
            evidence,
            now_unix_secs,
        )
    } else {
        format!("describe {operation}")
    };
    let edges: Vec<Value> = view_assessment
        .edges
        .iter()
        .map(|(edge, verdict, matched)| {
            let mut entry = json!({
                "capability": edge.capability,
                "kind": edge.kind.as_str(),
                "profile": edge.profile,
                "verdict": verdict.as_str(),
                "evidence_scope": matched
                    .as_ref()
                    .map_or(crate::headless_encode::EVIDENCE_SCOPE_NONE, |item| item.scope),
            });
            if let Some(item) = matched {
                entry["fingerprint"] = json!(item.fingerprint);
                entry["stale"] = json!(item.is_stale(now_unix_secs, CAPABILITY_EVIDENCE_TTL_SECS));
            }
            entry
        })
        .collect();
    json!({
        "schema": CAPABILITY_IMPACT_SCHEMA,
        "operation": operation,
        "profile": profile_key,
        "state": state,
        "callable": production_authorized,
        "production_authorized": production_authorized,
        "grant_available": grant_available,
        "reasons": reasons,
        "edges": edges,
        "fallback": view_assessment.fallback,
        "remaining_operations": remaining_operations(
            operation,
            profile_key,
            evidence,
            now_unix_secs,
        ),
        "next_action": next_action,
        "cache_key": discovery_cache_key(grant),
    })
}

/// Capability-side impact view (SAI-212): every operation
/// the registry says `capability` touches, in registry
/// order, each with its own assessed state, stable reasons
/// and one permitted next action — plus the operations the
/// capability cannot affect, which remain available. Same
/// evidence, grant and registry as
/// [`operation_capability_value`], read in the other
/// direction, so both answers always agree.
pub fn capability_impact_value(
    capability: &str,
    grant: &DiscoveryGrant,
    evidence: &[CapabilityEvidence],
    now_unix_secs: u64,
) -> Value {
    let mut affected: Vec<Value> = Vec::new();
    let mut worst = "ready";
    for edge in CAPABILITY_EDGES
        .iter()
        .filter(|edge| edge.capability == capability)
    {
        let profile_key = edge.profile.unwrap_or("default");
        let view = operation_capability_value(
            edge.operation,
            Some(profile_key),
            grant,
            evidence,
            now_unix_secs,
        );
        let state: &'static str = match view["state"].as_str() {
            Some("ready") => "ready",
            Some("degraded") => "degraded",
            Some("blocked") => "blocked",
            _ => "unknown",
        };
        if state_rank(state) > state_rank(worst) {
            worst = state;
        }
        affected.push(json!({
            "operation": edge.operation,
            "profile": profile_key,
            "kind": edge.kind.as_str(),
            "state": state,
            "reasons": view["reasons"].clone(),
            "fallback": view["fallback"].clone(),
            "next_action": view["next_action"].clone(),
            "production_authorized": view["production_authorized"].clone(),
        }));
    }
    let remaining: Vec<Value> = capability_operation_pairs()
        .into_iter()
        .filter(|(operation, key)| {
            !CAPABILITY_EDGES.iter().any(|edge| {
                edge.capability == capability
                    && edge.operation == *operation
                    && (edge.profile.is_none() || edge.profile == Some(*key))
            })
        })
        .map(|(operation, key)| {
            let assessment = assess_operation(operation, key, evidence, now_unix_secs);
            json!({
                "operation": operation,
                "profile": key,
                "state": assessment.state,
            })
        })
        .collect();
    json!({
        "schema": CAPABILITY_IMPACT_SCHEMA,
        "capability": capability,
        "state": worst,
        "affected_operations": affected,
        "remaining_operations": remaining,
        "cache_key": discovery_cache_key(grant),
    })
}

/// Discovery failure with a stable code and, for unknown
/// terms, a repair hint over published names only.
#[derive(Debug, Clone)]
pub struct DiscoveryError {
    /// Stable error code (`unknown_operation`, ...).
    pub code: String,
    /// Human-readable message.
    pub message: String,
    /// Optional repair hint.
    pub hint: Option<String>,
}

/// Machine-readable description of one operation (SAI-144):
/// canonical name (legacy aliases resolve here), alias list,
/// inputs with units and limits, outputs, effects, stable
/// errors, availability under the grant, missing capabilities
/// and one runnable example -- all read from [`OPERATIONS`],
/// including the rehearsal operation. An unknown name fails
/// with `unknown_operation` and a hint over published names.
pub fn describe_operation(name: &str, grant: &DiscoveryGrant) -> Result<Value, DiscoveryError> {
    let Some(op) = lookup_operation(name) else {
        // SAI-156: recipe ids describe through the same
        // targeted door, so topic, describe and invocation
        // share one registry.
        if lookup_recipe(name).is_some() {
            return describe_recipe(name, grant);
        }
        let known: Vec<&str> = OPERATIONS.iter().map(|op| op.name).collect();
        return Err(DiscoveryError {
            code: UNKNOWN_OPERATION.to_string(),
            message: format!("No published operation named '{name}'"),
            hint: Some(format!(
                "Try one of the published operations ({}) or recipes ({}) or a topic query such as \"rehearsal actor\"",
                known.join(", "),
                recipe_ids().join(", ")
            )),
        });
    };
    let (available, reason) = operation_availability(op, grant);
    let missing = missing_capabilities(op, grant);
    let inputs: Vec<Value> = op
        .inputs
        .iter()
        .map(|input| {
            let mut entry = json!({
                "name": input.name,
                "type": input.ty,
                "required": input.required,
            });
            if let Some(unit) = input.unit {
                entry["unit"] = json!(unit);
            }
            if let Some(limits) = input.limits {
                entry["limits"] = json!(limits);
            }
            entry
        })
        .collect();
    let mut out = json!({
        "schema": "saiakera.discovery.describe.v1",
        "name": op.name,
        "aliases": op.aliases,
        "summary": op.summary,
        "scope": op.scope,
        "surface": op.surface,
        "available": available,
        "callable": available,
        "revision": BUILD_REVISION,
        "cache_key": discovery_cache_key(grant),
        "inputs": inputs,
        "outputs": op.outputs,
        "effects": op.effects,
        "errors": op.errors,
        "limits": limits_value(),
        "example": op.example,
    });
    if let Some(reason) = reason {
        out["unavailable_reason"] = json!(reason);
    }
    if !missing.is_empty() {
        out["missing_capabilities"] = json!(missing);
        out["missing_capability_code"] = json!(MISSING_CAPABILITY);
    }
    if op.requires_feature.is_some() {
        out["requires_feature"] = json!(op.requires_feature);
    }
    // SAI-203: the one isolated-route projection rides every
    // descriptor, so CLI and MCP describe answers distinguish
    // compiled/configured/authorized/verified identically.
    out["isolated_route"] = isolated_route_projection(grant);
    // SAI-212: the bounded capability-impact block rides
    // every descriptor too. Describe is a pure offline read,
    // so it carries no probe evidence: an operation with
    // registered edges reads `unknown` here with the one
    // permitted probe action, never a production promise,
    // until a probing consumer (MCP `why`) supplies
    // evidence. The block is identical from CLI, MCP and
    // the TypeScript SDK because all three read this value.
    let now_unix_secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs())
        .unwrap_or(0);
    out["capability_impact"] = operation_capability_value(op.name, None, grant, &[], now_unix_secs);
    // SAI-156: an operation with a reviewed recipe door
    // names the typed id that runs it.
    if let Some(recipe) = recipe_for_operation(op.name) {
        out["recipe_id"] = json!(recipe.id);
    }
    // SAI-201: a film operation under a film-fixing grant
    // names the effective selected revision and ruling take,
    // the exact binding its calls must present.
    if op.requires_grant == "film"
        && let Some(film_revision) = &grant.film_revision
    {
        out["film_revision"] = json!(film_revision);
        out["selected_take_id"] = json!(&grant.selected_take_id);
    }
    Ok(out)
}

/// One authoring lens (SAI-154, Orbe v2.1): the single
/// concern a short creative brief changes, the one
/// discoverable operation behind it and the working native
/// route offered when that operation is not callable under
/// the effective grant. Lenses are routing vocabulary over
/// [`OPERATIONS`], never a second catalog: the operation
/// name a route returns is looked up in the same registry
/// `describe` expands, so the descriptor a caller loads is
/// the one the route promised.
#[derive(Debug, Clone, Copy)]
pub struct LensSpec {
    /// Canonical lens name (`camera`, `biped`, `environment`
    /// or `finish`).
    pub name: &'static str,
    /// One-line English summary of the concern.
    pub summary: &'static str,
    /// Topic keywords matched by short briefs.
    pub keywords: &'static [&'static str],
    /// Primary discoverable operation behind this lens.
    pub operation: &'static str,
    /// Working native route offered when the primary
    /// operation is unavailable or its required capability
    /// is missing, so an absent dependency degrades to a
    /// permitted native step or a named limitation instead
    /// of a dead end.
    pub native_fallback: Option<&'static str>,
    /// Specific limitation named when a brief asks for an
    /// effect this build cannot certify (finish lens).
    pub unavailable_limitation: Option<&'static str>,
}

/// Every authoring lens, in routing order. Ties resolve to
/// the earlier lens, so routing is deterministic.
pub const LENSES: &[LensSpec] = &[
    LensSpec {
        name: "camera",
        summary: "Camera position, orbit and the takes that respect the director intent",
        keywords: &[
            "camera",
            "orbit",
            "orbital",
            "yaw",
            "angle",
            "framing",
            "pan",
            "tilt",
            "dolly",
            "zoom",
            "alternatives",
            "takes",
            "board",
            "render",
            "review",
            "stills",
            "selected",
        ],
        operation: "compare",
        native_fallback: None,
        unavailable_limitation: None,
    },
    LensSpec {
        name: "biped",
        summary: "A biped actor: articulated pose from a declared rig and clip",
        keywords: &[
            "biped",
            "actor",
            "person",
            "character",
            "humanoid",
            "figure",
            "walker",
            "rig",
            "clip",
            "pose",
        ],
        operation: "rehearsal",
        native_fallback: Some(
            "Measure a rig-free static instance with `saiakera modules` (translation-only placement, no articulated pose); declare a rig and clip in the Assembly to resolve the articulated pose",
        ),
        unavailable_limitation: None,
    },
    LensSpec {
        name: "environment",
        summary: "The environment around the subject: composed background and setting",
        keywords: &[
            "environment",
            "background",
            "backdrop",
            "setting",
            "surroundings",
            "exterior",
            "interior",
        ],
        operation: "cinematic-compose-preview",
        native_fallback: Some(
            "Compose with the CLI instead: `saiakera cinematic PROJECT.json COMPOSITION.json OUTPUT.json` writes the rehearsal document in every build",
        ),
        unavailable_limitation: None,
    },
    LensSpec {
        name: "finish",
        summary: "The finish: named look, surface style, fog and light",
        keywords: &[
            "finish",
            "look",
            "wet-night",
            "dusk",
            "surface",
            "fog",
            "flare",
            "rain",
            "grade",
            "grading",
            "mood",
            "lighting",
        ],
        operation: "look",
        native_fallback: Some(
            "Apply the native wet-night surface style (`sai.film(...).look(\"wet-night\")`): low-roughness wet materials and fog, with rain and measured reflections reported unsupported, never simulated",
        ),
        unavailable_limitation: Some(
            "Lens flare, rain simulation and measured reflections are not available in this build: a look alone cannot certify a lens effect or a measured reflection",
        ),
    },
];

/// Resolve a lens name to its registry entry.
pub fn lookup_lens(name: &str) -> Option<&'static LensSpec> {
    LENSES.iter().find(|lens| lens.name == name)
}

fn lens_score(lens: &LensSpec, terms: &[String]) -> usize {
    let mut score = 0;
    for term in terms {
        if lens.name == term {
            score += 10;
        } else if term.len() >= 3 && lens.name.contains(term.as_str()) {
            score += 6;
        }
        if lens.keywords.iter().any(|keyword| keyword == term) {
            score += 5;
        } else if term.len() >= 3
            && lens
                .keywords
                .iter()
                .any(|keyword| keyword.contains(term.as_str()))
        {
            score += 3;
        }
        // Partial matches need a minimum length: a one-letter
        // term is a substring of almost every summary and
        // would route "put a person in the shot" to camera.
        if term.len() >= 3 && lens.summary.to_lowercase().contains(term.as_str()) {
            score += 2;
        }
    }
    score
}

/// Actor words that name *who* a biped brief places.
const BIPED_ACTOR_WORDS: &[&str] = &[
    "actor",
    "actors",
    "person",
    "people",
    "biped",
    "character",
    "humanoid",
    "figure",
    "walker",
    "traveller",
    "traveler",
    "man",
    "woman",
];
/// Action words that name *what* the biped does. Matched as
/// token prefixes so `walks`/`walking` count for `walk`.
const BIPED_ACTION_WORDS: &[&str] = &[
    "walk", "run", "turn", "idle", "crouch", "evade", "move", "carry", "dance", "jump", "sit",
    "stand", "cross",
];
/// Phrases naming an effect no look in this build certifies.
const UNAVAILABLE_FINISH_PHRASES: &[&str] = &[
    "lens flare",
    "lens-flare",
    "flare",
    "rain simulation",
    "measured reflection",
    "measured reflections",
];
/// Words that follow the capability link from the camera
/// lens to the review operation (a board or a selected
/// render is review evidence, not a new camera search).
const REVIEW_LINK_WORDS: &[&str] = &["board", "review", "stills", "still", "render", "selected"];
/// Words that follow the capability link from the biped lens
/// to the evade-and-fall recipe (SAI-191): an evade/dodge fall
/// brief is that recipe's facts, not a generic walk rehearsal.
const EVADE_LINK_WORDS: &[&str] = &["evade", "evades", "dodge", "dodges", "fall", "falls"];
/// Road words (SAI-202): no road descriptor or reviewed road
/// recipe is registered, so a road/driving brief gets the
/// bounded honest alternative instead of a borrowed lens.
const ROAD_WORDS: &[&str] = &[
    "road",
    "roads",
    "roadway",
    "highway",
    "carretera",
    "carreteras",
];
/// Vehicle words that make a road brief a driving scene
/// (SAI-202, exact terms only so `cartoon` never counts).
const ROAD_VEHICLE_WORDS: &[&str] = &[
    "car",
    "cars",
    "coche",
    "coches",
    "vehicle",
    "vehicles",
    "vehiculo",
    "drive",
    "drives",
    "driving",
    "conduciendo",
    "conducir",
    "headlights",
    "headlight",
    "faros",
];

fn has_word(terms: &[String], words: &[&str]) -> bool {
    terms.iter().any(|term| {
        words
            .iter()
            .any(|word| term == word || term.starts_with(word))
    })
}

/// Route one short creative brief to its lens and the one
/// permitted next action (SAI-154): at most one lens, one
/// discoverable operation (the descriptor to load next) and
/// one bounded `next_action`. The shortest permitted path
/// is `direct`; isolated composition is offered only when
/// the brief asks for a new rule and the isolated route is
/// verified under the grant (SAI-203: compiled, configured
/// and authorized alone never present an isolated run).
/// A decision is
/// asked only when a material constraint is missing: no
/// lens at all, or a biped brief that does not name both
/// the actor and the action. An unavailable operation or
/// missing capability is reported with `available: false`,
/// never listed as executable, and carries the lens native
/// fallback. SAI-202: a brief naming a reviewed deliverable
/// recipe routes to that recipe door before the broad lens;
/// an equal tie asks one bounded question, and a road brief
/// (no registered road recipe) answers with its limitation
/// and bounded alternatives. The answer stays within
/// [`TOPIC_MAX_BYTES`] bytes for any brief (the echoed
/// brief is truncated) and advertises the unchanged topic
/// budgets, so a pilot can route without fetching the full
/// catalog.
pub fn route_value(brief: &str, grant: &DiscoveryGrant) -> Value {
    let terms = topic_terms(brief);
    let lower = brief.to_lowercase();
    let mut best: Option<(usize, &LensSpec)> = None;
    for lens in LENSES {
        let score = lens_score(lens, &terms);
        if score > 0 && best.is_none_or(|(current, _)| score > current) {
            best = Some((score, lens));
        }
    }
    let brief_echo: String = if brief.chars().count() > 200 {
        let mut truncated: String = brief.chars().take(197).collect();
        truncated.push_str("...");
        truncated
    } else {
        brief.to_string()
    };
    let isolated_requested = lower.contains("new rule")
        || lower.contains("custom rule")
        || lower.contains("isolated composition");
    // SAI-203: the isolated path is offered only at the
    // verified rung of the one projection — a compiled broker,
    // a configured endpoint or an authorizing grant alone
    // never present an isolated run as callable. Below
    // verified the direct portable route is the selected
    // alternative and the limitation names the missing rung.
    let isolated = isolated_route_projection(grant);
    let isolated_verified = isolated["verified"].as_bool().unwrap_or(false);
    let path = if isolated_requested && isolated_verified {
        "isolated-composition"
    } else {
        "direct"
    };
    let mut out = json!({
        "schema": "saiakera.discovery.route.v1",
        "brief": brief_echo,
        "build_revision": BUILD_REVISION,
        "cache_key": discovery_cache_key(grant),
        "topic_max_results": TOPIC_MAX_RESULTS,
        "topic_max_bytes": TOPIC_MAX_BYTES,
        "path": path,
        "isolated_route": isolated,
    });
    if isolated_requested && !isolated_verified {
        let state = out["isolated_route"]["state"]
            .as_str()
            .unwrap_or("unverified")
            .to_string();
        let why = out["isolated_route"]["reason"]
            .as_str()
            .unwrap_or("no current disposable-host verification")
            .to_string();
        out["composition_limitation"] = json!(format!(
            "isolated composition is not callable at state {state}: {why}; the portable direct route stays permitted and no sandbox environment is constructed"
        ));
    }
    // SAI-202: a brief naming a reviewed deliverable recipe
    // (its id/alias, or its deliverable-plus-capability
    // keywords) routes to that recipe door on the first useful
    // action, before any broad lens category. A recipe whose
    // operation is a published generic operation keeps the
    // lens path below, so legitimate comparison and board
    // requests keep their SAI-154 route.
    let named = best_named_recipe(&terms);
    if let Some((winner, tied)) = named.filter(|(winner, _)| !recipe_is_generic_door(winner)) {
        if let Some(other) = tied {
            out["lens"] = best
                .map(|(_, lens)| json!(lens.name))
                .unwrap_or(Value::Null);
            out["operation"] = Value::Null;
            out["descriptor"] = Value::Null;
            out["available"] = json!(false);
            out["callable"] = json!(false);
            out["decision_required"] = json!(true);
            out["decision_question"] = json!(format!(
                "This brief names two reviewed recipes equally ({} and {}): which deliverable should run?",
                winner.id, other.id
            ));
            out["next_action"] = json!(
                "ask-decision: answer with one recipe id and route the answered brief again; discovery executes no render, install or host"
            );
            return out;
        }
        let recipe_available =
            grant.mcp_feature || grant.features.iter().any(|active| active == "mcp");
        let lens_label: Option<&str> = match winner.descriptor {
            "k8s-service-lesson" => None,
            "rooftop" | "character2d" => Some("biped"),
            "parallax" => Some("environment"),
            "orrery" => Some("camera"),
            "cartoon-ink" => Some("finish"),
            _ => best.map(|(_, lens)| lens.name),
        };
        out["lens"] = lens_label.map_or(Value::Null, |label| json!(label));
        out["operation"] = json!(winner.operation);
        out["descriptor"] = json!(winner.descriptor);
        out["recipe_id"] = json!(winner.id);
        out["available"] = json!(recipe_available);
        out["callable"] = json!(recipe_available);
        out["decision_required"] = json!(false);
        if recipe_available {
            out["next_action"] = json!(winner.example);
        } else {
            out["unavailable_reason"] =
                json!("requires the mcp feature, not compiled in this build");
            out["next_action"] = json!(format!(
                "saiakera capabilities --describe {} (describe the named reviewed recipe first; its door runs over saiakera_run_recipe and needs the mcp feature in this build)",
                winner.id
            ));
        }
        return out;
    }
    // SAI-202 Road: a road/driving brief with no named recipe
    // has no registered provider in this build; it answers with
    // the limitation and bounded choices, never a borrowed lens
    // route presented as a road scene.
    let road_unanswered = named.is_none()
        && terms.iter().any(|term| ROAD_WORDS.contains(&term.as_str()))
        && terms
            .iter()
            .any(|term| ROAD_VEHICLE_WORDS.contains(&term.as_str()));
    let road_question = "No road recipe is registered; which bounded alternative fits instead: the parallax-landscape recipe, the station-concept-sheet recipe, or an environment compose with a named finish look?";
    let road_limitation = "No road descriptor or reviewed road recipe is registered in this build: a road or driving scene cannot be planned as a reviewed recipe here";
    let road_next = "ask-decision: choose one bounded alternative (parallax-landscape | station-concept-sheet | environment compose with a named look) and route that brief; discovery executes no render, install or host";
    let Some((_, lens)) = best else {
        out["lens"] = Value::Null;
        out["operation"] = Value::Null;
        out["descriptor"] = Value::Null;
        out["available"] = json!(false);
        out["callable"] = json!(false);
        out["decision_required"] = json!(true);
        if road_unanswered {
            out["limitation"] = json!(road_limitation);
            out["decision_question"] = json!(road_question);
            out["next_action"] = json!(road_next);
            if let Some(fallback) =
                lookup_lens("environment").and_then(|environment| environment.native_fallback)
            {
                out["native_route"] = json!(fallback);
            }
        } else {
            out["decision_question"] =
                json!("Which lens does this brief change: camera, biped, environment or finish?");
            out["next_action"] = json!(
                "ask-decision, then route the answered brief again (one lens needs one descriptor, never the full catalog)"
            );
        }
        return out;
    };
    // Capability link: a board or selected-render request
    // under the camera lens follows through to review.
    let operation_name = if lens.name == "camera" && has_word(&terms, REVIEW_LINK_WORDS) {
        "review"
    } else {
        lens.operation
    };
    let op = lookup_operation(operation_name).expect("every lens operation is published");
    let (available, reason) = operation_availability(op, grant);
    let missing = missing_capabilities(op, grant);
    out["lens"] = json!(lens.name);
    out["operation"] = json!(op.name);
    out["descriptor"] = json!(op.name);
    if road_unanswered {
        out["available"] = json!(available);
        out["callable"] = json!(available);
        if let Some(reason) = reason {
            out["unavailable_reason"] = json!(reason);
        }
        if !missing.is_empty() {
            out["missing_capabilities"] = json!(missing);
            out["missing_capability_code"] = json!(MISSING_CAPABILITY);
        }
        out["limitation"] = json!(road_limitation);
        out["decision_required"] = json!(true);
        out["decision_question"] = json!(road_question);
        out["next_action"] = json!(road_next);
        if let Some(fallback) =
            lookup_lens("environment").and_then(|environment| environment.native_fallback)
        {
            out["native_route"] = json!(fallback);
        }
        return out;
    }
    // SAI-156: the routed operation names its reviewed
    // recipe door when one exists, binding the lens search
    // to the fixed invocation the descriptor describes.
    if let Some(recipe) = recipe_for_operation(op.name) {
        out["recipe_id"] = json!(recipe.id);
    } else if lens.name == "biped" && has_word(&terms, EVADE_LINK_WORDS) {
        // SAI-191: an evade/fall brief under the biped lens
        // names its reviewed recipe door even though the
        // lens operation stays the generic rehearsal one.
        if let Some(recipe) = lookup_recipe("evade-and-fall") {
            out["recipe_id"] = json!(recipe.id);
        }
    }
    out["available"] = json!(available);
    out["callable"] = json!(available);
    if let Some(reason) = reason {
        out["unavailable_reason"] = json!(reason);
    }
    if !missing.is_empty() {
        out["missing_capabilities"] = json!(missing);
        out["missing_capability_code"] = json!(MISSING_CAPABILITY);
    }
    // A decision is asked only for a material gap: a biped
    // brief naming neither the actor nor the action (or
    // only one of them) cannot be routed without inventing
    // the missing constraint.
    let mut decision_question: Option<String> = None;
    if lens.name == "biped" {
        let has_actor = has_word(&terms, BIPED_ACTOR_WORDS);
        let has_action = has_word(&terms, BIPED_ACTION_WORDS);
        if !has_actor || !has_action {
            let missing_piece = if !has_actor && !has_action {
                "name the actor and the action it performs"
            } else if !has_actor {
                "name the actor the biped lens should place"
            } else {
                "name the action the actor performs (walk, turn, idle, crouch, ...)"
            };
            decision_question = Some(format!(
                "Which actor, doing what action? Please {missing_piece}, and the same brief routes on without repeating this conversation."
            ));
        }
    }
    if let Some(question) = &decision_question {
        out["decision_required"] = json!(true);
        out["decision_question"] = json!(question);
        out["next_action"] = json!("ask-decision");
    } else {
        out["decision_required"] = json!(false);
    }
    let unavailable_finish = lens.name == "finish"
        && UNAVAILABLE_FINISH_PHRASES
            .iter()
            .any(|phrase| lower.contains(phrase));
    if unavailable_finish && let Some(limitation) = lens.unavailable_limitation {
        out["limitation"] = json!(limitation);
    }
    if decision_question.is_none() {
        let next_action = if !missing.is_empty() || !available {
            lens.native_fallback.unwrap_or(op.example)
        } else {
            op.example
        };
        out["next_action"] = json!(next_action);
    }
    if let Some(fallback) = lens.native_fallback
        && (unavailable_finish || !missing.is_empty() || !available)
    {
        out["native_route"] = json!(fallback);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn registry_names_and_aliases_are_unique() {
        let mut seen: HashSet<&str> = HashSet::new();
        for spec in COMMANDS {
            assert!(seen.insert(spec.name), "duplicate command {}", spec.name);
            for alias in spec.aliases {
                assert!(seen.insert(alias), "duplicate name/alias {alias}");
            }
            let mut subs: HashSet<&str> = HashSet::new();
            for sub in spec.subcommands {
                assert!(
                    subs.insert(sub.name),
                    "duplicate suboperation {} of {}",
                    sub.name,
                    spec.name
                );
                for alias in sub.aliases {
                    assert!(subs.insert(alias), "duplicate suboperation alias {alias}");
                }
            }
        }
        let mut tools: HashSet<&str> = HashSet::new();
        for tool in MCP_TOOLS {
            assert!(tools.insert(tool.name), "duplicate MCP tool {}", tool.name);
        }
    }

    #[test]
    fn canonical_command_resolves_names_and_legacy_aliases() {
        assert_eq!(canonical_command("sound"), Some("sound"));
        assert_eq!(canonical_command("sonido"), Some("sound"));
        assert_eq!(canonical_command("ciego"), Some("blind"));
        assert_eq!(canonical_command("modulos"), Some("modules"));
        assert_eq!(canonical_command("--version"), Some("version"));
        assert_eq!(canonical_command("--help"), Some("help"));
        assert_eq!(canonical_command("no_such_command"), None);
    }

    #[test]
    fn version_value_has_the_stable_shape() {
        let value = version_value();
        assert_eq!(value["schema"], "saiakera.version.v1");
        assert_eq!(value["name"], PACKAGE_NAME);
        assert_eq!(value["version"], VERSION);
        let revision = value["build_revision"]
            .as_str()
            .expect("build revision is text");
        assert!(
            revision == "unknown"
                || (revision.len() >= 7
                    && revision.len() <= 40
                    && revision.chars().all(|c| c.is_ascii_hexdigit())),
            "unexpected build revision shape: {revision}"
        );
        assert!(plain_version().starts_with(&format!("{PACKAGE_NAME} {VERSION}")));
    }

    #[test]
    fn capabilities_value_derives_from_the_registry() {
        let value = capabilities_value();
        assert_eq!(value["schema"], "saiakera.capabilities.v1");
        assert_eq!(value["version"], VERSION);
        let reported: Vec<&str> = value["commands"]
            .as_array()
            .expect("commands array")
            .iter()
            .filter_map(|c| c["name"].as_str())
            .collect();
        assert_eq!(
            reported,
            command_names(),
            "every dispatchable command exactly once, in registry order"
        );
        for (entry, spec) in value["commands"]
            .as_array()
            .unwrap()
            .iter()
            .zip(COMMANDS.iter())
        {
            assert_eq!(entry["name"], spec.name);
            assert_eq!(entry["summary"], spec.summary);
            let aliases: Vec<&str> = entry["aliases"]
                .as_array()
                .unwrap()
                .iter()
                .filter_map(|a| a.as_str())
                .collect();
            assert_eq!(aliases, spec.aliases.to_vec());
            let subs: Vec<&str> = entry["subcommands"]
                .as_array()
                .unwrap()
                .iter()
                .filter_map(|s| s["name"].as_str())
                .collect();
            let expected: Vec<&str> = spec.subcommands.iter().map(|s| s.name).collect();
            assert_eq!(subs, expected, "suboperations of {}", spec.name);
        }
        let tools: Vec<&str> = value["mcp"]["tools"]
            .as_array()
            .expect("tools array")
            .iter()
            .filter_map(|t| t["name"].as_str())
            .collect();
        assert_eq!(value["mcp"]["available"], MCP_FEATURE_ENABLED);
        if MCP_FEATURE_ENABLED {
            assert_eq!(tools, mcp_tool_names());
        } else {
            assert!(
                tools.is_empty(),
                "MCP tools are listed only with the feature on"
            );
        }
    }

    #[test]
    fn cinematic_operations_and_mcp_mirrors_agree() {
        // Every advertised cinematic MCP mirror names a real
        // tool, and no tool may claim a writing operation as a
        // mirror except the compose preview, which writes
        // nothing (its spec is read-only).
        for op in CINEMATIC_OPERATIONS {
            if let Some(tool) = op.mcp_tool {
                let spec = MCP_TOOLS
                    .iter()
                    .find(|t| t.name == tool)
                    .unwrap_or_else(|| panic!("{tool} mirrors {} but is not advertised", op.name));
                assert!(spec.read_only, "{tool} must be read-only");
                assert!(
                    spec.mirrors.contains(op.name) || spec.mirrors.contains("cinematic"),
                    "{tool} mirrors {:?}, not operation {}",
                    spec.mirrors,
                    op.name
                );
            }
        }
        // Every cinematic MCP tool is claimed by exactly one
        // operation: no unadvertised or double-claimed mirror.
        for tool in MCP_TOOLS
            .iter()
            .filter(|t| t.name.starts_with("saiakera_cinematic_"))
        {
            let claims = CINEMATIC_OPERATIONS
                .iter()
                .filter(|op| op.mcp_tool == Some(tool.name))
                .count();
            assert_eq!(claims, 1, "{} claimed {claims} times", tool.name);
            assert!(tool.read_only, "{} must be read-only", tool.name);
        }
        assert!(
            MCP_TOOLS.iter().all(|t| t.read_only),
            "every advertised MCP tool is read-only"
        );
        // The pre-existing eight tools keep their order prefix.
        let names = mcp_tool_names();
        assert_eq!(
            &names[..8],
            [
                "saiakera_discover",
                "saiakera_diagnose",
                "saiakera_film_report",
                "saiakera_repair",
                "saiakera_check_film",
                "saiakera_list_takes",
                "saiakera_open_take",
                "saiakera_read_frame",
            ]
        );
        // capabilities reports the same operations and limits.
        let value = capabilities_value();
        let reported: Vec<&str> = value["cinematic"]["operations"]
            .as_array()
            .expect("operations array")
            .iter()
            .filter_map(|o| o["name"].as_str())
            .collect();
        let expected: Vec<&str> = CINEMATIC_OPERATIONS.iter().map(|o| o.name).collect();
        assert_eq!(reported, expected);
        assert_eq!(value["limits"], limits_value());
    }

    #[test]
    fn limits_and_schemas_come_from_the_enforcing_constants() {
        let limits = limits_value();
        assert_eq!(limits["max_input_bytes"], MAX_INPUT_BYTES);
        assert_eq!(limits["max_document_bytes"], MAX_INPUT_BYTES);
        assert_eq!(limits["max_message_bytes"], MAX_MESSAGE_BYTES);
        assert_eq!(
            limits["operation_budget_frames"],
            crate::operation::DEFAULT_OPERATION_BUDGET
        );
        assert_eq!(
            limits["cinematic_document_bytes"],
            crate::cinematic_composition::MAX_DOCUMENT_BYTES
        );
        assert_eq!(
            limits["context_default_max_nodes"],
            crate::cinematic_context::DEFAULT_MAX_NODES
        );
        assert_eq!(
            limits["proposal_max_bytes"],
            crate::creative_proposal::MAX_PROPOSAL_BYTES
        );
        assert_eq!(
            limits["articulation_max_bones"],
            crate::motion::rig::MAX_BONES
        );
        assert_eq!(
            limits["articulation_max_frames_per_second"],
            crate::modules::MAX_FRAMES_PER_SECOND
        );
        assert_eq!(limits["invalid_rig_code"], crate::motion::rig::INVALID_RIG);
        // SAI-267: the published media bounds come from the
        // enforcing constants, never from a second literal.
        assert_eq!(
            limits["comfy_image_min_dimension_px"],
            crate::jobs::MEDIA_MIN_DIMENSION_PX
        );
        assert_eq!(
            limits["comfy_image_max_dimension_px"],
            crate::jobs::MEDIA_MAX_DIMENSION_PX
        );
        assert_eq!(limits["comfy_cfg_min"], crate::media_comfy::COMFY_CFG_MIN);
        assert_eq!(limits["comfy_cfg_max"], crate::media_comfy::COMFY_CFG_MAX);
        assert_eq!(
            limits["invalid_clip_code"],
            crate::motion::clip::INVALID_CLIP
        );
        assert_eq!(
            limits["stale_context_code"],
            crate::cinematic_context::STALE_CONTEXT
        );
        let schemas = schema_values();
        for key in [
            "brief",
            "film",
            "cinematic_catalog",
            "cinematic_composition",
            "cinematic_context",
            "cinematic_impact",
            "cinematic_timeline",
            "creative_proposal",
            "proposal_preview",
        ] {
            assert!(schemas.contains_key(key), "schema {key} is published");
        }
    }

    #[test]
    fn articulation_reachability_is_recorded_without_overclaiming() {
        // SAI-107: capabilities records per-surface
        // reachability for articulated authoring and names
        // what stays NOT_RUN instead of implying it. The
        // claims are pinned to the surfaces that exist:
        // SDK/CLI/render resolve the same fold; MCP fixes a
        // Brief, never an Assembly, so it stays partial.
        let value = capabilities_value();
        let articulation = &value["articulation"];
        assert_eq!(
            articulation["scene_fields"],
            serde_json::json!(["rig", "clip", "motion_track"])
        );
        assert_eq!(
            articulation["pose_sources"],
            serde_json::json!(["clip", "motion_track"])
        );
        let surfaces = &articulation["surfaces"];
        assert_eq!(surfaces["sdk"], "implemented");
        assert_eq!(surfaces["cli"], "implemented");
        assert_eq!(surfaces["render"], "implemented");
        assert_eq!(surfaces["mcp"], "partial");
        let not_run = articulation["not_run"].as_array().expect("not_run list");
        assert!(
            not_run.iter().any(|entry| entry["surface"] == "mcp"
                && entry["reason"]
                    .as_str()
                    .is_some_and(|reason| reason.contains("Brief"))),
            "MCP limit is named with its exact reason"
        );
        assert!(
            not_run.iter().any(|entry| entry["surface"] == "cli"
                && entry["reason"]
                    .as_str()
                    .is_some_and(|reason| reason.contains("rapier-backend"))),
            "rapier solver reachability is declared, not implied"
        );
        // The published scene schema carries the new fields
        // (nested definitions), so discovery and resolution
        // describe the same document.
        let schemas = schema_values();
        let text = schemas["modulos"].to_string();
        for field in ["rig", "clip", "motion_track"] {
            assert!(text.contains(field), "modulos schema names {field}");
        }
    }

    #[test]
    fn job_registry_surfaces_stay_separate_from_the_read_only_tools() {
        // SAI-159: `job` is a dispatchable CLI command with its
        // four suboperations, and its MCP tools live outside
        // MCP_TOOLS so the read-only server keeps advertising
        // read-only tools only.
        assert_eq!(canonical_command("job"), Some("job"));
        assert_eq!(canonical_command("trabajo"), Some("job"));
        let spec = lookup_command("job").expect("job is registered");
        let subs: Vec<&str> = spec.subcommands.iter().map(|s| s.name).collect();
        assert_eq!(subs, ["submit", "run", "status", "cancel"]);
        assert!(
            MCP_TOOLS.iter().all(|tool| tool.read_only),
            "the read-only surface advertises only read-only tools"
        );
        assert_eq!(
            job_mcp_tool_names(),
            [
                "saiakera_job_submit",
                "saiakera_job_status",
                "saiakera_job_cancel"
            ]
        );
        assert!(!JOB_MCP_TOOLS[0].read_only && !JOB_MCP_TOOLS[2].read_only);
        assert!(JOB_MCP_TOOLS[1].read_only);
        for name in ["job-submit", "job-status", "job-cancel"] {
            assert!(lookup_operation(name).is_some(), "{name} describes");
        }
        let schemas = schema_values();
        for key in [
            "job_intention",
            "job_ledger",
            "job_report",
            "job_artifact_handle",
            "job_receipt",
        ] {
            assert!(schemas.contains_key(key), "schema {key} is published");
        }
    }

    #[test]
    fn topic_query_orbe_is_compact_and_ranks_rehearsal_first() {
        // SAI-144 AC1/AC6: the supplied Orbe query shape returns
        // at most five names within 2048 bytes, with one example.
        let grant = DiscoveryGrant::cli();
        let value = topic_value("rehearsal actor rig", &grant);
        let text = serde_json::to_string(&value).expect("topic serializes");
        assert!(text.len() <= TOPIC_MAX_BYTES, "{} bytes > cap", text.len());
        let results = value["results"].as_array().expect("results");
        assert!(!results.is_empty());
        assert!(results.len() <= TOPIC_MAX_RESULTS);
        assert_eq!(results[0]["name"], "rehearsal");
        assert!(value["example"].as_str().is_some_and(|e| !e.is_empty()));
        assert_eq!(value["cache_key"], discovery_cache_key(&grant));
    }

    #[test]
    fn topic_query_unknown_term_hints_without_hidden_names() {
        let grant = DiscoveryGrant::cli();
        let value = topic_value("zzqxwobble", &grant);
        assert_eq!(value["results"].as_array().expect("results").len(), 0);
        assert!(value["repair_hint"].as_str().is_some());
        assert!(serde_json::to_string(&value).expect("serializes").len() <= TOPIC_MAX_BYTES);
    }

    #[test]
    fn describe_resolves_legacy_alias_to_one_canonical_operation() {
        // SAI-144 AC2: modulos (legacy) and rehearsal describe
        // the same canonical operation, with units and errors.
        let grant = DiscoveryGrant::cli();
        let canonical = describe_operation("rehearsal", &grant).expect("rehearsal describes");
        let legacy = describe_operation("modulos", &grant).expect("alias describes");
        assert_eq!(canonical["name"], "rehearsal");
        assert_eq!(legacy["name"], "rehearsal");
        assert!(
            canonical["aliases"]
                .as_array()
                .expect("aliases")
                .iter()
                .any(|a| a == "modulos")
        );
        assert!(canonical["inputs"].as_array().expect("inputs").len() >= 2);
        assert!(
            canonical["errors"]
                .as_array()
                .expect("errors")
                .iter()
                .any(|e| e == crate::motion::rig::INVALID_RIG)
        );
        assert_eq!(canonical["limits"], limits_value());
    }

    #[test]
    fn older_schema_without_rig_reports_missing_capability() {
        // SAI-144 AC3: a schema lacking rig blocks rehearsal
        // before planning and marks it uncallable.
        let old = json!({"properties": {"clip": {}}});
        assert!(!schema_has_rig(&old));
        assert!(schema_has_rig(&schema_values()["modulos"]));
        let mut grant = DiscoveryGrant::cli();
        grant.scene_fields.retain(|field| field != "rig");
        let described = describe_operation("rehearsal", &grant).expect("describes");
        assert_eq!(described["callable"], false);
        assert_eq!(described["missing_capabilities"], json!(["rig"]));
        assert_eq!(described["missing_capability_code"], MISSING_CAPABILITY);
    }

    #[test]
    fn unavailable_operations_are_never_callable_and_cache_tracks_grant() {
        // SAI-144 AC3/AC4: without the mcp feature or a fixed
        // film, mirrors are reported but not callable; any
        // grant change invalidates the cache key.
        let mut grant = DiscoveryGrant::cli();
        grant.mcp_feature = false;
        grant.features.retain(|feature| feature != "mcp");
        grant.film_fixed = false;
        let base_key = discovery_cache_key(&grant);
        let described = describe_operation("clock-range", &grant).expect("describes");
        assert_eq!(described["available"], false);
        assert_eq!(described["callable"], false);
        grant.film_fixed = true;
        assert_ne!(discovery_cache_key(&grant), base_key);
        assert!(discovery_is_stale(&base_key, &grant));
        assert!(!discovery_is_stale(&discovery_cache_key(&grant), &grant));
    }

    #[test]
    fn sai264_media_provenance_declaration_is_the_one_source() {
        // SAI-264 pilot pin: describe inputs, the MCP-door
        // schema, the guest interface and field validation
        // all read the one canonical declaration, and the
        // published field list matches the summary schema.
        let op = lookup_operation("media-provenance").expect("pilot operation");
        let names: Vec<&str> = op.inputs.iter().map(|input| input.name).collect();
        assert_eq!(names, ["ref", "expected_digest", "fields"]);
        // The operation entry carries the canonical inputs
        // field for field (const promotions may duplicate the
        // static, so compare contents, not addresses).
        assert_eq!(op.inputs.len(), MEDIA_PROVENANCE_INPUTS.len());
        for (entry, canonical) in op.inputs.iter().zip(MEDIA_PROVENANCE_INPUTS) {
            assert_eq!(
                (entry.name, entry.ty, entry.required),
                (canonical.name, canonical.ty, canonical.required)
            );
        }

        let schema = media_provenance_input_schema();
        assert_eq!(schema["required"], json!(["ref"]));
        assert_eq!(
            schema["properties"]["fields"],
            json!({"type": "array", "items": {"type": "string"}})
        );
        assert_eq!(schema["additionalProperties"], false);

        assert!(validate_media_provenance_fields(&[]).is_ok());
        assert!(validate_media_provenance_fields(&["seed".to_string()]).is_ok());
        let refused = validate_media_provenance_fields(&["nope".to_string()])
            .expect_err("unknown field refuses");
        assert!(refused.contains("nope"), "{refused}");

        let guest = media_provenance_guest_interface(false);
        assert_eq!(
            guest,
            "interface MediaProvenanceArgs { ref: string; expected_digest?: string; fields?: string[] }"
        );
        assert_eq!(
            media_provenance_guest_interface(true),
            format!("export {guest}")
        );

        // The canonical field list is exactly the published
        // summary schema's property set (independent route).
        let summary_schema = serde_json::to_value(schemars::schema_for!(
            crate::media_provenance::ProvenanceSurfaceSummary
        ))
        .expect("summary schema serializes");
        let mut published: Vec<&str> = summary_schema["properties"]
            .as_object()
            .expect("properties")
            .keys()
            .map(String::as_str)
            .collect();
        published.sort_unstable();
        let mut canonical: Vec<&str> = MEDIA_PROVENANCE_FIELDS.to_vec();
        canonical.sort_unstable();
        assert_eq!(published, canonical);
    }

    #[test]
    fn media_provenance_announces_only_when_artifact_fixed() {
        // SAI-247 AC2: without a host-fixed artifact the
        // operation describes but is never callable, topic
        // carries no digest and only `describe` as next
        // action; with one fixed, topic binds the digest
        // within budget, the card is callable, and the
        // cache key scopes the fixed digest.
        let digest = "a".repeat(64);
        let mut grant = DiscoveryGrant::cli();
        grant.provenance_fixed = false;
        grant.provenance_digest = None;
        let card = describe_operation("media-provenance", &grant).expect("describes");
        assert_eq!(card["name"], "media-provenance");
        assert_eq!(card["available"], false);
        assert_eq!(card["callable"], false);
        assert!(
            card["unavailable_reason"]
                .as_str()
                .is_some_and(|reason| reason.contains("--provenance")),
            "{card}"
        );
        assert!(card["errors"].as_array().is_some_and(|errors| {
            errors.iter().any(|e| e == "provenance_foreign_reference")
                && errors.iter().any(|e| e == "provenance_stale_reference")
                && errors.iter().any(|e| e == "provenance_unavailable")
        }));
        let topic = topic_value("media provenance artifact digest", &grant);
        let text = serde_json::to_string(&topic).expect("serializes");
        assert!(text.len() <= TOPIC_MAX_BYTES, "topic over budget: {}", text.len());
        let entry = topic["results"]
            .as_array()
            .expect("results")
            .iter()
            .find(|entry| entry["name"] == "media-provenance")
            .expect("provenance entry");
        assert_eq!(entry["available"], false);
        assert_eq!(entry["next_actions"], json!(["describe"]));
        assert!(entry.get("provenance_digest").is_none(), "{entry}");

        grant.provenance_fixed = true;
        grant.provenance_digest = Some(digest.clone());
        let key_with = discovery_cache_key(&grant);
        let card = describe_operation("provenance", &grant).expect("alias describes");
        assert_eq!(card["name"], "media-provenance");
        assert_eq!(card["available"], true);
        assert_eq!(card["callable"], true);
        let topic = topic_value("media provenance artifact digest", &grant);
        let text = serde_json::to_string(&topic).expect("serializes");
        assert!(text.len() <= TOPIC_MAX_BYTES, "topic over budget: {}", text.len());
        let entry = topic["results"]
            .as_array()
            .expect("results")
            .iter()
            .find(|entry| entry["name"] == "media-provenance")
            .expect("provenance entry");
        assert_eq!(entry["available"], true);
        assert_eq!(entry["provenance_digest"], json!(digest));
        assert_eq!(entry["next_actions"], json!(["describe", "call"]));
        // Replacing the fixed artifact stales the cache key.
        grant.provenance_digest = Some("b".repeat(64));
        assert_ne!(discovery_cache_key(&grant), key_with);
        assert!(discovery_is_stale(&key_with, &grant));
    }

    /// SAI-255: a session that fixed several candidates
    /// publishes every digest in its topic entry (bounded
    /// by the topic byte budget) and scopes its cache key
    /// to the whole set; without fixed candidates no
    /// digest travels and the operation stays unavailable.
    #[test]
    fn sai255_discovery_lists_fixed_candidate_digests() {
        let digest_a = "a".repeat(64);
        let digest_b = "b".repeat(64);
        let mut grant = DiscoveryGrant::cli();
        grant.provenance_fixed = true;
        grant.provenance_digest = Some(digest_a.clone());
        grant.provenance_digests = vec![digest_a.clone(), digest_b.clone()];
        let key_two = discovery_cache_key(&grant);
        let topic = topic_value("media provenance artifact digest", &grant);
        let text = serde_json::to_string(&topic).expect("serializes");
        assert!(text.len() <= TOPIC_MAX_BYTES, "topic over budget: {}", text.len());
        let entry = topic["results"]
            .as_array()
            .expect("results")
            .iter()
            .find(|entry| entry["name"] == "media-provenance")
            .expect("provenance entry");
        assert_eq!(entry["available"], true);
        assert_eq!(entry["provenance_digest"], json!(digest_a));
        assert_eq!(entry["provenance_digests"], json!([digest_a, digest_b]));
        assert_eq!(entry["next_actions"], json!(["describe", "call"]));
        // Removing a candidate stales the cache key.
        grant.provenance_digests.pop();
        assert_ne!(discovery_cache_key(&grant), key_two);
        assert!(discovery_is_stale(&key_two, &grant));
        // No fixed candidates: no digest is advertised.
        grant.provenance_fixed = false;
        grant.provenance_digest = None;
        grant.provenance_digests = Vec::new();
        let topic = topic_value("media provenance artifact digest", &grant);
        let entry = topic["results"]
            .as_array()
            .expect("results")
            .iter()
            .find(|entry| entry["name"] == "media-provenance")
            .expect("provenance entry");
        assert_eq!(entry["available"], false);
        assert!(entry.get("provenance_digest").is_none(), "{entry}");
        assert!(entry.get("provenance_digests").is_none(), "{entry}");
    }

    #[test]
    fn cache_key_scopes_jobs_grant_take_and_film_revision() {
        // SAI-201 AC2: a cached projection is scoped to its
        // configuration, take, revision and grant -- flipping
        // only the jobs endpoint, one granted action, the
        // ruling take or the film revision each stale it.
        let mut grant = DiscoveryGrant::cli();
        grant.film_revision = Some("a".repeat(64));
        let base_key = discovery_cache_key(&grant);
        for mutate in [
            |g: &mut DiscoveryGrant| {
                g.jobs_enabled = false;
            },
            |g: &mut DiscoveryGrant| {
                g.job_cancel = false;
            },
            |g: &mut DiscoveryGrant| {
                g.selected_take_id = Some("take-1".to_string());
            },
            |g: &mut DiscoveryGrant| {
                g.film_revision = Some("b".repeat(64));
            },
        ] {
            let mut changed = grant.clone();
            mutate(&mut changed);
            assert_ne!(discovery_cache_key(&changed), base_key);
            assert!(discovery_is_stale(&base_key, &changed));
        }
    }

    #[test]
    fn job_operations_report_the_grant_they_would_be_denied_by() {
        // SAI-201 AC2: without the jobs endpoint every job
        // operation is unavailable with the endpoint named;
        // a status-only grant leaves status callable and
        // names the denied action for submit and cancel --
        // matching dispatch instead of claiming callable.
        let mut grant = DiscoveryGrant::cli();
        grant.mcp_feature = true;
        grant.features = vec!["mcp".to_string()];
        grant.jobs_enabled = false;
        grant.job_submit = false;
        grant.job_status = false;
        grant.job_cancel = false;
        for name in ["job-submit", "job-status", "job-cancel"] {
            let described = describe_operation(name, &grant).expect("describes");
            assert_eq!(described["callable"], false, "{name}: {described:?}");
            assert!(
                described["unavailable_reason"]
                    .as_str()
                    .is_some_and(|reason| reason.contains("--jobs")),
                "{name} names the endpoint: {described:?}"
            );
        }
        grant.jobs_enabled = true;
        grant.job_status = true;
        let status = describe_operation("job-status", &grant).expect("describes");
        assert_eq!(status["callable"], true, "{status:?}");
        for name in ["job-submit", "job-cancel"] {
            let described = describe_operation(name, &grant).expect("describes");
            assert_eq!(described["callable"], false, "{name}: {described:?}");
            assert!(
                described["unavailable_reason"]
                    .as_str()
                    .is_some_and(|reason| reason.contains("denies")),
                "{name} names the denied action: {described:?}"
            );
        }
        // The CLI grant still offers local jobs over an
        // explicit store directory, unchanged.
        let cli = describe_operation("job-submit", &DiscoveryGrant::cli()).expect("describes");
        assert_eq!(cli["callable"], true, "{cli:?}");
    }

    #[test]
    fn film_grant_publishes_revision_and_take_in_topic_and_describe() {
        // SAI-201 AC1: under a film-fixing grant the bounded
        // topic and describe answers name the effective film
        // revision and ruling take beside the build revision,
        // inside the topic byte budget; the CLI grant (no
        // session film) publishes neither field.
        let mut grant = DiscoveryGrant::cli();
        grant.film_revision = Some("c".repeat(64));
        grant.selected_take_id = Some("take-7".to_string());
        let described = describe_operation("clock-range", &grant).expect("describes");
        assert_eq!(described["film_revision"], "c".repeat(64));
        assert_eq!(described["selected_take_id"], "take-7");
        let topic = topic_value("clock range montage frames pauses indices", &grant);
        let text = serde_json::to_string(&topic).expect("serializes");
        assert!(text.len() <= TOPIC_MAX_BYTES, "{} bytes > cap", text.len());
        let clock = topic["results"]
            .as_array()
            .expect("results")
            .iter()
            .find(|entry| entry["name"] == "clock-range")
            .expect("clock-range shortlisted");
        assert_eq!(clock["film_revision"], "c".repeat(64));
        assert_eq!(clock["selected_take_id"], "take-7");
        let cli_topic = topic_value("clock range montage", &DiscoveryGrant::cli());
        assert!(
            cli_topic["results"]
                .as_array()
                .expect("results")
                .iter()
                .all(|entry| entry.get("film_revision").is_none()),
            "CLI topic names no session film: {cli_topic:?}"
        );
    }

    #[test]
    fn recipe_registry_binds_topic_describe_and_invocation() {
        // SAI-156 AC1/AC6/AC7: the fourteen baseline tools
        // keep their order prefix, the recipe door appends
        // once, and topic, describe and the operation card
        // name the same typed recipe ids over the installed
        // orrery descriptor.
        let baseline14: Vec<&str> = vec![
            "saiakera_discover",
            "saiakera_diagnose",
            "saiakera_film_report",
            "saiakera_repair",
            "saiakera_check_film",
            "saiakera_list_takes",
            "saiakera_open_take",
            "saiakera_read_frame",
            "saiakera_read_clock_range",
            "saiakera_cinematic_context",
            "saiakera_cinematic_impact",
            "saiakera_cinematic_continuity",
            "saiakera_cinematic_compose_preview",
            "saiakera_cinematic_preview_proposal",
        ];
        let names = mcp_tool_names();
        assert_eq!(
            &names[..14],
            baseline14.as_slice(),
            "baseline prefix intact"
        );
        assert_eq!(names[14], "saiakera_run_recipe");
        assert!(MCP_TOOLS.iter().all(|tool| tool.read_only));

        assert_eq!(
            recipe_ids(),
            [
                "orrery-compare",
                "orrery-review",
                "orrery-inspect",
                "evade-and-fall",
                "station-concept-sheet",
                "pose-2d-character",
                "hold-drawings",
                "orrery-animatic",
                "parallax-landscape",
                "orrery-comic-pages",
                "finish-visibility",
                "k8s-service-lesson",
                "toon-ink"
            ]
        );
        assert_eq!(
            lookup_recipe("orrery_compare").expect("alias resolves").id,
            "orrery-compare"
        );
        assert_eq!(
            recipe_for_operation("compare").expect("compare door").id,
            "orrery-compare"
        );
        assert_eq!(
            recipe_for_operation("review").expect("review door").id,
            "orrery-review"
        );

        let grant = DiscoveryGrant::cli();
        let topic = topic_value("orrery compare camera", &grant);
        let text = serde_json::to_string(&topic).expect("topic serializes");
        assert!(text.len() <= TOPIC_MAX_BYTES, "{} bytes > cap", text.len());
        let results = topic["results"].as_array().expect("results");
        assert!(
            results.iter().any(|entry| entry["name"] == "orrery-compare"
                && entry["kind"] == "recipe"
                && entry["descriptor"] == "orrery"),
            "topic names the recipe door: {results:?}"
        );
        assert!(
            results
                .iter()
                .any(|entry| entry["name"] == "compare" && entry["recipe_id"] == "orrery-compare"),
            "operation entry binds its recipe door: {results:?}"
        );

        let described = describe_operation("orrery-compare", &grant)
            .expect("recipe describes through the operation door");
        assert_eq!(described["kind"], "recipe");
        assert_eq!(described["recipe_id"], "orrery-compare");
        assert_eq!(described["operation"], "compare");
        assert_eq!(described["descriptor"], "orrery");
        assert!(described["inputs"].as_array().expect("inputs").len() >= 2);
        let operation = describe_operation("compare", &grant).expect("compare describes");
        assert_eq!(operation["recipe_id"], "orrery-compare");
        let routed = route_value("orbit camera alternatives", &grant);
        assert_eq!(routed["recipe_id"], "orrery-compare");

        let unknown = describe_recipe("orrery-bogus", &grant).unwrap_err();
        assert_eq!(unknown.code, UNKNOWN_RECIPE);
        let limits = limits_value();
        assert_eq!(
            limits["recipe_compare_compact_max_bytes"],
            RECIPE_COMPARE_COMPACT_MAX_BYTES
        );
        assert_eq!(
            limits["recipe_evade_compact_max_bytes"],
            RECIPE_EVADE_COMPACT_MAX_BYTES
        );
        assert_eq!(
            limits["recipe_concept_compact_max_bytes"],
            RECIPE_CONCEPT_COMPACT_MAX_BYTES
        );
        assert_eq!(
            limits["recipe_finish_compact_max_bytes"],
            RECIPE_FINISH_COMPACT_MAX_BYTES
        );
        assert_eq!(
            limits["finish_max_samples"],
            crate::finish_publication::MAX_FINISH_SAMPLES
        );
        assert_eq!(
            limits["recipe_lesson_compact_max_bytes"],
            RECIPE_LESSON_COMPACT_MAX_BYTES
        );
        assert_eq!(
            limits["recipe_toon_compact_max_bytes"],
            RECIPE_TOON_COMPACT_MAX_BYTES
        );
        assert_eq!(limits["unknown_recipe_code"], UNKNOWN_RECIPE);
        let capabilities = capabilities_value();
        let recipes = capabilities["mcp"]["recipes"]
            .as_array()
            .expect("recipes published");
        assert_eq!(recipes.len(), RECIPES.len());
        assert_eq!(recipes[0]["id"], "orrery-compare");
    }

    /// SAI-191 AC1/AC2 (discovery side): the evade-and-fall
    /// descriptor id resolves through topic, targeted
    /// describe and the biped lens route, with its own
    /// rooftop scope, while the orrery entries keep their
    /// SAI-156 scope and the generic walk route names no
    /// evade door.
    #[test]
    fn evade_fall_recipe_binds_topic_describe_and_biped_route() {
        let recipe = lookup_recipe("evade-and-fall").expect("descriptor id resolves");
        assert_eq!(recipe.id, crate::motion::evade_fall::RECIPE_ID);
        assert_eq!(recipe.descriptor, "rooftop");
        assert_eq!(
            lookup_recipe("biped-evade-fall")
                .expect("alias resolves")
                .id,
            "evade-and-fall"
        );
        assert_eq!(
            recipe_for_operation("evade-and-fall")
                .expect("evade door")
                .id,
            "evade-and-fall"
        );

        let grant = DiscoveryGrant::cli();
        let topic = topic_value("evade fall rooftop lur", &grant);
        let text = serde_json::to_string(&topic).expect("topic serializes");
        assert!(text.len() <= TOPIC_MAX_BYTES, "{} bytes > cap", text.len());
        let results = topic["results"].as_array().expect("results");
        assert!(
            results.iter().any(|entry| entry["name"] == "evade-and-fall"
                && entry["kind"] == "recipe"
                && entry["descriptor"] == "rooftop"
                && entry["scope"]
                    == "installed evade-and-fall descriptor (brief intent or explicit typed parameters as data)"),
            "topic names the evade door with its own scope: {results:?}"
        );

        let described = describe_operation("evade-and-fall", &grant)
            .expect("recipe describes through the operation door");
        assert_eq!(described["kind"], "recipe");
        assert_eq!(described["recipe_id"], "evade-and-fall");
        assert_eq!(described["operation"], "evade-and-fall");
        assert_eq!(described["descriptor"], "rooftop");
        assert!(
            described["errors"]
                .as_array()
                .expect("errors")
                .iter()
                .any(|code| code == "unsupported_evade_fall_term"),
            "descriptor errors are published: {described:?}"
        );
        let orrery = describe_operation("orrery-compare", &grant).expect("orrery describes");
        assert_eq!(
            orrery["scope"], "installed orrery plan (intent or plan wire as data)",
            "SAI-156 scope wording is unchanged"
        );

        let routed = route_value("the actor evades and falls on the rooftop", &grant);
        assert_eq!(routed["lens"], "biped");
        assert_eq!(routed["recipe_id"], "evade-and-fall");
        let walking = route_value("the actor walks across the yard", &grant);
        assert_eq!(walking["lens"], "biped");
        assert!(
            walking.get("recipe_id").is_none(),
            "a generic walk brief names no evade door: {walking:?}"
        );
    }

    /// SAI-181 (discovery side): the station concept-sheet
    /// descriptor id resolves through topic and targeted
    /// describe with its own station scope, the orrery and
    /// rooftop scopes keep their wording, and the published
    /// concept compact cap is the enforced constant.
    #[test]
    fn concept_sheet_recipe_binds_topic_describe_and_station_scope() {
        let recipe = lookup_recipe("station-concept-sheet").expect("descriptor id resolves");
        assert_eq!(recipe.id, crate::concept_sheet::RECIPE_ID);
        assert_eq!(recipe.descriptor, "station");
        assert_eq!(
            lookup_recipe("concept-sheet").expect("alias resolves").id,
            "station-concept-sheet"
        );
        assert_eq!(
            recipe_for_operation("concept-sheet")
                .expect("concept door")
                .id,
            "station-concept-sheet"
        );

        let grant = DiscoveryGrant::cli();
        let topic = topic_value("station concept palette silhouette roof", &grant);
        let text = serde_json::to_string(&topic).expect("topic serializes");
        assert!(text.len() <= TOPIC_MAX_BYTES, "{} bytes > cap", text.len());
        let results = topic["results"].as_array().expect("results");
        assert!(
            results.iter().any(|entry| entry["name"] == "station-concept-sheet"
                && entry["kind"] == "recipe"
                && entry["descriptor"] == "station"
                && entry["scope"]
                    == "installed station concept-sheet descriptor (three palettes against two roof silhouettes as typed arguments)"),
            "topic names the concept door with its own scope: {results:?}"
        );

        let described = describe_operation("station-concept-sheet", &grant)
            .expect("recipe describes through the operation door");
        assert_eq!(described["kind"], "recipe");
        assert_eq!(described["recipe_id"], "station-concept-sheet");
        assert_eq!(described["operation"], "concept-sheet");
        assert_eq!(described["descriptor"], "station");
        assert!(
            described["errors"]
                .as_array()
                .expect("errors")
                .iter()
                .any(|code| code == "variant_product_overflow"),
            "descriptor errors are published: {described:?}"
        );
        assert_eq!(
            limits_value()["recipe_concept_compact_max_bytes"],
            RECIPE_CONCEPT_COMPACT_MAX_BYTES
        );
    }

    /// SAI-183 (discovery side): the character2d
    /// descriptor id resolves through topic and targeted
    /// describe with its own scope, the station and
    /// orrery scopes keep their wording, no per-joint
    /// input is published, and the published character
    /// compact cap is the enforced constant.
    #[test]
    fn character2d_recipe_binds_topic_describe_and_scope() {
        let recipe = lookup_recipe("pose-2d-character").expect("descriptor id resolves");
        assert_eq!(recipe.id, crate::character2d::RECIPE_ID);
        assert_eq!(recipe.descriptor, "character2d");
        assert_eq!(
            lookup_recipe("character2d").expect("alias resolves").id,
            "pose-2d-character"
        );
        assert_eq!(
            recipe_for_operation("pose-character")
                .expect("pose door")
                .id,
            "pose-2d-character"
        );
        assert!(
            recipe
                .inputs
                .iter()
                .all(|input| !input.name.to_lowercase().contains("joint")),
            "no per-joint input is published: {:?}",
            recipe.inputs.iter().map(|i| i.name).collect::<Vec<_>>()
        );

        let grant = DiscoveryGrant::cli();
        let topic = topic_value("2d character pose expression hand anchor", &grant);
        let text = serde_json::to_string(&topic).expect("topic serializes");
        assert!(text.len() <= TOPIC_MAX_BYTES, "{} bytes > cap", text.len());
        let results = topic["results"].as_array().expect("results");
        assert!(
            results.iter().any(|entry| entry["name"] == "pose-2d-character"
                && entry["kind"] == "recipe"
                && entry["descriptor"] == "character2d"
                && entry["scope"]
                    == "installed character2d descriptor (layered biped pose, semantic hand anchors and expressions as typed arguments)"),
            "topic names the character door with its own scope: {results:?}"
        );

        let described = describe_operation("pose-2d-character", &grant)
            .expect("recipe describes through the operation door");
        assert_eq!(described["kind"], "recipe");
        assert_eq!(described["recipe_id"], "pose-2d-character");
        assert_eq!(described["operation"], "pose-character");
        assert_eq!(described["descriptor"], "character2d");
        assert!(
            described["errors"]
                .as_array()
                .expect("errors")
                .iter()
                .any(|code| code == "unsupported_viewpoint"),
            "descriptor errors are published: {described:?}"
        );
        assert_eq!(
            limits_value()["recipe_character2d_compact_max_bytes"],
            RECIPE_CHARACTER2D_COMPACT_MAX_BYTES
        );
    }

    /// SAI-184 (discovery side): the drawing-holds
    /// descriptor id resolves through topic and targeted
    /// describe with its own scope, the published
    /// compact cap is the enforced constant, and the
    /// AC3 preflight codes travel in the error list.
    #[test]
    fn drawing_holds_recipe_binds_topic_describe_and_scope() {
        let recipe = lookup_recipe("hold-drawings").expect("descriptor id resolves");
        assert_eq!(recipe.id, crate::drawing_holds::RECIPE_ID);
        assert_eq!(recipe.descriptor, "drawing-holds");
        assert_eq!(
            lookup_recipe("drawing-holds").expect("alias resolves").id,
            "hold-drawings"
        );
        assert_eq!(
            recipe_for_operation("hold-drawings")
                .expect("holds door")
                .id,
            "hold-drawings"
        );

        let grant = DiscoveryGrant::cli();
        let topic = topic_value("drawing holds twos threes exposure atlas camera", &grant);
        let text = serde_json::to_string(&topic).expect("topic serializes");
        assert!(text.len() <= TOPIC_MAX_BYTES, "{} bytes > cap", text.len());
        let results = topic["results"].as_array().expect("results");
        assert!(
            results.iter().any(|entry| entry["name"] == "hold-drawings"
                && entry["kind"] == "recipe"
                && entry["descriptor"] == "drawing-holds"
                && entry["scope"]
                    == "installed drawing-holds descriptor (twos-and-threes exposition over a bounded local atlas, independent camera track, typed frame argument)"),
            "topic names the holds door with its own scope: {results:?}"
        );

        let described = describe_operation("hold-drawings", &grant)
            .expect("recipe describes through the operation door");
        assert_eq!(described["kind"], "recipe");
        assert_eq!(described["recipe_id"], "hold-drawings");
        assert_eq!(described["operation"], "hold-drawings");
        assert_eq!(described["descriptor"], "drawing-holds");
        let errors = described["errors"].as_array().expect("errors");
        for code in [
            "missing_atlas_slice",
            "invalid_slice_dimensions",
            "invalid_exposure_duration",
            "exposure_overflow",
            "decoded_bytes_exceeded",
            "remote_reference_not_allowed",
            "frame_out_of_range",
        ] {
            assert!(
                errors.iter().any(|c| c == code),
                "preflight code {code} is published: {described:?}"
            );
        }
        assert_eq!(
            limits_value()["recipe_drawing_holds_compact_max_bytes"],
            RECIPE_DRAWING_HOLDS_COMPACT_MAX_BYTES
        );
    }

    /// SAI-185 (discovery side): the parallax
    /// descriptor id resolves through topic and
    /// targeted describe with its own scope, the
    /// published compact cap is the enforced
    /// constant, and the domain codes travel in
    /// the error list. Without the `mcp` feature
    /// the same describe reports explicit
    /// capability absence while local use stands.
    #[test]
    fn parallax_recipe_binds_topic_describe_and_scope() {
        let recipe = lookup_recipe("parallax-landscape").expect("descriptor id resolves");
        assert_eq!(recipe.id, crate::parallax::RECIPE_ID);
        assert_eq!(recipe.descriptor, "parallax");
        assert_eq!(
            lookup_recipe("parallax").expect("alias resolves").id,
            "parallax-landscape"
        );
        assert_eq!(
            recipe_for_operation("parallax-landscape")
                .expect("parallax door")
                .id,
            "parallax-landscape"
        );

        let grant = DiscoveryGrant::cli();
        let topic = topic_value("parallax landscape layers vegetation pan framing", &grant);
        let text = serde_json::to_string(&topic).expect("topic serializes");
        assert!(text.len() <= TOPIC_MAX_BYTES, "{} bytes > cap", text.len());
        let results = topic["results"].as_array().expect("results");
        assert!(
            results.iter().any(|entry| entry["name"] == "parallax-landscape"
                && entry["kind"] == "recipe"
                && entry["descriptor"] == "parallax"
                && entry["scope"]
                    == "installed parallax descriptor (four seeded layers at fixed depth factors, anchored subject, bounded framing and flat-plate cone as typed arguments)"),
            "topic names the parallax door with its own scope: {results:?}"
        );

        let described = describe_operation("parallax-landscape", &grant)
            .expect("recipe describes through the operation door");
        assert_eq!(described["kind"], "recipe");
        assert_eq!(described["recipe_id"], "parallax-landscape");
        assert_eq!(described["operation"], "parallax-landscape");
        assert_eq!(described["descriptor"], "parallax");
        let errors = described["errors"].as_array().expect("errors");
        for code in [
            "invalid_pan",
            "view_outside_cone",
            "unknown_layer",
            "frame_out_of_range",
        ] {
            assert!(
                errors.iter().any(|c| c == code),
                "parallax code {code} is published: {described:?}"
            );
        }
        assert_eq!(
            limits_value()["recipe_parallax_compact_max_bytes"],
            RECIPE_PARALLAX_COMPACT_MAX_BYTES
        );
        // Transport absence is explicit, never a
        // silent pass: without the mcp feature
        // compiled in, describe says so (SAI-185
        // DoD2) while the local Rust door stands.
        if !cfg!(feature = "mcp") {
            assert_eq!(described["available"], false);
            assert!(
                described["unavailable_reason"]
                    .as_str()
                    .unwrap_or_default()
                    .contains("mcp"),
                "explicit absence named: {described:?}"
            );
        }
    }

    /// SAI-202 AC1: the four campaign deliverables reach their
    /// named recipe on the first useful route action, in
    /// English and in equivalent Spanish paraphrases, derived
    /// from the registered descriptors -- never from a fixture
    /// string. Topic keeps the named door first.
    #[test]
    fn campaign_briefs_route_to_named_recipe_first() {
        campaign_briefs_route_inner();
    }

    #[test]
    fn isolated_route_matrix_is_one_projection() {
        // SAI-203 AC1/AC2: compiled, configured, authorized and
        // verified are four distinct rungs of one projection;
        // only verified is callable, and a route asking for
        // isolated composition selects the portable direct
        // alternative below verified — never an isolated run
        // presented from a local preview.
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|elapsed| elapsed.as_secs())
            .unwrap_or(0);
        let agent_image = format!("docker.io/library/node@sha256:{}", "a".repeat(64));
        let verification = |endpoint: &str| IsolatedVerification {
            endpoint: endpoint.to_string(),
            image_by_digest: agent_image.clone(),
            recipe_digest: "b".repeat(64),
            stance: "broker_only".to_string(),
            target_ip: "169.254.1.2".to_string(),
            port: 38117,
            policy_mode: "enforcing".to_string(),
            enforcement_mode: "dns".to_string(),
            backend_type: "docker".to_string(),
            cleanup_confirmed: true,
            verified_unix_secs: now,
        };
        let mut grant = DiscoveryGrant::cli();
        grant.isolated_compiled = false;
        grant.isolated_endpoint = None;
        grant.isolated_verification = None;
        let uncompiled = isolated_route_projection_at(&grant, now);
        assert_eq!(uncompiled["state"], "not_compiled");
        assert_eq!(uncompiled["callable"], false);

        grant.isolated_compiled = true;
        let compiled = isolated_route_projection_at(&grant, now);
        assert_eq!(compiled["state"], "compiled", "{compiled}");
        assert_eq!(compiled["configured"], false);

        grant.isolated_endpoint = Some("http://127.0.0.1:18099".to_string());
        grant.cinematic_pair_fixed = false;
        let configured = isolated_route_projection_at(&grant, now);
        assert_eq!(configured["state"], "configured", "{configured}");
        assert_eq!(configured["callable"], false);
        assert!(
            configured["alternative"]
                .as_str()
                .is_some_and(|text| text.contains("portable direct"))
        );

        grant.cinematic_pair_fixed = true;
        let authorized = isolated_route_projection_at(&grant, now);
        assert_eq!(authorized["state"], "authorized", "{authorized}");
        assert_eq!(authorized["callable"], false);
        assert!(
            authorized["reason"]
                .as_str()
                .is_some_and(|text| text.contains("NOT_RUN"))
        );

        // Route with the same brief at authorized: direct path,
        // limitation named, projection embedded, no isolated run.
        let brief = "a new rule for the camera orbit";
        let routed = route_value(brief, &grant);
        assert_eq!(routed["path"], "direct", "{routed}");
        assert_eq!(routed["isolated_route"]["state"], "authorized");
        assert_eq!(routed["isolated_route"]["callable"], false);
        assert!(
            routed["composition_limitation"]
                .as_str()
                .is_some_and(|text| text.contains("not callable at state authorized"))
        );

        // Verified: the same brief now routes isolated.
        grant.isolated_verification = Some(verification("http://127.0.0.1:18099"));
        let verified = isolated_route_projection_at(&grant, now);
        assert_eq!(verified["state"], "verified", "{verified}");
        assert_eq!(verified["callable"], true);
        let routed_verified = route_value(brief, &grant);
        assert_eq!(routed_verified["path"], "isolated-composition");
        assert_eq!(routed_verified["isolated_route"], verified);
        // Describe carries the identical projection object.
        let described = describe_operation("compare", &grant).expect("compare describes");
        assert_eq!(described["isolated_route"], verified);

        // Negatives: stale, substring enforcement, bad port,
        // unpinned image and a foreign endpoint all deny back
        // to authorized with the reason named.
        let mut stale = verification("http://127.0.0.1:18099");
        stale.verified_unix_secs = now - ISOLATED_VERIFICATION_TTL_SECS - 1;
        grant.isolated_verification = Some(stale);
        let denied = isolated_route_projection_at(&grant, now);
        assert_eq!(denied["state"], "authorized", "{denied}");
        assert_eq!(denied["callable"], false);
        assert!(
            denied["reason"]
                .as_str()
                .is_some_and(|text| text.contains("stale"))
        );

        let mut fake = verification("http://127.0.0.1:18099");
        fake.enforcement_mode = "foonft".to_string();
        grant.isolated_verification = Some(fake);
        let denied = isolated_route_projection_at(&grant, now);
        assert_eq!(denied["state"], "authorized", "{denied}");
        assert!(
            denied["reason"]
                .as_str()
                .is_some_and(|text| text.contains("not recognized"))
        );

        let mut bad_port = verification("http://127.0.0.1:18099");
        bad_port.port = 0;
        grant.isolated_verification = Some(bad_port);
        let denied = isolated_route_projection_at(&grant, now);
        assert_eq!(denied["state"], "authorized", "{denied}");
        assert!(
            denied["reason"]
                .as_str()
                .is_some_and(|text| text.contains("port"))
        );

        let mut unpinned = verification("http://127.0.0.1:18099");
        unpinned.image_by_digest = "node:latest".to_string();
        grant.isolated_verification = Some(unpinned);
        let denied = isolated_route_projection_at(&grant, now);
        assert_eq!(denied["state"], "authorized", "{denied}");

        grant.isolated_verification = Some(verification("http://127.0.0.1:9999"));
        let denied = isolated_route_projection_at(&grant, now);
        assert_eq!(denied["state"], "authorized", "{denied}");
        assert!(
            denied["reason"]
                .as_str()
                .is_some_and(|text| text.contains("endpoint"))
        );
    }

    fn campaign_briefs_route_inner() {
        let grant = DiscoveryGrant::cli();
        let cases: &[(&str, &str, &str)] = &[
            (
                "Lur evades and falls on the rooftop with a frozen hold orbit",
                "evade-and-fall",
                "rooftop",
            ),
            (
                "Lur dodges, freezes mid-air and falls on a rooftop at night",
                "evade-and-fall",
                "rooftop",
            ),
            (
                "Explain how a Kubernetes Service routes a request to a pod in a narrated lesson",
                "k8s-service-lesson",
                "k8s-service-lesson",
            ),
            (
                "Make a narrated lesson tracing one request through a Kubernetes Service to the chosen pod",
                "k8s-service-lesson",
                "k8s-service-lesson",
            ),
            (
                "Make an orrery animatic storyboard with held-panel playback ranges",
                "orrery-animatic",
                "orrery",
            ),
            (
                "Build the orrery animatic: held panels covering the film exactly once for playback",
                "orrery-animatic",
                "orrery",
            ),
            (
                "Parallax landscape with layered mountains vegetation and foreground under a slow pan",
                "parallax-landscape",
                "parallax",
            ),
            (
                "Four-layer parallax landscape: sky, mountains, vegetation, foreground, anchored subject",
                "parallax-landscape",
                "parallax",
            ),
            (
                "Esquiva y caída de Lur en la azotea con órbita en tiempo bala",
                "evade-and-fall",
                "rooftop",
            ),
            (
                "Lección narrada de Kubernetes Service: cómo llega una petición a un pod",
                "k8s-service-lesson",
                "k8s-service-lesson",
            ),
            (
                "Animática del orrery con paneles mantenidos para reproducción",
                "orrery-animatic",
                "orrery",
            ),
            (
                "Paisaje con parallax de capas: cielo, montañas, vegetación y primer plano",
                "parallax-landscape",
                "parallax",
            ),
        ];
        for (brief, recipe_id, descriptor) in cases {
            let routed = route_value(brief, &grant);
            assert_eq!(
                routed["recipe_id"], *recipe_id,
                "first action names the deliverable for {brief:?}: {routed:?}"
            );
            assert_eq!(
                routed["descriptor"], *descriptor,
                "descriptor for {brief:?}"
            );
            assert_eq!(
                routed["decision_required"], false,
                "no question for {brief:?}"
            );
            let text = serde_json::to_string(&routed).expect("route serializes");
            assert!(
                text.len() <= TOPIC_MAX_BYTES,
                "route for {brief:?} is {} bytes, over the topic budget",
                text.len()
            );
            let topic = topic_value(brief, &grant);
            let results = topic["results"].as_array().expect("topic results");
            assert_eq!(
                results
                    .first()
                    .and_then(|entry| entry["recipe_id"].as_str()),
                Some(*recipe_id),
                "topic keeps the named door first for {brief:?}: {results:?}"
            );
        }

        // Under an mcp grant the first action is the recipe
        // door itself; without it, the describe step is named.
        let mut mcp_grant = DiscoveryGrant::cli();
        mcp_grant.mcp_feature = true;
        mcp_grant.features = vec!["mcp".to_string()];
        let live = route_value(
            "Parallax landscape with layered mountains vegetation and foreground",
            &mcp_grant,
        );
        assert_eq!(live["callable"], true);
        assert!(
            live["next_action"]
                .as_str()
                .is_some_and(|next| next.contains("parallax-landscape")),
            "mcp route names the recipe call: {}",
            live["next_action"]
        );

        // Preserved SAI-154 doors: a legitimate comparison
        // keeps the compare operation route, and a generic
        // walk names no evade recipe.
        let compare = route_value("orbit around the orrery and show the transit", &grant);
        assert_eq!(compare["operation"], "compare");
        assert_eq!(compare["recipe_id"], "orrery-compare");
        let walking = route_value("the actor walks across the yard", &grant);
        assert_eq!(walking["operation"], "rehearsal");
        assert!(walking.get("recipe_id").is_none(), "walk: {walking:?}");
    }

    /// SAI-202 AC2: Road has no registered recipe, so both
    /// languages answer with the limitation, one bounded
    /// question and the next usable native action -- never a
    /// borrowed lens route, and discovery executes nothing.
    #[test]
    fn road_brief_gets_bounded_honest_alternative() {
        let grant = DiscoveryGrant::cli();
        for brief in [
            "Make a road scene at dusk with a car driving past",
            "A road at night in the rain with headlights",
            "Una carretera al anochecer con un coche conduciendo",
        ] {
            let routed = route_value(brief, &grant);
            assert_eq!(
                routed["decision_required"], true,
                "road {brief:?}: {routed:?}"
            );
            assert!(
                routed["limitation"]
                    .as_str()
                    .is_some_and(|text| text.contains("No road descriptor")),
                "limitation named for {brief:?}: {routed:?}"
            );
            assert!(
                routed["decision_question"]
                    .as_str()
                    .is_some_and(|text| text.contains("parallax-landscape")),
                "bounded choices for {brief:?}: {routed:?}"
            );
            assert!(
                routed["native_route"]
                    .as_str()
                    .is_some_and(|text| text.contains("saiakera cinematic")),
                "next usable action for {brief:?}: {routed:?}"
            );
            assert!(
                routed
                    .get("recipe_id")
                    .is_none_or(|recipe| recipe.is_null()),
                "no road recipe claimed for {brief:?}: {routed:?}"
            );
            let text = serde_json::to_string(&routed).expect("route serializes");
            assert!(
                text.len() <= TOPIC_MAX_BYTES,
                "road route over budget: {brief:?}"
            );
        }
    }

    // SAI-212: the bounded capability-impact view.
    const CAP_NOW: u64 = 1_800_000_000;

    fn cap_evidence(
        capability: &str,
        profile: &str,
        present: bool,
        reason: Option<&'static str>,
    ) -> CapabilityEvidence {
        let mut evidence = CapabilityEvidence::attested(
            capability,
            profile,
            present,
            reason,
            format!("fp-{capability}-{profile}"),
        );
        evidence.probed_unix_secs = CAP_NOW;
        evidence
    }

    fn cap_state(view: &Value) -> &str {
        view["state"].as_str().expect("state published")
    }

    #[test]
    fn capability_first_check_rgb_missing_leaves_ordinary_guide_ready() {
        // FIRST CHECK (SAI-212): only `libx264rgb` was
        // removed from the provider. The RGB master is
        // blocked with the stable reason; the ordinary
        // H.264 guide stays ready and is the one viable
        // next action.
        use crate::headless_encode::ENCODER_NOT_LISTED;
        let grant = DiscoveryGrant::cli();
        let evidence = vec![
            cap_evidence(CAPABILITY_LIBX264, "default", true, None),
            cap_evidence(
                CAPABILITY_LIBX264RGB,
                "rgb-master",
                false,
                Some(ENCODER_NOT_LISTED),
            ),
            cap_evidence(CAPABILITY_FFPROBE, "default", true, None),
        ];
        let ordinary = operation_capability_value("guide", None, &grant, &evidence, CAP_NOW);
        assert_eq!(cap_state(&ordinary), "ready", "{ordinary}");
        assert_eq!(ordinary["production_authorized"], json!(true));
        assert_eq!(ordinary["next_action"], json!("call guide"));
        assert_eq!(ordinary["reasons"], json!([]));
        let rgb =
            operation_capability_value("guide", Some("rgb-master"), &grant, &evidence, CAP_NOW);
        assert_eq!(cap_state(&rgb), "blocked", "{rgb}");
        assert_eq!(rgb["reasons"], json!([ENCODER_NOT_LISTED]));
        assert_eq!(rgb["production_authorized"], json!(false));
        assert_eq!(rgb["next_action"], json!("call guide"));
        // Both directions over the one registry agree.
        let impact = capability_impact_value(CAPABILITY_LIBX264RGB, &grant, &evidence, CAP_NOW);
        assert_eq!(cap_state(&impact), "blocked", "{impact}");
        let affected = impact["affected_operations"]
            .as_array()
            .expect("affected list");
        assert_eq!(affected.len(), 1, "{impact}");
        assert_eq!(affected[0]["operation"], json!("guide"));
        assert_eq!(affected[0]["profile"], json!("rgb-master"));
        assert_eq!(affected[0]["next_action"], json!("call guide"));
        let remaining = impact["remaining_operations"]
            .as_array()
            .expect("remaining list");
        assert!(
            remaining.iter().any(|entry| {
                entry["operation"] == json!("guide")
                    && entry["profile"] == json!("default")
                    && entry["state"] == json!("ready")
            }),
            "ordinary guide remains: {impact}"
        );
        assert!(
            remaining.iter().any(|entry| {
                entry["operation"] == json!("narration-correct") && entry["state"] == json!("ready")
            }),
            "edgeless correction remains: {impact}"
        );
        // No host path, no credential, no resolution detail
        // ever rides the bounded view.
        for view in [&ordinary, &rgb, &impact] {
            let text = serde_json::to_string(view).expect("view serializes");
            assert!(!text.contains("/home"), "host path leaked: {text}");
            assert!(!text.contains("resolved_path"), "path leaked: {text}");
            assert!(!text.contains("\"detail\""), "detail leaked: {text}");
        }
    }

    #[test]
    fn capability_aac_missing_blocks_voice_mix_but_not_silent_guide() {
        use crate::headless_encode::ENCODER_NOT_LISTED;
        let grant = DiscoveryGrant::cli();
        let evidence = vec![
            cap_evidence(CAPABILITY_LIBX264, "default", true, None),
            cap_evidence(CAPABILITY_AAC, "default", false, Some(ENCODER_NOT_LISTED)),
            cap_evidence(CAPABILITY_FFPROBE, "default", true, None),
        ];
        let mix = operation_capability_value("narration-mix", None, &grant, &evidence, CAP_NOW);
        assert_eq!(cap_state(&mix), "blocked", "{mix}");
        assert_eq!(mix["reasons"], json!([ENCODER_NOT_LISTED]));
        assert_eq!(mix["next_action"], json!("call guide"));
        let silent = operation_capability_value("guide", None, &grant, &evidence, CAP_NOW);
        assert_eq!(cap_state(&silent), "ready", "{silent}");
        assert_eq!(silent["next_action"], json!("call guide"));
    }

    #[test]
    fn capability_sidecar_correction_needs_no_encoders() {
        let grant = DiscoveryGrant::cli();
        for evidence in [
            Vec::new(),
            vec![
                cap_evidence(
                    CAPABILITY_LIBX264,
                    "default",
                    false,
                    Some(crate::headless_encode::PROVIDER_NOT_FOUND),
                ),
                cap_evidence(
                    CAPABILITY_AAC,
                    "default",
                    false,
                    Some(crate::headless_encode::ENCODER_NOT_LISTED),
                ),
            ],
        ] {
            let correct =
                operation_capability_value("narration-correct", None, &grant, &evidence, CAP_NOW);
            assert_eq!(cap_state(&correct), "ready", "{correct}");
            assert_eq!(correct["production_authorized"], json!(true));
            assert_eq!(correct["next_action"], json!("call narration-correct"));
            assert_eq!(correct["edges"], json!([]));
        }
    }

    #[test]
    fn capability_missing_verifier_degrades_guide_and_blocks_mix() {
        use crate::headless_encode::VERIFIER_UNAVAILABLE;
        let grant = DiscoveryGrant::cli();
        let evidence = vec![
            cap_evidence(CAPABILITY_LIBX264, "default", true, None),
            cap_evidence(CAPABILITY_AAC, "default", true, None),
            cap_evidence(
                CAPABILITY_FFPROBE,
                "default",
                false,
                Some(VERIFIER_UNAVAILABLE),
            ),
        ];
        let guide = operation_capability_value("guide", None, &grant, &evidence, CAP_NOW);
        assert_eq!(cap_state(&guide), "degraded", "{guide}");
        assert_eq!(
            guide["reasons"],
            json!([REASON_OPTIONAL_CAPABILITY_MISSING])
        );
        assert_eq!(guide["production_authorized"], json!(true));
        assert_eq!(guide["next_action"], json!("call guide"));
        let mix = operation_capability_value("narration-mix", None, &grant, &evidence, CAP_NOW);
        assert_eq!(cap_state(&mix), "blocked", "{mix}");
        assert_eq!(mix["reasons"], json!([VERIFIER_UNAVAILABLE]));
        assert_eq!(mix["production_authorized"], json!(false));
        let impact = capability_impact_value(CAPABILITY_FFPROBE, &grant, &evidence, CAP_NOW);
        assert_eq!(cap_state(&impact), "blocked", "{impact}");
        let affected = impact["affected_operations"]
            .as_array()
            .expect("affected list");
        assert_eq!(affected.len(), 2, "{impact}");
        assert_eq!(affected[0]["state"], json!("degraded"));
        assert_eq!(affected[1]["state"], json!("blocked"));
    }

    #[test]
    fn capability_unqualified_bevy_pass_keeps_portable_rehearsal() {
        let grant = DiscoveryGrant::cli();
        let unqualified = vec![
            cap_evidence(CAPABILITY_LIBX264, "default", true, None),
            cap_evidence(
                CAPABILITY_BEVY,
                "bevy-gpu-3d",
                false,
                Some("bevy_not_qualified"),
            ),
        ];
        let portable = operation_capability_value("rehearsal", None, &grant, &unqualified, CAP_NOW);
        assert_eq!(cap_state(&portable), "ready", "{portable}");
        let bevy = operation_capability_value(
            "rehearsal",
            Some("bevy-gpu-3d"),
            &grant,
            &unqualified,
            CAP_NOW,
        );
        assert_eq!(cap_state(&bevy), "degraded", "{bevy}");
        assert_eq!(bevy["reasons"], json!([REASON_ALTERNATIVE_UNAVAILABLE]));
        assert_eq!(bevy["fallback"], json!("rehearsal"));
        assert_eq!(bevy["next_action"], json!("call rehearsal"));
        let qualified = vec![
            cap_evidence(CAPABILITY_LIBX264, "default", true, None),
            cap_evidence(CAPABILITY_BEVY, "bevy-gpu-3d", true, None),
        ];
        let bevy = operation_capability_value(
            "rehearsal",
            Some("bevy-gpu-3d"),
            &grant,
            &qualified,
            CAP_NOW,
        );
        assert_eq!(cap_state(&bevy), "ready", "{bevy}");
        assert_eq!(bevy["reasons"], json!([]));
    }

    #[test]
    fn capability_unknown_and_stale_never_authorize_production() {
        let grant = DiscoveryGrant::cli();
        let bare = operation_capability_value("guide", None, &grant, &[], CAP_NOW);
        assert_eq!(cap_state(&bare), "unknown", "{bare}");
        assert_eq!(
            bare["reasons"],
            json!([
                REASON_EVIDENCE_UNAVAILABLE,
                REASON_OPTIONAL_CAPABILITY_MISSING
            ])
        );
        assert_eq!(bare["production_authorized"], json!(false));
        assert_eq!(bare["next_action"], json!("probe ffmpeg.libx264"));
        let mut stale = cap_evidence(CAPABILITY_LIBX264, "default", true, None);
        stale.probed_unix_secs = CAP_NOW - CAPABILITY_EVIDENCE_TTL_SECS - 1;
        let view = operation_capability_value("guide", None, &grant, &[stale], CAP_NOW);
        assert_eq!(cap_state(&view), "unknown", "{view}");
        assert!(
            view["reasons"]
                .as_array()
                .expect("reasons")
                .contains(&json!(REASON_EVIDENCE_STALE)),
            "stale reason named: {view}"
        );
        assert_eq!(view["production_authorized"], json!(false));
        let inconclusive = operation_capability_value(
            "guide",
            None,
            &grant,
            &[CapabilityEvidence::absent(
                CAPABILITY_LIBX264,
                "default",
                "fp-absent".to_string(),
            )],
            CAP_NOW,
        );
        assert_eq!(cap_state(&inconclusive), "unknown", "{inconclusive}");
        assert_eq!(inconclusive["production_authorized"], json!(false));
    }

    #[test]
    fn capability_view_grant_filters_the_next_action() {
        let mut grant = DiscoveryGrant::cli();
        grant.scene_fields.retain(|field| field != "rig");
        let evidence = vec![cap_evidence(CAPABILITY_LIBX264, "default", true, None)];
        let view = operation_capability_value("rehearsal", None, &grant, &evidence, CAP_NOW);
        assert_eq!(cap_state(&view), "ready", "{view}");
        assert_eq!(view["grant_available"], json!(false));
        assert_eq!(view["callable"], json!(false));
        assert_eq!(view["production_authorized"], json!(false));
        assert_eq!(view["next_action"], json!("describe rehearsal"));
    }

    #[test]
    fn capability_describe_block_matches_the_builder() {
        // SAI-212 AC3 (library identity): the block every
        // describe answer carries is exactly the builder's
        // answer without evidence — same operation, reasons
        // and grant-filtered next step on every surface that
        // reads describe.
        let grant = DiscoveryGrant::cli();
        let described = describe_operation("rehearsal", &grant).expect("rehearsal describes");
        let block = &described["capability_impact"];
        let built = operation_capability_value("rehearsal", None, &grant, &[], CAP_NOW);
        assert_eq!(block["operation"], built["operation"]);
        assert_eq!(block["state"], built["state"]);
        assert_eq!(block["reasons"], built["reasons"]);
        assert_eq!(block["next_action"], built["next_action"]);
        assert_eq!(block["cache_key"], built["cache_key"]);
        assert_eq!(cap_state(block), "unknown");
        assert_eq!(block["next_action"], json!("probe ffmpeg.libx264"));
        let unknown = operation_capability_value("no-such-operation", None, &grant, &[], CAP_NOW);
        assert_eq!(cap_state(&unknown), "unknown");
        assert_eq!(unknown["next_action"], json!("describe no-such-operation"));
    }

    #[test]
    fn lesson_doctor_reports_build_before_font_and_encoder() {
        // SAI-213 AC1 (FIRST CHECK): build support is
        // identified before the font and encoder are checked.
        // A baseline build with no usable font and no encoder
        // still names the build first, and the later legs are
        // not_checked — never passes, never guessed failures.
        let value =
            lesson_encode_doctor_value(false, LessonFontState::Missing, false);
        assert_eq!(value["operation"], LESSON_ENCODE_OPERATION);
        assert_eq!(value["overall"], "blocked");
        assert_eq!(value["ready"], json!(false));
        assert_eq!(value["first_failure"], LESSON_BUILD_CHECK);
        let checks = value["checks"].as_array().expect("checks");
        assert_eq!(checks.len(), 3);
        assert_eq!(checks[0]["code"], LESSON_BUILD_CHECK);
        assert_eq!(checks[0]["status"], "fail");
        assert_eq!(checks[0]["reason"], crate::vector::DEVICE_UNAVAILABLE);
        assert!(checks[0]["remedy"].as_str().is_some_and(|r| r.contains("vector-render")));
        assert_eq!(checks[1]["code"], LESSON_FONT_CHECK);
        assert_eq!(checks[1]["status"], "not_checked");
        assert_eq!(checks[2]["code"], LESSON_ENCODER_CHECK);
        assert_eq!(checks[2]["status"], "not_checked");
        // Portable plan/cues survive a build without the feature.
        assert_eq!(value["portable"]["plan"], json!(true));
        assert_eq!(value["portable"]["cues"], json!(true));
        assert_eq!(value["next_action"], checks[0]["remedy"]);
    }

    #[test]
    fn lesson_doctor_separates_missing_and_unusable_fonts() {
        // SAI-213 AC1/AC4: on a capable build an absent font
        // and broken font bytes are separate actionable
        // failures, each with its own recovery command, and
        // the encoder leg stays unreached behind either.
        let missing =
            lesson_encode_doctor_value(true, LessonFontState::Missing, true);
        assert_eq!(missing["first_failure"], LESSON_FONT_CHECK);
        let checks = missing["checks"].as_array().expect("checks");
        assert_eq!(checks[0]["status"], "pass");
        assert_eq!(checks[1]["status"], "fail");
        assert_eq!(checks[1]["reason"], LESSON_FONT_MISSING);
        assert!(checks[1]["remedy"].as_str().is_some_and(|r| r.contains("--font=")));
        assert!(checks[1]["remedy"].as_str().is_some_and(|r| r.contains("never downloads")));
        assert_eq!(checks[2]["status"], "not_checked");
        let unusable =
            lesson_encode_doctor_value(true, LessonFontState::Unusable, true);
        let checks = unusable["checks"].as_array().expect("checks");
        assert_eq!(unusable["first_failure"], LESSON_FONT_CHECK);
        assert_eq!(checks[1]["reason"], LESSON_FONT_UNUSABLE);
        assert!(checks[1]["remedy"].as_str().is_some_and(|r| r.contains("file <font>")));
        assert_eq!(checks[2]["status"], "not_checked");
    }

    #[test]
    fn lesson_doctor_names_missing_encoder_and_ready_path() {
        // SAI-213 AC1: with build and font satisfied, a missing
        // exact encoder is the named failure; all three legs
        // present reads ready with no next action.
        let no_encoder =
            lesson_encode_doctor_value(true, LessonFontState::Usable, false);
        assert_eq!(no_encoder["overall"], "blocked");
        assert_eq!(no_encoder["first_failure"], LESSON_ENCODER_CHECK);
        let checks = no_encoder["checks"].as_array().expect("checks");
        assert_eq!(checks[2]["reason"], crate::headless_encode::ENCODER_UNAVAILABLE);
        assert!(checks[2]["remedy"].as_str().is_some_and(|r| r.contains("libx264")));
        let ready =
            lesson_encode_doctor_value(true, LessonFontState::Usable, true);
        assert_eq!(ready["overall"], "ready");
        assert_eq!(ready["ready"], json!(true));
        assert_eq!(ready["first_failure"], Value::Null);
        assert_eq!(ready["next_action"], Value::Null);
        for check in ready["checks"].as_array().expect("checks") {
            assert_eq!(check["status"], "pass", "{check}");
        }
    }

    #[test]
    fn vector_render_compilation_is_exposed_in_shared_discovery() {
        // SAI-213 AC1: the feature is read from the actual
        // compilation in every shared surface — the constant,
        // the enabled-feature list and the limits vocabulary
        // agree by construction in either build flavour.
        assert_eq!(
            enabled_features().iter().any(|f| f == "vector-render"),
            VECTOR_RENDER_FEATURE_ENABLED
        );
        let limits = limits_value();
        assert_eq!(
            limits["vector_render_feature_enabled"],
            json!(VECTOR_RENDER_FEATURE_ENABLED)
        );
        assert_eq!(limits["lesson_encode_operation"], LESSON_ENCODE_OPERATION);
        if VECTOR_RENDER_FEATURE_ENABLED {
            assert!(DiscoveryGrant::cli().features.iter().any(|f| f == "vector-render"));
        }
    }
}
