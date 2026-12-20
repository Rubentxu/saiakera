//! Local Film package: approved or proposed take, with guide, key
//! images and measurements (SAI-028).
//!
//! Scope by artifact (SAI-125): this package seals and validates
//! only the Film artifact — the guide, key images and measurements
//! of the named shot in a Film document, with manifest hashes and
//! interval. That is Film evidence. It does not resolve or certify
//! a modules Assembly scene, an articulated rig/clip, or a
//! rehearsal MP4/manifest (the `modules --rehearsal` artifact);
//! neither result validates the other.
//!
//! A package is a new directory with this shape:
//!
//! ```text
//! <destino>/
//!   package.json          versioned manifest, with hashes
//!   guide.mp4             guide of the effective assembly (via `guide`)
//!   guide.manifest.json   guide manifest
//!   guide.sound.wav       sidecar track, only with `--sonido` (published v1 flag)
//!   key-first.jpg         first frame of the shot interval
//!   key-critical.jpg      first failure in the shot, or midpoint
//!   key-last.jpg          last frame of the interval
//!   mediciones.json       check or geometric report
//! ```
//!
//! The manifest stores no machine paths: all references are relative to the
//! package, so the directory can be moved and still validated with `package --validate`.
//! Each package file carries its Blake3 hash; a mismatching hash or a path leaving the
//! package invalidates integrity. Freshness is another thing: only verified if
//! `--expected-revision` is provided; without it the result declares it unverified, never silently.
//! An accepted store take is declared `aprobada` (published v1 value) with its hash; any other
//! provenance (original or unaccepted patch) is declared `ensayo` (published v1 value), never as approved.

use crate::film::{self, Film, FilmPatch, FrameRate, Placement, TimeFraction};
use crate::guide;
use crate::render;
use crate::scene::View;
use crate::takes;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashSet};
use std::error::Error;
use std::fmt;
use std::fs;
use std::io::Write;
use std::path::{Component, Path, PathBuf};

/// Scope of every package verdict (SAI-125): Film evidence only.
/// Published in both reports and in the manifest permissions note
/// so a moved package cannot be misread as rehearsal evidence.
pub const SCOPE: &str = "Film evidence only: the package guide, key images, \
measurements and manifest hashes of the named shot; it does not check \
a modules Assembly scene or a rehearsal MP4/manifest";

/// Identifier of the package manifest schema.
pub const SCHEMA: &str = "saiakera.package.v1";
/// Version of the manifest this code writes and accepts.
pub const VERSION: u32 = 1;
/// The destination directory already exists and is not touched.
pub const DESTINATION_EXISTS: &str = "destination_exists";
/// The command arguments are not usable.
pub const INVALID_ARGUMENT: &str = "invalid_argument";
/// The manifest cannot be read or does not meet the contract.
pub const INVALID_MANIFEST: &str = "invalid_manifest";
/// The manifest declares an unsupported version.
pub const UNSUPPORTED_VERSION: &str = "unsupported_version";
/// A manifest path is absolute or leaves the package.
pub const PATH_OUTSIDE_PACKAGE: &str = "path_outside_package";
/// A file's hash does not match the manifest's.
pub const HASH_MISMATCH: &str = "hash_mismatch";
/// A file declared in the manifest is not in the package.
pub const MISSING_FILE: &str = "missing_file";
/// The expected revision is not the package's: it is not delivered.
pub const REVISION_MISMATCH: &str = "revision_mismatch";
/// A key image points outside the shot interval.
pub const KEYFRAME_OUT_OF_RANGE: &str = "keyframe_out_of_range";
/// The declared time mapping does not tile the shot or leaves the
/// world clock: the package claims a clock its keyframes cannot
/// prove, so it must be regenerated (SAI-114).
pub const INVALID_TIME_MAPPING: &str = "invalid_time_mapping";
/// Input/output failure publishing the package.
pub const IO_ERROR: &str = "io_error";

/// Temporary with the effective film `guide` consumes; removed before sealing the manifest
/// and never part of the package.
const TEMP_SOURCE_NAME: &str = ".package-source.json";
/// Name of the package manifest inside the directory.
pub const MANIFEST_NAME: &str = "package.json";
/// Name of the guide inside the package.
const VIDEO_NAME: &str = "guide.mp4";
/// Name of the guide manifest inside the package.
const GUIDE_MANIFEST_NAME: &str = "guide.manifest.json";
/// Name of the sidecar track inside the package.
const SOUND_NAME: &str = "guide.sound.wav";
/// Name of the measurements inside the package.
const MEASURES_NAME: &str = "mediciones.json";

/// Package error with stable client code.
#[derive(Debug, Clone)]
pub struct PackageError {
    /// Stable code, readable without interpreting human text.
    pub code: &'static str,
    /// Explanation for the person reading the error.
    pub message: String,
}
impl PackageError {
    fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
    fn from_film(e: film::FilmError) -> Self {
        Self {
            code: e.code,
            message: e.message,
        }
    }
    fn from_guide(e: guide::GuideError) -> Self {
        Self {
            code: e.code,
            message: e.message,
        }
    }
    fn from_takes(e: takes::TakesError) -> Self {
        Self {
            code: e.code,
            message: e.message,
        }
    }
}
impl fmt::Display for PackageError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}
impl Error for PackageError {}
impl Serialize for PackageError {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        #[derive(Serialize)]
        struct Body<'a> {
            error: Detail<'a>,
        }
        #[derive(Serialize)]
        struct Detail<'a> {
            code: &'a str,
            message: &'a str,
        }
        Body {
            error: Detail {
                code: self.code,
                message: &self.message,
            },
        }
        .serialize(serializer)
    }
}

/// Exact duration in seconds, as a reduced fraction; the manifest's serializable copy,
/// since `TimeFraction` is not read.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DurationSeconds {
    /// Numerator of the seconds.
    pub numerator: u128,
    /// Denominator of the seconds.
    pub denominator: u64,
}
impl From<TimeFraction> for DurationSeconds {
    fn from(t: TimeFraction) -> Self {
        Self {
            numerator: t.numerator,
            denominator: t.denominator,
        }
    }
}

/// Interval of the packaged shot, on the three known clocks.
#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PackageInterval {
    /// First frame of the shot in the assembly.
    pub start: u32,
    /// Last frame of the shot in the assembly, exclusive.
    pub end: u32,
    /// Frames of the shot (`end - start`).
    pub frames: u32,
    /// World frame where the shot starts.
    pub world_origin: u32,
    /// World frame where the shot ends, exclusive: the sampled
    /// interval end under the declared mapping (SAI-114), i.e. one
    /// past the highest world frame the shot reads — never inferred
    /// from the last sample, which a reverse segment descends from.
    /// Without a mapping it is the legacy identity end
    /// `world_origin + frames`, including on manifests written
    /// before the mapping declaration existed.
    pub world_end: u32,
    /// Exact duration of the shot at the declared rate.
    pub duration_seconds: DurationSeconds,
    /// Declared time mapping of the packaged shot (SAI-076), when it
    /// has one: the validator first validates every segment, then
    /// recomputes each keyframe's world frame through it instead of
    /// the legacy identity shift (SAI-114).
    /// Absent on identity shots and on manifests written before
    /// this declaration existed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub time_mapping: Option<film::ShotTimeMapping>,
}

/// Camera of the shot: the effective one in the package and the base one.
#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PackageCamera {
    /// Effective final travel, in centimeters.
    pub end_cm: u16,
    /// Final travel in the base film, in centimeters.
    pub base_end_cm: u16,
}

