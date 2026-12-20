//! Local preparation of a request compatible with a video-generation provider, without uploading resources or generating anything (SAI-031).
//! !
//!
//! Preparation is a pure function over data: it receives a
//! request (mode, duration declared by frames and rational rate,
//! target resolution, references separated by role,
//! requested initial and final frames and required controls) and a
//! dateable, replaceable provider catalog, and produces a
//! serializable plan with verdict, reasons, control losses,
//! fractional adjustment with numbers and budget in operation units.
//! By construction there is no network, process or write path
//! in this module: no sending is possible from here, and the plan
//! declares `effects` with zero uploads and zero generations always.
//! generaciones siempre.
//!
//! The reference catalog (`happywan-ref-2026-12`, dated synthetic
//! fixture in `tests/fixtures/`) encodes only documented test
//! conditions; they are not real HappyWan or provider conditions, and
//! real provider compatibility is not verified in this increment. Another
//! catalog is substituted as data, without touching code; an unknown catalog
//! (unrecognized identifier or version) or outside its declared
//! validity never produces a compatible verdict.
//! !
//!
//! Aspect roles are the single SAI-029 type,
//! `crate::style::Role` (`estilo`, `escena`, `sujeto`, published v1 values): there is
//! no second local taxonomy and the plan JSON carries those
//! same wire names.
use crate::calendar::is_valid_date;
use crate::style::Role;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::error::Error;
use std::fmt;

/// Identifier of the request-plan schema.
pub const SCHEMA: &str = "saiakera.peticion.v1";
/// Identifier of the provider-catalog schema.
pub const CATALOG_SCHEMA: &str = "saiakera.catalogo-proveedor.v1";
/// Identifier of the dated synthetic reference catalog.
pub const REFERENCE_CATALOG_ID: &str = "happywan-ref-2026-12";
/// Recognized version of the reference catalog.
pub const RECOGNIZED_CATALOG_VERSION: u32 = 1;
/// Synthetic reference catalog, as replaceable dated data.
#[allow(dead_code)]
pub const REFERENCE_CATALOG_JSON: &str =
    include_str!("../tests/fixtures/catalogo-happywan-ref-2026-12.json");

/// The arguments are not usable.
pub const INVALID_ARGUMENT: &str = "invalid_argument";
/// The catalog does not match the contract (invalid structure or dates).
pub const INVALID_CATALOG: &str = "invalid_catalog";
/// A declared rate is zero or leaves the component budget.
pub const INVALID_RATE: &str = "invalid_ritmo";
/// Two references declare the same identifier.
pub const DUPLICATE_ID: &str = "duplicate_id";

/// Budget of each component of a rational rate (as in `film`).
pub const MAX_RATE_COMPONENT: u32 = 1_000_000;

/// Preparation error with stable code, message and path of the datum.
#[derive(Debug, Clone)]
pub struct RequestError {
    /// Stable code, readable without interpreting human text.
    pub code: &'static str,
    /// Explanation for the person reading the error.
    pub message: String,
    /// Path of the failing datum, like `referencias_movimiento[1].id` (published v1 path).
    pub path: Option<String>,
}
impl RequestError {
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
}
impl fmt::Display for RequestError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.path {
            Some(p) => write!(f, "{}: {} ({})", self.code, self.message, p),
            None => write!(f, "{}: {}", self.code, self.message),
        }
    }
}
impl Error for RequestError {}
impl Serialize for RequestError {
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

/// Greatest common divisor by Euclid, to reduce exact fractions.
fn gcd(mut a: u128, mut b: u128) -> u128 {
    while b != 0 {
        let r = a % b;
        a = b;
        b = r;
    }
    a
}

fn valid_identifier(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.chars().all(|c| !c.is_whitespace() && !c.is_control())
}

/// Exact rational frame rate, in frames per second:
/// the same clock surface as `film::FrameRate`, repeated here
/// because this increment does not wire modules together (see header).
/// `24000/1001` is stored without passing through an integer or a float.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Rate {
    /// Numerator of the rate (frames per declared period).
    #[serde(rename = "numerador", alias = "numerator")]
    pub numerator: u32,
    /// Denominator of the rate.
    #[serde(rename = "denominador", alias = "denominator")]
    pub denominator: u32,
}
impl Rate {
    fn validate(self, path: &str) -> Result<(), RequestError> {
        if self.numerator == 0
            || self.denominator == 0
            || self.numerator > MAX_RATE_COMPONENT
            || self.denominator > MAX_RATE_COMPONENT
        {
            return Err(RequestError::with_path(
                INVALID_RATE,
                format!(
                    "Rate {}/{} is zero or leaves the component budget (maximum {MAX_RATE_COMPONENT})",
                    self.numerator, self.denominator
                ),
                path.to_string(),
            ));
        }
        Ok(())
    }
}

/// Exact seconds as a reduced fraction `numerator / denominator`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SecondsFraction {
    /// Numerator after reduction.
    #[serde(rename = "numerador", alias = "numerator")]
    pub numerator: u64,
    /// Denominator after reduction.
    #[serde(rename = "denominador", alias = "denominator")]
    pub denominator: u64,
}
impl SecondsFraction {
    /// The fraction is an integer number of seconds.
    pub fn is_integer(self) -> bool {
        self.denominator == 1
    }
    /// `true` if the fraction strictly exceeds `whole` seconds.
    fn exceeds_integer(self, whole: u64) -> bool {
        u128::from(self.numerator) > u128::from(whole) * u128::from(self.denominator)
    }
}

