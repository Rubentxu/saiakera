//! Local comparator of budgets imported or simulated per
//! job, version and validity (SAI-032).
//!
//! The module compares the cost of repeating a shot by substituting only
//! a stretch (“draft + partial substitution”) against regenerating the
//! full sequence (“new full pass”). It is a pure function over declared
//! data: it consults no accounts, estimates no rates and has no network,
//! process or write path except the optional reading of an offer from a
//! local file (`load_offer`). No simulated amount is presented as a
//! real rate: the offer origin travels in the report and every
//! quoted amount is named “quotation”, never as spend incurred
//! by that offer.
//! incurrido por esa oferta.
//!
//! **Seam with `request` (SAI-031).** The `Budget` of
//! `RequestPlan` counts operation units (references,
//! frames, seconds), with no prices or monetary unit: converting
//! those counts into amounts would require a provider rate, and
//! estimating it would require querying the provider, outside the limit of
//! this increment. So the comparator consumes an autonomous offer
//! document (imported from file or simulated as a fixture),
//! whose amounts always carry an exact declared unit. The
//! quoted identity (resolution, prompt, references, quality)
//! mirrors as data the fields `RequestPlan` already declares
//! (`target_resolution`, references by role, mode), without
//! duplicating the catalog: whoever has a plan can copy its
//! resolution and references into the current identity to compare,
//! and the comparator only checks equality and validity. `request.rs`
//! is not modified.
//!
//! **Surface.** This module is declared in the binary
//! (`mod budget;` in `main.rs`) and the `budget` CLI command
//! wires it over this API: offer imported from a local file or
//! simulated with `--simulated`, request JSON from file and report
//! by stdout. The provisional `src/lib.rs` library of the API phase
//! was removed when wiring; tests live in the `budget_tests` module of `main.rs`.
//!
//! The illustrative values of the simulated fixture
//! (`tests/fixtures/presupuesto-simulado-40-160-12.json`, published fixture name) are
//! 40 (draft) + 12 (3 s partial) = 52 against
//! 40 + 160 (full pass) = 200, in the declared unit
//! `creditos` (published unit value). They are test data, not conditions of any
//! provider.
use crate::calendar::is_valid_date;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::error::Error;
use std::fmt;
use std::path::Path;

/// Identifier of the budget-offer schema.
pub const OFFER_SCHEMA: &str = "saiakera.presupuesto-oferta.v1";
/// Identifier of the comparison-report schema.
pub const REPORT_SCHEMA: &str = "saiakera.presupuesto-informe.v1";
/// Reference simulated offer, as replaceable dated data.
#[allow(dead_code)]
pub const SIMULATED_OFFER_JSON: &str =
    include_str!("../tests/fixtures/presupuesto-simulado-40-160-12.json");

/// The comparison arguments are not usable.
pub const INVALID_ARGUMENT: &str = "invalid_argument";
/// The budget offer does not match the contract.
pub const INVALID_OFFER: &str = "invalid_oferta";
/// Two amounts to add declare different units.
pub const MIXED_UNITS: &str = "unidades_mezcladas";

/// Comparison error with stable code, message and path of the datum.
#[derive(Debug, Clone)]
pub struct BudgetError {
    /// Stable code, readable without interpreting human text.
    pub code: &'static str,
    /// Explanation for the person reading the error.
    pub message: String,
    /// Path of the failing datum, like `gasto_previo.unidad` (published v1 path).
    pub path: Option<String>,
}
impl BudgetError {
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
impl fmt::Display for BudgetError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.path {
            Some(p) => write!(f, "{}: {} ({})", self.code, self.message, p),
            None => write!(f, "{}: {}", self.code, self.message),
        }
    }
}
impl Error for BudgetError {}
impl Serialize for BudgetError {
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

fn valid_identifier(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.chars().all(|c| !c.is_whitespace() && !c.is_control())
}

fn valid_unit(unit: &str) -> bool {
    !unit.is_empty()
        && unit.len() <= 32
        && unit.chars().all(|c| !c.is_whitespace() && !c.is_control())
}

/// Exact amount with its declared unit: never a bare number.
/// The amount is an integer of the unit (`creditos`, the unit the
/// offer declares); with no unit there is no usable amount.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Amount {
    /// Integer amount in the declared unit.
    #[serde(rename = "cantidad", alias = "amount_value")]
    pub amount_value: u64,
    /// Exact unit of the amount (e.g. `creditos`, published value).
    #[serde(rename = "unidad", alias = "unit")]
    pub unit: String,
}
impl Amount {
    /// The amount as text with unit, e.g. `52 creditos`.
    pub fn text(&self) -> String {
        format!("{} {}", self.amount_value, self.unit)
    }
    fn validate(&self, path: &str) -> Result<(), BudgetError> {
        if !valid_unit(&self.unit) {
            return Err(BudgetError::with_path(
                INVALID_ARGUMENT,
                format!(
                    "Unit \"{}\" is empty, exceeds 32 characters or contains spaces: every amount declares its exact unit",
                    self.unit
                ),
                format!("{path}.unidad"),
            ));
        }
        Ok(())
    }
    fn add(&self, other: &Amount, path: &str) -> Result<Amount, BudgetError> {
        debug_assert_eq!(self.unit, other.unit);
        self.amount_value
            .checked_add(other.amount_value)
            .map(|amount_value| Amount {
                amount_value,
                unit: self.unit.clone(),
            })
            .ok_or_else(|| {
                BudgetError::with_path(
                    INVALID_ARGUMENT,
                    "The sum leaves the exact-representation budget",
                    path.to_string(),
                )
            })
    }
}