/// Declared use permissions of the package: local rehearsal, no external delivery
/// nor credentials. It is a declaration of content, not an access control: the package is a copyable local directory.
/// control de acceso: el paquete es un directorio local copiable.
#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PackagePermissions {
    /// Permitted use the package is destined for.
    pub usage: String,
    /// Whether the package is meant to be sent outside. Never here.
    pub external_delivery: bool,
    /// Whether the package includes credentials. Never here.
    pub contains_credentials: bool,
    /// Readable note of the package's local scope.
    pub note: String,
}

/// Provenance with no machine paths: only the origin file name, never its full absolute nor relative path.
/// origen, nunca su ruta absoluta ni relativa completa.
#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PackageProvenance {
    /// Tool that generated the package.
    pub generated_by: String,
    /// Origin of the assembly: `take`, `original` or `patch`.
    pub source_kind: String,
    /// Name of the operator's film file, no directories.
    pub source_file_name: String,
}

/// A key image of the package, always inside the interval.
#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PackageKeyframe {
    /// Role of the image: `first`, `critical` or `last`.
    pub role: String,
    /// Assembly frame the sample comes from.
    pub frame: u32,
    /// Frame inside the shot.
    pub local_frame: u32,
    /// World frame.
    pub world_frame: u32,
    /// Path relative to the package.
    pub path: String,
    /// Why that frame: first failure in the shot or midpoint.
    pub reason: String,
}

/// An optional channel: present with hash, or absent with reason.
#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PackageChannel {
    /// `present` or `absent`; the channel is never silently omitted.
    pub presence: String,
    /// Path relative to the package, if present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// Blake3 hash of the content, if present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blake3: Option<String>,
    /// Reason of the absence, if not present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// Optional channels of the package and their explicit declaration.
#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PackageChannels {
    /// Sidecar sound track of the guide.
    pub audio: PackageChannel,
    /// Maps: this version generates none and says so.
    pub maps: PackageChannel,
}

/// A package file with its hash. The manifest does not list itself: it is sealed after computing all other hashes.
#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PackageFile {
    /// Path relative to the package.
    pub path: String,
    /// Blake3 hash of the content.
    pub blake3: String,
    /// Size in bytes.
    pub bytes: u64,
}

/// Versioned manifest of the package (`package.json`).
#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PackageManifest {
    /// Identifier of the manifest schema.
    pub schema: String,
    /// Version of the manifest format.
    pub version: u32,
    /// `aprobada` only with an accepted store take; `ensayo` (published v1 values) in any other case. Never a proposal as approved.
    pub status: String,
    /// Identifier of the film.
    pub film: String,
    /// Revision of the packaged effective assembly: the one `--expected-revision` contrasts when validating.
    pub revision: String,
    /// Revision of the base film patches are valid over.
    pub base_revision: String,
    /// Packaged shot.
    pub shot: String,
    /// Packaged accepted take, or `null` in a rehearsal.
    pub take_id: Option<String>,
    /// Parent take of the chain, if any.
    pub parent_take_id: Option<String>,
    /// Blake3 hash of the take file in the store, if applicable.
    pub take_file_blake3: Option<String>,
    /// Effective patch (take or proposal), or `null` for the original.
    pub patch: Option<serde_json::Value>,
    /// Frames per second of the v1 surface.
    pub fps: u16,
    /// Effective rational rate of the assembly.
    pub frame_rate: FrameRate,
    /// Interval of the shot in assembly and world.
    pub interval: PackageInterval,
    /// Camera of the shot in the base and in the effective assembly.
    pub camera: PackageCamera,
    /// Declared use permissions of the package.
    pub permissions: PackagePermissions,
    /// Provenance with no machine paths.
    pub provenance: PackageProvenance,
    /// Guide of the effective assembly, relative to the package.
    pub video_path: String,
    /// Real key images, inside the interval.
    pub keyframes: Vec<PackageKeyframe>,
    /// Optional channels with presence or absence reason.
    pub channels: PackageChannels,
    /// Measurements of the shot, relative to the package.
    pub measurements_path: String,
    /// Hash of each package file except the manifest.
    pub files: Vec<PackageFile>,
}

/// Creation report (`package`).
#[derive(Clone, Debug, Serialize)]
pub struct PackageReport {
    /// Identifier of the report schema.
    pub schema: &'static str,
    /// Created package directory, as requested by the operator.
    pub package: String,
    /// Published manifest, as requested by the operator.
    pub manifest: String,
    /// `aprobada` or `ensayo` (published v1 values).
    pub status: &'static str,
    /// Identifier of the film.
    pub film: String,
    /// Packaged shot.
    pub shot: String,
    /// Revision of the packaged effective assembly.
    pub revision: String,
    /// Accepted take, if the package includes one.
    pub take_id: Option<String>,
    /// Files sealed in the manifest, the manifest does not count.
    pub files: usize,
    /// Audio present in the package.
    pub audio_present: bool,
    /// Scope by artifact (SAI-125): what this verdict checks and
    /// what it does not check. Always [`SCOPE`].
    pub scope: &'static str,
}

/// An integrity or freshness problem when validating a package.
#[derive(Clone, Debug, Serialize)]
pub struct ValidationIssue {
    /// Stable code of the problem.
    pub code: &'static str,
    /// Readable explanation of the problem.
    pub message: String,
}

/// Validation report (`package --validate`).
#[derive(Clone, Debug, Serialize)]
pub struct ValidateReport {
    /// Identifier of the report schema.
    pub schema: &'static str,
    /// Validated directory, as requested by the operator.
    pub package: String,
    /// State declared in the manifest: `aprobada` or `ensayo`.
    pub status: String,
    /// Identifier of the film of the manifest.
    pub film: String,
    /// Shot of the manifest.
    pub shot: String,
    /// Revision of the effective assembly per the manifest.
    pub revision: String,
    /// Whether structure, paths, hashes and key images are intact.
    pub integrity_valid: bool,
    /// `current` with a matching expected revision, `mismatch` if it does not match,
    /// `unverified` if no expected revision was provided.
    pub freshness: &'static str,
    /// Expected revision provided by the operator, if any.
    pub expected_revision: Option<String>,
    /// Valid only with integrity and no revision discrepancy.
    pub valid: bool,
    /// Problems found; empty when there are none.
    pub errors: Vec<ValidationIssue>,
    /// Scope by artifact (SAI-125): what this verdict checks and
    /// what it does not check. Always [`SCOPE`].
    pub scope: &'static str,
}

/// Origin of the effective assembly being packaged.
#[derive(Clone, Debug)]
pub enum SourceKind {
    /// The selected store take, or the original if none.
    Auto,
    /// The film as is, always as rehearsal.
    Original,
    /// A concrete accepted store take.
    Take(String),
    /// An unaccepted patch: checked and declared rehearsal.
    Patch {
        /// JSON file of the proposed patch.
        patch_path: PathBuf,
        /// Authorized ends for checking, as in `accept`.
        authorized_ends_cm: Vec<u16>,
    },
}