/// Declared duration of a material: frames over a rational rate.
/// It is the same pair (frames, rate) produced by the guide and the
/// rehearsal; the plan works on these metadata, never
/// on pixels or files.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DeclaredDuration {
    /// Frames of the material.
    #[serde(rename = "fotogramas", alias = "frames")]
    pub frames: u64,
    /// Rate of the material.
    #[serde(rename = "ritmo", alias = "rate")]
    pub rate: Rate,
}
impl DeclaredDuration {
    /// Exact seconds of the material, as a reduced fraction.
    pub fn seconds(self) -> Result<SecondsFraction, RequestError> {
        let num = u128::from(self.rate.denominator) * u128::from(self.frames);
        let den = u128::from(self.rate.numerator.max(1));
        let g = gcd(num, den).max(1);
        let (n, d) = (num / g, den / g);
        let a_u64 = |v: u128| {
            u64::try_from(v).map_err(|_| {
                RequestError::new(
                    INVALID_ARGUMENT,
                    "The declared duration leaves the exact-representation budget",
                )
            })
        };
        Ok(SecondsFraction {
            numerator: a_u64(n)?,
            denominator: a_u64(d)?,
        })
    }
    fn validate(self, path: &str) -> Result<(), RequestError> {
        self.rate.validate(&format!("{path}.ritmo"))?;
        if self.frames == 0 {
            return Err(RequestError::with_path(
                INVALID_ARGUMENT,
                "A declared duration with zero frames describes no material",
                format!("{path}.fotogramas"),
            ));
        }
        let _ = self.seconds()?;
        Ok(())
    }
}

/// Mode of the prepared request. `edicion` (published v1 value) is the only mode that
/// keeps the exact source duration by contract.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    /// Generate from a description, with no starting material.
    #[serde(rename = "texto_a_video", alias = "text_to_video")]
    TextToVideo,
    /// Generate from a declared initial frame.
    #[serde(rename = "imagen_a_video", alias = "image_to_video")]
    ImageToVideo,
    /// Generate guided by motion and aspect references.
    #[serde(rename = "referencia", alias = "reference")]
    Reference,
    /// Edit the source keeping its exact duration.
    #[serde(rename = "edicion", alias = "editing")]
    Editing,
}
impl Mode {
    /// Stable name of the mode, for reasons and losses (published v1 value).
    pub fn name(self) -> &'static str {
        match self {
            Mode::TextToVideo => "texto_a_video",
            Mode::ImageToVideo => "imagen_a_video",
            Mode::Reference => "referencia",
            Mode::Editing => "edicion",
        }
    }
}

/// Control whose support is required or declared lost. The universe
/// is closed on purpose: a requirement outside this vocabulary
/// cannot be prepared, and a loss outside it cannot be
/// declared; both impossibilities are visible, not silent.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Control {
    /// Keep the declared camera trajectory.
    #[serde(rename = "camara", alias = "camera")]
    Camera,
    /// Keep the source subject motion.
    #[serde(rename = "movimiento", alias = "motion")]
    Motion,
    /// Keep the exact duration of the source.
    #[serde(rename = "duracion_fuente", alias = "source_duration")]
    SourceDuration,
    /// Keep the aspect of the declared references.
    #[serde(rename = "aspecto", alias = "aspect")]
    Aspect,
}
impl Control {
    /// Stable name of the control (published v1 value).
    pub fn name(self) -> &'static str {
        match self {
            Control::Camera => "camara",
            Control::Motion => "movimiento",
            Control::SourceDuration => "duracion_fuente",
            Control::Aspect => "aspecto",
        }
    }
    /// The whole declared universe, in stable order.
    pub const ALL: [Control; 4] = [
        Control::Camera,
        Control::Motion,
        Control::SourceDuration,
        Control::Aspect,
    ];
}

/// Explicit policy for a non-integer-second duration,
/// when the catalog requires integer seconds. The plan always
/// declares the applied policy and its numbers; with no declared policy
/// there is no silent adjustment.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "tipo", rename_all = "snake_case", deny_unknown_fields)]
pub enum FractionPolicy {
    /// Trim to the lower integer number of seconds, in
    /// integer frames; the plan declares the shift.
    #[serde(rename = "recortar_al_entero", alias = "trim_to_integer")]
    TrimToInteger,
    /// Extend to the upper integer second and add the declared
    /// frame margin; the plan declares the extension.
    #[serde(rename = "ampliar_con_margen", alias = "extend_with_margin")]
    ExtendWithMargin {
        /// Margin frames added after reaching the integer.
        #[serde(rename = "margen_fotogramas", alias = "margin_frames")]
        margin_frames: u64,
    },
    /// Do not adjust: valid only if the duration is already integer (or in
    /// editing mode, which keeps the exact source by contract).
    #[serde(rename = "conservar", alias = "keep")]
    Keep,
    /// Reject the combination if the duration is not integer.
    #[serde(rename = "rechazar_si_fraccionario", alias = "reject_if_fractional")]
    RejectIfFractional,
}

/// Declared target resolution, in pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Resolution {
    /// Width in pixels.
    #[serde(rename = "ancho", alias = "width")]
    pub width: u32,
    /// Height in pixels.
    #[serde(rename = "alto", alias = "height")]
    pub height: u32,
}

/// Motion reference: a declared video from which motion or camera
/// guidance is requested. It counts against the catalog limit of
/// independent motion references, not against the aspect one:
/// roles never merge into a single count.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MotionReference {
    /// Declared identifier of the reference.
    pub id: String,
    /// Declared duration of the reference (frames and rate).
    #[serde(rename = "duracion", alias = "duration")]
    pub duration: DeclaredDuration,
}

/// Aspect reference: a declared image with its SAI-029 role
/// (style, scene or subject; published v1 values).
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AspectReference {
    /// Declared identifier of the reference.
    pub id: String,
    /// Declared role of the image.
    #[serde(rename = "rol", alias = "role")]
    pub role: Role,
}