/// Declared resolution, in pixels: the same pair as
/// `request::Resolution`, repeated because this increment does not wire
/// modules together (see header).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct QuotedResolution {
    /// Width in pixels.
    #[serde(rename = "ancho", alias = "width")]
    pub width: u32,
    /// Height in pixels.
    #[serde(rename = "alto", alias = "height")]
    pub height: u32,
}
impl QuotedResolution {
    /// The resolution as text, e.g. `1920x1080`.
    pub fn text(self) -> String {
        format!("{}x{}", self.width, self.height)
    }
}

/// Identity of the quoted: that to which the offer was bound.
/// Changing any of these data invalidates the previous offer
/// (another resolution, prompt editing, reference or quality
/// change) and requires a new offer, never reusing amounts.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct QuotedIdentity {
    /// Quoted resolution.
    #[serde(rename = "resolucion", alias = "resolution")]
    pub resolution: QuotedResolution,
    /// Declared identity of the quoted prompt (identifier or
    /// opaque; never the prompt text, which goes nowhere).
    pub prompt_id: String,
    /// Identifiers of the used references, in declared order:
    /// the comparison is sensitive to the set and the order.
    #[serde(rename = "referencias", alias = "references")]
    pub references: Vec<String>,
    /// Quoted final quality, as a declared label (`1080p`).
    #[serde(rename = "calidad_final", alias = "final_quality")]
    pub final_quality: String,
}

/// Concept of an offer line.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Concept {
    /// The draft pass, already done in the illustrative case.
    #[serde(rename = "borrador", alias = "draft")]
    Draft,
    /// Substitute only the shot stretch over the draft.
    #[serde(rename = "sustitucion_parcial", alias = "partial_substitution")]
    PartialSubstitution,
    /// Regenerate the full sequence with a new pass.
    #[serde(rename = "pasada_completa", alias = "full_pass")]
    FullPass,
}
impl Concept {
    /// Stable name of the concept, for reasons and unquoted lines (published v1 value).
    pub fn name(self) -> &'static str {
        match self {
            Concept::Draft => "borrador",
            Concept::PartialSubstitution => "sustitucion_parcial",
            Concept::FullPass => "pasada_completa",
        }
    }
}

/// An offer line. With no amount (`None`) the line stays
/// “unquoted”: it is never valued at zero nor summed as zero.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct OfferLine {
    /// Quoted concept in this line.
    #[serde(rename = "concepto", alias = "concept")]
    pub concept: Concept,
    /// Quoted amount, or declared absence of quotation.
    #[serde(rename = "importe", alias = "amount")]
    pub amount: Option<Amount>,
    /// Quality the scenario using this line ends with.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[serde(rename = "calidad_final", alias = "final_quality")]
    pub final_quality: Option<String>,
    /// Declared description of the line.
    #[serde(default)]
    #[serde(rename = "descripcion", alias = "description")]
    pub description: String,
}

/// Declared origin of the offer. Simulated is always labeled as such
/// in the report.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum OfferOrigin {
    /// Values simulated locally (fixture), with no provider.
    #[serde(rename = "simulado", alias = "simulated")]
    Simulated,
    /// Document imported from a local file, as is.
    #[serde(rename = "importado", alias = "imported")]
    Imported,
}
impl OfferOrigin {
    /// Stable name of the origin (published v1 value).
    #[allow(dead_code)]
    pub fn name(self) -> &'static str {
        match self {
            OfferOrigin::Simulated => "simulado",
            OfferOrigin::Imported => "importado",
        }
    }
}

/// Offer or budget document of a job: offer identifier and
/// version, declared validity, the quoted identity and the
/// lines with amount and exact unit. It is imported or simulated
/// data; the comparator neither produces it nor checks it against any
/// provider.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BudgetOffer {
    /// Schema of the offer document.
    pub schema: String,
    /// Identifier of the offer.
    #[serde(rename = "oferta_id", alias = "offer_id")]
    pub offer_id: String,
    /// Version of the offer.
    #[serde(rename = "oferta_version", alias = "offer_version")]
    pub offer_version: u32,
    /// Identifier of the job it quotes.
    #[serde(rename = "trabajo_id", alias = "job_id")]
    pub job_id: String,
    /// Declared origin of the document (simulated or imported; published v1 values).
    #[serde(rename = "origen", alias = "origin")]
    pub origin: OfferOrigin,
    /// First day of validity, inclusive (`AAAA-MM-DD`).
    #[serde(rename = "vigente_desde", alias = "valid_from")]
    pub valid_from: String,
    /// Last day of validity, inclusive (`AAAA-MM-DD`).
    #[serde(rename = "vigente_hasta", alias = "valid_until")]
    pub valid_until: String,
    /// Identity of the quoted, to which the offer is bound.
    #[serde(rename = "identidad", alias = "identity")]
    pub identity: QuotedIdentity,
    /// Quoted lines, with no repeated concepts.
    #[serde(rename = "lineas", alias = "lines")]
    pub lines: Vec<OfferLine>,
}

fn validate_identity(identity: &QuotedIdentity, path: &str) -> Result<(), BudgetError> {
    if identity.resolution.width == 0 || identity.resolution.height == 0 {
        return Err(BudgetError::with_path(
            INVALID_ARGUMENT,
            "The quoted resolution cannot have zero pixels",
            format!("{path}.resolucion"),
        ));
    }
    if !valid_identifier(&identity.prompt_id) {
        return Err(BudgetError::with_path(
            INVALID_ARGUMENT,
            "The prompt identity is empty or contains spaces",
            format!("{path}.prompt_id"),
        ));
    }
    let mut seen: Vec<&str> = Vec::new();
    for (i, reference) in identity.references.iter().enumerate() {
        if !valid_identifier(reference) {
            return Err(BudgetError::with_path(
                INVALID_ARGUMENT,
                "A reference identifier is empty or contains spaces",
                format!("{path}.referencias[{i}]"),
            ));
        }
        if seen.contains(&reference.as_str()) {
            return Err(BudgetError::with_path(
                INVALID_ARGUMENT,
                format!("Reference \"{reference}\" is declared twice"),
                format!("{path}.referencias[{i}]"),
            ));
        }
        seen.push(reference);
    }
    if !valid_identifier(&identity.final_quality) {
        return Err(BudgetError::with_path(
            INVALID_ARGUMENT,
            "The quoted final quality is empty or contains spaces",
            format!("{path}.calidad_final"),
        ));
    }
    Ok(())
}

