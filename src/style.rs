//! Declared visual aspect without advancing the revelation (SAI-029):
//! local references of style, scene and subject assigned to shots.
//!
//! The operator declares an image catalog (identity by relative path
//! and content hash, declared provenance, role,
//! declared instant in the montage clock, classification and
//! elements that must be preserved) and assignments to shots or ranges.
//! No classification is inferred from the file name: what is not
//! declared is "unclassified" and stays marked for review.
//!
//! The revelation boundary is the same as the blind package's (SAI-017):
//! a cut aligned with a shot boundary of the montage clock
//! (F576 by default in El paso, end of S08 and start of S09). Here it is
//! checked with the public `Film::locate` surface, without duplicating
//! clocks: a reference post-revelation —by declared instant
//! at or after the cut, or by declared revealing classification—
//! is marked POST-REVELATION in the preview
//! and cannot be attached to a destination starting before the cut.
//!
//! "Sending" in this task is attaching: it materializes a new style
//! manifest (never overwriting) where each take carries the hash
//! of its camera —intact when replacing references— and the hash of the
//! full take, which does include the attached references. Replacing
//! an image creates a new declaration and a new manifest; the
//! originals (rehearsal, declaration, images) are never written.
//! Reusing the `lab --compare` fingerprint approach (SAI-022),
//! comparing two manifests marks for re-review only the takes
//! whose hash changed and their pertinent joins.
use crate::film::{Film, Shot};
use crate::modulos::ensayo::Ensayo;
use crate::modulos::{Camera, MontajeError, camara_en, dibujar_con, resolver_en};
use crate::render::Apariencia;
use base64::{Engine, engine::general_purpose::STANDARD};
use jpeg_encoder::{ColorType, Encoder};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::error::Error;
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

/// Identifier of the style declaration schema.
#[allow(dead_code)]
pub const SCHEMA: &str = "saiakera.estilo.v1";
/// Identifier of the attached style manifest schema.
pub const MANIFEST_SCHEMA: &str = "saiakera.estilo-manifest.v1";

/// The destination already exists and is not touched.
pub const DESTINATION_EXISTS: &str = "destination_exists";
/// The arguments are not usable.
pub const INVALID_ARGUMENT: &str = "invalid_argument";
/// The style declaration does not match the contract.
pub const INVALID_DECLARATION: &str = "invalid_declaration";
/// Two references or assignments declare the same identifier.
pub const DUPLICATE_ID: &str = "duplicate_id";
/// The assignment names a shot the montage does not declare.
pub const UNKNOWN_SHOT: &str = "unknown_shot";
/// The assignment names an undeclared reference.
pub const UNKNOWN_REFERENCE: &str = "unknown_reference";
/// The temporal scope is empty or leaves the montage.
pub const INVALID_SCOPE: &str = "invalid_scope";
/// The declared image of a reference cannot be read.
pub const MISSING_IMAGE: &str = "missing_image";
/// The cut does not coincide with a shot boundary of the montage.
pub const CUT_NOT_ALIGNED: &str = "cut_not_aligned";
/// A post-revelation reference is attached before the cut.
pub const SPOILER_ATTACHMENT: &str = "spoiler_attachment";
/// I/O failure when publishing the report or the manifest.
pub const IO_ERROR: &str = "io_error";

/// Style error with stable code, message and path of the datum.
#[derive(Debug, Clone)]
pub struct StyleError {
    /// Stable code, readable without interpreting human text.
    pub code: &'static str,
    /// Explanation for the person reading the error.
    pub message: String,
    /// Path of the failing datum, like `referencias[1].id` (published v1 path).
    pub path: Option<String>,
}
impl StyleError {
    fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            path: None,
        }
    }
    fn with_path(code: &'static str, message: impl Into<String>, path: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            path: Some(path.into()),
        }
    }
    fn from_assembly(e: &MontajeError) -> Self {
        Self {
            code: IO_ERROR,
            message: e.message.clone(),
            path: e.path.clone(),
        }
    }
}
impl fmt::Display for StyleError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.path {
            Some(p) => write!(f, "{}: {} ({})", self.code, self.message, p),
            None => write!(f, "{}: {}", self.code, self.message),
        }
    }
}
impl Error for StyleError {}
impl Serialize for StyleError {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        #[derive(Serialize)]
        struct Body<'a> {
            error: Detail<'a>,
        }
        #[derive(Serialize)]
        struct Detail<'a> {
            code: &'a str,
            message: &'a str,
            path: Option<&'a str>,
        }
        Body {
            error: Detail {
                code: self.code,
                message: &self.message,
                path: self.path.as_deref(),
            },
        }
        .serialize(serializer)
    }
}

/// Declared role of a reference image.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    /// General visual aspect of the shot or range.
    #[serde(rename = "estilo", alias = "style")]
    Style,
    /// The scene where the action takes place.
    #[serde(rename = "escena", alias = "scene")]
    Scene,
    /// The subject of the action.
    #[serde(rename = "sujeto", alias = "subject")]
    Subject,
}
impl Role {
    /// Stable name of the role, for the report (published v1 value).
    pub fn name(self) -> &'static str {
        match self {
            Role::Style => "estilo",
            Role::Scene => "escena",
            Role::Subject => "sujeto",
        }
    }
}

/// Declared classification of a reference regarding the revelation.
///
/// Absence of declaration is `Unclassified`: it is never inferred from the
/// file name nor from the shot it is assigned to.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Classification {
    /// Declared revealing: its content belongs to the revelation or
    /// to what comes after.
    #[serde(rename = "reveladora", alias = "revealing")]
    Revealing,
    /// Declared non-revealing: it does not contain what the revelation hides.
    #[serde(rename = "no_reveladora", alias = "non_revealing")]
    NonRevealing,
    /// Undeclared: it is attached marked for review only.
    #[default]
    #[serde(rename = "sin_clasificar", alias = "unclassified")]
    Unclassified,
}
impl Classification {
    /// Stable name of the classification, for the report (published v1 value).
    pub fn name(self) -> &'static str {
        match self {
            Classification::Revealing => "reveladora",
            Classification::NonRevealing => "no_reveladora",
            Classification::Unclassified => "sin_clasificar",
        }
    }
}

/// A local image declared as an aspect reference.
///
/// `image` is declared with a path relative to the declaration's
/// directory; the content identity is the Blake3 hash of its
/// bytes, computed when resolving it, never declared by hand nor derived
/// from the name.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DeclaredReference {
    /// Unique identifier of the reference in this declaration.
    pub id: String,
    /// Relative local path of the image, next to the declaration.
    #[serde(rename = "imagen", alias = "image")]
    pub image: String,
    /// Provenance declared by the operator: where the image comes from.
    #[serde(rename = "procedencia", alias = "provenance")]
    pub provenance: String,
    /// Role of the image: style, scene or subject (published v1 values).
    #[serde(rename = "rol", alias = "role")]
    pub role: Role,
    /// Declared instant of the image in the montage clock, if the
    /// operator knows it. Absent: unknown, not guessed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[serde(rename = "instante_frame", alias = "frame_instant")]
    pub frame_instant: Option<u32>,
    /// Classification declared regarding the revelation. Undeclared:
    /// unclassified, for review.
    #[serde(default, skip_serializing_if = "is_unclassified")]
    #[serde(rename = "clasificacion", alias = "classification")]
    pub classification: Classification,
    /// Elements the reference must preserve, declared by the
    /// operator (“the position of the sphere”, “the horizon”…). The
    /// preview and the manifest always show them: no attachment
    /// may lose them silently.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[serde(rename = "conservar", alias = "preserve")]
    pub preserve: Vec<String>,
}
fn is_unclassified(c: &Classification) -> bool {
    *c == Classification::Unclassified
}

/// Declared temporal scope of an assignment.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "tipo", rename_all = "snake_case", deny_unknown_fields)]
pub enum DeclaredScope {
    /// A single shot of the montage.
    #[serde(rename = "plano", alias = "shot")]
    Shot {
        /// Identifier of the shot.
        #[serde(rename = "plano", alias = "shot")]
        shot: String,
    },
    /// Range of shots, both inclusive, in montage order.
    #[serde(rename = "rango_planos", alias = "shot_range")]
    ShotRange {
        /// First shot of the range.
        #[serde(rename = "desde", alias = "from")]
        from: String,
        /// Last shot of the range, inclusive.
        #[serde(rename = "hasta", alias = "to")]
        to: String,
    },
    /// Frame interval of the montage clock, `[from, to)`.
    #[serde(rename = "fotogramas", alias = "frames")]
    Frames {
        /// First frame, inclusive.
        #[serde(rename = "desde", alias = "from")]
        from: u32,
        /// Frame after the last, exclusive.
        #[serde(rename = "hasta", alias = "to")]
        to: u32,
    },
}

