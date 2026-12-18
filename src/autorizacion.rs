//! Simulador local persistente de autorización, reserva,
//! conciliación y cancelación de trabajos (SAI-033).
//!
//! **Sin envío real.** No hay red, cuentas ni cargos: el «proveedor»
//! es un doble en proceso ([`ProveedorFalso`]) con respuestas
//! programables (éxito, timeout tras aceptar, rechazo previo),
//! y el dinero es un entero con unidad (`creditos` en los tests)
//! contra un tope declarado en el estado. Nada aquí afirma cómo
//! se comportaría un proveedor real ante una respuesta incierta.
//!
//! **Seams.** La identidad cotizada y el importe se reutilizan de
//! `presupuesto` (SAI-032) tal cual — sin duplicar el comparador —
//! porque la autorización queda ligada a esa identidad cotizada:
//! cambiar resolución, prompt, referencias o calidad cambia la
//! intención y exige autorización nueva, igual que invalida la
//! oferta. `base_revision` espeja como dato el campo público
//! `Plan::base_revision` de `planner` (SAI-008): este incremento
//! no cablea módulos del binario entre sí (mismo criterio que
//! presupuesto con `peticion`), así que quien tenga un plan vuelca
//! su revisión como cadena declarada. `planner.rs` no se modifica
//! y su revisión no rota. El cableado CLI (SAI-033, al integrar
//! SAI-035) declara este módulo en el binario (`src/main.rs`)
//! junto a `presupuesto`, retira la biblioteca provisional
//! `src/lib.rs` del incremento del simulador y mueve sus tests
//! a un módulo in-crate del binario, como hizo SAI-032.
//!
//! **Persistencia.** El estado vive en un único fichero JSON
//! (`autorizacion.json`) dentro del directorio que declara el
//! llamante; nada se escribe fuera. Cada operación vuelve a leer
//! el fichero, aplica la transición y lo reescribe por temporal
//! en el mismo directorio + renombrado, así que dos instancias
//! (dos clientes) sobre el mismo directorio se comportan como
//! operaciones seriadas sin perder actualizaciones entrelazadas
//! en un mismo proceso. El llamante reabre el almacén tras un
//! «reinicio» creando otra instancia sobre el mismo directorio.
//!
//! **Identidad de la intención y derivación.** La intención es
//! exactamente: trabajo, `base_revision`, identidad cotizada
//! (resolución, `prompt_id`, referencias en orden, calidad),
//! materiales autorizados por su hash Blake3 (normalizados por
//! identificador), importe con unidad, cuenta de destino como
//! identificador opaco y ventana de vigencia. El `operacion_id`
//! base es `op-` + 32 hex del Blake3 del JSON canónico de esa
//! intención (sin reloj, sin cliente, sin permiso de envío): la
//! misma intención byte a byte deriva el mismo id. Repetir la
//! intención activa devuelve la operación existente sin crear
//! otra (idempotencia tipo `accept` de SAI-008); cualquier cambio
//! en un campo deriva un id distinto. Si la generación anterior
//! de la *misma* intención quedó terminal (cancelada/invalidada/
//! rechazada), reautorizar crea la generación `base-g2`, `g3`…
//! (el id base es determinista; la generación cuenta operaciones
//! previas con la misma base en el libro).
//!
//! **Máquina de estados declarada.**
//!
//! - `Reservada` —envío con éxito del doble→ `Confirmada` (terminal).
//! - `Reservada` —timeout tras aceptar→ `EnviadaIncierta`.
//! - `Reservada` —rechazo antes de aceptar→ sigue `Reservada`
//!   (reintentable; el doble no aceptó nada).
//! - `EnviadaIncierta` —conciliar confirmado→ `Confirmada`;
//!   —conciliar rechazado→ `RechazadaProveedor` (terminal, libera).
//! - `Reservada` —cancelar explícito→ `Cancelada` (terminal, libera).
//! - `Reservada` —nueva intención del mismo trabajo→ `Invalidada`
//!   (terminal, libera), en la misma escritura que reserva la nueva.
//! - `EnviadaIncierta` jamás se reenvía, se cancela ni se invalida:
//!   sigue contando contra el tope hasta conciliar (AC2).
//! - `Confirmada` jamás se cancela ni se libera; reenviarla o
//!   reconciliar su misma respuesta es un no-op declarado.
//!
//! **Invariante.** La suma de lo comprometido (reservada +
//! incierta + confirmada) nunca supera el tope: la reserva se
//! comprueba contra el libro recién releído en cada operación,
//! y un rechazo por saldo no invalida ni toca lo ya reservado.
//! La cancelación exige operación explícita registrada (quién,
//! fecha inyectada, motivo como código); el silencio nunca libera.
//!
//! **Secretos.** La cuenta de destino es un identificador opaco
//! (nunca una credencial): se guarda en el libro local porque
//! forma parte de la identidad, pero los informes públicos la
//! sustituyen por una huella `opaca:<8 hex>` y omiten los textos
//! libres (motivos de cancelación) y las credenciales, que este
//! simulador ni pide ni acepta. Toda fecha la inyecta el llamante
//! (`AAAA-MM-DD`, comparación lexicográfica): la lógica nunca
//! lee el reloj.
use crate::presupuesto::{IdentidadCotizada, Importe};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::error::Error;
use std::fmt;
use std::path::PathBuf;

/// Identificador del esquema del libro de autorizaciones.
pub const SCHEMA_LIBRO: &str = "saiakera.autorizacion-libro.v1";
/// Identificador del esquema del informe público.
pub const SCHEMA_INFORME: &str = "saiakera.autorizacion-informe.v1";
/// Nombre del fichero de estado dentro del directorio declarado.
pub const FICHERO_ESTADO: &str = "autorizacion.json";

/// Los argumentos no son utilizables.
pub const INVALID_ARGUMENT: &str = "invalid_argument";
/// La intención de trabajo no cumple el contrato.
pub const INVALID_INTENCION: &str = "invalid_intencion";
/// La operación pedida no existe en el libro.
pub const OPERACION_NO_ENCONTRADA: &str = "operacion_no_encontrada";
/// El saldo autorizado no cubre la nueva reserva.
pub const FONDOS_INSUFICIENTES: &str = "fondos_insuficientes";
/// El perfil no tiene permiso de envío: no se transmite nada.
pub const PERMISO_DENEGADO: &str = "permiso_denegado";
/// La fecha inyectada cae fuera de la vigencia declarada.
pub const VIGENCIA_EXPIRADA: &str = "vigencia_expirada";
/// Hay una operación misma-trabajo ya confirmada: no se duplica.
pub const OPERACION_YA_CONFIRMADA: &str = "operacion_ya_confirmada";
/// La operación está en un estado que no admite la transición.
pub const ESTADO_NO_ENVIABLE: &str = "estado_no_enviable";
/// El estado es incierto: ni reenviar ni liberar por silencio.
pub const ESTADO_INCIERTO: &str = "estado_incierto";
/// La respuesta del proveedor no corresponde a la operación.
pub const RESPUESTA_INVALIDA: &str = "respuesta_invalida";
/// Dos importes declaran unidades distintas.
pub const UNIDADES_MEZCLADAS: &str = "unidades_mezcladas";
/// El libro persistido no se puede leer o el tope declarado difiere.
pub const ALMACEN_INVALIDO: &str = "almacen_invalido";