/// Creation options of the package (`package`).
pub struct CreateOptions {
    /// Path of the film the operator reads.
    pub film_path: String,
    /// Shot being packaged.
    pub shot: String,
    /// New destination directory; if it already exists, error untouched.
    pub dest: PathBuf,
    /// Origin of the effective assembly.
    pub source: SourceKind,
    /// Local take store for `Auto` and `Take`.
    pub store: PathBuf,
    /// Revision the operator expects; if it does not match, nothing is created.
    pub expected_revision: Option<String>,
    /// Sidecar track request for the guide, if sound was requested.
    pub sound: Option<guide::SoundRequest>,
}

/// Assembly already resolved and everything the manifest must declare of it.
struct Resolved {
    effective: Film,
    status: &'static str,
    source_kind: &'static str,
    base_revision: String,
    take_id: Option<String>,
    parent_take_id: Option<String>,
    take_file_blake3: Option<String>,
    patch: Option<serde_json::Value>,
    measurements: serde_json::Value,
}

fn io_err(message: impl Into<String>) -> PackageError {
    PackageError::new(IO_ERROR, message)
}

/// Useful parts of a patch: shot and camera end.
fn patch_parts(patch: &FilmPatch) -> (&str, &str, u16) {
    let FilmPatch::SetCameraEnd {
        shot,
        base_revision,
        end_cm,
        ..
    } = patch;
    (shot, base_revision, *end_cm)
}

/// Blake3 hash of an already written file inside the package.
fn hash_file(path: &Path) -> Result<(String, u64), PackageError> {
    let bytes = fs::read(path).map_err(|e| {
        io_err(format!(
            "No se puede leer {} para sellarlo: {e}",
            path.display()
        ))
    })?;
    Ok((
        blake3::hash(&bytes).to_hex().to_string(),
        bytes.len() as u64,
    ))
}

/// Relative contained path: no absolutes, no `..`, no anchors. It is the first barrier; validation adds the
/// canonical check over the already moved directory, in case of links.
fn safe_relative(raw: &str) -> Result<PathBuf, PackageError> {
    let path = Path::new(raw);
    let contained = !raw.is_empty()
        && !path.is_absolute()
        && path.components().all(|c| matches!(c, Component::Normal(_)));
    if contained {
        Ok(path.to_path_buf())
    } else {
        Err(PackageError::new(
            PATH_OUTSIDE_PACKAGE,
            format!("Path {raw:?} is not a relative path inside the package"),
        ))
    }
}

/// View of an assembly frame: the film clock itself (SAI-114).
/// Delegating to `Film::view_of` keeps key images on the same
/// validated shot clock the manifest declares.
fn package_view(film: &Film, p: &Placement) -> View {
    film.view_of(p)
}

/// Rebuilds a take's assembly walking its chain with `takes`' public surface (`open-take` already recomputes the
/// saved check over the rebuilt base at each link).
fn resolve_take(film: &Film, store: &Path, take_id: &str) -> Result<Resolved, PackageError> {
    let mut patches: Vec<FilmPatch> = Vec::new();
    let mut seen: BTreeSet<String> = BTreeSet::new();
    let mut current = Some(take_id.to_string());
    let mut newest: Option<takes::OpenReport> = None;
    while let Some(id) = current {
        if patches.len() >= 64 || !seen.insert(id.clone()) {
            return Err(PackageError::new(
                takes::TAKE_CORRUPT,
                format!("The chain of take {take_id} is too long or circular"),
            ));
        }
        let report = takes::open_take(film, &id, store).map_err(PackageError::from_takes)?;
        if newest.is_none() {
            let reproduced = report.check_matches
                && report
                    .check_recomputed
                    .as_ref()
                    .is_some_and(|c| c.get("passed").and_then(|p| p.as_bool()) == Some(true));
            if !reproduced {
                return Err(PackageError::new(
                    takes::CHECK_FAILED,
                    format!(
                        "Take {id} no longer reproduces over its base; \
                         it is not packaged as approved"
                    ),
                ));
            }
            newest = Some(report.clone());
        }
        patches.push(report.patch.clone());
        current = report.parent_take_id.as_ref().map(|t| t.to_string());
    }
    let newest = newest.expect("non-empty chain");
    let mut effective = film.clone();
    for patch in patches.iter().rev() {
        let (shot, _, end_cm) = patch_parts(patch);
        effective = effective
            .apply_film_patch(patch, shot, &[end_cm])
            .map_err(PackageError::from_film)?;
    }
    let patch_value = serde_json::to_value(&newest.patch)
        .map_err(|e| io_err(format!("No se puede serializar el parche: {e}")))?;
    let measurements = serde_json::json!({
        "schema": "saiakera.package-measures.v1",
        "kind": "take_check",
        "take_id": newest.take_id,
        "check": newest.check,
        "check_recomputed": newest.check_recomputed,
    });
    let take_path = store.join("takes").join(format!("{take_id}.json"));
    let (take_file_blake3, _) = hash_file(&take_path).map_err(|e| {
        PackageError::new(
            e.code,
            format!(
                "Take {take_id} cannot be sealed from {}: {}",
                take_path.display(),
                e.message
            ),
        )
    })?;
    Ok(Resolved {
        effective,
        status: "aprobada",
        source_kind: "take",
        base_revision: newest.base_revision.clone(),
        take_id: Some(take_id.to_string()),
        parent_take_id: newest.parent_take_id.as_ref().map(|t| t.to_string()),
        take_file_blake3: Some(take_file_blake3),
        patch: Some(patch_value),
        measurements,
    })
}

/// The original as is: always a rehearsal, with the full assembly report as measurements.
fn resolve_original(film: &Film) -> Result<Resolved, PackageError> {
    let report = film.report().map_err(PackageError::from_film)?;
    let measurements = serde_json::json!({
        "schema": "saiakera.package-measures.v1",
        "kind": "film_report",
        "report": report,
    });
    Ok(Resolved {
        effective: film.clone(),
        status: "ensayo",
        source_kind: "original",
        base_revision: film.revision(),
        take_id: None,
        parent_take_id: None,
        take_file_blake3: None,
        patch: None,
        measurements,
    })
}

/// A not-yet-accepted patch: checked by the same route as `check-film` and, although it passes, only presented as rehearsal.
fn resolve_patch(
    film: &Film,
    shot: &str,
    patch_path: &Path,
    authorized_ends_cm: &[u16],
) -> Result<Resolved, PackageError> {
    let patch = film::load_patch(
        patch_path
            .to_str()
            .ok_or_else(|| io_err("The patch path is not UTF-8"))?,
    )
    .map_err(PackageError::from_film)?;
    let check = film
        .check_film_patch(&patch, shot, authorized_ends_cm)
        .map_err(PackageError::from_film)?;
    let effective = film
        .apply_film_patch(&patch, shot, authorized_ends_cm)
        .map_err(PackageError::from_film)?;
    let (_, base_revision, _) = patch_parts(&patch);
    let measurements = serde_json::json!({
        "schema": "saiakera.package-measures.v1",
        "kind": "check_report",
        "check": check,
    });
    Ok(Resolved {
        effective,
        status: "ensayo",
        source_kind: "patch",
        base_revision: base_revision.to_string(),
        take_id: None,
        parent_take_id: None,
        take_file_blake3: None,
        patch: Some(
            serde_json::to_value(&patch)
                .map_err(|e| io_err(format!("No se puede serializar el parche: {e}")))?,
        ),
        measurements,
    })
}