/// Declared attachment: a catalog reference to a scope.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DeclaredAssignment {
    /// Identifier of the declared reference.
    #[serde(rename = "referencia", alias = "reference")]
    pub reference: String,
    /// Where the reference will be applied.
    #[serde(rename = "alcance", alias = "scope")]
    pub scope: DeclaredScope,
}

/// Style/aspect declaration of a project: catalog of
/// local references and assignments to shots or ranges. The operator
/// declares it; this module only resolves, marks and attaches it.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Declaration {
    /// Version of the declaration schema.
    pub version: u8,
    /// Declared name of the style project, if it is to be named.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[serde(rename = "nombre", alias = "name")]
    pub name: Option<String>,
    /// Catalog of reference images.
    #[serde(default)]
    #[serde(rename = "referencias", alias = "references")]
    pub references: Vec<DeclaredReference>,
    /// Assignments of references to montage scopes.
    #[serde(default)]
    #[serde(rename = "asignaciones", alias = "assignments")]
    pub assignments: Vec<DeclaredAssignment>,
}

/// Resolved reference: the declaration plus its content identity
/// and the marks derived only from the declared. It is what is
/// serialized in reports and manifests: declared relative path,
/// never an absolute machine path.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ResolvedReference {
    /// Declared identifier of the reference.
    pub id: String,
    /// Declared relative path of the image.
    #[serde(rename = "imagen", alias = "image")]
    pub image: String,
    /// Blake3 hash of the image content, when resolving it.
    pub hash: String,
    /// Provenance declared by the operator.
    #[serde(rename = "procedencia", alias = "provenance")]
    pub provenance: String,
    /// Declared role.
    #[serde(rename = "rol", alias = "role")]
    pub role: Role,
    /// Declared instant in the montage clock, if declared.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[serde(rename = "instante_frame", alias = "frame_instant")]
    pub frame_instant: Option<u32>,
    /// Declared classification; undeclared, `sin_clasificar` (published v1 value).
    #[serde(rename = "clasificacion", alias = "classification")]
    pub classification: Classification,
    /// Elements it must preserve, declared by the operator.
    #[serde(rename = "conservar", alias = "preserve")]
    pub preserve: Vec<String>,
    /// Post-revelation by the declared: instant at or after
    /// the cut, or revealing classification. Never by the name.
    #[serde(rename = "posterior_a_revelacion", alias = "post_revelation")]
    pub post_revelation: bool,
    /// Readable reason of the post mark, if there is one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[serde(rename = "motivo_posterior", alias = "post_revelation_reason")]
    pub post_revelation_reason: Option<String>,
    /// Unclassified: requires human review before being trusted.
    #[serde(rename = "requiere_revision", alias = "requires_review")]
    pub requires_review: bool,
    /// Readable reason of the review, if there is one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[serde(rename = "motivo_revision", alias = "review_reason")]
    pub review_reason: Option<String>,
}

/// Scope of an assignment already resolved in the montage clock.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ResolvedScope {
    /// First frame of the scope, inclusive.
    #[serde(rename = "desde", alias = "from")]
    pub from: u32,
    /// Frame after the last, exclusive.
    #[serde(rename = "hasta", alias = "to")]
    pub to: u32,
    /// Readable description of the declared and resolved scope.
    #[serde(rename = "descripcion", alias = "description")]
    pub description: String,
}

/// Reference attached to a scope, as it enters a take and the
/// manifest. `state` is `adjunta` or `para_revision` (unclassified,
/// published v1 values): a reference for review is never presented as
/// clean.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AttachedReference {
    /// Referencia resuelta completa.
    #[serde(flatten)]
    pub reference: ResolvedReference,
    /// Alcance resuelto de esta asignación.
    #[serde(rename = "alcance", alias = "scope")]
    pub scope: ResolvedScope,
    /// `adjunta` o `para_revision`.
    #[serde(rename = "estado", alias = "state")]
    pub state: String,
}

/// Style take of a shot: its intact camera and the references
/// attached to that shot. The take hash includes both; the camera
/// hash, only the camera declared in the rehearsal.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct StyleTake {
    /// Identifier of the shot.
    #[serde(rename = "plano", alias = "shot")]
    pub shot: String,
    /// First output frame.
    pub start: u32,
    /// Last output frame, exclusive.
    pub end: u32,
    /// Frames of the shot.
    pub frames: u32,
    /// World frame where it starts.
    pub world_origin: u32,
    /// Hash of the shot camera (interval and camera declaration
    /// in the rehearsal). Replacing references does not touch it.
    #[serde(rename = "huella_camara", alias = "camera_hash")]
    pub camera_hash: String,
    /// Hash of the full take: shot, camera and attached
    /// references (content, role, classification, state and elements
    /// to preserve).
    #[serde(rename = "huella_toma", alias = "take_hash")]
    pub take_hash: String,
    /// References whose scope overlaps this shot.
    #[serde(rename = "referencias", alias = "references")]
    pub references: Vec<AttachedReference>,
    /// `vigente` or `requiere_revision` (published v1 values) if any attached one is.
    #[serde(rename = "estado", alias = "state")]
    pub state: String,
}

/// Join between two consecutive shots of the montage.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct StyleJoin {
    /// Previous shot.
    #[serde(rename = "desde", alias = "from")]
    pub from: String,
    /// Next shot.
    #[serde(rename = "hasta", alias = "to")]
    pub to: String,
}

/// Style manifest: the materialized attachment of a declaration
/// on a rehearsal. It is written to a new destination and overwrites
/// nothing; replacing means publishing another manifest.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct StyleManifest {
    /// Schema of the manifest.
    pub schema: String,
    /// Version of the manifest this code writes and accepts.
    pub version: u8,
    /// Identifier of the source rehearsal.
    #[serde(rename = "ensayo", alias = "rehearsal")]
    pub rehearsal: String,
    /// Identifier of the montage film.
    #[serde(rename = "pelicula", alias = "film")]
    pub film: String,
    /// Revelation cut in the montage clock.
    #[serde(rename = "corte", alias = "cut")]
    pub cut: u32,
    /// Shot starting at the cut: that of the revelation.
    #[serde(rename = "plano_revelacion", alias = "revelation_shot")]
    pub revelation_shot: String,
    /// Catalog of resolved references of the declaration.
    #[serde(rename = "referencias", alias = "references")]
    pub references: Vec<ResolvedReference>,
    /// One take per shot of the montage, with or without references.
    #[serde(rename = "tomas", alias = "takes")]
    pub takes: Vec<StyleTake>,
    /// Joins between consecutive shots.
    #[serde(rename = "uniones", alias = "joins")]
    pub joins: Vec<StyleJoin>,
}

/// Resolved context of a declaration: catalog with local paths
/// (never serialized) and assignments with already resolved scope.
struct Context {
    catalog: Vec<(ResolvedReference, PathBuf)>,
    assignments: Vec<AttachedReference>,
}

fn valid_identifier(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 48
        && id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
}

/// Checks the cut in the montage clock, with the same rule as the
/// blind package (SAI-017): boundary between two shots, via `locate`.
/// Returns the identifier of the shot starting at the cut.
fn check_cut(film: &Film, cut: u32) -> Result<String, StyleError> {
    let frames = film.frames();
    if cut == 0 || cut >= frames {
        return Err(StyleError::new(
            INVALID_ARGUMENT,
            format!(
                "Cut {cut} does not split the montage of {frames} frames: \
                 the revelation needs frames before and after"
            ),
        ));
    }
    let before = film.locate(cut - 1).map_err(|e| {
        StyleError::new(
            INVALID_DECLARATION,
            format!("The montage cannot be located: {e}"),
        )
    })?;
    let after = film.locate(cut).map_err(|e| {
        StyleError::new(
            INVALID_DECLARATION,
            format!("The montage cannot be located: {e}"),
        )
    })?;
    if before.shot.end != cut || after.shot.start != cut {
        return Err(StyleError::new(
            CUT_NOT_ALIGNED,
            format!(
                "Cut F{cut} falls inside a shot: the previous shot \
                 runs until F{} and the next starts at F{}; the boundary of \
                 revelation must end exactly at a boundary",
                before.shot.end, after.shot.start
            ),
        ));
    }
    Ok(after.shot.id.to_string())
}