impl BudgetOffer {
    fn line(&self, concept: Concept) -> Option<&OfferLine> {
        self.lines.iter().find(|l| l.concept == concept)
    }
    fn validate(&self) -> Result<(), BudgetError> {
        if self.schema != OFFER_SCHEMA {
            return Err(BudgetError::new(
                INVALID_OFFER,
                format!(
                    "The offer schema is \"{}\", not \"{OFFER_SCHEMA}\"",
                    self.schema
                ),
            ));
        }
        if !valid_identifier(&self.offer_id) {
            return Err(BudgetError::with_path(
                INVALID_OFFER,
                "The offer identifier is empty or contains spaces",
                "offer_id".to_string(),
            ));
        }
        if self.offer_version == 0 {
            return Err(BudgetError::with_path(
                INVALID_OFFER,
                "The offer version cannot be zero",
                "offer_version".to_string(),
            ));
        }
        if !valid_identifier(&self.job_id) {
            return Err(BudgetError::with_path(
                INVALID_OFFER,
                "The job identifier is empty or contains spaces",
                "job_id".to_string(),
            ));
        }
        for (field, value) in [
            ("valid_from", &self.valid_from),
            ("valid_until", &self.valid_until),
        ] {
            if !is_valid_date(value) {
                return Err(BudgetError::with_path(
                    INVALID_OFFER,
                    format!("Date {field} \"{value}\" is not in AAAA-MM-DD form"),
                    field.to_string(),
                ));
            }
        }
        if self.valid_from > self.valid_until {
            return Err(BudgetError::new(
                INVALID_OFFER,
                format!(
                    "The validity window is inverted: {} .. {}",
                    self.valid_from, self.valid_until
                ),
            ));
        }
        validate_identity(&self.identity, "identidad")?;
        let mut seen: Vec<Concept> = Vec::new();
        for (i, line) in self.lines.iter().enumerate() {
            if seen.contains(&line.concept) {
                return Err(BudgetError::with_path(
                    INVALID_OFFER,
                    format!(
                        "Concept \"{}\" has two lines in the offer",
                        line.concept.name()
                    ),
                    format!("lineas[{i}].concepto"),
                ));
            }
            seen.push(line.concept);
            if let Some(amount) = &line.amount {
                amount.validate(&format!("lineas[{i}].importe"))?;
            }
            if let Some(quality) = &line.final_quality
                && !valid_identifier(quality)
            {
                return Err(BudgetError::with_path(
                    INVALID_OFFER,
                    "The final quality of the line is empty or contains spaces",
                    format!("lineas[{i}].calidad_final"),
                ));
            }
        }
        Ok(())
    }
}

/// The reference simulated offer, parsed from its declared
/// fixture. It is replaceable data: another offer is passed as a
/// document, without touching code.
pub fn simulated_offer() -> Result<BudgetOffer, BudgetError> {
    offer_from_str(SIMULATED_OFFER_JSON)
}

/// Parses an offer from local JSON text and validates it whole.
pub fn offer_from_str(text: &str) -> Result<BudgetOffer, BudgetError> {
    let offer: BudgetOffer =
        serde_json::from_str(text).map_err(|e| BudgetError::new(INVALID_OFFER, e.to_string()))?;
    offer.validate()?;
    Ok(offer)
}

/// Reads and parses an offer from a local file. It is the only
/// disk read of the module: no network or account access.
pub fn load_offer(path: &Path) -> Result<BudgetOffer, BudgetError> {
    let text = std::fs::read_to_string(path).map_err(|e| {
        BudgetError::with_path(
            INVALID_OFFER,
            format!("Could not read the local offer \"{}\": {e}", path.display()),
            path.display().to_string(),
        )
    })?;
    offer_from_str(&text)
}

/// Comparison scenario.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Scenario {
    /// Draft already done plus partial substitution of the stretch.
    #[serde(rename = "borrador_parcial", alias = "partial_draft")]
    PartialDraft,
    /// New full pass of the sequence.
    #[serde(rename = "pasada_completa", alias = "full_pass")]
    FullPass,
}
impl Scenario {
    /// Stable name of the scenario (published v1 value).
    pub fn name(self) -> &'static str {
        match self {
            Scenario::PartialDraft => "borrador_parcial",
            Scenario::FullPass => "pasada_completa",
        }
    }
}