/// Error de autorización con código estable y ruta del dato.
#[derive(Debug, Clone)]
pub struct AutorizacionError {
    /// Código estable, legible sin interpretar texto humano.
    pub code: &'static str,
    /// Explicación para la persona que lee el error.
    pub message: String,
    /// Ruta del dato que falla, como `intencion.importe`.
    pub path: Option<String>,
}
impl AutorizacionError {
    fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            path: None,
        }
    }
    fn con_ruta(code: &'static str, message: impl Into<String>, path: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            path: Some(path.into()),
        }
    }
}
impl fmt::Display for AutorizacionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.path {
            Some(p) => write!(f, "{}: {} ({})", self.code, self.message, p),
            None => write!(f, "{}: {}", self.code, self.message),
        }
    }
}
impl Error for AutorizacionError {}

/// Fecha ISO `AAAA-MM-DD` válida; su comparación lexicográfica es
/// cronológica (misma convención que `peticion`/`presupuesto`).
fn fecha_valida(fecha: &str) -> bool {
    let b = fecha.as_bytes();
    if b.len() != 10 || b[4] != b'-' || b[7] != b'-' {
        return false;
    }
    if !b
        .iter()
        .enumerate()
        .all(|(i, c)| i == 4 || i == 7 || c.is_ascii_digit())
    {
        return false;
    }
    let mes: u32 = fecha[5..7].parse().unwrap_or(0);
    let dia: u32 = fecha[8..10].parse().unwrap_or(0);
    (1..=12).contains(&mes) && (1..=31).contains(&dia)
}

fn identificador_valido(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.chars().all(|c| !c.is_whitespace() && !c.is_control())
}

fn unidad_valida(unidad: &str) -> bool {
    !unidad.is_empty()
        && unidad.len() <= 32
        && unidad
            .chars()
            .all(|c| !c.is_whitespace() && !c.is_control())
}

fn hash_valido(hash: &str) -> bool {
    hash.len() == 64
        && hash
            .chars()
            .all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c))
}

/// Huella opaca para informes: 8 hex del Blake3 del valor. El
/// informe nunca contiene el valor completo (la cuenta viaja así).
fn huella_opaca(valor: &str) -> String {
    format!(
        "opaca:{}",
        &blake3::hash(valor.as_bytes()).to_hex().as_str()[..8]
    )
}

/// Ventana de vigencia declarada, ambos extremos inclusive.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Vigencia {
    /// Primer día de vigencia (`AAAA-MM-DD`).
    pub desde: String,
    /// Último día de vigencia (`AAAA-MM-DD`).
    pub hasta: String,
}
impl Vigencia {
    /// Si la fecha inyectada cae dentro de la ventana.
    pub fn contiene(&self, fecha: &str) -> bool {
        self.desde.as_str() <= fecha && fecha <= self.hasta.as_str()
    }
}

/// Un material autorizado: identificador declarado, su hash Blake3
/// en hex minúsculas y su tamaño en bytes. Los bytes en sí nunca
/// suben a ningún sitio; lo autorizado es exactamente este hash.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MaterialAutorizado {
    /// Identificador declarado del material.
    pub identificador: String,
    /// Hash Blake3 del material autorizado (64 hex minúsculas).
    pub blake3_hex: String,
    /// Tamaño del material en bytes.
    pub tamano_bytes: u64,
}

/// La intención exacta de trabajo a la que queda ligada una
/// autorización. Cualquier cambio en cualquier campo (revisión,
/// identidad cotizada, hashes de material, importe, cuenta de
/// destino o vigencia) deriva otra intención y exige autorización
/// nueva: la anterior no se reutiliza ni se actualiza en silencio.
/// `permiso_envio` es del perfil, no de la identidad: no entra en
/// la derivación del `operacion_id`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct IdentidadIntencion {
    /// Identificador del trabajo (un trabajo, una reserva activa).
    pub trabajo_id: String,
    /// Revisión base declarada (como dato: `Plan::base_revision`
    /// de `planner`, volcada por quien tenga el plan).
    pub base_revision: String,
    /// Identidad cotizada de `presupuesto` (SAI-032), reutilizada.
    pub identidad_cotizada: IdentidadCotizada,
    /// Materiales autorizados; se normalizan por identificador
    /// antes de derivar el id y de guardarse.
    pub materiales: Vec<MaterialAutorizado>,
    /// Coste exacto con unidad declarada: lo que se reserva.
    pub importe: Importe,
    /// Cuenta de destino como identificador opaco declarado.
    /// Nunca una credencial; en informes viaja solo su huella.
    pub cuenta_destino_id: String,
    /// Ventana de vigencia de esta intención.
    pub vigencia: Vigencia,
    /// Permiso de envío del perfil que autoriza. Sin permiso se
    /// puede reservar, pero el envío se deniega sin transmitir.
    pub permiso_envio: bool,
}

/// La intención con los materiales normalizados por identificador:
/// la forma que se deriva y se persiste, para que el orden de
/// declaración del llamante no cree intenciones distintas.
fn normalizada(intencion: &IdentidadIntencion) -> IdentidadIntencion {
    let mut copia = intencion.clone();
    copia
        .materiales
        .sort_by(|a, b| a.identificador.cmp(&b.identificador));
    copia
}

fn validar_intencion(intencion: &IdentidadIntencion) -> Result<(), AutorizacionError> {
    let ruta = "intencion";
    if !identificador_valido(&intencion.trabajo_id) {
        return Err(AutorizacionError::con_ruta(
            INVALID_INTENCION,
            "El identificador del trabajo está vacío o contiene espacios",
            format!("{ruta}.trabajo_id"),
        ));
    }
    if intencion.base_revision.is_empty()
        || intencion.base_revision.len() > 128
        || intencion
            .base_revision
            .chars()
            .any(|c| c.is_whitespace() || c.is_control())
    {
        return Err(AutorizacionError::con_ruta(
            INVALID_INTENCION,
            "La revisión base está vacía, supera 128 caracteres o contiene espacios",
            format!("{ruta}.base_revision"),
        ));
    }
    let id = &intencion.identidad_cotizada;
    if id.resolucion.ancho == 0 || id.resolucion.alto == 0 {
        return Err(AutorizacionError::con_ruta(
            INVALID_INTENCION,
            "La resolución cotizada no puede tener píxeles a cero",
            format!("{ruta}.identidad_cotizada.resolucion"),
        ));
    }
    if !identificador_valido(&id.prompt_id) {
        return Err(AutorizacionError::con_ruta(
            INVALID_INTENCION,
            "La identidad del prompt está vacía o contiene espacios",
            format!("{ruta}.identidad_cotizada.prompt_id"),
        ));
    }
    let mut vistas: Vec<&str> = Vec::new();
    for (i, referencia) in id.referencias.iter().enumerate() {
        if !identificador_valido(referencia) {
            return Err(AutorizacionError::con_ruta(
                INVALID_INTENCION,
                "El identificador de una referencia está vacío o contiene espacios",
                format!("{ruta}.identidad_cotizada.referencias[{i}]"),
            ));
        }
        if vistas.contains(&referencia.as_str()) {
            return Err(AutorizacionError::con_ruta(
                INVALID_INTENCION,
                format!("La referencia «{referencia}» está declarada dos veces"),
                format!("{ruta}.identidad_cotizada.referencias[{i}]"),
            ));
        }
        vistas.push(referencia);
    }
    if !identificador_valido(&id.calidad_final) {
        return Err(AutorizacionError::con_ruta(
            INVALID_INTENCION,
            "La calidad final cotizada está vacía o contiene espacios",
            format!("{ruta}.identidad_cotizada.calidad_final"),
        ));
    }
    if intencion.materiales.is_empty() {
        return Err(AutorizacionError::con_ruta(
            INVALID_INTENCION,
            "La intención no autoriza ningún material: declara al menos uno",
            format!("{ruta}.materiales"),
        ));
    }
    let mut ids: Vec<&str> = Vec::new();
    for (i, material) in intencion.materiales.iter().enumerate() {
        if !identificador_valido(&material.identificador) {
            return Err(AutorizacionError::con_ruta(
                INVALID_INTENCION,
                "El identificador de un material está vacío o contiene espacios",
                format!("{ruta}.materiales[{i}].identificador"),
            ));
        }
        if ids.contains(&material.identificador.as_str()) {
            return Err(AutorizacionError::con_ruta(
                INVALID_INTENCION,
                format!(
                    "El material «{}» está declarado dos veces",
                    material.identificador
                ),
                format!("{ruta}.materiales[{i}].identificador"),
            ));
        }
        ids.push(&material.identificador);
        if !hash_valido(&material.blake3_hex) {
            return Err(AutorizacionError::con_ruta(
                INVALID_INTENCION,
                "El hash de un material no son 64 hex minúsculas de Blake3",
                format!("{ruta}.materiales[{i}].blake3_hex"),
            ));
        }
    }
    if intencion.importe.cantidad == 0 || !unidad_valida(&intencion.importe.unidad) {
        return Err(AutorizacionError::con_ruta(
            INVALID_INTENCION,
            "El importe es cero o su unidad está vacía o contiene espacios",
            format!("{ruta}.importe"),
        ));
    }
    if !identificador_valido(&intencion.cuenta_destino_id) {
        return Err(AutorizacionError::con_ruta(
            INVALID_INTENCION,
            "El identificador opaco de la cuenta de destino está vacío o contiene espacios",
            format!("{ruta}.cuenta_destino_id"),
        ));
    }
    for (campo, valor) in [
        ("desde", &intencion.vigencia.desde),
        ("hasta", &intencion.vigencia.hasta),
    ] {
        if !fecha_valida(valor) {
            return Err(AutorizacionError::con_ruta(
                INVALID_INTENCION,
                format!("La fecha de vigencia {campo} «{valor}» no tiene la forma AAAA-MM-DD"),
                format!("{ruta}.vigencia.{campo}"),
            ));
        }
    }
    if intencion.vigencia.desde > intencion.vigencia.hasta {
        return Err(AutorizacionError::new(
            INVALID_INTENCION,
            format!(
                "La ventana de vigencia está invertida: {} .. {}",
                intencion.vigencia.desde, intencion.vigencia.hasta
            ),
        ));
    }
    Ok(())
}

