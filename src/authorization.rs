//! Persistent local simulator of authorization, reservation,
//! reconciliation and cancellation of jobs (SAI-033).
//!
//! **No real sending.** There is no network, accounts or charges: the “provider”
//! is an in-process double ([`FakeProvider`]) with programmable responses
//! (success, timeout after acceptance, prior rejection),
//! and the money is an integer with unit (`creditos` in tests)
//! against a declared cap in the state. Nothing here claims how
//! a real provider would behave before an uncertain response.
//!
//! **Seams.** The quoted identity and the amount are reused from
//! `budget` (SAI-032) as is — without duplicating the comparator —
//! because authorization stays bound to that quoted identity:
//! changing resolution, prompt, references or quality changes the
//! intention and requires new authorization, just as it invalidates the
//! offer. `base_revision` mirrors as data the public field
//! `Plan::base_revision` of `planner` (SAI-008): this increment
//! does not wire binary modules together (same criterion as
//! budget with `request`), so whoever has a plan dumps
//! its revision as a declared string. `planner.rs` is not modified
//! and its revision does not rotate. The CLI wiring (SAI-033, at integration
//! SAI-035) declares this module in the binary (`src/main.rs`)
//! next to `budget`, removes the provisional `src/lib.rs` library
//! of the simulator increment and moves its tests
//! to an in-binary module, as SAI-032 did.
//!
//! **Persistence.** The state lives in a single JSON file
//! (`autorizacion.json`, published file name) inside the directory the
//! caller declares; nothing is written outside. Each mutation re-reads
//! the file, applies the transition and rewrites it via a unique
//! temporary file in the same directory + rename. Atomic rename alone
//! would not serialize clients: two handles could read the same
//! available credits before either commits and double-spend (SAI-117).
//! Every read-modify-write cycle — including store initialization —
//! therefore runs under a per-ledger OS advisory lock on
//! `autorizacion.json.lock` in the same directory (`flock` on Unix,
//! `LockFileEx` on Windows; no new dependency): the lock identity is
//! stable per directory, unrelated stores never share a lock, and the
//! kernel releases the lock when a holder dies, so a crash cannot
//! strand a stale lock. Every attempt is non-blocking (`LOCK_NB` /
//! `LOCKFILE_FAIL_IMMEDIATELY`) and classified by outcome, never by a
//! platform-specific numeric code: contention (`WouldBlock` on Unix,
//! `ERROR_LOCK_VIOLATION` on Windows) polls until the deadline, while
//! anything else means the storage cannot lock. Waiting is bounded:
//! on timeout the operation is refused with `bloqueo_agotado`, and on
//! a filesystem without lock support it is refused fail-closed with
//! `bloqueo_no_soportado` — never silently proceeded unlocked. The
//! lock file itself is never deleted: unlinking it while a client
//! holds it could split the lock
//! identity. The caller reopens the store after a “restart” by
//! creating another instance over the same directory.
//!
//! **Intention identity and derivation.** The intention is
//! exactly: job, `base_revision`, quoted identity
//! (resolution, `prompt_id`, references in order, quality),
//! authorized materials by their Blake3 hash (normalized by
//! identifier), amount with unit, destination account as
//! opaque identifier and validity window. The base `operation_id`
//! is `op-` + 32 hex of the Blake3 of that intention's canonical JSON
//! !(without clock, client or send permission): the
//! same intention byte for byte derives the same id. Repeating the
//! active intention returns the existing operation without creating
//! another (idempotence like SAI-008 `accept`); any change
//! in a field derives a different id. If the previous generation
//! of the *same* intention ended terminal (cancelled/invalidated/
//! rejected), re-authorizing creates generation `base-g2`, `g3`…
//! !(the base id is deterministic; the generation counts previous
//! operations with the same base in the ledger).
//!
//! **Declared state machine.**
//!
//! - `Reserved` —double succeeds→ `Confirmed` (terminal).
//! - `Reserved` —timeout after acceptance→ `SentUncertain`.
//! - `Reserved` —rejection before acceptance→ stays `Reserved`
//!   (retryable; the double accepted nothing).
//! - `SentUncertain` —reconcile confirmed→ `Confirmed`;
//!   —reconcile rejected→ `RejectedByProvider` (terminal, releases).
//! - `Reserved` —explicit cancel→ `Cancelled` (terminal, releases).
//! - `Reserved` —new intention of same job→ `Invalidated`
//!   (terminal, releases), in the same write that reserves the new one.
//! - `SentUncertain` is never resent, cancelled nor invalidated:
//!   it keeps counting against the cap until reconciled (AC2).
//! - `Confirmed` is never cancelled nor released; resending it or
//!   reconciling its same response is a declared no-op.
//!
//! **Invariant.** The sum of committed (reserved +
//! uncertain + confirmed) never exceeds the cap: the reservation is
//! checked against the freshly re-read ledger in each operation,
//! and a balance rejection neither invalidates nor touches what is already reserved.
//! Cancellation requires an explicitly recorded operation (who,
//! injected date, reason as code); silence never releases.
//!
//! **Secrets.** The destination account is an opaque identifier
//! !(never a credential): it is stored in the local ledger because
//! it is part of the identity, but public reports replace it
//! with an `opaque:<8 hex>` fingerprint and omit free texts
//! !(cancellation reasons) and credentials, which this
//! simulator neither asks for nor accepts. Every date is injected by the caller
//! (`AAAA-MM-DD`, lexicographic comparison): the logic never
//! reads the clock.
use crate::budget::{Amount, QuotedIdentity};
use crate::calendar::is_valid_date;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::error::Error;
use std::fmt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

/// Identifier of the authorization-ledger schema.
pub const LEDGER_SCHEMA: &str = "saiakera.autorizacion-libro.v1";
/// Identifier of the public-report schema.
pub const REPORT_SCHEMA: &str = "saiakera.autorizacion-informe.v1";
/// Name of the state file inside the declared directory.
pub const STATE_FILE: &str = "autorizacion.json";
/// Name of the per-ledger lock file inside the declared directory.
pub const LOCK_FILE: &str = "autorizacion.json.lock";

/// The arguments are not usable.
pub const INVALID_ARGUMENT: &str = "invalid_argument";
/// The job intention does not match the contract.
pub const INVALID_INTENTION: &str = "invalid_intencion";
/// The requested operation does not exist in the ledger.
pub const OPERATION_NOT_FOUND: &str = "operacion_no_encontrada";
/// The authorized balance does not cover the new reservation.
pub const INSUFFICIENT_FUNDS: &str = "fondos_insuficientes";
/// The profile has no send permission: nothing is transmitted.
pub const PERMISSION_DENIED: &str = "permiso_denegado";
/// The injected date falls outside the declared validity.
pub const VALIDITY_EXPIRED: &str = "vigencia_expirada";
/// A same-job operation is already confirmed: it is not duplicated.
pub const OPERATION_ALREADY_CONFIRMED: &str = "operacion_ya_confirmada";
/// The operation is in a state that does not admit the transition.
pub const STATE_NOT_SENDABLE: &str = "estado_no_enviable";
/// The state is uncertain: neither resend nor release by silence.
pub const UNCERTAIN_STATE: &str = "estado_incierto";
/// The provider response does not correspond to the operation.
pub const INVALID_RESPONSE: &str = "respuesta_invalida";
/// Two amounts declare different units.
pub const UNIDADES_MEZCLADAS: &str = "unidades_mezcladas";
/// The persisted ledger cannot be read or the declared cap differs.
pub const INVALID_STORE: &str = "almacen_invalido";
/// The per-ledger lock could not be taken within the bounded wait:
/// the operation is refused and nothing is read or written.
pub const LOCK_TIMEOUT: &str = "bloqueo_agotado";
/// The filesystem or platform does not support the OS advisory lock:
/// the operation is refused fail-closed instead of running unlocked.
pub const LOCK_UNSUPPORTED: &str = "bloqueo_no_soportado";

/// Authorization error with stable code and path of the datum.
#[derive(Debug, Clone)]
pub struct AuthorizationError {
    /// Stable code, readable without interpreting human text.
    pub code: &'static str,
    /// Explanation for the person reading the error.
    pub message: String,
    /// Path of the failing datum, like `intencion.importe` (published v1 path).
    pub path: Option<String>,
}
impl AuthorizationError {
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
impl fmt::Display for AuthorizationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.path {
            Some(p) => write!(f, "{}: {} ({})", self.code, self.message, p),
            None => write!(f, "{}: {}", self.code, self.message),
        }
    }
}
impl Error for AuthorizationError {}

fn valid_identifier(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.chars().all(|c| !c.is_whitespace() && !c.is_control())
}

fn valid_unit(unidad: &str) -> bool {
    !unidad.is_empty()
        && unidad.len() <= 32
        && unidad
            .chars()
            .all(|c| !c.is_whitespace() && !c.is_control())
}

fn valid_hash(hash: &str) -> bool {
    hash.len() == 64
        && hash
            .chars()
            .all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c))
}

/// Opaque fingerprint for reports: 8 hex of the value's Blake3. The
/// report never contains the full value (the account travels thus).
fn opaque_fingerprint(value: &str) -> String {
    format!(
        "opaca:{}",
        &blake3::hash(value.as_bytes()).to_hex().as_str()[..8]
    )
}

/// Declared validity window, both ends inclusive.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Validity {
    /// First day of validity (`AAAA-MM-DD`).
    #[serde(rename = "desde", alias = "from")]
    pub from: String,
    /// Last day of validity (`AAAA-MM-DD`).
    #[serde(rename = "hasta", alias = "to")]
    pub to: String,
}
impl Validity {
    /// Whether the injected date falls inside the window.
    pub fn contains(&self, date: &str) -> bool {
        self.from.as_str() <= date && date <= self.to.as_str()
    }
}

/// An authorized material: declared identifier, its Blake3 hash
/// in lowercase hex and its size in bytes. The bytes themselves never
/// go anywhere; what is authorized is exactly this hash.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AuthorizedMaterial {
    /// Declared identifier of the material.
    #[serde(rename = "identificador", alias = "identifier")]
    pub identifier: String,
    /// Blake3 hash of the authorized material (64 lowercase hex).
    pub blake3_hex: String,
    /// Size of the material in bytes.
    #[serde(rename = "tamano_bytes", alias = "size_bytes")]
    pub size_bytes: u64,
}