/// Comparison request: the declared job (sequence and shot
/// to substitute), the current identity to check against the
/// quoted, the prior spend and the reserved declared by the
/// operator, the optional total limit and the chosen scenario.
/// Every field is declared data; none is inferred.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ComparisonRequest {
    /// Identifier of the job to compare.
    #[serde(rename = "trabajo_id", alias = "job_id")]
    pub job_id: String,
    /// Identifier of the job sequence.
    #[serde(rename = "secuencia_id", alias = "sequence_id")]
    pub sequence_id: String,
    /// Identifier of the shot to substitute.
    #[serde(rename = "plano_id", alias = "shot_id")]
    pub shot_id: String,
    /// Seconds of the stretch to substitute (e.g. 3).
    #[serde(rename = "sustitucion_segundos", alias = "substitution_seconds")]
    pub substitution_seconds: u64,
    /// Current identity of the job, to check against the quoted.
    #[serde(rename = "identidad_actual", alias = "current_identity")]
    pub current_identity: QuotedIdentity,
    /// Spend already incurred and declared (e.g. the draft), with its
    /// exact unit. It comes from no quotation.
    #[serde(rename = "gasto_previo", alias = "prior_spend")]
    pub prior_spend: Amount,
    /// Reserved or committed unspent amount, with its unit.
    #[serde(rename = "reservado", alias = "reserved")]
    pub reserved: Amount,
    /// Optional total limit for the chosen scenario, with its
    /// unit: the report shows the exact excess if exceeded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[serde(rename = "limite_total", alias = "total_limit")]
    pub total_limit: Option<Amount>,
    /// Scenario the operator has chosen.
    #[serde(rename = "escenario_elegido", alias = "chosen_scenario")]
    pub chosen_scenario: Scenario,
}
impl ComparisonRequest {
    fn validate(&self) -> Result<(), BudgetError> {
        for (field, value) in [
            ("trabajo_id", &self.job_id),
            ("secuencia_id", &self.sequence_id),
            ("plano_id", &self.shot_id),
        ] {
            if !valid_identifier(value) {
                return Err(BudgetError::with_path(
                    INVALID_ARGUMENT,
                    format!("Field {field} is empty or contains spaces"),
                    field.to_string(),
                ));
            }
        }
        if self.substitution_seconds == 0 {
            return Err(BudgetError::with_path(
                INVALID_ARGUMENT,
                "A job with zero substitution seconds compares nothing",
                "sustitucion_segundos".to_string(),
            ));
        }
        validate_identity(&self.current_identity, "identidad_actual")?;
        self.prior_spend.validate("gasto_previo")?;
        self.reserved.validate("reservado")?;
        if let Some(limit) = &self.total_limit {
            limit.validate("limite_total")?;
        }
        Ok(())
    }
}

/// Document nature of the report amounts: always a
/// quotation. No report field names a quoted amount
/// as spend incurred by the offer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum DocumentNature {
    /// The amounts are a quotation: a declared ceiling, not
    /// realized spend.
    #[serde(rename = "cotizacion", alias = "quotation")]
    Quotation,
}
impl DocumentNature {
    /// Stable name of the nature (published v1 value).
    #[allow(dead_code)]
    pub fn name(self) -> &'static str {
        match self {
            DocumentNature::Quotation => "cotizacion",
        }
    }
}

/// Reason the offer no longer serves this job: what
/// changed, with the values of both sides named.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct InvalidationReason {
    /// Stable code of the reason (`resolucion_distinta`, …; published v1 values).
    #[serde(rename = "codigo", alias = "code")]
    pub code: String,
    /// Explanation with the checked values.
    #[serde(rename = "mensaje", alias = "message")]
    pub message: String,
}

/// A needed unquoted line, named. Its amount is never
/// presented as zero.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct UnquotedLine {
    /// Unquoted concept (`sustitucion_parcial`, …; published v1 value).
    #[serde(rename = "concepto", alias = "concept")]
    pub concept: String,
    /// Why it is missing: absent line or line with no declared amount.
    #[serde(rename = "motivo", alias = "reason")]
    pub reason: String,
}

/// Report of a scenario: breakdown always into prior spend,
/// reserved and additional maximum, with exact units. With no
/// quotation the additional maximum and total stay absent and the
/// scenario is declared not comparable, with the line named.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ScenarioReport {
    /// Described scenario.
    #[serde(rename = "escenario", alias = "scenario")]
    pub scenario: Scenario,
    /// Readable arithmetic of the scenario, with amounts and units.
    #[serde(rename = "descripcion", alias = "description")]
    pub description: String,
    /// Prior spend already incurred, declared in the request.
    #[serde(rename = "gasto_previo", alias = "prior_spend")]
    pub prior_spend: Amount,
    /// Amount already reserved or committed unspent.
    #[serde(rename = "reservado", alias = "reserved")]
    pub reserved: Amount,
    /// Additional maximum this scenario would add: the corresponding
    /// quoted line. Absent if its quotation is missing.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(rename = "maximo_adicional", alias = "additional_maximum")]
    pub additional_maximum: Option<Amount>,
    /// Total of the scenario (prior + reserved + additional maximum).
    /// Absent if any line lacks quotation.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub total: Option<Amount>,
    /// Known floor of the total when quotation is missing: prior plus
    /// reserved. The real total is at least this amount.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(rename = "total_minimo_conocido", alias = "known_minimum_total")]
    pub known_minimum_total: Option<Amount>,
    /// `true` if the scenario can be compared: valid offer and
    /// quoted line with its unit.
    pub comparable: bool,
    /// Unquoted lines preventing closing the total, named.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[serde(rename = "lineas_sin_cotizar", alias = "unquoted_lines")]
    pub unquoted_lines: Vec<UnquotedLine>,
    /// Quality this scenario ends with, if the line declares it.
    /// declara.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[serde(rename = "calidad_final", alias = "final_quality")]
    pub final_quality: Option<String>,
}

/// Difference between the additional maxima of both scenarios.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AdditionalDifference {
    /// Additional maximum of the “draft + partial” scenario.
    #[serde(rename = "borrador_parcial", alias = "partial_draft")]
    pub partial_draft: Amount,
    /// Additional maximum of the “full pass” scenario.
    #[serde(rename = "pasada_completa", alias = "full_pass")]
    pub full_pass: Amount,
    /// Full pass minus partial, signed, in the common unit.
    #[serde(
        rename = "diferencia_completa_menos_parcial",
        alias = "full_minus_partial_difference"
    )]
    pub full_minus_partial_difference: i128,
    /// Exact unit of the difference.
    #[serde(rename = "unidad", alias = "unit")]
    pub unit: String,
}

