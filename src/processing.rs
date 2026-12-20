//! Full processing of an authorized generation through a
//! replaceable adapter (SAI-036): preparation → budget →
//! authorization → sending → querying → receipt → comparator.
//!
//! **Name.** *Processing* is the whole journey of the case file: it is not
//! only the transport (there is its own seam for that,
//! ![`TransportAdapter`]) nor a generic “orchestration”. The
//! module composes the already verified pieces without modifying them:
//! `request` (SAI-031) prepares, `budget` (SAI-032) checks the
//! current offer, `authorization` (SAI-033) reserves/sends/reconciles
//! in its persistent ledger, and `received` (SAI-034) imports the take
//! and locates the first deviation against the guide. `style` (SAI-029)
//! acts as guardian: it provides the `Role` type (via `request`) and the
//! `Classification` against the revelation of each material.
//!
//! **No real sending.** There is no network, accounts or credits: the
//! default adapter is [`TransportSimulator`], an in-process double
//! behind the seam. No real adapter exists in this
//! increment and this ticket grants no permission to upload data or
//! spend credits; a future adapter inherits the same contract
//! !(receive only the authorized envelope, answer to query) without
//! touching this module. The CLI wiring (`processing run|state`
//! in `main.rs`, after integrating SAI-030) declares this module in the
//! binary with the same convention as its siblings and programs
//! the simulator per process; the module is also declared in
//! `lib.rs` (see there).
//!
//! **The envelope.** The only thing the adapter receives is
//! ![`TransportEnvelope`], built from the already authorized intention
//! and the already declared plan: identifiers and Blake3 hashes of the
//! declared references (motion and aspect, with their role),
//! plan parameters (mode, resolution, durations, requested
//! frames) and the quoted identity (prompt, quality, reserved
//! amount with unit). Never the destination account (only its
//! `opaque:<8 hex>` fingerprint appears in the report, as in SAI-033),
//! never credentials (their presence is declared
//! as a flag, never as a value) and never material undeclared
//! in the plan: processing stops sending if a material is not
//! in the plan, if any is missing, or if a reference is declared
//! `Revealing` (style guardian). `Unclassified` references
//! may leave marked in the report for
//! review, as in SAI-029. The common ledger is the authority
//! across execution directories (SAI-128): before any send the
//! operation's ledger state is re-read, so a reservation another
//! client already sent uncertain (or confirmed) is adopted here
//! without touching the adapter — never a second send — and only
//! explicit reconciliation resumes an uncertain operation.
//!
//! **Seam with `authorization`.** The public API of SAI-033 moves the
//! ledger only through its concrete `FakeProvider`, and this
//! increment does not modify that module. So sending is a declared
//! 1:1 translation: the adapter answers first
//! !(accepts/confirms/timeout/prior rejection) and processing applies
//! that same outcome to the ledger with a mirror `FakeProvider`
//! programmed accordingly, checking that the `response_id`
//! coincides (the simulator derives `fake-<operation>-<n>` per
//! accepted operation, the same SAI-033 formula). The logic of
//! reservation, caps, validity and single reconciliation is not duplicated:
//! it lives only in `authorization`. A real adapter would replace the
//! simulator behind the trait; the translation to the ledger would
//! still be this same step.
//!
//! **Firewall (AC2).** Without send permission, without declared
//! credentials or with an invalid/expired offer, the adapter
//! registers zero uploads and zero generations: processing stops
//! at the named section before calling `send`. Denial for
//! permission/validity is also recorded in the authorization ledger
//! !(via its own `send`, which does not call the double).
//! If the provider declares no idempotency key, a
//! crash after sending leaves processing in
//! `enviada_incierta_exige_conciliacion` (published v1 phase value): it never resends; it requires
//! `reconcile_explicitly` (delegating to `authorization::reconcile`,
//! a single application per response) and any retry requires
//! a new intention with new authorization.
//!
//! **Persistence and recovery.** The processing state lives in
//! `tramite.json` (published file name) inside the declared directory, rewritten via
//! temporary file + rename on each transition (same pattern as
//! SAI-033), and links the authorization `operation_id`, the
//! adapter `provider_id` and the exact sent envelope. On
//! reopening ([`Processing::open`]) identity and phase are recovered; with the
//! same in-process adapter the journey can continue by
//! `query`. Declared limit: the simulator's in-memory record
//! does not survive a new process (it is an in-process double);
//! a real adapter would resolve `query` by
//! `provider_id` against the provider, but here a new
//! simulator answers `not_found` and processing stops without
//! resending. No recovery that does not exist is faked.
//!
//! **Honest report (AC3).** Every report declares
//! `execution_nature: contrato_simulado` (published v1 value) and
//! `remote_capability: sin_verificar` (published v1 value) by default. Remote capability
//! only moves to `verificada_externa` (published v1 value) by registering a
//! certification with attributable receipt (who, when, what was
//! executed, fingerprint) **and** an independent authorization from the
//! job's (authorizer different from the client that processed); without
//! both, registration is rejected. Not even then does the nature
//! of *this* execution change, which was simulated. Amounts are
//! always named simulated reservation/quotation, never a charge.
use crate::authorization::{
    AuthorizationStore, AuthorizedMaterial, FakeProvider, IntentionIdentity, OperationState,
    ProgrammedResponse, ProviderResponse, SendOutcome, Validity,
};
use crate::budget::{Amount, BudgetOffer, ComparisonReport, ComparisonRequest, compare};
use crate::calendar::is_valid_date;
use crate::received::{DeclaredProvenance, GuideRef};
use crate::request::{ProviderCatalog, Rate, Request, RequestPlan, Verdict};
use crate::style::Classification;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::error::Error;
use std::fmt;
use std::path::{Path, PathBuf};

/// Identifier of the persisted processing-state schema.
pub const STATE_SCHEMA: &str = "saiakera.tramite-estado.v1";
/// Identifier of the processing-report schema.
pub const REPORT_SCHEMA: &str = "saiakera.tramite-informe.v1";
/// Name of the state file inside the declared directory.
pub const STATE_FILE: &str = "tramite.json";

/// The processing arguments are not usable.
pub const INVALID_ARGUMENT: &str = "invalid_argument";
/// The state directory already contains a processing.
pub const DESTINATION_EXISTS: &str = "destination_exists";
/// The requested transition does not exist from the current phase.
pub const INVALID_TRANSITION: &str = "transicion_invalida";
/// Resend denied: an accepted send already happened for this operation.
pub const RESEND_DENIED: &str = "reenvio_denegado";
/// The adapter response does not match the one applied to the ledger.
pub const RESPONSE_MISMATCH: &str = "respuesta_no_coincide";
/// The persisted state cannot be read or does not match the contract.
pub const INVALID_STORE: &str = "almacen_invalido";
/// The external certification lacks an attributable receipt.
#[allow(dead_code)]
pub const WITHOUT_RECEIPT: &str = "sin_comprobante_atribuible";
/// The external certification lacks independent authorization.
#[allow(dead_code)]
pub const WITHOUT_INDEPENDENT_AUTHORIZATION: &str = "sin_autorizacion_independiente";

/// Processing error with stable code, message and path of the datum.
#[derive(Debug, Clone)]
pub struct ProcessingError {
    /// Stable code, readable without interpreting human text.
    pub code: &'static str,
    /// Explanation for the person reading the error.
    pub message: String,
    /// Path of the failing datum, like `materiales[0]` (published v1 path).
    pub path: Option<String>,
}
impl ProcessingError {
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
impl fmt::Display for ProcessingError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.path {
            Some(p) => write!(f, "{}: {} ({})", self.code, self.message, p),
            None => write!(f, "{}: {}", self.code, self.message),
        }
    }
}
impl Error for ProcessingError {}
impl Serialize for ProcessingError {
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

fn valid_hash(hash: &str) -> bool {
    hash.len() == 64
        && hash
            .chars()
            .all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c))
}

/// Opaque fingerprint of the destination account, as in SAI-033:
/// 8 hex of the value's Blake3; the report never carries the value.
fn opaque_fingerprint(value: &str) -> String {
    format!(
        "opaca:{}",
        &blake3::hash(value.as_bytes()).to_hex().as_str()[..8]
    )
}

/// Nature of the processing execution. In this increment only
/// `SimulatedContract` is produced: no real adapter exists and no
/// path of this module fabricates a real execution. `RealExecution`
/// stays declared so simulated/real vocabulary is the
/// same when a real adapter exists behind the seam; registering an
/// external certification (below) does not make this execution real.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ExecutionNature {
    /// Contract exercised against the in-process simulator.
    #[serde(rename = "contrato_simulado", alias = "simulated_contract")]
    SimulatedContract,
    /// Real execution against a provider (no adapter in this
    /// increment; declared only as report vocabulary).
    #[allow(dead_code)]
    #[serde(rename = "ejecucion_real", alias = "real_execution")]
    RealExecution,
}
impl ExecutionNature {
    /// Stable name of the nature, for the report (published v1 value).
    pub fn name(self) -> &'static str {
        match self {
            ExecutionNature::SimulatedContract => "contrato_simulado",
            ExecutionNature::RealExecution => "ejecucion_real",
        }
    }
}

/// State of the declared remote capability in the report. By
/// default `Unverified`: the simulator passing the contract does not
/// verify any real provider. Only an external certification
/// with attributable receipt and independent authorization moves it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum RemoteCapability {
    /// No external certification registered: unverified.
    #[serde(rename = "sin_verificar", alias = "unverified")]
    Unverified,
    /// External certification registered with receipt and
    /// independent authorization (see [`RegisteredCertification`]).
    #[serde(rename = "verificada_externa", alias = "externally_verified")]
    ExternallyVerified,
}
impl RemoteCapability {
    /// Stable name of the capability (published v1 value).
    pub fn name(self) -> &'static str {
        match self {
            RemoteCapability::Unverified => "sin_verificar",
            RemoteCapability::ExternallyVerified => "verificada_externa",
        }
    }
}

/// A motion reference as it leaves in the envelope: the
/// declared identifier, its authorized hash and size and its
/// declared duration. Neither bytes nor paths: only identity.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EnvelopeMotionReference {
    /// Declared identifier of the reference.
    pub id: String,
    /// Blake3 hash of the authorized material (64 lowercase hex).
    pub blake3_hex: String,
    /// Size of the authorized material, in bytes.
    #[serde(rename = "tamano_bytes", alias = "size_bytes")]
    pub size_bytes: u64,
    /// Declared frames of the reference.
    #[serde(rename = "fotogramas", alias = "frames")]
    pub frames: u64,
    /// Declared rate of the reference.
    #[serde(rename = "ritmo", alias = "rate")]
    pub rate: Rate,
}

/// An aspect reference as it leaves in the envelope, with its role
/// of SAI-029 (`estilo`, `escena`, `sujeto`; published v1 values).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EnvelopeAspectReference {
    /// Declared identifier of the reference.
    pub id: String,
    /// Declared role of the aspect reference.
    #[serde(rename = "rol", alias = "role")]
    pub role: crate::style::Role,
    /// Blake3 hash of the authorized material (64 lowercase hex).
    pub blake3_hex: String,
    /// Size of the authorized material, in bytes.
    #[serde(rename = "tamano_bytes", alias = "size_bytes")]
    pub size_bytes: u64,
}

/// The exact envelope the adapter receives when sending: everything
/// authorized and declared, nothing more. It contains no destination
/// account, no credentials, no material outside the plan. It is the
/// sole argument of [`TransportAdapter::send`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TransportEnvelope {
    /// Linked authorization operation (`op-…` of SAI-033).
    #[serde(rename = "operacion_id", alias = "operation_id")]
    pub operation_id: String,
    /// Declared job.
    #[serde(rename = "trabajo_id", alias = "job_id")]
    pub job_id: String,
    /// Mode of the prepared request, stable name (published v1 value).
    #[serde(rename = "modo", alias = "mode")]
    pub mode: String,
    /// Catalog applied at preparation (identifier and version).
    #[serde(rename = "catalogo_id", alias = "catalog_id")]
    pub catalog_id: String,
    /// Version of the applied catalog.
    #[serde(rename = "catalogo_version", alias = "catalog_version")]
    pub catalog_version: u32,
    /// Target resolution (width in pixels).
    #[serde(rename = "resolucion_ancho", alias = "resolution_width")]
    pub resolution_width: u32,
    /// Target resolution (height in pixels).
    #[serde(rename = "resolucion_alto", alias = "resolution_height")]
    pub resolution_height: u32,
    /// Frames of the declared source.
    #[serde(rename = "fotogramas_fuente", alias = "source_frames")]
    pub source_frames: u64,
    /// Rate of the declared source.
    #[serde(rename = "ritmo_fuente", alias = "source_rate")]
    pub source_rate: Rate,
    /// Resulting frames after the plan adjustment.
    #[serde(rename = "fotogramas_resultantes", alias = "resulting_frames")]
    pub resulting_frames: u64,
    /// Resulting seconds (numerator of the exact fraction).
    #[serde(
        rename = "segundos_resultantes_numerador",
        alias = "resulting_seconds_numerator"
    )]
    pub resulting_seconds_numerator: u64,
    /// Resulting seconds (denominator of the exact fraction).
    #[serde(
        rename = "segundos_resultantes_denominador",
        alias = "resulting_seconds_denominator"
    )]
    pub resulting_seconds_denominator: u64,
    /// Declared, authorized motion references.
    #[serde(rename = "referencias_movimiento", alias = "motion_references")]
    pub motion_references: Vec<EnvelopeMotionReference>,
    /// Declared, authorized aspect references, with their role.
    #[serde(rename = "referencias_aspecto", alias = "aspect_references")]
    pub aspect_references: Vec<EnvelopeAspectReference>,
    /// Label of the requested initial frame, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[serde(rename = "fotograma_inicial", alias = "initial_frame")]
    pub initial_frame: Option<String>,
    /// Label of the requested final frame, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[serde(rename = "fotograma_final", alias = "final_frame")]
    pub final_frame: Option<String>,
    /// Declared identity of the quoted prompt (never its text).
    pub prompt_id: String,
    /// Quoted final quality, declared label.
    #[serde(rename = "calidad_final", alias = "final_quality")]
    pub final_quality: String,
    /// Amount reserved in the authorization, with its exact unit.
    #[serde(rename = "importe_reservado", alias = "reserved_amount")]
    pub reserved_amount: Amount,
}

/// Query to the adapter about a send's state/outcome.
/// It carries only the two linking identifiers: the local
/// operation and the identifier the adapter returned on acceptance.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TransportQuery {
    /// Authorization operation queried.
    #[serde(rename = "operacion_id", alias = "operation_id")]
    pub operation_id: String,
    /// Adapter job identifier, if it returned one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[serde(rename = "proveedor_id", alias = "provider_id")]
    pub provider_id: Option<String>,
}

/// The material the adapter delivers when the job is
/// ready: where the received take comes from and the provider
/// response that reconciles it in the ledger. The source is optional in
/// the type because a provider may confirm without delivering
/// material in this contract; processing stops if it is missing.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TransportOutcome {
    /// Identifier of the adapter job.
    #[serde(rename = "proveedor_id", alias = "provider_id")]
    pub provider_id: String,
    /// Provider response about the operation (to reconcile).
    #[serde(rename = "respuesta", alias = "response")]
    pub response: ProviderResponse,
    /// Local path of the delivered material, if there was one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[serde(rename = "fuente", alias = "source")]
    pub source: Option<PathBuf>,
}