fn shot_by_id<'a>(film: &'a Film, id: &str, path: &str) -> Result<&'a Shot, StyleError> {
    film.shots.iter().find(|s| s.id == id).ok_or_else(|| {
        StyleError::with_path(
            UNKNOWN_SHOT,
            format!("The montage does not declare shot {id}"),
            path.to_string(),
        )
    })
}

fn resolve_scope(
    film: &Film,
    scope: &DeclaredScope,
    path: &str,
) -> Result<ResolvedScope, StyleError> {
    match scope {
        DeclaredScope::Shot { shot } => {
            let s = shot_by_id(film, shot, &format!("{path}.plano"))?;
            Ok(ResolvedScope {
                from: s.start,
                to: s.end,
                description: format!("shot {shot} [F{}, F{})", s.start, s.end),
            })
        }
        DeclaredScope::ShotRange { from, to } => {
            let i = film
                .shots
                .iter()
                .position(|s| s.id == *from)
                .ok_or_else(|| {
                    StyleError::with_path(
                        UNKNOWN_SHOT,
                        format!("The montage does not declare shot {from}"),
                        format!("{path}.desde"),
                    )
                })?;
            let j = film.shots.iter().position(|s| s.id == *to).ok_or_else(|| {
                StyleError::with_path(
                    UNKNOWN_SHOT,
                    format!("The montage does not declare shot {to}"),
                    format!("{path}.hasta"),
                )
            })?;
            if j < i {
                return Err(StyleError::with_path(
                    INVALID_SCOPE,
                    format!("Range {from}..{to} goes backwards in the montage"),
                    path.to_string(),
                ));
            }
            Ok(ResolvedScope {
                from: film.shots[i].start,
                to: film.shots[j].end,
                description: format!(
                    "shots {from}..{to} [F{}, F{})",
                    film.shots[i].start, film.shots[j].end
                ),
            })
        }
        DeclaredScope::Frames { from, to } => {
            let frames = film.frames();
            if from >= to || *to > frames {
                return Err(StyleError::with_path(
                    INVALID_SCOPE,
                    format!(
                        "Interval [F{from}, F{to}) is empty or leaves the \
                         montage of {frames} frames"
                    ),
                    path.to_string(),
                ));
            }
            Ok(ResolvedScope {
                from: *from,
                to: *to,
                description: format!("frames [F{from}, F{to})"),
            })
        }
    }
}

/// Resolves the declaration against the montage: identity of each
/// image by its content, post-revelation and review marks
/// derived only from the declared, and scopes in frames.
fn resolve(
    declaration: &Declaration,
    dir: &Path,
    film: &Film,
    cut: u32,
) -> Result<Context, StyleError> {
    if declaration.version != 1 {
        return Err(StyleError::with_path(
            INVALID_DECLARATION,
            "Only version 1 of the style declaration is admitted",
            "version",
        ));
    }
    let frames = film.frames();
    let mut catalog: Vec<(ResolvedReference, PathBuf)> = Vec::new();
    let mut by_id: BTreeMap<String, ResolvedReference> = BTreeMap::new();
    for (i, ref_decl) in declaration.references.iter().enumerate() {
        let base = format!("referencias[{i}]");
        if !valid_identifier(&ref_decl.id) {
            return Err(StyleError::with_path(
                INVALID_DECLARATION,
                format!("Incorrect reference identifier: {}", ref_decl.id),
                format!("{base}.id"),
            ));
        }
        if by_id.contains_key(&ref_decl.id) {
            return Err(StyleError::with_path(
                DUPLICATE_ID,
                format!("Reference {} is duplicated", ref_decl.id),
                format!("{base}.id"),
            ));
        }
        if ref_decl.provenance.trim().is_empty() {
            return Err(StyleError::with_path(
                INVALID_DECLARATION,
                format!("Reference {} does not declare its provenance", ref_decl.id),
                format!("{base}.procedencia"),
            ));
        }
        let image_path = Path::new(&ref_decl.image);
        if ref_decl.image.trim().is_empty() || image_path.is_absolute() {
            return Err(StyleError::with_path(
                INVALID_DECLARATION,
                format!(
                    "The image of {} must be declared with a path relative to the \
                     project or package, not {:?}",
                    ref_decl.id, ref_decl.image
                ),
                format!("{base}.imagen"),
            ));
        }
        if let Some(instant) = ref_decl.frame_instant
            && instant >= frames
        {
            return Err(StyleError::with_path(
                INVALID_DECLARATION,
                format!(
                    "Instant F{instant} of {} leaves the montage of \
                     {frames} fotogramas",
                    ref_decl.id
                ),
                format!("{base}.instante_frame"),
            ));
        }
        for (k, element) in ref_decl.preserve.iter().enumerate() {
            if element.trim().is_empty() {
                return Err(StyleError::with_path(
                    INVALID_DECLARATION,
                    format!("The preserve element of {} cannot be empty", ref_decl.id),
                    format!("{base}.conservar[{k}]"),
                ));
            }
        }
        let local_path = dir.join(image_path);
        let bytes = fs::read(&local_path).map_err(|e| {
            StyleError::with_path(
                MISSING_IMAGE,
                format!(
                    "Cannot read the declared image of {} at {:?}: {e}",
                    ref_decl.id, ref_decl.image
                ),
                format!("{base}.imagen"),
            )
        })?;
        let hash = blake3::hash(&bytes).to_hex().to_string();
        let by_instant = ref_decl.frame_instant.is_some_and(|f| f >= cut);
        let by_classification = ref_decl.classification == Classification::Revealing;
        let post_revelation = by_instant || by_classification;
        let post_revelation_reason = if by_instant && by_classification {
            Some(format!(
                "declared instant F{} at or after cut F{cut} and \
                 declared revealing classification",
                ref_decl.frame_instant.unwrap_or(cut)
            ))
        } else if by_instant {
            Some(format!(
                "declared instant F{} at or after cut F{cut}",
                ref_decl.frame_instant.unwrap_or(cut)
            ))
        } else if by_classification {
            Some("declared revealing classification".to_string())
        } else {
            None
        };
        let requires_review = ref_decl.classification == Classification::Unclassified;
        let resolved_ref = ResolvedReference {
            id: ref_decl.id.clone(),
            image: ref_decl.image.clone(),
            hash,
            provenance: ref_decl.provenance.clone(),
            role: ref_decl.role,
            frame_instant: ref_decl.frame_instant,
            classification: ref_decl.classification,
            preserve: ref_decl.preserve.clone(),
            post_revelation: post_revelation,
            post_revelation_reason,
            requires_review,
            review_reason: requires_review.then(|| {
                format!(
                    "unclassified: the operator must declare whether it reveals \
                     content at or after F{cut}; it is not inferred from the name"
                )
            }),
        };
        by_id.insert(resolved_ref.id.clone(), resolved_ref.clone());
        catalog.push((resolved_ref, local_path));
    }
    let mut assignments: Vec<AttachedReference> = Vec::new();
    let mut views: BTreeSet<(String, u32, u32)> = BTreeSet::new();
    for (i, assignment) in declaration.assignments.iter().enumerate() {
        let base = format!("asignaciones[{i}]");
        let reference = by_id.get(&assignment.reference).ok_or_else(|| {
            StyleError::with_path(
                UNKNOWN_REFERENCE,
                format!(
                    "The assignment names undeclared reference {}",
                    assignment.reference
                ),
                format!("{base}.referencia"),
            )
        })?;
        let scope = resolve_scope(film, &assignment.scope, &format!("{base}.alcance"))?;
        if !views.insert((assignment.reference.clone(), scope.from, scope.to)) {
            return Err(StyleError::with_path(
                DUPLICATE_ID,
                format!(
                    "Reference {} is already assigned to {}",
                    assignment.reference, scope.description
                ),
                base.clone(),
            ));
        }
        assignments.push(AttachedReference {
            reference: reference.clone(),
            state: if reference.requires_review {
                "para_revision".to_string()
            } else {
                "adjunta".to_string()
            },
            scope,
        });
    }
    Ok(Context {
        catalog,
        assignments,
    })
}