/// The exact job intention an authorization stays bound to.
/// Any change in any field (revision,
/// quoted identity, material hashes, amount, destination
/// account or validity) derives another intention and requires new
/// authorization: the previous one is neither reused nor updated silently.
/// `send_permission` belongs to the profile, not the identity: it does not enter
/// the derivation of the `operation_id`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct IntentionIdentity {
    /// Identifier of the job (one job, one active reservation).
    #[serde(rename = "trabajo_id", alias = "job_id")]
    pub job_id: String,
    /// Declared base revision (as data: `Plan::base_revision`
    /// of `planner`, dumped by whoever has the plan).
    pub base_revision: String,
    /// Quoted identity of `budget` (SAI-032), reused.
    #[serde(rename = "identidad_cotizada", alias = "quoted_identity")]
    pub quoted_identity: QuotedIdentity,
    /// Authorized materials; normalized by identifier
    /// before deriving the id and before storing.
    #[serde(rename = "materiales", alias = "materials")]
    pub materials: Vec<AuthorizedMaterial>,
    /// Exact cost with declared unit: what is reserved.
    #[serde(rename = "importe", alias = "amount")]
    pub amount: Amount,
    /// Destination account as a declared opaque identifier.
    /// Never a credential; in reports only its fingerprint travels.
    #[serde(rename = "cuenta_destino_id", alias = "destination_account_id")]
    pub destination_account_id: String,
    /// Validity window of this intention.
    #[serde(rename = "vigencia", alias = "validity")]
    pub validity: Validity,
    /// Send permission of the authorizing profile. Without permission it
    /// can reserve, but sending is denied without transmitting.
    #[serde(rename = "permiso_envio", alias = "send_permission")]
    pub send_permission: bool,
}

/// The intention with materials normalized by identifier:
/// the form that is derived and persisted, so the caller's declaration
/// order does not create different intentions.
fn normalized(intention: &IntentionIdentity) -> IntentionIdentity {
    let mut copy = intention.clone();
    copy.materials
        .sort_by(|a, b| a.identifier.cmp(&b.identifier));
    copy
}

fn validate_intention(intention: &IntentionIdentity) -> Result<(), AuthorizationError> {
    let path = "intencion";
    if !valid_identifier(&intention.job_id) {
        return Err(AuthorizationError::with_path(
            INVALID_INTENTION,
            "The job identifier is empty or contains spaces",
            format!("{path}.trabajo_id"),
        ));
    }
    if intention.base_revision.is_empty()
        || intention.base_revision.len() > 128
        || intention
            .base_revision
            .chars()
            .any(|c| c.is_whitespace() || c.is_control())
    {
        return Err(AuthorizationError::with_path(
            INVALID_INTENTION,
            "The base revision is empty, exceeds 128 characters or contains spaces",
            format!("{path}.base_revision"),
        ));
    }
    let id = &intention.quoted_identity;
    if id.resolution.width == 0 || id.resolution.height == 0 {
        return Err(AuthorizationError::with_path(
            INVALID_INTENTION,
            "The quoted resolution cannot have zero pixels",
            format!("{path}.identidad_cotizada.resolution"),
        ));
    }
    if !valid_identifier(&id.prompt_id) {
        return Err(AuthorizationError::with_path(
            INVALID_INTENTION,
            "The prompt identity is empty or contains spaces",
            format!("{path}.identidad_cotizada.prompt_id"),
        ));
    }
    let mut seen: Vec<&str> = Vec::new();
    for (i, reference) in id.references.iter().enumerate() {
        if !valid_identifier(reference) {
            return Err(AuthorizationError::with_path(
                INVALID_INTENTION,
                "A reference identifier is empty or contains spaces",
                format!("{path}.identidad_cotizada.references[{i}]"),
            ));
        }
        if seen.contains(&reference.as_str()) {
            return Err(AuthorizationError::with_path(
                INVALID_INTENTION,
                format!("Reference \"{reference}\" is declared twice"),
                format!("{path}.identidad_cotizada.references[{i}]"),
            ));
        }
        seen.push(reference);
    }
    if !valid_identifier(&id.final_quality) {
        return Err(AuthorizationError::with_path(
            INVALID_INTENTION,
            "The quoted final quality is empty or contains spaces",
            format!("{path}.identidad_cotizada.final_quality"),
        ));
    }
    if intention.materials.is_empty() {
        return Err(AuthorizationError::with_path(
            INVALID_INTENTION,
            "The intention authorizes no material: declare at least one",
            format!("{path}.materiales"),
        ));
    }
    let mut ids: Vec<&str> = Vec::new();
    for (i, material) in intention.materials.iter().enumerate() {
        if !valid_identifier(&material.identifier) {
            return Err(AuthorizationError::with_path(
                INVALID_INTENTION,
                "A material identifier is empty or contains spaces",
                format!("{path}.materiales[{i}].identificador"),
            ));
        }
        if ids.contains(&material.identifier.as_str()) {
            return Err(AuthorizationError::with_path(
                INVALID_INTENTION,
                format!("Material \"{}\" is declared twice", material.identifier),
                format!("{path}.materiales[{i}].identificador"),
            ));
        }
        ids.push(&material.identifier);
        if !valid_hash(&material.blake3_hex) {
            return Err(AuthorizationError::with_path(
                INVALID_INTENTION,
                "A material hash is not 64 lowercase Blake3 hex",
                format!("{path}.materiales[{i}].blake3_hex"),
            ));
        }
    }
    if intention.amount.amount_value == 0 || !valid_unit(&intention.amount.unit) {
        return Err(AuthorizationError::with_path(
            INVALID_INTENTION,
            "The amount is zero or its unit is empty or contains spaces",
            format!("{path}.importe"),
        ));
    }
    if !valid_identifier(&intention.destination_account_id) {
        return Err(AuthorizationError::with_path(
            INVALID_INTENTION,
            "The destination-account opaque identifier is empty or contains spaces",
            format!("{path}.cuenta_destino_id"),
        ));
    }
    for (field, value) in [
        ("desde", &intention.validity.from),
        ("hasta", &intention.validity.to),
    ] {
        if !is_valid_date(value) {
            return Err(AuthorizationError::with_path(
                INVALID_INTENTION,
                format!("Validity date {field} \"{value}\" is not in AAAA-MM-DD form"),
                format!("{path}.vigencia.{field}"),
            ));
        }
    }
    if intention.validity.from > intention.validity.to {
        return Err(AuthorizationError::new(
            INVALID_INTENTION,
            format!(
                "The validity window is inverted: {} .. {}",
                intention.validity.from, intention.validity.to
            ),
        ));
    }
    Ok(())
}

/// Deterministic base id of an intention: `op-` + 32 hex of
/// the Blake3 of its canonical JSON (normalized materials). Without
/// clock, client or permission: the same intention byte for
/// byte always derives the same id, also after a restart.
pub fn operation_id_for(intention: &IntentionIdentity) -> String {
    let canonical = {
        let mut copy = normalized(intention);
        // Permission belongs to the profile, not the quoted identity:
        // two profiles with different flags authorize the same thing.
        copy.send_permission = true;
        copy
    };
    let bytes = serde_json::to_vec(&canonical).expect("the intention always serializes");
    format!("op-{}", &blake3::hash(&bytes).to_hex().as_str()[..32])
}

/// State of an operation in the state machine declared in the header.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum OperationState {
    /// Reserved against the cap, not yet sent (or retryable).
    #[serde(rename = "reservada", alias = "reserved")]
    Reserved,
    /// Sent and accepted by the double, with no response received:
    /// uncertain, it keeps counting against the cap (AC2).
    #[serde(rename = "enviada_incierta", alias = "sent_uncertain")]
    SentUncertain,
    /// Confirmed by the double or reconciled: single charge applied.
    #[serde(rename = "confirmada", alias = "confirmed")]
    Confirmed,
    /// The double rejected it when reconciling: terminal, already released.
    #[serde(rename = "rechazada_proveedor", alias = "rejected_by_provider")]
    RejectedByProvider,
    /// Explicitly cancelled from `Reserved`: released.
    #[serde(rename = "cancelada", alias = "cancelled")]
    Cancelled,
    /// Replaced by a new intention of the same job: released.
    #[serde(rename = "invalidada", alias = "invalidated")]
    Invalidated,
}
impl OperationState {
    /// Stable name of the state (published v1 value).
    pub fn name(self) -> &'static str {
        match self {
            OperationState::Reserved => "reservada",
            OperationState::SentUncertain => "enviada_incierta",
            OperationState::Confirmed => "confirmada",
            OperationState::RejectedByProvider => "rechazada_proveedor",
            OperationState::Cancelled => "cancelada",
            OperationState::Invalidated => "invalidada",
        }
    }
    /// Whether it counts against the cap (reserved, uncertain or confirmed).
    pub fn counts_against_cap(self) -> bool {
        matches!(
            self,
            OperationState::Reserved | OperationState::SentUncertain | OperationState::Confirmed
        )
    }
    /// Whether it is terminal for this generation of the operation.
    #[allow(dead_code)]
    pub fn is_terminal(self) -> bool {
        matches!(
            self,
            OperationState::Confirmed
                | OperationState::RejectedByProvider
                | OperationState::Cancelled
                | OperationState::Invalidated
        )
    }
}

/// Outcome the double may return about an operation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ProviderOutcome {
    /// The operation ended up confirmed exactly once.
    #[serde(rename = "confirmada", alias = "confirmed")]
    Confirmed,
    /// The operation was rejected; its reservation is released when reconciling.
    #[serde(rename = "rechazada", alias = "rejected")]
    Rejected,
}

/// Fake-provider response about an operation. Its
/// `response_id` is what makes reconciliation idempotent:
/// applying the same response twice is a declared no-op.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ProviderResponse {
    /// Identifier of this response (unique per accepted send).
    #[serde(rename = "respuesta_id", alias = "response_id")]
    pub response_id: String,
    /// Operation it responds about.
    #[serde(rename = "operacion_id", alias = "operation_id")]
    pub operation_id: String,
    /// Declared outcome of the response.
    #[serde(rename = "resultado", alias = "outcome")]
    pub outcome: ProviderOutcome,
}

/// An event of an operation's history (codes, no free texts).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct OperationEvent {
    /// Stable event code (`autorizada`, `envio_timeout`, …; published v1 values).
    #[serde(rename = "tipo", alias = "kind")]
    pub kind: String,
    /// Injected date of the event.
    #[serde(rename = "fecha", alias = "date")]
    pub date: String,
    /// Declared client that executed the operation.
    #[serde(rename = "cliente_id", alias = "client_id")]
    pub client_id: String,
    /// Declared reason (only explicit cancellation carries it;
    /// the public report omits free texts, see header).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[serde(rename = "motivo", alias = "reason")]
    pub reason: Option<String>,
}

