//! Narrow CLI adapter for the `tools` provider-lock family (SAI-223).
//!
//! This module owns only the command surface: argument parsing for the
//! three `tools` grammars (plan/adopt/sync/install, outdated/update and
//! remove/gc), the plain-text summaries, and dispatch. All provider
//! domain logic stays in the library (`saiakera::project` for plans and
//! locks, `saiakera::guide` for managed installs, updates and
//! retirement); nothing here reimplements it. The single entry point
//! for the binary is [`run_tools`]; the shared cross-family helpers
//! (`emit`, `usage_error`) remain at the binary root.

use super::{InputError, emit, project_cli_error, today_utc_yyyy_mm_dd, usage_error};
use saiakera::project;
use std::error::Error;
use std::path::PathBuf;

/// Subcommand of the `tools` provider-lock CLI (SAI-214).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ToolsSubcommand {
    Plan,
    Adopt,
    Sync,
    Install,
}

/// Parsed `tools` request (SAI-214): `plan` is read-only,
/// `adopt` pins an explicitly named pair into the project
/// lock, and `sync` validates the locked pair offline.
/// Defaults: project `.`, target `guide.mp4`.
#[derive(Debug, Clone, PartialEq, Eq)]
struct ToolsRequest {
    subcommand: ToolsSubcommand,
    project_dir: PathBuf,
    target: String,
    as_json: bool,
    ffmpeg: Option<PathBuf>,
    ffprobe: Option<PathBuf>,
    origin: Option<String>,
    artifact_digest: Option<String>,
    locked: bool,
    offline: bool,
    source: Option<String>,
    catalog: Option<PathBuf>,
    cache: Option<PathBuf>,
    maintenance_grant: bool,
    plan_only: bool,
}

/// Parses `tools plan|adopt|sync` arguments (SAI-214).
/// `--for` accepts both spellings and only the `guide.mp4`
/// target exists in this increment; any other target is an
/// incompatible-target usage error. `sync` requires both
/// `--locked` and `--offline` explicitly (it never resolves
/// another version or uses the network); `adopt` requires
/// an explicit `--ffmpeg`. Unknown/duplicate flags and
/// subcommand-foreign flags are usage errors (exit 1,
/// structured, path `tools`).
fn parse_tools_args(rest: &[String]) -> Result<ToolsRequest, Box<dyn Error>> {
    fn usage(message: String) -> Box<dyn Error> {
        usage_error(message, "tools")
    }
    const USAGE: &str = "tools plan --for guide.mp4 [--project DIR] [--json] | tools adopt --for guide.mp4 --ffmpeg PATH [--ffprobe PATH] [--project DIR] [--origin=system|user-local|managed [--artifact-digest=HEX]] | tools sync --locked --offline [--for guide.mp4] [--project DIR] [--cache DIR] | tools install --for guide.mp4 --catalog PATH [--from SOURCE] [--cache DIR] [--project DIR] [--maintenance-grant] [--plan] [--json]; try saiakera help";
    let subcommand = match rest.first().map(String::as_str) {
        Some("plan") => ToolsSubcommand::Plan,
        Some("adopt") => ToolsSubcommand::Adopt,
        Some("sync") => ToolsSubcommand::Sync,
        Some("install") => ToolsSubcommand::Install,
        _ => return Err(usage(USAGE.to_string())),
    };
    let mut request = ToolsRequest {
        subcommand,
        project_dir: PathBuf::from("."),
        target: project::GUIDE_TARGET.to_string(),
        as_json: false,
        ffmpeg: None,
        ffprobe: None,
        origin: None,
        artifact_digest: None,
        locked: false,
        offline: false,
        source: None,
        catalog: None,
        cache: None,
        maintenance_grant: false,
        plan_only: false,
    };
    let mut seen: Vec<String> = Vec::new();
    let mut index = 1;
    while index < rest.len() {
        let arg = &rest[index];
        let (flag, inline) = match arg.split_once('=') {
            Some((name, value)) if name.starts_with("--") => (name, Some(value.to_string())),
            _ => (arg.as_str(), None),
        };
        let mut take_value = |seen: &mut Vec<String>| -> Result<String, Box<dyn Error>> {
            if seen.iter().any(|item| item == flag) {
                return Err(usage(format!("tools accepts a single {flag}; {USAGE}")));
            }
            seen.push(flag.to_string());
            match inline.clone() {
                Some(value) if !value.is_empty() => Ok(value),
                Some(_) => Err(usage(format!("{flag} requires a value; {USAGE}"))),
                None => {
                    index += 1;
                    match rest.get(index) {
                        Some(value) if !value.starts_with("--") => Ok(value.clone()),
                        _ => Err(usage(format!("{flag} requires a value; {USAGE}"))),
                    }
                }
            }
        };
        match flag {
            "--json" => {
                if inline.is_some() || seen.iter().any(|item| item == flag) {
                    return Err(usage(format!("tools accepts a single --json; {USAGE}")));
                }
                seen.push(flag.to_string());
                request.as_json = true;
            }
            "--locked" => {
                if inline.is_some() || seen.iter().any(|item| item == flag) {
                    return Err(usage(format!("tools accepts a single --locked; {USAGE}")));
                }
                seen.push(flag.to_string());
                request.locked = true;
            }
            "--offline" => {
                if inline.is_some() || seen.iter().any(|item| item == flag) {
                    return Err(usage(format!("tools accepts a single --offline; {USAGE}")));
                }
                seen.push(flag.to_string());
                request.offline = true;
            }
            "--for" => {
                let value = take_value(&mut seen)?;
                if value != project::GUIDE_TARGET {
                    return Err(usage(format!(
                        "tools --for only supports {0} in this increment (incompatible target); got `{value}`; {USAGE}",
                        project::GUIDE_TARGET
                    )));
                }
                request.target = value;
            }
            "--project" => {
                request.project_dir = PathBuf::from(take_value(&mut seen)?);
            }
            "--ffmpeg" => {
                request.ffmpeg = Some(PathBuf::from(take_value(&mut seen)?));
            }
            "--ffprobe" => {
                request.ffprobe = Some(PathBuf::from(take_value(&mut seen)?));
            }
            "--origin" => {
                let value = take_value(&mut seen)?;
                if !matches!(value.as_str(), "system" | "user-local" | "managed") {
                    return Err(usage(format!(
                        "tools --origin expects system, user-local or managed; got `{value}`; {USAGE}"
                    )));
                }
                request.origin = Some(value);
            }
            "--artifact-digest" => {
                let value = take_value(&mut seen)?;
                let valid = value.len() == 64
                    && value
                        .chars()
                        .all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c));
                if !valid {
                    return Err(usage(format!(
                        "tools --artifact-digest expects 64 lowercase hex; {USAGE}"
                    )));
                }
                request.artifact_digest = Some(value);
            }
            "--from" => {
                request.source = Some(take_value(&mut seen)?);
            }
            "--catalog" => {
                request.catalog = Some(PathBuf::from(take_value(&mut seen)?));
            }
            "--cache" => {
                request.cache = Some(PathBuf::from(take_value(&mut seen)?));
            }
            "--maintenance-grant" => {
                if inline.is_some() || seen.iter().any(|item| item == flag) {
                    return Err(usage(format!(
                        "tools accepts a single --maintenance-grant; {USAGE}"
                    )));
                }
                seen.push(flag.to_string());
                request.maintenance_grant = true;
            }
            "--plan" => {
                if inline.is_some() || seen.iter().any(|item| item == flag) {
                    return Err(usage(format!("tools accepts a single --plan; {USAGE}")));
                }
                seen.push(flag.to_string());
                request.plan_only = true;
            }
            _ => return Err(usage(format!("tools does not admit {flag}; {USAGE}"))),
        }
        index += 1;
    }
    let foreign = |flag: &str| {
        usage(format!("tools {subcommand:?} does not admit {flag}; {USAGE}").to_lowercase())
    };
    match subcommand {
        ToolsSubcommand::Plan => {
            if request.locked {
                return Err(foreign("--locked"));
            }
            if request.offline {
                return Err(foreign("--offline"));
            }
            if request.ffmpeg.is_some() {
                return Err(foreign("--ffmpeg"));
            }
            if request.ffprobe.is_some() {
                return Err(foreign("--ffprobe"));
            }
            if request.origin.is_some() {
                return Err(foreign("--origin"));
            }
            if request.artifact_digest.is_some() {
                return Err(foreign("--artifact-digest"));
            }
            if request.source.is_some() {
                return Err(foreign("--from"));
            }
            if request.catalog.is_some() {
                return Err(foreign("--catalog"));
            }
            if request.cache.is_some() {
                return Err(foreign("--cache"));
            }
            if request.maintenance_grant {
                return Err(foreign("--maintenance-grant"));
            }
            if request.plan_only {
                return Err(foreign("--plan"));
            }
        }
        ToolsSubcommand::Adopt => {
            if request.locked {
                return Err(foreign("--locked"));
            }
            if request.offline {
                return Err(foreign("--offline"));
            }
            if request.source.is_some() {
                return Err(foreign("--from"));
            }
            if request.catalog.is_some() {
                return Err(foreign("--catalog"));
            }
            if request.cache.is_some() {
                return Err(foreign("--cache"));
            }
            if request.maintenance_grant {
                return Err(foreign("--maintenance-grant"));
            }
            if request.plan_only {
                return Err(foreign("--plan"));
            }
            if request.ffmpeg.is_none() {
                return Err(usage(format!(
                    "tools adopt requires --ffmpeg PATH (the pair is pinned only when named explicitly); {USAGE}"
                )));
            }
        }
        ToolsSubcommand::Sync => {
            if request.ffmpeg.is_some() {
                return Err(foreign("--ffmpeg"));
            }
            if request.ffprobe.is_some() {
                return Err(foreign("--ffprobe"));
            }
            if request.origin.is_some() {
                return Err(foreign("--origin"));
            }
            if request.artifact_digest.is_some() {
                return Err(foreign("--artifact-digest"));
            }
            if request.source.is_some() {
                return Err(foreign("--from"));
            }
            if request.catalog.is_some() {
                return Err(foreign("--catalog"));
            }
            if request.maintenance_grant {
                return Err(foreign("--maintenance-grant"));
            }
            if request.plan_only {
                return Err(foreign("--plan"));
            }
            let mut missing: Vec<&str> = Vec::new();
            if !request.locked {
                missing.push("--locked");
            }
            if !request.offline {
                missing.push("--offline");
            }
            if !missing.is_empty() {
                return Err(usage(format!(
                    "tools sync requires --locked --offline (validates the locked pair verbatim, offline, resolving nothing else); missing: {}; {USAGE}",
                    missing.join(" ")
                )));
            }
        }
        ToolsSubcommand::Install => {
            if request.locked {
                return Err(foreign("--locked"));
            }
            if request.offline {
                return Err(foreign("--offline"));
            }
            if request.ffmpeg.is_some() {
                return Err(foreign("--ffmpeg"));
            }
            if request.ffprobe.is_some() {
                return Err(foreign("--ffprobe"));
            }
            if request.origin.is_some() {
                return Err(foreign("--origin"));
            }
            if request.artifact_digest.is_some() {
                return Err(foreign("--artifact-digest"));
            }
            if !request.maintenance_grant {
                return Err(usage(format!(
                    "tools install requires --maintenance-grant (provider maintenance is explicit and runs only here; doctor, recipes and MCP guests can never trigger it); {USAGE}"
                )));
            }
            if request.catalog.is_none() {
                return Err(usage(format!(
                    "tools install requires --catalog PATH (the trusted catalog is the operator trust root and this build pins no bundle itself); {USAGE}"
                )));
            }
        }
    }
    Ok(request)
}