/// Immediate adapter response to a send.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TransportSendOutcome {
    /// Accepted and confirmed in the same call, with its response.
    Confirmed(ProviderResponse),
    /// Accepted with no response to the client (timeout after acceptance): the
    /// job exists at the provider but its outcome can only be
    /// known by querying/reconciling.
    TimeoutAfterAcceptance {
        /// Job identifier returned on acceptance.
        provider_id: String,
        /// Late response a later query will deliver.
        late_response: ProviderResponse,
    },
    /// Accepted and the outcome will be ready after more queries:
    /// normal polling, not a crash.
    Pending {
        /// Job identifier returned on acceptance.
        provider_id: String,
        /// Queries until the outcome is ready.
        queries_until_ready: u32,
    },
    /// Rejected before accepting: no job is recorded
    /// and the reservation stays retryable in the ledger.
    RejectedEarly,
}

/// State the adapter returns when querying a job.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TransportQueryState {
    /// Still no outcome; queries remain until ready.
    Pending {
        /// Remaining queries until the outcome.
        remaining_queries: u32,
    },
    /// Outcome ready, with the material and the response.
    Ready(TransportOutcome),
    /// The adapter does not know that job (e.g. a new
    /// simulator after a restart): no state is invented.
    NotFound,
}

/// The only send/query integration with a provider that
/// this increment grants: a local seam with two operations.
/// Any future adapter (real network or not) is substituted behind
/// this trait without touching processing or the authorization ledger,
/// and inherits the same contract over envelope and query.
pub trait TransportAdapter {
    /// Sends the already authorized envelope (uploads the references and
    /// requests generation in a single contract operation).
    /// It must only be called with permission, declared credentials and
    /// current authorization: processing guarantees and proves it.
    fn send(&mut self, envelope: &TransportEnvelope) -> TransportSendOutcome;
    /// Queries the state/outcome of an accepted job.
    fn query(&mut self, consulta: &TransportQuery) -> TransportQueryState;
    /// Whether the provider declares an idempotency key for
    /// sending. Declaring it absent does not change the firewall: a
    /// crash after sending requires reconciliation in any case.
    fn declared_idempotency(&self) -> bool;
}

/// Simulator programmed response for the next send.
/// Closed by default, like SAI-033's double: unprogrammed,
/// it rejects before accepting and records no job at all.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProgrammedTransportResponse {
    /// Accepts, confirms in the same call and delivers the programmed
    /// outcome when queried.
    ImmediateSuccess,
    /// Accepts with no response to the client (timeout after acceptance); the
    /// outcome is ready for the first query.
    TimeoutAfterAcceptance,
    /// Accepts and the outcome is ready after N queries
    /// (`queries_until_ready` returns `Pending` before).
    Pending {
        /// Queries needed until the outcome is ready.
        queries_until_ready: u32,
    },
    /// Rejects before accepting: no job is recorded.
    PriorRejection,
}

/// A send the simulator accepted: the exact received envelope and the
/// returned job identifier. It is proof of what truly left
/// toward the adapter (and of what did not leave).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecordedTransportSend {
    /// Simulator job identifier (`sim-<op>-<n>`).
    pub provider_id: String,
    /// The exact envelope received at `send`.
    pub envelope: TransportEnvelope,
}

#[derive(Clone, Debug)]
struct SimulatedJob {
    provider_id: String,
    response: ProviderResponse,
    remaining_queries: u32,
    source: Option<PathBuf>,
}

/// In-process transport simulator: the default seam implementation
/// and the double of the contractual tests.
/// It counts uploads and generations separately (each received `send`
/// is a reference upload plus a generation request),
/// stores each accepted envelope and answers as programmed.
/// Unprogrammed, it rejects before accepting, and without declared
/// idempotency (by default) a crash after sending is only resolved
/// by reconciling, never by resending.
#[derive(Clone, Debug, Default)]
#[allow(dead_code)]
pub struct TransportSimulator {
    scheduled: VecDeque<ProgrammedTransportResponse>,
    next_send_result: Option<PathBuf>,
    sends: Vec<RecordedTransportSend>,
    jobs: Vec<SimulatedJob>,
    uploads: usize,
    generations: usize,
    queries: usize,
    idempotency: bool,
}
#[allow(dead_code)]
impl TransportSimulator {
    /// A simulator with no programmed responses, no outcome and
    /// no declared idempotency key.
    pub fn new() -> Self {
        Self::default()
    }
    /// Programs the response of the next send.
    pub fn schedule(&mut self, response: ProgrammedTransportResponse) {
        self.scheduled.push_back(response);
    }
    /// Declares the local material the next accepted send
    /// will deliver as outcome when queried (a synthetic
    /// fixture created by whoever tests).
    pub fn next_send_result(&mut self, source: impl Into<PathBuf>) {
        self.next_send_result = Some(source.into());
    }
    /// Declares whether the simulated provider has an idempotency key.
    pub fn declare_idempotency(&mut self, declarada: bool) {
        self.idempotency = declarada;
    }
    /// Upload calls received (each `send` counts one).
    pub fn uploads(&self) -> usize {
        self.uploads
    }
    /// Requested generations (each `send` counts one).
    pub fn generations(&self) -> usize {
        self.generations
    }
    /// Queries received.
    pub fn queries(&self) -> usize {
        self.queries
    }
    /// Accepted sends, with each one's exact envelope.
    pub fn sends(&self) -> &[RecordedTransportSend] {
        &self.sends
    }
    fn aceptar(
        &mut self,
        envelope: &TransportEnvelope,
        remaining_queries: u32,
    ) -> (String, ProviderResponse) {
        // The same SAI-033 formula per accepted operation, so
        // the translation to the ledger coincides in the response_id.
        let n = self
            .sends
            .iter()
            .filter(|e| e.envelope.operation_id == envelope.operation_id)
            .count()
            + 1;
        let provider_id = format!("sim-{}-{n}", envelope.operation_id);
        let response = ProviderResponse {
            response_id: format!("fake-{}-{n}", envelope.operation_id),
            operation_id: envelope.operation_id.clone(),
            outcome: crate::authorization::ProviderOutcome::Confirmed,
        };
        self.sends.push(RecordedTransportSend {
            provider_id: provider_id.clone(),
            envelope: envelope.clone(),
        });
        self.jobs.push(SimulatedJob {
            provider_id: provider_id.clone(),
            response: response.clone(),
            remaining_queries,
            source: self.next_send_result.take(),
        });
        (provider_id, response)
    }
}
impl TransportAdapter for TransportSimulator {
    fn send(&mut self, envelope: &TransportEnvelope) -> TransportSendOutcome {
        self.uploads += 1;
        self.generations += 1;
        match self
            .scheduled
            .pop_front()
            .unwrap_or(ProgrammedTransportResponse::PriorRejection)
        {
            ProgrammedTransportResponse::PriorRejection => TransportSendOutcome::RejectedEarly,
            ProgrammedTransportResponse::ImmediateSuccess => {
                let (_, response) = self.aceptar(envelope, 0);
                TransportSendOutcome::Confirmed(response)
            }
            ProgrammedTransportResponse::TimeoutAfterAcceptance => {
                let (provider_id, response) = self.aceptar(envelope, 0);
                TransportSendOutcome::TimeoutAfterAcceptance {
                    provider_id,
                    late_response: response,
                }
            }
            ProgrammedTransportResponse::Pending {
                queries_until_ready,
            } => {
                let (provider_id, _) = self.aceptar(envelope, queries_until_ready);
                TransportSendOutcome::Pending {
                    provider_id,
                    queries_until_ready,
                }
            }
        }
    }
    fn query(&mut self, consulta: &TransportQuery) -> TransportQueryState {
        self.queries += 1;
        let job = self.jobs.iter_mut().find(|t| {
            consulta.provider_id.as_deref() == Some(t.provider_id.as_str())
                || (consulta.provider_id.is_none()
                    && t.response.operation_id == consulta.operation_id)
        });
        let Some(job) = job else {
            return TransportQueryState::NotFound;
        };
        if job.remaining_queries > 0 {
            job.remaining_queries -= 1;
            return TransportQueryState::Pending {
                remaining_queries: job.remaining_queries,
            };
        }
        TransportQueryState::Ready(TransportOutcome {
            provider_id: job.provider_id.clone(),
            response: job.response.clone(),
            source: job.source.clone(),
        })
    }
    fn declared_idempotency(&self) -> bool {
        self.idempotency
    }
}

/// A declared material for authorization: identifier, Blake3
/// hash and size (bytes never leave), plus its classification
/// against SAI-029's revelation. The processing guardian uses
/// that classification as is: `Revealing` never leaves;
/// `Unclassified` leaves marked for review in the report.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DeclaredMaterial {
    /// Declared identifier of the material (must coincide with a
    /// plan reference).
    #[serde(rename = "identificador", alias = "identifier")]
    pub identifier: String,
    /// Blake3 hash of the material (64 lowercase hex).
    pub blake3_hex: String,
    /// Size of the material in bytes.
    #[serde(rename = "tamano_bytes", alias = "size_bytes")]
    pub size_bytes: u64,
    /// Classification against the revelation (SAI-029).
    #[serde(default)]
    #[serde(rename = "clasificacion", alias = "classification")]
    pub classification: Classification,
}
impl DeclaredMaterial {
    /// The same material as SAI-033 authorized material (without
    /// the classification, which belongs to the guardian, not the identity).
    pub fn authorized(&self) -> AuthorizedMaterial {
        AuthorizedMaterial {
            identifier: self.identifier.clone(),
            blake3_hex: self.blake3_hex.clone(),
            size_bytes: self.size_bytes,
        }
    }
}

/// All declared inputs of a processing. Nothing is read from files
/// nor inferred: catalog and request of `request`,
/// offer and comparison request of `budget`, intention parameters
/// of `authorization`, permission and credentials flags
/// (never values), materials with their style classification,
/// and the guide/destination of `received`.
#[derive(Clone, Debug)]
pub struct ProcessingInputs {
    /// Client executing the processing (also the authorization's).
    pub client_id: String,
    /// Injected processing date (`AAAA-MM-DD`); never the clock.
    pub date: String,
    /// Provider catalog prepared against.
    pub catalog: ProviderCatalog,
    /// Preparation request.
    pub request: Request,
    /// Reference date of the preparation.
    pub reference_date: String,
    /// Budget offer to check.
    pub offer: BudgetOffer,
    /// Comparison request (its current identity is also crossed
    /// against the plan before comparing).
    pub comparison: ComparisonRequest,
    /// Offer evaluation date.
    pub evaluation_date: String,
    /// Declared base revision (as data, as in SAI-033).
    pub base_revision: String,
    /// Declared materials, one per plan reference.
    pub materials: Vec<DeclaredMaterial>,
    /// Exact amount to reserve, with unit.
    pub amount: Amount,
    /// Destination account as opaque identifier (never a credential).
    pub destination_account_id: String,
    /// Validity window of the intention.
    pub validity: Validity,
    /// Send permission of the profile (identical to the intention's).
    pub send_permission: bool,
    /// Whether credentials are declared for a real adapter. It is
    /// a flag: a credential's value never enters here.
    pub declared_credentials: bool,
    /// Guide against which the receipt is imported and compared.
    pub guide: GuideRef,
    /// New directory where `received` will register the take.
    pub received_destination: PathBuf,
    /// Declared provenance of the received take.
    pub provenance: DeclaredProvenance,
}
impl ProcessingInputs {
    fn intention(&self) -> IntentionIdentity {
        IntentionIdentity {
            job_id: self.offer.job_id.clone(),
            base_revision: self.base_revision.clone(),
            quoted_identity: self.offer.identity.clone(),
            materials: self
                .materials
                .iter()
                .map(DeclaredMaterial::authorized)
                .collect(),
            amount: self.amount.clone(),
            destination_account_id: self.destination_account_id.clone(),
            validity: self.validity.clone(),
            send_permission: self.send_permission,
        }
    }
    fn validate(&self) -> Result<(), ProcessingError> {
        if !valid_identifier(&self.client_id) {
            return Err(ProcessingError::with_path(
                INVALID_ARGUMENT,
                "The client identifier is empty or contains spaces",
                "cliente_id".to_string(),
            ));
        }
        for (field, value) in [
            ("fecha", &self.date),
            ("fecha_referencia", &self.reference_date),
            ("fecha_evaluacion", &self.evaluation_date),
        ] {
            if !is_valid_date(value) {
                return Err(ProcessingError::with_path(
                    INVALID_ARGUMENT,
                    format!("Date {field} \"{value}\" is not in AAAA-MM-DD form"),
                    field.to_string(),
                ));
            }
        }
        if self.materials.is_empty() {
            return Err(ProcessingError::with_path(
                INVALID_ARGUMENT,
                "The processing declares no authorized material",
                "materiales".to_string(),
            ));
        }
        for (i, material) in self.materials.iter().enumerate() {
            if !valid_identifier(&material.identifier) || !valid_hash(&material.blake3_hex) {
                return Err(ProcessingError::with_path(
                    INVALID_ARGUMENT,
                    "A material is empty or its hash is not 64 lowercase hex",
                    format!("materiales[{i}]"),
                ));
            }
        }
        Ok(())
    }
}

/// Attributable receipt of an external certification: who
/// executed it outside, when, what was executed and the fingerprint of the artifact
/// that proves it. Without the four data no registration is possible.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[allow(dead_code)]
pub struct AttributableReceipt {
    /// Who truly executed what is certified.
    #[serde(rename = "quien", alias = "who")]
    pub who: String,
    /// When (`AAAA-MM-DD` injected).
    #[serde(rename = "fecha", alias = "date")]
    pub date: String,
    /// What was truly executed (declared short text).
    #[serde(rename = "que_se_ejecuto", alias = "what_was_executed")]
    pub what_was_executed: String,
    /// Blake3 fingerprint of the attached receipt (64 lowercase hex).
    #[serde(rename = "huella_blake3", alias = "blake3_fingerprint")]
    pub blake3_fingerprint: String,
}

/// Authorization independent of the job's to certify remote
/// capability: granted by a party other than the client
/// that processed this execution.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[allow(dead_code)]
pub struct IndependentAuthorization {
    /// Who authorizes the certification (different from the client).
    #[serde(rename = "quien", alias = "who")]
    pub who: String,
    /// When (`AAAA-MM-DD` injected).
    #[serde(rename = "fecha", alias = "date")]
    pub date: String,
    /// Declared scope of the authorization (short text).
    #[serde(rename = "alcance", alias = "scope")]
    pub scope: String,
}

/// Registration request of an external certification. Both
/// components are mandatory: absence of either is
/// rejected with its code and capability stays unverified.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[allow(dead_code)]
pub struct ExternalCertification {
    /// Attributable receipt, if there is one.
    #[serde(rename = "comprobante", alias = "receipt")]
    pub receipt: Option<AttributableReceipt>,
    /// Independent authorization, if there is one.
    #[serde(
        rename = "autorizacion_independiente",
        alias = "independent_authorization"
    )]
    pub independent_authorization: Option<IndependentAuthorization>,
}