/// Persistent record of an authorized operation: full
/// intention identity, reserved amount and state.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Operation {
    /// Identifier of the generation (`op-…` or `op-…-g2` after a terminal).
    #[serde(rename = "operacion_id", alias = "operation_id")]
    pub operation_id: String,
    /// Deterministic base id every generation derives from.
    pub base_id: String,
    /// Full identity of the authorized intention.
    #[serde(rename = "identidad", alias = "identity")]
    pub identity: IntentionIdentity,
    /// Amount reserved against the cap (equal to `identity.amount`).
    #[serde(rename = "importe_reservado", alias = "reserved_amount")]
    pub reserved_amount: Amount,
    /// Current state in the declared machine.
    #[serde(rename = "estado", alias = "state")]
    pub state: OperationState,
    /// Response already applied, if confirmation/rejection was applied.
    #[serde(rename = "respuesta_aplicada", alias = "applied_response")]
    pub applied_response: Option<ProviderResponse>,
    /// Event history of the operation.
    #[serde(rename = "historial", alias = "history")]
    pub history: Vec<OperationEvent>,
}

/// Recorded denial: attempts that transmitted and reserved
/// nothing new (balance, permission, validity, cancellation
/// over a non-cancellable state). Codes only, never secrets.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Denial {
    /// Injected date of the denied attempt.
    #[serde(rename = "fecha", alias = "date")]
    pub date: String,
    /// Declared client that attempted it.
    #[serde(rename = "cliente_id", alias = "client_id")]
    pub client_id: String,
    /// Affected operation, if there was one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[serde(rename = "operacion_id", alias = "operation_id")]
    pub operation_id: Option<String>,
    /// Stable reason code (`sin_permiso_envio`, …; published v1 value).
    #[serde(rename = "motivo", alias = "reason")]
    pub reason: String,
}

/// Ledger-entry kind: money only (reservation/release/confirmation).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum EntryKind {
    /// The amount was reserved against the cap.
    #[serde(rename = "reserva", alias = "reservation")]
    Reservation,
    /// The amount was released (cancel, invalidate or reconciled rejection).
    #[serde(rename = "liberacion", alias = "release")]
    Release,
    /// The reservation became a confirmed charge (exactly once).
    #[serde(rename = "confirmacion", alias = "confirmation")]
    Confirmation,
}

/// Ledger entry: auditable proof of each movement.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LedgerEntry {
    /// Increasing sequence in the ledger.
    #[serde(rename = "secuencia", alias = "sequence")]
    pub sequence: u64,
    /// Kind of the movement.
    #[serde(rename = "tipo", alias = "kind")]
    pub kind: EntryKind,
    /// Affected operation.
    #[serde(rename = "operacion_id", alias = "operation_id")]
    pub operation_id: String,
    /// Amount of the movement, with unit.
    #[serde(rename = "importe", alias = "amount")]
    pub amount: Amount,
    /// Injected date of the movement.
    #[serde(rename = "fecha", alias = "date")]
    pub date: String,
    /// Declared client that executed it.
    #[serde(rename = "cliente_id", alias = "client_id")]
    pub client_id: String,
}

/// The full persisted ledger: declared cap, operations,
/// denials and entries. It is what survives a restart.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SimulatedLedger {
    /// Schema of the ledger.
    pub schema: String,
    /// Cap (authorized balance) declared when opening the store.
    #[serde(rename = "tope", alias = "cap")]
    pub cap: Amount,
    /// Authorized operations, in creation order.
    #[serde(rename = "operaciones", alias = "operations")]
    pub operations: Vec<Operation>,
    /// Recorded denied attempts.
    #[serde(rename = "denegaciones", alias = "denials")]
    pub denials: Vec<Denial>,
    /// Money movements, in sequence.
    #[serde(rename = "asientos", alias = "entries")]
    pub entries: Vec<LedgerEntry>,
}
impl SimulatedLedger {
    /// Exact total committed now: reserved + uncertain + confirmed.
    /// `None` when the sum leaves the `u64` representation (SAI-136):
    /// reachable only from a ledger persisted outside `authorize`,
    /// which never commits over the cap.
    pub fn checked_committed_amount(&self) -> Option<u64> {
        self.operations
            .iter()
            .filter(|op| op.state.counts_against_cap())
            .map(|op| op.reserved_amount.amount_value)
            .try_fold(0u64, |acc, n| acc.checked_add(n))
    }
    /// Total committed now for reporting. Exact while the total is
    /// representable; clamped to `u64::MAX` otherwise. Authorization
    /// never relies on this clamp — it gates on
    /// [`Self::checked_committed_amount`] (SAI-136).
    pub fn committed_amount(&self) -> u64 {
        self.checked_committed_amount().unwrap_or(u64::MAX)
    }
    fn next_sequence(&self) -> u64 {
        self.entries.len() as u64 + 1
    }
    fn find_operation<'a>(
        ledger: &'a mut SimulatedLedger,
        operation_id: &str,
    ) -> Option<&'a mut Operation> {
        ledger
            .operations
            .iter_mut()
            .find(|op| op.operation_id == operation_id)
    }
}

fn ledger_entry(
    sequence: u64,
    kind: EntryKind,
    operation_id: &str,
    amount: &Amount,
    date: &str,
    client_id: &str,
) -> LedgerEntry {
    LedgerEntry {
        sequence,
        kind,
        operation_id: operation_id.to_string(),
        amount: amount.clone(),
        date: date.to_string(),
        client_id: client_id.to_string(),
    }
}

/// Outcome of authorizing: the operation and whether it was created now or is
/// an idempotent replay of the same exact intention.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AuthorizationOutcome {
    /// The existing or newly created operation.
    pub operation: Operation,
    /// `true` if created now; `false` if replay without duplicating.
    pub created: bool,
    /// Total committed after the operation.
    pub committed: Amount,
}

/// Outcome of sending to the double (or retrying it).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SendOutcome {
    /// The double confirmed; the response was applied exactly once.
    Confirmed(ProviderResponse),
    /// Uncertain: the double accepted with no response, or it already was.
    /// There never was a second send in the second case.
    Uncertain(Operation),
    /// The double rejected before accepting: it stays `Reserved`.
    RejectedBeforeAcceptance(Operation),
    /// Already confirmed: replay without calling the double.
    AlreadyConfirmed(ProviderResponse),
}

/// Outcome of reconciling a late or duplicated response.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReconciliationOutcome {
    /// The operation after reconciling (or intact if duplicated).
    pub operation: Operation,
    /// `true` if this call applied the state change.
    pub applied: bool,
    /// Stable reason: `aplicada`, `respuesta_duplicada`,
    /// `ya_confirmada` or `ya_rechazada` (published v1 values).
    pub reason: &'static str,
}

/// Outcome of cancelling: the operation and whether this call released.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CancellationOutcome {
    /// The operation after cancellation (or intact if it already was).
    pub operation: Operation,
    /// `true` if this call released the reservation.
    pub applied: bool,
}

/// Programmed response of the fake provider for the next send.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProgrammedResponse {
    /// Accepts and answers confirming in the same call.
    Success,
    /// Accepts (stores the send) but the client receives no response:
    /// timeout after sending, persistent uncertain state.
    TimeoutAfterSend,
    /// Rejects before accepting: no send is recorded.
    RejectionBeforeAcceptance,
}

/// A send the fake provider truly accepted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProviderSend {
    /// Received operation.
    pub operation_id: String,
    /// Declared job in the send.
    pub job_id: String,
    /// Amount of the send, with unit (no account or credentials:
    /// the double only receives what it needs to answer).
    pub amount: Amount,
    /// Response this send will generate when reconciled.
    pub response_id: String,
}

/// Immediate outcome of calling the double.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ImmediateResponse {
    /// Confirmed in the same call, with its response.
    Confirmed(ProviderResponse),
    /// Accepted with no response to the client: timeout after sending.
    Timeout,
    /// Rejected before accepting.
    PriorRejection,
}

/// In-process fake provider, no network: counts calls,
/// stores accepted sends and answers as programmed.
/// With no programmed response, it rejects before accepting (closed
/// by default: asking for success must be declared in the test).
#[derive(Clone, Debug, Default)]
pub struct FakeProvider {
    scheduled: VecDeque<ProgrammedResponse>,
    sends: Vec<ProviderSend>,
    calls: usize,
}
impl FakeProvider {
    /// A double with no programmed responses.
    pub fn new() -> Self {
        Self::default()
    }
    /// Programs the response of the next send.
    pub fn schedule(&mut self, respuesta: ProgrammedResponse) {
        self.scheduled.push_back(respuesta);
    }
    /// Times somebody called the double (including permissionless ones
    /// that never arrived: those do not even count here).
    pub fn calls(&self) -> usize {
        self.calls
    }
    /// Truly accepted sends, in order.
    pub fn sends(&self) -> &[ProviderSend] {
        &self.sends
    }
    /// Records a send as programmed. Only the store invokes it
    /// after checking permission, validity and state.
    pub fn record_send(
        &mut self,
        operation_id: &str,
        job_id: &str,
        amount: &Amount,
    ) -> ImmediateResponse {
        self.calls += 1;
        match self
            .scheduled
            .pop_front()
            .unwrap_or(ProgrammedResponse::RejectionBeforeAcceptance)
        {
            ProgrammedResponse::RejectionBeforeAcceptance => ImmediateResponse::PriorRejection,
            scheduled_response => {
                let response_id = format!("fake-{operation_id}-{}", self.sends.len() + 1);
                self.sends.push(ProviderSend {
                    operation_id: operation_id.to_string(),
                    job_id: job_id.to_string(),
                    amount: amount.clone(),
                    response_id: response_id.clone(),
                });
                match scheduled_response {
                    ProgrammedResponse::Success => ImmediateResponse::Confirmed(ProviderResponse {
                        response_id,
                        operation_id: operation_id.to_string(),
                        outcome: ProviderOutcome::Confirmed,
                    }),
                    ProgrammedResponse::TimeoutAfterSend => ImmediateResponse::Timeout,
                    ProgrammedResponse::RejectionBeforeAcceptance => unreachable!(),
                }
            }
        }
    }
    /// The late response of an already accepted send: the same
    /// `response_id` always, so reconciling the same response twice
    /// is a checkable no-op.
    #[allow(dead_code)]
    pub fn late_response(&self, operation_id: &str) -> Option<ProviderResponse> {
        self.sends
            .iter()
            .find(|envio| envio.operation_id == operation_id)
            .map(|envio| ProviderResponse {
                response_id: envio.response_id.clone(),
                operation_id: operation_id.to_string(),
                outcome: ProviderOutcome::Confirmed,
            })
    }
}

/// Sequence making each temporary write name unique within this process;
/// combined with the process id and a timestamp, two clients never share
/// a temporary file (SAI-117).
static TEMP_SEQUENCE: AtomicU64 = AtomicU64::new(0);

/// Bounded wait for the per-ledger lock: holders are local JSON writes
/// (milliseconds), so expiring means a live holder is stuck.
const LOCK_WAIT: Duration = Duration::from_secs(10);
/// Poll interval while waiting for the per-ledger lock.
const LOCK_POLL: Duration = Duration::from_millis(10);

/// Outcome of one non-blocking lock attempt.
enum LockAttempt {
    Acquired,
    Contended,
    /// Locking is unavailable here; carries the OS error when there is one.
    Unsupported(Option<i32>),
}