/// Plain summary of a `tools plan` report: the same facts
/// as the JSON, one candidate per line, no host paths.
fn print_tools_plan_plain(report: &project::ToolsPlanReport) {
    println!("tools plan --for {} (read-only, offline)", report.target);
    println!("status: {}", report.status);
    println!(
        "profile: {}/{} crf {} {}/{}",
        report.requested_profile.encoder,
        report.requested_profile.preset,
        report.requested_profile.crf,
        report.requested_profile.pixel_format,
        report.requested_profile.container
    );
    println!(
        "requirements: {} (file {})",
        report.requirements_status,
        project::TOOLS_REQUIREMENTS_FILE
    );
    println!(
        "lock: {} (file {})",
        report.lock_status,
        project::TOOLS_LOCK_FILE
    );
    println!(
        "candidates: {} seen, {} compatible, {} rejected, {} distinct pairs",
        report.counters.candidates_seen,
        report.counters.compatible,
        report.counters.rejected,
        report.counters.distinct_compatible_pairs
    );
    for candidate in &report.candidates {
        let verdict = if candidate.compatible {
            "compatible".to_string()
        } else {
            format!("rejected[{}]", candidate.reason.unwrap_or("unknown"))
        };
        let size = candidate
            .size_bytes
            .map_or_else(|| "?".to_string(), |n| n.to_string());
        let digest = candidate
            .blake3_hex
            .as_deref()
            .map(|digest| &digest[..digest.len().min(16)])
            .unwrap_or("?");
        let verifier = candidate.verifier_reason.as_deref().unwrap_or("verified");
        println!(
            "candidate {} (path entry {}, {}): {} size={} digest={} license={} origin={} ownership={} verifier={} impact={}",
            candidate.index,
            candidate.path_entry_index,
            verdict,
            candidate
                .version_line
                .as_deref()
                .unwrap_or("no version line"),
            size,
            digest,
            candidate.license,
            candidate.origin,
            candidate.ownership,
            verifier,
            candidate.impact
        );
    }
    match &report.selected_pair_digest {
        Some(pair) => println!(
            "selected: pair {} (candidate {})",
            &pair[..pair.len().min(16)],
            report
                .selected_candidate_index
                .map_or_else(|| "?".to_string(), |i| i.to_string())
        ),
        None => println!("selected: none"),
    }
    if let Some(reason) = &report.reason {
        println!("reason: {reason}");
    }
    println!("detail: {}", report.detail);
    println!("next action: {}", report.next_action);
}

/// Maps a managed-provider error onto the CLI's structured
/// shape, preserving its stable code verbatim.
fn guide_cli_error(e: saiakera::guide::GuideError) -> Box<dyn Error> {
    Box::new(InputError {
        code: e.code,
        message: e.message,
        path: Some("tools".to_string()),
    })
}

/// Plain managed install plan: what would be activated,
/// shown before activation (SAI-215 AC1).
fn print_managed_plan_plain(plan: &saiakera::guide::ManagedInstallPlan) {
    println!(
        "tools install --for {} (plan, before activation)",
        plan.target
    );
    println!("origin: {}", plan.origin);
    println!(
        "version: {} license: {} platform: {}",
        plan.version, plan.license, plan.platform
    );
    println!("size: {} bytes expanded", plan.size_bytes);
    println!(
        "bundle: {} metadata: {} expires: {}",
        &plan.bundle_digest[..plan.bundle_digest.len().min(16)],
        &plan.metadata_digest[..plan.metadata_digest.len().min(16)],
        plan.expires_on
    );
    println!(
        "affected operations: {}",
        plan.affected_operations.join("; ")
    );
    println!("recovery: {}", plan.recovery);
    println!("requests during verification: {}", plan.requests_made);
}

/// Mode of the SAI-216 `tools outdated` / `tools update
/// ffmpeg` surface.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ToolsUpdateMode {
    Outdated,
    Plan,
    Apply,
    Rollback,
}

/// Parsed SAI-216 update request. `--project` repeats (the
/// registered projects the update restructures); it
/// defaults to the current directory when never named.
#[derive(Debug, Clone, PartialEq, Eq)]
struct ToolsUpdateRequest {
    mode: ToolsUpdateMode,
    projects: Vec<PathBuf>,
    source: Option<String>,
    catalog: Option<PathBuf>,
    cache: Option<PathBuf>,
    as_json: bool,
    maintenance_grant: bool,
    plan_digest: Option<String>,
    to_digest: Option<String>,
}