/// Preparation request: the declared material from which the
/// plan is derived. Every field is data declared by the
/// operator; none is read from a file or inferred.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Request {
    /// Mode of the request.
    #[serde(rename = "modo", alias = "mode")]
    pub mode: Mode,
    /// Declared duration of the source (guide, rehearsal or film).
    #[serde(rename = "fuente", alias = "source")]
    pub source: DeclaredDuration,
    /// Target resolution.
    #[serde(rename = "resolucion_objetivo", alias = "target_resolution")]
    pub target_resolution: Resolution,
    /// Motion references, in declared order.
    #[serde(default)]
    #[serde(rename = "referencias_movimiento", alias = "motion_references")]
    pub motion_references: Vec<MotionReference>,
    /// Aspect references, with their role, in declared order.
    #[serde(default)]
    #[serde(rename = "referencias_aspecto", alias = "aspect_references")]
    pub aspect_references: Vec<AspectReference>,
    /// Requested initial frame, as a declared label.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[serde(rename = "fotograma_inicial", alias = "initial_frame")]
    pub initial_frame: Option<String>,
    /// Requested final frame, as a declared label.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[serde(rename = "fotograma_final", alias = "final_frame")]
    pub final_frame: Option<String>,
    /// Controls this request requires; if the mode or the catalog
    /// does not support them, the plan is incompatible with the named
    /// loss, never compatible silently.
    #[serde(default)]
    #[serde(rename = "controles_exigidos", alias = "required_controls")]
    pub required_controls: Vec<Control>,
    /// Policy for a fractional duration.
    #[serde(default = "FractionPolicy::default_value")]
    #[serde(rename = "politica_fraccionario", alias = "fraction_policy")]
    pub fraction_policy: FractionPolicy,
}
impl FractionPolicy {
    fn default_value() -> Self {
        FractionPolicy::Keep
    }
}

/// Declared limits of a mode in a catalog: all data, nothing in
/// code. Replacing a catalog means replacing this document.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ModeLimits {
    /// Mode the limits apply to.
    #[serde(rename = "modo", alias = "mode")]
    pub mode: Mode,
    /// Maximum output duration, in integer seconds.
    #[serde(rename = "duracion_maxima_s", alias = "max_duration_s")]
    pub max_duration_s: u64,
    /// Maximum duration of each motion reference, in
    /// integer seconds. A single long guide within this limit
    /// is a valid reference; splitting it does not make it more compatible.
    #[serde(
        rename = "duracion_maxima_referencia_s",
        alias = "max_reference_duration_s"
    )]
    pub max_reference_duration_s: u64,
    /// Maximum of independent motion references.
    #[serde(rename = "max_referencias_movimiento", alias = "max_motion_references")]
    pub max_motion_references: usize,
    /// Maximum of aspect references.
    #[serde(rename = "max_referencias_aspecto", alias = "max_aspect_references")]
    pub max_aspect_references: usize,
    /// The mode admits a declared initial frame.
    #[serde(rename = "admite_fotograma_inicial", alias = "allows_initial_frame")]
    pub allows_initial_frame: bool,
    /// The mode admits a declared final frame.
    #[serde(rename = "admite_fotograma_final", alias = "allows_final_frame")]
    pub allows_final_frame: bool,
    /// Admitted target resolutions.
    #[serde(rename = "resoluciones", alias = "resolutions")]
    pub resolutions: Vec<Resolution>,
    /// Controls the mode guarantees in this declaration.
    #[serde(rename = "controles_soportados", alias = "supported_controls")]
    pub supported_controls: Vec<Control>,
}

/// Provider catalog document, dateable and replaceable:
/// identifier, version, declaration date and validity window,
/// plus the limits per mode. The window rules: outside it the
/// catalog announces no compatibility of anything.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ProviderCatalog {
    /// Schema of the catalog document.
    pub schema: String,
    /// Identifier of the catalog.
    pub id: String,
    /// Version of the catalog.
    pub version: u32,
    /// Declared name of the catalog.
    #[serde(rename = "nombre", alias = "name")]
    pub name: String,
    /// Declaration date of the catalog, `AAAA-MM-DD`.
    #[serde(rename = "fecha", alias = "date")]
    pub date: String,
    /// First day of validity, inclusive.
    #[serde(rename = "vigente_desde", alias = "valid_from")]
    pub valid_from: String,
    /// Last day of validity, inclusive.
    #[serde(rename = "vigente_hasta", alias = "valid_until")]
    pub valid_until: String,
    /// The catalog requires integer-second durations; for a
    /// fractional duration the policy declared in the request rules,
    /// and the plan shows its numbers.
    #[serde(
        rename = "duraciones_en_segundos_enteros",
        alias = "integer_second_durations"
    )]
    pub integer_second_durations: bool,
    /// Declared limits per mode.
    #[serde(rename = "modos", alias = "modes")]
    pub modes: Vec<ModeLimits>,
}
impl ProviderCatalog {
    fn limits(&self, mode: Mode) -> Option<&ModeLimits> {
        self.modes.iter().find(|m| m.mode == mode)
    }
    fn validate(&self) -> Result<(), RequestError> {
        if self.schema != CATALOG_SCHEMA {
            return Err(RequestError::new(
                INVALID_CATALOG,
                format!(
                    "The catalog schema is \"{}\", not \"{CATALOG_SCHEMA}\"",
                    self.schema
                ),
            ));
        }
        if !valid_identifier(&self.id) {
            return Err(RequestError::with_path(
                INVALID_CATALOG,
                "The catalog identifier is empty or contains spaces",
                "id".to_string(),
            ));
        }
        for (field, value) in [
            ("fecha", &self.date),
            ("vigente_desde", &self.valid_from),
            ("vigente_hasta", &self.valid_until),
        ] {
            if !is_valid_date(value) {
                return Err(RequestError::with_path(
                    INVALID_CATALOG,
                    format!("Date {field} \"{value}\" is not in AAAA-MM-DD form"),
                    field.to_string(),
                ));
            }
        }
        if self.valid_from > self.valid_until {
            return Err(RequestError::new(
                INVALID_CATALOG,
                format!(
                    "The validity window is inverted: {} .. {}",
                    self.valid_from, self.valid_until
                ),
            ));
        }
        for (i, limit) in self.modes.iter().enumerate() {
            for (j, res) in limit.resolutions.iter().enumerate() {
                if res.width == 0 || res.height == 0 {
                    return Err(RequestError::with_path(
                        INVALID_CATALOG,
                        "An admitted resolution cannot have zero pixels",
                        format!("modos[{i}].resoluciones[{j}]"),
                    ));
                }
            }
        }
        Ok(())
    }
}