/// Warning that the final qualities of both scenarios differ:
/// the cheaper scenario is not presented as equivalent without this
/// warning, with both qualities named.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct QualityWarning {
    /// Final quality of the “draft + partial” scenario, if
    /// declared; its absence is also warned.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(
        rename = "calidad_final_borrador_parcial",
        alias = "partial_draft_final_quality"
    )]
    pub partial_draft_final_quality: Option<String>,
    /// Final quality of the “full pass” scenario, if declared.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(
        rename = "calidad_final_pasada_completa",
        alias = "full_pass_final_quality"
    )]
    pub full_pass_final_quality: Option<String>,
    /// Readable explanation with both qualities named.
    #[serde(rename = "mensaje", alias = "message")]
    pub message: String,
}

/// Warning that the chosen scenario exceeds the given limit, with the
/// exact excess in the limit unit.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LimitWarning {
    /// Chosen scenario exceeding the limit.
    #[serde(rename = "escenario_elegido", alias = "chosen_scenario")]
    pub chosen_scenario: Scenario,
    /// Quoted total of the chosen scenario.
    #[serde(rename = "total_escenario_elegido", alias = "chosen_scenario_total")]
    pub chosen_scenario_total: Amount,
    /// Declared total limit.
    #[serde(rename = "limite", alias = "limit")]
    pub limit: Amount,
    /// Exact excess: scenario total minus the limit.
    #[serde(rename = "exceso", alias = "excess")]
    pub excess: Amount,
    /// Readable explanation with the three amounts and their units.
    #[serde(rename = "mensaje", alias = "message")]
    pub message: String,
}

/// Kind of local alternative offered when the limit is not enough.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum AlternativeKind {
    /// Substitute only the stretch over the already done draft.
    #[serde(rename = "sustitucion_parcial", alias = "partial_substitution")]
    PartialSubstitution,
    /// Add no new spend: stay with the current draft.
    #[serde(rename = "quedarse_en_el_borrador", alias = "stay_with_draft")]
    StayWithDraft,
}
impl AlternativeKind {
    /// Stable name of the alternative kind (published v1 value).
    #[allow(dead_code)]
    pub fn name(self) -> &'static str {
        match self {
            AlternativeKind::PartialSubstitution => "sustitucion_parcial",
            AlternativeKind::StayWithDraft => "quedarse_en_el_borrador",
        }
    }
}

/// Local alternative built only with already quoted lines or with
/// prior spend and reserved already declared: it never invents a new
/// price. Its total breaks down like a scenario's.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LocalAlternative {
    /// Which alternative is offered.
    #[serde(rename = "tipo", alias = "kind")]
    pub kind: AlternativeKind,
    /// Readable explanation of why it is local and what it includes.
    #[serde(rename = "descripcion", alias = "description")]
    pub description: String,
    /// Prior spend already incurred, declared in the request.
    #[serde(rename = "gasto_previo", alias = "prior_spend")]
    pub prior_spend: Amount,
    /// Amount already reserved or committed unspent.
    #[serde(rename = "reservado", alias = "reserved")]
    pub reserved: Amount,
    /// Additional maximum of the alternative. In “stay with the
    /// draft” it is truly zero (no new work added), not
    /// an unquoted line.
    #[serde(rename = "maximo_adicional", alias = "additional_maximum")]
    pub additional_maximum: Amount,
    /// Breakdown total of the alternative.
    pub total: Amount,
    /// `true` if the alternative total does not exceed the limit.
    #[serde(rename = "dentro_del_limite", alias = "within_limit")]
    pub within_limit: bool,
    /// Quality the alternative ends with, if known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[serde(rename = "calidad_final", alias = "final_quality")]
    pub final_quality: Option<String>,
}

/// Full report of the comparison. The offer may stay
/// invalid with its exact reasons: then no quoted amount
/// is reused and the report requires a new offer.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ComparisonReport {
    /// Schema of the report.
    pub schema: String,
    /// Identifier of the compared job.
    #[serde(rename = "trabajo_id", alias = "job_id")]
    pub job_id: String,
    /// Identifier of the sequence.
    #[serde(rename = "secuencia_id", alias = "sequence_id")]
    pub sequence_id: String,
    /// Identifier of the shot to substitute.
    #[serde(rename = "plano_id", alias = "shot_id")]
    pub shot_id: String,
    /// Seconds of the stretch to substitute.
    #[serde(rename = "sustitucion_segundos", alias = "substitution_seconds")]
    pub substitution_seconds: u64,
    /// Declared evaluation date (`AAAA-MM-DD`), injected by
    /// whoever calls: the logic never reads the system clock.
    #[serde(rename = "fecha_evaluacion", alias = "evaluation_date")]
    pub evaluation_date: String,
    /// Identifier of the checked offer.
    #[serde(rename = "oferta_id", alias = "offer_id")]
    pub offer_id: String,
    /// Version of the checked offer.
    #[serde(rename = "oferta_version", alias = "offer_version")]
    pub offer_version: u32,
    /// Declared origin of the offer.
    #[serde(rename = "origen_oferta", alias = "offer_origin")]
    pub offer_origin: OfferOrigin,
    /// `true` if the offer is simulated: its amounts are labeled test
    /// values, never real rates.
    #[serde(rename = "es_simulado", alias = "is_simulated")]
    pub is_simulated: bool,
    /// Nature of the amounts: always “cotizacion” (published v1 value).
    #[serde(rename = "naturaleza", alias = "nature")]
    pub nature: DocumentNature,
    /// `true` if the offer still serves the current job:
    /// same quoted identity and within its validity.
    #[serde(rename = "oferta_valida", alias = "offer_valid")]
    pub offer_valid: bool,
    /// Exact invalidation reasons, if any.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[serde(rename = "motivos_invalidacion", alias = "invalidation_reasons")]
    pub invalidation_reasons: Vec<InvalidationReason>,
    /// `true` if a new offer is needed: the previous one is
    /// invalidated and its amounts are not reused.
    #[serde(rename = "requiere_oferta_nueva", alias = "requires_new_offer")]
    pub requires_new_offer: bool,
    /// “Draft + partial substitution” scenario.
    #[serde(
        rename = "escenario_borrador_parcial",
        alias = "partial_draft_scenario"
    )]
    pub partial_draft_scenario: ScenarioReport,
    /// “New full pass” scenario.
    #[serde(rename = "escenario_pasada_completa", alias = "full_pass_scenario")]
    pub full_pass_scenario: ScenarioReport,
    /// Difference between additional maxima, if both close.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[serde(
        rename = "diferencia_entre_maximos_adicionales",
        alias = "additional_maxima_difference"
    )]
    pub additional_maxima_difference: Option<AdditionalDifference>,
    /// Warning of different final qualities, if any and they differ.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[serde(rename = "aviso_calidades", alias = "quality_warning")]
    pub quality_warning: Option<QualityWarning>,
    /// Warning of exceeded limit with the exact excess, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[serde(rename = "aviso_limite", alias = "limit_warning")]
    pub limit_warning: Option<LimitWarning>,
    /// Local alternative when the limit is not enough, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[serde(rename = "alternativa_local", alias = "local_alternative")]
    pub local_alternative: Option<LocalAlternative>,
}