/// Held per-ledger lock. Dropping it — or process death, via the kernel —
/// releases the OS advisory lock. The lock file itself stays in place by
/// design: unlinking it while held could split the lock identity.
struct LedgerLock {
    file: std::fs::File,
}

impl Drop for LedgerLock {
    fn drop(&mut self) {
        unlock_file(&self.file);
    }
}

#[cfg(unix)]
mod lock_ffi {
    use std::os::unix::io::RawFd;

    pub const LOCK_EX: i32 = 2;
    pub const LOCK_NB: i32 = 4;
    pub const LOCK_UN: i32 = 8;

    unsafe extern "C" {
        pub fn flock(fd: RawFd, operation: i32) -> i32;
    }
}

#[cfg(unix)]
fn try_lock_file(file: &std::fs::File) -> LockAttempt {
    use std::os::unix::io::AsRawFd;
    let rc = unsafe { lock_ffi::flock(file.as_raw_fd(), lock_ffi::LOCK_EX | lock_ffi::LOCK_NB) };
    if rc == 0 {
        return LockAttempt::Acquired;
    }
    // Classify by kind, not by raw errno: EAGAIN/EWOULDBLOCK maps to
    // `WouldBlock` on every Unix flavour (its number differs: 11 on
    // Linux, 35 on macOS) and EINTR to `Interrupted`; both retry. Any
    // other failure (ENOLCK, EOPNOTSUPP, ...) means this storage
    // cannot lock and stays separate from contention (SAI-137).
    let error = std::io::Error::last_os_error();
    match error.kind() {
        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::Interrupted => LockAttempt::Contended,
        _ => LockAttempt::Unsupported(error.raw_os_error()),
    }
}

#[cfg(unix)]
fn unlock_file(file: &std::fs::File) {
    use std::os::unix::io::AsRawFd;
    let _ = unsafe { lock_ffi::flock(file.as_raw_fd(), lock_ffi::LOCK_UN) };
}

#[cfg(windows)]
mod lock_ffi {
    use std::os::raw::c_void;
    use std::os::windows::io::RawHandle;

    pub const LOCKFILE_FAIL_IMMEDIATELY: u32 = 0x0000_0001;
    pub const LOCKFILE_EXCLUSIVE_LOCK: u32 = 0x0000_0002;
    pub const ERROR_LOCK_VIOLATION: u32 = 33;

    #[repr(C)]
    pub struct Overlapped {
        internal: usize,
        internal_high: usize,
        offset: u32,
        offset_high: u32,
        event: *mut c_void,
    }

    impl Overlapped {
        pub fn zeroed() -> Self {
            Self {
                internal: 0,
                internal_high: 0,
                offset: 0,
                offset_high: 0,
                event: std::ptr::null_mut(),
            }
        }
    }

    unsafe extern "system" {
        pub fn LockFileEx(
            handle: RawHandle,
            flags: u32,
            reserved: u32,
            bytes_low: u32,
            bytes_high: u32,
            overlapped: *mut Overlapped,
        ) -> i32;
        pub fn UnlockFileEx(
            handle: RawHandle,
            reserved: u32,
            bytes_low: u32,
            bytes_high: u32,
            overlapped: *mut Overlapped,
        ) -> i32;
        pub fn GetLastError() -> u32;
    }
}

#[cfg(windows)]
fn try_lock_file(file: &std::fs::File) -> LockAttempt {
    use std::os::windows::io::AsRawHandle;
    let mut overlapped = lock_ffi::Overlapped::zeroed();
    // `LOCKFILE_FAIL_IMMEDIATELY` is what makes this a try-lock: without
    // it `LockFileEx` blocks indefinitely and the caller's deadline
    // can never govern the wait (SAI-137). Contention then surfaces
    // as `ERROR_LOCK_VIOLATION` instead of blocking.
    let rc = unsafe {
        lock_ffi::LockFileEx(
            file.as_raw_handle(),
            lock_ffi::LOCKFILE_EXCLUSIVE_LOCK | lock_ffi::LOCKFILE_FAIL_IMMEDIATELY,
            0,
            u32::MAX,
            u32::MAX,
            &mut overlapped,
        )
    };
    if rc != 0 {
        return LockAttempt::Acquired;
    }
    let error = unsafe { lock_ffi::GetLastError() };
    if error == lock_ffi::ERROR_LOCK_VIOLATION {
        LockAttempt::Contended
    } else {
        LockAttempt::Unsupported(Some(error as i32))
    }
}

#[cfg(windows)]
fn unlock_file(file: &std::fs::File) {
    use std::os::windows::io::AsRawHandle;
    let mut overlapped = lock_ffi::Overlapped::zeroed();
    let _ = unsafe {
        lock_ffi::UnlockFileEx(file.as_raw_handle(), 0, u32::MAX, u32::MAX, &mut overlapped)
    };
}

#[cfg(not(any(unix, windows)))]
fn try_lock_file(_file: &std::fs::File) -> LockAttempt {
    LockAttempt::Unsupported(None)
}

#[cfg(not(any(unix, windows)))]
fn unlock_file(_file: &std::fs::File) {}

/// Persistent local store over a declared directory.
/// Two instances over the same directory are the two clients:
/// each operation re-reads the ledger under the per-ledger lock, so two
/// clients interleaving — in this process or in different processes —
/// behaves as the serial sequence of their calls.
#[derive(Clone, Debug)]
pub struct AuthorizationStore {
    directory: PathBuf,
    cap: Amount,
}
impl AuthorizationStore {
    /// Opens (or creates) the store at `directory` with the declared
    /// cap. If the ledger already exists, the cap must match:
    /// changing the opened balance midway is not done silently.
    pub fn open(directory: impl Into<PathBuf>, cap: Amount) -> Result<Self, AuthorizationError> {
        if !valid_unit(&cap.unit) {
            return Err(AuthorizationError::with_path(
                INVALID_ARGUMENT,
                "The cap unit is empty, exceeds 32 characters or contains spaces",
                "tope.unit".to_string(),
            ));
        }
        let store = Self {
            directory: directory.into(),
            cap,
        };
        std::fs::create_dir_all(&store.directory).map_err(|e| {
            AuthorizationError::with_path(
                INVALID_STORE,
                format!("Could not create the declared state directory: {e}"),
                store.directory.display().to_string(),
            )
        })?;
        // Initialization is a read-modify-write too: two clients opening a
        // fresh directory concurrently must not both create the ledger.
        let _lock = store.acquire_ledger_lock()?;
        let path = store.ledger_path();
        if path.exists() {
            let ledger = store.load_ledger()?;
            if ledger.cap != store.cap {
                return Err(AuthorizationError::new(
                    INVALID_STORE,
                    format!(
                        "Declared cap \"{}\" is not that of the existing ledger \"{}\"",
                        store.cap.text(),
                        ledger.cap.text()
                    ),
                ));
            }
        } else {
            let ledger = SimulatedLedger {
                schema: LEDGER_SCHEMA.to_string(),
                cap: store.cap.clone(),
                operations: Vec::new(),
                denials: Vec::new(),
                entries: Vec::new(),
            };
            store.persist(&ledger)?;
        }
        Ok(store)
    }

    /// Path of the state file inside the declared directory.
    pub fn ledger_path(&self) -> PathBuf {
        self.directory.join(STATE_FILE)
    }

    /// Path of the per-ledger lock file: stable for this directory, and
    /// distinct from the lock file of any unrelated store.
    pub fn lock_path(&self) -> PathBuf {
        self.directory.join(LOCK_FILE)
    }

    /// Takes the per-ledger OS advisory lock, waiting a bounded time.
    /// Each acquisition opens a fresh file description, so threads of one
    /// process contend exactly like separate processes. On timeout or on
    /// a filesystem without lock support the caller is refused with a
    /// stable code — the ledger is never touched unlocked.
    fn acquire_ledger_lock(&self) -> Result<LedgerLock, AuthorizationError> {
        self.acquire_ledger_lock_within(LOCK_WAIT)
    }

    /// Takes the lock polling non-blocking attempts until `wait`
    /// expires (SAI-137: the deadline is injectable so the bounded
    /// timeout is testable without waiting out `LOCK_WAIT`). Every
    /// attempt returns immediately — `WouldBlock` contention on Unix,
    /// `ERROR_LOCK_VIOLATION` on Windows — so the deadline always
    /// governs; unsupported storage fails at once, before any wait.
    fn acquire_ledger_lock_within(&self, wait: Duration) -> Result<LedgerLock, AuthorizationError> {
        let path = self.lock_path();
        let file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&path)
            .map_err(|e| {
                AuthorizationError::with_path(
                    INVALID_STORE,
                    format!(
                        "Could not open the ledger lock file \"{}\": {e}",
                        path.display()
                    ),
                    path.display().to_string(),
                )
            })?;
        let deadline = Instant::now() + wait;
        loop {
            match try_lock_file(&file) {
                LockAttempt::Acquired => return Ok(LedgerLock { file }),
                LockAttempt::Unsupported(errno) => {
                    let detail = match errno {
                        Some(errno) => format!(" (OS error {errno})"),
                        None => " (platform without an OS advisory-lock binding)".to_string(),
                    };
                    return Err(AuthorizationError::with_path(
                        LOCK_UNSUPPORTED,
                        format!(
                            "The filesystem at \"{}\" does not support OS advisory locking{detail}: refusing to access the ledger unlocked",
                            path.display()
                        ),
                        path.display().to_string(),
                    ));
                }
                LockAttempt::Contended => {
                    if Instant::now() >= deadline {
                        let detail = if wait >= Duration::from_secs(1) {
                            format!("{} seconds", wait.as_secs())
                        } else {
                            format!("{} milliseconds", wait.as_millis())
                        };
                        return Err(AuthorizationError::with_path(
                            LOCK_TIMEOUT,
                            format!(
                                "The ledger lock could not be taken within {detail}: another client holds it. Nothing was read or written"
                            ),
                            path.display().to_string(),
                        ));
                    }
                    std::thread::sleep(LOCK_POLL);
                }
            }
        }
    }

    /// The ledger as it is right now on disk (re-read under the lock).
    #[allow(dead_code)]
    pub fn current_state(&self) -> Result<SimulatedLedger, AuthorizationError> {
        let _lock = self.acquire_ledger_lock()?;
        self.load_ledger()
    }

    /// Total committed now, in the cap's unit.
    #[allow(dead_code)]
    pub fn committed(&self) -> Result<Amount, AuthorizationError> {
        Ok(Amount {
            amount_value: self.current_state()?.committed_amount(),
            unit: self.cap.unit.clone(),
        })
    }

    fn load_ledger(&self) -> Result<SimulatedLedger, AuthorizationError> {
        let path = self.ledger_path();
        let texto = std::fs::read_to_string(&path).map_err(|e| {
            AuthorizationError::with_path(
                INVALID_STORE,
                format!(
                    "Could not read the local ledger \"{}\": {e}",
                    path.display()
                ),
                path.display().to_string(),
            )
        })?;
        let ledger: SimulatedLedger = serde_json::from_str(&texto).map_err(|e| {
            AuthorizationError::with_path(
                INVALID_STORE,
                format!("The local ledger does not match the contract: {e}"),
                path.display().to_string(),
            )
        })?;
        if ledger.schema != LEDGER_SCHEMA {
            return Err(AuthorizationError::with_path(
                INVALID_STORE,
                format!(
                    "The ledger schema is \"{}\", not \"{LEDGER_SCHEMA}\"",
                    ledger.schema
                ),
                path.display().to_string(),
            ));
        }
        validate_ledger_dates(&ledger).map_err(|detail| {
            AuthorizationError::with_path(INVALID_STORE, detail, path.display().to_string())
        })?;
        Ok(ledger)
    }

    /// Atomic write: unique temporary file in the same directory,
    /// `sync_all` and rename over the state file. Callers hold the
    /// per-ledger lock; the unique name (process id, sequence, timestamp)
    /// additionally keeps a crashed writer's leftover from colliding
    /// with a later write. A failed write removes its temporary file.
    fn persist(&self, ledger: &SimulatedLedger) -> Result<(), AuthorizationError> {
        use std::io::Write;
        let sequence = TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed);
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let temp_path = self.directory.join(format!(
            "{STATE_FILE}.tmp-{}-{sequence}-{nanos}",
            std::process::id()
        ));
        let texto = serde_json::to_string_pretty(ledger).map_err(|e| {
            AuthorizationError::new(INVALID_STORE, format!("The ledger does not serialize: {e}"))
        })?;
        let written = (|| -> std::io::Result<()> {
            let mut temp_file = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&temp_path)?;
            temp_file.write_all(texto.as_bytes())?;
            temp_file.sync_all()?;
            drop(temp_file);
            std::fs::rename(&temp_path, self.ledger_path())
        })();
        if written.is_err() {
            let _ = std::fs::remove_file(&temp_path);
        }
        written.map_err(|e| {
            AuthorizationError::with_path(
                INVALID_STORE,
                format!("Could not persist the local ledger: {e}"),
                self.directory.display().to_string(),
            )
        })
    }
}