/// The registered certification in the report: only attributable
/// data (who/when/fingerprint of both parties), never
/// secrets, and without turning the simulated execution real.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RegisteredCertification {
    /// Who executed what is certified outside.
    #[serde(rename = "comprobante_quien", alias = "receipt_who")]
    pub receipt_who: String,
    /// When it was executed.
    #[serde(rename = "comprobante_fecha", alias = "receipt_date")]
    pub receipt_date: String,
    /// Blake3 fingerprint of the receipt.
    #[serde(
        rename = "comprobante_huella_blake3",
        alias = "receipt_blake3_fingerprint"
    )]
    pub receipt_blake3_fingerprint: String,
    /// Who independently authorized the certification.
    #[serde(rename = "autorizante_quien", alias = "authorizer_who")]
    pub authorizer_who: String,
    /// When it was authorized.
    #[serde(rename = "autorizante_fecha", alias = "authorizer_date")]
    pub authorizer_date: String,
}

/// Summary of `received`'s first mechanical deviation, on both
/// scales, as it enters the processing report.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FirstDeviationSummary {
    /// Mechanical kind (`inicio_desplazado`, `desfase_temporal`, …; published v1 values).
    pub kind: String,
    /// Guide frame of the first deviation.
    pub guide_frame: u32,
    /// Guide second at that frame.
    pub guide_seconds: f64,
    /// Received frame at that instant, in its scale.
    pub received_frame: u32,
    /// Received second in its own scale.
    pub received_seconds: f64,
    /// Expected drift at that instant (guide − received).
    pub drift_frames: i64,
}

/// Initial phase: no section has run.
pub const PHASE_INITIAL: &str = "inicial";
/// Compatible preparation ready to evaluate the budget.
pub const PHASE_PREPARED: &str = "preparada";
/// Stopped at preparation (non-compatible verdict).
pub const PHASE_STOPPED_PREPARATION: &str = "detenida_preparacion";
/// Current budget ready to authorize.
pub const PHASE_BUDGET_OK: &str = "presupuesto_ok";
/// Stopped at budget (invalid or expired offer).
pub const PHASE_STOPPED_BUDGET: &str = "detenida_presupuesto";
/// Materials verified and reservation made in the ledger.
pub const PHASE_AUTHORIZED: &str = "autorizada";
/// Stopped by the guardian/materials before authorizing.
pub const PHASE_STOPPED_GUARDIAN: &str = "detenida_guardian";
/// Stopped when authorizing (validity, balance, uncertain state…).
pub const PHASE_STOPPED_AUTHORIZATION: &str = "detenida_autorizacion";
/// Sent and confirmed by the adapter in the same call.
pub const PHASE_SENT_CONFIRMED: &str = "enviada_confirmada";
/// Sent with no response (timeout): requires explicit reconciliation.
pub const PHASE_SENT_UNCERTAIN: &str = "enviada_incierta_exige_conciliacion";
/// Sent and pending normal polling of the outcome.
pub const PHASE_SENT_PENDING: &str = "enviada_esperando_consulta";
/// The adapter rejected before accepting: retryable.
pub const PHASE_SENT_REJECTED_EARLY: &str = "enviada_rechazada_previa";
/// Stopped at sending (no permission, no credentials, validity).
pub const PHASE_STOPPED_SEND: &str = "detenida_envio";
/// Querying: the outcome is not ready yet.
pub const PHASE_QUERYING: &str = "consultando_pendiente";
/// Stopped at querying (no record at the adapter, etc.).
pub const PHASE_STOPPED_QUERY: &str = "detenida_consulta";
/// Explicitly reconciled in the ledger; receipt still missing.
pub const PHASE_RECONCILED: &str = "conciliada";
/// Full journey: received imported and compared.
pub const PHASE_COMPARED: &str = "comparada";

/// Persisted processing state (`tramite.json`, published file name): what survives
/// a restart. It links operation, provider, envelope and receipt;
/// local guide/source/destination paths stay only here (the
/// public report carries names and identities, no paths).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PersistedState {
    /// Schema of the state.
    pub schema: String,
    /// Deterministic base id of the intention (from SAI-033).
    #[serde(rename = "operacion_base_id", alias = "base_operation_id")]
    pub base_operation_id: String,
    /// Identifier of the authorized generation, if already authorized.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[serde(rename = "operacion_id", alias = "operation_id")]
    pub operation_id: Option<String>,
    /// Adapter job identifier, if it accepted a send.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[serde(rename = "proveedor_id", alias = "provider_id")]
    pub provider_id: Option<String>,
    /// Provider response applied or pending reconciliation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[serde(rename = "respuesta_id", alias = "response_id")]
    pub response_id: Option<String>,
    /// Current phase of the processing (`PHASE_*` constants; published v1 values).
    #[serde(rename = "fase", alias = "phase")]
    pub phase: String,
    /// Stop-reason code, if stopped.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[serde(rename = "motivo_detenido", alias = "stop_reason")]
    pub stop_reason: Option<String>,
    /// Processing client.
    #[serde(rename = "cliente_id", alias = "client_id")]
    pub client_id: String,
    /// Injected processing date.
    #[serde(rename = "fecha", alias = "date")]
    pub date: String,
    /// Declared job.
    #[serde(rename = "trabajo_id", alias = "job_id")]
    pub job_id: String,
    /// Catalog applied at preparation (declared identifier).
    #[serde(rename = "catalogo_id", alias = "catalog_id")]
    pub catalog_id: String,
    /// Verdict of the preparation, if already prepared (published v1 value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[serde(rename = "veredicto", alias = "verdict")]
    pub verdict: Option<String>,
    /// Reasons of the preparation, if there were any.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[serde(rename = "motivos_preparacion", alias = "preparation_reasons")]
    pub preparation_reasons: Vec<String>,
    /// Checked offer (identifier and version).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[serde(rename = "oferta_id", alias = "offer_id")]
    pub offer_id: Option<String>,
    /// Version of the checked offer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[serde(rename = "oferta_version", alias = "offer_version")]
    pub offer_version: Option<u32>,
    /// Whether the offer stayed current when evaluated.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[serde(rename = "oferta_valida", alias = "offer_valid")]
    pub offer_valid: Option<bool>,
    /// Invalidation codes of the offer, if there were any.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[serde(rename = "motivos_presupuesto", alias = "budget_reasons")]
    pub budget_reasons: Vec<String>,
    /// Chosen scenario of the comparison (published v1 value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[serde(rename = "escenario_elegido", alias = "chosen_scenario")]
    pub chosen_scenario: Option<String>,
    /// Quoted additional maximum of the chosen scenario, if closed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[serde(
        rename = "maximo_adicional_elegido",
        alias = "chosen_additional_maximum"
    )]
    pub chosen_additional_maximum: Option<Amount>,
    /// Amount reserved in the ledger, if authorized.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[serde(rename = "importe_reservado", alias = "reserved_amount")]
    pub reserved_amount: Option<Amount>,
    /// Opaque fingerprint of the account (never the value).
    #[serde(rename = "cuenta_destino_ref", alias = "destination_account_ref")]
    pub destination_account_ref: String,
    /// The exact sent (or to-send) envelope, if already built.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[serde(rename = "sobre", alias = "envelope")]
    pub envelope: Option<TransportEnvelope>,
    /// References unclassified against the revelation.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[serde(
        rename = "referencias_sin_clasificar",
        alias = "unclassified_references"
    )]
    pub unclassified_references: Vec<String>,
    /// Uploads recorded at the adapter by this processing.
    #[serde(rename = "cargas_transporte", alias = "transport_uploads")]
    pub transport_uploads: u64,
    /// Generations recorded at the adapter by this processing.
    #[serde(rename = "generaciones_transporte", alias = "transport_generations")]
    pub transport_generations: u64,
    /// Queries recorded at the adapter by this processing.
    #[serde(rename = "consultas_transporte", alias = "transport_queries")]
    pub transport_queries: u64,
    /// Real calls to the authorization ledger's mirror `FakeProvider`.
    #[serde(rename = "llamadas_espejo_libro", alias = "ledger_mirror_calls")]
    pub ledger_mirror_calls: u64,
    /// Whether the adapter declared an idempotency key when sending.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[serde(
        rename = "idempotencia_proveedor_declarada",
        alias = "provider_declared_idempotency"
    )]
    pub provider_declared_idempotency: Option<bool>,
    /// Local path of the delivered material, if ready (only
    /// local state; the report carries no paths).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[serde(rename = "fuente_resultado", alias = "result_source")]
    pub result_source: Option<String>,
    /// Own identity of the registered received take.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[serde(rename = "recibida_identity", alias = "received_identity")]
    pub received_identity: Option<String>,
    /// Blake3 fingerprint of the received take.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[serde(rename = "recibida_blake3", alias = "received_blake3")]
    pub received_blake3: Option<String>,
    /// Counted frames of the received take.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[serde(rename = "recibida_frames", alias = "received_frames")]
    pub received_frames: Option<u32>,
    /// Identity of the guide linked on import.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub guide_identity: Option<String>,
    /// First mechanical deviation, if the comparison located it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[serde(rename = "primer_desvio", alias = "first_deviation")]
    pub first_deviation: Option<FirstDeviationSummary>,
    /// Comparator state (`pendiente_inspeccion`, …; published v1 value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[serde(rename = "estado_comparador", alias = "comparator_state")]
    pub comparator_state: Option<String>,
    /// Nature of the execution (stable name, published v1 value).
    #[serde(rename = "naturaleza", alias = "nature")]
    pub nature: String,
    /// Remote capability (stable name, published v1 value).
    #[serde(rename = "capacidad_remota", alias = "remote_capability")]
    pub remote_capability: String,
    /// Registered external certification, if there was one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[serde(rename = "certificacion", alias = "certification")]
    pub certification: Option<RegisteredCertification>,
    /// Local path of the guide (recovery-only local state).
    #[serde(rename = "guia_clip", alias = "guide_clip")]
    pub guide_clip: String,
    /// Local path of the guide manifest, if there was one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[serde(rename = "guia_manifest", alias = "guide_manifest")]
    pub guide_manifest: Option<String>,
    /// Local destination of the received record.
    #[serde(rename = "destino_recibida", alias = "received_destination")]
    pub received_destination: String,
    /// Declared origin of the provenance.
    #[serde(rename = "procedencia_origin", alias = "provenance_origin")]
    pub provenance_origin: String,
    /// Who declared the provenance.
    #[serde(rename = "procedencia_declared_by", alias = "provenance_declared_by")]
    pub provenance_declared_by: String,
}

/// Preparation section in the report.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PreparationSection {
    /// Applied catalog (identifier).
    #[serde(rename = "catalogo_id", alias = "catalog_id")]
    pub catalog_id: String,
    /// Verdict (`compatible`, `incompatible`, `sin_verificar`), if there was one (published v1 values).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[serde(rename = "veredicto", alias = "verdict")]
    pub verdict: Option<String>,
    /// Named reasons, if there were any.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[serde(rename = "motivos", alias = "reasons")]
    pub reasons: Vec<String>,
    /// Declared effects of the preparation (always zero by SAI-031;
    /// read from the plan when it exists, otherwise declared zero here
    /// because prepare has called nothing yet).
    #[serde(rename = "efectos_cargas", alias = "effect_uploads")]
    pub effect_uploads: u64,
    /// Generations declared by the preparation: always zero.
    #[serde(rename = "efectos_generaciones", alias = "effect_generations")]
    pub effect_generations: u64,
}

/// Budget section in the report.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BudgetSection {
    /// Checked offer (identifier), if there was one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[serde(rename = "oferta_id", alias = "offer_id")]
    pub offer_id: Option<String>,
    /// Whether the offer stays current for this identity.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[serde(rename = "oferta_valida", alias = "offer_valid")]
    pub offer_valid: Option<bool>,
    /// Exact invalidation codes, if there were any.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[serde(rename = "motivos_invalidacion", alias = "invalidation_reasons")]
    pub invalidation_reasons: Vec<String>,
    /// Chosen scenario of the comparison (published v1 value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[serde(rename = "escenario_elegido", alias = "chosen_scenario")]
    pub chosen_scenario: Option<String>,
    /// Quoted additional maximum of the chosen scenario (simulated
    /// quotation in its declared unit, never a real charge).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[serde(
        rename = "maximo_adicional_elegido",
        alias = "chosen_additional_maximum"
    )]
    pub chosen_additional_maximum: Option<Amount>,
    /// The amount is always named simulated quotation/reservation.
    #[serde(rename = "naturaleza_importe", alias = "amount_nature")]
    pub amount_nature: String,
}

/// Authorization section in the report (no account in clear).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AuthorizationSection {
    /// Authorized operation (`op-…`), if there was one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[serde(rename = "operacion_id", alias = "operation_id")]
    pub operation_id: Option<String>,
    /// Base id of the intention.
    #[serde(rename = "operacion_base_id", alias = "base_operation_id")]
    pub base_operation_id: String,
    /// Reserved amount, if authorized.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[serde(rename = "importe_reservado", alias = "reserved_amount")]
    pub reserved_amount: Option<Amount>,
    /// Opaque fingerprint of the destination account.
    #[serde(rename = "cuenta_destino_ref", alias = "destination_account_ref")]
    pub destination_account_ref: String,
}

/// Full processing report. Each section leaves its
/// linked identifiers; `execution_nature` and
/// `remote_capability` are always declared and no field turns
/// a simulated pass into a real provider certification.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ProcessingReport {
    /// Schema of the report.
    pub schema: String,
    /// Nature of this execution: in this increment, always
    /// `contrato_simulado` (published v1 value).
    #[serde(rename = "naturaleza_ejecucion", alias = "execution_nature")]
    pub execution_nature: ExecutionNature,
    /// Remote capability: `sin_verificar` unless an external
    /// certification is registered with receipt and independent authorization.
    #[serde(rename = "capacidad_remota", alias = "remote_capability")]
    pub remote_capability: RemoteCapability,
    /// Whether the exercised adapter is the in-process simulator.
    #[serde(rename = "adaptador_es_simulador", alias = "adapter_is_simulator")]
    pub adapter_is_simulator: bool,
    /// Current phase of the processing (published v1 value).
    #[serde(rename = "fase", alias = "phase")]
    pub phase: String,
    /// Stop-reason code, if stopped.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[serde(rename = "motivo_detenido", alias = "stop_reason")]
    pub stop_reason: Option<String>,
    /// Job of the processing.
    #[serde(rename = "trabajo_id", alias = "job_id")]
    pub job_id: String,
    /// Preparation section.
    #[serde(rename = "preparacion", alias = "preparation")]
    pub preparation: PreparationSection,
    /// Budget section.
    #[serde(rename = "presupuesto", alias = "budget")]
    pub budget: BudgetSection,
    /// Authorization section.
    #[serde(rename = "autorizacion", alias = "authorization")]
    pub authorization: AuthorizationSection,
    /// Adapter job identifier, if it accepted a send.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[serde(rename = "proveedor_id", alias = "provider_id")]
    pub provider_id: Option<String>,
    /// Linked provider response, if there was one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[serde(rename = "respuesta_id", alias = "response_id")]
    pub response_id: Option<String>,
    /// Whether the provider declared an idempotency key when sending.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[serde(
        rename = "idempotencia_proveedor_declarada",
        alias = "provider_declared_idempotency"
    )]
    pub provider_declared_idempotency: Option<bool>,
    /// Whether the current phase requires reconciliation before any retry.
    #[serde(rename = "exige_conciliacion", alias = "requires_reconciliation")]
    pub requires_reconciliation: bool,
    /// Exact envelope delivered to the adapter, if sent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[serde(rename = "sobre_enviado", alias = "sent_envelope")]
    pub sent_envelope: Option<TransportEnvelope>,
    /// References that left unclassified against the revelation.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[serde(
        rename = "referencias_sin_clasificar",
        alias = "unclassified_references"
    )]
    pub unclassified_references: Vec<String>,
    /// Uploads recorded at the adapter by this processing.
    #[serde(rename = "cargas_transporte", alias = "transport_uploads")]
    pub transport_uploads: u64,
    /// Generations recorded at the adapter by this processing.
    #[serde(rename = "generaciones_transporte", alias = "transport_generations")]
    pub transport_generations: u64,
    /// Queries recorded at the adapter by this processing.
    #[serde(rename = "consultas_transporte", alias = "transport_queries")]
    pub transport_queries: u64,
    /// Real calls to the authorization ledger's mirror double.
    #[serde(rename = "llamadas_espejo_libro", alias = "ledger_mirror_calls")]
    pub ledger_mirror_calls: u64,
    /// Own identity of the received take, after importing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[serde(rename = "recibida_identity", alias = "received_identity")]
    pub received_identity: Option<String>,
    /// Blake3 fingerprint of the received take, after importing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[serde(rename = "recibida_blake3", alias = "received_blake3")]
    pub received_blake3: Option<String>,
    /// First mechanical deviation against the guide, if there was one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[serde(rename = "primer_desvio", alias = "first_deviation")]
    pub first_deviation: Option<FirstDeviationSummary>,
    /// Comparator state, after comparing (published v1 value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[serde(rename = "estado_comparador", alias = "comparator_state")]
    pub comparator_state: Option<String>,
    /// The registered external certification, if there was one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[serde(rename = "certificacion", alias = "certification")]
    pub certification: Option<RegisteredCertification>,
}