fn invalidation_reasons(
    offer: &BudgetOffer,
    request: &ComparisonRequest,
    evaluation_date: &str,
) -> Vec<InvalidationReason> {
    let mut motivos = Vec::new();
    if offer.job_id != request.job_id {
        motivos.push(InvalidationReason {
            code: "trabajo_distinto".to_string(),
            message: format!(
                "The offer quotes job \"{}\" and the current job is \"{}\"",
                offer.job_id, request.job_id
            ),
        });
    }
    let quoted = &offer.identity;
    let current = &request.current_identity;
    if quoted.resolution != current.resolution {
        motivos.push(InvalidationReason {
            code: "resolucion_distinta".to_string(),
            message: format!(
                "The quoted resolution is {} and the current one is {}",
                quoted.resolution.text(),
                current.resolution.text()
            ),
        });
    }
    if quoted.prompt_id != current.prompt_id {
        motivos.push(InvalidationReason {
            code: "prompt_distinto".to_string(),
            message: format!(
                "The quoted prompt is \"{}\" and the current one is \"{}\": a prompt edit requires a new offer",
                quoted.prompt_id, current.prompt_id
            ),
        });
    }
    if quoted.references != current.references {
        motivos.push(InvalidationReason {
            code: "referencias_distintas".to_string(),
            message: format!(
                "The quoted references are [{}] and the current ones are [{}]",
                quoted.references.join(", "),
                current.references.join(", ")
            ),
        });
    }
    if quoted.final_quality != current.final_quality {
        motivos.push(InvalidationReason {
            code: "calidad_distinta".to_string(),
            message: format!(
                "The quoted final quality is \"{}\" and the current one is \"{}\"",
                quoted.final_quality, current.final_quality
            ),
        });
    }
    if evaluation_date < offer.valid_from.as_str() {
        motivos.push(InvalidationReason {
            code: "oferta_aun_no_vigente".to_string(),
            message: format!(
                "The offer is valid from {} to {} and the evaluation is {}: not yet valid",
                offer.valid_from, offer.valid_until, evaluation_date
            ),
        });
    } else if evaluation_date > offer.valid_until.as_str() {
        motivos.push(InvalidationReason {
            code: "oferta_caducada".to_string(),
            message: format!(
                "The offer was valid from {} to {} and the evaluation is {}: expired, requires a new offer",
                offer.valid_from, offer.valid_until, evaluation_date
            ),
        });
    }
    motivos
}

/// Requires a common unit among everything to be added; mixing
/// units is an explicit error, never a silent sum.
fn require_common_unit(amounts: &[(&Amount, &str)]) -> Result<(), BudgetError> {
    if let Some((first, _)) = amounts.first() {
        for (amount, path) in &amounts[1..] {
            if amount.unit != first.unit {
                return Err(BudgetError::with_path(
                    MIXED_UNITS,
                    format!(
                        "Amounts of different units are not added: \"{}\" versus \"{}\"",
                        first.unit, amount.unit
                    ),
                    (*path).to_string(),
                ));
            }
        }
    }
    Ok(())
}

fn scenario_report(
    scenario: Scenario,
    concept: Concept,
    additional_label: &str,
    offer: &BudgetOffer,
    request: &ComparisonRequest,
) -> Result<ScenarioReport, BudgetError> {
    let line = offer.line(concept);
    let final_quality = line.and_then(|l| l.final_quality.clone());
    let mut unquoted: Vec<UnquotedLine> = Vec::new();
    let additional: Option<Amount> = match line {
        None => {
            unquoted.push(UnquotedLine {
                concept: concept.name().to_string(),
                reason: format!("The offer declares no line \"{}\"", concept.name()),
            });
            None
        }
        Some(l) => match &l.amount {
            Some(amount) => Some(amount.clone()),
            None => {
                unquoted.push(UnquotedLine {
                    concept: concept.name().to_string(),
                    reason: format!(
                        "Line \"{}\" of the offer declares no amount",
                        concept.name()
                    ),
                });
                None
            }
        },
    };
    let prior_and_reserved = request.prior_spend.add(&request.reserved, "reservado")?;
    let (total, minimum, description) = match &additional {
        Some(additional) => {
            let total = prior_and_reserved.add(additional, "maximo_adicional")?;
            (
                Some(total.clone()),
                None,
                format!(
                    "{} (prior spend) + {} (reserved) + {} ({}; quotation) = {}",
                    request.prior_spend.text(),
                    request.reserved.text(),
                    additional.text(),
                    additional_label,
                    total.text()
                ),
            )
        }
        None => (
            None,
            Some(prior_and_reserved.clone()),
            format!(
                "{} (prior spend) + {} (reserved) + unquoted ({}): the total is at least {}",
                request.prior_spend.text(),
                request.reserved.text(),
                concept.name(),
                prior_and_reserved.text()
            ),
        ),
    };
    Ok(ScenarioReport {
        scenario,
        description,
        prior_spend: request.prior_spend.clone(),
        reserved: request.reserved.clone(),
        additional_maximum: additional,
        total,
        known_minimum_total: minimum,
        comparable: unquoted.is_empty(),
        unquoted_lines: unquoted,
        final_quality,
    })
}