/// Parses `tools outdated ...` and
/// `tools update ffmpeg (--plan|--apply --plan-digest=HEX|--rollback) ...`
/// (SAI-216). Read-only checks admit no maintenance grant;
/// apply/rollback require it (apply also the reviewed plan
/// digest). Unknown, duplicate and mode-foreign flags are
/// structured usage errors (exit 1, path `tools`).
fn parse_tools_update_args(rest: &[String]) -> Result<ToolsUpdateRequest, Box<dyn Error>> {
    fn usage(message: String) -> Box<dyn Error> {
        usage_error(message, "tools")
    }
    const USAGE: &str = "tools outdated --catalog PATH [--from SOURCE] [--cache DIR] [--project DIR]... [--json] | tools update ffmpeg --plan --catalog PATH [--from SOURCE] [--cache DIR] [--project DIR]... [--json] | tools update ffmpeg --apply --plan-digest=HEX --maintenance-grant --catalog PATH [--from SOURCE] [--cache DIR] [--project DIR]... [--json] | tools update ffmpeg --rollback [--to=HEX] --maintenance-grant [--cache DIR] [--project DIR]... [--json]; try saiakera help";
    let valid_hex64 = |value: &str| {
        value.len() == 64
            && value
                .chars()
                .all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c))
    };
    let outdated = rest.first().map(String::as_str) == Some("outdated");
    let mut index = 1usize;
    if !outdated {
        if rest.first().map(String::as_str) != Some("update") {
            return Err(usage(USAGE.to_string()));
        }
        if rest.get(1).map(String::as_str) != Some("ffmpeg") {
            return Err(usage(format!(
                "tools update expects the `ffmpeg` provider: tools update ffmpeg (--plan|--apply --plan-digest=HEX|--rollback) ...; {USAGE}"
            )));
        }
        index = 2;
    }
    let mut request = ToolsUpdateRequest {
        mode: ToolsUpdateMode::Outdated,
        projects: Vec::new(),
        source: None,
        catalog: None,
        cache: None,
        as_json: false,
        maintenance_grant: false,
        plan_digest: None,
        to_digest: None,
    };
    let (mut want_plan, mut want_apply, mut want_rollback) = (false, false, false);
    let mut seen: Vec<String> = Vec::new();
    while index < rest.len() {
        let arg = &rest[index];
        let (flag, inline) = match arg.split_once('=') {
            Some((name, value)) if name.starts_with("--") => (name, Some(value.to_string())),
            _ => (arg.as_str(), None),
        };
        let mut take_value = |seen: &mut Vec<String>| -> Result<String, Box<dyn Error>> {
            if seen.iter().any(|item| item == flag) {
                return Err(usage(format!("tools accepts a single {flag}; {USAGE}")));
            }
            seen.push(flag.to_string());
            match inline.clone() {
                Some(value) if !value.is_empty() => Ok(value),
                Some(_) => Err(usage(format!("{flag} requires a value; {USAGE}"))),
                None => {
                    index += 1;
                    match rest.get(index) {
                        Some(value) if !value.starts_with("--") => Ok(value.clone()),
                        _ => Err(usage(format!("{flag} requires a value; {USAGE}"))),
                    }
                }
            }
        };
        match flag {
            "--json" => {
                if inline.is_some() || seen.iter().any(|item| item == flag) {
                    return Err(usage(format!("tools accepts a single --json; {USAGE}")));
                }
                seen.push(flag.to_string());
                request.as_json = true;
            }
            "--project" => {
                // Repeatable: every named project is restructured.
                let value = match inline.clone() {
                    Some(value) if !value.is_empty() => value,
                    Some(_) => return Err(usage(format!("--project requires a value; {USAGE}"))),
                    None => {
                        index += 1;
                        match rest.get(index) {
                            Some(value) if !value.starts_with("--") => value.clone(),
                            _ => return Err(usage(format!("--project requires a value; {USAGE}"))),
                        }
                    }
                };
                request.projects.push(PathBuf::from(value));
            }
            "--from" => {
                request.source = Some(take_value(&mut seen)?);
            }
            "--catalog" => {
                request.catalog = Some(PathBuf::from(take_value(&mut seen)?));
            }
            "--cache" => {
                request.cache = Some(PathBuf::from(take_value(&mut seen)?));
            }
            "--maintenance-grant" => {
                if inline.is_some() || seen.iter().any(|item| item == flag) {
                    return Err(usage(format!(
                        "tools accepts a single --maintenance-grant; {USAGE}"
                    )));
                }
                seen.push(flag.to_string());
                request.maintenance_grant = true;
            }
            "--plan" => {
                if inline.is_some() || seen.iter().any(|item| item == flag) {
                    return Err(usage(format!("tools accepts a single --plan; {USAGE}")));
                }
                seen.push(flag.to_string());
                want_plan = true;
            }
            "--apply" => {
                if inline.is_some() || seen.iter().any(|item| item == flag) {
                    return Err(usage(format!("tools accepts a single --apply; {USAGE}")));
                }
                seen.push(flag.to_string());
                want_apply = true;
            }
            "--rollback" => {
                if inline.is_some() || seen.iter().any(|item| item == flag) {
                    return Err(usage(format!("tools accepts a single --rollback; {USAGE}")));
                }
                seen.push(flag.to_string());
                want_rollback = true;
            }
            "--plan-digest" => {
                let value = take_value(&mut seen)?;
                if !valid_hex64(&value) {
                    return Err(usage(format!(
                        "tools --plan-digest expects 64 lowercase hex (the digest --plan printed); {USAGE}"
                    )));
                }
                request.plan_digest = Some(value);
            }
            "--to" => {
                let value = take_value(&mut seen)?;
                if !valid_hex64(&value) {
                    return Err(usage(format!(
                        "tools --to expects 64 lowercase hex (a cached bundle digest); {USAGE}"
                    )));
                }
                request.to_digest = Some(value);
            }
            _ => return Err(usage(format!("tools does not admit {flag}; {USAGE}"))),
        }
        index += 1;
    }
    if request.projects.is_empty() {
        request.projects.push(PathBuf::from("."));
    }
    let modes = [want_plan, want_apply, want_rollback]
        .iter()
        .filter(|flag| **flag)
        .count();
    if outdated {
        if modes > 0 {
            return Err(usage(format!(
                "tools outdated is the read-only check itself and admits no --plan/--apply/--rollback; {USAGE}"
            )));
        }
        if request.maintenance_grant || request.plan_digest.is_some() || request.to_digest.is_some()
        {
            return Err(usage(format!(
                "tools outdated admits no --maintenance-grant, --plan-digest or --to (it changes nothing); {USAGE}"
            )));
        }
        request.mode = ToolsUpdateMode::Outdated;
    } else {
        if modes != 1 {
            return Err(usage(format!(
                "tools update ffmpeg requires exactly one of --plan, --apply or --rollback; {USAGE}"
            )));
        }
        request.mode = if want_plan {
            ToolsUpdateMode::Plan
        } else if want_apply {
            ToolsUpdateMode::Apply
        } else {
            ToolsUpdateMode::Rollback
        };
    }
    match request.mode {
        ToolsUpdateMode::Outdated | ToolsUpdateMode::Plan => {
            if request.maintenance_grant {
                return Err(usage(format!(
                    "tools outdated/--plan are read-only and admit no --maintenance-grant; {USAGE}"
                )));
            }
            if request.plan_digest.is_some() || request.to_digest.is_some() {
                return Err(usage(format!(
                    "tools outdated/--plan admit no --plan-digest or --to; {USAGE}"
                )));
            }
            if request.catalog.is_none() {
                return Err(usage(format!(
                    "tools outdated/--plan require --catalog PATH (the trusted catalog is the operator trust root); {USAGE}"
                )));
            }
        }
        ToolsUpdateMode::Apply => {
            if !request.maintenance_grant {
                return Err(usage(format!(
                    "tools update --apply requires --maintenance-grant (provider maintenance is explicit and runs only here); {USAGE}"
                )));
            }
            if request.plan_digest.is_none() {
                return Err(usage(format!(
                    "tools update --apply requires --plan-digest=HEX from the reviewed --plan (a stale or unreviewed candidate is refused); {USAGE}"
                )));
            }
            if request.to_digest.is_some() {
                return Err(usage(format!(
                    "tools update --apply admits no --to; {USAGE}"
                )));
            }
            if request.catalog.is_none() {
                return Err(usage(format!(
                    "tools update --apply requires --catalog PATH; {USAGE}"
                )));
            }
        }
        ToolsUpdateMode::Rollback => {
            if !request.maintenance_grant {
                return Err(usage(format!(
                    "tools update --rollback requires --maintenance-grant (provider maintenance is explicit and runs only here); {USAGE}"
                )));
            }
            if request.catalog.is_some()
                || request.source.is_some()
                || request.plan_digest.is_some()
            {
                return Err(usage(format!(
                    "tools update --rollback is offline from the cache and admits no --catalog, --from or --plan-digest; {USAGE}"
                )));
            }
        }
    }
    Ok(request)
}