/// A processing in course: the persisted state, the declared
/// inputs in memory and the already prepared plan if there was one.
/// After `open`, inputs are not in memory and only steps that
/// do not need them (report, query, receive,
/// certify) can continue; prepare/authorize/send from
/// scratch require `new`'s inputs.
#[derive(Clone, Debug)]
pub struct Processing {
    directory: PathBuf,
    state: PersistedState,
    inputs: Option<ProcessingInputs>,
    plan: Option<RequestPlan>,
    #[allow(dead_code)]
    comparison: Option<ComparisonReport>,
}
impl Processing {
    /// Creates a new processing in `directory` (which must not
    /// already contain a `tramite.json`). Persists the initial phase with
    /// the base id derived from the exact intention.
    pub fn new(
        directory: impl Into<PathBuf>,
        inputs: ProcessingInputs,
    ) -> Result<Self, ProcessingError> {
        inputs.validate()?;
        let directory = directory.into();
        std::fs::create_dir_all(&directory).map_err(|e| {
            ProcessingError::with_path(
                INVALID_STORE,
                format!("Could not create the declared state directory: {e}"),
                directory.display().to_string(),
            )
        })?;
        if directory.join(STATE_FILE).exists() {
            return Err(ProcessingError::with_path(
                DESTINATION_EXISTS,
                format!(
                    "Directory {} already contains a processing and is not touched",
                    directory.display()
                ),
                directory.display().to_string(),
            ));
        }
        let intention = inputs.intention();
        let state = PersistedState {
            schema: STATE_SCHEMA.to_string(),
            base_operation_id: crate::authorization::operation_id_for(&intention),
            operation_id: None,
            provider_id: None,
            response_id: None,
            phase: PHASE_INITIAL.to_string(),
            stop_reason: None,
            client_id: inputs.client_id.clone(),
            date: inputs.date.clone(),
            job_id: inputs.offer.job_id.clone(),
            catalog_id: inputs.catalog.id.clone(),
            verdict: None,
            preparation_reasons: Vec::new(),
            offer_id: None,
            offer_version: None,
            offer_valid: None,
            budget_reasons: Vec::new(),
            chosen_scenario: None,
            chosen_additional_maximum: None,
            reserved_amount: None,
            destination_account_ref: opaque_fingerprint(&inputs.destination_account_id),
            envelope: None,
            unclassified_references: Vec::new(),
            transport_uploads: 0,
            transport_generations: 0,
            transport_queries: 0,
            ledger_mirror_calls: 0,
            provider_declared_idempotency: None,
            result_source: None,
            received_identity: None,
            received_blake3: None,
            received_frames: None,
            guide_identity: None,
            first_deviation: None,
            comparator_state: None,
            nature: ExecutionNature::SimulatedContract.name().to_string(),
            remote_capability: RemoteCapability::Unverified.name().to_string(),
            certification: None,
            guide_clip: inputs.guide.clip.display().to_string(),
            guide_manifest: inputs
                .guide
                .manifest
                .as_ref()
                .map(|p| p.display().to_string()),
            received_destination: inputs.received_destination.display().to_string(),
            provenance_origin: inputs.provenance.origin.clone(),
            provenance_declared_by: inputs.provenance.declared_by.clone(),
        };
        let tramite = Self {
            directory,
            state,
            inputs: Some(inputs),
            plan: None,
            comparison: None,
        };
        tramite.persistir()?;
        Ok(tramite)
    }

    /// Reopens a persisted processing: recovers identity, phase,
    /// sent envelope and receipt registered so far. Without
    /// inputs in memory (see the type note).
    pub fn open(directory: impl Into<PathBuf>) -> Result<Self, ProcessingError> {
        let directory = directory.into();
        let path = directory.join(STATE_FILE);
        let texto = std::fs::read_to_string(&path).map_err(|e| {
            ProcessingError::with_path(
                INVALID_STORE,
                format!(
                    "Could not read the local processing \"{}\": {e}",
                    path.display()
                ),
                path.display().to_string(),
            )
        })?;
        let state: PersistedState = serde_json::from_str(&texto).map_err(|e| {
            ProcessingError::with_path(
                INVALID_STORE,
                format!("The local processing does not match the contract: {e}"),
                path.display().to_string(),
            )
        })?;
        if state.schema != STATE_SCHEMA {
            return Err(ProcessingError::with_path(
                INVALID_STORE,
                format!(
                    "The processing schema is \"{}\", not \"{STATE_SCHEMA}\"",
                    state.schema
                ),
                path.display().to_string(),
            ));
        }
        // Legacy states written before the shared calendar rule
        // (SAI-126) may hold an impossible date: refuse them
        // explicitly as stored, never rewrite them to pass.
        let mut stored_dates: Vec<(&str, &str)> = vec![("fecha", state.date.as_str())];
        if let Some(certification) = &state.certification {
            stored_dates.push((
                "certificacion.comprobante_fecha",
                certification.receipt_date.as_str(),
            ));
            stored_dates.push((
                "certificacion.autorizante_fecha",
                certification.authorizer_date.as_str(),
            ));
        }
        for (field, value) in stored_dates {
            if !is_valid_date(value) {
                return Err(ProcessingError::with_path(
                    INVALID_STORE,
                    format!(
                        "The local processing holds the impossible date \"{value}\" at {field}: \
                         refused as stored, without rewriting it"
                    ),
                    path.display().to_string(),
                ));
            }
        }
        Ok(Self {
            directory,
            state,
            inputs: None,
            plan: None,
            comparison: None,
        })
    }

    /// Path of the processing state file.
    pub fn state_path(&self) -> PathBuf {
        self.directory.join(STATE_FILE)
    }

    /// The persisted state as it is now.
    #[allow(dead_code)]
    pub fn state(&self) -> &PersistedState {
        &self.state
    }

    fn persistir(&self) -> Result<(), ProcessingError> {
        use std::io::Write;
        let temp_path = self.directory.join("tramite.json.tmp");
        let texto = serde_json::to_string_pretty(&self.state).map_err(|e| {
            ProcessingError::new(
                INVALID_STORE,
                format!("The processing does not serialize: {e}"),
            )
        })?;
        let escritura = (|| -> std::io::Result<()> {
            let mut fichero = std::fs::File::create(&temp_path)?;
            fichero.write_all(texto.as_bytes())?;
            fichero.sync_all()?;
            std::fs::rename(&temp_path, self.state_path())
        })();
        escritura.map_err(|e| {
            ProcessingError::with_path(
                INVALID_STORE,
                format!("Could not persist the local processing: {e}"),
                self.directory.display().to_string(),
            )
        })
    }

    fn inputs(&self) -> Result<&ProcessingInputs, ProcessingError> {
        self.inputs.as_ref().ok_or_else(|| {
            ProcessingError::new(
                INVALID_TRANSITION,
                "This processing was reopened without inputs in memory: redeclare them with Processing::new in a new directory to repeat the preparation section",
            )
        })
    }

    fn require_phase(&self, fases: &[&str], step: &str) -> Result<(), ProcessingError> {
        if fases.contains(&self.state.phase.as_str()) {
            Ok(())
        } else {
            Err(ProcessingError::new(
                INVALID_TRANSITION,
                format!(
                    "Step {step} cannot run from phase \"{}\" (expected {})",
                    self.state.phase,
                    fases.join(" o ")
                ),
            ))
        }
    }

    fn detener(
        &mut self,
        phase: &'static str,
        motivo: String,
    ) -> Result<ProcessingReport, ProcessingError> {
        self.state.phase = phase.to_string();
        self.state.stop_reason = Some(motivo);
        self.persistir()?;
        Ok(self.report())
    }

    /// The processing report as it is now, with simulated
    /// nature and remote capability always declared.
    pub fn report(&self) -> ProcessingReport {
        let (effect_uploads, effect_generations) = self
            .plan
            .as_ref()
            .map(|p| (p.effects.uploads, p.effects.generations))
            .unwrap_or((0, 0));
        ProcessingReport {
            schema: REPORT_SCHEMA.to_string(),
            execution_nature: if self.state.nature == ExecutionNature::RealExecution.name() {
                ExecutionNature::RealExecution
            } else {
                ExecutionNature::SimulatedContract
            },
            remote_capability: if self.state.remote_capability
                == RemoteCapability::ExternallyVerified.name()
            {
                RemoteCapability::ExternallyVerified
            } else {
                RemoteCapability::Unverified
            },
            adapter_is_simulator: true,
            phase: self.state.phase.clone(),
            stop_reason: self.state.stop_reason.clone(),
            job_id: self.state.job_id.clone(),
            preparation: PreparationSection {
                catalog_id: self.state.catalog_id.clone(),
                verdict: self.state.verdict.clone(),
                reasons: self.state.preparation_reasons.clone(),
                effect_uploads,
                effect_generations,
            },
            budget: BudgetSection {
                offer_id: self.state.offer_id.clone(),
                offer_valid: self.state.offer_valid,
                invalidation_reasons: self.state.budget_reasons.clone(),
                chosen_scenario: self.state.chosen_scenario.clone(),
                chosen_additional_maximum: self.state.chosen_additional_maximum.clone(),
                amount_nature: "reserva_simulada_no_cargo".to_string(),
            },
            authorization: AuthorizationSection {
                operation_id: self.state.operation_id.clone(),
                base_operation_id: self.state.base_operation_id.clone(),
                reserved_amount: self.state.reserved_amount.clone(),
                destination_account_ref: self.state.destination_account_ref.clone(),
            },
            provider_id: self.state.provider_id.clone(),
            response_id: self.state.response_id.clone(),
            provider_declared_idempotency: self.state.provider_declared_idempotency,
            requires_reconciliation: self.state.phase == PHASE_SENT_UNCERTAIN,
            sent_envelope: self.state.envelope.clone(),
            unclassified_references: self.state.unclassified_references.clone(),
            transport_uploads: self.state.transport_uploads,
            transport_generations: self.state.transport_generations,
            transport_queries: self.state.transport_queries,
            ledger_mirror_calls: self.state.ledger_mirror_calls,
            received_identity: self.state.received_identity.clone(),
            received_blake3: self.state.received_blake3.clone(),
            first_deviation: self.state.first_deviation.clone(),
            comparator_state: self.state.comparator_state.clone(),
            certification: self.state.certification.clone(),
        }
    }

    /// Preparation section: prepares the plan against the catalog.
    /// A verdict other than `compatible` stops processing here
    /// without calling anything (neither ledger nor adapter). Structural errors
    /// of `request` exit as `Err` with their code.
    pub fn prepare(&mut self) -> Result<ProcessingReport, ProcessingError> {
        self.require_phase(&[PHASE_INITIAL], "prepare")?;
        let inputs = self.inputs()?;
        let plan =
            crate::request::prepare(&inputs.catalog, &inputs.request, &inputs.reference_date)
                .map_err(|e| ProcessingError::new(e.code, e.message))?;
        self.state.verdict = Some(plan.verdict.name().to_string());
        self.state.preparation_reasons = plan.reasons.clone();
        self.state.catalog_id = plan.catalog_id.clone();
        let verdict = plan.verdict;
        self.plan = Some(plan);
        if verdict != Verdict::Compatible {
            let motivo = match verdict {
                Verdict::Incompatible => "preparacion_incompatible".to_string(),
                Verdict::Unverified => "preparacion_sin_verificar".to_string(),
                Verdict::Compatible => unreachable!(),
            };
            return self.detener(PHASE_STOPPED_PREPARATION, motivo);
        }
        self.state.phase = PHASE_PREPARED.to_string();
        self.state.stop_reason = None;
        self.persistir()?;
        Ok(self.report())
    }

    /// Budget section: crosses the current identity against the
    /// plan and compares the offer at the evaluation date. An
    /// invalid or expired offer stops processing before
    /// authorizing any reservation (zero adapter calls).
    pub fn evaluate_budget(&mut self) -> Result<ProcessingReport, ProcessingError> {
        self.require_phase(&[PHASE_PREPARED], "evaluar_presupuesto")?;
        let inputs = self.inputs()?;
        let plan = self.plan.as_ref().expect("preparada implica plan");
        let refs_plan: Vec<String> = plan
            .motion_references
            .iter()
            .map(|r| r.id.clone())
            .chain(plan.aspect_references.iter().map(|r| r.id.clone()))
            .collect();
        let actual = &inputs.comparison.current_identity;
        if actual.resolution.width != plan.target_resolution.width
            || actual.resolution.height != plan.target_resolution.height
            || actual.references != refs_plan
        {
            return Err(ProcessingError::with_path(
                INVALID_ARGUMENT,
                "The comparison's current identity does not match the prepared plan's resolution and references",
                "comparacion.current_identity".to_string(),
            ));
        }
        let report = compare(&inputs.offer, &inputs.comparison, &inputs.evaluation_date)
            .map_err(|e| ProcessingError::new(e.code, e.message))?;
        let chosen_scenario = inputs.comparison.chosen_scenario.name().to_string();
        let chosen_additional_maximum = match inputs.comparison.chosen_scenario {
            crate::budget::Scenario::FullPass => {
                report.full_pass_scenario.additional_maximum.clone()
            }
            crate::budget::Scenario::PartialDraft => {
                report.partial_draft_scenario.additional_maximum.clone()
            }
        };
        self.state.offer_id = Some(report.offer_id.clone());
        self.state.offer_version = Some(report.offer_version);
        self.state.offer_valid = Some(report.offer_valid);
        self.state.budget_reasons = report
            .invalidation_reasons
            .iter()
            .map(|m| m.code.clone())
            .collect();
        self.state.chosen_scenario = Some(chosen_scenario);
        self.state.chosen_additional_maximum = chosen_additional_maximum;
        let valida = report.offer_valid;
        self.comparison = Some(report);
        if !valida {
            let motivo = self
                .state
                .budget_reasons
                .first()
                .cloned()
                .unwrap_or_else(|| "oferta_invalida".to_string());
            return self.detener(PHASE_STOPPED_BUDGET, motivo);
        }
        self.state.phase = PHASE_BUDGET_OK.to_string();
        self.state.stop_reason = None;
        self.persistir()?;
        Ok(self.report())
    }