/// Id base determinista de una intención: `op-` + 32 hex del
/// Blake3 de su JSON canónico (materiales normalizados). Sin
/// reloj, sin cliente y sin permiso: la misma intención byte a
/// byte deriva siempre el mismo id, también tras un reinicio.
pub fn operacion_id_para(intencion: &IdentidadIntencion) -> String {
    let canonica = {
        let mut copia = normalizada(intencion);
        // El permiso es del perfil, no de la identidad cotizada:
        // dos perfiles con distinta bandera autorizan lo mismo.
        copia.permiso_envio = true;
        copia
    };
    let bytes = serde_json::to_vec(&canonica).expect("la intención siempre serializa");
    format!("op-{}", &blake3::hash(&bytes).to_hex().as_str()[..32])
}

/// Estado de una operación en la máquina declarada en la cabecera.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum EstadoOperacion {
    /// Reservada contra el tope, aún no enviada (o reintentable).
    Reservada,
    /// Enviada y aceptada por el doble, sin respuesta recibida:
    /// incierta, sigue contando contra el tope (AC2).
    EnviadaIncierta,
    /// Confirmada por el doble o conciliada: cargo único aplicado.
    Confirmada,
    /// El doble la rechazó al conciliar: terminal, ya liberada.
    RechazadaProveedor,
    /// Cancelada explícitamente desde `Reservada`: liberada.
    Cancelada,
    /// Sustituida por una intención nueva del mismo trabajo: liberada.
    Invalidada,
}
impl EstadoOperacion {
    /// Nombre estable del estado.
    pub fn nombre(self) -> &'static str {
        match self {
            EstadoOperacion::Reservada => "reservada",
            EstadoOperacion::EnviadaIncierta => "enviada_incierta",
            EstadoOperacion::Confirmada => "confirmada",
            EstadoOperacion::RechazadaProveedor => "rechazada_proveedor",
            EstadoOperacion::Cancelada => "cancelada",
            EstadoOperacion::Invalidada => "invalidada",
        }
    }
    /// Si cuenta contra el tope (reservada, incierta o confirmada).
    pub fn cuenta_contra_tope(self) -> bool {
        matches!(
            self,
            EstadoOperacion::Reservada
                | EstadoOperacion::EnviadaIncierta
                | EstadoOperacion::Confirmada
        )
    }
    /// Si es terminal para esta generación de la operación.
    #[allow(dead_code)]
    pub fn es_terminal(self) -> bool {
        matches!(
            self,
            EstadoOperacion::Confirmada
                | EstadoOperacion::RechazadaProveedor
                | EstadoOperacion::Cancelada
                | EstadoOperacion::Invalidada
        )
    }
}

/// Resultado que el doble puede devolver sobre una operación.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ResultadoProveedor {
    /// La operación quedó confirmada una sola vez.
    Confirmada,
    /// La operación fue rechazada; su reserva se libera al conciliar.
    Rechazada,
}

/// Respuesta del proveedor falso sobre una operación. Su
/// `respuesta_id` es lo que hace la conciliación idempotente:
/// aplicar la misma respuesta dos veces es un no-op declarado.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RespuestaProveedor {
    /// Identificador de esta respuesta (único por envío aceptado).
    pub respuesta_id: String,
    /// Operación sobre la que responde.
    pub operacion_id: String,
    /// Resultado declarado de la respuesta.
    pub resultado: ResultadoProveedor,
}

/// Un evento del historial de una operación (codes, sin textos libres).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EventoOperacion {
    /// Código estable del evento (`autorizada`, `envio_timeout`, …).
    pub tipo: String,
    /// Fecha inyectada del evento.
    pub fecha: String,
    /// Cliente declarado que ejecutó la operación.
    pub cliente_id: String,
    /// Motivo declarado (solo lo lleva la cancelación explícita;
    /// el informe público omite los textos libres, ver cabecera).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub motivo: Option<String>,
}

/// Registro persistente de una operación autorizada: identidad
/// completa de la intención, importe reservado y estado.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Operacion {
    /// Id de la generación (`op-…` o `op-…-g2` tras una terminal).
    pub operacion_id: String,
    /// Id base determinista del que deriva toda generación.
    pub base_id: String,
    /// Identidad completa de la intención autorizada.
    pub identidad: IdentidadIntencion,
    /// Importe reservado contra el tope (igual a `identidad.importe`).
    pub importe_reservado: Importe,
    /// Estado actual en la máquina declarada.
    pub estado: EstadoOperacion,
    /// Respuesta ya aplicada, si la confirmación/rechazo se aplicó.
    pub respuesta_aplicada: Option<RespuestaProveedor>,
    /// Historial de eventos de la operación.
    pub historial: Vec<EventoOperacion>,
}

/// Denegación registrada: intentos que no transmitieron ni
/// reservaron nada nuevo (saldo, permiso, vigencia, cancelación
/// sobre estado no cancelable). Solo códigos, nunca secretos.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Denegacion {
    /// Fecha inyectada del intento denegado.
    pub fecha: String,
    /// Cliente declarado que lo intentó.
    pub cliente_id: String,
    /// Operación afectada, si la había.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub operacion_id: Option<String>,
    /// Código estable del motivo (`sin_permiso_envio`, …).
    pub motivo: String,
}

