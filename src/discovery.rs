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

/// One tool of the MCP surface (only served with `--features mcp`).
#[derive(Debug, Clone, Copy)]
pub struct McpToolSpec {
    /// Tool name as negotiated in `tools/list`.
    pub name: &'static str,
    /// Description shown to the MCP client and reported by
    /// `capabilities`.
    pub description: &'static str,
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
        summary: "Report read-only environment checks (binary, ffmpeg/ffprobe, MCP configuration, disk space) with no side effects",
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
        summary: "Report the film assembly (shots, cuts, verdict)",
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
        name: "modules",
        aliases: &["modulos"],
        summary: "Measure a modules scene and optionally render a preview (legacy: modulos)",
        subcommands: &[],
    },
    CommandSpec {
        name: "frame",
        aliases: &[],
        summary: "Query one frame of a film",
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
        name: "package",
        aliases: &[],
        summary: "Create or validate a sealed local rehearsal package",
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
        summary: "Write the HTML rehearsal sheet, or compare two report revisions with --compare",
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

/// The MCP tools, in `tools/list` order. Served only in builds with
/// the `mcp` feature; `mcp.rs` derives its names and descriptions
/// from here (the input schemas stay with the serving code).
pub const MCP_TOOLS: &[McpToolSpec] = &[
    McpToolSpec {
        name: "saiakera_discover",
        description: "Discover the project fixed by the host: scene and film, their revisions, the selected take and the saiakera schema schemas. Read-only.",
    },
    McpToolSpec {
        name: "saiakera_diagnose",
        description: "Compact diagnosis of the fixed scene (mirror of diagnose): verdict, first failure and queried frame. With end_cm and base_revision it evaluates the proposal like the CLI patch.",
    },
    McpToolSpec {
        name: "saiakera_film_report",
        description: "Report of the effectively selected assembly (mirror of film): shots, cuts and verdict with its first failure. Read-only.",
    },
    McpToolSpec {
        name: "saiakera_repair",
        description: "Proposes a camera repair for a shot (mirror of repair): returns candidates and proposed patch without writing the film.",
    },
    McpToolSpec {
        name: "saiakera_check_film",
        description: "Verifies a repair patch (mirror of check-film) via the independent route, writing nothing. The patch travels as data.",
    },
    McpToolSpec {
        name: "saiakera_list_takes",
        description: "Lists the fixed store's takes and which is selected (mirror of takes). Read-only.",
    },
    McpToolSpec {
        name: "saiakera_open_take",
        description: "Reopens a take by its identifier (mirror of open-take): rebuilds the assembly and rechecks what was saved on acceptance. Read-only.",
    },
    McpToolSpec {
        name: "saiakera_read_frame",
        description: "Reads the authorized frame as a JPEG image: in scene, the CLI still; in film, a frame of the selected assembly (original or take), requiring its current revision. Never accepts paths.",
    },
];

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

/// Stable `capabilities --json` report (`saiakera.capabilities.v1`),
/// derived entirely from [`COMMANDS`] and [`MCP_TOOLS`]. The MCP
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
            .map(|tool| json!({"name": tool.name, "description": tool.description}))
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
        "mcp": {
            "feature": "mcp",
            "available": MCP_FEATURE_ENABLED,
            "tools": tools,
        },
    })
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
}