/// Anti-spoiler guard (AC2): a post-revelation reference by the
/// declared does not attach to a destination that starts before
/// the cut. The error names the reference and the destination;
/// no manifest at all is published.
fn check_guard(ctx: &Context, cut: u32) -> Result<(), StyleError> {
    for attached in &ctx.assignments {
        let r = &attached.reference;
        if r.post_revelation && attached.scope.from < cut {
            return Err(StyleError::new(
                SPOILER_ATTACHMENT,
                format!(
                    "Reference {id} is post-revelation ({reason}) and does not \
                     attach to {destination}, which starts at F{from} before cut \
                     F{cut}: attaching it would advance the revelation",
                    id = r.id,
                    reason = r
                        .post_revelation_reason
                        .as_deref()
                        .unwrap_or("marked post-revelation"),
                    destination = attached.scope.description,
                    from = attached.scope.from,
                ),
            ));
        }
    }
    Ok(())
}

fn update_hash(h: &mut blake3::Hasher, bytes: &[u8]) {
    h.update(&(bytes.len() as u64).to_le_bytes());
    h.update(bytes);
}

/// Hash of the camera of a shot: interval, world origin and
/// camera declaration of the rehearsal. Replacing style references
/// does not touch it: it is the proof that the operator replaces without changing
/// the camera (AC2).
fn camera_hash(shot: &Shot, camera: &Camera) -> String {
    let mut h = blake3::Hasher::new();
    h.update(b"saiakera:estilo-camara:v1");
    h.update(shot.id.as_bytes());
    h.update(&shot.start.to_le_bytes());
    h.update(&shot.end.to_le_bytes());
    h.update(&shot.world_origin.to_le_bytes());
    let camera_bytes = serde_json::to_vec(camera).unwrap_or_default();
    update_hash(&mut h, &camera_bytes);
    h.finalize().to_hex().to_string()
}

/// Hash of the full take of a shot, with the SAI-022 approach:
/// the camera and each attached reference enter (content, role,
/// classification, state and elements to preserve), so without a
/// reference change the hash is kept and with substitution
/// it changes only where the reference is used.
fn take_hash(shot: &Shot, resolved_camera: &str, references: &[AttachedReference]) -> String {
    let mut h = blake3::Hasher::new();
    h.update(b"saiakera:estilo-toma:v1");
    h.update(shot.id.as_bytes());
    h.update(&shot.start.to_le_bytes());
    h.update(&shot.end.to_le_bytes());
    h.update(&shot.world_origin.to_le_bytes());
    update_hash(&mut h, resolved_camera.as_bytes());
    let mut sorted_ids: Vec<&AttachedReference> = references.iter().collect();
    sorted_ids
        .sort_by(|a, b| (a.scope.from, &a.reference.id).cmp(&(b.scope.from, &b.reference.id)));
    h.update(&(sorted_ids.len() as u64).to_le_bytes());
    for attached in sorted_ids {
        let r = &attached.reference;
        update_hash(&mut h, r.hash.as_bytes());
        update_hash(&mut h, r.role.name().as_bytes());
        update_hash(&mut h, r.classification.name().as_bytes());
        update_hash(&mut h, attached.state.as_bytes());
        h.update(&r.frame_instant.unwrap_or(u32::MAX).to_le_bytes());
        h.update(&(r.preserve.len() as u64).to_le_bytes());
        for element in &r.preserve {
            update_hash(&mut h, element.as_bytes());
        }
        h.update(&attached.scope.from.to_le_bytes());
        h.update(&attached.scope.to.to_le_bytes());
    }
    h.finalize().to_hex().to_string()
}

/// Manifest of an already resolved and guarded declaration: one take
/// per shot, with the references whose scope overlaps that shot.
fn manifest_from(doc: &Ensayo, ctx: &Context, cut: u32, revelation_shot: &str) -> StyleManifest {
    let film = &doc.pelicula;
    let mut takes = Vec::with_capacity(film.shots.len());
    for shot in &film.shots {
        let camera = &doc
            .camaras
            .iter()
            .find(|p| p.id == shot.id)
            .expect("validate guarantees the camera")
            .camera;
        let resolved_camera = camera_hash(shot, camera);
        let references: Vec<AttachedReference> = ctx
            .assignments
            .iter()
            .filter(|a| a.scope.from < shot.end && shot.start < a.scope.to)
            .cloned()
            .collect();
        let state = if references.iter().any(|a| a.reference.requires_review) {
            "requiere_revision".to_string()
        } else {
            "vigente".to_string()
        };
        let take = take_hash(shot, &resolved_camera, &references);
        takes.push(StyleTake {
            shot: shot.id.to_string(),
            start: shot.start,
            end: shot.end,
            frames: shot.end - shot.start,
            world_origin: shot.world_origin,
            camera_hash: resolved_camera,
            take_hash: take,
            references,
            state,
        });
    }
    StyleManifest {
        schema: MANIFEST_SCHEMA.to_string(),
        version: 1,
        rehearsal: doc.name.clone(),
        film: film.film.to_string(),
        cut,
        revelation_shot: revelation_shot.to_string(),
        references: ctx.catalog.iter().map(|(r, _)| r.clone()).collect(),
        takes,
        joins: film
            .shots
            .windows(2)
            .map(|pair| StyleJoin {
                from: pair[0].id.to_string(),
                to: pair[1].id.to_string(),
            })
            .collect(),
    }
}

/// Writes a JSON to a new destination, never over an existing one and
/// without leaving a partial if the write fails (SAI-040): the
/// content, already complete in memory, is published via
/// `crate::publish` (temporary file in the same directory + hard link).
fn write_new(destination: &Path, content: &[u8]) -> Result<(), StyleError> {
    if destination.exists() {
        return Err(StyleError::new(
            DESTINATION_EXISTS,
            format!("The destination already exists: {}", destination.display()),
        ));
    }
    crate::publish::publish_bytes(destination, content).map_err(|e| {
        if e.kind() == std::io::ErrorKind::AlreadyExists {
            StyleError::new(
                DESTINATION_EXISTS,
                format!("The destination already exists: {}", destination.display()),
            )
        } else {
            StyleError::new(
                IO_ERROR,
                format!("Cannot write {}: {e}", destination.display()),
            )
        }
    })
}

/// Reads the declaration from a file; images are resolved next to
/// it. Returns the declaration directory to resolve them.
pub fn load_declaration(path: &Path) -> Result<(Declaration, PathBuf), StyleError> {
    let bytes = fs::read(path).map_err(|e| {
        StyleError::new(
            INVALID_DECLARATION,
            format!("Cannot read the declaration {}: {e}", path.display()),
        )
    })?;
    let declaration: Declaration = serde_json::from_slice(&bytes).map_err(|e| {
        StyleError::new(
            INVALID_DECLARATION,
            format!(
                "Declaration {} does not match the contract: {e}",
                path.display()
            ),
        )
    })?;
    let dir = path
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."));
    Ok((declaration, dir))
}

/// Validates the rehearsal, resolves the declaration and the cut, and returns
/// the context next to the identifier of the revelation shot.
fn prepare(
    doc: &Ensayo,
    declaration: &Declaration,
    dir: &Path,
    cut: u32,
) -> Result<(Context, String), StyleError> {
    doc.validar().map_err(|e| StyleError::from_assembly(&e))?;
    let revelation_shot = check_cut(&doc.pelicula, cut)?;
    let ctx = resolve(declaration, dir, &doc.pelicula, cut)?;
    Ok((ctx, revelation_shot))
}

/// Attaches the declaration to the rehearsal (AC2/AC3) and publishes the manifest
/// to a new destination. The anti-spoiler guard is checked before
/// writing anything: if rejected, there is no manifest and no
/// reference stays attached. An unclassified reference is
/// attached marked `para_revision`, never as clean. The rehearsal, the
/// declaration and the images are not written.
pub fn attach(
    doc: &Ensayo,
    declaration: &Declaration,
    dir: &Path,
    cut: u32,
    destination: &Path,
) -> Result<StyleManifest, StyleError> {
    let (ctx, revelation_shot) = prepare(doc, declaration, dir, cut)?;
    check_guard(&ctx, cut)?;
    let manifest = manifest_from(doc, &ctx, cut, &revelation_shot);
    let mut content = serde_json::to_vec_pretty(&manifest)
        .map_err(|e| StyleError::new(IO_ERROR, format!("Cannot serialize the manifest: {e}")))?;
    content.push(b'\n');
    write_new(destination, &content)?;
    Ok(manifest)
}