    /// Style-material guardian and envelope construction:
    /// each plan reference must have its declared material
    /// exactly once, no extras, and no reference may be
    /// classified `Revealing`. `Unclassified` ones stay
    /// noted for the report. Returns the envelope already built
    /// against the authorized operation passed to it.
    fn envelope_from_plan(&self, operation_id: &str) -> Result<TransportEnvelope, ProcessingError> {
        let inputs = self.inputs()?;
        let plan = self.plan.as_ref().expect("presupuesto_ok implica plan");
        let material = |id: &str| inputs.materials.iter().find(|m| m.identifier == id);
        let mut movimiento = Vec::new();
        for reference in &plan.motion_references {
            let m = material(&reference.id).ok_or_else(|| {
                ProcessingError::new(
                    "material_no_declarado",
                    format!(
                        "Motion reference \"{}\" has no declared material",
                        reference.id
                    ),
                )
            })?;
            movimiento.push(EnvelopeMotionReference {
                id: reference.id.clone(),
                blake3_hex: m.blake3_hex.clone(),
                size_bytes: m.size_bytes,
                frames: reference.duration.frames,
                rate: reference.duration.rate,
            });
        }
        let mut aspecto = Vec::new();
        for reference in &plan.aspect_references {
            let m = material(&reference.id).ok_or_else(|| {
                ProcessingError::new(
                    "material_no_declarado",
                    format!(
                        "Aspect reference \"{}\" has no declared material",
                        reference.id
                    ),
                )
            })?;
            aspecto.push(EnvelopeAspectReference {
                id: reference.id.clone(),
                role: reference.role,
                blake3_hex: m.blake3_hex.clone(),
                size_bytes: m.size_bytes,
            });
        }
        Ok(TransportEnvelope {
            operation_id: operation_id.to_string(),
            job_id: inputs.offer.job_id.clone(),
            mode: plan.mode.name().to_string(),
            catalog_id: plan.catalog_id.clone(),
            catalog_version: plan.catalog_version,
            resolution_width: plan.target_resolution.width,
            resolution_height: plan.target_resolution.height,
            source_frames: plan.source_duration.frames,
            source_rate: plan.source_duration.rate,
            resulting_frames: plan.resulting_frames,
            resulting_seconds_numerator: plan.resulting_seconds.numerator,
            resulting_seconds_denominator: plan.resulting_seconds.denominator,
            motion_references: movimiento,
            aspect_references: aspecto,
            initial_frame: plan.initial_frame.clone(),
            final_frame: plan.final_frame.clone(),
            prompt_id: inputs.offer.identity.prompt_id.clone(),
            final_quality: inputs.offer.identity.final_quality.clone(),
            reserved_amount: inputs.amount.clone(),
        })
    }

    /// Authorization section: the style guardian verifies materials
    /// against the plan and, only if they pass, the exact intention
    /// is reserved in SAI-033's ledger and the envelope is built
    /// against the resulting operation. A ledger denial
    /// (validity, balance) stops processing here, recorded.
    pub fn authorize(
        &mut self,
        store: &AuthorizationStore,
    ) -> Result<ProcessingReport, ProcessingError> {
        self.require_phase(&[PHASE_BUDGET_OK], "autorizar")?;
        let inputs = self.inputs()?;
        let plan = self.plan.as_ref().expect("presupuesto_ok implica plan");
        let ids_plan: Vec<&str> = plan
            .motion_references
            .iter()
            .map(|r| r.id.as_str())
            .chain(plan.aspect_references.iter().map(|r| r.id.as_str()))
            .collect();
        let mut vistos: Vec<&str> = Vec::new();
        let mut sin_clasificar: Vec<String> = Vec::new();
        for material in &inputs.materials {
            if vistos.contains(&material.identifier.as_str()) {
                let motivo = format!("material_duplicado:{}", material.identifier);
                return self.detener(PHASE_STOPPED_GUARDIAN, motivo);
            }
            vistos.push(&material.identifier);
            if !ids_plan.contains(&material.identifier.as_str()) {
                let motivo = format!("material_no_declarado_en_plan:{}", material.identifier);
                return self.detener(PHASE_STOPPED_GUARDIAN, motivo);
            }
            match material.classification {
                Classification::Revealing => {
                    let motivo = format!("referencia_reveladora:{}", material.identifier);
                    return self.detener(PHASE_STOPPED_GUARDIAN, motivo);
                }
                Classification::Unclassified => {
                    sin_clasificar.push(material.identifier.clone());
                }
                Classification::NonRevealing => {}
            }
        }
        for id in &ids_plan {
            if !vistos.contains(id) {
                let motivo = format!("referencia_sin_material:{id}");
                return self.detener(PHASE_STOPPED_GUARDIAN, motivo);
            }
        }
        let intention = inputs.intention();
        let client_id = inputs.client_id.clone();
        let date = inputs.date.clone();
        self.state.unclassified_references = sin_clasificar;
        let outcome = store
            .authorize(&client_id, &intention, &date)
            .map_err(|e| ProcessingError::new(e.code, e.message));
        let outcome = match outcome {
            Ok(r) => r,
            Err(e) => {
                let motivo = e.code.to_string();
                return self.detener(PHASE_STOPPED_AUTHORIZATION, motivo);
            }
        };
        self.state.operation_id = Some(outcome.operation.operation_id.clone());
        self.state.reserved_amount = Some(outcome.operation.reserved_amount.clone());
        self.state.envelope = Some(self.envelope_from_plan(&outcome.operation.operation_id)?);
        // SAI-128: an idempotent replay of an operation another
        // client already sent leaves uncertain in the common
        // ledger adopts that phase here instead of presenting a
        // fresh authorization that could send a second time. A
        // confirmed replay keeps PHASE_AUTHORIZED so send() can
        // replay its known receipt without touching the adapter.
        self.state.phase = if outcome.operation.state == OperationState::SentUncertain {
            PHASE_SENT_UNCERTAIN.to_string()
        } else {
            PHASE_AUTHORIZED.to_string()
        };
        self.state.stop_reason = None;
        self.persistir()?;
        Ok(self.report())
    }

    /// Applies to the authorization ledger the outcome already obtained from
    /// the adapter, with a mirror `FakeProvider` programmed
    /// accordingly (see the header seam note). Real calls to the
    /// mirror are counted in the state; firewall denials
    /// call no double and add zero. If the applied response does not match the
    /// adapter's, it is a named internal error, never silence.
    /// adaptador, es un error interno nombrado, nunca un silencio.
    fn apply_in_ledger(
        &mut self,
        store: &AuthorizationStore,
        client_id: &str,
        date: &str,
        operation_id: &str,
        adapter_outcome: &TransportSendOutcome,
    ) -> Result<(), ProcessingError> {
        let mut falso = FakeProvider::new();
        match adapter_outcome {
            TransportSendOutcome::Confirmed(_) => falso.schedule(ProgrammedResponse::Success),
            TransportSendOutcome::TimeoutAfterAcceptance { .. }
            | TransportSendOutcome::Pending { .. } => {
                falso.schedule(ProgrammedResponse::TimeoutAfterSend)
            }
            TransportSendOutcome::RejectedEarly => {}
        }
        let outcome = store.send(client_id, operation_id, date, &mut falso);
        self.state.ledger_mirror_calls += falso.calls() as u64;
        let outcome = outcome.map_err(|e| ProcessingError::new(e.code, e.message))?;
        let expected = match adapter_outcome {
            TransportSendOutcome::Confirmed(r) => Some(r.response_id.as_str()),
            _ => None,
        };
        let applied = match &outcome {
            SendOutcome::Confirmed(r) | SendOutcome::AlreadyConfirmed(r) => {
                Some(r.response_id.as_str())
            }
            _ => None,
        };
        // SAI-128: the ledger's answer must agree in kind with
        // the adapter's, not only in response id when both exist.
        // An adapter confirmation over an operation the ledger
        // already holds uncertain (a race the pre-send re-read
        // cannot see) is a mismatch, never a silent success.
        let mismatch = match (adapter_outcome, &outcome) {
            (
                TransportSendOutcome::Confirmed(_),
                SendOutcome::Confirmed(_) | SendOutcome::AlreadyConfirmed(_),
            ) => expected != applied,
            (TransportSendOutcome::Confirmed(_), _) => true,
            (
                TransportSendOutcome::TimeoutAfterAcceptance { .. }
                | TransportSendOutcome::Pending { .. },
                SendOutcome::Uncertain(_),
            ) => false,
            (
                TransportSendOutcome::TimeoutAfterAcceptance { .. }
                | TransportSendOutcome::Pending { .. },
                _,
            ) => true,
            (TransportSendOutcome::RejectedEarly, SendOutcome::RejectedBeforeAcceptance(_)) => {
                false
            }
            (TransportSendOutcome::RejectedEarly, _) => true,
        };
        if mismatch {
            return Err(ProcessingError::new(
                RESPONSE_MISMATCH,
                format!(
                    "The adapter answered {expected:?} and the ledger outcome does not link it ({applied:?} applied): two different outcomes are not linked"
                ),
            ));
        }
        Ok(())
    }

    /// Sending section. Firewall order, all before touching
    /// the adapter: (1) without declared credentials it stops without
    /// touching ledger or adapter; (2) without permission or outside
    /// validity it goes through the ledger's `send` to record
    /// the denial (its double receives zero calls) and stops
    /// without touching the adapter; (3) only fully in order does the
    /// adapter receive the envelope, and its response is translated to
    /// the ledger. Resending after an accepted send is always denied.
    pub fn send(
        &mut self,
        store: &AuthorizationStore,
        adapter: &mut dyn TransportAdapter,
    ) -> Result<ProcessingReport, ProcessingError> {
        if matches!(
            self.state.phase.as_str(),
            PHASE_SENT_CONFIRMED
                | PHASE_SENT_UNCERTAIN
                | PHASE_SENT_PENDING
                | PHASE_RECONCILED
                | PHASE_COMPARED
                | PHASE_QUERYING
        ) {
            return Err(ProcessingError::new(
                RESEND_DENIED,
                format!(
                    "Phase \"{}\" already had an accepted send: a retry requires a new intention with new authorization, never a replay",
                    self.state.phase
                ),
            ));
        }
        self.require_phase(&[PHASE_AUTHORIZED, PHASE_SENT_REJECTED_EARLY], "enviar")?;
        let inputs = self.inputs()?;
        let operation_id = self
            .state
            .operation_id
            .clone()
            .expect("autorizada implica operación");
        if !inputs.declared_credentials {
            return self.detener(
                PHASE_STOPPED_SEND,
                "sin_credenciales_declaradas".to_string(),
            );
        }
        // SAI-128: the common ledger (re-read under its lock, as
        // SAI-117 serializes it) is the authority across
        // execution directories. This client's local phase only
        // proves what this directory did; another client may
        // already have sent this exact operation. An uncertain
        // operation is adopted as uncertain here (persisted, so
        // the report and the ledger agree) and denied without
        // touching the adapter; a confirmed one replays its
        // known receipt the same way. Only a Reserved operation
        // may reach the adapter.
        let ledger_operation = store
            .current_state()
            .map_err(|e| ProcessingError::new(e.code, e.message))?
            .operations
            .into_iter()
            .find(|op| op.operation_id == operation_id);
        match ledger_operation {
            None => {
                return Err(ProcessingError::with_path(
                    crate::authorization::OPERATION_NOT_FOUND,
                    format!(
                        "Operation \"{operation_id}\" does not exist in the common ledger: nothing is sent"
                    ),
                    "operacion_id".to_string(),
                ));
            }
            Some(op) => match op.state {
                OperationState::SentUncertain => {
                    self.state.phase = PHASE_SENT_UNCERTAIN.to_string();
                    self.state.stop_reason = None;
                    if let Some(applied) = &op.applied_response {
                        self.state.response_id = Some(applied.response_id.clone());
                    }
                    self.persistir()?;
                    return Err(ProcessingError::new(
                        RESEND_DENIED,
                        format!(
                            "Operation \"{operation_id}\" was already sent by another execution and the common ledger holds it uncertain: reconcile it explicitly, never send it again"
                        ),
                    ));
                }
                OperationState::Confirmed => {
                    if let Some(applied) = &op.applied_response {
                        self.state.response_id = Some(applied.response_id.clone());
                    }
                    self.state.phase = PHASE_SENT_CONFIRMED.to_string();
                    self.state.stop_reason = None;
                    self.persistir()?;
                    return Ok(self.report());
                }
                OperationState::RejectedByProvider
                | OperationState::Cancelled
                | OperationState::Invalidated => {
                    return Err(ProcessingError::new(
                        crate::authorization::STATE_NOT_SENDABLE,
                        format!(
                            "Operation \"{operation_id}\" is \"{}\" in the common ledger and cannot be sent",
                            op.state.name()
                        ),
                    ));
                }
                OperationState::Reserved => {}
            },
        }
        if !inputs.send_permission || !inputs.validity.contains(&inputs.date) {
            let mut falso = FakeProvider::new();
            let denegacion = store.send(&inputs.client_id, &operation_id, &inputs.date, &mut falso);
            self.state.ledger_mirror_calls += falso.calls() as u64;
            let motivo = match denegacion {
                Err(e) => e.code.to_string(),
                Ok(_) => "envio_detenido_en_cortafuegos".to_string(),
            };
            return self.detener(PHASE_STOPPED_SEND, motivo);
        }
        let envelope = self
            .state
            .envelope
            .clone()
            .expect("autorizada implica sobre construido");
        let client_id = inputs.client_id.clone();
        let date = inputs.date.clone();
        self.state.provider_declared_idempotency = Some(adapter.declared_idempotency());
        let outcome = adapter.send(&envelope);
        self.state.transport_uploads += 1;
        self.state.transport_generations += 1;
        match &outcome {
            TransportSendOutcome::Confirmed(r) => {
                self.state.response_id = Some(r.response_id.clone());
                self.state.provider_id = None;
            }
            TransportSendOutcome::TimeoutAfterAcceptance {
                provider_id,
                late_response,
            } => {
                self.state.provider_id = Some(provider_id.clone());
                self.state.response_id = Some(late_response.response_id.clone());
            }
            TransportSendOutcome::Pending { provider_id, .. } => {
                self.state.provider_id = Some(provider_id.clone());
                self.state.response_id = None;
            }
            TransportSendOutcome::RejectedEarly => {
                self.state.provider_id = None;
                self.state.response_id = None;
            }
        }
        // If the translation to the ledger failed, the envelope already left: the
        // persisted state with provider/response rules over the
        // error, and no path resends silently.
        let aplicado = self.apply_in_ledger(store, &client_id, &date, &operation_id, &outcome);
        // SAI-128: an accepted send whose translation the ledger
        // did not link (a race past the pre-send re-read) is
        // persisted as uncertain, never as the success the
        // adapter claimed: run and ledger must agree.
        self.state.phase =
            if aplicado.is_err() && !matches!(outcome, TransportSendOutcome::RejectedEarly) {
                PHASE_SENT_UNCERTAIN.to_string()
            } else {
                match &outcome {
                    TransportSendOutcome::Confirmed(_) => PHASE_SENT_CONFIRMED.to_string(),
                    TransportSendOutcome::TimeoutAfterAcceptance { .. } => {
                        PHASE_SENT_UNCERTAIN.to_string()
                    }
                    TransportSendOutcome::Pending { .. } => PHASE_SENT_PENDING.to_string(),
                    TransportSendOutcome::RejectedEarly => PHASE_SENT_REJECTED_EARLY.to_string(),
                }
            };
        self.state.stop_reason = None;
        self.persistir()?;
        aplicado?;
        Ok(self.report())
    }