/// Plain managed update plan: the AC1 facts (version,
/// source, download, trust changes, gained/lost operations
/// per affected project) plus the digest `--apply` needs.
fn print_update_plan_plain(title: &str, plan: &saiakera::guide::ManagedUpdatePlan) {
    println!(
        "{title} --for {} (read-only check, before activation)",
        plan.target
    );
    println!("status: {}", plan.status);
    match &plan.current {
        Some(current) => println!(
            "current: version {} bundle {} pair {} known={}",
            current.version,
            &current.bundle_digest[..current.bundle_digest.len().min(16)],
            &current.pair_digest[..current.pair_digest.len().min(16)],
            plan.current_known
        ),
        None => println!("current: none (no managed bundle is active)"),
    }
    println!(
        "candidate: version {} license {} platform {} expires {}",
        plan.candidate_version,
        plan.candidate_license,
        plan.candidate_platform,
        plan.candidate_expires_on
    );
    println!("source: {}", plan.candidate_origin);
    println!(
        "download: {} bytes expanded in {} request(s)",
        plan.download_bytes, plan.download_requests
    );
    println!(
        "candidate bundle: {} metadata: {}",
        &plan.candidate_bundle_digest[..plan.candidate_bundle_digest.len().min(16)],
        &plan.candidate_metadata_digest[..plan.candidate_metadata_digest.len().min(16)]
    );
    for change in &plan.trust_changes {
        println!("trust change: {change}");
    }
    println!(
        "capabilities: gained {:?} lost {:?} lost-required {:?}",
        plan.gained_capabilities, plan.lost_capabilities, plan.lost_required_capabilities
    );
    println!("operations gained: {}", plan.gained_operations.join(", "));
    println!("operations lost: {}", plan.lost_operations.join(", "));
    for project in &plan.projects {
        println!(
            "project {}: origin={} affected={} current={} lock={} gained=[{}] lost=[{}]",
            project.project,
            project.origin,
            project.affected,
            project.current_version.as_deref().unwrap_or("-"),
            project
                .lock_digest
                .as_deref()
                .map(|digest| &digest[..digest.len().min(16)])
                .unwrap_or("-"),
            project.gained_operations.join(", "),
            project.lost_operations.join(", ")
        );
    }
    println!("plan_digest: {}", plan.plan_digest);
    println!("recovery: {}", plan.recovery);
    println!(
        "counters: capability_cache_hits={} capability_probes_run={} requests_made={} new_world_samples={}",
        plan.counters.capability_cache_hits,
        plan.counters.capability_probes_run,
        plan.counters.requests_made,
        plan.counters.new_world_samples
    );
}

/// Runs the SAI-216 `tools outdated` / `tools update
/// ffmpeg` surface. Read-only checks are findings (exit 0);
/// apply/rollback failures are structured errors (exit 1)
/// preserving the library's stable codes.
fn run_tools_update(rest: &[String]) -> Result<bool, Box<dyn Error>> {
    let request = parse_tools_update_args(rest)?;
    let grant = if request.maintenance_grant {
        saiakera::jobs::MaintenanceGrant::owner("local-owner")
    } else {
        saiakera::jobs::MaintenanceGrant::read_only("guest")
    };
    let today = today_utc_yyyy_mm_dd();
    match request.mode {
        ToolsUpdateMode::Outdated | ToolsUpdateMode::Plan => {
            let update_request = saiakera::guide::ManagedUpdateRequest {
                projects: request.projects.clone(),
                target: project::GUIDE_TARGET.to_string(),
                source: request.source.clone(),
                catalog_path: request.catalog.clone().expect("parser requires --catalog"),
                cache_dir: request.cache.clone(),
                grant,
                today,
                crash_after: None,
            };
            let plan = if request.mode == ToolsUpdateMode::Outdated {
                saiakera::guide::plan_managed_outdated(&update_request)
            } else {
                saiakera::guide::plan_managed_update(&update_request)
            }
            .map_err(guide_cli_error)?;
            if request.as_json {
                emit(&plan)?;
            } else if request.mode == ToolsUpdateMode::Outdated {
                print_update_plan_plain("tools outdated", &plan);
            } else {
                print_update_plan_plain("tools update ffmpeg --plan", &plan);
            }
            Ok(true)
        }
        ToolsUpdateMode::Apply => {
            let update_request = saiakera::guide::ManagedUpdateRequest {
                projects: request.projects.clone(),
                target: project::GUIDE_TARGET.to_string(),
                source: request.source.clone(),
                catalog_path: request.catalog.clone().expect("parser requires --catalog"),
                cache_dir: request.cache.clone(),
                grant,
                today,
                crash_after: None,
            };
            let report = saiakera::guide::apply_managed_update(
                &update_request,
                request
                    .plan_digest
                    .as_deref()
                    .expect("parser requires --plan-digest"),
            )
            .map_err(guide_cli_error)?;
            if request.as_json {
                emit(&report)?;
            } else {
                println!(
                    "tools update ffmpeg --apply: {} -> {} (previous {})",
                    report
                        .plan
                        .current
                        .as_ref()
                        .map(|c| c.version.as_str())
                        .unwrap_or("-"),
                    report.plan.candidate_version,
                    report
                        .previous_bundle_digest
                        .as_deref()
                        .map(|digest| &digest[..digest.len().min(16)])
                        .unwrap_or("-")
                );
                println!(
                    "updated: pair {} receipt {} locks={}",
                    &report.pair_digest[..report.pair_digest.len().min(16)],
                    &report.receipt_digest[..report.receipt_digest.len().min(16)],
                    report.locks.len()
                );
                println!(
                    "counters: entries_verified={} bytes_verified={} requests_made={} new_world_samples={}",
                    report.counters.entries_verified,
                    report.counters.bytes_verified,
                    report.counters.requests_made,
                    report.plan.counters.new_world_samples
                );
                println!(
                    "cache: {}",
                    saiakera::guide::managed_cache_root(request.cache.as_deref()).display()
                );
            }
            Ok(true)
        }
        ToolsUpdateMode::Rollback => {
            let report = saiakera::guide::rollback_managed_update(
                &saiakera::guide::ManagedRollbackRequest {
                    projects: request.projects.clone(),
                    target: project::GUIDE_TARGET.to_string(),
                    to_bundle_digest: request.to_digest.clone(),
                    cache_dir: request.cache.clone(),
                    grant,
                    today,
                    crash_after: None,
                },
            )
            .map_err(guide_cli_error)?;
            if request.as_json {
                emit(&report)?;
            } else {
                println!(
                    "tools update ffmpeg --rollback: {} -> {}",
                    report
                        .from_bundle_digest
                        .as_deref()
                        .map(|digest| &digest[..digest.len().min(16)])
                        .unwrap_or("-"),
                    &report.to_bundle_digest[..report.to_bundle_digest.len().min(16)]
                );
                println!(
                    "rolled back: version {} pair {} receipt {} locks={} requests_made={} new_world_samples={}",
                    report.version,
                    &report.pair_digest[..report.pair_digest.len().min(16)],
                    &report.receipt_digest[..report.receipt_digest.len().min(16)],
                    report.locks.len(),
                    report.requests_made,
                    report.new_world_samples
                );
            }
            Ok(true)
        }
    }
}

/// Mode of the SAI-217 `tools remove ffmpeg` / `tools gc`
/// retirement surface.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ToolsRetireMode {
    RemovePlan,
    RemoveApply,
    GcPlan,
    GcApply,
}

/// Parsed SAI-217 retirement request. `--project` and
/// `--job-store` repeat (the registered projects and job
/// stores whose pins/leases protect versions); neither
/// defaults the projects to the current directory and no
/// job store (discovered defaults are added by the runner).
#[derive(Debug, Clone, PartialEq, Eq)]
struct ToolsRetireRequest {
    mode: ToolsRetireMode,
    projects: Vec<PathBuf>,
    job_stores: Vec<PathBuf>,
    cache: Option<PathBuf>,
    as_json: bool,
    maintenance_grant: bool,
    plan_digest: Option<String>,
    bundle_selector: Option<String>,
    version_selector: Option<String>,
}