/// The dated synthetic reference catalog, parsed from its
/// declared fixture. It is replaceable data: whoever prepares another
/// request can pass another `ProviderCatalog` without touching code.
#[allow(dead_code)]
pub fn reference_catalog() -> Result<ProviderCatalog, RequestError> {
    let catalog: ProviderCatalog = serde_json::from_str(REFERENCE_CATALOG_JSON)
        .map_err(|e| RequestError::new(INVALID_CATALOG, e.to_string()))?;
    catalog.validate()?;
    Ok(catalog)
}

/// Verdict of the plan. `sin_verificar` (published v1 value) is the result for an
/// unknown or out-of-validity catalog: compatibility that could not be
/// checked against a recognized, current catalog is never announced.
/// reconocido y vigente.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    /// The combination meets the applied catalog, with the declared losses.
    Compatible,
    /// The single combination is rejected, with the named reasons.
    Incompatible,
    /// No compatibility is announced: unknown catalog, out of
    /// validity, or no declared limits for the requested mode.
    #[serde(rename = "sin_verificar", alias = "unverified")]
    Unverified,
}
impl Verdict {
    /// Stable name of the verdict (published v1 value).
    #[allow(dead_code)]
    pub fn name(self) -> &'static str {
        match self {
            Verdict::Compatible => "compatible",
            Verdict::Incompatible => "incompatible",
            Verdict::Unverified => "sin_verificar",
        }
    }
}

/// State of the applied catalog at the reference date.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum CatalogState {
    /// Identifier and version recognized, within validity.
    #[serde(rename = "vigente", alias = "current")]
    Current,
    /// Identifier or version not recognized.
    #[serde(rename = "desconocido", alias = "unknown")]
    Unknown,
    /// Recognized, but the reference date leaves the window.
    #[serde(rename = "fuera_de_vigencia", alias = "outside_validity")]
    OutsideValidity,
}

/// Explicit control loss: what cannot be guaranteed in this
/// mode and catalog, named. It is never omitted silently.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ControlLoss {
    /// Name of the lost control or element (`camara`,
    /// `movimiento`, `duracion_fuente`, `aspecto`,
    /// `fotograma_final`, …; published v1 values).
    #[serde(rename = "nombre", alias = "name")]
    pub name: String,
    /// What the loss means for this request.
    #[serde(rename = "descripcion", alias = "description")]
    pub description: String,
}

/// Applied fractional adjustment, with the numbers before and after:
/// frames, shift and exact seconds on each side.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FractionAdjustment {
    /// Applied policy (in editing, always exact preservation).
    #[serde(rename = "politica", alias = "policy")]
    pub policy: FractionPolicy,
    /// Frames of the source, before the adjustment.
    #[serde(rename = "fotogramas_antes", alias = "frames_before")]
    pub frames_before: u64,
    /// Resulting frames, after the adjustment.
    #[serde(rename = "fotogramas_despues", alias = "frames_after")]
    pub frames_after: u64,
    /// Shift in frames (`after - before`).
    #[serde(rename = "diferencia_fotogramas", alias = "frame_difference")]
    pub frame_difference: i64,
    /// Exact seconds of the source, before the adjustment.
    #[serde(rename = "segundos_antes", alias = "seconds_before")]
    pub seconds_before: SecondsFraction,
    /// Resulting exact seconds, after the adjustment.
    #[serde(rename = "segundos_despues", alias = "seconds_after")]
    pub seconds_after: SecondsFraction,
    /// The source duration was already integer in seconds.
    #[serde(rename = "ya_era_entera", alias = "was_already_integer")]
    pub was_already_integer: bool,
    /// Readable description of the adjustment and its shift.
    #[serde(rename = "descripcion", alias = "description")]
    pub description: String,
}

/// Budget of the operation in declared units (home decision-005:
/// replaceable production with per-operation budget),
/// without turning it into a requirement or price of any concrete
/// provider: reference counts and operation seconds.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Budget {
    /// Motion references of the single request.
    #[serde(rename = "referencias_movimiento", alias = "motion_references")]
    pub motion_references: usize,
    /// Aspect references of the single request.
    #[serde(rename = "referencias_aspecto", alias = "aspect_references")]
    pub aspect_references: usize,
    /// Resulting frames of the single request.
    #[serde(rename = "fotogramas_resultantes", alias = "resulting_frames")]
    pub resulting_frames: u64,
    /// Resulting seconds (temporal operation units).
    #[serde(rename = "segundos_resultantes", alias = "resulting_seconds")]
    pub resulting_seconds: SecondsFraction,
    /// Feasible requests if the single combination is divided:
    /// a single request when no division is needed.
    #[serde(rename = "peticiones_en_la_division", alias = "requests_in_division")]
    pub requests_in_division: usize,
}

/// One feasible request within an offered division.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DivisionGroup {
    /// Identifiers of the motion references of the group,
    /// in declared order.
    #[serde(rename = "referencias_movimiento", alias = "motion_references")]
    pub motion_references: Vec<String>,
}

/// Division offered separately: the single combination is rejected
/// and the plan declares into which feasible requests it decomposes,
/// keeping the order and the rest of the request parameters.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SuggestedDivision {
    /// Resulting feasible requests, in order.
    #[serde(rename = "peticiones", alias = "requests")]
    pub requests: Vec<DivisionGroup>,
}

/// Effects of the preparation, declared by construction: the
/// module has no network, process or write path, so every
/// preparation exits with zero uploads and zero generations.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DeclaredEffects {
    /// Material uploads to a provider: always zero here.
    #[serde(rename = "cargas", alias = "uploads")]
    pub uploads: u64,
    /// Requested generations: always zero here.
    #[serde(rename = "generaciones", alias = "generations")]
    pub generations: u64,
}