/// Reads a style manifest published by [`attach`].
pub fn load_manifest(path: &Path) -> Result<StyleManifest, StyleError> {
    let bytes = fs::read(path).map_err(|e| {
        StyleError::new(
            INVALID_ARGUMENT,
            format!("Cannot read the manifest {}: {e}", path.display()),
        )
    })?;
    let manifest: StyleManifest = serde_json::from_slice(&bytes).map_err(|e| {
        StyleError::new(
            INVALID_ARGUMENT,
            format!(
                "Manifest {} does not match the contract: {e}",
                path.display()
            ),
        )
    })?;
    if manifest.schema != MANIFEST_SCHEMA || manifest.version != 1 {
        return Err(StyleError::new(
            INVALID_ARGUMENT,
            format!(
                "Manifest {} declares {} v{} and expected \
                 {MANIFEST_SCHEMA} v1",
                path.display(),
                manifest.schema,
                manifest.version
            ),
        ));
    }
    Ok(manifest)
}

/// Comparison of a take between two manifests.
#[derive(Clone, Debug, Serialize)]
pub struct TakeCompare {
    /// Identifier of the shot.
    #[serde(rename = "plano", alias = "shot")]
    pub shot: String,
    /// Hash of the take in the previous manifest, if it existed.
    pub huella_toma_antes: Option<String>,
    /// Hash of the take in the following manifest, if it exists.
    pub huella_toma_despues: Option<String>,
    /// Camera hash before, if the shot existed.
    pub huella_camara_antes: Option<String>,
    /// Camera hash after, if the shot exists.
    pub huella_camara_despues: Option<String>,
    /// `unchanged`, `changed`, `added` or `removed`.
    #[serde(rename = "estado", alias = "state")]
    pub state: &'static str,
    /// Identical take hash: the take needs no re-review.
    pub reusable: bool,
    /// The camera hash did not change (or the shot is new).
    #[serde(rename = "camara_intacta", alias = "camera_intact")]
    pub camera_intact: bool,
}

/// Join affected between two manifests.
#[derive(Clone, Debug, Serialize)]
pub struct JoinCompare {
    /// Previous shot.
    #[serde(rename = "desde", alias = "from")]
    pub from: String,
    /// Next shot.
    #[serde(rename = "hasta", alias = "to")]
    pub to: String,
    /// Some end changed hash: it must be re-reviewed.
    #[serde(rename = "afectada", alias = "affected")]
    pub affected: bool,
}

/// Report of comparing two style manifests (AC3): which takes
/// and joins stay marked for re-review when replacing a
/// reference, and which cameras stay intact.
#[derive(Clone, Debug, Serialize)]
pub struct CompareReport {
    /// Identifier of the report schema.
    pub schema: &'static str,
    /// Identifier of the compared rehearsal.
    #[serde(rename = "ensayo", alias = "rehearsal")]
    pub rehearsal: String,
    /// Identifier of the compared film.
    #[serde(rename = "pelicula", alias = "film")]
    pub film: String,
    /// Revelation cut common to both manifests.
    #[serde(rename = "corte", alias = "cut")]
    pub cut: u32,
    /// Shot of the revelation.
    #[serde(rename = "plano_revelacion", alias = "revelation_shot")]
    pub revelation_shot: String,
    /// One row per shot of the union of both montages.
    #[serde(rename = "tomas", alias = "takes")]
    pub takes: Vec<TakeCompare>,
    /// Shots whose take changed, was added or was removed.
    pub affected_shots: Vec<String>,
    /// Joins with some affected end.
    pub affected_cuts: Vec<JoinCompare>,
    /// All joins, with their mark.
    #[serde(rename = "uniones", alias = "joins")]
    pub joins: Vec<JoinCompare>,
    /// Shots present in both whose camera hash did not change.
    #[serde(rename = "camaras_intactas", alias = "intact_cameras")]
    pub intact_cameras: Vec<String>,
    /// Readable summary of the selective invalidation.
    #[serde(rename = "resumen", alias = "summary")]
    pub summary: String,
}

/// Compares two manifests of the same rehearsal and montage. Only the
/// takes whose hash changed —because they use the replaced reference—
/// and their joins stay affected; the rest keep their hash (AC3).
pub fn compare(before: &StyleManifest, after: &StyleManifest) -> Result<CompareReport, StyleError> {
    if before.rehearsal != after.rehearsal || before.film != after.film {
        return Err(StyleError::new(
            INVALID_ARGUMENT,
            format!(
                "The manifests belong to different rehearsals or films \
                 ({} / {} frente a {} / {})",
                before.rehearsal, before.film, after.rehearsal, after.film
            ),
        ));
    }
    if before.cut != after.cut {
        return Err(StyleError::new(
            INVALID_ARGUMENT,
            format!(
                "The manifests declare different cuts (F{} versus F{}): \
                 the comparison would not mix two boundaries",
                before.cut, after.cut
            ),
        ));
    }
    let before_by_id: BTreeMap<&str, &StyleTake> =
        before.takes.iter().map(|t| (t.shot.as_str(), t)).collect();
    let after_by_id: BTreeMap<&str, &StyleTake> =
        after.takes.iter().map(|t| (t.shot.as_str(), t)).collect();
    let mut order: Vec<String> = Vec::new();
    for take in &after.takes {
        order.push(take.shot.clone());
    }
    for take in &before.takes {
        if !after_by_id.contains_key(take.shot.as_str()) {
            order.push(take.shot.clone());
        }
    }
    let mut takes = Vec::new();
    let mut affected_shots = Vec::new();
    let mut intact_cameras = Vec::new();
    for shot in &order {
        let (a, d) = (
            before_by_id.get(shot.as_str()),
            after_by_id.get(shot.as_str()),
        );
        let (state, reusable, camera_intact) = match (a, d) {
            (Some(a), Some(d)) => {
                let changed = a.take_hash != d.take_hash;
                let intact = a.camera_hash == d.camera_hash;
                if intact {
                    intact_cameras.push(shot.clone());
                }
                (
                    if changed { "changed" } else { "unchanged" },
                    !changed,
                    intact,
                )
            }
            (None, Some(_)) => ("added", false, true),
            (Some(_), None) => ("removed", false, false),
            (None, None) => unreachable!("the shot comes from one of the two"),
        };
        if !reusable {
            affected_shots.push(shot.clone());
        }
        takes.push(TakeCompare {
            shot: shot.clone(),
            huella_toma_antes: a.map(|t| t.take_hash.clone()),
            huella_toma_despues: d.map(|t| t.take_hash.clone()),
            huella_camara_antes: a.map(|t| t.camera_hash.clone()),
            huella_camara_despues: d.map(|t| t.camera_hash.clone()),
            state,
            reusable,
            camera_intact,
        });
    }
    let affected_set: BTreeSet<&str> = affected_shots.iter().map(String::as_str).collect();
    let mut joins = Vec::new();
    let mut affected_cuts = Vec::new();
    for pair in after.takes.windows(2) {
        let union = JoinCompare {
            from: pair[0].shot.clone(),
            to: pair[1].shot.clone(),
            affected: affected_set.contains(pair[0].shot.as_str())
                || affected_set.contains(pair[1].shot.as_str()),
        };
        if union.affected {
            affected_cuts.push(union.clone());
        }
        joins.push(union);
    }
    let summary = if affected_shots.is_empty() {
        "no take changed: every hash is kept".to_string()
    } else {
        format!(
            "re-review only takes [{}] and their affected joins [{}]; \
             the rest keep their hash and the camera of each compared \
             shot stays intact where declared",
            affected_shots.join(", "),
            affected_cuts
                .iter()
                .map(|u| format!("{}-{}", u.from, u.to))
                .collect::<Vec<_>>()
                .join(", ")
        )
    };
    Ok(CompareReport {
        schema: "saiakera.estilo-compare.v1",
        rehearsal: after.rehearsal.clone(),
        film: after.film.clone(),
        cut: after.cut,
        revelation_shot: after.revelation_shot.clone(),
        takes,
        affected_shots,
        affected_cuts,
        joins,
        intact_cameras,
        summary,
    })
}