/// Tipo de asiento del libro: solo dinero (reserva/liberación/confirmación).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TipoAsiento {
    /// Se reservó el importe contra el tope.
    Reserva,
    /// Se liberó el importe (cancelar, invalidar o rechazo conciliado).
    Liberacion,
    /// La reserva se convirtió en cargo confirmado (una sola vez).
    Confirmacion,
}

/// Asiento del libro: prueba auditable de cada movimiento.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AsientoLibro {
    /// Secuencia creciente en el libro.
    pub secuencia: u64,
    /// Tipo del movimiento.
    pub tipo: TipoAsiento,
    /// Operación afectada.
    pub operacion_id: String,
    /// Importe del movimiento, con unidad.
    pub importe: Importe,
    /// Fecha inyectada del movimiento.
    pub fecha: String,
    /// Cliente declarado que lo ejecutó.
    pub cliente_id: String,
}

/// El libro completo persistido: tope declarado, operaciones,
/// denegaciones y asientos. Es lo que sobrevive a un reinicio.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LibroSimulado {
    /// Esquema del libro.
    pub schema: String,
    /// Tope (saldo autorizado) declarado al abrir el almacén.
    pub tope: Importe,
    /// Operaciones autorizadas, en orden de creación.
    pub operaciones: Vec<Operacion>,
    /// Intentos denegados registrados.
    pub denegaciones: Vec<Denegacion>,
    /// Movimientos de dinero, en secuencia.
    pub asientos: Vec<AsientoLibro>,
}
impl LibroSimulado {
    /// Total comprometido ahora: reservadas + inciertas + confirmadas.
    pub fn comprometido_cantidad(&self) -> u64 {
        self.operaciones
            .iter()
            .filter(|op| op.estado.cuenta_contra_tope())
            .map(|op| op.importe_reservado.cantidad)
            .fold(0u64, |acc, n| acc.saturating_add(n))
    }
    fn siguiente_secuencia(&self) -> u64 {
        self.asientos.len() as u64 + 1
    }
    fn buscar<'a>(libro: &'a mut LibroSimulado, operacion_id: &str) -> Option<&'a mut Operacion> {
        libro
            .operaciones
            .iter_mut()
            .find(|op| op.operacion_id == operacion_id)
    }
}

fn asiento(
    secuencia: u64,
    tipo: TipoAsiento,
    operacion_id: &str,
    importe: &Importe,
    fecha: &str,
    cliente_id: &str,
) -> AsientoLibro {
    AsientoLibro {
        secuencia,
        tipo,
        operacion_id: operacion_id.to_string(),
        importe: importe.clone(),
        fecha: fecha.to_string(),
        cliente_id: cliente_id.to_string(),
    }
}

/// Resultado de autorizar: la operación y si se creó ahora o es
/// un replay idempotente de la misma intención exacta.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResultadoAutorizacion {
    /// La operación existente o recién creada.
    pub operacion: Operacion,
    /// `true` si se creó ahora; `false` si es replay sin duplicar.
    pub creada: bool,
    /// Total comprometido tras la operación.
    pub comprometido: Importe,
}

/// Resultado de un envío al doble (o de reintentarlo).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ResultadoEnvio {
    /// El doble confirmó; la respuesta se aplicó una sola vez.
    Confirmada(RespuestaProveedor),
    /// Incierta: el doble aceptó sin respuesta, o ya lo estaba.
    /// Nunca hubo un segundo envío en el segundo caso.
    Incierta(Operacion),
    /// El doble rechazó antes de aceptar: sigue `Reservada`.
    RechazadaAntesDeAceptar(Operacion),
    /// Ya estaba confirmada: replay sin llamar al doble.
    YaConfirmada(RespuestaProveedor),
}

/// Resultado de conciliar una respuesta tardía o duplicada.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResultadoConciliacion {
    /// La operación tras conciliar (o intacta si fue duplicada).
    pub operacion: Operacion,
    /// `true` si esta llamada aplicó el cambio de estado.
    pub aplicada: bool,
    /// Motivo estable: `aplicada`, `respuesta_duplicada`,
    /// `ya_confirmada` o `ya_rechazada`.
    pub motivo: &'static str,
}

/// Resultado de cancelar: la operación y si esta llamada liberó.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResultadoCancelacion {
    /// La operación tras la cancelación (o intacta si ya lo estaba).
    pub operacion: Operacion,
    /// `true` si esta llamada liberó la reserva.
    pub aplicada: bool,
}

/// Respuesta programada del proveedor falso para el próximo envío.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RespuestaProgramada {
    /// Acepta y responde confirmando en la misma llamada.
    Exito,
    /// Acepta (guarda el envío) pero el cliente no recibe respuesta:
    /// timeout tras el envío, estado incierto persistente.
    TimeoutTrasEnvio,
    /// Rechaza antes de aceptar: ningún envío queda registrado.
    RechazoAntesDeAceptar,
}

/// Un envío que el proveedor falso aceptó de verdad.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EnvioProveedor {
    /// Operación recibida.
    pub operacion_id: String,
    /// Trabajo declarado en el envío.
    pub trabajo_id: String,
    /// Importe del envío, con unidad (sin cuenta ni credenciales:
    /// el doble solo recibe lo necesario para responder).
    pub importe: Importe,
    /// Respuesta que este envío generará al conciliar.
    pub respuesta_id: String,
}

/// Resultado inmediato de llamar al doble.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RespuestaInmediata {
    /// Confirmada en la misma llamada, con su respuesta.
    Confirmada(RespuestaProveedor),
    /// Aceptada sin respuesta al cliente: timeout tras el envío.
    Timeout,
    /// Rechazada antes de aceptar.
    RechazoPrevio,
}

/// Proveedor falso en proceso, sin red: cuenta las llamadas,
/// guarda los envíos aceptados y responde según lo programado.
/// Sin respuesta programada, rechaza antes de aceptar (cerrado
/// por defecto: pedir éxito hay que declararlo en el test).
#[derive(Clone, Debug, Default)]
pub struct ProveedorFalso {
    programadas: VecDeque<RespuestaProgramada>,
    envios: Vec<EnvioProveedor>,
    llamadas: usize,
}
impl ProveedorFalso {
    /// Un doble sin respuestas programadas.
    pub fn nuevo() -> Self {
        Self::default()
    }
    /// Programa la respuesta del próximo envío.
    pub fn programar(&mut self, respuesta: RespuestaProgramada) {
        self.programadas.push_back(respuesta);
    }
    /// Veces que alguien llamó al doble (incluidas las sin permiso
    /// que nunca llegaron: esas ni siquiera cuentan aquí).
    pub fn llamadas(&self) -> usize {
        self.llamadas
    }
    /// Envíos aceptados de verdad, en orden.
    pub fn envios(&self) -> &[EnvioProveedor] {
        &self.envios
    }
    /// Registra un envío según lo programado. Solo lo invoca el
    /// almacén tras comprobar permiso, vigencia y estado.
    pub fn registrar_envio(
        &mut self,
        operacion_id: &str,
        trabajo_id: &str,
        importe: &Importe,
    ) -> RespuestaInmediata {
        self.llamadas += 1;
        match self
            .programadas
            .pop_front()
            .unwrap_or(RespuestaProgramada::RechazoAntesDeAceptar)
        {
            RespuestaProgramada::RechazoAntesDeAceptar => RespuestaInmediata::RechazoPrevio,
            programada => {
                let respuesta_id = format!("fake-{operacion_id}-{}", self.envios.len() + 1);
                self.envios.push(EnvioProveedor {
                    operacion_id: operacion_id.to_string(),
                    trabajo_id: trabajo_id.to_string(),
                    importe: importe.clone(),
                    respuesta_id: respuesta_id.clone(),
                });
                match programada {
                    RespuestaProgramada::Exito => {
                        RespuestaInmediata::Confirmada(RespuestaProveedor {
                            respuesta_id,
                            operacion_id: operacion_id.to_string(),
                            resultado: ResultadoProveedor::Confirmada,
                        })
                    }
                    RespuestaProgramada::TimeoutTrasEnvio => RespuestaInmediata::Timeout,
                    RespuestaProgramada::RechazoAntesDeAceptar => unreachable!(),
                }
            }
        }
    }
    /// La respuesta tardía de un envío ya aceptado: la misma
    /// `respuesta_id` siempre, para que conciliar dos veces la
    /// misma respuesta sea un no-op comprobable.
    #[allow(dead_code)]
    pub fn respuesta_tardia(&self, operacion_id: &str) -> Option<RespuestaProveedor> {
        self.envios
            .iter()
            .find(|envio| envio.operacion_id == operacion_id)
            .map(|envio| RespuestaProveedor {
                respuesta_id: envio.respuesta_id.clone(),
                operacion_id: operacion_id.to_string(),
                resultado: ResultadoProveedor::Confirmada,
            })
    }
}