/// Prepared request plan: the full local document. It describes
/// mode, resulting duration, target resolution, references by
/// role in separate fields (motion, aspect, initial frame
/// and final frame never merge), control losses,
/// verdict with reasons, offered division if any, budget
/// in operation units and declared effects (zero).
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RequestPlan {
    /// Schema of the plan.
    pub schema: String,
    /// Applied catalog: declared identifier.
    #[serde(rename = "catalogo_id", alias = "catalog_id")]
    pub catalog_id: String,
    /// Applied catalog: declared version.
    #[serde(rename = "catalogo_version", alias = "catalog_version")]
    pub catalog_version: u32,
    /// Applied catalog: declaration date.
    #[serde(rename = "catalogo_fecha", alias = "catalog_date")]
    pub catalog_date: String,
    /// State of the catalog at the preparation reference date.
    #[serde(rename = "estado_catalogo", alias = "catalog_state")]
    pub catalog_state: CatalogState,
    /// Declared reference date for this preparation.
    #[serde(rename = "fecha_referencia", alias = "reference_date")]
    pub reference_date: String,
    /// Mode of the request.
    #[serde(rename = "modo", alias = "mode")]
    pub mode: Mode,
    /// Verdict of the single combination.
    #[serde(rename = "veredicto", alias = "verdict")]
    pub verdict: Verdict,
    /// Reasons for rejection or lack of verification, if any.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[serde(rename = "motivos", alias = "reasons")]
    pub reasons: Vec<String>,
    /// Explicit control losses of this mode and catalog.
    #[serde(rename = "perdidas_control", alias = "control_losses")]
    pub control_losses: Vec<ControlLoss>,
    /// Declared duration of the source.
    #[serde(rename = "duracion_fuente", alias = "source_duration")]
    pub source_duration: DeclaredDuration,
    /// Exact seconds of the source.
    #[serde(rename = "segundos_fuente", alias = "source_seconds")]
    pub source_seconds: SecondsFraction,
    /// Resulting frames after the declared adjustment.
    #[serde(rename = "fotogramas_resultantes", alias = "resulting_frames")]
    pub resulting_frames: u64,
    /// Resulting exact seconds.
    #[serde(rename = "segundos_resultantes", alias = "resulting_seconds")]
    pub resulting_seconds: SecondsFraction,
    /// Applied fractional adjustment, with its numbers.
    #[serde(rename = "ajuste_fraccionario", alias = "fraction_adjustment")]
    pub fraction_adjustment: FractionAdjustment,
    /// Target resolution of the request.
    #[serde(rename = "resolucion_objetivo", alias = "target_resolution")]
    pub target_resolution: Resolution,
    /// Declared motion references, in order.
    #[serde(rename = "referencias_movimiento", alias = "motion_references")]
    pub motion_references: Vec<MotionReference>,
    /// Declared aspect references, with their role, in order.
    #[serde(rename = "referencias_aspecto", alias = "aspect_references")]
    pub aspect_references: Vec<AspectReference>,
    /// Requested initial frame, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[serde(rename = "fotograma_inicial", alias = "initial_frame")]
    pub initial_frame: Option<String>,
    /// Requested final frame, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[serde(rename = "fotograma_final", alias = "final_frame")]
    pub final_frame: Option<String>,
    /// Division offered separately, if the single combination does not fit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub division: Option<SuggestedDivision>,
    /// Budget in operation units, with no concrete provider.
    #[serde(rename = "presupuesto", alias = "budget")]
    pub budget: Budget,
    /// Effects of the preparation: zero uploads, zero generations.
    #[serde(rename = "efectos", alias = "effects")]
    pub effects: DeclaredEffects,
}

fn validate_request(request: &Request) -> Result<(), RequestError> {
    request.source.validate("fuente")?;
    if request.target_resolution.width == 0 || request.target_resolution.height == 0 {
        return Err(RequestError::with_path(
            INVALID_ARGUMENT,
            "The target resolution cannot have zero pixels",
            "resolucion_objetivo".to_string(),
        ));
    }
    let mut seen: Vec<&str> = Vec::new();
    for (i, referencia) in request.motion_references.iter().enumerate() {
        let path = format!("referencias_movimiento[{i}]");
        if !valid_identifier(&referencia.id) {
            return Err(RequestError::with_path(
                INVALID_ARGUMENT,
                "The motion-reference identifier is empty or contains spaces",
                format!("{path}.id"),
            ));
        }
        if seen.contains(&referencia.id.as_str()) {
            return Err(RequestError::with_path(
                DUPLICATE_ID,
                format!("Motion reference \"{}\" is declared twice", referencia.id),
                format!("{path}.id"),
            ));
        }
        seen.push(&referencia.id);
        referencia.duration.validate(&format!("{path}.duracion"))?;
    }
    let mut seen_aspect: Vec<&str> = Vec::new();
    for (i, referencia) in request.aspect_references.iter().enumerate() {
        let path = format!("referencias_aspecto[{i}]");
        if !valid_identifier(&referencia.id) {
            return Err(RequestError::with_path(
                INVALID_ARGUMENT,
                "The aspect-reference identifier is empty or contains spaces",
                format!("{path}.id"),
            ));
        }
        if seen_aspect.contains(&referencia.id.as_str()) {
            return Err(RequestError::with_path(
                DUPLICATE_ID,
                format!("Aspect reference \"{}\" is declared twice", referencia.id),
                format!("{path}.id"),
            ));
        }
        seen_aspect.push(&referencia.id);
    }
    for (field, label) in [
        ("fotograma_inicial", &request.initial_frame),
        ("fotograma_final", &request.final_frame),
    ] {
        if let Some(label) = label
            && !valid_identifier(label)
        {
            return Err(RequestError::with_path(
                INVALID_ARGUMENT,
                "The requested frame label is empty or contains spaces",
                field.to_string(),
            ));
        }
    }
    if let FractionPolicy::ExtendWithMargin { margin_frames: 0 } = request.fraction_policy {
        return Err(RequestError::with_path(
            INVALID_ARGUMENT,
            "Extend with margin requires a declared margin of at least one frame",
            "politica_fraccionario.margen_fotogramas".to_string(),
        ));
    }
    Ok(())
}