    fn consulta_actual(&self) -> TransportQuery {
        TransportQuery {
            operation_id: self.state.operation_id.clone().unwrap_or_default(),
            provider_id: self.state.provider_id.clone(),
        }
    }

    /// Explicit reconciliation of a crash after sending: queries
    /// the late outcome once and applies it to the ledger via
    /// `authorization::reconcile` (first application rules; the
    /// same response neither duplicates charge nor release). Valid only
    /// from `enviada_incierta_exige_conciliacion` (published v1 phase value), with or without declared
    /// idempotency key. It resends nothing.
    pub fn reconcile_explicitly(
        &mut self,
        store: &AuthorizationStore,
        adapter: &mut dyn TransportAdapter,
    ) -> Result<ProcessingReport, ProcessingError> {
        self.require_phase(&[PHASE_SENT_UNCERTAIN], "conciliar_explicita")?;
        let consulta = self.consulta_actual();
        let operation_id = consulta.operation_id.clone();
        let client_id = self.state.client_id.clone();
        let date = self.state.date.clone();
        self.state.transport_queries += 1;
        let estado_consulta = adapter.query(&consulta);
        match estado_consulta {
            TransportQueryState::Pending { .. } => {
                self.persistir()?;
                Err(ProcessingError::new(
                    crate::authorization::UNCERTAIN_STATE,
                    "The late outcome is not ready at the adapter yet: the operation stays uncertain and requires reconciliation when ready",
                ))
            }
            TransportQueryState::NotFound => {
                self.persistir()?;
                Err(ProcessingError::new(
                    "transporte_sin_registro",
                    "The adapter does not know this job: there is no response to reconcile and nothing is resent",
                ))
            }
            TransportQueryState::Ready(outcome) => {
                let conciliacion = store
                    .reconcile(&client_id, &operation_id, &outcome.response, &date)
                    .map_err(|e| ProcessingError::new(e.code, e.message))?;
                if !conciliacion.applied {
                    self.state.phase = match conciliacion.operation.state {
                        OperationState::Confirmed => PHASE_RECONCILED.to_string(),
                        _ => self.state.phase.clone(),
                    };
                    self.persistir()?;
                    return Err(ProcessingError::new(
                        conciliacion.reason,
                        format!(
                            "The response was already applied ({}) or does not correspond to an uncertain one: reconciling twice does not change the ledger",
                            conciliacion.reason
                        ),
                    ));
                }
                self.state.response_id = Some(outcome.response.response_id.clone());
                self.state.provider_id = Some(outcome.provider_id.clone());
                self.state.result_source = outcome.source.as_ref().map(|p| p.display().to_string());
                self.state.phase = PHASE_RECONCILED.to_string();
                self.state.stop_reason = None;
                self.persistir()?;
                Ok(self.report())
            }
        }
    }

    /// Query polling until the outcome or until exhausting the
    /// declared query budget. When ready: if the ledger stayed
    /// uncertain (normal polling or timeout), reconcile the
    /// response once, then import and compare. An adapter not knowing
    /// the job stops processing without resending (recovery limit
    /// after a full restart).
    pub fn query_until_ready(
        &mut self,
        store: &AuthorizationStore,
        adapter: &mut dyn TransportAdapter,
        max_queries: u32,
    ) -> Result<ProcessingReport, ProcessingError> {
        self.require_phase(
            &[
                PHASE_SENT_CONFIRMED,
                PHASE_SENT_UNCERTAIN,
                PHASE_SENT_PENDING,
                PHASE_QUERYING,
            ],
            "consultar_hasta_listo",
        )?;
        let consulta = self.consulta_actual();
        let operation_id = consulta.operation_id.clone();
        let client_id = self.state.client_id.clone();
        let date = self.state.date.clone();
        let incierto_al_listar = matches!(
            self.state.phase.as_str(),
            PHASE_SENT_UNCERTAIN | PHASE_SENT_PENDING | PHASE_QUERYING
        );
        for _ in 0..max_queries {
            self.state.transport_queries += 1;
            match adapter.query(&consulta) {
                TransportQueryState::Pending { .. } => {
                    self.state.phase = PHASE_QUERYING.to_string();
                    self.persistir()?;
                }
                TransportQueryState::NotFound => {
                    return self
                        .detener(PHASE_STOPPED_QUERY, "transporte_sin_registro".to_string());
                }
                TransportQueryState::Ready(outcome) => {
                    if incierto_al_listar {
                        let conciliacion = store
                            .reconcile(&client_id, &operation_id, &outcome.response, &date)
                            .map_err(|e| ProcessingError::new(e.code, e.message))?;
                        if !conciliacion.applied && conciliacion.reason == "respuesta_duplicada" {
                            // Already reconciled before (e.g. after a
                            // restart): the outcome stays usable.
                        } else if !conciliacion.applied {
                            return Err(ProcessingError::new(
                                conciliacion.reason,
                                "The adapter response could not be applied to an uncertain operation",
                            ));
                        }
                    }
                    self.state.response_id = Some(outcome.response.response_id.clone());
                    self.state.provider_id = Some(outcome.provider_id.clone());
                    self.state.result_source =
                        outcome.source.as_ref().map(|p| p.display().to_string());
                    self.state.phase = PHASE_RECONCILED.to_string();
                    self.state.stop_reason = None;
                    self.persistir()?;
                    return self.receive_and_compare();
                }
            }
        }
        self.state.phase = PHASE_QUERYING.to_string();
        self.persistir()?;
        Ok(self.report())
    }

    /// Receipt and comparator: imports the material delivered by the
    /// adapter with `received` (own identity and fingerprint) and
    /// compares it with the linked guide, storing the first deviation on
    /// both scales. Without delivered source it stops named.
    pub fn receive_and_compare(&mut self) -> Result<ProcessingReport, ProcessingError> {
        self.require_phase(
            &[PHASE_SENT_CONFIRMED, PHASE_RECONCILED],
            "recibir_y_comparar",
        )?;
        let Some(source) = self.state.result_source.clone() else {
            return self.detener(PHASE_STOPPED_QUERY, "resultado_sin_material".to_string());
        };
        let guide = GuideRef {
            clip: PathBuf::from(&self.state.guide_clip),
            manifest: self.state.guide_manifest.as_ref().map(PathBuf::from),
        };
        let provenance = DeclaredProvenance {
            origin: self.state.provenance_origin.clone(),
            declared_by: self.state.provenance_declared_by.clone(),
        };
        let destino = PathBuf::from(&self.state.received_destination);
        let importado =
            crate::received::import_received(Path::new(&source), &destino, &provenance, &guide)
                .map_err(|e| ProcessingError::new(e.code, e.message))?;
        self.state.received_identity = Some(importado.identity.clone());
        self.state.received_blake3 = Some(importado.blake3.clone());
        self.state.received_frames = Some(importado.frames_counted);
        self.state.guide_identity = Some(importado.guide_identity.clone());
        let comparado = crate::received::compare_record(&destino, &guide, None)
            .map_err(|e| ProcessingError::new(e.code, e.message))?;
        self.state.comparator_state = Some(compared_status(&comparado));
        self.state.first_deviation =
            comparado
                .first_divergence
                .as_ref()
                .map(|d| FirstDeviationSummary {
                    kind: d.kind.to_string(),
                    guide_frame: d.guide_frame,
                    guide_seconds: d.guide_seconds,
                    received_frame: d.received_frame,
                    received_seconds: d.received_seconds,
                    drift_frames: d.drift_frames,
                });
        self.state.phase = PHASE_COMPARED.to_string();
        self.state.stop_reason = None;
        self.persistir()?;
        Ok(self.report())
    }

    /// Registers an external certification of remote capability.
    /// Requires full attributable receipt **and** independent
    /// authorization (authorizer different from the client that
    /// processed); any absence is rejected with its code and capability
    /// stays `sin_verificar` (published v1 value). Registering it does not change the
    /// nature of this execution, which stays simulated.
    #[allow(dead_code)]
    pub fn register_external_certification(
        &mut self,
        certification: ExternalCertification,
    ) -> Result<ProcessingReport, ProcessingError> {
        let Some(receipt) = certification.receipt else {
            return Err(ProcessingError::new(
                WITHOUT_RECEIPT,
                "Without an attributable receipt no external certification is registered: remote capability stays unverified",
            ));
        };
        if !valid_identifier(&receipt.who)
            || !is_valid_date(&receipt.date)
            || receipt.what_was_executed.trim().is_empty()
            || !valid_hash(&receipt.blake3_fingerprint)
        {
            return Err(ProcessingError::new(
                WITHOUT_RECEIPT,
                "The receipt is not fully attributable (who, when, what was executed and Blake3 fingerprint): remote capability stays unverified",
            ));
        }
        let Some(authorization) = certification.independent_authorization else {
            return Err(ProcessingError::new(
                WITHOUT_INDEPENDENT_AUTHORIZATION,
                "Without authorization independent of the job's, no external certification is registered: remote capability stays unverified",
            ));
        };
        if !valid_identifier(&authorization.who)
            || !is_valid_date(&authorization.date)
            || authorization.scope.trim().is_empty()
        {
            return Err(ProcessingError::new(
                crate::authorization::INVALID_ARGUMENT,
                "The independent authorization is incomplete (who, when and scope)",
            ));
        }
        if authorization.who == self.state.client_id {
            return Err(ProcessingError::new(
                WITHOUT_INDEPENDENT_AUTHORIZATION,
                "Whoever authorizes the certification is the same client that processed: it is not independent of the job authorization",
            ));
        }
        self.state.certification = Some(RegisteredCertification {
            receipt_who: receipt.who.clone(),
            receipt_date: receipt.date.clone(),
            receipt_blake3_fingerprint: receipt.blake3_fingerprint.clone(),
            authorizer_who: authorization.who.clone(),
            authorizer_date: authorization.date.clone(),
        });
        self.state.remote_capability = RemoteCapability::ExternallyVerified.name().to_string();
        self.persistir()?;
        Ok(self.report())
    }

    /// Full happy path in one call: preparation,
    /// budget, authorization, sending and querying until the
    /// outcome, receipt and comparator. Any named stop
    /// returns the stopped report (not an error); impossible
    /// transitions and contract errors are `Err`. It does not reconcile
    /// crashes: that requires `reconcile_explicitly`.
    pub fn run_full(
        &mut self,
        store: &AuthorizationStore,
        adapter: &mut dyn TransportAdapter,
        max_queries: u32,
    ) -> Result<ProcessingReport, ProcessingError> {
        let report = self.prepare()?;
        if report.phase != PHASE_PREPARED {
            return Ok(report);
        }
        let report = self.evaluate_budget()?;
        if report.phase != PHASE_BUDGET_OK {
            return Ok(report);
        }
        let report = self.authorize(store)?;
        if report.phase != PHASE_AUTHORIZED {
            return Ok(report);
        }
        let report = self.send(store, adapter)?;
        if matches!(
            report.phase.as_str(),
            PHASE_SENT_UNCERTAIN | PHASE_SENT_REJECTED_EARLY | PHASE_STOPPED_SEND
        ) {
            return Ok(report);
        }
        self.query_until_ready(store, adapter, max_queries)
    }
}