/// Almacén local persistente sobre un directorio declarado.
/// Dos instancias sobre el mismo directorio son los dos clientes:
/// cada operación relee el libro, así que el entrelazado de dos
/// clientes se comporta como la secuencia serial de sus llamadas.
#[derive(Clone, Debug)]
pub struct AlmacenAutorizacion {
    directorio: PathBuf,
    tope: Importe,
}
impl AlmacenAutorizacion {
    /// Abre (o crea) el almacén en `directorio` con el tope
    /// declarado. Si el libro ya existe, el tope debe coincidir:
    /// cambiar el saldo abierto a mitad no se hace en silencio.
    pub fn abrir(directorio: impl Into<PathBuf>, tope: Importe) -> Result<Self, AutorizacionError> {
        if !unidad_valida(&tope.unidad) {
            return Err(AutorizacionError::con_ruta(
                INVALID_ARGUMENT,
                "La unidad del tope está vacía, supera 32 caracteres o contiene espacios",
                "tope.unidad".to_string(),
            ));
        }
        let almacen = Self {
            directorio: directorio.into(),
            tope,
        };
        std::fs::create_dir_all(&almacen.directorio).map_err(|e| {
            AutorizacionError::con_ruta(
                ALMACEN_INVALIDO,
                format!("No se pudo crear el directorio de estado declarado: {e}"),
                almacen.directorio.display().to_string(),
            )
        })?;
        let ruta = almacen.ruta_libro();
        if ruta.exists() {
            let libro = almacen.cargar_libro()?;
            if libro.tope != almacen.tope {
                return Err(AutorizacionError::new(
                    ALMACEN_INVALIDO,
                    format!(
                        "El tope declarado «{}» no es el del libro existente «{}»",
                        almacen.tope.texto(),
                        libro.tope.texto()
                    ),
                ));
            }
        } else {
            let libro = LibroSimulado {
                schema: SCHEMA_LIBRO.to_string(),
                tope: almacen.tope.clone(),
                operaciones: Vec::new(),
                denegaciones: Vec::new(),
                asientos: Vec::new(),
            };
            almacen.persistir(&libro)?;
        }
        Ok(almacen)
    }

    /// Ruta del fichero de estado dentro del directorio declarado.
    pub fn ruta_libro(&self) -> PathBuf {
        self.directorio.join(FICHERO_ESTADO)
    }

    /// El libro tal como está ahora mismo en disco (releído).
    #[allow(dead_code)]
    pub fn estado_actual(&self) -> Result<LibroSimulado, AutorizacionError> {
        self.cargar_libro()
    }

    /// Total comprometido ahora, con la unidad del tope.
    #[allow(dead_code)]
    pub fn comprometido(&self) -> Result<Importe, AutorizacionError> {
        Ok(Importe {
            cantidad: self.cargar_libro()?.comprometido_cantidad(),
            unidad: self.tope.unidad.clone(),
        })
    }

    fn cargar_libro(&self) -> Result<LibroSimulado, AutorizacionError> {
        let ruta = self.ruta_libro();
        let texto = std::fs::read_to_string(&ruta).map_err(|e| {
            AutorizacionError::con_ruta(
                ALMACEN_INVALIDO,
                format!("No se pudo leer el libro local «{}»: {e}", ruta.display()),
                ruta.display().to_string(),
            )
        })?;
        let libro: LibroSimulado = serde_json::from_str(&texto).map_err(|e| {
            AutorizacionError::con_ruta(
                ALMACEN_INVALIDO,
                format!("El libro local no cumple el contrato: {e}"),
                ruta.display().to_string(),
            )
        })?;
        if libro.schema != SCHEMA_LIBRO {
            return Err(AutorizacionError::con_ruta(
                ALMACEN_INVALIDO,
                format!(
                    "El esquema del libro es «{}», no «{SCHEMA_LIBRO}»",
                    libro.schema
                ),
                ruta.display().to_string(),
            ));
        }
        Ok(libro)
    }

    /// Escritura atómica: temporal en el mismo directorio,
    /// `sync_all` y renombrado sobre el fichero de estado.
    fn persistir(&self, libro: &LibroSimulado) -> Result<(), AutorizacionError> {
        use std::io::Write;
        let temporal = self.directorio.join("autorizacion.json.tmp");
        let texto = serde_json::to_string_pretty(libro).map_err(|e| {
            AutorizacionError::new(ALMACEN_INVALIDO, format!("El libro no serializa: {e}"))
        })?;
        let escritura = (|| -> std::io::Result<()> {
            let mut fichero = std::fs::File::create(&temporal)?;
            fichero.write_all(texto.as_bytes())?;
            fichero.sync_all()?;
            std::fs::rename(&temporal, self.ruta_libro())
        })();
        escritura.map_err(|e| {
            AutorizacionError::con_ruta(
                ALMACEN_INVALIDO,
                format!("No se pudo persistir el libro local: {e}"),
                self.directorio.display().to_string(),
            )
        })
    }
}

/// Valida cliente y fecha inyectada comunes a toda operación.
fn validar_llamada(cliente_id: &str, fecha: &str) -> Result<(), AutorizacionError> {
    if !identificador_valido(cliente_id) {
        return Err(AutorizacionError::con_ruta(
            INVALID_ARGUMENT,
            "El identificador del cliente está vacío o contiene espacios",
            "cliente_id".to_string(),
        ));
    }
    if !fecha_valida(fecha) {
        return Err(AutorizacionError::con_ruta(
            INVALID_ARGUMENT,
            format!("La fecha «{fecha}» no tiene la forma AAAA-MM-DD"),
            "fecha".to_string(),
        ));
    }
    Ok(())
}

fn denegar(
    libro: &mut LibroSimulado,
    fecha: &str,
    cliente_id: &str,
    operacion_id: Option<String>,
    motivo: &str,
) {
    libro.denegaciones.push(Denegacion {
        fecha: fecha.to_string(),
        cliente_id: cliente_id.to_string(),
        operacion_id,
        motivo: motivo.to_string(),
    });
}

fn evento(tipo: &str, fecha: &str, cliente_id: &str) -> EventoOperacion {
    EventoOperacion {
        tipo: tipo.to_string(),
        fecha: fecha.to_string(),
        cliente_id: cliente_id.to_string(),
        motivo: None,
    }
}