/// Rejects a ledger holding an impossible calendar date anywhere:
/// validity endpoints, event history, denials or entries. Ledgers
/// written before the shared calendar rule (SAI-126) could record
/// dates such as `2026-02-31`; loading refuses them explicitly as
/// stored and never rewrites the file to make them pass. The caller
/// decides what to do with that store (repair or discard it outside
/// this API); no operation is served from it meanwhile.
fn validate_ledger_dates(ledger: &SimulatedLedger) -> Result<(), String> {
    let check = |where_: &str, value: &str| -> Result<(), String> {
        if is_valid_date(value) {
            Ok(())
        } else {
            Err(format!(
                "The local ledger holds the impossible date \"{value}\" at {where_}: \
                 refused as stored, without rewriting it"
            ))
        }
    };
    for operation in &ledger.operations {
        check(
            &format!(
                "operations[{}].identity.validity.from",
                operation.operation_id
            ),
            &operation.identity.validity.from,
        )?;
        check(
            &format!(
                "operations[{}].identity.validity.to",
                operation.operation_id
            ),
            &operation.identity.validity.to,
        )?;
        for (i, event) in operation.history.iter().enumerate() {
            check(
                &format!("operations[{}].history[{i}].date", operation.operation_id),
                &event.date,
            )?;
        }
    }
    for (i, denial) in ledger.denials.iter().enumerate() {
        check(&format!("denials[{i}].date"), &denial.date)?;
    }
    for (i, entry) in ledger.entries.iter().enumerate() {
        check(&format!("entries[{i}].date"), &entry.date)?;
    }
    Ok(())
}

/// Validates client and injected date common to every operation.
fn validate_call(client_id: &str, date: &str) -> Result<(), AuthorizationError> {
    if !valid_identifier(client_id) {
        return Err(AuthorizationError::with_path(
            INVALID_ARGUMENT,
            "The client identifier is empty or contains spaces",
            "cliente_id".to_string(),
        ));
    }
    if !is_valid_date(date) {
        return Err(AuthorizationError::with_path(
            INVALID_ARGUMENT,
            format!("Date \"{date}\" is not in AAAA-MM-DD form"),
            "fecha".to_string(),
        ));
    }
    Ok(())
}

fn deny(
    ledger: &mut SimulatedLedger,
    date: &str,
    client_id: &str,
    operation_id: Option<String>,
    reason: &str,
) {
    ledger.denials.push(Denial {
        date: date.to_string(),
        client_id: client_id.to_string(),
        operation_id,
        reason: reason.to_string(),
    });
}

fn event(kind: &str, date: &str, client_id: &str) -> OperationEvent {
    OperationEvent {
        kind: kind.to_string(),
        date: date.to_string(),
        client_id: client_id.to_string(),
        reason: None,
    }
}

/// Prospective committed total after reserving `new_amount` once
/// `released` stops counting: exact or `None` when the total leaves
/// the `u64` representation (SAI-136). `None` is a refusal, never a
/// saturated total that could pass against a cap of `u64::MAX`.
fn prospective_total(committed: u64, released: u64, new_amount: u64) -> Option<u64> {
    committed
        .checked_sub(released)
        .and_then(|remaining| remaining.checked_add(new_amount))
}

impl AuthorizationStore {
    /// Authorizes an exact intention and reserves its amount against
    /// the cap. Repeating the same active intention (also from
    /// another client) returns the existing operation without duplicating;
    /// a different intention of the same job invalidates the previous
    /// reserved one in the same write. If the balance does not
    /// reach, it denies without touching what is already reserved (AC1).
    /// A prospective total that leaves the exact `u64` representation
    /// is likewise refused with `fondos_insuficientes` before any
    /// reservation (SAI-136), never saturated into fitting.
    pub fn authorize(
        &self,
        client_id: &str,
        intention: &IntentionIdentity,
        date: &str,
    ) -> Result<AuthorizationOutcome, AuthorizationError> {
        validate_call(client_id, date)?;
        validate_intention(intention)?;
        if intention.amount.unit != self.cap.unit {
            return Err(AuthorizationError::with_path(
                UNIDADES_MEZCLADAS,
                format!(
                    "The amount declares \"{}\" and the cap \"{}\": units are not mixed",
                    intention.amount.unit, self.cap.unit
                ),
                "intencion.importe.unit".to_string(),
            ));
        }
        let intention = normalized(intention);
        // The whole read-check-commit cycle runs under the per-ledger
        // lock: no other client can commit between the balance check
        // below and the rename (SAI-117).
        let _lock = self.acquire_ledger_lock()?;
        let mut ledger = self.load_ledger()?;
        if !intention.validity.contains(date) {
            deny(&mut ledger, date, client_id, None, "vigencia_expirada");
            self.persist(&ledger)?;
            return Err(AuthorizationError::with_path(
                VALIDITY_EXPIRED,
                format!(
                    "Date {date} falls outside the intention validity {} .. {}",
                    intention.validity.from, intention.validity.to
                ),
                "intencion.vigencia".to_string(),
            ));
        }
        let base_id = operation_id_for(&intention);
        // Idempotent replay: same active intention, same or other client.
        if let Some(existing) = ledger
            .operations
            .iter()
            .find(|op| op.base_id == base_id && op.state.counts_against_cap())
            .or_else(|| {
                ledger
                    .operations
                    .iter()
                    .find(|op| op.base_id == base_id && op.state == OperationState::Confirmed)
            })
            .cloned()
        {
            return Ok(AuthorizationOutcome {
                operation: existing,
                created: false,
                committed: Amount {
                    amount_value: ledger.committed_amount(),
                    unit: self.cap.unit.clone(),
                },
            });
        }
        // Same job, different intention: uncertain blocks and
        // confirmed is not duplicated; only reserved is invalidated.
        let same_job: Vec<String> = ledger
            .operations
            .iter()
            .filter(|op| op.identity.job_id == intention.job_id && op.base_id != base_id)
            .map(|op| op.operation_id.clone())
            .collect();
        if same_job.iter().any(|id| {
            ledger
                .operations
                .iter()
                .find(|op| &op.operation_id == id)
                .is_some_and(|op| op.state == OperationState::SentUncertain)
        }) {
            deny(
                &mut ledger,
                date,
                client_id,
                None,
                "estado_incierto_mismo_trabajo",
            );
            self.persist(&ledger)?;
            return Err(AuthorizationError::new(
                UNCERTAIN_STATE,
                "The same job has an uncertain operation: reconcile it before authorizing a different intention",
            ));
        }
        if same_job.iter().any(|id| {
            ledger
                .operations
                .iter()
                .find(|op| &op.operation_id == id)
                .is_some_and(|op| op.state == OperationState::Confirmed)
        }) {
            deny(
                &mut ledger,
                date,
                client_id,
                None,
                "operacion_ya_confirmada",
            );
            self.persist(&ledger)?;
            return Err(AuthorizationError::new(
                OPERATION_ALREADY_CONFIRMED,
                "The same job already has a confirmed operation: no other reservation is created for it",
            ));
        }
        // Prospective balance: what would be invalidated stops counting,
        // but if it still does not reach, the rejection touches nothing (AC1).
        // Exact arithmetic only (SAI-136): a total that leaves the `u64`
        // representation is refused as insufficient funds before any
        // reservation, never saturated into fitting a cap of `u64::MAX`.
        let released: Option<u64> = same_job
            .iter()
            .filter_map(|id| ledger.operations.iter().find(|op| &op.operation_id == id))
            .filter(|op| op.state == OperationState::Reserved)
            .map(|op| op.reserved_amount.amount_value)
            .try_fold(0u64, |acc, n| acc.checked_add(n));
        let prospective = ledger.checked_committed_amount().and_then(|committed| {
            released.and_then(|released| {
                prospective_total(committed, released, intention.amount.amount_value)
            })
        });
        let Some(prospective) = prospective else {
            deny(&mut ledger, date, client_id, None, "fondos_insuficientes");
            self.persist(&ledger)?;
            return Err(AuthorizationError::new(
                INSUFFICIENT_FUNDS,
                format!(
                    "Reserving \"{}\" against cap \"{}\" leaves the exact u64 representation of the committed total: refusing instead of saturating",
                    intention.amount.text(),
                    self.cap.text()
                ),
            ));
        };
        if prospective > self.cap.amount_value {
            deny(&mut ledger, date, client_id, None, "fondos_insuficientes");
            self.persist(&ledger)?;
            return Err(AuthorizationError::new(
                INSUFFICIENT_FUNDS,
                format!(
                    "Reserving \"{}\" would exceed cap \"{}\" with \"{}\" already committed",
                    intention.amount.text(),
                    self.cap.text(),
                    Amount {
                        amount_value: ledger.committed_amount(),
                        unit: self.cap.unit.clone(),
                    }
                    .text()
                ),
            ));
        }
        // Invalidates the reserved one of the same job, with its entry.
        for id in &same_job {
            let sequence = ledger.next_sequence();
            let old_amount = ledger
                .operations
                .iter()
                .find(|op| &op.operation_id == id && op.state == OperationState::Reserved)
                .map(|op| op.reserved_amount.clone());
            if let Some(old_amount) = old_amount {
                if let Some(old_op) = SimulatedLedger::find_operation(&mut ledger, id) {
                    old_op.state = OperationState::Invalidated;
                    old_op
                        .history
                        .push(event("invalidada_por_nueva_intencion", date, client_id));
                }
                ledger.entries.push(ledger_entry(
                    sequence,
                    EntryKind::Release,
                    id,
                    &old_amount,
                    date,
                    client_id,
                ));
            }
        }
        let generaciones = ledger
            .operations
            .iter()
            .filter(|op| op.base_id == base_id)
            .count();
        let operation_id = if generaciones == 0 {
            base_id.clone()
        } else {
            format!("{base_id}-g{}", generaciones + 1)
        };
        let operation = Operation {
            operation_id: operation_id.clone(),
            base_id,
            reserved_amount: intention.amount.clone(),
            identity: intention,
            state: OperationState::Reserved,
            applied_response: None,
            history: vec![event("autorizada", date, client_id)],
        };
        ledger.entries.push(ledger_entry(
            ledger.next_sequence(),
            EntryKind::Reservation,
            &operation_id,
            &operation.reserved_amount.clone(),
            date,
            client_id,
        ));
        ledger.operations.push(operation.clone());
        let committed = Amount {
            amount_value: ledger.committed_amount(),
            unit: self.cap.unit.clone(),
        };
        self.persist(&ledger)?;
        Ok(AuthorizationOutcome {
            operation,
            created: true,
            committed,
        })
    }