/// Preview row of a shot (AC1): its real guide and the
/// assigned references overlapping the shot, with all the declared
/// fields of each.
#[derive(Clone, Debug, Serialize)]
pub struct PreviewRow {
    /// Identifier of the shot.
    #[serde(rename = "plano", alias = "shot")]
    pub shot: String,
    /// First frame of the shot.
    pub start: u32,
    /// Last frame of the shot, exclusive.
    pub end: u32,
    /// Montage frame whose image is the shown guide.
    #[serde(rename = "fotograma_muestra", alias = "sample_frame")]
    pub sample_frame: u32,
    /// References assigned to this shot, as they would be attached.
    #[serde(rename = "referencias", alias = "references")]
    pub references: Vec<AttachedReference>,
}

/// Structured report of the preview (AC1), published by
/// stdout next to the side-by-side HTML sheet.
#[derive(Clone, Debug, Serialize)]
pub struct PreviewReport {
    /// Identifier of the report schema.
    pub schema: &'static str,
    /// Identifier of the rehearsal.
    #[serde(rename = "ensayo", alias = "rehearsal")]
    pub rehearsal: String,
    /// Identifier of the montage film.
    #[serde(rename = "pelicula", alias = "film")]
    pub film: String,
    /// Revelation cut in the montage clock.
    #[serde(rename = "corte", alias = "cut")]
    pub cut: u32,
    /// Shot starting at the cut.
    #[serde(rename = "plano_revelacion", alias = "revelation_shot")]
    pub revelation_shot: String,
    /// One row per shot, in montage order.
    #[serde(rename = "filas", alias = "rows")]
    pub rows: Vec<PreviewRow>,
    /// References of the catalog without any assignment.
    #[serde(rename = "referencias_sin_asignar", alias = "unassigned_references")]
    pub unassigned_references: Vec<ResolvedReference>,
}

/// Real sample of a shot: the central frame of the shot drawn
/// with the declared camera of the rehearsal, as in the rehearsal
/// encoding (same `u` sampling, same world-clock pose).
fn guide_sample(doc: &Ensayo, shot: &Shot) -> Result<(u32, Vec<u8>), StyleError> {
    let len = shot.end - shot.start;
    let frame = shot.start + len / 2;
    let p = doc.pelicula.locate(frame).map_err(|e| {
        StyleError::new(
            INVALID_DECLARATION,
            format!("The montage cannot be located at F{frame}: {e}"),
        )
    })?;
    let u = if len <= 1 {
        0.0
    } else {
        p.local_frame as f32 / (len - 1) as f32
    };
    let resolved = resolver_en(&doc.escena, p.world_frame);
    let camera = &doc
        .camaras
        .iter()
        .find(|shot| shot.id == shot.id)
        .expect("validate guarantees the camera")
        .camera;
    let resolved_camera =
        camara_en(camera, &resolved, u).map_err(|e| StyleError::from_assembly(&e))?;
    let (image, _, _) = dibujar_con(
        &resolved,
        &resolved_camera,
        &doc.escena.road,
        &doc.escena.subject,
        &Apariencia::sin_efectos(),
        false,
    );
    let mut jpeg = Vec::new();
    Encoder::new(&mut jpeg, 88)
        .encode(
            &image,
            crate::scene::W as u16,
            crate::scene::H as u16,
            ColorType::Rgb,
        )
        .map_err(|e| StyleError::new(IO_ERROR, format!("Cannot encode the guide: {e}")))?;
    Ok((frame, jpeg))
}

fn escape_html(text: &str) -> String {
    let mut output = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => output.push_str("&amp;"),
            '<' => output.push_str("&lt;"),
            '>' => output.push_str("&gt;"),
            '"' => output.push_str("&quot;"),
            '\'' => output.push_str("&#39;"),
            _ => output.push(c),
        }
    }
    output
}

fn marks_html(r: &ResolvedReference) -> String {
    let mut marks = String::new();
    if r.post_revelation {
        marks.push_str("<strong class=\"posterior\">POST-REVELATION</strong>");
        if let Some(reason) = &r.post_revelation_reason {
            marks.push_str(&format!(" <small>({})</small>", escape_html(reason)));
        }
        marks.push(' ');
    }
    if r.requires_review {
        marks.push_str("<strong class=\"revision\">REQUIRES REVIEW — for review</strong>");
        if let Some(reason) = &r.review_reason {
            marks.push_str(&format!(" <small>({})</small>", escape_html(reason)));
        }
    }
    marks
}

fn reference_block_html(attached: &AttachedReference, image_b64: &str) -> String {
    let r = &attached.reference;
    let instant = match r.frame_instant {
        Some(f) => format!("F{f}"),
        None => "no declared instant".to_string(),
    };
    let preserve = if r.preserve.is_empty() {
        "<li>(none declared)</li>".to_string()
    } else {
        r.preserve
            .iter()
            .map(|e| format!("<li>{}</li>", escape_html(e)))
            .collect::<String>()
    };
    format!(
        "<figure><img alt=\"Reference {id}\"  src=\"data:image/jpeg;base64,{b64}\">\
         <figcaption><strong>{id}</strong> <code>{hash}</code> {marks}</figcaption>\
         <dl><dt>Provenance</dt><dd>{proc}</dd>\
         <dt>Role</dt><dd>{role}</dd>\
         <dt>Temporal scope</dt><dd>{scope} (attached in state {state})</dd>\
         <dt>Image</dt><dd><code>{image}</code></dd>\
         <dt>Classification</dt><dd>{classification}</dd>\
         <dt>Declared instant</dt><dd>{instant}</dd>\
         <dt>Elements it must preserve</dt><dd><ul>{preserve}</ul></dd></dl></figure>",
        id = escape_html(&r.id),
        b64 = image_b64,
        hash = escape_html(&r.hash),
        marks = marks_html(r),
        proc = escape_html(&r.provenance),
        role = r.role.name(),
        scope = escape_html(&attached.scope.description),
        state = escape_html(&attached.state),
        image = escape_html(&r.image),
        classification = r.classification.name(),
        instant = escape_html(&instant),
        preserve = preserve,
    )
}