/// Resolves the requested origin to the effective assembly being packaged.
fn resolve_source(
    film: &Film,
    shot: &str,
    source: &SourceKind,
    store: &Path,
) -> Result<Resolved, PackageError> {
    match source {
        SourceKind::Take(id) => resolve_take(film, store, id),
        SourceKind::Original => resolve_original(film),
        SourceKind::Patch {
            patch_path,
            authorized_ends_cm,
        } => resolve_patch(film, shot, patch_path, authorized_ends_cm),
        SourceKind::Auto => {
            let list = takes::list(film, store).map_err(PackageError::from_takes)?;
            match list.selected_take_id {
                Some(id) => resolve_take(film, store, &id),
                None => resolve_original(film),
            }
        }
    }
}

/// Key frames of the shot with their reason: the first, the critical instant and the last, always inside the interval. The critical one is
/// the verdict's first failure when it falls in this shot; with no failure in the shot, the interval midpoint, and the reason says so.
fn keyframe_plan(
    effective: &Film,
    shot: &film::Shot,
) -> Result<Vec<PackageKeyframe>, PackageError> {
    let report = effective.report().map_err(PackageError::from_film)?;
    let in_shot_failure = report
        .verdict
        .as_ref()
        .and_then(|v| v.first_failure.as_ref())
        .filter(|f| {
            f.shot == shot.id && f.montage_frame >= shot.start && f.montage_frame < shot.end
        });
    let (critical_frame, critical_reason) = match in_shot_failure {
        Some(failure) => (failure.montage_frame, "first_failure".to_string()),
        None => {
            let reason = if report.verdict.is_some() {
                "midpoint_no_failure_in_shot"
            } else {
                "midpoint_no_rules"
            };
            (shot.start + (shot.end - shot.start) / 2, reason.to_string())
        }
    };
    let plan = [
        ("first", shot.start, "interval_start"),
        ("critical", critical_frame, critical_reason.as_str()),
        ("last", shot.end - 1, "interval_end"),
    ];
    let mut keyframes = Vec::with_capacity(plan.len());
    for (role, frame, reason) in plan {
        let placement = effective.locate(frame).map_err(PackageError::from_film)?;
        if placement.shot.id != shot.id {
            return Err(PackageError::new(
                KEYFRAME_OUT_OF_RANGE,
                format!(
                    "Frame {frame} of image {role} does not fall in shot {}",
                    shot.id
                ),
            ));
        }
        keyframes.push(PackageKeyframe {
            role: role.to_string(),
            frame,
            local_frame: placement.local_frame,
            world_frame: placement.world_frame,
            path: format!("key-{role}.jpg"),
            reason: reason.to_string(),
        });
    }
    Ok(keyframes)
}

/// Writes a package file inside the just-created directory.
fn write_inside(dir: &Path, name: &str, bytes: &[u8]) -> Result<(), PackageError> {
    let path = dir.join(name);
    let mut file = fs::File::create(&path).map_err(|e| {
        io_err(format!(
            "No se puede escribir {} en el paquete: {e}",
            path.display()
        ))
    })?;
    file.write_all(bytes).map_err(|e| {
        io_err(format!(
            "No se puede escribir {} en el paquete: {e}",
            path.display()
        ))
    })?;
    file.sync_all().map_err(|e| {
        io_err(format!(
            "No se puede cerrar {} en el paquete: {e}",
            path.display()
        ))
    })
}

/// Creates the package in a new directory. If the destination already exists it is rejected untouched; if something fails midway, the created
/// directory is removed whole so as not to leave a half-done package.
pub fn run_create(opts: &CreateOptions) -> Result<PackageReport, PackageError> {
    let film = film::load(&opts.film_path).map_err(PackageError::from_film)?;
    let base_shot = film
        .shots
        .iter()
        .find(|s| s.id == opts.shot)
        .ok_or_else(|| {
            PackageError::new(
                INVALID_ARGUMENT,
                format!("Shot {} does not exist in film {}", opts.shot, film.film),
            )
        })?
        .clone();
    let resolved = resolve_source(&film, &opts.shot, &opts.source, &opts.store)?;
    let revision = resolved.effective.revision();
    if let Some(expected) = &opts.expected_revision
        && expected != &revision
    {
        return Err(PackageError::new(
            REVISION_MISMATCH,
            format!(
                "Expected revision {expected} is not the one of the assembly to package \
                 ({revision}); the package is not created"
            ),
        ));
    }
    let effective_shot = resolved
        .effective
        .shots
        .iter()
        .find(|s| s.id == opts.shot)
        .expect("el plano existe en el montaje efectivo")
        .clone();
    let keyframes = keyframe_plan(&resolved.effective, &effective_shot)?;
    let dest = opts.dest.clone();
    match fs::create_dir(&dest) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            return Err(PackageError::new(
                DESTINATION_EXISTS,
                format!(
                    "The destination already exists and is not touched: {}",
                    dest.display()
                ),
            ));
        }
        Err(e) => {
            return Err(io_err(format!(
                "No se puede crear el directorio destino {}: {e} \
                 (el directorio padre debe existir)",
                dest.display()
            )));
        }
    }
    let created = build_package(opts, &base_shot, resolved, revision, keyframes);
    match created {
        Ok(report) => Ok(report),
        Err(e) => {
            let _ = fs::remove_dir_all(&dest);
            Err(e)
        }
    }
}