/// Parses `tools remove ffmpeg (--plan|--apply ...)` and
/// `tools gc (--dry-run|--apply ...)` (SAI-217). Plans are
/// the default and read-only (no grant, no plan digest);
/// applies require the maintenance grant, the reviewed plan
/// digest, and (for remove) exactly one selector. Unknown,
/// duplicate and mode-foreign flags are structured usage
/// errors (exit 1, path `tools`).
fn parse_tools_retire_args(rest: &[String]) -> Result<ToolsRetireRequest, Box<dyn Error>> {
    fn usage(message: String) -> Box<dyn Error> {
        usage_error(message, "tools")
    }
    const USAGE: &str = "tools remove ffmpeg (--plan | --apply --bundle=HEX|--version=VER --plan-digest=HEX --maintenance-grant) [--cache DIR] [--project DIR]... [--job-store DIR]... [--json] | tools gc (--dry-run | --apply --plan-digest=HEX --maintenance-grant) [--cache DIR] [--project DIR]... [--job-store DIR]... [--json]; try saiakera help";
    let valid_hex64 = |value: &str| {
        value.len() == 64
            && value
                .chars()
                .all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c))
    };
    let remove = rest.first().map(String::as_str) == Some("remove");
    let mut index = 1usize;
    if remove {
        if rest.get(1).map(String::as_str) != Some("ffmpeg") {
            return Err(usage(format!(
                "tools remove expects the `ffmpeg` provider: tools remove ffmpeg (--plan|--apply ...); {USAGE}"
            )));
        }
        index = 2;
    } else if rest.first().map(String::as_str) != Some("gc") {
        return Err(usage(USAGE.to_string()));
    }
    let mut request = ToolsRetireRequest {
        mode: ToolsRetireMode::GcPlan,
        projects: Vec::new(),
        job_stores: Vec::new(),
        cache: None,
        as_json: false,
        maintenance_grant: false,
        plan_digest: None,
        bundle_selector: None,
        version_selector: None,
    };
    let (mut want_plan, mut want_apply, mut want_dry_run) = (false, false, false);
    let mut seen: Vec<String> = Vec::new();
    while index < rest.len() {
        let arg = &rest[index];
        let (flag, inline) = match arg.split_once('=') {
            Some((name, value)) if name.starts_with("--") => (name, Some(value.to_string())),
            _ => (arg.as_str(), None),
        };
        let mut take_value = |seen: &mut Vec<String>| -> Result<String, Box<dyn Error>> {
            if seen.iter().any(|item| item == flag) {
                return Err(usage(format!("tools accepts a single {flag}; {USAGE}")));
            }
            seen.push(flag.to_string());
            match inline.clone() {
                Some(value) if !value.is_empty() => Ok(value),
                Some(_) => Err(usage(format!("{flag} requires a value; {USAGE}"))),
                None => {
                    index += 1;
                    match rest.get(index) {
                        Some(value) if !value.starts_with("--") => Ok(value.clone()),
                        _ => Err(usage(format!("{flag} requires a value; {USAGE}"))),
                    }
                }
            }
        };
        match flag {
            "--json" => {
                if inline.is_some() || seen.iter().any(|item| item == flag) {
                    return Err(usage(format!("tools accepts a single --json; {USAGE}")));
                }
                seen.push(flag.to_string());
                request.as_json = true;
            }
            "--project" => {
                // Repeatable: every named project may pin.
                let value = match inline.clone() {
                    Some(value) if !value.is_empty() => value,
                    Some(_) => return Err(usage(format!("--project requires a value; {USAGE}"))),
                    None => {
                        index += 1;
                        match rest.get(index) {
                            Some(value) if !value.starts_with("--") => value.clone(),
                            _ => return Err(usage(format!("--project requires a value; {USAGE}"))),
                        }
                    }
                };
                request.projects.push(PathBuf::from(value));
            }
            "--job-store" => {
                // Repeatable: every named store may lease.
                let value = match inline.clone() {
                    Some(value) if !value.is_empty() => value,
                    Some(_) => {
                        return Err(usage(format!("--job-store requires a value; {USAGE}")));
                    }
                    None => {
                        index += 1;
                        match rest.get(index) {
                            Some(value) if !value.starts_with("--") => value.clone(),
                            _ => {
                                return Err(usage(format!(
                                    "--job-store requires a value; {USAGE}"
                                )));
                            }
                        }
                    }
                };
                request.job_stores.push(PathBuf::from(value));
            }
            "--cache" => {
                request.cache = Some(PathBuf::from(take_value(&mut seen)?));
            }
            "--maintenance-grant" => {
                if inline.is_some() || seen.iter().any(|item| item == flag) {
                    return Err(usage(format!(
                        "tools accepts a single --maintenance-grant; {USAGE}"
                    )));
                }
                seen.push(flag.to_string());
                request.maintenance_grant = true;
            }
            "--plan" => {
                if inline.is_some() || seen.iter().any(|item| item == flag) {
                    return Err(usage(format!("tools accepts a single --plan; {USAGE}")));
                }
                seen.push(flag.to_string());
                want_plan = true;
            }
            "--apply" => {
                if inline.is_some() || seen.iter().any(|item| item == flag) {
                    return Err(usage(format!("tools accepts a single --apply; {USAGE}")));
                }
                seen.push(flag.to_string());
                want_apply = true;
            }
            "--dry-run" => {
                if inline.is_some() || seen.iter().any(|item| item == flag) {
                    return Err(usage(format!("tools accepts a single --dry-run; {USAGE}")));
                }
                seen.push(flag.to_string());
                want_dry_run = true;
            }
            "--plan-digest" => {
                let value = take_value(&mut seen)?;
                if !valid_hex64(&value) {
                    return Err(usage(format!(
                        "tools --plan-digest expects 64 lowercase hex (the digest --plan/--dry-run printed); {USAGE}"
                    )));
                }
                request.plan_digest = Some(value);
            }
            "--bundle" => {
                let value = take_value(&mut seen)?;
                if !valid_hex64(&value) {
                    return Err(usage(format!(
                        "tools --bundle expects 64 lowercase hex (a cached bundle digest from the plan); {USAGE}"
                    )));
                }
                request.bundle_selector = Some(value);
            }
            "--version" => {
                let value = take_value(&mut seen)?;
                if value.is_empty() {
                    return Err(usage(format!("--version requires a value; {USAGE}")));
                }
                request.version_selector = Some(value);
            }
            _ => return Err(usage(format!("tools does not admit {flag}; {USAGE}"))),
        }
        index += 1;
    }
    if request.projects.is_empty() {
        request.projects.push(PathBuf::from("."));
    }
    let modes = [want_plan, want_apply, want_dry_run]
        .iter()
        .filter(|flag| **flag)
        .count();
    if modes > 1 {
        return Err(usage(format!(
            "tools remove/gc require exactly one of --plan, --apply or --dry-run (or none for the read-only default); {USAGE}"
        )));
    }
    if remove {
        if want_dry_run {
            return Err(usage(format!(
                "tools remove ffmpeg uses --plan for its read-only default, not --dry-run; {USAGE}"
            )));
        }
        request.mode = if want_apply {
            ToolsRetireMode::RemoveApply
        } else {
            ToolsRetireMode::RemovePlan
        };
    } else {
        if want_plan {
            return Err(usage(format!(
                "tools gc uses --dry-run for its read-only default, not --plan; {USAGE}"
            )));
        }
        request.mode = if want_apply {
            ToolsRetireMode::GcApply
        } else {
            ToolsRetireMode::GcPlan
        };
    }
    match request.mode {
        ToolsRetireMode::RemovePlan | ToolsRetireMode::GcPlan => {
            if request.maintenance_grant {
                return Err(usage(format!(
                    "tools remove --plan/gc --dry-run are read-only and admit no --maintenance-grant; {USAGE}"
                )));
            }
            if request.plan_digest.is_some() {
                return Err(usage(format!(
                    "tools remove --plan/gc --dry-run admit no --plan-digest; {USAGE}"
                )));
            }
            if !remove && (request.bundle_selector.is_some() || request.version_selector.is_some())
            {
                return Err(usage(format!(
                    "tools gc plans the whole cache and admits no --bundle/--version; {USAGE}"
                )));
            }
            if request.bundle_selector.is_some() && request.version_selector.is_some() {
                return Err(usage(format!(
                    "tools remove accepts at most one of --bundle and --version; {USAGE}"
                )));
            }
        }
        ToolsRetireMode::RemoveApply | ToolsRetireMode::GcApply => {
            if !request.maintenance_grant {
                return Err(usage(format!(
                    "tools remove/gc --apply requires --maintenance-grant (provider maintenance is explicit and runs only here); {USAGE}"
                )));
            }
            if request.plan_digest.is_none() {
                return Err(usage(format!(
                    "tools remove/gc --apply requires --plan-digest=HEX from the reviewed --plan/--dry-run (a stale or unreviewed removal is refused); {USAGE}"
                )));
            }
            if remove {
                if request.bundle_selector.is_some() == request.version_selector.is_some() {
                    return Err(usage(format!(
                        "tools remove --apply requires exactly one of --bundle=HEX or --version=VER (the selected unused version); {USAGE}"
                    )));
                }
            } else if request.bundle_selector.is_some() || request.version_selector.is_some() {
                return Err(usage(format!(
                    "tools gc --apply admits no --bundle/--version (it removes every version still removable at the recheck); {USAGE}"
                )));
            }
        }
    }
    Ok(request)
}