impl AlmacenAutorizacion {
    /// Autoriza una intención exacta y reserva su importe contra
    /// el tope. Repetir la misma intención activa (también desde
    /// otro cliente) devuelve la operación existente sin duplicar;
    /// una intención distinta del mismo trabajo invalida la
    /// reservada anterior en la misma escritura. Si el saldo no
    /// alcanza, deniega sin tocar lo ya reservado (AC1).
    pub fn autorizar(
        &self,
        cliente_id: &str,
        intencion: &IdentidadIntencion,
        fecha: &str,
    ) -> Result<ResultadoAutorizacion, AutorizacionError> {
        validar_llamada(cliente_id, fecha)?;
        validar_intencion(intencion)?;
        if intencion.importe.unidad != self.tope.unidad {
            return Err(AutorizacionError::con_ruta(
                UNIDADES_MEZCLADAS,
                format!(
                    "El importe declara «{}» y el tope «{}»: no se mezclan unidades",
                    intencion.importe.unidad, self.tope.unidad
                ),
                "intencion.importe.unidad".to_string(),
            ));
        }
        let intencion = normalizada(intencion);
        let mut libro = self.cargar_libro()?;
        if !intencion.vigencia.contiene(fecha) {
            denegar(&mut libro, fecha, cliente_id, None, "vigencia_expirada");
            self.persistir(&libro)?;
            return Err(AutorizacionError::con_ruta(
                VIGENCIA_EXPIRADA,
                format!(
                    "La fecha {fecha} cae fuera de la vigencia {} .. {} de la intención",
                    intencion.vigencia.desde, intencion.vigencia.hasta
                ),
                "intencion.vigencia".to_string(),
            ));
        }
        let base_id = operacion_id_para(&intencion);
        // Replay idempotente: misma intención activa, mismo cliente u otro.
        if let Some(existente) = libro
            .operaciones
            .iter()
            .find(|op| op.base_id == base_id && op.estado.cuenta_contra_tope())
            .or_else(|| {
                libro
                    .operaciones
                    .iter()
                    .find(|op| op.base_id == base_id && op.estado == EstadoOperacion::Confirmada)
            })
            .cloned()
        {
            return Ok(ResultadoAutorizacion {
                operacion: existente,
                creada: false,
                comprometido: Importe {
                    cantidad: libro.comprometido_cantidad(),
                    unidad: self.tope.unidad.clone(),
                },
            });
        }
        // Mismo trabajo, intención distinta: lo incierto bloquea y
        // lo confirmado no se duplica; solo lo reservado se invalida.
        let mismo_trabajo: Vec<String> = libro
            .operaciones
            .iter()
            .filter(|op| op.identidad.trabajo_id == intencion.trabajo_id && op.base_id != base_id)
            .map(|op| op.operacion_id.clone())
            .collect();
        if mismo_trabajo.iter().any(|id| {
            libro
                .operaciones
                .iter()
                .find(|op| &op.operacion_id == id)
                .is_some_and(|op| op.estado == EstadoOperacion::EnviadaIncierta)
        }) {
            denegar(
                &mut libro,
                fecha,
                cliente_id,
                None,
                "estado_incierto_mismo_trabajo",
            );
            self.persistir(&libro)?;
            return Err(AutorizacionError::new(
                ESTADO_INCIERTO,
                "El mismo trabajo tiene una operación incierta: concíliala antes de autorizar una intención distinta",
            ));
        }
        if mismo_trabajo.iter().any(|id| {
            libro
                .operaciones
                .iter()
                .find(|op| &op.operacion_id == id)
                .is_some_and(|op| op.estado == EstadoOperacion::Confirmada)
        }) {
            denegar(
                &mut libro,
                fecha,
                cliente_id,
                None,
                "operacion_ya_confirmada",
            );
            self.persistir(&libro)?;
            return Err(AutorizacionError::new(
                OPERACION_YA_CONFIRMADA,
                "El mismo trabajo ya tiene una operación confirmada: no se crea otra reserva para él",
            ));
        }
        // Saldo prospectivo: lo que se invalidaría deja de contar,
        // pero si aun así no alcanza, el rechazo no toca nada (AC1).
        let liberado: u64 = mismo_trabajo
            .iter()
            .filter_map(|id| libro.operaciones.iter().find(|op| &op.operacion_id == id))
            .filter(|op| op.estado == EstadoOperacion::Reservada)
            .map(|op| op.importe_reservado.cantidad)
            .sum();
        let prospectivo = libro
            .comprometido_cantidad()
            .saturating_sub(liberado)
            .saturating_add(intencion.importe.cantidad);
        if prospectivo > self.tope.cantidad {
            denegar(&mut libro, fecha, cliente_id, None, "fondos_insuficientes");
            self.persistir(&libro)?;
            return Err(AutorizacionError::new(
                FONDOS_INSUFICIENTES,
                format!(
                    "Reservar «{}» superaría el tope «{}» con «{}» ya comprometido",
                    intencion.importe.texto(),
                    self.tope.texto(),
                    Importe {
                        cantidad: libro.comprometido_cantidad(),
                        unidad: self.tope.unidad.clone(),
                    }
                    .texto()
                ),
            ));
        }
        // Invalida lo reservado del mismo trabajo, con su asiento.
        for id in &mismo_trabajo {
            let secuencia = libro.siguiente_secuencia();
            let importe_viejo = libro
                .operaciones
                .iter()
                .find(|op| &op.operacion_id == id && op.estado == EstadoOperacion::Reservada)
                .map(|op| op.importe_reservado.clone());
            if let Some(importe_viejo) = importe_viejo {
                if let Some(vieja) = LibroSimulado::buscar(&mut libro, id) {
                    vieja.estado = EstadoOperacion::Invalidada;
                    vieja.historial.push(evento(
                        "invalidada_por_nueva_intencion",
                        fecha,
                        cliente_id,
                    ));
                }
                libro.asientos.push(asiento(
                    secuencia,
                    TipoAsiento::Liberacion,
                    id,
                    &importe_viejo,
                    fecha,
                    cliente_id,
                ));
            }
        }
        let generaciones = libro
            .operaciones
            .iter()
            .filter(|op| op.base_id == base_id)
            .count();
        let operacion_id = if generaciones == 0 {
            base_id.clone()
        } else {
            format!("{base_id}-g{}", generaciones + 1)
        };
        let operacion = Operacion {
            operacion_id: operacion_id.clone(),
            base_id,
            importe_reservado: intencion.importe.clone(),
            identidad: intencion,
            estado: EstadoOperacion::Reservada,
            respuesta_aplicada: None,
            historial: vec![evento("autorizada", fecha, cliente_id)],
        };
        libro.asientos.push(asiento(
            libro.siguiente_secuencia(),
            TipoAsiento::Reserva,
            &operacion_id,
            &operacion.importe_reservado.clone(),
            fecha,
            cliente_id,
        ));
        libro.operaciones.push(operacion.clone());
        let comprometido = Importe {
            cantidad: libro.comprometido_cantidad(),
            unidad: self.tope.unidad.clone(),
        };
        self.persistir(&libro)?;
        Ok(ResultadoAutorizacion {
            operacion,
            creada: true,
            comprometido,
        })
    }