    /// Sends a reserved operation to the fake provider. Without
    /// send permission the double is not called (0 calls) and the
    /// denial is recorded; over an uncertain one it is not
    /// resent; over a confirmed one it is replay without calling (AC2/AC3).
    pub fn send(
        &self,
        client_id: &str,
        operation_id: &str,
        date: &str,
        provider: &mut FakeProvider,
    ) -> Result<SendOutcome, AuthorizationError> {
        validate_call(client_id, date)?;
        let _lock = self.acquire_ledger_lock()?;
        let mut ledger = self.load_ledger()?;
        let Some(current) = ledger
            .operations
            .iter()
            .find(|op| op.operation_id == operation_id)
            .cloned()
        else {
            return Err(AuthorizationError::with_path(
                OPERATION_NOT_FOUND,
                format!("Operation \"{operation_id}\" does not exist in the ledger"),
                "operacion_id".to_string(),
            ));
        };
        if !current.identity.send_permission {
            deny(
                &mut ledger,
                date,
                client_id,
                Some(operation_id.to_string()),
                "sin_permiso_envio",
            );
            self.persist(&ledger)?;
            return Err(AuthorizationError::new(
                PERMISSION_DENIED,
                "The profile has no send permission: nothing is transmitted to the provider",
            ));
        }
        match current.state {
            OperationState::Confirmed => {
                let respuesta = current.applied_response.clone().ok_or_else(|| {
                    AuthorizationError::new(
                        INVALID_STORE,
                        "A confirmed operation with no applied response does not square with the ledger",
                    )
                })?;
                return Ok(SendOutcome::AlreadyConfirmed(respuesta));
            }
            OperationState::SentUncertain => return Ok(SendOutcome::Uncertain(current)),
            OperationState::Reserved => {}
            OperationState::RejectedByProvider
            | OperationState::Cancelled
            | OperationState::Invalidated => {
                return Err(AuthorizationError::new(
                    STATE_NOT_SENDABLE,
                    format!(
                        "Operation is \"{}\" and cannot be sent",
                        current.state.name()
                    ),
                ));
            }
        }
        if !current.identity.validity.contains(date) {
            deny(
                &mut ledger,
                date,
                client_id,
                Some(operation_id.to_string()),
                "vigencia_expirada",
            );
            self.persist(&ledger)?;
            return Err(AuthorizationError::with_path(
                VALIDITY_EXPIRED,
                format!(
                    "Date {date} falls outside the operation validity {} .. {}",
                    current.identity.validity.from, current.identity.validity.to
                ),
                "vigencia".to_string(),
            ));
        }
        let immediate = provider.record_send(
            operation_id,
            &current.identity.job_id,
            &current.reserved_amount,
        );
        let sequence = ledger.next_sequence();
        let op_amount = current.reserved_amount.clone();
        let op = SimulatedLedger::find_operation(&mut ledger, operation_id).ok_or_else(|| {
            AuthorizationError::new(INVALID_STORE, "The operation disappeared when sending")
        })?;
        match immediate {
            ImmediateResponse::Confirmed(respuesta) => {
                op.state = OperationState::Confirmed;
                op.applied_response = Some(respuesta.clone());
                op.history.push(event("confirmada", date, client_id));
                ledger.entries.push(ledger_entry(
                    sequence,
                    EntryKind::Confirmation,
                    operation_id,
                    &op_amount,
                    date,
                    client_id,
                ));
                self.persist(&ledger)?;
                Ok(SendOutcome::Confirmed(respuesta))
            }
            ImmediateResponse::Timeout => {
                op.state = OperationState::SentUncertain;
                op.history.push(event("envio_timeout", date, client_id));
                let copy = op.clone();
                self.persist(&ledger)?;
                Ok(SendOutcome::Uncertain(copy))
            }
            ImmediateResponse::PriorRejection => {
                op.history
                    .push(event("envio_rechazado_previo", date, client_id));
                let copy = op.clone();
                self.persist(&ledger)?;
                Ok(SendOutcome::RejectedBeforeAcceptance(copy))
            }
        }
    }

    /// Reconciles a response (late or duplicated) over an
    /// uncertain operation. The first application rules; repeating the
    /// same response is a declared no-op that does not touch the ledger:
    /// neither double charge nor double release (AC2).
    pub fn reconcile(
        &self,
        client_id: &str,
        operation_id: &str,
        respuesta: &ProviderResponse,
        date: &str,
    ) -> Result<ReconciliationOutcome, AuthorizationError> {
        validate_call(client_id, date)?;
        let _lock = self.acquire_ledger_lock()?;
        let mut ledger = self.load_ledger()?;
        let Some(current) = ledger
            .operations
            .iter()
            .find(|op| op.operation_id == operation_id)
            .cloned()
        else {
            return Err(AuthorizationError::with_path(
                OPERATION_NOT_FOUND,
                format!("Operation \"{operation_id}\" does not exist in the ledger"),
                "operacion_id".to_string(),
            ));
        };
        if respuesta.operation_id != operation_id {
            return Err(AuthorizationError::with_path(
                INVALID_RESPONSE,
                "The response corresponds to another operation: it is not applied",
                "respuesta.operacion_id".to_string(),
            ));
        }
        match current.state {
            OperationState::SentUncertain => {
                let sequence = ledger.next_sequence();
                let op = SimulatedLedger::find_operation(&mut ledger, operation_id).ok_or_else(
                    || {
                        AuthorizationError::new(
                            INVALID_STORE,
                            "The operation disappeared when reconciling",
                        )
                    },
                )?;
                let (new_state, tipo_evento, tipo_asiento) = match respuesta.outcome {
                    ProviderOutcome::Confirmed => (
                        OperationState::Confirmed,
                        "conciliada_confirmada",
                        EntryKind::Confirmation,
                    ),
                    ProviderOutcome::Rejected => (
                        OperationState::RejectedByProvider,
                        "conciliada_rechazada",
                        EntryKind::Release,
                    ),
                };
                op.state = new_state;
                op.applied_response = Some(respuesta.clone());
                op.history.push(event(tipo_evento, date, client_id));
                let op_amount = op.reserved_amount.clone();
                let copy = op.clone();
                ledger.entries.push(ledger_entry(
                    sequence,
                    tipo_asiento,
                    operation_id,
                    &op_amount,
                    date,
                    client_id,
                ));
                self.persist(&ledger)?;
                Ok(ReconciliationOutcome {
                    operation: copy,
                    applied: true,
                    reason: "aplicada",
                })
            }
            OperationState::Confirmed | OperationState::RejectedByProvider => {
                let already_rejected = current.state == OperationState::RejectedByProvider;
                let same_response = current
                    .applied_response
                    .as_ref()
                    .is_some_and(|applied| applied.response_id == respuesta.response_id);
                Ok(ReconciliationOutcome {
                    operation: current,
                    applied: false,
                    reason: if same_response {
                        "respuesta_duplicada"
                    } else if already_rejected {
                        "ya_rechazada"
                    } else {
                        "ya_confirmada"
                    },
                })
            }
            OperationState::Reserved | OperationState::Cancelled | OperationState::Invalidated => {
                Err(AuthorizationError::new(
                    STATE_NOT_SENDABLE,
                    format!(
                        "Operation is \"{}\": with no accepted send there is nothing to reconcile",
                        current.state.name()
                    ),
                ))
            }
        }
    }