/// Plain managed retirement plan (SAI-217 AC1): retained
/// and removable versions with reasons, affected
/// operations, pins/leases and recoverable bytes.
fn print_retire_plan_plain(title: &str, plan: &saiakera::guide::ManagedRetirePlan) {
    println!("{title} for {} (read-only, before removal)", plan.provider);
    match &plan.active_bundle_digest {
        Some(digest) => println!(
            "active: {} rollback target: {}",
            &digest[..digest.len().min(16)],
            plan.rollback_bundle_digest
                .as_deref()
                .map(|d| &d[..d.len().min(16)])
                .unwrap_or("-")
        ),
        None => println!("active: none rollback target: -"),
    }
    for entry in &plan.versions {
        let jobs: Vec<String> = entry
            .job_refs
            .iter()
            .map(|lease| {
                if lease.stale {
                    format!("{}:stale", lease.job_id)
                } else {
                    format!("{}:{}", lease.job_id, lease.state)
                }
            })
            .collect();
        println!(
            "version {} bundle {}: {} reasons=[{}] size={} operations=[{}] projects=[{}] jobs=[{}] pair={}",
            entry.version.as_deref().unwrap_or("-"),
            &entry.bundle_digest[..entry.bundle_digest.len().min(16)],
            entry.status,
            entry.reasons.join(", "),
            entry.size_bytes,
            entry.affected_operations.join(", "),
            entry.project_labels.join(", "),
            jobs.join(", "),
            entry
                .pair_digest
                .as_deref()
                .map(|d| &d[..d.len().min(16)])
                .unwrap_or("-")
        );
    }
    println!(
        "retained: {} removable: {} expected recoverable: {} bytes",
        plan.retained_count, plan.removable_count, plan.expected_recoverable_bytes
    );
    if !plan.unreachable_projects.is_empty() {
        println!(
            "unreachable projects: {}",
            plan.unreachable_projects.join(", ")
        );
    }
    if !plan.unreachable_job_stores.is_empty() {
        println!(
            "unreachable job stores: {}",
            plan.unreachable_job_stores.join(", ")
        );
    }
    println!("plan_digest: {}", plan.plan_digest);
    println!("recovery: {}", plan.recovery);
    println!(
        "counters: versions_scanned={} projects_scanned={} job_stores_scanned={} leases_found={} capability_cache_hits={} capability_probes_run={} requests_made={} new_world_samples={}",
        plan.counters.versions_scanned,
        plan.counters.projects_scanned,
        plan.counters.job_stores_scanned,
        plan.counters.leases_found,
        plan.counters.capability_cache_hits,
        plan.counters.capability_probes_run,
        plan.counters.requests_made,
        plan.counters.new_world_samples
    );
}

/// Plain managed retirement report (SAI-217 AC3): removed
/// versions, actual bytes reclaimed and active survival.
fn print_retire_report_plain(title: &str, report: &saiakera::guide::ManagedRetireReport) {
    println!("{title} (maintenance, reviewed plan applied)");
    for removed in &report.removed {
        println!(
            "removed: version {} bundle {} reclaimed={} bytes",
            removed.version.as_deref().unwrap_or("-"),
            &removed.bundle_digest[..removed.bundle_digest.len().min(16)],
            removed.size_bytes
        );
    }
    for digest in &report.already_removed {
        println!(
            "already removed: bundle {} (safe repeat, 0 bytes)",
            &digest[..digest.len().min(16)]
        );
    }
    println!(
        "bytes reclaimed: {} (expected {}) active preserved: {} active: {} receipt: {}",
        report.bytes_reclaimed,
        report.expected_recoverable_bytes,
        report.active_preserved,
        report
            .active_bundle_digest
            .as_deref()
            .map(|d| &d[..d.len().min(16)])
            .unwrap_or("-"),
        &report.receipt_digest[..report.receipt_digest.len().min(16)]
    );
    println!(
        "counters: versions_scanned={} projects_scanned={} job_stores_scanned={} leases_found={} requests_made={} new_world_samples={}",
        report.counters.versions_scanned,
        report.counters.projects_scanned,
        report.counters.job_stores_scanned,
        report.counters.leases_found,
        report.counters.requests_made,
        report.counters.new_world_samples
    );
}

/// Runs the SAI-217 `tools remove ffmpeg` / `tools gc`
/// surface. Plans are findings (exit 0, read-only); applies
/// are structured errors on failure (exit 1) preserving the
/// library's stable codes. When no `--job-store` is named,
/// conventional `<project>/jobs.json` and
/// `<project>/jobs/jobs.json` ledgers that already exist are
/// registered read-only.
fn run_tools_retire(rest: &[String]) -> Result<bool, Box<dyn Error>> {
    let request = parse_tools_retire_args(rest)?;
    let mut job_stores = request.job_stores.clone();
    if job_stores.is_empty() {
        for project in &request.projects {
            for candidate in [
                (project.clone(), project.join("jobs.json")),
                (project.join("jobs"), project.join("jobs").join("jobs.json")),
            ] {
                if candidate.1.is_file() && !job_stores.contains(&candidate.0) {
                    job_stores.push(candidate.0);
                }
            }
        }
    }
    let grant = if request.maintenance_grant {
        saiakera::jobs::MaintenanceGrant::owner("local-owner")
    } else {
        saiakera::jobs::MaintenanceGrant::read_only("guest")
    };
    let retire_request = saiakera::guide::ManagedRetireRequest {
        projects: request.projects.clone(),
        job_stores,
        bundle_selector: request.bundle_selector.clone(),
        version_selector: request.version_selector.clone(),
        cache_dir: request.cache.clone(),
        grant,
        today: today_utc_yyyy_mm_dd(),
    };
    match request.mode {
        ToolsRetireMode::RemovePlan => {
            let plan =
                saiakera::guide::plan_managed_remove(&retire_request).map_err(guide_cli_error)?;
            if request.as_json {
                emit(&plan)?;
            } else {
                print_retire_plan_plain("tools remove ffmpeg --plan", &plan);
            }
            Ok(true)
        }
        ToolsRetireMode::GcPlan => {
            let plan =
                saiakera::guide::plan_managed_gc(&retire_request).map_err(guide_cli_error)?;
            if request.as_json {
                emit(&plan)?;
            } else {
                print_retire_plan_plain("tools gc --dry-run", &plan);
            }
            Ok(true)
        }
        ToolsRetireMode::RemoveApply => {
            let report = saiakera::guide::apply_managed_remove(
                &retire_request,
                request
                    .plan_digest
                    .as_deref()
                    .expect("parser requires --plan-digest"),
            )
            .map_err(guide_cli_error)?;
            if request.as_json {
                emit(&report)?;
            } else {
                print_retire_report_plain("tools remove ffmpeg --apply", &report);
            }
            Ok(true)
        }
        ToolsRetireMode::GcApply => {
            let report = saiakera::guide::apply_managed_gc(
                &retire_request,
                request
                    .plan_digest
                    .as_deref()
                    .expect("parser requires --plan-digest"),
            )
            .map_err(guide_cli_error)?;
            if request.as_json {
                emit(&report)?;
            } else {
                print_retire_report_plain("tools gc --apply", &report);
            }
            Ok(true)
        }
    }
}