fn catalog_status(
    catalog: &ProviderCatalog,
    reference_date: &str,
) -> (CatalogState, Option<String>) {
    if catalog.id != REFERENCE_CATALOG_ID || catalog.version != RECOGNIZED_CATALOG_VERSION {
        return (
            CatalogState::Unknown,
            Some(format!(
                "Unknown catalog \"{}\" version {}: no compatibility is announced without a recognized catalog",
                catalog.id, catalog.version
            )),
        );
    }
    if reference_date < catalog.valid_from.as_str() || reference_date > catalog.valid_until.as_str()
    {
        return (
            CatalogState::OutsideValidity,
            Some(format!(
                "Catalog \"{}\" is valid from {} to {} and the declared reference date is {}: outside validity no compatibility is announced",
                catalog.id, catalog.valid_from, catalog.valid_until, reference_date
            )),
        );
    }
    (CatalogState::Current, None)
}

/// Integer frames occupying `whole_seconds` seconds at a
/// given rate, rounding down (`floor`) or up
/// `ceil`) as the policy requests.
fn frames_for_seconds(whole_seconds: u128, rate: Rate, upward: bool) -> Result<u64, RequestError> {
    let num = whole_seconds * u128::from(rate.numerator);
    let den = u128::from(rate.denominator);
    let value = if upward { num.div_ceil(den) } else { num / den };
    u64::try_from(value).map_err(|_| {
        RequestError::new(
            INVALID_ARGUMENT,
            "The fractional adjustment leaves the exact-representation budget",
        )
    })
}

/// Computes the fractional adjustment of the source. In editing mode the
/// policy is always keep: the resulting duration is the exact source
/// duration, same clock interval. Outside editing the
/// declared policy rules; the caller decides with the numbers
/// whether that policy is admissible for the catalog.
fn compute_adjustment(request: &Request) -> Result<FractionAdjustment, RequestError> {
    let seconds_before = request.source.seconds()?;
    let was_already_integer = seconds_before.is_integer();
    let policy = if request.mode == Mode::Editing {
        FractionPolicy::Keep
    } else {
        request.fraction_policy
    };
    let frames_after = match policy {
        FractionPolicy::Keep | FractionPolicy::RejectIfFractional => request.source.frames,
        FractionPolicy::TrimToInteger => {
            let integers = u128::from(seconds_before.numerator / seconds_before.denominator);
            frames_for_seconds(integers, request.source.rate, false)?
        }
        FractionPolicy::ExtendWithMargin { margin_frames } => {
            let rounds_up = u128::from(seconds_before.numerator)
                .div_ceil(u128::from(seconds_before.denominator));
            frames_for_seconds(rounds_up, request.source.rate, true)?
                .checked_add(margin_frames)
                .ok_or_else(|| {
                    RequestError::new(
                        INVALID_ARGUMENT,
                        "The fractional adjustment leaves the exact-representation budget",
                    )
                })?
        }
    };
    let duracion_despues = DeclaredDuration {
        frames: frames_after,
        rate: request.source.rate,
    };
    let seconds_after = if frames_after == 0 {
        SecondsFraction {
            numerator: 0,
            denominator: 1,
        }
    } else {
        duracion_despues.seconds()?
    };
    let difference = i64::try_from(frames_after).unwrap_or(i64::MAX)
        - i64::try_from(request.source.frames).unwrap_or(i64::MAX);
    let description = match policy {
        FractionPolicy::Keep if request.mode == Mode::Editing => format!(
            "Editing: the exact source duration is kept ({} frames, {}/{} s); no trimming policy applies in this mode",
            request.source.frames, seconds_before.numerator, seconds_before.denominator
        ),
        FractionPolicy::Keep => {
            if was_already_integer {
                format!(
                    "No adjustment: the source already lasts an integer number of seconds ({} frames, {}/{} s)",
                    request.source.frames, seconds_before.numerator, seconds_before.denominator
                )
            } else {
                format!(
                    "No declared adjustment: the source lasts {}/{} s in {} frames and the policy is keep; if the catalog requires integer seconds, the combination is rejected",
                    seconds_before.numerator, seconds_before.denominator, request.source.frames
                )
            }
        }
        FractionPolicy::RejectIfFractional => format!(
            "Policy reject_if_fractional: the source lasts {}/{} s in {} frames; {}",
            seconds_before.numerator,
            seconds_before.denominator,
            request.source.frames,
            if was_already_integer {
                "it is integer and kept as is"
            } else {
                "it is not integer and the combination is rejected"
            }
        ),
        FractionPolicy::TrimToInteger => format!(
            "Trim to integer: from {} frames ({}/{} s) to {} frames ({}/{} s), shift of {} frames",
            request.source.frames,
            seconds_before.numerator,
            seconds_before.denominator,
            frames_after,
            seconds_after.numerator,
            seconds_after.denominator,
            difference
        ),
        FractionPolicy::ExtendWithMargin { margin_frames } => format!(
            "Extend with margin of {} frames: from {} frames ({}/{} s) to {} frames ({}/{} s), shift of {} frames",
            margin_frames,
            request.source.frames,
            seconds_before.numerator,
            seconds_before.denominator,
            frames_after,
            seconds_after.numerator,
            seconds_after.denominator,
            difference
        ),
    };
    Ok(FractionAdjustment {
        policy,
        frames_before: request.source.frames,
        frames_after,
        frame_difference: difference,
        seconds_before,
        seconds_after,
        was_already_integer,
        description,
    })
}