/// Writes the content inside the already created directory and seals it.
fn build_package(
    opts: &CreateOptions,
    base_shot: &film::Shot,
    resolved: Resolved,
    revision: String,
    keyframes: Vec<PackageKeyframe>,
) -> Result<PackageReport, PackageError> {
    let dest = &opts.dest;
    let status = resolved.status;
    let source_kind = resolved.source_kind;
    // The guide consumes a film document: the effective assembly serialized to a temporary not entering the package.
    let temp_source = dest.join(TEMP_SOURCE_NAME);
    {
        let mut file = fs::File::create(&temp_source).map_err(|e| {
            io_err(format!(
                "Cannot create the film temporary at {}: {e}",
                dest.display()
            ))
        })?;
        serde_json::to_writer_pretty(&mut file, &resolved.effective)
            .map_err(|e| io_err(format!("Cannot serialize the effective film: {e}")))?;
        file.write_all(b"\n")
            .map_err(|e| io_err(format!("No se puede escribir el temporal: {e}")))?;
        file.sync_all()
            .map_err(|e| io_err(format!("No se puede cerrar el temporal: {e}")))?;
    }
    let temp_text = temp_source.to_str().ok_or_else(|| {
        io_err("The package temporary path is not UTF-8; the guide needs it as text")
    })?;
    let guide_dest = dest.join(VIDEO_NAME);
    let guide_text = guide_dest
        .to_str()
        .ok_or_else(|| io_err("The guide path is not UTF-8; the encoder needs it as text"))?;
    let guide_report = match &opts.sound {
        Some(request) => guide::run_with_sound(temp_text, guide_text, None, Some(request)),
        None => guide::run(temp_text, guide_text, None),
    }
    .map_err(PackageError::from_guide)?;
    let _ = fs::remove_file(&temp_source);
    let audio_present = guide_report.sound.is_some();
    // Key images: real samples of the interval, with the usual render over the effective assembly's view.
    for keyframe in &keyframes {
        let placement = resolved
            .effective
            .locate(keyframe.frame)
            .map_err(PackageError::from_film)?;
        let view = package_view(&resolved.effective, &placement);
        let jpeg = render::jpeg(&view).map_err(|e| {
            io_err(format!(
                "No se puede codificar la imagen clave {}: {e}",
                keyframe.role
            ))
        })?;
        write_inside(dest, &keyframe.path, &jpeg)?;
    }
    let measures_text = serde_json::to_string_pretty(&resolved.measurements)
        .map_err(|e| io_err(format!("No se pueden serializar las mediciones: {e}")))?;
    write_inside(dest, MEASURES_NAME, format!("{measures_text}\n").as_bytes())?;
    // Seal: hash of each file except the manifest itself.
    let mut names: Vec<String> = vec![VIDEO_NAME.to_string(), GUIDE_MANIFEST_NAME.to_string()];
    if audio_present {
        names.push(SOUND_NAME.to_string());
    }
    names.extend(keyframes.iter().map(|k| k.path.clone()));
    names.push(MEASURES_NAME.to_string());
    let mut files: Vec<PackageFile> = Vec::with_capacity(names.len());
    let mut by_path: std::collections::HashMap<String, String> = std::collections::HashMap::new();
    for name in &names {
        let (digest, bytes) = hash_file(&dest.join(name))?;
        by_path.insert(name.clone(), digest.clone());
        files.push(PackageFile {
            path: name.clone(),
            blake3: digest,
            bytes,
        });
    }
    let effective_shot = resolved
        .effective
        .shots
        .iter()
        .find(|s| s.id == opts.shot)
        .expect("plano efectivo");
    let rate = resolved.effective.rate();
    let frames = effective_shot.end - effective_shot.start;
    let manifest = PackageManifest {
        schema: SCHEMA.to_string(),
        version: VERSION,
        status: status.to_string(),
        film: resolved.effective.film.to_string(),
        revision: revision.clone(),
        base_revision: resolved.base_revision.clone(),
        shot: opts.shot.clone(),
        take_id: resolved.take_id.clone(),
        parent_take_id: resolved.parent_take_id.clone(),
        take_file_blake3: resolved.take_file_blake3.clone(),
        patch: resolved.patch.clone(),
        fps: resolved.effective.fps,
        frame_rate: rate,
        interval: PackageInterval {
            start: effective_shot.start,
            end: effective_shot.end,
            frames,
            world_origin: effective_shot.world_origin,
            // The film clock (SAI-114): the sampled interval end
            // under the declared mapping (identity when unmapped).
            world_end: effective_shot.world_interval().end,
            duration_seconds: DurationSeconds::from(rate.time_at(u64::from(frames))),
            time_mapping: effective_shot.time_mapping.clone(),
        },
        camera: PackageCamera {
            end_cm: effective_shot.camera_end_cm,
            base_end_cm: base_shot.camera_end_cm,
        },
        permissions: PackagePermissions {
            usage: "ensayo local".to_string(),
            external_delivery: false,
            contains_credentials: false,
            note: format!(
                "{SCOPE}. No file includes credentials nor machine \
                 paths, and it is not meant for external delivery"
            ),
        },
        provenance: PackageProvenance {
            generated_by: "saiakera package".to_string(),
            source_kind: source_kind.to_string(),
            source_file_name: Path::new(&opts.film_path)
                .file_name()
                .map_or_else(String::new, |n| n.to_string_lossy().into_owned()),
        },
        video_path: VIDEO_NAME.to_string(),
        keyframes,
        channels: PackageChannels {
            audio: if audio_present {
                PackageChannel {
                    presence: "present".to_string(),
                    path: Some(SOUND_NAME.to_string()),
                    blake3: by_path.get(SOUND_NAME).cloned(),
                    reason: None,
                }
            } else {
                PackageChannel {
                    presence: "absent".to_string(),
                    path: None,
                    blake3: None,
                    reason: Some(
                        "no solicitado: package sin --sonido no genera pista lateral".to_string(),
                    ),
                }
            },
            maps: PackageChannel {
                presence: "absent".to_string(),
                path: None,
                blake3: None,
                reason: Some(
                    "no maps channel in this version: the package only declares \
                     video, key images and measurements"
                        .to_string(),
                ),
            },
        },
        measurements_path: MEASURES_NAME.to_string(),
        files: files.clone(),
    };
    let manifest_text = serde_json::to_string_pretty(&manifest)
        .map_err(|e| io_err(format!("No se puede serializar el manifiesto: {e}")))?;
    write_inside(dest, MANIFEST_NAME, format!("{manifest_text}\n").as_bytes())?;
    Ok(PackageReport {
        schema: "saiakera.package-report.v1",
        package: dest.display().to_string(),
        manifest: dest.join(MANIFEST_NAME).display().to_string(),
        status,
        film: manifest.film.clone(),
        shot: opts.shot.clone(),
        revision,
        take_id: resolved.take_id.clone(),
        files: files.len(),
        audio_present,
        scope: SCOPE,
    })
}

fn issue(code: &'static str, message: impl Into<String>) -> ValidationIssue {
    ValidationIssue {
        code,
        message: message.into(),
    }
}

/// Reads the manifest of a package already situated wherever: with no readable manifest there is no report, only the error.
fn load_manifest(dir: &Path) -> Result<PackageManifest, PackageError> {
    let path = dir.join(MANIFEST_NAME);
    let raw = fs::read(&path).map_err(|e| {
        PackageError::new(
            INVALID_MANIFEST,
            format!("No se puede leer el manifiesto {}: {e}", path.display()),
        )
    })?;
    let value: serde_json::Value = serde_json::from_slice(&raw).map_err(|e| {
        PackageError::new(
            INVALID_MANIFEST,
            format!("The manifest is not readable JSON: {e}"),
        )
    })?;
    let schema = value.get("schema").and_then(|v| v.as_str());
    let version = value.get("version").and_then(|v| v.as_u64());
    if schema != Some(SCHEMA) || version != Some(u64::from(VERSION)) {
        return Err(PackageError::new(
            UNSUPPORTED_VERSION,
            format!(
                "The manifest declares schema={schema:?} version={version:?}; \
                 schema={SCHEMA} version={VERSION} are supported"
            ),
        ));
    }
    serde_json::from_slice(&raw).map_err(|e| {
        PackageError::new(
            INVALID_MANIFEST,
            format!("The manifest does not meet the contract: {e}"),
        )
    })
}