    /// Envía una operación reservada al proveedor falso. Sin
    /// permiso de envío no se llama al doble (0 llamadas) y la
    /// denegación queda registrada; sobre una incierta no se
    /// reenvía; sobre una confirmada es replay sin llamar (AC2/AC3).
    pub fn enviar(
        &self,
        cliente_id: &str,
        operacion_id: &str,
        fecha: &str,
        proveedor: &mut ProveedorFalso,
    ) -> Result<ResultadoEnvio, AutorizacionError> {
        validar_llamada(cliente_id, fecha)?;
        let mut libro = self.cargar_libro()?;
        let Some(actual) = libro
            .operaciones
            .iter()
            .find(|op| op.operacion_id == operacion_id)
            .cloned()
        else {
            return Err(AutorizacionError::con_ruta(
                OPERACION_NO_ENCONTRADA,
                format!("La operación «{operacion_id}» no existe en el libro"),
                "operacion_id".to_string(),
            ));
        };
        if !actual.identidad.permiso_envio {
            denegar(
                &mut libro,
                fecha,
                cliente_id,
                Some(operacion_id.to_string()),
                "sin_permiso_envio",
            );
            self.persistir(&libro)?;
            return Err(AutorizacionError::new(
                PERMISO_DENEGADO,
                "El perfil no tiene permiso de envío: no se transmite nada al proveedor",
            ));
        }
        match actual.estado {
            EstadoOperacion::Confirmada => {
                let respuesta = actual.respuesta_aplicada.clone().ok_or_else(|| {
                    AutorizacionError::new(
                        ALMACEN_INVALIDO,
                        "Una operación confirmada sin respuesta aplicada no cuadra con el libro",
                    )
                })?;
                return Ok(ResultadoEnvio::YaConfirmada(respuesta));
            }
            EstadoOperacion::EnviadaIncierta => return Ok(ResultadoEnvio::Incierta(actual)),
            EstadoOperacion::Reservada => {}
            EstadoOperacion::RechazadaProveedor
            | EstadoOperacion::Cancelada
            | EstadoOperacion::Invalidada => {
                return Err(AutorizacionError::new(
                    ESTADO_NO_ENVIABLE,
                    format!(
                        "La operación está «{}» y no se puede enviar",
                        actual.estado.nombre()
                    ),
                ));
            }
        }
        if !actual.identidad.vigencia.contiene(fecha) {
            denegar(
                &mut libro,
                fecha,
                cliente_id,
                Some(operacion_id.to_string()),
                "vigencia_expirada",
            );
            self.persistir(&libro)?;
            return Err(AutorizacionError::con_ruta(
                VIGENCIA_EXPIRADA,
                format!(
                    "La fecha {fecha} cae fuera de la vigencia {} .. {} de la operación",
                    actual.identidad.vigencia.desde, actual.identidad.vigencia.hasta
                ),
                "vigencia".to_string(),
            ));
        }
        let inmediata = proveedor.registrar_envio(
            operacion_id,
            &actual.identidad.trabajo_id,
            &actual.importe_reservado,
        );
        let secuencia = libro.siguiente_secuencia();
        let importe_op = actual.importe_reservado.clone();
        let op = LibroSimulado::buscar(&mut libro, operacion_id).ok_or_else(|| {
            AutorizacionError::new(ALMACEN_INVALIDO, "La operación desapareció al enviar")
        })?;
        match inmediata {
            RespuestaInmediata::Confirmada(respuesta) => {
                op.estado = EstadoOperacion::Confirmada;
                op.respuesta_aplicada = Some(respuesta.clone());
                op.historial.push(evento("confirmada", fecha, cliente_id));
                libro.asientos.push(asiento(
                    secuencia,
                    TipoAsiento::Confirmacion,
                    operacion_id,
                    &importe_op,
                    fecha,
                    cliente_id,
                ));
                self.persistir(&libro)?;
                Ok(ResultadoEnvio::Confirmada(respuesta))
            }
            RespuestaInmediata::Timeout => {
                op.estado = EstadoOperacion::EnviadaIncierta;
                op.historial
                    .push(evento("envio_timeout", fecha, cliente_id));
                let copia = op.clone();
                self.persistir(&libro)?;
                Ok(ResultadoEnvio::Incierta(copia))
            }
            RespuestaInmediata::RechazoPrevio => {
                op.historial
                    .push(evento("envio_rechazado_previo", fecha, cliente_id));
                let copia = op.clone();
                self.persistir(&libro)?;
                Ok(ResultadoEnvio::RechazadaAntesDeAceptar(copia))
            }
        }
    }

    /// Concilia una respuesta (tardía o duplicada) sobre una
    /// operación incierta. La primera aplicación manda; repetir la
    /// misma respuesta es un no-op declarado que no toca el libro:
    /// ni doble cargo ni doble liberación (AC2).
    pub fn conciliar(
        &self,
        cliente_id: &str,
        operacion_id: &str,
        respuesta: &RespuestaProveedor,
        fecha: &str,
    ) -> Result<ResultadoConciliacion, AutorizacionError> {
        validar_llamada(cliente_id, fecha)?;
        let mut libro = self.cargar_libro()?;
        let Some(actual) = libro
            .operaciones
            .iter()
            .find(|op| op.operacion_id == operacion_id)
            .cloned()
        else {
            return Err(AutorizacionError::con_ruta(
                OPERACION_NO_ENCONTRADA,
                format!("La operación «{operacion_id}» no existe en el libro"),
                "operacion_id".to_string(),
            ));
        };
        if respuesta.operacion_id != operacion_id {
            return Err(AutorizacionError::con_ruta(
                RESPUESTA_INVALIDA,
                "La respuesta corresponde a otra operación: no se aplica",
                "respuesta.operacion_id".to_string(),
            ));
        }
        match actual.estado {
            EstadoOperacion::EnviadaIncierta => {
                let secuencia = libro.siguiente_secuencia();
                let op = LibroSimulado::buscar(&mut libro, operacion_id).ok_or_else(|| {
                    AutorizacionError::new(
                        ALMACEN_INVALIDO,
                        "La operación desapareció al conciliar",
                    )
                })?;
                let (nuevo_estado, tipo_evento, tipo_asiento) = match respuesta.resultado {
                    ResultadoProveedor::Confirmada => (
                        EstadoOperacion::Confirmada,
                        "conciliada_confirmada",
                        TipoAsiento::Confirmacion,
                    ),
                    ResultadoProveedor::Rechazada => (
                        EstadoOperacion::RechazadaProveedor,
                        "conciliada_rechazada",
                        TipoAsiento::Liberacion,
                    ),
                };
                op.estado = nuevo_estado;
                op.respuesta_aplicada = Some(respuesta.clone());
                op.historial.push(evento(tipo_evento, fecha, cliente_id));
                let importe_op = op.importe_reservado.clone();
                let copia = op.clone();
                libro.asientos.push(asiento(
                    secuencia,
                    tipo_asiento,
                    operacion_id,
                    &importe_op,
                    fecha,
                    cliente_id,
                ));
                self.persistir(&libro)?;
                Ok(ResultadoConciliacion {
                    operacion: copia,
                    aplicada: true,
                    motivo: "aplicada",
                })
            }
            EstadoOperacion::Confirmada | EstadoOperacion::RechazadaProveedor => {
                let ya_rechazada = actual.estado == EstadoOperacion::RechazadaProveedor;
                let misma = actual
                    .respuesta_aplicada
                    .as_ref()
                    .is_some_and(|aplicada| aplicada.respuesta_id == respuesta.respuesta_id);
                Ok(ResultadoConciliacion {
                    operacion: actual,
                    aplicada: false,
                    motivo: if misma {
                        "respuesta_duplicada"
                    } else if ya_rechazada {
                        "ya_rechazada"
                    } else {
                        "ya_confirmada"
                    },
                })
            }
            EstadoOperacion::Reservada
            | EstadoOperacion::Cancelada
            | EstadoOperacion::Invalidada => Err(AutorizacionError::new(
                ESTADO_NO_ENVIABLE,
                format!(
                    "La operación está «{}»: sin un envío aceptado no hay nada que conciliar",
                    actual.estado.nombre()
                ),
            )),
        }
    }