/// Prepares the request plan of a request against a catalog,
/// at a declared reference date. It is a pure function over
/// data: it reads and writes no files, launches no processes and opens
/// no network path; the resulting plan declares zero uploads and
/// zero generations by construction.
///
/// Structural errors (invalid arguments or catalog) exit
/// as `Err` with a stable code. Compatibility conflicts
/// exit as an `Ok` plan with incompatible or unverified verdict
/// and the named reasons: an incompatible combination is never
/// marked compatible silently, and when the excess is of motion
/// references the plan offers the separate division.
pub fn prepare(
    catalog: &ProviderCatalog,
    request: &Request,
    reference_date: &str,
) -> Result<RequestPlan, RequestError> {
    if !is_valid_date(reference_date) {
        return Err(RequestError::with_path(
            INVALID_ARGUMENT,
            format!("Reference date \"{reference_date}\" is not in AAAA-MM-DD form"),
            "fecha_referencia".to_string(),
        ));
    }
    catalog.validate()?;
    validate_request(request)?;
    let (state, state_reason) = catalog_status(catalog, reference_date);
    let source_seconds = request.source.seconds()?;
    let adjustment = compute_adjustment(request)?;
    let mut reasons: Vec<String> = Vec::new();
    if let Some(reason) = state_reason {
        reasons.push(reason);
    }
    let mut sin_verificar = state != CatalogState::Current;
    let mut division: Option<SuggestedDivision> = None;
    let limits = catalog.limits(request.mode);
    let mut losses: Vec<ControlLoss> = Vec::new();
    match limits {
        Some(l) => {
            if !l.resolutions.contains(&request.target_resolution) {
                reasons.push(format!(
                    "Target resolution {}x{} is not admitted in mode {} of catalog \"{}\"",
                    request.target_resolution.width,
                    request.target_resolution.height,
                    request.mode.name(),
                    catalog.id
                ));
            }
            let n_motion = request.motion_references.len();
            if n_motion > l.max_motion_references {
                reasons.push(format!(
                    "The single combination declares {n_motion} independent motion references and the maximum of mode {} is {}: rejected as a single request",
                    request.mode.name(),
                    l.max_motion_references
                ));
                if l.max_motion_references >= 1 {
                    let requests = request
                        .motion_references
                        .chunks(l.max_motion_references)
                        .map(|group| DivisionGroup {
                            motion_references: group.iter().map(|r| r.id.clone()).collect(),
                        })
                        .collect();
                    division = Some(SuggestedDivision { requests });
                }
            }
            let n_aspect = request.aspect_references.len();
            if n_aspect > l.max_aspect_references {
                reasons.push(format!(
                    "The request declares {n_aspect} aspect references and the maximum of mode {} is {}",
                    request.mode.name(),
                    l.max_aspect_references
                ));
            }
            for referencia in &request.motion_references {
                let seconds = referencia.duration.seconds()?;
                if seconds.exceeds_integer(l.max_reference_duration_s) {
                    reasons.push(format!(
                        "Motion reference \"{}\" lasts {}/{} s and exceeds the per-reference maximum of {} s of mode {}",
                        referencia.id,
                        seconds.numerator,
                        seconds.denominator,
                        l.max_reference_duration_s,
                        request.mode.name()
                    ));
                }
            }
            if adjustment.seconds_after.exceeds_integer(l.max_duration_s) {
                reasons.push(format!(
                    "Resulting duration {}/{} s exceeds the maximum of {} s of mode {}",
                    adjustment.seconds_after.numerator,
                    adjustment.seconds_after.denominator,
                    l.max_duration_s,
                    request.mode.name()
                ));
            }
            if request.initial_frame.is_some() && !l.allows_initial_frame {
                reasons.push(format!(
                    "An initial frame is requested and mode {} admits no initial frame in catalog \"{}\"",
                    request.mode.name(),
                    catalog.id
                ));
            }
            if request.final_frame.is_some() && !l.allows_final_frame {
                reasons.push(format!(
                    "A final frame is requested and mode {} admits no final frame in catalog \"{}\"",
                    request.mode.name(),
                    catalog.id
                ));
            }
            for control in &request.required_controls {
                if !l.supported_controls.contains(control) {
                    reasons.push(format!(
                        "Required control \"{}\" has no support in mode {} of catalog \"{}\": no compatibility is announced with that requirement",
                        control.name(),
                        request.mode.name(),
                        catalog.id
                    ));
                }
            }
            if adjustment.frames_after == 0 {
                reasons.push(
                    "The declared adjustment leaves the request at zero frames: there is no operation to prepare"
                        .to_string(),
                );
            }
            if request.mode != Mode::Editing
                && catalog.integer_second_durations
                && !adjustment.was_already_integer
            {
                match adjustment.policy {
                    FractionPolicy::Keep => {
                        reasons.push(format!(
                            "The source lasts {}/{} s, catalog \"{}\" requires integer seconds and the declared policy is keep: rejected with no silent adjustment",
                            adjustment.seconds_before.numerator,
                            adjustment.seconds_before.denominator,
                            catalog.id
                        ));
                    }
                    FractionPolicy::RejectIfFractional => {
                        reasons.push(format!(
                            "The source lasts {}/{} s and the declared policy is reject_if_fractional",
                            adjustment.seconds_before.numerator, adjustment.seconds_before.denominator
                        ));
                    }
                    FractionPolicy::TrimToInteger | FractionPolicy::ExtendWithMargin { .. } => {}
                }
            }
            for control in Control::ALL {
                if !l.supported_controls.contains(&control) {
                    losses.push(ControlLoss {
                        name: control.name().to_string(),
                        description: loss_description(control).to_string(),
                    });
                }
            }
            if request.initial_frame.is_some() && !l.allows_initial_frame {
                losses.push(ControlLoss {
                    name: "fotograma_inicial".to_string(),
                    description: "an initial frame was requested and this mode does not admit it: the declared start is not guaranteed".to_string(),
                });
            }
            if request.final_frame.is_some() && !l.allows_final_frame {
                losses.push(ControlLoss {
                    name: "fotograma_final".to_string(),
                    description: "a final frame was requested and this mode does not admit it: the declared arrival is not guaranteed".to_string(),
                });
            }
            if request.mode == Mode::Editing && request.fraction_policy != FractionPolicy::Keep {
                losses.push(ControlLoss {
                    name: "politica_fraccionario".to_string(),
                    description: "in editing the declared trimming or extension policy does not apply: the exact source duration is kept".to_string(),
                });
            }
        }
        None => {
            sin_verificar = true;
            reasons.push(format!(
                "Catalog \"{}\" declares no limits for mode {}: with no declared limits no compatibility is announced",
                catalog.id,
                request.mode.name()
            ));
            for control in Control::ALL {
                losses.push(ControlLoss {
                    name: control.name().to_string(),
                    description: format!(
                        "with no declared limits for mode {}: {}",
                        request.mode.name(),
                        loss_description(control)
                    ),
                });
            }
        }
    }
    let verdict = if sin_verificar {
        Verdict::Unverified
    } else if reasons.is_empty() {
        Verdict::Compatible
    } else {
        Verdict::Incompatible
    };
    let resulting_frames = adjustment.frames_after;
    let resulting_seconds = adjustment.seconds_after;
    let requests_in_division = division.as_ref().map(|d| d.requests.len()).unwrap_or(1);
    Ok(RequestPlan {
        schema: SCHEMA.to_string(),
        catalog_id: catalog.id.clone(),
        catalog_version: catalog.version,
        catalog_date: catalog.date.clone(),
        catalog_state: state,
        reference_date: reference_date.to_string(),
        mode: request.mode,
        verdict,
        reasons,
        control_losses: losses,
        source_duration: request.source,
        source_seconds,
        resulting_frames: adjustment.frames_after,
        resulting_seconds: adjustment.seconds_after,
        fraction_adjustment: adjustment,
        target_resolution: request.target_resolution,
        motion_references: request.motion_references.clone(),
        aspect_references: request.aspect_references.clone(),
        initial_frame: request.initial_frame.clone(),
        final_frame: request.final_frame.clone(),
        division,
        budget: Budget {
            motion_references: request.motion_references.len(),
            aspect_references: request.aspect_references.len(),
            resulting_frames,
            resulting_seconds,
            requests_in_division,
        },
        effects: DeclaredEffects {
            uploads: 0,
            generations: 0,
        },
    })
}