/// Validates a package already moved to another directory: manifest and version, relative contained paths, hashes of all files
/// and key images inside the interval. Freshness is only contrasted if the expected revision is provided.
pub fn run_validate(
    dir: &Path,
    expected_revision: Option<&str>,
) -> Result<ValidateReport, PackageError> {
    let manifest = load_manifest(dir)?;
    let mut errors: Vec<ValidationIssue> = Vec::new();
    if !matches!(manifest.status.as_str(), "aprobada" | "ensayo") {
        errors.push(issue(
            INVALID_MANIFEST,
            format!(
                "The manifest declares state {:?}; only aprobada or ensayo fit",
                manifest.status
            ),
        ));
    }
    let interval = &manifest.interval;
    if interval.end <= interval.start || interval.frames != interval.end - interval.start {
        errors.push(issue(
            INVALID_MANIFEST,
            "The manifest interval does not match its frames",
        ));
    }
    // Referenced paths that must be sealed in `files`.
    let listed: HashSet<&str> = manifest.files.iter().map(|f| f.path.as_str()).collect();
    let mut referenced: Vec<&str> = vec![
        manifest.video_path.as_str(),
        manifest.measurements_path.as_str(),
    ];
    referenced.extend(manifest.keyframes.iter().map(|k| k.path.as_str()));
    for channel in [&manifest.channels.audio, &manifest.channels.maps] {
        if channel.presence == "present"
            && let Some(path) = &channel.path
        {
            referenced.push(path.as_str());
        }
    }
    for path in &referenced {
        if safe_relative(path).is_err() {
            errors.push(issue(
                PATH_OUTSIDE_PACKAGE,
                format!("Path {path:?} is not relative inside the package"),
            ));
        } else if !listed.contains(path) {
            errors.push(issue(
                MISSING_FILE,
                format!("Path {path:?} has no hash declared in the manifest"),
            ));
        }
    }
    // Hashes, with canonical containment over the current directory.
    let dir_canon = fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
    let mut seen_paths: HashSet<&str> = HashSet::new();
    for entry in &manifest.files {
        if !seen_paths.insert(entry.path.as_str()) {
            errors.push(issue(
                INVALID_MANIFEST,
                format!("Path {:?} is sealed twice", entry.path),
            ));
            continue;
        }
        let rel = match safe_relative(&entry.path) {
            Ok(rel) => rel,
            Err(e) => {
                errors.push(issue(PATH_OUTSIDE_PACKAGE, e.message));
                continue;
            }
        };
        let joined = dir.join(&rel);
        let canon = match fs::canonicalize(&joined) {
            Ok(canon) => canon,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                errors.push(issue(
                    MISSING_FILE,
                    format!("Package file {} is missing", entry.path),
                ));
                continue;
            }
            Err(e) => {
                errors.push(issue(
                    MISSING_FILE,
                    format!("No se puede acceder a {}: {e}", entry.path),
                ));
                continue;
            }
        };
        if !canon.starts_with(&dir_canon) {
            errors.push(issue(
                PATH_OUTSIDE_PACKAGE,
                format!(
                    "Path {:?} resolves outside the package ({})",
                    entry.path,
                    canon.display()
                ),
            ));
            continue;
        }
        match hash_file(&canon) {
            Ok((digest, bytes)) => {
                if digest != entry.blake3 || bytes != entry.bytes {
                    errors.push(issue(
                        HASH_MISMATCH,
                        format!(
                            "The hash of {} does not match the manifest \
                             (declared {}, recomputed {})",
                            entry.path, entry.blake3, digest
                        ),
                    ));
                }
            }
            Err(e) => errors.push(issue(
                MISSING_FILE,
                format!("No se puede leer {}: {}", entry.path, e.message),
            )),
        }
    }
    // The declared mapping itself, before any keyframe (SAI-114):
    // every segment must tile the shot and stay on the world clock.
    // A gap no keyframe samples (say, local 11) is still a broken
    // clock; checking only selected keyframes let it validate.
    let mapping_valid = match &interval.time_mapping {
        Some(mapping) => {
            match mapping.validate(
                interval.frames,
                interval.world_origin,
                "interval.time_mapping",
            ) {
                Ok(()) => true,
                Err(e) => {
                    errors.push(issue(
                        INVALID_TIME_MAPPING,
                        format!(
                            "The declared time mapping is not valid: {}; \
                             regenerate the package",
                            e.message
                        ),
                    ));
                    false
                }
            }
        }
        None => true,
    };
    // Version-compatible world coverage (SAI-114): a manifest with a
    // declared mapping must end where that mapping stops reading;
    // one written before the declaration (or an identity shot)
    // keeps the legacy identity end. A stale identity `world_end`
    // on a mapped package names the regeneration it needs.
    let expected_world_end = match &interval.time_mapping {
        Some(mapping) if mapping_valid => mapping.world_interval().map(|interval| interval.end),
        Some(_) => None,
        None => Some(interval.world_origin.saturating_add(interval.frames)),
    };
    if mapping_valid && expected_world_end != Some(interval.world_end) {
        let reads_to =
            expected_world_end.map_or_else(|| "no world frame".to_string(), |end| end.to_string());
        errors.push(issue(
            INVALID_MANIFEST,
            format!(
                "The manifest interval declares world_end {}; the declared clock \
                 reads up to {reads_to} exclusive; regenerate the package",
                interval.world_end
            ),
        ));
    }
    // Key images inside the declared interval.
    for keyframe in &manifest.keyframes {
        let local_ok = keyframe.frame >= interval.start
            && keyframe.frame < interval.end
            && keyframe.local_frame == keyframe.frame - interval.start;
        let world_ok = match &interval.time_mapping {
            Some(mapping) => mapping
                .sampled_at(film::LocalFrame::from(keyframe.local_frame))
                .is_some_and(|world| world.get() == keyframe.world_frame),
            None => keyframe.world_frame == interval.world_origin + keyframe.local_frame,
        };
        if !local_ok || !world_ok {
            errors.push(issue(
                KEYFRAME_OUT_OF_RANGE,
                format!(
                    "Image {} (frame {}) does not match shot {}'s interval \
                     [{}, {})",
                    keyframe.role, keyframe.frame, manifest.shot, interval.start, interval.end
                ),
            ));
        }
    }
    // Validity: with no expected revision it stays declared unverified.
    let freshness = match expected_revision {
        None => "unverified",
        Some(expected) if expected == manifest.revision => "current",
        Some(expected) => {
            errors.push(issue(
                REVISION_MISMATCH,
                format!(
                    "Expected revision {expected} is not the package's ({}); \
                     delivery is rejected",
                    manifest.revision
                ),
            ));
            "mismatch"
        }
    };
    let integrity_valid = errors.iter().all(|i| i.code == REVISION_MISMATCH);
    let valid = integrity_valid && freshness != "mismatch";
    Ok(ValidateReport {
        schema: "saiakera.package-validate.v1",
        package: dir.display().to_string(),
        status: manifest.status.clone(),
        film: manifest.film.clone(),
        shot: manifest.shot.clone(),
        revision: manifest.revision.clone(),
        integrity_valid,
        freshness,
        expected_revision: expected_revision.map(str::to_string),
        valid,
        errors,
        scope: SCOPE,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::film::ExpectedMeasures;
    use std::sync::atomic::{AtomicU32, Ordering};

    static SEQ: AtomicU32 = AtomicU32::new(0);

    fn tmpdir(name: &str) -> PathBuf {
        let n = SEQ.fetch_add(1, Ordering::SeqCst);
        let dir =
            std::env::temp_dir().join(format!("sai028-package-{name}-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn film_path() -> String {
        format!(
            "{}/examples/film-repara-libre.json",
            env!("CARGO_MANIFEST_DIR")
        )
    }

    /// Verifiable patch for B at 500 cm, built from `repair` as the search does; still unaccepted in the store.
    fn parche_500() -> FilmPatch {
        let film = film::load(&film_path()).unwrap();
        let report = film.repair("B", &[400, 500, 550, 900]).unwrap();
        let cand = report
            .candidates
            .iter()
            .find(|c| c.end_cm == 500)
            .expect("candidata evaluada");
        assert!(cand.eligible, "la candidata 500 debe ser elegible");
        FilmPatch::SetCameraEnd {
            shot: "B".into(),
            base_revision: film.revision(),
            end_cm: 500,
            expected: ExpectedMeasures {
                visibility_passed: true,
                failed_frames: cand.failed_frames.unwrap(),
                reveal_min_pct: cand.reveal_min_pct.unwrap(),
                hidden_max_pct: cand.hidden_max_pct.unwrap(),
                continuity_verdict: cand.continuity_verdict.clone(),
                continuity_certified: cand.continuity_certified,
            },
        }
    }

    fn opciones(dest: PathBuf, source: SourceKind, store: PathBuf) -> CreateOptions {
        CreateOptions {
            film_path: film_path(),
            shot: "B".to_string(),
            dest,
            source,
            store,
            expected_revision: None,
            sound: None,
        }
    }

    fn lee_manifiesto(dir: &Path) -> PackageManifest {
        let raw = fs::read(dir.join(MANIFEST_NAME)).unwrap();
        serde_json::from_slice(&raw).unwrap()
    }

    #[test]
    fn the_original_is_a_rehearsal_and_validates_after_being_moved() {
        let dir = tmpdir("original");
        let store = dir.join("store");
        let dest = dir.join("paquete");
        let report = run_create(&opciones(dest.clone(), SourceKind::Original, store)).unwrap();
        assert_eq!(report.status, "ensayo");
        assert_eq!(report.take_id, None);
        let manifest = lee_manifiesto(&dest);
        assert_eq!(manifest.status, "ensayo");
        assert_eq!(manifest.take_id, None);
        assert_eq!(manifest.patch, None);
        assert_eq!(manifest.channels.audio.presence, "absent");
        assert!(manifest.channels.audio.reason.is_some());
        assert_eq!(manifest.channels.maps.presence, "absent");
        assert!(manifest.channels.maps.reason.is_some());
        assert_eq!(manifest.interval.start, 60);
        assert_eq!(manifest.interval.end, 120);
        for keyframe in &manifest.keyframes {
            assert!(
                keyframe.frame >= 60 && keyframe.frame < 120,
                "key {} leaves the interval",
                keyframe.role
            );
        }
        let first = fs::read(dest.join("key-first.jpg")).unwrap();
        let critical = fs::read(dest.join("key-critical.jpg")).unwrap();
        assert_ne!(first, critical, "las muestras son fotogramas distintos");
        // Moved to another directory it still validates, freshness unverified.
        let moved = dir.join("movido").join("paquete");
        fs::create_dir_all(moved.parent().unwrap()).unwrap();
        fs::rename(&dest, &moved).unwrap();
        let validation = run_validate(&moved, None).unwrap();
        assert!(validation.valid, "{validation:?}");
        assert!(validation.integrity_valid);
        assert_eq!(validation.freshness, "unverified");
        let current = run_validate(&moved, Some(&report.revision)).unwrap();
        assert!(
            current.valid && current.freshness == "current",
            "{current:?}"
        );
    }

    #[test]
    fn a_time_mapped_shot_package_validates_with_mapped_keyframes() {
        // SAI-112: generation was already mapping-aware (a keyframe
        // inside a freeze segment carries the frozen world frame)
        // but the validator demanded the identity shift, so a
        // time_mapping shot-B package could never validate. The
        // manifest now declares the shot mapping and the validator
        // recomputes through it.
        let dir = tmpdir("time-mapping");
        let store = dir.join("store");
        let mut doc: serde_json::Value =
            serde_json::from_slice(&fs::read(film_path()).unwrap()).unwrap();
        doc["shots"][1]["time_mapping"] = serde_json::json!({
            "interpolation": "hold",
            "segments": [
                {"local_start": 0, "local_end": 12, "rate": {"numerator": 1, "denominator": 1}, "world_at_start": 30},
                {"local_start": 12, "local_end": 48, "rate": {"numerator": 0, "denominator": 1}, "world_at_start": 42},
                {"local_start": 48, "local_end": 60, "rate": {"numerator": 1, "denominator": 1}, "world_at_start": 42}
            ]
        });
        // The base film's world-clock reveal rules would name a
        // window the mapped shot no longer reads; drop them so the
        // fixture isolates the mapping, not the rule interaction.
        doc.as_object_mut().unwrap().remove("rules");
        let mapped_film = dir.join("film-mapped.json");
        fs::write(&mapped_film, serde_json::to_string(&doc).unwrap()).unwrap();
        let mut opts = opciones(dir.join("paquete"), SourceKind::Original, store);
        opts.film_path = mapped_film.to_string_lossy().into_owned();
        let dest = opts.dest.clone();
        run_create(&opts).unwrap();
        let manifest = lee_manifiesto(&dest);
        assert!(manifest.interval.time_mapping.is_some());
        // SAI-114: the declared end is the sampled interval end
        // (worlds 30..53 read), not the identity shift 30 + 60.
        assert_eq!(manifest.interval.world_end, 54);
        let critical = manifest
            .keyframes
            .iter()
            .find(|k| k.role == "critical")
            .unwrap();
        assert_eq!(critical.local_frame, 30);
        assert_eq!(critical.world_frame, 42, "frozen world, not identity 60");
        let validation = run_validate(&dest, None).unwrap();
        assert!(validation.valid, "{validation:?}");
        // A keyframe whose world frame disagrees with the declared
        // mapping is still rejected.
        let mut tampered: serde_json::Value =
            serde_json::from_slice(&fs::read(dest.join(MANIFEST_NAME)).unwrap()).unwrap();
        tampered["keyframes"][1]["world_frame"] = serde_json::json!(60);
        fs::write(
            dest.join(MANIFEST_NAME),
            serde_json::to_string(&tampered).unwrap(),
        )
        .unwrap();
        let validation = run_validate(&dest, None).unwrap();
        assert!(!validation.valid, "{validation:?}");
        assert!(
            validation
                .errors
                .iter()
                .any(|e| e.code == KEYFRAME_OUT_OF_RANGE)
        );
    }

    /// SAI-114: the regenerated bullet-time B package declares the
    /// sampled end (84, one past world 83) and validates; a mapping
    /// with a gap no keyframe samples is rejected before keyframes,
    /// and a stale identity end asks for regeneration.
    #[test]
    fn sai114_bullet_package_declares_sampled_end_and_rejects_gapped_mapping() {
        let dir = tmpdir("bullet");
        let store = dir.join("store");
        let doc = r#"{
          "version": 1, "film": "sai114", "fps": 24, "subject": "probe",
          "shots": [
            {"id": "A", "start": 0, "end": 48, "world_origin": 0, "camera_end_cm": 200},
            {"id": "B", "start": 48, "end": 120, "world_origin": 48, "camera_end_cm": 400,
             "time_mapping": {"interpolation": "hold", "segments": [
               {"local_start": 0, "local_end": 72, "rate": {"numerator": 1, "denominator": 2}, "world_at_start": 48}]}}
          ]}"#;
        let mapped_film = dir.join("film-bullet.json");
        fs::write(&mapped_film, doc).unwrap();
        let mut opts = opciones(dir.join("paquete"), SourceKind::Original, store);
        opts.film_path = mapped_film.to_string_lossy().into_owned();
        let dest = opts.dest.clone();
        run_create(&opts).unwrap();
        let manifest = lee_manifiesto(&dest);
        assert_eq!(manifest.interval.frames, 72);
        assert_eq!(manifest.interval.world_end, 84, "sampled end, not 120");
        let worlds: Vec<u32> = manifest.keyframes.iter().map(|k| k.world_frame).collect();
        assert_eq!(worlds, [48, 66, 83]);
        let validation = run_validate(&dest, None).unwrap();
        assert!(validation.valid, "{validation:?}");

        // Gap at local 11, keyframes untouched: the selected samples
        // still read their declared worlds, yet the clock is broken.
        let mut tampered: serde_json::Value =
            serde_json::from_slice(&fs::read(dest.join(MANIFEST_NAME)).unwrap()).unwrap();
        tampered["interval"]["time_mapping"]["segments"] = serde_json::json!([
            {"local_start": 0, "local_end": 11, "rate": {"numerator": 1, "denominator": 2}, "world_at_start": 48},
            {"local_start": 12, "local_end": 72, "rate": {"numerator": 1, "denominator": 2}, "world_at_start": 54}
        ]);
        fs::write(
            dest.join(MANIFEST_NAME),
            serde_json::to_string(&tampered).unwrap(),
        )
        .unwrap();
        let validation = run_validate(&dest, None).unwrap();
        assert!(!validation.valid, "{validation:?}");
        assert!(
            validation
                .errors
                .iter()
                .any(|e| e.code == INVALID_TIME_MAPPING),
            "{validation:?}"
        );
        assert!(
            validation
                .errors
                .iter()
                .any(|e| e.message.contains("regenerate")),
            "{validation:?}"
        );

        // Stale identity end (the pre-SAI-114 declaration) on an
        // otherwise valid mapping: rejected, regeneration named.
        let mut tampered: serde_json::Value =
            serde_json::from_slice(&fs::read(dest.join(MANIFEST_NAME)).unwrap()).unwrap();
        tampered["interval"]["time_mapping"]["segments"] = serde_json::json!([
            {"local_start": 0, "local_end": 72, "rate": {"numerator": 1, "denominator": 2}, "world_at_start": 48}
        ]);
        tampered["interval"]["world_end"] = serde_json::json!(120);
        fs::write(
            dest.join(MANIFEST_NAME),
            serde_json::to_string(&tampered).unwrap(),
        )
        .unwrap();
        let validation = run_validate(&dest, None).unwrap();
        assert!(!validation.valid, "{validation:?}");
        assert!(
            validation
                .errors
                .iter()
                .any(|e| e.code == INVALID_MANIFEST && e.message.contains("regenerate")),
            "{validation:?}"
        );
    }

    #[test]
    fn the_accepted_take_is_packaged_as_approved() {
        let dir = tmpdir("aprobada");
        let store = dir.join("store");
        let film = film::load(&film_path()).unwrap();
        let accept =
            takes::accept(&film, &parche_500(), "B", &[400, 500, 550, 900], &store).unwrap();
        let dest = dir.join("paquete");
        let report = run_create(&opciones(
            dest.clone(),
            SourceKind::Take(accept.take_id.to_string()),
            store.clone(),
        ))
        .unwrap();
        assert_eq!(report.status, "aprobada");
        assert_eq!(report.take_id.as_deref(), Some(accept.take_id.as_str()));
        let manifest = lee_manifiesto(&dest);
        assert_eq!(manifest.status, "aprobada");
        assert_eq!(manifest.take_id.as_deref(), Some(accept.take_id.as_str()));
        assert_eq!(manifest.camera.end_cm, 500);
        assert_eq!(manifest.camera.base_end_cm, 400);
        assert_eq!(
            manifest.take_file_blake3.as_ref().map(|h| h.len()),
            Some(64)
        );
        assert!(manifest.patch.is_some());
        assert!(run_validate(&dest, None).unwrap().valid);
    }

    #[test]
    fn the_unaccepted_patch_is_only_a_rehearsal() {
        let dir = tmpdir("parche");
        let patch_path = dir.join("parche.json");
        fs::write(&patch_path, serde_json::to_string(&parche_500()).unwrap()).unwrap();
        let dest = dir.join("paquete");
        let report = run_create(&opciones(
            dest.clone(),
            SourceKind::Patch {
                patch_path,
                authorized_ends_cm: vec![400, 500, 550, 900],
            },
            dir.join("store"),
        ))
        .unwrap();
        assert_eq!(report.status, "ensayo");
        assert_eq!(report.take_id, None);
        let manifest = lee_manifiesto(&dest);
        assert_eq!(manifest.status, "ensayo");
        assert_eq!(manifest.provenance.source_kind, "patch");
        assert_eq!(manifest.camera.end_cm, 500);
        assert!(manifest.patch.is_some());
        assert!(run_validate(&dest, None).unwrap().valid);
    }

    #[test]
    fn an_altered_fingerprint_invalidates_the_package() {
        let dir = tmpdir("huella");
        let dest = dir.join("paquete");
        run_create(&opciones(
            dest.clone(),
            SourceKind::Original,
            dir.join("store"),
        ))
        .unwrap();
        let measures = dest.join(MEASURES_NAME);
        let mut bytes = fs::read(&measures).unwrap();
        bytes[0] ^= 0xff;
        fs::write(&measures, &bytes).unwrap();
        let validation = run_validate(&dest, None).unwrap();
        assert!(
            !validation.valid && !validation.integrity_valid,
            "{validation:?}"
        );
        assert!(
            validation.errors.iter().any(|e| e.code == HASH_MISMATCH),
            "{validation:?}"
        );
    }

    #[test]
    fn a_path_outside_the_package_invalidates_the_package() {
        let dir = tmpdir("ruta");
        let dest = dir.join("paquete");
        run_create(&opciones(
            dest.clone(),
            SourceKind::Original,
            dir.join("store"),
        ))
        .unwrap();
        let path = dest.join(MANIFEST_NAME);
        let mut value: serde_json::Value =
            serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        value["files"][0]["path"] = serde_json::json!("../fuera.mp4");
        fs::write(&path, serde_json::to_string_pretty(&value).unwrap()).unwrap();
        let validation = run_validate(&dest, None).unwrap();
        assert!(
            !validation.valid && !validation.integrity_valid,
            "{validation:?}"
        );
        assert!(
            validation
                .errors
                .iter()
                .any(|e| e.code == PATH_OUTSIDE_PACKAGE),
            "{validation:?}"
        );
    }

    #[test]
    fn a_different_expected_revision_rejects_and_an_absent_one_does_not_verify() {
        let dir = tmpdir("revision");
        let dest = dir.join("paquete");
        let report = run_create(&opciones(
            dest.clone(),
            SourceKind::Original,
            dir.join("store"),
        ))
        .unwrap();
        let wrong = "0".repeat(64);
        let validation = run_validate(&dest, Some(&wrong)).unwrap();
        assert!(!validation.valid, "{validation:?}");
        assert!(validation.integrity_valid, "{validation:?}");
        assert_eq!(validation.freshness, "mismatch");
        assert_eq!(
            validation.expected_revision.as_deref(),
            Some(wrong.as_str())
        );
        // On creation: no directory and a clear error.
        let blocked = dir.join("bloqueado");
        let mut opts = opciones(blocked.clone(), SourceKind::Original, dir.join("store"));
        opts.expected_revision = Some(wrong.clone());
        let err = run_create(&opts).unwrap_err();
        assert_eq!(err.code, REVISION_MISMATCH);
        assert!(!blocked.exists());
        let _ = report;
    }

    #[test]
    fn an_occupied_destination_is_rejected_without_touching_it() {
        let dir = tmpdir("ocupado");
        let dest = dir.join("paquete");
        fs::create_dir_all(&dest).unwrap();
        fs::write(dest.join("previo.txt"), b"no tocar").unwrap();
        let err = run_create(&opciones(
            dest.clone(),
            SourceKind::Original,
            dir.join("store"),
        ))
        .unwrap_err();
        assert_eq!(err.code, DESTINATION_EXISTS);
        assert_eq!(fs::read(dest.join("previo.txt")).unwrap(), b"no tocar");
    }
}