fn invalidated_scenario(scenario: Scenario, request: &ComparisonRequest) -> ScenarioReport {
    ScenarioReport {
        scenario,
        description: format!(
            "Invalid offer for the current job: its amounts are not reused; a new offer is needed (declared prior spend is {}, reserved {})",
            request.prior_spend.text(),
            request.reserved.text()
        ),
        prior_spend: request.prior_spend.clone(),
        reserved: request.reserved.clone(),
        additional_maximum: None,
        total: None,
        known_minimum_total: None,
        comparable: false,
        unquoted_lines: Vec::new(),
        final_quality: None,
    }
}

fn quality_name(quality: &Option<String>) -> &str {
    quality.as_deref().unwrap_or("undeclared")
}

fn quality_warning(partial: &ScenarioReport, full: &ScenarioReport) -> Option<QualityWarning> {
    if partial.final_quality == full.final_quality {
        return None;
    }
    Some(QualityWarning {
        partial_draft_final_quality: partial.final_quality.clone(),
        full_pass_final_quality: full.final_quality.clone(),
        message: format!(
            "Final qualities differ: draft + partial substitution ends at \"{}\" and full pass at \"{}\"; the smaller total is not equivalent without this warning",
            quality_name(&partial.final_quality),
            quality_name(&full.final_quality)
        ),
    })
}

fn stay_alternative(
    offer: &BudgetOffer,
    request: &ComparisonRequest,
    limit: &Amount,
) -> Result<LocalAlternative, BudgetError> {
    let total = request.prior_spend.add(&request.reserved, "reservado")?;
    Ok(LocalAlternative {
        kind: AlternativeKind::StayWithDraft,
        description: format!(
            "Local alternative with no new spend: stay with the current draft ({} prior spend + {} reserved = {}), adding no quoted amount",
            request.prior_spend.text(),
            request.reserved.text(),
            total.text()
        ),
        prior_spend: request.prior_spend.clone(),
        reserved: request.reserved.clone(),
        additional_maximum: Amount {
            amount_value: 0,
            unit: total.unit.clone(),
        },
        within_limit: total.amount_value <= limit.amount_value,
        final_quality: offer
            .line(Concept::Draft)
            .and_then(|l| l.final_quality.clone()),
        total,
    })
}

fn partial_alternative(partial: &ScenarioReport, limit: &Amount) -> LocalAlternative {
    let total = partial
        .total
        .clone()
        .expect("the partial alternative requires the closed partial scenario");
    let additional = partial
        .additional_maximum
        .clone()
        .expect("the partial alternative requires the quoted additional maximum");
    LocalAlternative {
        kind: AlternativeKind::PartialSubstitution,
        description: format!(
            "Local alternative with what is already quoted: {} + {} + {} = {}, reusing the offer partial-substitution line without inventing any price",
            partial.prior_spend.text(),
            partial.reserved.text(),
            additional.text(),
            total.text()
        ),
        prior_spend: partial.prior_spend.clone(),
        reserved: partial.reserved.clone(),
        additional_maximum: additional,
        within_limit: total.amount_value <= limit.amount_value,
        final_quality: partial.final_quality.clone(),
        total,
    }
}