fn compared_status(report: &crate::received::CompareReport) -> String {
    report.status.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::authorization::{ProviderOutcome, ProviderResponse as RespProv};
    use crate::budget::{Concept, Scenario, simulated_offer};
    use crate::request::{
        AspectReference, Control, DeclaredDuration, FractionPolicy, Mode, MotionReference,
        Resolution as ResolucionPeticion, reference_catalog,
    };
    use crate::style::Role;
    use std::process::{Command, Stdio};
    use std::sync::atomic::{AtomicU64, Ordering};

    static SEQ: AtomicU64 = AtomicU64::new(0);

    fn tmpdir(name: &str) -> PathBuf {
        let n = SEQ.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!(
            "sai036-processing-{name}-{}-{n}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn ffmpeg_present() -> bool {
        Command::new("ffmpeg")
            .arg("-version")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
    }

    fn run_ok(programa: &str, args: &[&str], que: &str) {
        let out = Command::new(programa).args(args).output().unwrap();
        assert!(
            out.status.success(),
            "{que}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    fn make_clip(dir: &Path, name: &str, filtro: &str) -> PathBuf {
        let dest = dir.join(name);
        let filtro = filtro.to_string();
        run_ok(
            "ffmpeg",
            &[
                "-y",
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                &filtro,
                "-c:v",
                "libx264",
                "-preset",
                "fast",
                "-crf",
                "18",
                "-pix_fmt",
                "yuv420p",
                "-r",
                "24",
                dest.to_str().unwrap(),
            ],
            "synthetic clip",
        );
        dest
    }

    fn hash_of(etiqueta: &str) -> String {
        blake3::hash(etiqueta.as_bytes()).to_hex().to_string()
    }

    fn reference_request(width: u32, height: u32) -> Request {
        Request {
            mode: Mode::Reference,
            source: DeclaredDuration {
                frames: 72,
                rate: Rate {
                    numerator: 24,
                    denominator: 1,
                },
            },
            target_resolution: ResolucionPeticion { width, height },
            motion_references: vec![MotionReference {
                id: "guia-movimiento-paso".to_string(),
                duration: DeclaredDuration {
                    frames: 72,
                    rate: Rate {
                        numerator: 24,
                        denominator: 1,
                    },
                },
            }],
            aspect_references: vec![AspectReference {
                id: "aspecto-puerto-escena".to_string(),
                role: Role::Scene,
            }],
            initial_frame: None,
            final_frame: None,
            required_controls: vec![Control::Camera, Control::Motion],
            fraction_policy: FractionPolicy::Keep,
        }
    }

    fn entradas_base(dir: &Path, guide: &Path) -> ProcessingInputs {
        let offer = simulated_offer().unwrap();
        let amount = offer
            .lines
            .iter()
            .find(|l| l.concept == Concept::FullPass)
            .and_then(|l| l.amount.clone())
            .expect("the simulated offer quotes the full pass");
        ProcessingInputs {
            client_id: "cliente-tramite-036".to_string(),
            date: "2026-12-18".to_string(),
            catalog: reference_catalog().unwrap(),
            request: reference_request(1920, 1080),
            reference_date: "2026-12-18".to_string(),
            offer: offer.clone(),
            comparison: ComparisonRequest {
                job_id: offer.job_id.clone(),
                sequence_id: "secuencia-paso".to_string(),
                shot_id: "plano-puerto".to_string(),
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
            },
            evaluation_date: "2026-12-18".to_string(),
            base_revision: "revision-puerto-v1".to_string(),
            materials: vec![
                DeclaredMaterial {
                    identifier: "guia-movimiento-paso".to_string(),
                    blake3_hex: hash_of("material-guia-movimiento-paso"),
                    size_bytes: 2048,
                    classification: Classification::NonRevealing,
                },
                DeclaredMaterial {
                    identifier: "aspecto-puerto-escena".to_string(),
                    blake3_hex: hash_of("material-aspecto-puerto-escena"),
                    size_bytes: 1024,
                    classification: Classification::Unclassified,
                },
            ],
            amount,
            destination_account_id: "cuenta-tesoro-42".to_string(),
            validity: Validity {
                from: "2026-12-01".to_string(),
                to: "2026-12-31".to_string(),
            },
            send_permission: true,
            declared_credentials: true,
            guide: GuideRef {
                clip: guide.to_path_buf(),
                manifest: None,
            },
            received_destination: dir.join("registro-recibida"),
            provenance: DeclaredProvenance {
                origin: "simulador-transporte-sai036".to_string(),
                declared_by: "prueba-contractual-sai036".to_string(),
            },
        }
    }

    fn almacen_en(dir: &Path) -> AuthorizationStore {
        AuthorizationStore::open(
            dir.join("libro"),
            Amount {
                amount_value: 1000,
                unit: "creditos".to_string(),
            },
        )
        .unwrap()
    }

    fn hasta_autorizada(tramite: &mut Processing, store: &AuthorizationStore) {
        let report = tramite.prepare().unwrap();
        assert_eq!(report.phase, PHASE_PREPARED, "{report:?}");
        let report = tramite.evaluate_budget().unwrap();
        assert_eq!(report.phase, PHASE_BUDGET_OK, "{report:?}");
        assert_eq!(report.budget.offer_valid, Some(true));
        let maximo = report
            .budget
            .chosen_additional_maximum
            .clone()
            .expect("chosen scenario closed");
        assert_eq!(
            (maximo.amount_value, maximo.unit.as_str()),
            (160, "creditos")
        );
        let report = tramite.authorize(store).unwrap();
        assert_eq!(report.phase, PHASE_AUTHORIZED, "{report:?}");
    }

    /// AC1: full happy path with the exact envelope the double receives,
    /// receipt with new identity and comparator with no deviation.
    #[test]
    fn happy_path_exact_envelope_receipt_and_comparator() {
        if !ffmpeg_present() {
            return;
        }
        let dir = tmpdir("feliz");
        let guide = make_clip(&dir, "guia.mp4", "testsrc=duration=2:size=576x324:rate=24");
        let outcome = dir.join("resultado.mp4");
        std::fs::copy(&guide, &outcome).unwrap();
        let store = almacen_en(&dir);
        let mut simulator = TransportSimulator::new();
        simulator.schedule(ProgrammedTransportResponse::ImmediateSuccess);
        simulator.next_send_result(&outcome);
        let mut tramite =
            Processing::new(dir.join("tramite"), entradas_base(&dir, &guide)).unwrap();
        hasta_autorizada(&mut tramite, &store);
        let comprometido = store.committed().unwrap();
        assert_eq!(comprometido.amount_value, 160);
        assert_eq!(comprometido.unit, "creditos");

        let report = tramite.send(&store, &mut simulator).unwrap();
        assert_eq!(report.phase, PHASE_SENT_CONFIRMED, "{report:?}");
        assert_eq!(simulator.uploads(), 1);
        assert_eq!(simulator.generations(), 1);
        assert_eq!(simulator.sends().len(), 1);
        let envelope = &simulator.sends()[0].envelope;
        eprintln!("sobre: {}", serde_json::to_string(envelope).unwrap());
        eprintln!(
            "operacion={:?} proveedor={:?} respuesta={:?}",
            report.authorization.operation_id, report.provider_id, report.response_id
        );
        let op = report.authorization.operation_id.clone().unwrap();
        assert!(op.starts_with("op-"));
        assert_eq!(envelope.operation_id, op);
        assert_eq!(envelope.job_id, "paso-sustituir-plano");
        assert_eq!(envelope.mode, "referencia");
        assert_eq!(envelope.catalog_id, "happywan-ref-2026-12");
        assert_eq!(envelope.catalog_version, 1);
        assert_eq!(
            (envelope.resolution_width, envelope.resolution_height),
            (1920, 1080)
        );
        assert_eq!(envelope.source_frames, 72);
        assert_eq!(
            (
                envelope.source_rate.numerator,
                envelope.source_rate.denominator
            ),
            (24, 1)
        );
        assert_eq!(envelope.resulting_frames, 72);
        assert_eq!(
            (
                envelope.resulting_seconds_numerator,
                envelope.resulting_seconds_denominator
            ),
            (3, 1)
        );
        assert_eq!(envelope.motion_references.len(), 1);
        let mov = &envelope.motion_references[0];
        assert_eq!(mov.id, "guia-movimiento-paso");
        assert_eq!(mov.blake3_hex, hash_of("material-guia-movimiento-paso"));
        assert_eq!(mov.size_bytes, 2048);
        assert_eq!(mov.frames, 72);
        assert_eq!((mov.rate.numerator, mov.rate.denominator), (24, 1));
        assert_eq!(envelope.aspect_references.len(), 1);
        let asp = &envelope.aspect_references[0];
        assert_eq!(asp.id, "aspecto-puerto-escena");
        assert_eq!(asp.role, Role::Scene);
        assert_eq!(asp.blake3_hex, hash_of("material-aspecto-puerto-escena"));
        assert_eq!(asp.size_bytes, 1024);
        assert_eq!(envelope.initial_frame, None);
        assert_eq!(envelope.final_frame, None);
        assert_eq!(envelope.prompt_id, "prompt-paso-v1");
        assert_eq!(envelope.final_quality, "1080p");
        assert_eq!(envelope.reserved_amount.amount_value, 160);
        assert_eq!(envelope.reserved_amount.unit, "creditos");
        let sobre_json = serde_json::to_string(envelope).unwrap();
        assert!(!sobre_json.contains("cuenta-tesoro-42"), "{sobre_json}");
        assert!(
            !sobre_json.to_lowercase().contains("credencial"),
            "{sobre_json}"
        );
        assert_eq!(report.sent_envelope.as_ref(), Some(envelope));
        assert_eq!(
            report.unclassified_references,
            vec!["aspecto-puerto-escena".to_string()]
        );
        assert_eq!(report.provider_declared_idempotency, Some(false));
        assert!(!report.requires_reconciliation);

        let report = tramite
            .query_until_ready(&store, &mut simulator, 5)
            .unwrap();
        assert_eq!(report.phase, PHASE_COMPARED, "{report:?}");
        eprintln!(
            "recibida={:?} blake3={:?} desvio={:?} estado={:?}",
            report.received_identity,
            report.received_blake3,
            report.first_deviation,
            report.comparator_state
        );
        assert_eq!(report.first_deviation, None);
        assert_eq!(
            report.comparator_state.as_deref(),
            Some("pendiente_inspeccion")
        );
        let recibida_id = report.received_identity.clone().unwrap();
        assert_eq!(report.received_blake3, Some(hash_de_bytes(&outcome)));
        let manifest = crate::received::load_record(&dir.join("registro-recibida")).unwrap();
        assert_eq!(manifest.identity, recibida_id);
        assert_ne!(manifest.identity, manifest.guide.identity);
        assert_eq!(
            tramite.state().guide_identity.as_deref(),
            Some(manifest.guide.identity.as_str())
        );
        assert_eq!(tramite.state().received_frames, Some(48));
        assert_eq!(report.execution_nature, ExecutionNature::SimulatedContract);
        assert_eq!(report.remote_capability, RemoteCapability::Unverified);
        assert!(report.adapter_is_simulator);
        assert_eq!(report.transport_uploads, 1);
        assert_eq!(report.transport_generations, 1);
        assert_eq!(report.ledger_mirror_calls, 1);
        let ledger = store.current_state().unwrap();
        assert_eq!(ledger.operations.len(), 1);
        assert_eq!(ledger.operations[0].state, OperationState::Confirmed);
        assert_eq!(ledger.committed_amount(), 160);
        let informe_json = serde_json::to_string(&report).unwrap();
        assert!(informe_json.contains("contrato_simulado"), "{informe_json}");
        assert!(informe_json.contains("sin_verificar"), "{informe_json}");
        assert!(!informe_json.contains("cuenta-tesoro-42"), "{informe_json}");
        assert!(
            report
                .authorization
                .destination_account_ref
                .starts_with("opaca:")
        );
        assert_eq!(
            report.authorization.destination_account_ref.len(),
            "opaca:".len() + 8
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn hash_de_bytes(path: &Path) -> String {
        let bytes = std::fs::read(path).unwrap();
        blake3::hash(&bytes).to_hex().to_string()
    }

    /// AC1/AC2: pending polling and identifier recovery after
    /// reopening the processing (new logical process over the same state).
    #[test]
    fn pending_and_recovery_after_reopen() {
        if !ffmpeg_present() {
            return;
        }
        let dir = tmpdir("pendiente");
        let guide = make_clip(&dir, "guia.mp4", "testsrc=duration=2:size=576x324:rate=24");
        let outcome = dir.join("resultado.mp4");
        std::fs::copy(&guide, &outcome).unwrap();
        let store = almacen_en(&dir);
        let mut simulator = TransportSimulator::new();
        simulator.schedule(ProgrammedTransportResponse::Pending {
            queries_until_ready: 2,
        });
        simulator.next_send_result(&outcome);
        let dir_tramite = dir.join("tramite");
        let (op_id, provider_id) = {
            let mut tramite = Processing::new(&dir_tramite, entradas_base(&dir, &guide)).unwrap();
            hasta_autorizada(&mut tramite, &store);
            let report = tramite.send(&store, &mut simulator).unwrap();
            assert_eq!(report.phase, PHASE_SENT_PENDING, "{report:?}");
            assert_eq!(
                store.current_state().unwrap().operations[0].state,
                OperationState::SentUncertain
            );
            (
                report.authorization.operation_id.clone().unwrap(),
                report.provider_id.clone().unwrap(),
            )
        };
        // Processing restart: new instance over the same state.
        let mut reabierto = Processing::open(&dir_tramite).unwrap();
        let antes = reabierto.report();
        assert_eq!(
            antes.authorization.operation_id.as_deref(),
            Some(op_id.as_str())
        );
        assert_eq!(antes.provider_id.as_deref(), Some(provider_id.as_str()));
        assert_eq!(antes.phase, PHASE_SENT_PENDING);
        assert_eq!(
            antes
                .sent_envelope
                .as_ref()
                .map(|s| s.operation_id.as_str()),
            Some(op_id.as_str())
        );
        assert_eq!(simulator.uploads(), 1, "reopening resends nothing");

        let report = reabierto
            .query_until_ready(&store, &mut simulator, 5)
            .unwrap();
        assert_eq!(report.phase, PHASE_COMPARED, "{report:?}");
        assert_eq!(simulator.queries(), 3);
        assert_eq!(report.transport_queries, 3);
        assert_eq!(simulator.uploads(), 1);
        assert_eq!(report.first_deviation, None);
        assert_eq!(
            store.current_state().unwrap().operations[0].state,
            OperationState::Confirmed
        );

        // Declared limit: a new simulator (another process) does not
        // know the job accepted by the previous one.
        let mut fresco = TransportSimulator::new();
        let consulta = TransportQuery {
            operation_id: op_id.clone(),
            provider_id: Some(provider_id.clone()),
        };
        assert_eq!(fresco.query(&consulta), TransportQueryState::NotFound);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// AC2: without send permission, zero uploads and zero generations;
    /// the denial stays in the ledger and the mirror double at zero.
    #[test]
    fn without_permission_zero_calls() {
        let dir = tmpdir("without-permission");
        let guide = dir.join("guia.mp4");
        std::fs::write(&guide, b"").unwrap();
        let store = almacen_en(&dir);
        let mut simulator = TransportSimulator::new();
        simulator.schedule(ProgrammedTransportResponse::ImmediateSuccess);
        let mut inputs = entradas_base(&dir, &guide);
        inputs.send_permission = false;
        let mut tramite = Processing::new(dir.join("tramite"), inputs).unwrap();
        hasta_autorizada(&mut tramite, &store);
        let report = tramite.send(&store, &mut simulator).unwrap();
        assert_eq!(report.phase, PHASE_STOPPED_SEND, "{report:?}");
        assert_eq!(report.stop_reason.as_deref(), Some("permiso_denegado"));
        assert_eq!((simulator.uploads(), simulator.generations()), (0, 0));
        assert_eq!(report.transport_uploads, 0);
        assert_eq!(report.transport_generations, 0);
        assert_eq!(report.ledger_mirror_calls, 0);
        assert!(
            report.sent_envelope.is_some(),
            "the envelope exists but never left"
        );
        assert_eq!(simulator.sends().len(), 0);
        let ledger = store.current_state().unwrap();
        assert_eq!(ledger.operations[0].state, OperationState::Reserved);
        assert!(
            ledger
                .denials
                .iter()
                .any(|d| d.reason == "sin_permiso_envio"),
            "{:?}",
            ledger.denials
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// AC2: without declared credentials, zero uploads/generations and
    /// not even the ledger denial: nothing was touched.
    #[test]
    fn without_credentials_zero_calls() {
        let dir = tmpdir("without-credentials");
        let guide = dir.join("guia.mp4");
        std::fs::write(&guide, b"").unwrap();
        let store = almacen_en(&dir);
        let mut simulator = TransportSimulator::new();
        simulator.schedule(ProgrammedTransportResponse::ImmediateSuccess);
        let mut inputs = entradas_base(&dir, &guide);
        inputs.declared_credentials = false;
        let mut tramite = Processing::new(dir.join("tramite"), inputs).unwrap();
        hasta_autorizada(&mut tramite, &store);
        let report = tramite.send(&store, &mut simulator).unwrap();
        assert_eq!(report.phase, PHASE_STOPPED_SEND, "{report:?}");
        assert_eq!(
            report.stop_reason.as_deref(),
            Some("sin_credenciales_declaradas")
        );
        assert_eq!((simulator.uploads(), simulator.generations()), (0, 0));
        assert_eq!(report.ledger_mirror_calls, 0);
        let ledger = store.current_state().unwrap();
        assert_eq!(ledger.operations[0].state, OperationState::Reserved);
        assert!(ledger.denials.is_empty(), "{:?}", ledger.denials);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// AC2: expired budget stops before authorizing: the ledger
    /// stays empty and the adapter at zero.
    #[test]
    fn expired_budget_stops_before_authorizing() {
        let dir = tmpdir("expired-budget");
        let guide = dir.join("guia.mp4");
        std::fs::write(&guide, b"").unwrap();
        let store = almacen_en(&dir);
        let simulator = TransportSimulator::new();
        let mut inputs = entradas_base(&dir, &guide);
        inputs.evaluation_date = "2027-01-15".to_string();
        let mut tramite = Processing::new(dir.join("tramite"), inputs).unwrap();
        let report = tramite.prepare().unwrap();
        assert_eq!(report.phase, PHASE_PREPARED);
        let report = tramite.evaluate_budget().unwrap();
        assert_eq!(report.phase, PHASE_STOPPED_BUDGET, "{report:?}");
        assert_eq!(report.stop_reason.as_deref(), Some("oferta_caducada"));
        assert_eq!(report.budget.offer_valid, Some(false));
        assert!(
            report
                .budget
                .invalidation_reasons
                .contains(&"oferta_caducada".to_string())
        );
        assert_eq!((simulator.uploads(), simulator.generations()), (0, 0));
        let ledger = store.current_state().unwrap();
        assert!(ledger.operations.is_empty());
        assert_eq!(ledger.committed_amount(), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// AC1: incompatible and unverified preparation stop without
    /// calling anything in either case.
    #[test]
    fn incompatible_preparation_stops() {
        for (name, ancho, alto, fecha_ref, verdict, motivo) in [
            (
                "incompatible",
                800,
                600,
                "2026-12-18",
                "incompatible",
                "preparacion_incompatible",
            ),
            (
                "unverified",
                1920,
                1080,
                "2027-02-01",
                "sin_verificar",
                "preparacion_sin_verificar",
            ),
        ] {
            let dir = tmpdir(name);
            let guide = dir.join("guia.mp4");
            std::fs::write(&guide, b"").unwrap();
            let store = almacen_en(&dir);
            let simulator = TransportSimulator::new();
            let mut inputs = entradas_base(&dir, &guide);
            inputs.request = reference_request(ancho, alto);
            inputs.reference_date = fecha_ref.to_string();
            let mut tramite = Processing::new(dir.join("tramite"), inputs).unwrap();
            let report = tramite.prepare().unwrap();
            assert_eq!(report.phase, PHASE_STOPPED_PREPARATION, "{report:?}");
            assert_eq!(report.stop_reason.as_deref(), Some(motivo));
            assert_eq!(report.preparation.verdict.as_deref(), Some(verdict));
            assert!(!report.preparation.reasons.is_empty());
            assert_eq!(report.preparation.effect_uploads, 0);
            assert_eq!(report.preparation.effect_generations, 0);
            assert_eq!((simulator.uploads(), simulator.generations()), (0, 0));
            assert!(store.current_state().unwrap().operations.is_empty());
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    /// AC2: crash after sending with no declared idempotency key:
    /// uncertain state, no automatic resend, single reconciliation.
    #[test]
    fn crash_after_send_requires_reconciliation_without_resend() {
        if !ffmpeg_present() {
            return;
        }
        let dir = tmpdir("caida");
        let guide = make_clip(&dir, "guia.mp4", "testsrc=duration=2:size=576x324:rate=24");
        let outcome = dir.join("resultado.mp4");
        std::fs::copy(&guide, &outcome).unwrap();
        let store = almacen_en(&dir);
        let mut simulator = TransportSimulator::new();
        assert!(!simulator.declared_idempotency());
        simulator.schedule(ProgrammedTransportResponse::TimeoutAfterAcceptance);
        simulator.next_send_result(&outcome);
        let mut tramite =
            Processing::new(dir.join("tramite"), entradas_base(&dir, &guide)).unwrap();
        hasta_autorizada(&mut tramite, &store);
        let report = tramite.send(&store, &mut simulator).unwrap();
        assert_eq!(report.phase, PHASE_SENT_UNCERTAIN, "{report:?}");
        assert!(report.requires_reconciliation);
        assert_eq!(report.provider_declared_idempotency, Some(false));
        let op_id = report.authorization.operation_id.clone().unwrap();
        let provider_id = report.provider_id.clone().unwrap();
        let response_id = report.response_id.clone().unwrap();
        eprintln!("crash: op={op_id} provider={provider_id} response={response_id}");
        assert_eq!(provider_id, format!("sim-{op_id}-1"));
        assert_eq!(response_id, format!("fake-{op_id}-1"));
        assert_eq!((simulator.uploads(), simulator.generations()), (1, 1));
        let ledger = store.current_state().unwrap();
        assert_eq!(ledger.operations[0].state, OperationState::SentUncertain);
        assert_eq!(ledger.committed_amount(), 160);
        let asientos_incierta = ledger.entries.len();

        // Without reconciliation there is no resend: denied, counts intact.
        let error = tramite.send(&store, &mut simulator).unwrap_err();
        assert_eq!(error.code, RESEND_DENIED, "{error}");
        assert_eq!((simulator.uploads(), simulator.generations()), (1, 1));

        let report = tramite
            .reconcile_explicitly(&store, &mut simulator)
            .unwrap();
        assert_eq!(report.phase, PHASE_RECONCILED, "{report:?}");
        assert!(!report.requires_reconciliation);
        let ledger = store.current_state().unwrap();
        assert_eq!(ledger.operations[0].state, OperationState::Confirmed);
        assert_eq!(ledger.committed_amount(), 160);
        let asientos_confirmada = ledger.entries.len();
        assert!(asientos_confirmada > asientos_incierta);

        // Second reconciliation of the processing: rejected, ledger intact.
        let error = tramite
            .reconcile_explicitly(&store, &mut simulator)
            .unwrap_err();
        assert_eq!(error.code, INVALID_TRANSITION, "{error}");
        // And in the ledger, the same response is a duplicated no-op.
        let misma = RespProv {
            response_id: response_id.clone(),
            operation_id: op_id.clone(),
            outcome: ProviderOutcome::Confirmed,
        };
        let duplicada = store
            .reconcile("cliente-tramite-036", &op_id, &misma, "2026-12-18")
            .unwrap();
        assert!(!duplicada.applied);
        assert_eq!(duplicada.reason, "respuesta_duplicada");
        assert_eq!(
            store.current_state().unwrap().entries.len(),
            asientos_confirmada
        );
        assert_eq!(store.committed().unwrap().amount_value, 160);

        // Sending again without new authorization: denied too.
        let error = tramite.send(&store, &mut simulator).unwrap_err();
        assert_eq!(error.code, RESEND_DENIED, "{error}");
        assert_eq!((simulator.uploads(), simulator.generations()), (1, 1));

        let report = tramite.receive_and_compare().unwrap();
        assert_eq!(report.phase, PHASE_COMPARED, "{report:?}");
        assert_eq!(report.first_deviation, None);
        assert_eq!((simulator.uploads(), simulator.generations()), (1, 1));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// AC3: external certification requires attributable receipt and
    /// independent authorization; without both, always unverified.
    /// With both, capability verifies but this execution stays
    /// a simulated contract.
    #[test]
    fn external_certification_requires_receipt_and_authorization() {
        let dir = tmpdir("cert");
        let guide = dir.join("guia.mp4");
        std::fs::write(&guide, b"").unwrap();
        let mut tramite =
            Processing::new(dir.join("tramite"), entradas_base(&dir, &guide)).unwrap();
        let receipt = AttributableReceipt {
            who: "operadora-externa-036".to_string(),
            date: "2026-12-18".to_string(),
            what_was_executed: "generacion real de prueba contra el proveedor".to_string(),
            blake3_fingerprint: hash_of("comprobante-certificacion-036"),
        };
        let authorization = IndependentAuthorization {
            who: "autorizante-externo-036".to_string(),
            date: "2026-12-18".to_string(),
            scope: "certificar la capacidad remota".to_string(),
        };

        let without_receipt = tramite
            .register_external_certification(ExternalCertification {
                receipt: None,
                independent_authorization: Some(authorization.clone()),
            })
            .unwrap_err();
        assert_eq!(without_receipt.code, WITHOUT_RECEIPT, "{without_receipt}");
        assert_eq!(
            tramite.report().remote_capability,
            RemoteCapability::Unverified
        );

        let without_authorization = tramite
            .register_external_certification(ExternalCertification {
                receipt: Some(receipt.clone()),
                independent_authorization: None,
            })
            .unwrap_err();
        assert_eq!(
            without_authorization.code, WITHOUT_INDEPENDENT_AUTHORIZATION,
            "{without_authorization}"
        );
        assert_eq!(
            tramite.report().remote_capability,
            RemoteCapability::Unverified
        );

        let no_independiente = tramite
            .register_external_certification(ExternalCertification {
                receipt: Some(receipt.clone()),
                independent_authorization: Some(IndependentAuthorization {
                    who: "cliente-tramite-036".to_string(),
                    ..authorization.clone()
                }),
            })
            .unwrap_err();
        assert_eq!(
            no_independiente.code, WITHOUT_INDEPENDENT_AUTHORIZATION,
            "{no_independiente}"
        );
        assert_eq!(
            tramite.report().remote_capability,
            RemoteCapability::Unverified
        );
        assert_eq!(tramite.report().certification, None);

        let report = tramite
            .register_external_certification(ExternalCertification {
                receipt: Some(receipt),
                independent_authorization: Some(authorization),
            })
            .unwrap();
        assert_eq!(
            report.remote_capability,
            RemoteCapability::ExternallyVerified
        );
        assert_eq!(report.execution_nature, ExecutionNature::SimulatedContract);
        let registrada = report.certification.expect("certificacion registrada");
        assert_eq!(registrada.receipt_who, "operadora-externa-036");
        assert_eq!(registrada.authorizer_who, "autorizante-externo-036");
        assert_eq!(
            registrada.receipt_blake3_fingerprint,
            hash_of("comprobante-certificacion-036")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// AC1 (variant): with a different fixture, the comparator
    /// locates the first deviation on both scales.
    #[test]
    fn first_deviation_with_different_fixture() {
        if !ffmpeg_present() {
            return;
        }
        let dir = tmpdir("desvio");
        let guide = make_clip(&dir, "guia.mp4", "testsrc=duration=2:size=576x324:rate=24");
        let outcome = make_clip(
            &dir,
            "resultado-rojo.mp4",
            "color=c=red:duration=2:size=576x324:rate=24",
        );
        let store = almacen_en(&dir);
        let mut simulator = TransportSimulator::new();
        simulator.schedule(ProgrammedTransportResponse::ImmediateSuccess);
        simulator.next_send_result(&outcome);
        let mut tramite =
            Processing::new(dir.join("tramite"), entradas_base(&dir, &guide)).unwrap();
        let report = tramite.run_full(&store, &mut simulator, 5).unwrap();
        assert_eq!(report.phase, PHASE_COMPARED, "{report:?}");
        let desvio = report.first_deviation.expect("debe haber primer desvio");
        eprintln!("desvio: {desvio:?}");
        assert_eq!(desvio.guide_frame, 0);
        assert_eq!(desvio.received_frame, 0);
        assert_eq!(desvio.drift_frames, 0);
        assert!(report.received_identity.is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Style guardian: a reference declared `Revealing`
    /// stops processing before authorizing, with no reservation or send.
    #[test]
    fn revealing_guardian_stops_without_reservation() {
        let dir = tmpdir("guardian");
        let guide = dir.join("guia.mp4");
        std::fs::write(&guide, b"").unwrap();
        let store = almacen_en(&dir);
        let simulator = TransportSimulator::new();
        let mut inputs = entradas_base(&dir, &guide);
        inputs.materials[1].classification = Classification::Revealing;
        let mut tramite = Processing::new(dir.join("tramite"), inputs).unwrap();
        tramite.prepare().unwrap();
        tramite.evaluate_budget().unwrap();
        let report = tramite.authorize(&store).unwrap();
        assert_eq!(report.phase, PHASE_STOPPED_GUARDIAN, "{report:?}");
        assert_eq!(
            report.stop_reason.as_deref(),
            Some("referencia_reveladora:aspecto-puerto-escena")
        );
        assert_eq!((simulator.uploads(), simulator.generations()), (0, 0));
        assert!(store.current_state().unwrap().operations.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// SAI-126: impossible calendar dates are rejected on every
    /// processing date field with the existing
    /// `invalid_argument` code and path; a real leap day passes.
    #[test]
    fn impossible_calendar_dates_are_rejected_on_every_date_field() {
        let dir = tmpdir("sai126-dates");
        let guide = dir.join("guia.mp4");
        for bad in [
            "2026-02-31",
            "2026-02-29", // 2026 is not a leap year
            "2026-04-31",
            "2026-00-01",
            "2026-13-01",
            "2026-01-00",
            "2026-01-32",
        ] {
            let mut inputs = entradas_base(&dir, &guide);
            inputs.date = bad.to_string();
            let error = inputs.validate().unwrap_err();
            assert_eq!(error.code, INVALID_ARGUMENT, "fecha {bad}: {error}");
            assert_eq!(error.path.as_deref(), Some("fecha"), "fecha {bad}");

            let mut inputs = entradas_base(&dir, &guide);
            inputs.reference_date = bad.to_string();
            let error = inputs.validate().unwrap_err();
            assert_eq!(
                error.code, INVALID_ARGUMENT,
                "fecha_referencia {bad}: {error}"
            );
            assert_eq!(
                error.path.as_deref(),
                Some("fecha_referencia"),
                "fecha_referencia {bad}"
            );

            let mut inputs = entradas_base(&dir, &guide);
            inputs.evaluation_date = bad.to_string();
            let error = inputs.validate().unwrap_err();
            assert_eq!(
                error.code, INVALID_ARGUMENT,
                "fecha_evaluacion {bad}: {error}"
            );
            assert_eq!(
                error.path.as_deref(),
                Some("fecha_evaluacion"),
                "fecha_evaluacion {bad}"
            );
        }
        let mut inputs = entradas_base(&dir, &guide);
        inputs.date = "2024-02-29".to_string();
        inputs.reference_date = "2024-02-29".to_string();
        inputs.evaluation_date = "2024-02-29".to_string();
        inputs.validate().unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// SAI-126: the certification receipt and independent
    /// authorization dates follow the same rule and keep their
    /// existing rejection codes; nothing gets registered.
    #[test]
    fn impossible_certification_dates_are_rejected() {
        let dir = tmpdir("sai126-cert");
        let guide = dir.join("guia.mp4");
        std::fs::write(&guide, b"").unwrap();
        let mut tramite =
            Processing::new(dir.join("tramite"), entradas_base(&dir, &guide)).unwrap();
        let receipt = AttributableReceipt {
            who: "operadora-externa-036".to_string(),
            date: "2026-02-31".to_string(),
            what_was_executed: "generacion real de prueba contra el proveedor".to_string(),
            blake3_fingerprint: hash_of("comprobante-certificacion-036"),
        };
        let authorization = IndependentAuthorization {
            who: "autorizante-externo-036".to_string(),
            date: "2026-12-18".to_string(),
            scope: "certificar la capacidad remota".to_string(),
        };
        let error = tramite
            .register_external_certification(ExternalCertification {
                receipt: Some(receipt),
                independent_authorization: Some(authorization.clone()),
            })
            .unwrap_err();
        assert_eq!(error.code, WITHOUT_RECEIPT, "{error}");

        let receipt = AttributableReceipt {
            who: "operadora-externa-036".to_string(),
            date: "2026-12-18".to_string(),
            what_was_executed: "generacion real de prueba contra el proveedor".to_string(),
            blake3_fingerprint: hash_of("comprobante-certificacion-036"),
        };
        let error = tramite
            .register_external_certification(ExternalCertification {
                receipt: Some(receipt),
                independent_authorization: Some(IndependentAuthorization {
                    date: "2026-02-31".to_string(),
                    ..authorization
                }),
            })
            .unwrap_err();
        assert_eq!(
            error.code,
            crate::authorization::INVALID_ARGUMENT,
            "{error}"
        );
        assert_eq!(tramite.report().certification, None);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