fn loss_description(control: Control) -> &'static str {
    match control {
        Control::Camera => {
            "the declared camera trajectory is not guaranteed in this mode and catalog"
        }
        Control::Motion => "the source subject motion is not guaranteed in this mode and catalog",
        Control::SourceDuration => {
            "the exact source duration is not kept (only editing mode preserves it by contract)"
        }
        Control::Aspect => {
            "the aspect of the declared references is not guaranteed as identity in this mode and catalog"
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const IMPOSSIBLE: [&str; 8] = [
        "2026-02-31",
        "2026-02-29", // 2026 is not a leap year
        "2026-04-31",
        "2026-00-01",
        "2026-13-01",
        "2026-01-00",
        "2026-01-32",
        "18/12/2026",
    ];

    fn base_request() -> Request {
        Request {
            mode: Mode::TextToVideo,
            source: DeclaredDuration {
                frames: 200,
                rate: Rate {
                    numerator: 25,
                    denominator: 1,
                },
            },
            target_resolution: Resolution {
                width: 1280,
                height: 720,
            },
            motion_references: Vec::new(),
            aspect_references: Vec::new(),
            initial_frame: None,
            final_frame: None,
            required_controls: Vec::new(),
            fraction_policy: FractionPolicy::Keep,
        }
    }

    /// SAI-126: the reference date follows the shared calendar rule
    /// and keeps its `invalid_argument`/`fecha_referencia` contract.
    #[test]
    fn impossible_reference_dates_are_rejected() {
        let catalog = reference_catalog().unwrap();
        for bad in IMPOSSIBLE {
            let error = prepare(&catalog, &base_request(), bad).unwrap_err();
            assert_eq!(error.code, INVALID_ARGUMENT, "{bad}: {error}");
            assert_eq!(error.path.as_deref(), Some("fecha_referencia"), "{bad}");
        }
    }

    /// SAI-126: every catalog date endpoint follows the same rule
    /// and keeps its `invalid_catalog` code and field path.
    #[test]
    fn impossible_catalog_dates_are_rejected() {
        for bad in IMPOSSIBLE {
            let mut catalog = reference_catalog().unwrap();
            catalog.date = bad.to_string();
            let error = prepare(&catalog, &base_request(), "2026-12-18").unwrap_err();
            assert_eq!(error.code, INVALID_CATALOG, "fecha {bad}: {error}");
            assert_eq!(error.path.as_deref(), Some("fecha"), "fecha {bad}");

            let mut catalog = reference_catalog().unwrap();
            catalog.valid_from = bad.to_string();
            let error = prepare(&catalog, &base_request(), "2026-12-18").unwrap_err();
            assert_eq!(error.code, INVALID_CATALOG, "vigente_desde {bad}: {error}");
            assert_eq!(
                error.path.as_deref(),
                Some("vigente_desde"),
                "vigente_desde {bad}"
            );

            let mut catalog = reference_catalog().unwrap();
            catalog.valid_until = bad.to_string();
            let error = prepare(&catalog, &base_request(), "2026-12-18").unwrap_err();
            assert_eq!(error.code, INVALID_CATALOG, "vigente_hasta {bad}: {error}");
            assert_eq!(
                error.path.as_deref(),
                Some("vigente_hasta"),
                "vigente_hasta {bad}"
            );
        }
    }

    /// SAI-126: real dates stay accepted, inclusive window endpoints
    /// included; a leap day outside the window is still a real date
    /// (accepted input, unverified verdict), never a malformed error.
    #[test]
    fn real_leap_and_boundary_dates_are_accepted() {
        let catalog = reference_catalog().unwrap();
        for good in ["2026-12-01", "2026-12-31"] {
            let plan = prepare(&catalog, &base_request(), good).unwrap();
            assert_eq!(plan.verdict, Verdict::Compatible, "{good}");
        }
        let plan = prepare(&catalog, &base_request(), "2024-02-29").unwrap();
        assert_ne!(plan.verdict, Verdict::Compatible);
    }
}