    /// Explicitly cancels a reserved operation and releases its
    /// reservation, recorded (who, injected date, reason as
    /// code). Over an uncertain one it is denied (never released by
    /// silence); over a confirmed one it is denied; repeating over
    /// a terminal one is a declared no-op (AC2).
    pub fn cancel(
        &self,
        client_id: &str,
        operation_id: &str,
        date: &str,
        reason: &str,
    ) -> Result<CancellationOutcome, AuthorizationError> {
        validate_call(client_id, date)?;
        if reason.is_empty() || reason.len() > 64 || reason.chars().any(|c| c.is_control()) {
            return Err(AuthorizationError::with_path(
                INVALID_ARGUMENT,
                "The cancellation reason is empty, exceeds 64 characters or contains controls",
                "motivo".to_string(),
            ));
        }
        let _lock = self.acquire_ledger_lock()?;
        let mut ledger = self.load_ledger()?;
        let Some(current) = ledger
            .operations
            .iter()
            .find(|op| op.operation_id == operation_id)
            .cloned()
        else {
            return Err(AuthorizationError::with_path(
                OPERATION_NOT_FOUND,
                format!("Operation \"{operation_id}\" does not exist in the ledger"),
                "operacion_id".to_string(),
            ));
        };
        match current.state {
            OperationState::Reserved => {
                let sequence = ledger.next_sequence();
                let op_amount = current.reserved_amount.clone();
                let op = SimulatedLedger::find_operation(&mut ledger, operation_id).ok_or_else(
                    || {
                        AuthorizationError::new(
                            INVALID_STORE,
                            "The operation disappeared when cancelling",
                        )
                    },
                )?;
                op.state = OperationState::Cancelled;
                let mut cancellation_event = event("cancelada", date, client_id);
                cancellation_event.reason = Some(reason.to_string());
                op.history.push(cancellation_event);
                let copy = op.clone();
                ledger.entries.push(ledger_entry(
                    sequence,
                    EntryKind::Release,
                    operation_id,
                    &op_amount,
                    date,
                    client_id,
                ));
                self.persist(&ledger)?;
                Ok(CancellationOutcome {
                    operation: copy,
                    applied: true,
                })
            }
            OperationState::SentUncertain => {
                deny(
                    &mut ledger,
                    date,
                    client_id,
                    Some(operation_id.to_string()),
                    "cancelacion_sobre_incierta",
                );
                self.persist(&ledger)?;
                Err(AuthorizationError::new(
                    UNCERTAIN_STATE,
                    "The operation is uncertain: cancel it only after reconciling its state",
                ))
            }
            OperationState::Confirmed => {
                deny(
                    &mut ledger,
                    date,
                    client_id,
                    Some(operation_id.to_string()),
                    "cancelacion_sobre_confirmada",
                );
                self.persist(&ledger)?;
                Err(AuthorizationError::new(
                    STATE_NOT_SENDABLE,
                    "A confirmed operation cannot be cancelled or released",
                ))
            }
            OperationState::RejectedByProvider
            | OperationState::Cancelled
            | OperationState::Invalidated => Ok(CancellationOutcome {
                operation: current,
                applied: false,
            }),
        }
    }
}

/// Operation as it appears in the public report: without the
/// account in clear (only its opaque fingerprint) and no free texts.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PublicOperation {
    /// Identifier of the operation.
    #[serde(rename = "operacion_id", alias = "operation_id")]
    pub operation_id: String,
    /// Declared job.
    #[serde(rename = "trabajo_id", alias = "job_id")]
    pub job_id: String,
    /// Declared base revision.
    pub base_revision: String,
    /// Quoted prompt identity (identifier, not text).
    pub prompt_id: String,
    /// Quoted references, in their declared order.
    #[serde(rename = "referencias", alias = "references")]
    pub references: Vec<String>,
    /// Quoted resolution as text (`1920x1080`).
    #[serde(rename = "resolucion", alias = "resolution")]
    pub resolution: String,
    /// Quoted final quality.
    #[serde(rename = "calidad_final", alias = "final_quality")]
    pub final_quality: String,
    /// Authorized materials (identifier, hash and size).
    #[serde(rename = "materiales", alias = "materials")]
    pub materials: Vec<AuthorizedMaterial>,
    /// Reserved amount, with unit.
    #[serde(rename = "importe_reservado", alias = "reserved_amount")]
    pub reserved_amount: Amount,
    /// Current state as stable name (published v1 value).
    #[serde(rename = "estado", alias = "state")]
    pub state: String,
    /// Validity window.
    #[serde(rename = "vigencia", alias = "validity")]
    pub validity: Validity,
    /// Whether the profile had send permission.
    #[serde(rename = "permiso_envio", alias = "send_permission")]
    pub send_permission: bool,
    /// Opaque fingerprint of the destination account (never the value).
    #[serde(rename = "cuenta_destino_ref", alias = "destination_account_ref")]
    pub destination_account_ref: String,
}

/// Denial as it appears in the public report (codes only).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PublicDenial {
    /// Injected date of the attempt.
    #[serde(rename = "fecha", alias = "date")]
    pub date: String,
    /// Declared client.
    #[serde(rename = "cliente_id", alias = "client_id")]
    pub client_id: String,
    /// Affected operation, if there was one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[serde(rename = "operacion_id", alias = "operation_id")]
    pub operation_id: Option<String>,
    /// Stable reason code.
    #[serde(rename = "motivo", alias = "reason")]
    pub reason: String,
}

/// Public report of the store: which fields are public (everything
/// above) and which opaque (the account, only its fingerprint; free
/// cancellation texts do not appear). No secrets.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PublicReport {
    /// Schema of the report.
    pub schema: String,
    /// Declared cap.
    #[serde(rename = "tope", alias = "cap")]
    pub cap: Amount,
    /// Committed now.
    #[serde(rename = "comprometido", alias = "committed")]
    pub committed: Amount,
    /// Cap minus committed.
    #[serde(rename = "disponible", alias = "available")]
    pub available: Amount,
    /// Masked public operations.
    #[serde(rename = "operaciones", alias = "operations")]
    pub operations: Vec<PublicOperation>,
    /// Public denials.
    #[serde(rename = "denegaciones", alias = "denials")]
    pub denials: Vec<PublicDenial>,
}