    /// Cancela explícitamente una operación reservada y libera su
    /// reserva, con registro (quién, fecha inyectada, motivo como
    /// código). Sobre una incierta se deniega (nunca se libera por
    /// silencio); sobre una confirmada se deniega; repetir sobre
    /// una terminal es un no-op declarado (AC2).
    pub fn cancelar(
        &self,
        cliente_id: &str,
        operacion_id: &str,
        fecha: &str,
        motivo: &str,
    ) -> Result<ResultadoCancelacion, AutorizacionError> {
        validar_llamada(cliente_id, fecha)?;
        if motivo.is_empty() || motivo.len() > 64 || motivo.chars().any(|c| c.is_control()) {
            return Err(AutorizacionError::con_ruta(
                INVALID_ARGUMENT,
                "El motivo de cancelación está vacío, supera 64 caracteres o contiene controles",
                "motivo".to_string(),
            ));
        }
        let mut libro = self.cargar_libro()?;
        let Some(actual) = libro
            .operaciones
            .iter()
            .find(|op| op.operacion_id == operacion_id)
            .cloned()
        else {
            return Err(AutorizacionError::con_ruta(
                OPERACION_NO_ENCONTRADA,
                format!("La operación «{operacion_id}» no existe en el libro"),
                "operacion_id".to_string(),
            ));
        };
        match actual.estado {
            EstadoOperacion::Reservada => {
                let secuencia = libro.siguiente_secuencia();
                let importe_op = actual.importe_reservado.clone();
                let op = LibroSimulado::buscar(&mut libro, operacion_id).ok_or_else(|| {
                    AutorizacionError::new(ALMACEN_INVALIDO, "La operación desapareció al cancelar")
                })?;
                op.estado = EstadoOperacion::Cancelada;
                let mut evento_cancelacion = evento("cancelada", fecha, cliente_id);
                evento_cancelacion.motivo = Some(motivo.to_string());
                op.historial.push(evento_cancelacion);
                let copia = op.clone();
                libro.asientos.push(asiento(
                    secuencia,
                    TipoAsiento::Liberacion,
                    operacion_id,
                    &importe_op,
                    fecha,
                    cliente_id,
                ));
                self.persistir(&libro)?;
                Ok(ResultadoCancelacion {
                    operacion: copia,
                    aplicada: true,
                })
            }
            EstadoOperacion::EnviadaIncierta => {
                denegar(
                    &mut libro,
                    fecha,
                    cliente_id,
                    Some(operacion_id.to_string()),
                    "cancelacion_sobre_incierta",
                );
                self.persistir(&libro)?;
                Err(AutorizacionError::new(
                    ESTADO_INCIERTO,
                    "La operación está incierta: cancélala solo tras conciliar su estado",
                ))
            }
            EstadoOperacion::Confirmada => {
                denegar(
                    &mut libro,
                    fecha,
                    cliente_id,
                    Some(operacion_id.to_string()),
                    "cancelacion_sobre_confirmada",
                );
                self.persistir(&libro)?;
                Err(AutorizacionError::new(
                    ESTADO_NO_ENVIABLE,
                    "Una operación confirmada no se puede cancelar ni liberar",
                ))
            }
            EstadoOperacion::RechazadaProveedor
            | EstadoOperacion::Cancelada
            | EstadoOperacion::Invalidada => Ok(ResultadoCancelacion {
                operacion: actual,
                aplicada: false,
            }),
        }
    }
}

/// Operación tal como sale en el informe público: sin la cuenta
/// en claro (solo su huella opaca) y sin textos libres.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct OperacionPublica {
    /// Id de la operación.
    pub operacion_id: String,
    /// Trabajo declarado.
    pub trabajo_id: String,
    /// Revisión base declarada.
    pub base_revision: String,
    /// Identidad del prompt cotizado (identificador, no texto).
    pub prompt_id: String,
    /// Referencias cotizadas, en su orden declarado.
    pub referencias: Vec<String>,
    /// Resolución cotizada como texto (`1920x1080`).
    pub resolucion: String,
    /// Calidad final cotizada.
    pub calidad_final: String,
    /// Materiales autorizados (identificador, hash y tamaño).
    pub materiales: Vec<MaterialAutorizado>,
    /// Importe reservado, con unidad.
    pub importe_reservado: Importe,
    /// Estado actual como nombre estable.
    pub estado: String,
    /// Ventana de vigencia.
    pub vigencia: Vigencia,
    /// Si el perfil tenía permiso de envío.
    pub permiso_envio: bool,
    /// Huella opaca de la cuenta de destino (nunca el valor).
    pub cuenta_destino_ref: String,
}

/// Denegación tal como sale en el informe público (solo códigos).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DenegacionPublica {
    /// Fecha inyectada del intento.
    pub fecha: String,
    /// Cliente declarado.
    pub cliente_id: String,
    /// Operación afectada, si la había.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub operacion_id: Option<String>,
    /// Código estable del motivo.
    pub motivo: String,
}

/// Informe público del almacén: qué campos son públicos (todo lo
/// anterior) y cuáles opacos (la cuenta, solo su huella; los
/// textos libres de cancelación no salen). Sin secretos.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct InformePublico {
    /// Esquema del informe.
    pub schema: String,
    /// Tope declarado.
    pub tope: Importe,
    /// Comprometido ahora.
    pub comprometido: Importe,
    /// Tope menos comprometido.
    pub disponible: Importe,
    /// Operaciones públicas enmascaradas.
    pub operaciones: Vec<OperacionPublica>,
    /// Denegaciones públicas.
    pub denegaciones: Vec<DenegacionPublica>,
}

impl AlmacenAutorizacion {
    /// Informe público sin secretos: la cuenta de destino sale
    /// solo como huella `opaca:<8 hex>` y los motivos libres de
    /// cancelación no se incluyen (ver cabecera).
    pub fn informe_publico(&self) -> Result<InformePublico, AutorizacionError> {
        let libro = self.cargar_libro()?;
        let comprometido = libro.comprometido_cantidad();
        Ok(InformePublico {
            schema: SCHEMA_INFORME.to_string(),
            disponible: Importe {
                cantidad: self.tope.cantidad.saturating_sub(comprometido),
                unidad: self.tope.unidad.clone(),
            },
            tope: self.tope.clone(),
            comprometido: Importe {
                cantidad: comprometido,
                unidad: self.tope.unidad.clone(),
            },
            operaciones: libro
                .operaciones
                .iter()
                .map(|op| OperacionPublica {
                    operacion_id: op.operacion_id.clone(),
                    trabajo_id: op.identidad.trabajo_id.clone(),
                    base_revision: op.identidad.base_revision.clone(),
                    prompt_id: op.identidad.identidad_cotizada.prompt_id.clone(),
                    referencias: op.identidad.identidad_cotizada.referencias.clone(),
                    resolucion: op.identidad.identidad_cotizada.resolucion.texto(),
                    calidad_final: op.identidad.identidad_cotizada.calidad_final.clone(),
                    materiales: op.identidad.materiales.clone(),
                    importe_reservado: op.importe_reservado.clone(),
                    estado: op.estado.nombre().to_string(),
                    vigencia: op.identidad.vigencia.clone(),
                    permiso_envio: op.identidad.permiso_envio,
                    cuenta_destino_ref: huella_opaca(&op.identidad.cuenta_destino_id),
                })
                .collect(),
            denegaciones: libro
                .denegaciones
                .iter()
                .map(|d| DenegacionPublica {
                    fecha: d.fecha.clone(),
                    cliente_id: d.cliente_id.clone(),
                    operacion_id: d.operacion_id.clone(),
                    motivo: d.motivo.clone(),
                })
                .collect(),
        })
    }
}