/// Runs the `tools` provider-lock commands (SAI-214).
/// `plan` findings are data (exit 0, like `doctor`); adopt
/// and sync failures are structured errors (exit 1) with
/// the stable code and next action in the message.
pub(crate) fn run_tools(rest: &[String]) -> Result<bool, Box<dyn Error>> {
    // SAI-216: outdated/update have their own grammar
    // (repeatable --project, mode-exclusive flags).
    if matches!(
        rest.first().map(String::as_str),
        Some("outdated" | "update")
    ) {
        return run_tools_update(rest);
    }
    // SAI-217: remove/gc have their own grammar (repeatable
    // --project/--job-store, read-only plans by default).
    if matches!(rest.first().map(String::as_str), Some("remove" | "gc")) {
        return run_tools_retire(rest);
    }
    let request = parse_tools_args(rest)?;
    match request.subcommand {
        ToolsSubcommand::Plan => {
            let report = project::plan_tools(&request.project_dir, &request.target)
                .map_err(project_cli_error)?;
            if request.as_json {
                emit(&report)?;
            } else {
                print_tools_plan_plain(&report);
            }
            Ok(true)
        }
        ToolsSubcommand::Adopt => {
            let report = project::adopt_provider(&project::AdoptRequest {
                project_dir: request.project_dir.clone(),
                target: request.target.clone(),
                ffmpeg: request.ffmpeg.clone().expect("parser requires --ffmpeg"),
                ffprobe: request.ffprobe.clone(),
                origin: request.origin.clone(),
                artifact_digest: request.artifact_digest.clone(),
            })
            .map_err(project_cli_error)?;
            emit(&report)?;
            Ok(true)
        }
        ToolsSubcommand::Sync => {
            // SAI-215: a `managed` lock syncs against the
            // private cache (offline, verbatim); every other
            // lock keeps the SAI-214 PATH sync unchanged. An
            // unreadable lock falls through to that sync so
            // its error precedence is preserved.
            let managed = match project::load_provider_lock(&request.project_dir) {
                Ok(Some(lock)) => project::locked_target(&lock, &request.target)
                    .is_some_and(|locked| locked.provenance.origin == "managed"),
                _ => false,
            };
            if managed {
                let report = saiakera::guide::sync_managed_locked(
                    &request.project_dir,
                    &request.target,
                    request.cache.as_deref(),
                )
                .map_err(guide_cli_error)?;
                emit(&report)?;
            } else {
                let report = project::sync_tools_locked(&request.project_dir, &request.target)
                    .map_err(project_cli_error)?;
                emit(&report)?;
            }
            Ok(true)
        }
        ToolsSubcommand::Install => {
            // SAI-215: the only maintenance surface. The
            // parser already required the explicit grant flag
            // and a catalog; the library re-checks the grant
            // itself, so no other caller (doctor, recipe,
            // MCP, guest) can reach activation silently.
            let managed_request = saiakera::guide::ManagedInstallRequest {
                project_dir: request.project_dir.clone(),
                target: request.target.clone(),
                source: request.source.clone(),
                catalog_path: request
                    .catalog
                    .clone()
                    .expect("parser requires --catalog for install"),
                cache_dir: request.cache.clone(),
                grant: saiakera::jobs::MaintenanceGrant::owner("local-owner"),
                today: today_utc_yyyy_mm_dd(),
                space_budget_bytes: None,
                crash_after: None,
            };
            if request.plan_only {
                let plan = saiakera::guide::plan_managed_install(&managed_request)
                    .map_err(guide_cli_error)?;
                if request.as_json {
                    emit(&plan)?;
                } else {
                    print_managed_plan_plain(&plan);
                }
                return Ok(true);
            }
            if request.as_json {
                let report = saiakera::guide::install_managed_provider(&managed_request, None)
                    .map_err(guide_cli_error)?;
                emit(&report)?;
            } else {
                let report = saiakera::guide::install_managed_provider(
                    &managed_request,
                    Some(&|plan| print_managed_plan_plain(plan)),
                )
                .map_err(guide_cli_error)?;
                println!(
                    "installed: pair {} lock {} active={}",
                    &report.pair_digest[..report.pair_digest.len().min(16)],
                    &report.lock_digest[..report.lock_digest.len().min(16)],
                    report.active
                );
                println!(
                    "counters: entries_verified={} bytes_verified={} requests_made={}",
                    report.counters.entries_verified,
                    report.counters.bytes_verified,
                    report.counters.requests_made
                );
                println!(
                    "cache: {}",
                    saiakera::guide::managed_cache_root(request.cache.as_deref()).display()
                );
            }
            Ok(true)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{InputError as RootInputError, USAGE_ERROR};
    use std::path::PathBuf;
    /// SAI-214: `tools` args parse their three subcommands
    /// with both flag spellings, and every negative control
    /// (missing subcommand/ffmpeg, sync without the explicit
    /// locked+offline pair, foreign/duplicate flags, a
    /// non-guide target, a bad digest) is a structured
    /// usage error on path `tools`.
    #[test]
    fn tools_args_parse_subcommands_and_reject_foreign_forms() {
        let strings =
            |args: &[&str]| -> Vec<String> { args.iter().map(|s| s.to_string()).collect() };

        let plan = parse_tools_args(&strings(&["plan", "--for", "guide.mp4", "--json"])).unwrap();
        assert_eq!(plan.subcommand, ToolsSubcommand::Plan);
        assert_eq!(plan.target, "guide.mp4");
        assert!(plan.as_json);
        assert_eq!(plan.project_dir, PathBuf::from("."));

        let adopt = parse_tools_args(&strings(&[
            "adopt",
            "--for=guide.mp4",
            "--ffmpeg=/opt/bin/ffmpeg",
            "--origin=managed",
            &format!("--artifact-digest={}", "e".repeat(64)),
            "--project",
            "proj",
        ]))
        .unwrap();
        assert_eq!(adopt.subcommand, ToolsSubcommand::Adopt);
        assert_eq!(adopt.ffmpeg, Some(PathBuf::from("/opt/bin/ffmpeg")));
        assert_eq!(adopt.project_dir, PathBuf::from("proj"));

        let sync = parse_tools_args(&strings(&["sync", "--locked", "--offline"])).unwrap();
        assert_eq!(sync.subcommand, ToolsSubcommand::Sync);
        assert!(sync.locked && sync.offline);

        for bad in [
            vec![],
            vec!["bogus"],
            vec!["plan", "--for", "movie.mov"],
            vec!["plan", "--locked"],
            vec!["plan", "--ffmpeg", "ffmpeg"],
            vec!["plan", "--json", "--json"],
            vec!["plan", "--bogus"],
            vec!["plan", "positional"],
            vec!["adopt"],
            vec!["adopt", "--for", "guide.mp4"],
            vec!["adopt", "--ffmpeg", "ffmpeg", "--origin", "bogus"],
            vec!["adopt", "--ffmpeg", "ffmpeg", "--artifact-digest", "xyz"],
            vec!["sync"],
            vec!["sync", "--locked"],
            vec!["sync", "--offline"],
            vec!["sync", "--locked", "--offline", "--ffmpeg", "ffmpeg"],
        ] {
            let error = parse_tools_args(&strings(&bad)).unwrap_err();
            let structured = error
                .downcast_ref::<RootInputError>()
                .expect("structured usage error");
            assert_eq!(structured.code, USAGE_ERROR, "{bad:?}");
            assert_eq!(structured.path.as_deref(), Some("tools"), "{bad:?}");
        }
    }

    /// SAI-216: `tools outdated` is read-only (no grant, no
    /// apply flags); `tools update ffmpeg` requires exactly
    /// one mode, apply requires grant + plan digest, and
    /// rollback is offline (no catalog).
    #[test]
    fn sai216_tools_update_args_modes_and_guards() {
        let strings =
            |args: &[&str]| -> Vec<String> { args.iter().map(|s| s.to_string()).collect() };
        let hex = "a".repeat(64);

        let outdated = parse_tools_update_args(&strings(&[
            "outdated",
            "--catalog",
            "catalog.json",
            "--project",
            "p1",
            "--project=p2",
            "--cache",
            "cache",
            "--json",
        ]))
        .unwrap();
        assert_eq!(outdated.mode, ToolsUpdateMode::Outdated);
        assert_eq!(outdated.projects.len(), 2);
        assert!(outdated.as_json && !outdated.maintenance_grant);

        let plan = parse_tools_update_args(&strings(&[
            "update",
            "ffmpeg",
            "--plan",
            "--catalog",
            "catalog.json",
        ]))
        .unwrap();
        assert_eq!(plan.mode, ToolsUpdateMode::Plan);
        assert_eq!(plan.projects, vec![PathBuf::from(".")]);

        let apply = parse_tools_update_args(&strings(&[
            "update",
            "ffmpeg",
            "--apply",
            "--maintenance-grant",
            &format!("--plan-digest={hex}"),
            "--catalog",
            "catalog.json",
        ]))
        .unwrap();
        assert_eq!(apply.mode, ToolsUpdateMode::Apply);
        assert_eq!(apply.plan_digest.as_deref(), Some(hex.as_str()));

        let rollback = parse_tools_update_args(&strings(&[
            "update",
            "ffmpeg",
            "--rollback",
            "--maintenance-grant",
            &format!("--to={hex}"),
        ]))
        .unwrap();
        assert_eq!(rollback.mode, ToolsUpdateMode::Rollback);
        assert_eq!(rollback.to_digest.as_deref(), Some(hex.as_str()));

        for bad in [
            vec!["outdated"],
            vec!["outdated", "--catalog", "c.json", "--apply"],
            vec!["outdated", "--catalog", "c.json", "--maintenance-grant"],
            vec!["outdated", "--catalog", "c.json", "--plan-digest", &hex],
            vec!["update"],
            vec!["update", "ffprobe", "--plan", "--catalog", "c.json"],
            vec!["update", "ffmpeg"],
            vec![
                "update",
                "ffmpeg",
                "--plan",
                "--apply",
                "--catalog",
                "c.json",
            ],
            vec!["update", "ffmpeg", "--plan"],
            vec![
                "update",
                "ffmpeg",
                "--plan",
                "--catalog",
                "c.json",
                "--maintenance-grant",
            ],
            vec!["update", "ffmpeg", "--apply", "--catalog", "c.json"],
            vec![
                "update",
                "ffmpeg",
                "--apply",
                "--maintenance-grant",
                "--catalog",
                "c.json",
            ],
            vec![
                "update",
                "ffmpeg",
                "--apply",
                "--maintenance-grant",
                "--plan-digest",
                "xyz",
                "--catalog",
                "c.json",
            ],
            vec!["update", "ffmpeg", "--rollback"],
            vec![
                "update",
                "ffmpeg",
                "--rollback",
                "--maintenance-grant",
                "--catalog",
                "c.json",
            ],
            vec![
                "update",
                "ffmpeg",
                "--rollback",
                "--maintenance-grant",
                "--to",
                "xyz",
            ],
            vec![
                "update",
                "ffmpeg",
                "--plan",
                "--catalog",
                "c.json",
                "--for",
                "guide.mp4",
            ],
        ] {
            let error = parse_tools_update_args(&strings(&bad)).unwrap_err();
            let structured = error
                .downcast_ref::<RootInputError>()
                .expect("structured usage error");
            assert_eq!(structured.code, USAGE_ERROR, "{bad:?}");
            assert_eq!(structured.path.as_deref(), Some("tools"), "{bad:?}");
        }
    }

    /// SAI-217: `tools remove ffmpeg` defaults to its
    /// read-only plan and `tools gc` to its dry run; applies
    /// require the maintenance grant, the reviewed plan
    /// digest and (remove only) exactly one selector, while
    /// plans admit neither. Repeatable `--project` /
    /// `--job-store` parse in both spellings.
    #[test]
    fn sai217_tools_retire_args_modes_and_guards() {
        let strings =
            |args: &[&str]| -> Vec<String> { args.iter().map(|s| s.to_string()).collect() };
        let hex = "b".repeat(64);

        let remove_plan = parse_tools_retire_args(&strings(&[
            "remove",
            "ffmpeg",
            "--plan",
            "--bundle",
            &hex,
            "--project",
            "p1",
            "--project=p2",
            "--job-store",
            "jobs-a",
            "--job-store=jobs-b",
            "--cache",
            "cache",
            "--json",
        ]))
        .unwrap();
        assert_eq!(remove_plan.mode, ToolsRetireMode::RemovePlan);
        assert_eq!(remove_plan.projects.len(), 2);
        assert_eq!(remove_plan.job_stores.len(), 2);
        assert_eq!(remove_plan.bundle_selector.as_deref(), Some(hex.as_str()));
        assert!(remove_plan.as_json && !remove_plan.maintenance_grant);

        // No mode flag: remove defaults to plan, gc to dry run.
        let remove_default =
            parse_tools_retire_args(&strings(&["remove", "ffmpeg", "--version=9.0.2"])).unwrap();
        assert_eq!(remove_default.mode, ToolsRetireMode::RemovePlan);
        assert_eq!(remove_default.projects, vec![PathBuf::from(".")]);
        let gc_default = parse_tools_retire_args(&strings(&["gc"])).unwrap();
        assert_eq!(gc_default.mode, ToolsRetireMode::GcPlan);
        let gc_dry = parse_tools_retire_args(&strings(&["gc", "--dry-run"])).unwrap();
        assert_eq!(gc_dry.mode, ToolsRetireMode::GcPlan);

        let remove_apply = parse_tools_retire_args(&strings(&[
            "remove",
            "ffmpeg",
            "--apply",
            "--maintenance-grant",
            &format!("--plan-digest={hex}"),
            "--version",
            "9.0.2",
        ]))
        .unwrap();
        assert_eq!(remove_apply.mode, ToolsRetireMode::RemoveApply);
        assert_eq!(remove_apply.version_selector.as_deref(), Some("9.0.2"));

        let gc_apply = parse_tools_retire_args(&strings(&[
            "gc",
            "--apply",
            "--maintenance-grant",
            "--plan-digest",
            &hex,
        ]))
        .unwrap();
        assert_eq!(gc_apply.mode, ToolsRetireMode::GcApply);
        assert_eq!(gc_apply.plan_digest.as_deref(), Some(hex.as_str()));

        for bad in [
            vec!["remove"],
            vec!["remove", "ffprobe", "--plan"],
            vec!["remove", "ffmpeg", "--dry-run"],
            vec!["gc", "--plan"],
            vec!["gc", "--dry-run", "--apply"],
            vec!["remove", "ffmpeg", "--plan", "--apply"],
            vec!["remove", "ffmpeg", "--plan", "--maintenance-grant"],
            vec!["remove", "ffmpeg", "--plan", "--plan-digest", &hex],
            vec![
                "remove",
                "ffmpeg",
                "--plan",
                "--bundle",
                &hex,
                "--version",
                "9.0.2",
            ],
            vec!["gc", "--dry-run", "--bundle", &hex],
            vec![
                "remove",
                "ffmpeg",
                "--apply",
                "--maintenance-grant",
                "--plan-digest",
                &hex,
            ],
            vec![
                "remove",
                "ffmpeg",
                "--apply",
                "--maintenance-grant",
                "--bundle",
                &hex,
                "--version",
                "9.0.2",
                "--plan-digest",
                &hex,
            ],
            vec![
                "remove",
                "ffmpeg",
                "--apply",
                "--bundle",
                &hex,
                "--plan-digest",
                &hex,
            ],
            vec![
                "remove",
                "ffmpeg",
                "--apply",
                "--maintenance-grant",
                "--bundle",
                "xyz",
                "--plan-digest",
                &hex,
            ],
            vec!["gc", "--apply", "--maintenance-grant"],
            vec!["gc", "--apply", "--plan-digest", &hex],
            vec![
                "gc",
                "--apply",
                "--maintenance-grant",
                "--plan-digest",
                "xyz",
            ],
            vec![
                "gc",
                "--apply",
                "--maintenance-grant",
                "--plan-digest",
                &hex,
                "--version",
                "9.0.2",
            ],
            vec!["gc", "--for", "guide.mp4"],
            vec!["remove", "ffmpeg", "--plan", "--catalog", "c.json"],
        ] {
            let error = parse_tools_retire_args(&strings(&bad)).unwrap_err();
            let structured = error
                .downcast_ref::<RootInputError>()
                .expect("structured usage error");
            assert_eq!(structured.code, USAGE_ERROR, "{bad:?}");
            assert_eq!(structured.path.as_deref(), Some("tools"), "{bad:?}");
        }
    }

    /// SAI-215: `tools install` parses only under an explicit
    /// maintenance grant with a catalog; sync admits `--cache`
    /// for the managed cache, and install-only flags stay
    /// foreign to plan/adopt/sync.
    #[test]
    fn sai215_tools_install_args_require_grant_and_catalog() {
        let strings =
            |args: &[&str]| -> Vec<String> { args.iter().map(|s| s.to_string()).collect() };

        let install = parse_tools_args(&strings(&[
            "install",
            "--for",
            "guide.mp4",
            "--catalog",
            "catalog.json",
            "--from",
            "http://127.0.0.1:9/bundle.tar",
            "--cache",
            "cache",
            "--maintenance-grant",
            "--plan",
            "--json",
        ]))
        .unwrap();
        assert_eq!(install.subcommand, ToolsSubcommand::Install);
        assert!(install.maintenance_grant && install.plan_only && install.as_json);
        assert_eq!(install.catalog, Some(PathBuf::from("catalog.json")));
        assert_eq!(install.cache, Some(PathBuf::from("cache")));

        let sync = parse_tools_args(&strings(&[
            "sync",
            "--locked",
            "--offline",
            "--cache=cache",
        ]))
        .unwrap();
        assert_eq!(sync.subcommand, ToolsSubcommand::Sync);
        assert_eq!(sync.cache, Some(PathBuf::from("cache")));

        for bad in [
            vec!["install", "--for", "guide.mp4", "--catalog", "catalog.json"],
            vec!["install", "--for", "guide.mp4", "--maintenance-grant"],
            vec!["install", "--for", "guide.mp4"],
            vec![
                "install",
                "--for",
                "guide.mp4",
                "--catalog",
                "catalog.json",
                "--maintenance-grant",
                "--locked",
            ],
            vec!["plan", "--for", "guide.mp4", "--from", "bundle"],
            vec!["plan", "--for", "guide.mp4", "--cache", "cache"],
            vec![
                "adopt",
                "--for",
                "guide.mp4",
                "--ffmpeg",
                "ffmpeg",
                "--plan",
            ],
            vec!["sync", "--locked", "--offline", "--maintenance-grant"],
            vec!["sync", "--locked", "--offline", "--catalog", "catalog.json"],
        ] {
            let error = parse_tools_args(&strings(&bad)).unwrap_err();
            let structured = error
                .downcast_ref::<RootInputError>()
                .expect("structured usage error");
            assert_eq!(structured.code, USAGE_ERROR, "{bad:?}");
            assert_eq!(structured.path.as_deref(), Some("tools"), "{bad:?}");
        }
    }
}