/// Compares two scenarios over a declared offer and request,
/// at the injected evaluation date.
///
/// With a valid offer, the report always breaks down prior spend,
/// reserved and additional maximum per scenario, warns if the
/// final qualities differ, and —if there is a limit and the chosen
/// scenario exceeds it— shows the exact excess and offers a
/// local alternative. With an invalid offer (different identity or
/// outside validity at the given date), no quoted amount is
/// reused: both scenarios stay not comparable and the report
/// requires a new offer with the exact reasons.
pub fn compare(
    offer: &BudgetOffer,
    request: &ComparisonRequest,
    evaluation_date: &str,
) -> Result<ComparisonReport, BudgetError> {
    if !is_valid_date(evaluation_date) {
        return Err(BudgetError::with_path(
            INVALID_ARGUMENT,
            format!("Evaluation date \"{evaluation_date}\" is not in AAAA-MM-DD form"),
            "fecha_evaluacion".to_string(),
        ));
    }
    offer.validate()?;
    request.validate()?;
    let motivos = invalidation_reasons(offer, request, evaluation_date);
    let offer_valid = motivos.is_empty();
    let (partial, full, diferencia, quality_notice, limit_notice, alternative) = if offer_valid {
        let mut to_add: Vec<(&Amount, &str)> = vec![
            (&request.prior_spend, "gasto_previo"),
            (&request.reserved, "reservado"),
        ];
        for concept in [Concept::PartialSubstitution, Concept::FullPass] {
            if let Some(amount) = offer.line(concept).and_then(|l| l.amount.as_ref()) {
                to_add.push((amount, "lineas.importe"));
            }
        }
        if let Some(limit) = &request.total_limit {
            to_add.push((limit, "limite_total"));
        }
        require_common_unit(&to_add)?;
        let partial = scenario_report(
            Scenario::PartialDraft,
            Concept::PartialSubstitution,
            &format!("partial substitution of {} s", request.substitution_seconds),
            offer,
            request,
        )?;
        let full = scenario_report(
            Scenario::FullPass,
            Concept::FullPass,
            "new full pass",
            offer,
            request,
        )?;
        let diferencia = match (&partial.additional_maximum, &full.additional_maximum) {
            (Some(a), Some(b)) => Some(AdditionalDifference {
                partial_draft: a.clone(),
                full_pass: b.clone(),
                full_minus_partial_difference: i128::from(b.amount_value)
                    - i128::from(a.amount_value),
                unit: b.unit.clone(),
            }),
            _ => None,
        };
        let quality_notice = quality_warning(&partial, &full);
        let (mut limit_notice, mut alternative) = (None, None);
        if let Some(limit) = &request.total_limit {
            let chosen = match request.chosen_scenario {
                Scenario::PartialDraft => &partial,
                Scenario::FullPass => &full,
            };
            if let Some(total) = &chosen.total
                && total.amount_value > limit.amount_value
            {
                let excess = Amount {
                    amount_value: total.amount_value - limit.amount_value,
                    unit: total.unit.clone(),
                };
                limit_notice = Some(LimitWarning {
                    chosen_scenario: request.chosen_scenario,
                    chosen_scenario_total: total.clone(),
                    limit: limit.clone(),
                    excess: excess.clone(),
                    message: format!(
                        "Chosen scenario {} sums {} and the total limit is {}; the exact excess is {}",
                        request.chosen_scenario.name(),
                        total.text(),
                        limit.text(),
                        excess.text()
                    ),
                });
            }
            let chosen_closed_within = chosen
                .total
                .as_ref()
                .is_some_and(|t| t.amount_value <= limit.amount_value);
            if !chosen_closed_within {
                alternative = Some(match request.chosen_scenario {
                    Scenario::FullPass
                        if partial.comparable
                            && partial
                                .total
                                .as_ref()
                                .is_some_and(|t| t.amount_value <= limit.amount_value) =>
                    {
                        partial_alternative(&partial, limit)
                    }
                    _ => stay_alternative(offer, request, limit)?,
                });
            }
        }
        (
            partial,
            full,
            diferencia,
            quality_notice,
            limit_notice,
            alternative,
        )
    } else {
        (
            invalidated_scenario(Scenario::PartialDraft, request),
            invalidated_scenario(Scenario::FullPass, request),
            None,
            None,
            None,
            None,
        )
    };
    Ok(ComparisonReport {
        schema: REPORT_SCHEMA.to_string(),
        job_id: request.job_id.clone(),
        sequence_id: request.sequence_id.clone(),
        shot_id: request.shot_id.clone(),
        substitution_seconds: request.substitution_seconds,
        evaluation_date: evaluation_date.to_string(),
        offer_id: offer.offer_id.clone(),
        offer_version: offer.offer_version,
        offer_origin: offer.origin,
        is_simulated: offer.origin == OfferOrigin::Simulated,
        nature: DocumentNature::Quotation,
        offer_valid,
        invalidation_reasons: motivos,
        requires_new_offer: !offer_valid,
        partial_draft_scenario: partial,
        full_pass_scenario: full,
        additional_maxima_difference: diferencia,
        quality_warning: quality_notice,
        limit_warning: limit_notice,
        local_alternative: alternative,
    })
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

    fn base_request(offer: &BudgetOffer) -> ComparisonRequest {
        ComparisonRequest {
            job_id: offer.job_id.clone(),
            sequence_id: "paso".to_string(),
            shot_id: "S08".to_string(),
            substitution_seconds: 3,
            current_identity: offer.identity.clone(),
            prior_spend: Amount {
                amount_value: 40,
                unit: "creditos".to_string(),
            },
            reserved: Amount {
                amount_value: 0,
                unit: "creditos".to_string(),
            },
            total_limit: None,
            chosen_scenario: Scenario::FullPass,
        }
    }

    /// SAI-126: the evaluation date follows the shared calendar rule
    /// and keeps its `invalid_argument`/`fecha_evaluacion` contract.
    #[test]
    fn impossible_evaluation_dates_are_rejected() {
        let offer = simulated_offer().unwrap();
        for bad in IMPOSSIBLE {
            let error = compare(&offer, &base_request(&offer), bad).unwrap_err();
            assert_eq!(error.code, INVALID_ARGUMENT, "{bad}: {error}");
            assert_eq!(error.path.as_deref(), Some("fecha_evaluacion"), "{bad}");
        }
    }

    /// SAI-126: both offer validity endpoints follow the same rule
    /// and keep their `invalid_oferta` code and field path.
    #[test]
    fn impossible_validity_endpoints_are_rejected() {
        for bad in IMPOSSIBLE {
            let mut offer = simulated_offer().unwrap();
            offer.valid_from = bad.to_string();
            let error = compare(&offer, &base_request(&offer), "2026-12-18").unwrap_err();
            assert_eq!(error.code, INVALID_OFFER, "valid_from {bad}: {error}");
            assert_eq!(
                error.path.as_deref(),
                Some("valid_from"),
                "valid_from {bad}"
            );

            let mut offer = simulated_offer().unwrap();
            offer.valid_until = bad.to_string();
            let error = compare(&offer, &base_request(&offer), "2026-12-18").unwrap_err();
            assert_eq!(error.code, INVALID_OFFER, "valid_until {bad}: {error}");
            assert_eq!(
                error.path.as_deref(),
                Some("valid_until"),
                "valid_until {bad}"
            );
        }
    }

    /// SAI-126: real dates stay accepted — the inclusive last day
    /// evaluates a valid offer, and a leap day outside the window is
    /// a comparable report with invalidation reasons, not an error.
    #[test]
    fn real_dates_are_accepted() {
        let offer = simulated_offer().unwrap();
        let report = compare(&offer, &base_request(&offer), "2026-12-31").unwrap();
        assert!(report.offer_valid);
        let report = compare(&offer, &base_request(&offer), "2024-02-29").unwrap();
        assert!(!report.offer_valid);
        assert!(report.requires_new_offer);
    }
}