impl AuthorizationStore {
    /// Public report without secrets: the destination account appears
    /// only as an `opaque:<8 hex>` fingerprint and free cancellation
    /// reasons are not included (see header).
    pub fn public_report(&self) -> Result<PublicReport, AuthorizationError> {
        let _lock = self.acquire_ledger_lock()?;
        let ledger = self.load_ledger()?;
        let committed = ledger.committed_amount();
        Ok(PublicReport {
            schema: REPORT_SCHEMA.to_string(),
            available: Amount {
                amount_value: self.cap.amount_value.saturating_sub(committed),
                unit: self.cap.unit.clone(),
            },
            cap: self.cap.clone(),
            committed: Amount {
                amount_value: committed,
                unit: self.cap.unit.clone(),
            },
            operations: ledger
                .operations
                .iter()
                .map(|op| PublicOperation {
                    operation_id: op.operation_id.clone(),
                    job_id: op.identity.job_id.clone(),
                    base_revision: op.identity.base_revision.clone(),
                    prompt_id: op.identity.quoted_identity.prompt_id.clone(),
                    references: op.identity.quoted_identity.references.clone(),
                    resolution: op.identity.quoted_identity.resolution.text(),
                    final_quality: op.identity.quoted_identity.final_quality.clone(),
                    materials: op.identity.materials.clone(),
                    reserved_amount: op.reserved_amount.clone(),
                    state: op.state.name().to_string(),
                    validity: op.identity.validity.clone(),
                    send_permission: op.identity.send_permission,
                    destination_account_ref: opaque_fingerprint(
                        &op.identity.destination_account_id,
                    ),
                })
                .collect(),
            denials: ledger
                .denials
                .iter()
                .map(|d| PublicDenial {
                    date: d.date.clone(),
                    client_id: d.client_id.clone(),
                    operation_id: d.operation_id.clone(),
                    reason: d.reason.clone(),
                })
                .collect(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::budget::{QuotedIdentity, QuotedResolution};
    use std::path::PathBuf;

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

    fn amount(value: u64) -> Amount {
        Amount {
            amount_value: value,
            unit: "creditos".to_string(),
        }
    }

    fn intention(job_id: &str, value: u64, from: &str, to: &str) -> IntentionIdentity {
        IntentionIdentity {
            job_id: job_id.to_string(),
            base_revision: "rev-0001".to_string(),
            quoted_identity: QuotedIdentity {
                resolution: QuotedResolution {
                    width: 1920,
                    height: 1080,
                },
                prompt_id: format!("prompt-{job_id}"),
                references: vec!["ref-a".to_string(), "ref-b".to_string()],
                final_quality: "1080p".to_string(),
            },
            materials: vec![AuthorizedMaterial {
                identifier: "material-1".to_string(),
                blake3_hex: blake3::hash(job_id.as_bytes()).to_hex().to_string(),
                size_bytes: 128,
            }],
            amount: amount(value),
            destination_account_id: "cuenta-destino-a".to_string(),
            validity: Validity {
                from: from.to_string(),
                to: to.to_string(),
            },
            send_permission: true,
        }
    }

    fn directory(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("sai126-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    fn open(dir: &std::path::Path) -> AuthorizationStore {
        AuthorizationStore::open(dir.to_path_buf(), amount(20)).unwrap()
    }

    /// SAI-126: an impossible injected date is malformed input, not a
    /// domain denial — and it never creates a reservation or a denial.
    #[test]
    fn impossible_injected_dates_never_create_a_reservation() {
        let intention = intention("trabajo-x", 12, "2026-01-01", "2026-12-31");
        for (i, bad) in IMPOSSIBLE.iter().enumerate() {
            let dir = directory(&format!("bad-date-{i}"));
            let store = open(&dir);
            let error = store.authorize("cliente-a", &intention, bad).unwrap_err();
            assert_eq!(error.code, INVALID_ARGUMENT, "{bad}: {error}");
            assert_eq!(error.path.as_deref(), Some("fecha"), "{bad}");
            let ledger = store.current_state().unwrap();
            assert!(ledger.operations.is_empty(), "{bad}");
            assert!(ledger.denials.is_empty(), "{bad}");
            assert_eq!(ledger.committed_amount(), 0, "{bad}");
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    /// SAI-126: both validity endpoints follow the shared rule and
    /// keep their `invalid_intencion` code and path.
    #[test]
    fn impossible_validity_endpoints_are_rejected() {
        for (i, bad) in IMPOSSIBLE.iter().enumerate() {
            let dir = directory(&format!("bad-validity-{i}"));
            let store = open(&dir);

            let from_bad = intention("trabajo-x", 12, bad, "2026-12-31");
            let error = store
                .authorize("cliente-a", &from_bad, "2026-12-20")
                .unwrap_err();
            assert_eq!(error.code, INVALID_INTENTION, "desde {bad}: {error}");
            assert_eq!(
                error.path.as_deref(),
                Some("intencion.vigencia.desde"),
                "desde {bad}"
            );

            let to_bad = intention("trabajo-x", 12, "2026-01-01", bad);
            let error = store
                .authorize("cliente-a", &to_bad, "2026-12-20")
                .unwrap_err();
            assert_eq!(error.code, INVALID_INTENTION, "hasta {bad}: {error}");
            assert_eq!(
                error.path.as_deref(),
                Some("intencion.vigencia.hasta"),
                "hasta {bad}"
            );
            assert!(
                store.current_state().unwrap().operations.is_empty(),
                "{bad}"
            );
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    /// SAI-126: a real leap day and both inclusive validity endpoints
    /// reserve; a real date past the window is the documented
    /// `vigencia_expirada` denial, not malformed input.
    #[test]
    fn leap_day_and_inclusive_boundaries_reserve() {
        let dir = directory("boundaries");
        let store = open(&dir);
        let intention_x = intention("trabajo-x", 12, "2024-02-29", "2026-12-31");
        let first = store
            .authorize("cliente-a", &intention_x, "2024-02-29")
            .unwrap();
        assert!(first.created);

        let intention_y = intention("trabajo-y", 4, "2024-02-29", "2026-12-31");
        let last = store
            .authorize("cliente-b", &intention_y, "2026-12-31")
            .unwrap();
        assert!(last.created);

        let intention_z = intention("trabajo-z", 1, "2024-02-29", "2026-12-31");
        let error = store
            .authorize("cliente-a", &intention_z, "2027-01-01")
            .unwrap_err();
        assert_eq!(error.code, VALIDITY_EXPIRED, "{error}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// AC3: a valid date with insufficient balance stays the
    /// documented domain denial `fondos_insuficientes`, distinct
    /// from malformed-date `invalid_argument`.
    #[test]
    fn insufficient_funds_stays_a_domain_denial_on_a_valid_date() {
        let dir = directory("funds");
        let store = open(&dir);
        let first = intention("trabajo-x", 12, "2026-01-01", "2026-12-31");
        store.authorize("cliente-a", &first, "2026-12-20").unwrap();
        let second = intention("trabajo-y", 12, "2026-01-01", "2026-12-31");
        let error = store
            .authorize("cliente-b", &second, "2026-12-20")
            .unwrap_err();
        assert_eq!(error.code, INSUFFICIENT_FUNDS, "{error}");
        assert_eq!(store.current_state().unwrap().operations.len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// AC3: a legacy ledger holding an impossible date (recorded
    /// before SAI-126, e.g. `2026-02-31`) is refused explicitly on
    /// load and the file is left byte-for-byte untouched.
    #[test]
    fn legacy_ledger_with_impossible_date_is_refused_without_rewrite() {
        let dir = directory("legacy");
        let store = open(&dir);
        let intention = intention("trabajo-x", 12, "2026-01-01", "2026-12-31");
        store
            .authorize("cliente-a", &intention, "2026-12-20")
            .unwrap();
        let path = store.ledger_path();
        let stored = std::fs::read_to_string(&path).unwrap();
        let legacy = stored.replace("2026-12-20", "2026-02-31");
        assert_ne!(legacy, stored, "the fixture must carry the injected date");
        std::fs::write(&path, &legacy).unwrap();

        let error = AuthorizationStore::open(dir.clone(), amount(20)).unwrap_err();
        assert_eq!(error.code, INVALID_STORE, "{error}");
        let error = store.current_state().unwrap_err();
        assert_eq!(error.code, INVALID_STORE, "{error}");
        assert_eq!(std::fs::read(&path).unwrap(), legacy.as_bytes());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// SAI-136 (pure): prospective totals are exact or refused.
    /// `MAX + 1` is `None`, never saturated into fitting a `MAX` cap;
    /// an exact fit at `MAX` and a fit after releasing the same job
    /// stay representable.
    #[test]
    fn prospective_total_is_exact_or_unrepresentable() {
        assert_eq!(prospective_total(u64::MAX, 0, 1), None);
        assert_eq!(prospective_total(u64::MAX - 1, 0, 1), Some(u64::MAX));
        assert_eq!(prospective_total(u64::MAX, u64::MAX, 1), Some(1));
        assert_eq!(prospective_total(u64::MAX, 0, 0), Some(u64::MAX));
        assert_eq!(prospective_total(12, 0, 12), Some(24));
        assert_eq!(prospective_total(20, 12, 12), Some(20));
        assert_eq!(prospective_total(0, 1, 1), None);
    }

    fn ledger_with(entries: &[(u64, OperationState)]) -> SimulatedLedger {
        let operations = entries
            .iter()
            .enumerate()
            .map(|(i, (value, state))| {
                let job_id = format!("job-{i}");
                Operation {
                    operation_id: format!("op-test-{i}"),
                    base_id: format!("op-test-{i}"),
                    identity: intention(&job_id, *value, "2026-01-01", "2026-12-31"),
                    reserved_amount: amount(*value),
                    state: *state,
                    applied_response: None,
                    history: Vec::new(),
                }
            })
            .collect();
        SimulatedLedger {
            schema: LEDGER_SCHEMA.to_string(),
            cap: amount(u64::MAX),
            operations,
            denials: Vec::new(),
            entries: Vec::new(),
        }
    }

    /// SAI-136 (pure): the committed sum over multiple entries is
    /// exact up to `u64::MAX` and `None` past it; terminal states
    /// never count.
    #[test]
    fn checked_committed_amount_overflows_across_entries() {
        use OperationState::{Cancelled, Reserved};
        assert_eq!(ledger_with(&[]).checked_committed_amount(), Some(0));
        assert_eq!(
            ledger_with(&[(u64::MAX - 5, Reserved), (5, Reserved)]).checked_committed_amount(),
            Some(u64::MAX)
        );
        assert_eq!(
            ledger_with(&[(u64::MAX - 5, Reserved), (10, Reserved)]).checked_committed_amount(),
            None
        );
        assert_eq!(
            ledger_with(&[(u64::MAX, Reserved), (1, Reserved)]).checked_committed_amount(),
            None
        );
        assert_eq!(
            ledger_with(&[(u64::MAX, Reserved), (u64::MAX, Cancelled)]).checked_committed_amount(),
            Some(u64::MAX)
        );
    }

    /// SAI-136 (persisted): a `MAX` cap with `MAX` already committed
    /// refuses one more unit after reload — no new reservation, no
    /// provider call, committed balance unchanged; only the specified
    /// `fondos_insuficientes` denial is recorded.
    #[test]
    fn max_committed_at_max_cap_refuses_one_more_after_reload() {
        let dir = directory("max-cap");
        let store = AuthorizationStore::open(dir.clone(), amount(u64::MAX)).unwrap();
        let first = intention("trabajo-a", u64::MAX, "2026-01-01", "2026-12-31");
        let outcome = store.authorize("cliente-a", &first, "2026-12-20").unwrap();
        assert!(outcome.created);
        assert_eq!(outcome.committed.amount_value, u64::MAX);

        let reopened = AuthorizationStore::open(dir.clone(), amount(u64::MAX)).unwrap();
        let provider = FakeProvider::new();
        let extra = intention("trabajo-b", 1, "2026-01-01", "2026-12-31");
        let error = reopened
            .authorize("cliente-b", &extra, "2026-12-20")
            .unwrap_err();
        assert_eq!(error.code, INSUFFICIENT_FUNDS, "{error}");
        assert_eq!(provider.calls(), 0);
        assert!(provider.sends().is_empty());

        let ledger = reopened.current_state().unwrap();
        assert_eq!(ledger.operations.len(), 1);
        assert_eq!(ledger.operations[0].state, OperationState::Reserved);
        assert_eq!(ledger.committed_amount(), u64::MAX);
        assert_eq!(ledger.entries.len(), 1, "only the first reservation");
        assert_eq!(ledger.denials.len(), 1);
        assert_eq!(ledger.denials[0].reason, "fondos_insuficientes");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// SAI-136 (persisted): an exact fit at `MAX` across entries
    /// reserves, one more unit is refused, and replacing the same
    /// job fits again because its reserved amount is released in
    /// the same write.
    #[test]
    fn exact_fit_at_max_and_release_fit_reserve() {
        let dir = directory("max-fit");
        let store = AuthorizationStore::open(dir.clone(), amount(u64::MAX)).unwrap();
        let bigger = intention("trabajo-a", u64::MAX - 1, "2026-01-01", "2026-12-31");
        store.authorize("cliente-a", &bigger, "2026-12-20").unwrap();
        let unit = intention("trabajo-b", 1, "2026-01-01", "2026-12-31");
        let fit = store.authorize("cliente-b", &unit, "2026-12-20").unwrap();
        assert!(fit.created);
        assert_eq!(fit.committed.amount_value, u64::MAX);

        let one_more = intention("trabajo-c", 1, "2026-01-01", "2026-12-31");
        let error = store
            .authorize("cliente-c", &one_more, "2026-12-20")
            .unwrap_err();
        assert_eq!(error.code, INSUFFICIENT_FUNDS, "{error}");

        let replacement = intention("trabajo-a", 5, "2026-01-01", "2026-12-31");
        let replaced = store
            .authorize("cliente-a", &replacement, "2026-12-20")
            .unwrap();
        assert!(replaced.created);
        assert_eq!(replaced.committed.amount_value, 6);
        let ledger = store.current_state().unwrap();
        assert_eq!(ledger.checked_committed_amount(), Some(6));
        assert!(
            ledger
                .operations
                .iter()
                .any(|op| op.identity.job_id == "trabajo-a"
                    && op.state == OperationState::Invalidated)
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// SAI-137: with another holder on the lock file (a second open
    /// description contends exactly like a second process), an
    /// injected short deadline expires as `bloqueo_agotado` without
    /// touching the ledger; after release a later attempt succeeds
    /// and sequential reservations behave as before.
    #[cfg(any(unix, windows))]
    #[test]
    fn lock_contention_times_out_bounded_then_succeeds_after_release() {
        let dir = directory("lock-contention");
        let store = open(&dir);
        let ledger_path = store.ledger_path();
        let before = std::fs::read(&ledger_path).unwrap();

        let holder = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(store.lock_path())
            .unwrap();
        assert!(matches!(try_lock_file(&holder), LockAttempt::Acquired));

        let started = Instant::now();
        let refused = store.acquire_ledger_lock_within(Duration::from_millis(250));
        let elapsed = started.elapsed();
        match refused {
            Ok(_) => panic!("a held lock must refuse, never proceed unlocked"),
            Err(error) => assert_eq!(error.code, LOCK_TIMEOUT, "{error}"),
        }
        assert!(elapsed >= Duration::from_millis(200), "elapsed {elapsed:?}");
        assert!(elapsed < Duration::from_secs(5), "elapsed {elapsed:?}");
        assert_eq!(std::fs::read(&ledger_path).unwrap(), before);

        unlock_file(&holder);
        drop(holder);
        let acquired = store
            .acquire_ledger_lock_within(Duration::from_secs(2))
            .unwrap();
        drop(acquired);
        let intention = intention("trabajo-x", 12, "2026-01-01", "2026-12-31");
        let outcome = store
            .authorize("cliente-a", &intention, "2026-12-20")
            .unwrap();
        assert!(outcome.created);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// SAI-137: ledger replacement (temporary file + rename in
    /// `persist`) never replaces the lock file, so the lock identity
    /// — and with it mutual exclusion between clients — stays one
    /// per store.
    #[test]
    fn lock_file_identity_survives_ledger_replacement() {
        let dir = directory("lock-identity");
        let store = open(&dir);
        let lock_path = store.lock_path();
        #[cfg(unix)]
        let inode_before = {
            use std::os::unix::fs::MetadataExt;
            std::fs::metadata(&lock_path).unwrap().ino()
        };
        let intention = intention("trabajo-x", 12, "2026-01-01", "2026-12-31");
        store
            .authorize("cliente-a", &intention, "2026-12-20")
            .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            assert_eq!(inode_before, std::fs::metadata(&lock_path).unwrap().ino());
        }
        assert!(lock_path.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