/// Side-by-side preview (AC1): writes the autonomous HTML sheet
/// (real guide of each shot on one side, chosen style image on
/// the other) to a new destination, and returns the structured report
/// to publish it by stdout. The sheet follows the `lab` pattern: a
/// single self-contained file, destination never overwritten. A
/// post-revelation reference is marked on the sheet before any
/// attachment; the preview attaches nothing.
pub fn write_preview(
    doc: &Ensayo,
    declaration: &Declaration,
    dir: &Path,
    cut: u32,
    destination: &Path,
) -> Result<PreviewReport, StyleError> {
    if destination.exists() {
        return Err(StyleError::new(
            DESTINATION_EXISTS,
            format!("The destination already exists: {}", destination.display()),
        ));
    }
    let (ctx, revelation_shot) = prepare(doc, declaration, dir, cut)?;
    let bytes_by_id: BTreeMap<String, Vec<u8>> = ctx
        .catalog
        .iter()
        .map(|(r, path)| {
            Ok((
                r.id.clone(),
                fs::read(path).map_err(|e| {
                    StyleError::new(
                        MISSING_IMAGE,
                        format!("Cannot read the image of {}: {e}", r.id),
                    )
                })?,
            ))
        })
        .collect::<Result<BTreeMap<_, _>, StyleError>>()?;
    let mut rows = Vec::new();
    let mut sections = String::new();
    for shot in &doc.pelicula.shots {
        let (sample_frame, guide_jpeg) = guide_sample(doc, shot)?;
        let references: Vec<AttachedReference> = ctx
            .assignments
            .iter()
            .filter(|a| a.scope.from < shot.end && shot.start < a.scope.to)
            .cloned()
            .collect();
        let mut blocks = String::new();
        for attached in &references {
            let b64 = STANDARD.encode(&bytes_by_id[&attached.reference.id]);
            blocks.push_str(&reference_block_html(attached, &b64));
        }
        if blocks.is_empty() {
            blocks.push_str("<p><em>No assigned style reference.</em></p>");
        }
        sections.push_str(&format!(
            "<section><h2>Shot {shot} <small>[F{start}, F{end}) · guide F{sample}</small></h2>\
             <div class=\"pair\">\
             <figure><img alt=\"Guide of shot {shot}\" src=\"data:image/jpeg;base64,{guide}\">\
             <figcaption><strong>Guide</strong> <small>real sample F{sample}</small></figcaption></figure>\
             {blocks}</div></section>",
            shot = escape_html(&shot.id),
            start = shot.start,
            end = shot.end,
            sample = sample_frame,
            guide = STANDARD.encode(&guide_jpeg),
            blocks = blocks,
        ));
        rows.push(PreviewRow {
            shot: shot.id.to_string(),
            start: shot.start,
            end: shot.end,
            sample_frame,
            references,
        });
    }
    let assigned: BTreeSet<&str> = ctx
        .assignments
        .iter()
        .map(|a| a.reference.id.as_str())
        .collect();
    let unassigned: Vec<ResolvedReference> = ctx
        .catalog
        .iter()
        .map(|(r, _)| r.clone())
        .filter(|r| !assigned.contains(r.id.as_str()))
        .collect();
    let html = format!(
        "<!doctype html>\n<html lang=\"en\"><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\
         <title>Saiakera · Visual aspect and revelation</title>\
         <style>:root{{color-scheme:dark;--ink:#f2f4ef;--muted:#a9b5b8;--line:#364247;--bg:#10191e}}\
         *{{box-sizing:border-box}}body{{margin:0;background:var(--bg);color:var(--ink);font:16px/1.48 system-ui,sans-serif}}\
         main{{width:min(1168px,93%);margin:0 auto 60px}}h1,h2,p{{margin:0}}h1{{font-size:32px;margin:26px 0 8px}}\
         p,small{{color:var(--muted)}}section{{margin-top:30px;border-top:1px solid var(--line);padding-top:20px}}\
         section h2{{font-size:21px}}section h2 small{{font-size:13px;font-family:ui-monospace,monospace}}\
         .pair{{display:flex;gap:16px;align-items:flex-start;flex-wrap:wrap;margin-top:12px}}\
         figure{{flex:1;min-width:260px;margin:0}}img{{display:block;width:100%;height:auto;aspect-ratio:16/9;object-fit:cover;background:#20313b;border-radius:4px}}\
         figcaption{{padding:8px 0;font-weight:500}}code{{font-size:12px;color:var(--muted);word-break:break-all}}\
         dl{{margin:4px 0;font-size:14px}}dt{{color:var(--muted);font-weight:600}}dd{{margin:0 0 6px}}\
         ul{{margin:0;padding-left:18px}}.posterior{{color:#ff8f6e}}.revision{{color:#ffd166}}\
         </style><main><h1>Visual aspect without advancing the revelation</h1>\
         <p>{rehearsal} · {film} · cut F{cut} (shot {rev} starts at the \
         revelation). On the left, the real guide of each shot; on the right, \
         the chosen style image with its provenance, role, scope and \
         elements it must preserve. The preview attaches nothing.</p>\
         {sections}</main></html>\n",
        rehearsal = escape_html(&doc.name),
        film = escape_html(&doc.pelicula.film),
        cut = cut,
        rev = escape_html(&revelation_shot),
        sections = sections,
    );
    write_new(destination, html.as_bytes())?;
    Ok(PreviewReport {
        schema: "saiakera.estilo-preview.v1",
        rehearsal: doc.name.clone(),
        film: doc.pelicula.film.to_string(),
        cut,
        revelation_shot,
        rows,
        unassigned_references: unassigned,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    static SEQ: AtomicU32 = AtomicU32::new(0);

    fn tmpdir(name: &str) -> PathBuf {
        let n = SEQ.fetch_add(1, Ordering::SeqCst);
        let dir =
            std::env::temp_dir().join(format!("sai029-style-{name}-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// Minimal three-shot rehearsal: cut F8 separates S02 from S03,
    /// as F576 separates S08 from S09 in El paso.
    fn mini() -> Ensayo {
        serde_json::from_value(serde_json::json!({
            "version": 1,
            "name": "mini-estilo",
            "escena": {
                "version": 1,
                "name": "mini-escena",
                "road": { "x_limits": [-9, 9], "z_limits": [-1.5, 1.5] },
                "camera": { "eye": [0, 24, 0], "target": [0, 0, 0], "fov_deg": 38, "up": [0, 0, -1] },
                "subject": "carro",
                "instances": [
                    { "id": "bloque", "form": "box", "size": [6, 0.6, 3], "position": [0, -0.3, 3] },
                    { "id": "carro", "form": "box", "size": [2.4, 1.4, 1.6], "position": [-3.5, 0, 0],
                      "trayectoria": { "claves": [
                        { "fotograma": 0, "posicion": [-3.5, 0, 0] },
                        { "fotograma": 11, "posicion": [3.5, 0, 0] }
                      ] } }
                ]
            },
            "pelicula": {
                "version": 1, "film": "mini", "fps": 24, "subject": "probe",
                "shots": [
                    { "id": "S01", "start": 0, "end": 4, "world_origin": 0, "camera_end_cm": 0 },
                    { "id": "S02", "start": 4, "end": 8, "world_origin": 4, "camera_end_cm": 0 },
                    { "id": "S03", "start": 8, "end": 12, "world_origin": 8, "camera_end_cm": 0 }
                ]
            },
            "camaras": [
                { "id": "S01", "camera": { "eye": [0, 1, 8], "target": [0, 0, 0], "fov_deg": 38 } },
                { "id": "S02", "camera": { "eye": [0, 1, 8], "target": [0, 0, 0], "fov_deg": 38 } },
                { "id": "S03", "camera": { "eye": [0, 1, 8], "target": [0, 0, 0], "fov_deg": 38 } }
            ]
        }))
        .unwrap()
    }

    fn jpeg(r: u8, g: u8, b: u8) -> Vec<u8> {
        let mut data = vec![0u8; 8 * 8 * 3];
        for px in data.as_chunks_mut::<3>().0 {
            px[0] = r;
            px[1] = g;
            px[2] = b;
        }
        let mut output = Vec::new();
        Encoder::new(&mut output, 90)
            .encode(&data, 8, 8, ColorType::Rgb)
            .unwrap();
        output
    }

    fn declaration(value: serde_json::Value) -> Declaration {
        serde_json::from_value(value).unwrap()
    }

    /// Base declaration: non-revealing style on S02, revealing from
    /// S03 on S03 and an unclassified one on S01 with a file name
    /// suggesting S09 (the name never classifies).
    fn base(dir: &Path) -> Declaration {
        fs::write(dir.join("style-s02.jpg"), jpeg(200, 30, 30)).unwrap();
        fs::write(dir.join("revealing-s03.jpg"), jpeg(30, 200, 30)).unwrap();
        fs::write(dir.join("s09-surprise.jpg"), jpeg(30, 30, 200)).unwrap();
        declaration(serde_json::json!({
            "version": 1,
            "referencias": [
                { "id": "style-s02", "imagen": "style-s02.jpg",
                  "procedencia": "local test still F5", "rol": "estilo",
                  "instante_frame": 5, "clasificacion": "no_reveladora",
                  "conservar": ["the position of the sphere", "the horizon"] },
                { "id": "revealing-s03", "imagen": "revealing-s03.jpg",
                  "procedencia": "local test still F9", "rol": "escena",
                  "instante_frame": 9, "clasificacion": "reveladora",
                  "conservar": ["the full bridge"] },
                { "id": "unclassified", "imagen": "s09-surprise.jpg",
                  "procedencia": "local still, undeclared", "rol": "sujeto",
                  "conservar": ["the silhouette of the car"] }
            ],
            "asignaciones": [
                { "referencia": "style-s02", "alcance": { "tipo": "plano", "plano": "S02" } },
                { "referencia": "revealing-s03", "alcance": { "tipo": "plano", "plano": "S03" } },
                { "referencia": "unclassified", "alcance": { "tipo": "plano", "plano": "S01" } }
            ]
        }))
    }

    #[test]
    fn ac1_side_by_side_preview_marks_post_revelation_and_review() {
        let dir = tmpdir("preview");
        let doc = mini();
        let decl = base(&dir);
        let destination = dir.join("preview.html");
        let report = write_preview(&doc, &decl, &dir, 8, &destination).unwrap();
        assert_eq!(report.revelation_shot, "S03");
        assert_eq!(report.cut, 8);
        let row_s02 = report.rows.iter().find(|f| f.shot == "S02").unwrap();
        assert_eq!(row_s02.references.len(), 1);
        let style_ref = &row_s02.references[0].reference;
        assert_eq!(style_ref.id, "style-s02");
        assert_eq!(style_ref.provenance, "local test still F5");
        assert_eq!(style_ref.role, Role::Style);
        assert_eq!(
            style_ref.preserve,
            ["the position of the sphere", "the horizon"]
        );
        assert!(!style_ref.post_revelation);
        assert_eq!(row_s02.references[0].scope.description, "shot S02 [F4, F8)");
        assert_eq!(row_s02.sample_frame, 6);
        let row_s03 = report.rows.iter().find(|f| f.shot == "S03").unwrap();
        let revealing_ref = &row_s03.references[0].reference;
        assert!(
            revealing_ref.post_revelation,
            "S03 declared: post-revelation"
        );
        let row_s01 = report.rows.iter().find(|f| f.shot == "S01").unwrap();
        let unclassified_ref = &row_s01.references[0].reference;
        assert_eq!(
            unclassified_ref.classification,
            Classification::Unclassified
        );
        assert!(unclassified_ref.requires_review);
        assert!(
            !unclassified_ref.post_revelation,
            "the name s09-surprise.jpg neither classifies nor advances"
        );
        assert_eq!(row_s01.references[0].state, "para_revision");

        let html = fs::read_to_string(&destination).unwrap();
        for token in [
            "POST-REVELATION",
            "REQUIRES REVIEW",
            "style-s02",
            "local test still F5",
            "the position of the sphere",
            "the horizon",
            "Guide",
            "unclassified",
        ] {
            assert!(html.contains(token), "the sheet must contain {token}");
        }
        // The sheet does not overwrite: a second write is rejected.
        let err = write_preview(&doc, &decl, &dir, 8, &destination).unwrap_err();
        assert_eq!(err.code, DESTINATION_EXISTS);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn ac2_revealing_to_earlier_shot_rejected_without_attaching() {
        let dir = tmpdir("spoiler");
        let doc = mini();
        let _ = base(&dir);
        // The image of S03 (revealing) assigned to S02, the shot
        // before the cut: localized rejection, nothing attached.
        let mut decl = base(&dir);
        decl.assignments[1].scope = DeclaredScope::Shot {
            shot: "S02".to_string(),
        };
        decl.assignments.retain(|a| a.reference != "style-s02");
        let destination = dir.join("manifiesto.json");
        let err = attach(&doc, &decl, &dir, 8, &destination).unwrap_err();
        assert_eq!(err.code, SPOILER_ATTACHMENT);
        let text = err.to_string();
        assert!(text.contains("revealing-s03"), "{text}");
        assert!(text.contains("S02"), "{text}");
        assert!(!destination.exists(), "the rejection publishes no manifest");

        // An instant after the cut also blocks even if the
        // classification says non-revealing: the declared rules.
        let mut decl2 = base(&dir);
        decl2.references[0].frame_instant = Some(9);
        decl2.assignments.retain(|a| a.reference == "style-s02");
        let err = attach(&doc, &decl2, &dir, 8, &destination).unwrap_err();
        assert_eq!(err.code, SPOILER_ATTACHMENT);
        assert!(err.to_string().contains("style-s02"));
        assert!(!destination.exists());

        // A misaligned cut is rejected with the SAI-017 rule.
        let decl3 = base(&dir);
        let err = attach(&doc, &decl3, &dir, 6, &destination).unwrap_err();
        assert_eq!(err.code, CUT_NOT_ALIGNED);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn ac2_unclassified_attaches_for_review_and_ac3_replace_only_invalidates_what_it_uses() {
        let dir = tmpdir("replace");
        let doc = mini();
        let rehearsal_bytes = serde_json::to_vec(&doc).unwrap();
        let rehearsal_path = dir.join("ensayo.json");
        fs::write(&rehearsal_path, &rehearsal_bytes).unwrap();
        let decl = base(&dir);
        let img_v1 = fs::read(dir.join("style-s02.jpg")).unwrap();

        let m1_path = dir.join("manifiesto-v1.json");
        let m1 = attach(&doc, &decl, &dir, 8, &m1_path).unwrap();
        let s01 = m1.takes.iter().find(|t| t.shot == "S01").unwrap();
        assert_eq!(s01.references.len(), 1);
        assert_eq!(s01.references[0].state, "para_revision");
        assert_eq!(s01.state, "requiere_revision");
        let s02_v1 = m1.takes.iter().find(|t| t.shot == "S02").unwrap();
        assert_eq!(s02_v1.references[0].state, "adjunta");
        assert_eq!(s02_v1.state, "vigente");
        // Nothing serialized carries an absolute machine path.
        let text = fs::read_to_string(&m1_path).unwrap();
        assert!(
            !text.contains(&dir.to_string_lossy().to_string()),
            "{text}"
        );
        // The manifest is re-read exactly as written.
        let reread = load_manifest(&m1_path).unwrap();
        assert_eq!(reread.takes.len(), 3);
        assert_eq!(reread.cut, 8);
        assert_eq!(reread.revelation_shot, "S03");

        // Substitution: the same reference with different bytes. The
        // camera of S02 is not touched and only its take changes hash.
        fs::write(dir.join("style-s02.jpg"), jpeg(200, 99, 30)).unwrap();
        let m2_path = dir.join("manifiesto-v2.json");
        let m2 = attach(&doc, &decl, &dir, 8, &m2_path).unwrap();
        let s02_v2 = m2.takes.iter().find(|t| t.shot == "S02").unwrap();
        assert_eq!(s02_v2.camera_hash, s02_v1.camera_hash, "camera intact");
        assert_ne!(s02_v2.take_hash, s02_v1.take_hash, "the take does change");
        assert_ne!(
            s02_v2.references[0].reference.hash,
            s02_v1.references[0].reference.hash
        );

        let report = compare(&m1, &m2).unwrap();
        assert_eq!(report.affected_shots, ["S02"]);
        let cuts: Vec<(&str, &str)> = report
            .affected_cuts
            .iter()
            .map(|u| (u.from.as_str(), u.to.as_str()))
            .collect();
        assert_eq!(cuts, [("S01", "S02"), ("S02", "S03")]);
        assert_eq!(report.intact_cameras, ["S01", "S02", "S03"]);
        for shot in ["S01", "S03"] {
            let row = report.takes.iter().find(|t| t.shot == shot).unwrap();
            assert!(row.reusable, "{shot} keeps its hash");
            assert_eq!(row.huella_toma_antes, row.huella_toma_despues);
            assert!(row.camera_intact);
        }

        // The originals stay available and untouched: the rehearsal
        // keeps its bytes and the v1 image can be restored and
        // verified by its hash (the substitution did not delete it: it lives
        // in the v1 manifest and the file was rewritten outside).
        assert_eq!(fs::read(&rehearsal_path).unwrap(), rehearsal_bytes);
        assert_ne!(fs::read(dir.join("style-s02.jpg")).unwrap(), img_v1);
        let hash_v1 = blake3::hash(&img_v1).to_hex().to_string();
        assert_eq!(s02_v1.references[0].reference.hash, hash_v1);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn errors_name_shot_reference_and_destination() {
        let dir = tmpdir("errors");
        let doc = mini();
        let mut decl = base(&dir);
        decl.assignments[0].scope = DeclaredScope::Shot {
            shot: "S99".to_string(),
        };
        let err = attach(&doc, &decl, &dir, 8, &dir.join("m.json")).unwrap_err();
        assert_eq!(err.code, UNKNOWN_SHOT);
        assert!(err.to_string().contains("S99"));

        let mut decl = base(&dir);
        decl.assignments[0].reference = "not-there".to_string();
        let err = attach(&doc, &decl, &dir, 8, &dir.join("m.json")).unwrap_err();
        assert_eq!(err.code, UNKNOWN_REFERENCE);
        assert!(err.to_string().contains("not-there"));

        let mut decl = base(&dir);
        decl.references[0].image = "/tmp/absolute.jpg".to_string();
        let err = attach(&doc, &decl, &dir, 8, &dir.join("m.json")).unwrap_err();
        assert_eq!(err.code, INVALID_DECLARATION);
        assert!(err.to_string().contains("style-s02"));

        let mut decl = base(&dir);
        decl.references[0].image = "missing.jpg".to_string();
        let err = attach(&doc, &decl, &dir, 8, &dir.join("m.json")).unwrap_err();
        assert_eq!(err.code, MISSING_IMAGE);

        let decl = base(&dir);
        let destination = dir.join("m.json");
        attach(&doc, &decl, &dir, 8, &destination).unwrap();
        let err = attach(&doc, &decl, &dir, 8, &destination).unwrap_err();
        assert_eq!(err.code, DESTINATION_EXISTS);
        let _ = fs::remove_dir_all(&dir);
    }
}
