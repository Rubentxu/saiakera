//! Trámite completo de una generación autorizada a través de un
//! adaptador sustituible (SAI-036): preparación → presupuesto →
//! autorización → envío → consulta → recepción → comparador.
//!
//! **Nombre.** *Trámite* es el recorrido entero del expediente: no
//! es solo el transporte (hay un seam propio para eso,
//! [`AdaptadorTransporte`]) ni una «orquestación» genérica. El
//! módulo compone las piezas ya verificadas sin modificarlas:
//! `peticion` (SAI-031) prepara, `presupuesto` (SAI-032) coteja la
//! oferta vigente, `autorizacion` (SAI-033) reserva/envía/concilia
//! en su libro persistente, y `recibida` (SAI-034) importa la toma
//! y localiza el primer desvío contra la guía. `estilo` (SAI-029)
//! actúa de guardián: aporta el tipo `Rol` (vía `peticion`) y la
//! `Clasificacion` frente a la revelación de cada material.
//!
//! **Sin envío real.** No hay red, cuentas ni créditos: el
//! adaptador por defecto es [`SimuladorTransporte`], un doble en
//! proceso tras el seam. Ningún adaptador real existe en este
//! incremento y este ticket no concede permiso para subir datos ni
//! gastar créditos; un adaptador futuro hereda el mismo contrato
//! (recibir solo el sobre autorizado, responder a consultar) sin
//! tocar este módulo. El cableado CLI (`tramite ejecutar|estado`
//! en `main.rs`, tras integrar SAI-030) declara este módulo en el
//! binario con la misma convención que sus hermanos y programa
//! el simulador por proceso; el módulo se declara también en
//! `lib.rs` (ver allí).
//!
//! **El sobre.** Lo único que el adaptador recibe es
//! [`SobreTransporte`], construido desde la intención ya autorizada
//! y el plan ya declarado: identificadores y hashes Blake3 de las
//! referencias declaradas (movimiento y aspecto, con su rol),
//! parámetros del plan (modo, resolución, duraciones, fotogramas
//! pedidos) y la identidad cotizada (prompt, calidad, importe
//! reservado con unidad). Nunca la cuenta de destino (solo su
//! huella `opaca:<8 hex>` sale en el informe, como en SAI-033),
//! nunca credenciales (la presencia de credenciales se declara
//! como bandera, jamás como valor) y nunca material no declarado
//! en el plan: el trámite detiene el envío si un material no está
//! en el plan, si falta alguno, o si una referencia está declarada
//! `Reveladora` (guardián de estilo). Las referencias
//! `SinClasificar` pueden salir marcadas en el informe para
//! revisión, como en SAI-029.
//!
//! **Seam con `autorizacion`.** La API pública de SAI-033 mueve el
//! libro solo a través de su `ProveedorFalso` concreto, y este
//! incremento no modifica ese módulo. Por eso el envío es una
//! traducción 1:1 declarada: el adaptador responde primero
//! (acepta/confirmada/timeout/rechazo previo) y el trámite aplica
//! ese mismo resultado al libro con un `ProveedorFalso` espejo
//! programado en consecuencia, comprobando que el `respuesta_id`
//! coincide (el simulador deriva `fake-<operacion>-<n>` por
//! operación aceptada, la misma fórmula de SAI-033). La lógica de
//! reserva, topes, vigencia y conciliación única no se duplica:
//! vive solo en `autorizacion`. Un adaptador real sustituiría al
//! simulador tras el trait; la traducción al libro seguiría siendo
//! este mismo paso.
//!
//! **Cortafuegos (AC2).** Sin permiso de envío, sin credenciales
//! declaradas o con la oferta inválida/caducada, el adaptador
//! registra cero cargas y cero generaciones: el trámite se detiene
//! en el tramo nombrado antes de llamar a `enviar`. La denegación
//! por permiso/vigencia además se registra en el libro de
//! autorización (vía su propio `enviar`, que no llama al doble).
//! Si el proveedor declara no tener clave de idempotencia, una
//! caída tras el envío deja el trámite en
//! `enviada_incierta_exige_conciliacion`: jamás reenvía; exige
//! `conciliar_explicita` (que delega en `autorizacion::conciliar`,
//! una sola aplicación por respuesta) y cualquier reintento exige
//! una intención nueva con autorización nueva.
//!
//! **Persistencia y recuperación.** El estado del trámite vive en
//! `tramite.json` dentro del directorio declarado, reescrito por
//! temporal + renombrado en cada transición (mismo patrón que
//! SAI-033), y enlaza el `operacion_id` de autorización, el
//! `proveedor_id` del adaptador y el sobre exacto enviado. Al
//! reabrir (`Tramite::abrir`) se recuperan identidad y fase; con el
//! mismo adaptador en proceso el recorrido puede continuar por
//! `consultar`. Límite declarado: el registro en memoria del
//! simulador no sobrevive a un proceso nuevo (es un doble en
//! proceso); un adaptador real resolvería `consultar` por
//! `proveedor_id` contra el proveedor, pero aquí un simulador
//! nuevo responde `no_encontrado` y el trámite se detiene sin
//! reenviar. No se finge recuperación que no hay.
//!
//! **Informe honesto (AC3).** Todo informe declara
//! `naturaleza_ejecucion: contrato_simulado` y
//! `capacidad_remota: sin_verificar` por defecto. La capacidad
//! remota solo pasa a `verificada_externa` registrando una
//! certificación con comprobante atribuible (quién, cuándo, qué se
//! ejecutó, huella) **y** una autorización independiente de la del
//! trabajo (autorizante distinto del cliente que tramitó); sin
//! ambos, el registro se rechaza. Ni siquiera entonces cambia la
//! naturaleza de *esta* ejecución, que fue simulada. Los importes
//! se nombran siempre reserva/cotización simulada, nunca cargo.
use crate::autorizacion::{
    AlmacenAutorizacion, EstadoOperacion, IdentidadIntencion, MaterialAutorizado, ProveedorFalso,
    RespuestaProgramada, RespuestaProveedor, ResultadoEnvio, Vigencia,
};
use crate::estilo::Clasificacion;
use crate::peticion::{CatalogoProveedor, PlanPeticion, Ritmo, Solicitud, Veredicto};
use crate::presupuesto::{
    Importe, InformeComparacion, OfertaPresupuesto, SolicitudComparacion, comparar,
};
use crate::received::{DeclaredProvenance, GuideRef};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::error::Error;
use std::fmt;
use std::path::{Path, PathBuf};

/// Identificador del esquema del estado persistido del trámite.
pub const SCHEMA_ESTADO: &str = "saiakera.tramite-estado.v1";
/// Identificador del esquema del informe del trámite.
pub const SCHEMA_INFORME: &str = "saiakera.tramite-informe.v1";
/// Nombre del fichero de estado dentro del directorio declarado.
pub const FICHERO_ESTADO: &str = "tramite.json";

/// Los argumentos del trámite no son utilizables.
pub const INVALID_ARGUMENT: &str = "invalid_argument";
/// El directorio de estado ya contiene un trámite.
pub const DESTINATION_EXISTS: &str = "destination_exists";
/// La transición pedida no existe desde la fase actual.
pub const TRANSICION_INVALIDA: &str = "transicion_invalida";
/// Reenvío denegado: ya hubo un envío aceptado para esta operación.
pub const REENVIO_DENEGADO: &str = "reenvio_denegado";
/// La respuesta del adaptador no coincide con la aplicada al libro.
pub const RESPUESTA_NO_COINCIDE: &str = "respuesta_no_coincide";
/// El estado persistido no se puede leer o no cumple el contrato.
pub const ALMACEN_INVALIDO: &str = "almacen_invalido";
/// La certificación externa carece de comprobante atribuible.
#[allow(dead_code)]
pub const SIN_COMPROBANTE: &str = "sin_comprobante_atribuible";
/// La certificación externa carece de autorización independiente.
#[allow(dead_code)]
pub const SIN_AUTORIZACION_INDEPENDIENTE: &str = "sin_autorizacion_independiente";

/// Error del trámite con código estable, mensaje y ruta del dato.
#[derive(Debug, Clone)]
pub struct TramiteError {
    /// Código estable, legible sin interpretar texto humano.
    pub code: &'static str,
    /// Explicación para la persona que lee el error.
    pub message: String,
    /// Ruta del dato que falla, como `materiales[0]`.
    pub path: Option<String>,
}
impl TramiteError {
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
impl fmt::Display for TramiteError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.path {
            Some(p) => write!(f, "{}: {} ({})", self.code, self.message, p),
            None => write!(f, "{}: {}", self.code, self.message),
        }
    }
}
impl Error for TramiteError {}
impl Serialize for TramiteError {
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

fn fecha_valida(fecha: &str) -> bool {
    let b = fecha.as_bytes();
    b.len() == 10
        && b[4] == b'-'
        && b[7] == b'-'
        && b.iter()
            .enumerate()
            .all(|(i, c)| i == 4 || i == 7 || c.is_ascii_digit())
}

fn identificador_valido(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.chars().all(|c| !c.is_whitespace() && !c.is_control())
}

fn hash_valido(hash: &str) -> bool {
    hash.len() == 64
        && hash
            .chars()
            .all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c))
}

/// Huella opaca de la cuenta de destino, igual que en SAI-033:
/// 8 hex del Blake3 del valor; el informe nunca lleva el valor.
fn huella_opaca(valor: &str) -> String {
    format!(
        "opaca:{}",
        &blake3::hash(valor.as_bytes()).to_hex().as_str()[..8]
    )
}

/// Naturaleza de la ejecución del trámite. En este incremento solo
/// se produce `ContratoSimulado`: no existe adaptador real y ningún
/// camino de este módulo fabrica una ejecución real. `EjecucionReal`
/// queda declarada para que el vocabulario simulado/real sea el
/// mismo cuando exista un adaptador real tras el seam; registrar una
/// certificación externa (abajo) no convierte esta ejecución en real.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum NaturalezaEjecucion {
    /// Contrato ejercitado contra el simulador en proceso.
    ContratoSimulado,
    /// Ejecución real contra un proveedor (sin adaptador en este
    /// incremento; declarada solo como vocabulario del informe).
    #[allow(dead_code)]
    EjecucionReal,
}
impl NaturalezaEjecucion {
    /// Nombre estable de la naturaleza, para el informe.
    pub fn nombre(self) -> &'static str {
        match self {
            NaturalezaEjecucion::ContratoSimulado => "contrato_simulado",
            NaturalezaEjecucion::EjecucionReal => "ejecucion_real",
        }
    }
}

/// Estado de la capacidad remota declarada en el informe. Por
/// defecto `SinVerificar`: que el simulador pase el contrato no
/// verifica ningún proveedor real. Solo una certificación externa
/// con comprobante atribuible y autorización independiente lo mueve.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum CapacidadRemota {
    /// Sin certificación externa registrada: sin verificar.
    SinVerificar,
    /// Certificación externa registrada con comprobante y
    /// autorización independiente (ver [`CertificacionRegistrada`]).
    VerificadaExterna,
}
impl CapacidadRemota {
    /// Nombre estable de la capacidad.
    pub fn nombre(self) -> &'static str {
        match self {
            CapacidadRemota::SinVerificar => "sin_verificar",
            CapacidadRemota::VerificadaExterna => "verificada_externa",
        }
    }
}

/// Una referencia de movimiento tal como sale en el sobre: el
/// identificador declarado, su hash y tamaño autorizados y su
/// duración declarada. Ni los bytes ni rutas: solo la identidad.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RefMovimientoSobre {
    /// Identificador declarado de la referencia.
    pub id: String,
    /// Hash Blake3 del material autorizado (64 hex minúsculas).
    pub blake3_hex: String,
    /// Tamaño del material autorizado, en bytes.
    pub tamano_bytes: u64,
    /// Fotogramas declarados de la referencia.
    pub fotogramas: u64,
    /// Ritmo declarado de la referencia.
    pub ritmo: Ritmo,
}

/// Una referencia de aspecto tal como sale en el sobre, con su rol
/// de SAI-029 (`estilo`, `escena`, `sujeto`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RefAspectoSobre {
    /// Identificador declarado de la referencia.
    pub id: String,
    /// Rol declarado de la referencia de aspecto.
    pub rol: crate::estilo::Rol,
    /// Hash Blake3 del material autorizado (64 hex minúsculas).
    pub blake3_hex: String,
    /// Tamaño del material autorizado, en bytes.
    pub tamano_bytes: u64,
}

/// El sobre exacto que el adaptador recibe al enviar: todo lo
/// autorizado y declarado, nada más. No contiene la cuenta de
/// destino, ni credenciales, ni material fuera del plan. Es el
/// único argumento de [`AdaptadorTransporte::enviar`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SobreTransporte {
    /// Operación de autorización enlazada (`op-…` de SAI-033).
    pub operacion_id: String,
    /// Trabajo declarado.
    pub trabajo_id: String,
    /// Modo de la petición preparada, nombre estable.
    pub modo: String,
    /// Catálogo aplicado al preparar (identificador y versión).
    pub catalogo_id: String,
    /// Versión del catálogo aplicado.
    pub catalogo_version: u32,
    /// Resolución objetivo (ancho en píxeles).
    pub resolucion_ancho: u32,
    /// Resolución objetivo (alto en píxeles).
    pub resolucion_alto: u32,
    /// Fotogramas de la fuente declarada.
    pub fotogramas_fuente: u64,
    /// Ritmo de la fuente declarada.
    pub ritmo_fuente: Ritmo,
    /// Fotogramas resultantes tras el ajuste del plan.
    pub fotogramas_resultantes: u64,
    /// Segundos resultantes (numerador de la fracción exacta).
    pub segundos_resultantes_numerador: u64,
    /// Segundos resultantes (denominador de la fracción exacta).
    pub segundos_resultantes_denominador: u64,
    /// Referencias de movimiento declaradas y autorizadas.
    pub referencias_movimiento: Vec<RefMovimientoSobre>,
    /// Referencias de aspecto declaradas y autorizadas, con su rol.
    pub referencias_aspecto: Vec<RefAspectoSobre>,
    /// Etiqueta del fotograma inicial pedido, si lo hay.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fotograma_inicial: Option<String>,
    /// Etiqueta del fotograma final pedido, si lo hay.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fotograma_final: Option<String>,
    /// Identidad declarada del prompt cotizado (nunca su texto).
    pub prompt_id: String,
    /// Calidad final cotizada, etiqueta declarada.
    pub calidad_final: String,
    /// Importe reservado en la autorización, con su unidad exacta.
    pub importe_reservado: Importe,
}

/// Consulta al adaptador sobre el estado/resultado de un envío.
/// Lleva solo los dos identificadores enlaces: la operación local
/// y el identificador que el adaptador devolvió al aceptar.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ConsultaTransporte {
    /// Operación de autorización consultada.
    pub operacion_id: String,
    /// Identificador de trabajo del adaptador, si lo devolvió.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proveedor_id: Option<String>,
}

/// El material que el adaptador entrega cuando el trabajo está
/// listo: de dónde sale la toma recibida y la respuesta del
/// proveedor que la concilia en el libro. La fuente es opcional en
/// el tipo porque un proveedor puede confirmar sin entregar
/// material en este contrato; el trámite se detiene si falta.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ResultadoTransporte {
    /// Identificador de trabajo del adaptador.
    pub proveedor_id: String,
    /// Respuesta del proveedor sobre la operación (para conciliar).
    pub respuesta: RespuestaProveedor,
    /// Ruta local del material entregado, si lo hubo.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fuente: Option<PathBuf>,
}

/// Respuesta inmediata del adaptador a un envío.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ResultadoEnvioTransporte {
    /// Aceptó y confirmó en la misma llamada, con su respuesta.
    Confirmada(RespuestaProveedor),
    /// Aceptó sin respuesta al cliente (timeout tras aceptar): el
    /// trabajo existe en el proveedor pero su resultado solo puede
    /// saberse consultando/conciliando.
    TimeoutTrasAceptar {
        /// Identificador de trabajo devuelto al aceptar.
        proveedor_id: String,
        /// Respuesta tardía que una consulta posterior entregará.
        respuesta_tardia: RespuestaProveedor,
    },
    /// Aceptó y el resultado estará listo tras más consultas:
    /// poleo normal, no una caída.
    Pendiente {
        /// Identificador de trabajo devuelto al aceptar.
        proveedor_id: String,
        /// Consultas hasta que el resultado esté listo.
        consultas_hasta_listo: u32,
    },
    /// Rechazó antes de aceptar: ningún trabajo queda registrado
    /// y la reserva sigue siendo reintentable en el libro.
    RechazadaPrevia,
}

/// Estado que el adaptador devuelve al consultar un trabajo.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EstadoConsultaTransporte {
    /// Aún sin resultado; quedan consultas hasta que esté listo.
    Pendiente {
        /// Consultas restantes hasta el resultado.
        consultas_restantes: u32,
    },
    /// Resultado listo, con la material y la respuesta.
    Lista(ResultadoTransporte),
    /// El adaptador no conoce ese trabajo (p. ej. un simulador
    /// nuevo tras un reinicio): no se inventa ningún estado.
    NoEncontrada,
}

/// La única integración de envío/consulta con un proveedor que
/// este incremento concede: un seam local con dos operaciones.
/// Cualquier adaptador futuro (red real o no) se sustituye tras
/// este trait sin tocar el trámite ni el libro de autorización,
/// y hereda el mismo contrato sobre el sobre y la consulta.
pub trait AdaptadorTransporte {
    /// Envía el sobre ya autorizado (cargas las referencias y
    /// solicita la generación en una sola operación del contrato).
    /// Solo debe llamarse con permiso, credenciales declaradas y
    /// autorización vigente: el trámite lo garantiza y lo prueba.
    fn enviar(&mut self, sobre: &SobreTransporte) -> ResultadoEnvioTransporte;
    /// Consulta el estado/resultado de un trabajo aceptado.
    fn consultar(&mut self, consulta: &ConsultaTransporte) -> EstadoConsultaTransporte;
    /// Si el proveedor declara clave de idempotencia para el
    /// envío. Declararla ausente no cambia el cortafuegos: una
    /// caída tras el envío exige conciliación en cualquier caso.
    fn idempotencia_declarada(&self) -> bool;
}

/// Respuesta programada del simulador para el próximo envío.
/// Cerrado por defecto, como el doble de SAI-033: sin programar,
/// rechaza antes de aceptar y no registra trabajo alguno.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RespuestaProgramadaTransporte {
    /// Acepta, confirma en la misma llamada y entrega el resultado
    /// programado al consultar.
    ExitoInmediato,
    /// Acepta sin responder al cliente (timeout tras aceptar); el
    /// resultado está listo para la primera consulta.
    TimeoutTrasAceptar,
    /// Acepta y el resultado está listo tras N consultas
    /// (`consultas_hasta_listo` devuelve `Pendiente` antes).
    Pendiente {
        /// Consultas necesarias hasta que el resultado esté listo.
        consultas_hasta_listo: u32,
    },
    /// Rechaza antes de aceptar: no queda trabajo registrado.
    RechazoPrevio,
}

/// Un envío que el simulador aceptó: el sobre exacto recibido y el
/// identificador de trabajo devuelto. Es la prueba de qué salió
/// realmente hacia el adaptador (y de qué no salió).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EnvioTransporteRegistrado {
    /// Identificador de trabajo del simulador (`sim-<op>-<n>`).
    pub proveedor_id: String,
    /// El sobre exacto recibido en `enviar`.
    pub sobre: SobreTransporte,
}

#[derive(Clone, Debug)]
struct TrabajoSimulado {
    proveedor_id: String,
    respuesta: RespuestaProveedor,
    consultas_restantes: u32,
    fuente: Option<PathBuf>,
}

/// Simulador de transporte en proceso: la implementación por
/// defecto del seam y el doble de las pruebas contractuales.
/// Cuenta cargas y generaciones por separado (cada `enviar`
/// recibido es una carga de referencias más una solicitud de
/// generación), guarda cada sobre aceptado y responde según lo
/// programado. Sin respuesta programada rechaza antes de aceptar,
/// y sin idempotencia declarada (por defecto) una caída tras el
/// envío solo se resuelve conciliando, nunca reenviando.
#[derive(Clone, Debug, Default)]
#[allow(dead_code)]
pub struct SimuladorTransporte {
    programadas: VecDeque<RespuestaProgramadaTransporte>,
    resultado_para_proximo_envio: Option<PathBuf>,
    envios: Vec<EnvioTransporteRegistrado>,
    trabajos: Vec<TrabajoSimulado>,
    cargas: usize,
    generaciones: usize,
    consultas: usize,
    idempotencia: bool,
}
#[allow(dead_code)]
impl SimuladorTransporte {
    /// Un simulador sin respuestas programadas, sin resultado y
    /// sin clave de idempotencia declarada.
    pub fn nuevo() -> Self {
        Self::default()
    }
    /// Programa la respuesta del próximo envío.
    pub fn programar(&mut self, respuesta: RespuestaProgramadaTransporte) {
        self.programadas.push_back(respuesta);
    }
    /// Declara el material local que el próximo envío aceptado
    /// entregará como resultado al consultar (una fixture
    /// sintética creada por quien prueba).
    pub fn resultado_para_proximo_envio(&mut self, fuente: impl Into<PathBuf>) {
        self.resultado_para_proximo_envio = Some(fuente.into());
    }
    /// Declara si el proveedor simulado posee clave de idempotencia.
    pub fn declarar_idempotencia(&mut self, declarada: bool) {
        self.idempotencia = declarada;
    }
    /// Llamadas de carga recibidas (cada `enviar` cuenta una).
    pub fn cargas(&self) -> usize {
        self.cargas
    }
    /// Generaciones solicitadas (cada `enviar` cuenta una).
    pub fn generaciones(&self) -> usize {
        self.generaciones
    }
    /// Consultas recibidas.
    pub fn consultas(&self) -> usize {
        self.consultas
    }
    /// Envíos aceptados, con el sobre exacto de cada uno.
    pub fn envios(&self) -> &[EnvioTransporteRegistrado] {
        &self.envios
    }
    fn aceptar(
        &mut self,
        sobre: &SobreTransporte,
        consultas_restantes: u32,
    ) -> (String, RespuestaProveedor) {
        // La misma fórmula de SAI-033 por operación aceptada, para
        // que la traducción al libro coincida en el respuesta_id.
        let n = self
            .envios
            .iter()
            .filter(|e| e.sobre.operacion_id == sobre.operacion_id)
            .count()
            + 1;
        let proveedor_id = format!("sim-{}-{n}", sobre.operacion_id);
        let respuesta = RespuestaProveedor {
            respuesta_id: format!("fake-{}-{n}", sobre.operacion_id),
            operacion_id: sobre.operacion_id.clone(),
            resultado: crate::autorizacion::ResultadoProveedor::Confirmada,
        };
        self.envios.push(EnvioTransporteRegistrado {
            proveedor_id: proveedor_id.clone(),
            sobre: sobre.clone(),
        });
        self.trabajos.push(TrabajoSimulado {
            proveedor_id: proveedor_id.clone(),
            respuesta: respuesta.clone(),
            consultas_restantes,
            fuente: self.resultado_para_proximo_envio.take(),
        });
        (proveedor_id, respuesta)
    }
}
impl AdaptadorTransporte for SimuladorTransporte {
    fn enviar(&mut self, sobre: &SobreTransporte) -> ResultadoEnvioTransporte {
        self.cargas += 1;
        self.generaciones += 1;
        match self
            .programadas
            .pop_front()
            .unwrap_or(RespuestaProgramadaTransporte::RechazoPrevio)
        {
            RespuestaProgramadaTransporte::RechazoPrevio => {
                ResultadoEnvioTransporte::RechazadaPrevia
            }
            RespuestaProgramadaTransporte::ExitoInmediato => {
                let (_, respuesta) = self.aceptar(sobre, 0);
                ResultadoEnvioTransporte::Confirmada(respuesta)
            }
            RespuestaProgramadaTransporte::TimeoutTrasAceptar => {
                let (proveedor_id, respuesta) = self.aceptar(sobre, 0);
                ResultadoEnvioTransporte::TimeoutTrasAceptar {
                    proveedor_id,
                    respuesta_tardia: respuesta,
                }
            }
            RespuestaProgramadaTransporte::Pendiente {
                consultas_hasta_listo,
            } => {
                let (proveedor_id, _) = self.aceptar(sobre, consultas_hasta_listo);
                ResultadoEnvioTransporte::Pendiente {
                    proveedor_id,
                    consultas_hasta_listo,
                }
            }
        }
    }
    fn consultar(&mut self, consulta: &ConsultaTransporte) -> EstadoConsultaTransporte {
        self.consultas += 1;
        let trabajo = self.trabajos.iter_mut().find(|t| {
            consulta.proveedor_id.as_deref() == Some(t.proveedor_id.as_str())
                || (consulta.proveedor_id.is_none()
                    && t.respuesta.operacion_id == consulta.operacion_id)
        });
        let Some(trabajo) = trabajo else {
            return EstadoConsultaTransporte::NoEncontrada;
        };
        if trabajo.consultas_restantes > 0 {
            trabajo.consultas_restantes -= 1;
            return EstadoConsultaTransporte::Pendiente {
                consultas_restantes: trabajo.consultas_restantes,
            };
        }
        EstadoConsultaTransporte::Lista(ResultadoTransporte {
            proveedor_id: trabajo.proveedor_id.clone(),
            respuesta: trabajo.respuesta.clone(),
            fuente: trabajo.fuente.clone(),
        })
    }
    fn idempotencia_declarada(&self) -> bool {
        self.idempotencia
    }
}

/// Un material declarado para la autorización: identificador, hash
/// Blake3 y tamaño (los bytes nunca salen), más su clasificación
/// frente a la revelación de SAI-029. El guardián del trámite usa
/// esa clasificación tal cual: `Reveladora` no sale nunca;
/// `SinClasificar` sale marcada para revisión en el informe.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MaterialDeclarado {
    /// Identificador declarado del material (debe coincidir con una
    /// referencia del plan).
    pub identificador: String,
    /// Hash Blake3 del material (64 hex minúsculas).
    pub blake3_hex: String,
    /// Tamaño del material en bytes.
    pub tamano_bytes: u64,
    /// Clasificación frente a la revelación (SAI-029).
    #[serde(default)]
    pub clasificacion: Clasificacion,
}
impl MaterialDeclarado {
    /// El mismo material como material autorizado de SAI-033 (sin
    /// la clasificación, que es del guardián y no de la identidad).
    pub fn autorizado(&self) -> MaterialAutorizado {
        MaterialAutorizado {
            identificador: self.identificador.clone(),
            blake3_hex: self.blake3_hex.clone(),
            tamano_bytes: self.tamano_bytes,
        }
    }
}

/// Todas las entradas declaradas de un trámite. Nada se lee de
/// ficheros ni se infiere: catálogo y solicitud de `peticion`,
/// oferta y solicitud de comparación de `presupuesto`, parámetros
/// de la intención de `autorizacion`, banderas de permiso y
/// credenciales (nunca valores), materiales con su clasificación
/// de estilo, y la guía/destino de `recibida`.
#[derive(Clone, Debug)]
pub struct EntradasTramite {
    /// Cliente que ejecuta el trámite (también el de la autorización).
    pub cliente_id: String,
    /// Fecha inyectada del trámite (`AAAA-MM-DD`); nunca el reloj.
    pub fecha: String,
    /// Catálogo de proveedor contra el que se prepara.
    pub catalogo: CatalogoProveedor,
    /// Solicitud de preparación.
    pub solicitud: Solicitud,
    /// Fecha de referencia de la preparación.
    pub fecha_referencia: String,
    /// Oferta de presupuesto a cotejar.
    pub oferta: OfertaPresupuesto,
    /// Solicitud de comparación (su identidad actual se cruza
    /// además contra el plan antes de comparar).
    pub comparacion: SolicitudComparacion,
    /// Fecha de evaluación de la oferta.
    pub fecha_evaluacion: String,
    /// Revisión base declarada (como dato, igual que en SAI-033).
    pub base_revision: String,
    /// Materiales declarados, uno por referencia del plan.
    pub materiales: Vec<MaterialDeclarado>,
    /// Importe exacto a reservar, con unidad.
    pub importe: Importe,
    /// Cuenta de destino como identificador opaco (nunca credencial).
    pub cuenta_destino_id: String,
    /// Ventana de vigencia de la intención.
    pub vigencia: Vigencia,
    /// Permiso de envío del perfil (idéntico al de la intención).
    pub permiso_envio: bool,
    /// Si hay credenciales declaradas para un adaptador real. Es
    /// una bandera: el valor de una credencial nunca entra aquí.
    pub credenciales_declaradas: bool,
    /// Guía contra la que se importa y compara la recepción.
    pub guia: GuideRef,
    /// Directorio nuevo donde `recibida` registrará la toma.
    pub destino_recibida: PathBuf,
    /// Procedencia declarada de la toma recibida.
    pub procedencia: DeclaredProvenance,
}
impl EntradasTramite {
    fn intencion(&self) -> IdentidadIntencion {
        IdentidadIntencion {
            trabajo_id: self.oferta.trabajo_id.clone(),
            base_revision: self.base_revision.clone(),
            identidad_cotizada: self.oferta.identidad.clone(),
            materiales: self
                .materiales
                .iter()
                .map(MaterialDeclarado::autorizado)
                .collect(),
            importe: self.importe.clone(),
            cuenta_destino_id: self.cuenta_destino_id.clone(),
            vigencia: self.vigencia.clone(),
            permiso_envio: self.permiso_envio,
        }
    }
    fn validar(&self) -> Result<(), TramiteError> {
        if !identificador_valido(&self.cliente_id) {
            return Err(TramiteError::con_ruta(
                INVALID_ARGUMENT,
                "El identificador del cliente está vacío o contiene espacios",
                "cliente_id".to_string(),
            ));
        }
        for (campo, valor) in [
            ("fecha", &self.fecha),
            ("fecha_referencia", &self.fecha_referencia),
            ("fecha_evaluacion", &self.fecha_evaluacion),
        ] {
            if !fecha_valida(valor) {
                return Err(TramiteError::con_ruta(
                    INVALID_ARGUMENT,
                    format!("La fecha {campo} «{valor}» no tiene la forma AAAAA-MM-DD"),
                    campo.to_string(),
                ));
            }
        }
        if self.materiales.is_empty() {
            return Err(TramiteError::con_ruta(
                INVALID_ARGUMENT,
                "El trámite no declara ningún material autorizado",
                "materiales".to_string(),
            ));
        }
        for (i, material) in self.materiales.iter().enumerate() {
            if !identificador_valido(&material.identificador) || !hash_valido(&material.blake3_hex)
            {
                return Err(TramiteError::con_ruta(
                    INVALID_ARGUMENT,
                    "Un material está vacío o su hash no son 64 hex minúsculas",
                    format!("materiales[{i}]"),
                ));
            }
        }
        Ok(())
    }
}

/// Comprobante atribuible de una certificación externa: quién la
/// ejecutó fuera, cuándo, qué se ejecutó y la huella del artefacto
/// que lo prueba. Sin los cuatro datos no hay registro posible.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[allow(dead_code)]
pub struct ComprobanteAtribuible {
    /// Quién ejecutó realmente lo certificado.
    pub quien: String,
    /// Cuándo (`AAAA-MM-DD` inyectado).
    pub fecha: String,
    /// Qué se ejecutó realmente (texto breve declarado).
    pub que_se_ejecuto: String,
    /// Huella Blake3 del comprobante adjunto (64 hex minúsculas).
    pub huella_blake3: String,
}

/// Autorización independiente de la del trabajo para certificar la
/// capacidad remota: la concede otra parte que no es el cliente
/// que tramitó esta ejecución.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[allow(dead_code)]
pub struct AutorizacionIndependiente {
    /// Quién autoriza la certificación (distinto del cliente).
    pub quien: String,
    /// Cuándo (`AAAA-MM-DD` inyectado).
    pub fecha: String,
    /// Alcance declarado de la autorización (texto breve).
    pub alcance: String,
}

/// Petición de registro de una certificación externa. Ambos
/// componentes son obligatorios: la ausencia de cualquiera se
/// rechaza con su código y la capacidad queda sin verificar.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[allow(dead_code)]
pub struct CertificacionExterna {
    /// Comprobante atribuible, si lo hay.
    pub comprobante: Option<ComprobanteAtribuible>,
    /// Autorización independiente, si la hay.
    pub autorizacion_independiente: Option<AutorizacionIndependiente>,
}

/// La certificación registrada en el informe: solo los datos
/// atribuibles (quién/cuándo/huella de ambas partes), nunca
/// secretos, y sin convertir la ejecución simulada en real.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CertificacionRegistrada {
    /// Quién ejecutó lo certificado fuera.
    pub comprobante_quien: String,
    /// Cuándo se ejecutó.
    pub comprobante_fecha: String,
    /// Huella Blake3 del comprobante.
    pub comprobante_huella_blake3: String,
    /// Quién autorizó la certificación de forma independiente.
    pub autorizante_quien: String,
    /// Cuándo se autorizó.
    pub autorizante_fecha: String,
}

/// Resumen del primer desvío mecánico de `recibida`, en ambas
/// escalas, tal como entra en el informe del trámite.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PrimerDesvioResumen {
    /// Clase mecánica (`inicio_desplazado`, `desfase_temporal`, …).
    pub kind: String,
    /// Fotograma de la guía del primer desvío.
    pub guide_frame: u32,
    /// Segundo de la guía en ese fotograma.
    pub guide_seconds: f64,
    /// Fotograma recibido en ese instante, en su escala.
    pub received_frame: u32,
    /// Segundo recibido en su propia escala.
    pub received_seconds: f64,
    /// Deriva esperada en ese instante (guía − recibido).
    pub drift_frames: i64,
}

/// Fase inicial: ningún tramo ha corrido.
pub const FASE_INICIAL: &str = "inicial";
/// Preparación compatible lista para evaluar el presupuesto.
pub const FASE_PREPARADA: &str = "preparada";
/// Detenida en preparación (veredicto no compatible).
pub const FASE_DETENIDA_PREPARACION: &str = "detenida_preparacion";
/// Presupuesto vigente listo para autorizar.
pub const FASE_PRESUPUESTO_OK: &str = "presupuesto_ok";
/// Detenida en presupuesto (oferta inválida o caducada).
pub const FASE_DETENIDA_PRESUPUESTO: &str = "detenida_presupuesto";
/// Materiales verificados y reserva hecha en el libro.
pub const FASE_AUTORIZADA: &str = "autorizada";
/// Detenida por el guardián/materiales antes de autorizar.
pub const FASE_DETENIDA_GUARDIAN: &str = "detenida_guardian";
/// Detenida al autorizar (vigencia, saldo, estado incierto…).
pub const FASE_DETENIDA_AUTORIZACION: &str = "detenida_autorizacion";
/// Enviada y confirmada por el adaptador en la misma llamada.
pub const FASE_ENVIADA_CONFIRMADA: &str = "enviada_confirmada";
/// Enviada sin respuesta (timeout): exige conciliación explícita.
pub const FASE_ENVIADA_INCIERTA: &str = "enviada_incierta_exige_conciliacion";
/// Enviada y pendiente de poleo normal del resultado.
pub const FASE_ENVIADA_PENDIENTE: &str = "enviada_esperando_consulta";
/// El adaptador rechazó antes de aceptar: reintentable.
pub const FASE_ENVIADA_RECHAZADA_PREVIA: &str = "enviada_rechazada_previa";
/// Detenida en el envío (sin permiso, sin credenciales, vigencia).
pub const FASE_DETENIDA_ENVIO: &str = "detenida_envio";
/// Consultando: el resultado aún no está listo.
pub const FASE_CONSULTANDO: &str = "consultando_pendiente";
/// Detenida en la consulta (sin registro en el adaptador, etc.).
pub const FASE_DETENIDA_CONSULTA: &str = "detenida_consulta";
/// Conciliada explícitamente en el libro; falta recibir.
pub const FASE_CONCILIADA: &str = "conciliada";
/// Recorrido completo: recibida importada y comparada.
pub const FASE_COMPARADA: &str = "comparada";

/// Estado persistido del trámite (`tramite.json`): lo que sobrevive
/// a un reinicio. Enlaza operación, proveedor, sobre y recepción;
/// las rutas locales de guía/fuente/destino quedan solo aquí (el
/// informe público lleva nombres e identidades, no rutas).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EstadoPersistido {
    /// Esquema del estado.
    pub schema: String,
    /// Id base determinista de la intención (de SAI-033).
    pub operacion_base_id: String,
    /// Id de la generación autorizada, si ya se autorizó.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub operacion_id: Option<String>,
    /// Identificador de trabajo del adaptador, si aceptó un envío.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proveedor_id: Option<String>,
    /// Respuesta del proveedor aplicada o pendiente de conciliar.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub respuesta_id: Option<String>,
    /// Fase actual del trámite (constantes `FASE_*`).
    pub fase: String,
    /// Código del motivo de detención, si está detenido.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub motivo_detenido: Option<String>,
    /// Cliente que tramita.
    pub cliente_id: String,
    /// Fecha inyectada del trámite.
    pub fecha: String,
    /// Trabajo declarado.
    pub trabajo_id: String,
    /// Catálogo aplicado al preparar (identificador declarado).
    pub catalogo_id: String,
    /// Veredicto de la preparación, si ya se preparó.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub veredicto: Option<String>,
    /// Motivos de la preparación, si los hubo.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub motivos_preparacion: Vec<String>,
    /// Oferta cotejada (identificador y versión).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub oferta_id: Option<String>,
    /// Versión de la oferta cotejada.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub oferta_version: Option<u32>,
    /// Si la oferta siguió vigente al evaluar.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub oferta_valida: Option<bool>,
    /// Códigos de invalidación de la oferta, si los hubo.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub motivos_presupuesto: Vec<String>,
    /// Escenario elegido en la comparación.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub escenario_elegido: Option<String>,
    /// Máximo adicional cotizado del escenario elegido, si se cerró.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub maximo_adicional_elegido: Option<Importe>,
    /// Importe reservado en el libro, si se autorizó.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub importe_reservado: Option<Importe>,
    /// Huella opaca de la cuenta (nunca el valor).
    pub cuenta_destino_ref: String,
    /// El sobre exacto enviado (o a enviar), si ya se construyó.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sobre: Option<SobreTransporte>,
    /// Referencias sin clasificar frente a la revelación.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub referencias_sin_clasificar: Vec<String>,
    /// Cargas registradas en el adaptador por este trámite.
    pub cargas_transporte: u64,
    /// Generaciones registradas en el adaptador por este trámite.
    pub generaciones_transporte: u64,
    /// Consultas registradas en el adaptador por este trámite.
    pub consultas_transporte: u64,
    /// Llamadas reales al `ProveedorFalso` espejo del libro.
    pub llamadas_espejo_libro: u64,
    /// Si el adaptador declaró clave de idempotencia al enviar.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub idempotencia_proveedor_declarada: Option<bool>,
    /// Ruta local del material entregado, si ya está listo (solo
    /// estado local; el informe no lleva rutas).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fuente_resultado: Option<String>,
    /// Identidad propia de la toma recibida registrada.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recibida_identity: Option<String>,
    /// Huella Blake3 de la toma recibida.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recibida_blake3: Option<String>,
    /// Fotogramas contados de la toma recibida.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recibida_frames: Option<u32>,
    /// Identidad de la guía enlazada al importar.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub guide_identity: Option<String>,
    /// Primer desvío mecánico, si la comparación lo localizó.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub primer_desvio: Option<PrimerDesvioResumen>,
    /// Estado del comparador (`pendiente_inspeccion`, …).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub estado_comparador: Option<String>,
    /// Naturaleza de la ejecución (nombre estable).
    pub naturaleza: String,
    /// Capacidad remota (nombre estable).
    pub capacidad_remota: String,
    /// Certificación externa registrada, si la hubo.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub certificacion: Option<CertificacionRegistrada>,
    /// Ruta local de la guía (solo estado local de recuperación).
    pub guia_clip: String,
    /// Ruta local del manifiesto de la guía, si lo hubo.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub guia_manifest: Option<String>,
    /// Destino local del registro de la recibida.
    pub destino_recibida: String,
    /// Origen declarado de la procedencia.
    pub procedencia_origin: String,
    /// Quién declaró la procedencia.
    pub procedencia_declared_by: String,
}

/// Tramo de preparación en el informe.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TramoPreparacion {
    /// Catálogo aplicado (identificador).
    pub catalogo_id: String,
    /// Veredicto (`compatible`, `incompatible`, `sin_verificar`), si hubo.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub veredicto: Option<String>,
    /// Motivos nombrados, si los hubo.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub motivos: Vec<String>,
    /// Efectos declarados de la preparación (siempre cero por SAI-031;
    /// se leen del plan cuando existe y si no se declaran cero aquí
    /// porque preparar no ha llamado a nada todavía).
    pub efectos_cargas: u64,
    /// Generaciones declaradas por la preparación: siempre cero.
    pub efectos_generaciones: u64,
}

/// Tramo de presupuesto en el informe.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TramoPresupuesto {
    /// Oferta cotejada (identificador), si la hubo.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub oferta_id: Option<String>,
    /// Si la oferta sigue vigente para esta identidad.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub oferta_valida: Option<bool>,
    /// Códigos de invalidación exactos, si los hubo.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub motivos_invalidacion: Vec<String>,
    /// Escenario elegido de la comparación.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub escenario_elegido: Option<String>,
    /// Máximo adicional cotizado del escenario elegido (cotización
    /// simulada en su unidad declarada, jamás un cargo real).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub maximo_adicional_elegido: Option<Importe>,
    /// El importe se nombra siempre cotización/reserva simulada.
    pub naturaleza_importe: String,
}

/// Tramo de autorización en el informe (sin la cuenta en claro).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TramoAutorizacion {
    /// Operación autorizada (`op-…`), si la hubo.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub operacion_id: Option<String>,
    /// Id base de la intención.
    pub operacion_base_id: String,
    /// Importe reservado, si se autorizó.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub importe_reservado: Option<Importe>,
    /// Huella opaca de la cuenta de destino.
    pub cuenta_destino_ref: String,
}

/// Informe completo del trámite. Cada tramo deja sus
/// identificadores enlazados; `naturaleza_ejecucion` y
/// `capacidad_remota` se declaran siempre y ningún campo convierte
/// un pase simulado en certificación de un proveedor real.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct InformeTramite {
    /// Esquema del informe.
    pub schema: String,
    /// Naturaleza de esta ejecución: en este incremento, siempre
    /// `contrato_simulado`.
    pub naturaleza_ejecucion: NaturalezaEjecucion,
    /// Capacidad remota: `sin_verificar` salvo certificación
    /// externa registrada con comprobante y autorización independiente.
    pub capacidad_remota: CapacidadRemota,
    /// Si el adaptador ejercitado es el simulador en proceso.
    pub adaptador_es_simulador: bool,
    /// Fase actual del trámite.
    pub fase: String,
    /// Código del motivo de detención, si está detenido.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub motivo_detenido: Option<String>,
    /// Trabajo del trámite.
    pub trabajo_id: String,
    /// Tramo de preparación.
    pub preparacion: TramoPreparacion,
    /// Tramo de presupuesto.
    pub presupuesto: TramoPresupuesto,
    /// Tramo de autorización.
    pub autorizacion: TramoAutorizacion,
    /// Identificador de trabajo del adaptador, si aceptó un envío.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proveedor_id: Option<String>,
    /// Respuesta del proveedor enlazada, si la hubo.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub respuesta_id: Option<String>,
    /// Si el proveedor declaró clave de idempotencia al enviar.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub idempotencia_proveedor_declarada: Option<bool>,
    /// Si la fase actual exige conciliación antes de cualquier reintento.
    pub exige_conciliacion: bool,
    /// El sobre exacto entregado al adaptador, si se envió.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sobre_enviado: Option<SobreTransporte>,
    /// Referencias que salieron sin clasificar frente a la revelación.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub referencias_sin_clasificar: Vec<String>,
    /// Cargas registradas en el adaptador por este trámite.
    pub cargas_transporte: u64,
    /// Generaciones registradas en el adaptador por este trámite.
    pub generaciones_transporte: u64,
    /// Consultas registradas en el adaptador por este trámite.
    pub consultas_transporte: u64,
    /// Llamadas reales al doble espejo del libro de autorización.
    pub llamadas_espejo_libro: u64,
    /// Identidad propia de la toma recibida, tras importar.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recibida_identity: Option<String>,
    /// Huella Blake3 de la toma recibida, tras importar.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recibida_blake3: Option<String>,
    /// Primer desvío mecánico contra la guía, si lo hubo.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub primer_desvio: Option<PrimerDesvioResumen>,
    /// Estado del comparador, tras comparar.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub estado_comparador: Option<String>,
    /// La certificación externa registrada, si la hubo.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub certificacion: Option<CertificacionRegistrada>,
}

/// Un trámite en curso: el estado persistido, las entradas
/// declaradas en memoria y el plan ya preparado si lo hubo.
/// Tras `abrir`, las entradas no están en memoria y solo los
/// pasos que no las necesitan (informe, consultar, recibir,
/// certificar) pueden continuar; preparar/autorizar/enviar desde
/// cero exigen las entradas de `nuevo`.
#[derive(Clone, Debug)]
pub struct Tramite {
    directorio: PathBuf,
    estado: EstadoPersistido,
    entradas: Option<EntradasTramite>,
    plan: Option<PlanPeticion>,
    #[allow(dead_code)]
    comparacion: Option<InformeComparacion>,
}
impl Tramite {
    /// Crea un trámite nuevo en `directorio` (que no debe
    /// contener ya un `tramite.json`). Persiste la fase inicial con
    /// el id base derivado de la intención exacta.
    pub fn nuevo(
        directorio: impl Into<PathBuf>,
        entradas: EntradasTramite,
    ) -> Result<Self, TramiteError> {
        entradas.validar()?;
        let directorio = directorio.into();
        std::fs::create_dir_all(&directorio).map_err(|e| {
            TramiteError::con_ruta(
                ALMACEN_INVALIDO,
                format!("No se pudo crear el directorio de estado declarado: {e}"),
                directorio.display().to_string(),
            )
        })?;
        if directorio.join(FICHERO_ESTADO).exists() {
            return Err(TramiteError::con_ruta(
                DESTINATION_EXISTS,
                format!(
                    "El directorio {} ya contiene un trámite y no se toca",
                    directorio.display()
                ),
                directorio.display().to_string(),
            ));
        }
        let intencion = entradas.intencion();
        let estado = EstadoPersistido {
            schema: SCHEMA_ESTADO.to_string(),
            operacion_base_id: crate::autorizacion::operacion_id_para(&intencion),
            operacion_id: None,
            proveedor_id: None,
            respuesta_id: None,
            fase: FASE_INICIAL.to_string(),
            motivo_detenido: None,
            cliente_id: entradas.cliente_id.clone(),
            fecha: entradas.fecha.clone(),
            trabajo_id: entradas.oferta.trabajo_id.clone(),
            catalogo_id: entradas.catalogo.id.clone(),
            veredicto: None,
            motivos_preparacion: Vec::new(),
            oferta_id: None,
            oferta_version: None,
            oferta_valida: None,
            motivos_presupuesto: Vec::new(),
            escenario_elegido: None,
            maximo_adicional_elegido: None,
            importe_reservado: None,
            cuenta_destino_ref: huella_opaca(&entradas.cuenta_destino_id),
            sobre: None,
            referencias_sin_clasificar: Vec::new(),
            cargas_transporte: 0,
            generaciones_transporte: 0,
            consultas_transporte: 0,
            llamadas_espejo_libro: 0,
            idempotencia_proveedor_declarada: None,
            fuente_resultado: None,
            recibida_identity: None,
            recibida_blake3: None,
            recibida_frames: None,
            guide_identity: None,
            primer_desvio: None,
            estado_comparador: None,
            naturaleza: NaturalezaEjecucion::ContratoSimulado.nombre().to_string(),
            capacidad_remota: CapacidadRemota::SinVerificar.nombre().to_string(),
            certificacion: None,
            guia_clip: entradas.guia.clip.display().to_string(),
            guia_manifest: entradas
                .guia
                .manifest
                .as_ref()
                .map(|p| p.display().to_string()),
            destino_recibida: entradas.destino_recibida.display().to_string(),
            procedencia_origin: entradas.procedencia.origin.clone(),
            procedencia_declared_by: entradas.procedencia.declared_by.clone(),
        };
        let tramite = Self {
            directorio,
            estado,
            entradas: Some(entradas),
            plan: None,
            comparacion: None,
        };
        tramite.persistir()?;
        Ok(tramite)
    }

    /// Reabre un trámite persistido: recupera identidad, fase,
    /// sobre enviado y recepción registrada hasta el momento. Sin
    /// entradas en memoria (ver la nota del tipo).
    pub fn abrir(directorio: impl Into<PathBuf>) -> Result<Self, TramiteError> {
        let directorio = directorio.into();
        let ruta = directorio.join(FICHERO_ESTADO);
        let texto = std::fs::read_to_string(&ruta).map_err(|e| {
            TramiteError::con_ruta(
                ALMACEN_INVALIDO,
                format!("No se pudo leer el trámite local «{}»: {e}", ruta.display()),
                ruta.display().to_string(),
            )
        })?;
        let estado: EstadoPersistido = serde_json::from_str(&texto).map_err(|e| {
            TramiteError::con_ruta(
                ALMACEN_INVALIDO,
                format!("El trámite local no cumple el contrato: {e}"),
                ruta.display().to_string(),
            )
        })?;
        if estado.schema != SCHEMA_ESTADO {
            return Err(TramiteError::con_ruta(
                ALMACEN_INVALIDO,
                format!(
                    "El esquema del trámite es «{}», no «{SCHEMA_ESTADO}»",
                    estado.schema
                ),
                ruta.display().to_string(),
            ));
        }
        Ok(Self {
            directorio,
            estado,
            entradas: None,
            plan: None,
            comparacion: None,
        })
    }

    /// Ruta del fichero de estado del trámite.
    pub fn ruta_estado(&self) -> PathBuf {
        self.directorio.join(FICHERO_ESTADO)
    }

    /// El estado persistido tal como está ahora.
    #[allow(dead_code)]
    pub fn estado(&self) -> &EstadoPersistido {
        &self.estado
    }

    fn persistir(&self) -> Result<(), TramiteError> {
        use std::io::Write;
        let temporal = self.directorio.join("tramite.json.tmp");
        let texto = serde_json::to_string_pretty(&self.estado).map_err(|e| {
            TramiteError::new(ALMACEN_INVALIDO, format!("El trámite no serializa: {e}"))
        })?;
        let escritura = (|| -> std::io::Result<()> {
            let mut fichero = std::fs::File::create(&temporal)?;
            fichero.write_all(texto.as_bytes())?;
            fichero.sync_all()?;
            std::fs::rename(&temporal, self.ruta_estado())
        })();
        escritura.map_err(|e| {
            TramiteError::con_ruta(
                ALMACEN_INVALIDO,
                format!("No se pudo persistir el trámite local: {e}"),
                self.directorio.display().to_string(),
            )
        })
    }

    fn entradas(&self) -> Result<&EntradasTramite, TramiteError> {
        self.entradas.as_ref().ok_or_else(|| {
            TramiteError::new(
                TRANSICION_INVALIDA,
                "Este trámite se reabrió sin entradas en memoria: redecláralas con Tramite::nuevo en un directorio nuevo para repetir los tramos de preparación",
            )
        })
    }

    fn exigir_fase(&self, fases: &[&str], paso: &str) -> Result<(), TramiteError> {
        if fases.contains(&self.estado.fase.as_str()) {
            Ok(())
        } else {
            Err(TramiteError::new(
                TRANSICION_INVALIDA,
                format!(
                    "El paso {paso} no puede correr desde la fase «{}» (esperaba {})",
                    self.estado.fase,
                    fases.join(" o ")
                ),
            ))
        }
    }

    fn detener(
        &mut self,
        fase: &'static str,
        motivo: String,
    ) -> Result<InformeTramite, TramiteError> {
        self.estado.fase = fase.to_string();
        self.estado.motivo_detenido = Some(motivo);
        self.persistir()?;
        Ok(self.informe())
    }

    /// El informe del trámite tal como está ahora, con la
    /// naturaleza simulada y la capacidad remota declaradas siempre.
    pub fn informe(&self) -> InformeTramite {
        let (efectos_cargas, efectos_generaciones) = self
            .plan
            .as_ref()
            .map(|p| (p.efectos.cargas, p.efectos.generaciones))
            .unwrap_or((0, 0));
        InformeTramite {
            schema: SCHEMA_INFORME.to_string(),
            naturaleza_ejecucion: if self.estado.naturaleza
                == NaturalezaEjecucion::EjecucionReal.nombre()
            {
                NaturalezaEjecucion::EjecucionReal
            } else {
                NaturalezaEjecucion::ContratoSimulado
            },
            capacidad_remota: if self.estado.capacidad_remota
                == CapacidadRemota::VerificadaExterna.nombre()
            {
                CapacidadRemota::VerificadaExterna
            } else {
                CapacidadRemota::SinVerificar
            },
            adaptador_es_simulador: true,
            fase: self.estado.fase.clone(),
            motivo_detenido: self.estado.motivo_detenido.clone(),
            trabajo_id: self.estado.trabajo_id.clone(),
            preparacion: TramoPreparacion {
                catalogo_id: self.estado.catalogo_id.clone(),
                veredicto: self.estado.veredicto.clone(),
                motivos: self.estado.motivos_preparacion.clone(),
                efectos_cargas,
                efectos_generaciones,
            },
            presupuesto: TramoPresupuesto {
                oferta_id: self.estado.oferta_id.clone(),
                oferta_valida: self.estado.oferta_valida,
                motivos_invalidacion: self.estado.motivos_presupuesto.clone(),
                escenario_elegido: self.estado.escenario_elegido.clone(),
                maximo_adicional_elegido: self.estado.maximo_adicional_elegido.clone(),
                naturaleza_importe: "reserva_simulada_no_cargo".to_string(),
            },
            autorizacion: TramoAutorizacion {
                operacion_id: self.estado.operacion_id.clone(),
                operacion_base_id: self.estado.operacion_base_id.clone(),
                importe_reservado: self.estado.importe_reservado.clone(),
                cuenta_destino_ref: self.estado.cuenta_destino_ref.clone(),
            },
            proveedor_id: self.estado.proveedor_id.clone(),
            respuesta_id: self.estado.respuesta_id.clone(),
            idempotencia_proveedor_declarada: self.estado.idempotencia_proveedor_declarada,
            exige_conciliacion: self.estado.fase == FASE_ENVIADA_INCIERTA,
            sobre_enviado: self.estado.sobre.clone(),
            referencias_sin_clasificar: self.estado.referencias_sin_clasificar.clone(),
            cargas_transporte: self.estado.cargas_transporte,
            generaciones_transporte: self.estado.generaciones_transporte,
            consultas_transporte: self.estado.consultas_transporte,
            llamadas_espejo_libro: self.estado.llamadas_espejo_libro,
            recibida_identity: self.estado.recibida_identity.clone(),
            recibida_blake3: self.estado.recibida_blake3.clone(),
            primer_desvio: self.estado.primer_desvio.clone(),
            estado_comparador: self.estado.estado_comparador.clone(),
            certificacion: self.estado.certificacion.clone(),
        }
    }

    /// Tramo de preparación: prepara el plan contra el catálogo.
    /// Un veredicto que no sea `compatible` detiene el trámite aquí
    /// sin llamar a nada (ni al libro ni al adaptador). Los errores
    /// estructurales de `peticion` salen como `Err` con su código.
    pub fn preparar(&mut self) -> Result<InformeTramite, TramiteError> {
        self.exigir_fase(&[FASE_INICIAL], "preparar")?;
        let entradas = self.entradas()?;
        let plan = crate::peticion::preparar(
            &entradas.catalogo,
            &entradas.solicitud,
            &entradas.fecha_referencia,
        )
        .map_err(|e| TramiteError::new(e.code, e.message))?;
        self.estado.veredicto = Some(plan.veredicto.nombre().to_string());
        self.estado.motivos_preparacion = plan.motivos.clone();
        self.estado.catalogo_id = plan.catalogo_id.clone();
        let veredicto = plan.veredicto;
        self.plan = Some(plan);
        if veredicto != Veredicto::Compatible {
            let motivo = match veredicto {
                Veredicto::Incompatible => "preparacion_incompatible".to_string(),
                Veredicto::SinVerificar => "preparacion_sin_verificar".to_string(),
                Veredicto::Compatible => unreachable!(),
            };
            return self.detener(FASE_DETENIDA_PREPARACION, motivo);
        }
        self.estado.fase = FASE_PREPARADA.to_string();
        self.estado.motivo_detenido = None;
        self.persistir()?;
        Ok(self.informe())
    }

    /// Tramo de presupuesto: cruza la identidad actual contra el
    /// plan y compara la oferta en la fecha de evaluación. Una
    /// oferta inválida o caducada detiene el trámite antes de
    /// autorizar ninguna reserva (cero llamadas al adaptador).
    pub fn evaluar_presupuesto(&mut self) -> Result<InformeTramite, TramiteError> {
        self.exigir_fase(&[FASE_PREPARADA], "evaluar_presupuesto")?;
        let entradas = self.entradas()?;
        let plan = self.plan.as_ref().expect("preparada implica plan");
        let refs_plan: Vec<String> = plan
            .referencias_movimiento
            .iter()
            .map(|r| r.id.clone())
            .chain(plan.referencias_aspecto.iter().map(|r| r.id.clone()))
            .collect();
        let actual = &entradas.comparacion.identidad_actual;
        if actual.resolucion.ancho != plan.resolucion_objetivo.ancho
            || actual.resolucion.alto != plan.resolucion_objetivo.alto
            || actual.referencias != refs_plan
        {
            return Err(TramiteError::con_ruta(
                INVALID_ARGUMENT,
                "La identidad actual de la comparación no coincide con la resolución y referencias del plan preparado",
                "comparacion.identidad_actual".to_string(),
            ));
        }
        let informe = comparar(
            &entradas.oferta,
            &entradas.comparacion,
            &entradas.fecha_evaluacion,
        )
        .map_err(|e| TramiteError::new(e.code, e.message))?;
        let escenario_elegido = entradas.comparacion.escenario_elegido.nombre().to_string();
        let maximo_adicional_elegido = match entradas.comparacion.escenario_elegido {
            crate::presupuesto::Escenario::PasadaCompleta => {
                informe.escenario_pasada_completa.maximo_adicional.clone()
            }
            crate::presupuesto::Escenario::BorradorParcial => {
                informe.escenario_borrador_parcial.maximo_adicional.clone()
            }
        };
        self.estado.oferta_id = Some(informe.oferta_id.clone());
        self.estado.oferta_version = Some(informe.oferta_version);
        self.estado.oferta_valida = Some(informe.oferta_valida);
        self.estado.motivos_presupuesto = informe
            .motivos_invalidacion
            .iter()
            .map(|m| m.codigo.clone())
            .collect();
        self.estado.escenario_elegido = Some(escenario_elegido);
        self.estado.maximo_adicional_elegido = maximo_adicional_elegido;
        let valida = informe.oferta_valida;
        self.comparacion = Some(informe);
        if !valida {
            let motivo = self
                .estado
                .motivos_presupuesto
                .first()
                .cloned()
                .unwrap_or_else(|| "oferta_invalida".to_string());
            return self.detener(FASE_DETENIDA_PRESUPUESTO, motivo);
        }
        self.estado.fase = FASE_PRESUPUESTO_OK.to_string();
        self.estado.motivo_detenido = None;
        self.persistir()?;
        Ok(self.informe())
    }

    /// Guardián de materiales de estilo y construcción del sobre:
    /// cada referencia del plan debe tener su material declarado
    /// exactamente una vez, sin extras, y ninguna referencia puede
    /// estar clasificada `Reveladora`. Las `SinClasificar` quedan
    /// anotadas para el informe. Devuelve el sobre ya construido
    /// contra la operación autorizada que se le pase.
    fn sobre_desde_plan(&self, operacion_id: &str) -> Result<SobreTransporte, TramiteError> {
        let entradas = self.entradas()?;
        let plan = self.plan.as_ref().expect("presupuesto_ok implica plan");
        let material = |id: &str| entradas.materiales.iter().find(|m| m.identificador == id);
        let mut movimiento = Vec::new();
        for referencia in &plan.referencias_movimiento {
            let m = material(&referencia.id).ok_or_else(|| {
                TramiteError::new(
                    "material_no_declarado",
                    format!(
                        "La referencia de movimiento «{}» no tiene material declarado",
                        referencia.id
                    ),
                )
            })?;
            movimiento.push(RefMovimientoSobre {
                id: referencia.id.clone(),
                blake3_hex: m.blake3_hex.clone(),
                tamano_bytes: m.tamano_bytes,
                fotogramas: referencia.duracion.fotogramas,
                ritmo: referencia.duracion.ritmo,
            });
        }
        let mut aspecto = Vec::new();
        for referencia in &plan.referencias_aspecto {
            let m = material(&referencia.id).ok_or_else(|| {
                TramiteError::new(
                    "material_no_declarado",
                    format!(
                        "La referencia de aspecto «{}» no tiene material declarado",
                        referencia.id
                    ),
                )
            })?;
            aspecto.push(RefAspectoSobre {
                id: referencia.id.clone(),
                rol: referencia.rol,
                blake3_hex: m.blake3_hex.clone(),
                tamano_bytes: m.tamano_bytes,
            });
        }
        Ok(SobreTransporte {
            operacion_id: operacion_id.to_string(),
            trabajo_id: entradas.oferta.trabajo_id.clone(),
            modo: plan.modo.nombre().to_string(),
            catalogo_id: plan.catalogo_id.clone(),
            catalogo_version: plan.catalogo_version,
            resolucion_ancho: plan.resolucion_objetivo.ancho,
            resolucion_alto: plan.resolucion_objetivo.alto,
            fotogramas_fuente: plan.duracion_fuente.fotogramas,
            ritmo_fuente: plan.duracion_fuente.ritmo,
            fotogramas_resultantes: plan.fotogramas_resultantes,
            segundos_resultantes_numerador: plan.segundos_resultantes.numerador,
            segundos_resultantes_denominador: plan.segundos_resultantes.denominador,
            referencias_movimiento: movimiento,
            referencias_aspecto: aspecto,
            fotograma_inicial: plan.fotograma_inicial.clone(),
            fotograma_final: plan.fotograma_final.clone(),
            prompt_id: entradas.oferta.identidad.prompt_id.clone(),
            calidad_final: entradas.oferta.identidad.calidad_final.clone(),
            importe_reservado: entradas.importe.clone(),
        })
    }

    /// Tramo de autorización: el guardián de estilo verifica los
    /// materiales contra el plan y, solo si pasan, se reserva la
    /// intención exacta en el libro de SAI-033 y se construye el
    /// sobre contra la operación resultante. Una denegación del
    /// libro (vigencia, saldo) detiene el trámite aquí registrado.
    pub fn autorizar(
        &mut self,
        almacen: &AlmacenAutorizacion,
    ) -> Result<InformeTramite, TramiteError> {
        self.exigir_fase(&[FASE_PRESUPUESTO_OK], "autorizar")?;
        let entradas = self.entradas()?;
        let plan = self.plan.as_ref().expect("presupuesto_ok implica plan");
        let ids_plan: Vec<&str> = plan
            .referencias_movimiento
            .iter()
            .map(|r| r.id.as_str())
            .chain(plan.referencias_aspecto.iter().map(|r| r.id.as_str()))
            .collect();
        let mut vistos: Vec<&str> = Vec::new();
        let mut sin_clasificar: Vec<String> = Vec::new();
        for material in &entradas.materiales {
            if vistos.contains(&material.identificador.as_str()) {
                let motivo = format!("material_duplicado:{}", material.identificador);
                return self.detener(FASE_DETENIDA_GUARDIAN, motivo);
            }
            vistos.push(&material.identificador);
            if !ids_plan.contains(&material.identificador.as_str()) {
                let motivo = format!("material_no_declarado_en_plan:{}", material.identificador);
                return self.detener(FASE_DETENIDA_GUARDIAN, motivo);
            }
            match material.clasificacion {
                Clasificacion::Reveladora => {
                    let motivo = format!("referencia_reveladora:{}", material.identificador);
                    return self.detener(FASE_DETENIDA_GUARDIAN, motivo);
                }
                Clasificacion::SinClasificar => {
                    sin_clasificar.push(material.identificador.clone());
                }
                Clasificacion::NoReveladora => {}
            }
        }
        for id in &ids_plan {
            if !vistos.contains(id) {
                let motivo = format!("referencia_sin_material:{id}");
                return self.detener(FASE_DETENIDA_GUARDIAN, motivo);
            }
        }
        let intencion = entradas.intencion();
        let cliente_id = entradas.cliente_id.clone();
        let fecha = entradas.fecha.clone();
        self.estado.referencias_sin_clasificar = sin_clasificar;
        let resultado = almacen
            .autorizar(&cliente_id, &intencion, &fecha)
            .map_err(|e| TramiteError::new(e.code, e.message));
        let resultado = match resultado {
            Ok(r) => r,
            Err(e) => {
                let motivo = e.code.to_string();
                return self.detener(FASE_DETENIDA_AUTORIZACION, motivo);
            }
        };
        self.estado.operacion_id = Some(resultado.operacion.operacion_id.clone());
        self.estado.importe_reservado = Some(resultado.operacion.importe_reservado.clone());
        self.estado.sobre = Some(self.sobre_desde_plan(&resultado.operacion.operacion_id)?);
        self.estado.fase = FASE_AUTORIZADA.to_string();
        self.estado.motivo_detenido = None;
        self.persistir()?;
        Ok(self.informe())
    }

    /// Aplica al libro de autorización el resultado ya obtenido del
    /// adaptador, con un `ProveedorFalso` espejo programado en
    /// consecuencia (ver la nota de cabecera sobre el seam). Las
    /// llamadas reales al espejo se cuentan en el estado; las
    /// denegaciones del cortafuegos no llaman a ningún doble y
    /// suman cero. Si la respuesta aplicada no coincide con la del
    /// adaptador, es un error interno nombrado, nunca un silencio.
    fn aplicar_en_libro(
        &mut self,
        almacen: &AlmacenAutorizacion,
        cliente_id: &str,
        fecha: &str,
        operacion_id: &str,
        outcome: &ResultadoEnvioTransporte,
    ) -> Result<(), TramiteError> {
        let mut falso = ProveedorFalso::nuevo();
        match outcome {
            ResultadoEnvioTransporte::Confirmada(_) => falso.programar(RespuestaProgramada::Exito),
            ResultadoEnvioTransporte::TimeoutTrasAceptar { .. }
            | ResultadoEnvioTransporte::Pendiente { .. } => {
                falso.programar(RespuestaProgramada::TimeoutTrasEnvio)
            }
            ResultadoEnvioTransporte::RechazadaPrevia => {}
        }
        let resultado = almacen.enviar(cliente_id, operacion_id, fecha, &mut falso);
        self.estado.llamadas_espejo_libro += falso.llamadas() as u64;
        let resultado = resultado.map_err(|e| TramiteError::new(e.code, e.message))?;
        let esperada = match outcome {
            ResultadoEnvioTransporte::Confirmada(r) => Some(r.respuesta_id.as_str()),
            _ => None,
        };
        let aplicada = match &resultado {
            ResultadoEnvio::Confirmada(r) | ResultadoEnvio::YaConfirmada(r) => {
                Some(r.respuesta_id.as_str())
            }
            _ => None,
        };
        if let (Some(esperada), Some(aplicada)) = (esperada, aplicada)
            && esperada != aplicada
        {
            return Err(TramiteError::new(
                RESPUESTA_NO_COINCIDE,
                format!(
                    "El adaptador respondió «{esperada}» y el libro aplicó «{aplicada}»: no se enlazan dos respuestas distintas"
                ),
            ));
        }
        Ok(())
    }

    /// Tramo de envío. Orden del cortafuegos, todo antes de tocar
    /// el adaptador: (1) sin credenciales declaradas se detiene sin
    /// tocar ni el libro ni el adaptador; (2) sin permiso o fuera
    /// de vigencia se pasa por el `enviar` del libro para registrar
    /// la denegación (su doble recibe cero llamadas) y se detiene
    /// sin tocar el adaptador; (3) solo con todo en regla el
    /// adaptador recibe el sobre, y su respuesta se traduce al
    /// libro. Reenviar tras un envío aceptado se deniega siempre.
    pub fn enviar(
        &mut self,
        almacen: &AlmacenAutorizacion,
        adaptador: &mut dyn AdaptadorTransporte,
    ) -> Result<InformeTramite, TramiteError> {
        if matches!(
            self.estado.fase.as_str(),
            FASE_ENVIADA_CONFIRMADA
                | FASE_ENVIADA_INCIERTA
                | FASE_ENVIADA_PENDIENTE
                | FASE_CONCILIADA
                | FASE_COMPARADA
                | FASE_CONSULTANDO
        ) {
            return Err(TramiteError::new(
                REENVIO_DENEGADO,
                format!(
                    "La fase «{}» ya tuvo un envío aceptado: un reintento exige una intención nueva con autorización nueva, nunca un replay",
                    self.estado.fase
                ),
            ));
        }
        self.exigir_fase(&[FASE_AUTORIZADA, FASE_ENVIADA_RECHAZADA_PREVIA], "enviar")?;
        let entradas = self.entradas()?;
        let operacion_id = self
            .estado
            .operacion_id
            .clone()
            .expect("autorizada implica operación");
        if !entradas.credenciales_declaradas {
            return self.detener(
                FASE_DETENIDA_ENVIO,
                "sin_credenciales_declaradas".to_string(),
            );
        }
        if !entradas.permiso_envio || !entradas.vigencia.contiene(&entradas.fecha) {
            let mut falso = ProveedorFalso::nuevo();
            let denegacion = almacen.enviar(
                &entradas.cliente_id,
                &operacion_id,
                &entradas.fecha,
                &mut falso,
            );
            self.estado.llamadas_espejo_libro += falso.llamadas() as u64;
            let motivo = match denegacion {
                Err(e) => e.code.to_string(),
                Ok(_) => "envio_detenido_en_cortafuegos".to_string(),
            };
            return self.detener(FASE_DETENIDA_ENVIO, motivo);
        }
        let sobre = self
            .estado
            .sobre
            .clone()
            .expect("autorizada implica sobre construido");
        let cliente_id = entradas.cliente_id.clone();
        let fecha = entradas.fecha.clone();
        self.estado.idempotencia_proveedor_declarada = Some(adaptador.idempotencia_declarada());
        let outcome = adaptador.enviar(&sobre);
        self.estado.cargas_transporte += 1;
        self.estado.generaciones_transporte += 1;
        match &outcome {
            ResultadoEnvioTransporte::Confirmada(r) => {
                self.estado.respuesta_id = Some(r.respuesta_id.clone());
                self.estado.proveedor_id = None;
            }
            ResultadoEnvioTransporte::TimeoutTrasAceptar {
                proveedor_id,
                respuesta_tardia,
            } => {
                self.estado.proveedor_id = Some(proveedor_id.clone());
                self.estado.respuesta_id = Some(respuesta_tardia.respuesta_id.clone());
            }
            ResultadoEnvioTransporte::Pendiente { proveedor_id, .. } => {
                self.estado.proveedor_id = Some(proveedor_id.clone());
                self.estado.respuesta_id = None;
            }
            ResultadoEnvioTransporte::RechazadaPrevia => {
                self.estado.proveedor_id = None;
                self.estado.respuesta_id = None;
            }
        }
        // Si la traducción al libro fallara, el sobre ya salió: el
        // estado persistido con proveedor/respuesta manda sobre el
        // error, y ningún camino reenvía en silencio.
        let aplicado = self.aplicar_en_libro(almacen, &cliente_id, &fecha, &operacion_id, &outcome);
        self.estado.fase = match &outcome {
            ResultadoEnvioTransporte::Confirmada(_) => FASE_ENVIADA_CONFIRMADA.to_string(),
            ResultadoEnvioTransporte::TimeoutTrasAceptar { .. } => {
                FASE_ENVIADA_INCIERTA.to_string()
            }
            ResultadoEnvioTransporte::Pendiente { .. } => FASE_ENVIADA_PENDIENTE.to_string(),
            ResultadoEnvioTransporte::RechazadaPrevia => FASE_ENVIADA_RECHAZADA_PREVIA.to_string(),
        };
        self.estado.motivo_detenido = None;
        self.persistir()?;
        aplicado?;
        Ok(self.informe())
    }

    fn consulta_actual(&self) -> ConsultaTransporte {
        ConsultaTransporte {
            operacion_id: self.estado.operacion_id.clone().unwrap_or_default(),
            proveedor_id: self.estado.proveedor_id.clone(),
        }
    }

    /// Conciliación explícita de una caída tras el envío: consulta
    /// el resultado tardío una vez y lo aplica al libro vía
    /// `autorizacion::conciliar` (la primera aplicación manda; la
    /// misma respuesta no duplica cargo ni liberación). Solo vale
    /// desde `enviada_incierta_exige_conciliacion`, haya o no clave
    /// de idempotencia declarada. No reenvía nada.
    pub fn conciliar_explicita(
        &mut self,
        almacen: &AlmacenAutorizacion,
        adaptador: &mut dyn AdaptadorTransporte,
    ) -> Result<InformeTramite, TramiteError> {
        self.exigir_fase(&[FASE_ENVIADA_INCIERTA], "conciliar_explicita")?;
        let consulta = self.consulta_actual();
        let operacion_id = consulta.operacion_id.clone();
        let cliente_id = self.estado.cliente_id.clone();
        let fecha = self.estado.fecha.clone();
        self.estado.consultas_transporte += 1;
        let estado_consulta = adaptador.consultar(&consulta);
        match estado_consulta {
            EstadoConsultaTransporte::Pendiente { .. } => {
                self.persistir()?;
                Err(TramiteError::new(
                    crate::autorizacion::ESTADO_INCIERTO,
                    "El resultado tardío aún no está listo en el adaptador: la operación sigue incierta y exige conciliación cuando lo esté",
                ))
            }
            EstadoConsultaTransporte::NoEncontrada => {
                self.persistir()?;
                Err(TramiteError::new(
                    "transporte_sin_registro",
                    "El adaptador no conoce este trabajo: no hay respuesta que conciliar y nada se reenvía",
                ))
            }
            EstadoConsultaTransporte::Lista(resultado) => {
                let conciliacion = almacen
                    .conciliar(&cliente_id, &operacion_id, &resultado.respuesta, &fecha)
                    .map_err(|e| TramiteError::new(e.code, e.message))?;
                if !conciliacion.aplicada {
                    self.estado.fase = match conciliacion.operacion.estado {
                        EstadoOperacion::Confirmada => FASE_CONCILIADA.to_string(),
                        _ => self.estado.fase.clone(),
                    };
                    self.persistir()?;
                    return Err(TramiteError::new(
                        conciliacion.motivo,
                        format!(
                            "La respuesta ya estaba aplicada ({}) o no corresponde a una incierta: conciliar dos veces no cambia el libro",
                            conciliacion.motivo
                        ),
                    ));
                }
                self.estado.respuesta_id = Some(resultado.respuesta.respuesta_id.clone());
                self.estado.proveedor_id = Some(resultado.proveedor_id.clone());
                self.estado.fuente_resultado =
                    resultado.fuente.as_ref().map(|p| p.display().to_string());
                self.estado.fase = FASE_CONCILIADA.to_string();
                self.estado.motivo_detenido = None;
                self.persistir()?;
                Ok(self.informe())
            }
        }
    }

    /// Poleo de consulta hasta el resultado o hasta agotar el
    /// presupuesto de consultas declarado. Al estar listo: si el
    /// libro quedó incierto (poleo normal o timeout), concilia la
    /// respuesta una sola vez, y después importa y compara. Un
    /// adaptador que no conoce el trabajo detiene el trámite sin
    /// reenviar (límite de recuperación tras un reinicio completo).
    pub fn consultar_hasta_listo(
        &mut self,
        almacen: &AlmacenAutorizacion,
        adaptador: &mut dyn AdaptadorTransporte,
        max_consultas: u32,
    ) -> Result<InformeTramite, TramiteError> {
        self.exigir_fase(
            &[
                FASE_ENVIADA_CONFIRMADA,
                FASE_ENVIADA_INCIERTA,
                FASE_ENVIADA_PENDIENTE,
                FASE_CONSULTANDO,
            ],
            "consultar_hasta_listo",
        )?;
        let consulta = self.consulta_actual();
        let operacion_id = consulta.operacion_id.clone();
        let cliente_id = self.estado.cliente_id.clone();
        let fecha = self.estado.fecha.clone();
        let incierto_al_listar = matches!(
            self.estado.fase.as_str(),
            FASE_ENVIADA_INCIERTA | FASE_ENVIADA_PENDIENTE | FASE_CONSULTANDO
        );
        for _ in 0..max_consultas {
            self.estado.consultas_transporte += 1;
            match adaptador.consultar(&consulta) {
                EstadoConsultaTransporte::Pendiente { .. } => {
                    self.estado.fase = FASE_CONSULTANDO.to_string();
                    self.persistir()?;
                }
                EstadoConsultaTransporte::NoEncontrada => {
                    return self.detener(
                        FASE_DETENIDA_CONSULTA,
                        "transporte_sin_registro".to_string(),
                    );
                }
                EstadoConsultaTransporte::Lista(resultado) => {
                    if incierto_al_listar {
                        let conciliacion = almacen
                            .conciliar(&cliente_id, &operacion_id, &resultado.respuesta, &fecha)
                            .map_err(|e| TramiteError::new(e.code, e.message))?;
                        if !conciliacion.aplicada && conciliacion.motivo == "respuesta_duplicada" {
                            // Ya conciliada antes (p. ej. tras un
                            // reinicio): el resultado sigue utilizable.
                        } else if !conciliacion.aplicada {
                            return Err(TramiteError::new(
                                conciliacion.motivo,
                                "La respuesta del adaptador no se pudo aplicar a una operación incierta",
                            ));
                        }
                    }
                    self.estado.respuesta_id = Some(resultado.respuesta.respuesta_id.clone());
                    self.estado.proveedor_id = Some(resultado.proveedor_id.clone());
                    self.estado.fuente_resultado =
                        resultado.fuente.as_ref().map(|p| p.display().to_string());
                    self.estado.fase = FASE_CONCILIADA.to_string();
                    self.estado.motivo_detenido = None;
                    self.persistir()?;
                    return self.recibir_y_comparar();
                }
            }
        }
        self.estado.fase = FASE_CONSULTANDO.to_string();
        self.persistir()?;
        Ok(self.informe())
    }

    /// Recepción y comparador: importa el material entregado por el
    /// adaptador con `recibida` (identidad y huella propias) y lo
    /// compara con la guía enlazada, guardando el primer desvío en
    /// ambas escalas. Sin fuente entregada se detiene nombrado.
    pub fn recibir_y_comparar(&mut self) -> Result<InformeTramite, TramiteError> {
        self.exigir_fase(
            &[FASE_ENVIADA_CONFIRMADA, FASE_CONCILIADA],
            "recibir_y_comparar",
        )?;
        let Some(fuente) = self.estado.fuente_resultado.clone() else {
            return self.detener(FASE_DETENIDA_CONSULTA, "resultado_sin_material".to_string());
        };
        let guia = GuideRef {
            clip: PathBuf::from(&self.estado.guia_clip),
            manifest: self.estado.guia_manifest.as_ref().map(PathBuf::from),
        };
        let procedencia = DeclaredProvenance {
            origin: self.estado.procedencia_origin.clone(),
            declared_by: self.estado.procedencia_declared_by.clone(),
        };
        let destino = PathBuf::from(&self.estado.destino_recibida);
        let importado =
            crate::received::import_received(Path::new(&fuente), &destino, &procedencia, &guia)
                .map_err(|e| TramiteError::new(e.code, e.message))?;
        self.estado.recibida_identity = Some(importado.identity.clone());
        self.estado.recibida_blake3 = Some(importado.blake3.clone());
        self.estado.recibida_frames = Some(importado.frames_counted);
        self.estado.guide_identity = Some(importado.guide_identity.clone());
        let comparado = crate::received::compare_record(&destino, &guia, None)
            .map_err(|e| TramiteError::new(e.code, e.message))?;
        self.estado.estado_comparador = Some(compared_status(&comparado));
        self.estado.primer_desvio =
            comparado
                .first_divergence
                .as_ref()
                .map(|d| PrimerDesvioResumen {
                    kind: d.kind.to_string(),
                    guide_frame: d.guide_frame,
                    guide_seconds: d.guide_seconds,
                    received_frame: d.received_frame,
                    received_seconds: d.received_seconds,
                    drift_frames: d.drift_frames,
                });
        self.estado.fase = FASE_COMPARADA.to_string();
        self.estado.motivo_detenido = None;
        self.persistir()?;
        Ok(self.informe())
    }

    /// Registra una certificación externa de la capacidad remota.
    /// Exige comprobante atribuible completo **y** autorización
    /// independiente (autorizante distinto del cliente que
    /// tramitó); cualquier ausencia se rechaza con su código y la
    /// capacidad queda `sin_verificar`. Registrarla no cambia la
    /// naturaleza de esta ejecución, que sigue siendo simulada.
    #[allow(dead_code)]
    pub fn registrar_certificacion_externa(
        &mut self,
        certificacion: CertificacionExterna,
    ) -> Result<InformeTramite, TramiteError> {
        let Some(comprobante) = certificacion.comprobante else {
            return Err(TramiteError::new(
                SIN_COMPROBANTE,
                "Sin comprobante atribuible no se registra certificación externa: la capacidad remota queda sin verificar",
            ));
        };
        if !identificador_valido(&comprobante.quien)
            || !fecha_valida(&comprobante.fecha)
            || comprobante.que_se_ejecuto.trim().is_empty()
            || !hash_valido(&comprobante.huella_blake3)
        {
            return Err(TramiteError::new(
                SIN_COMPROBANTE,
                "El comprobante no es atribuible completo (quién, cuándo, qué se ejecutó y huella Blake3): la capacidad remota queda sin verificar",
            ));
        }
        let Some(autorizacion) = certificacion.autorizacion_independiente else {
            return Err(TramiteError::new(
                SIN_AUTORIZACION_INDEPENDIENTE,
                "Sin autorización independiente de la del trabajo no se registra certificación externa: la capacidad remota queda sin verificar",
            ));
        };
        if !identificador_valido(&autorizacion.quien)
            || !fecha_valida(&autorizacion.fecha)
            || autorizacion.alcance.trim().is_empty()
        {
            return Err(TramiteError::new(
                crate::autorizacion::INVALID_ARGUMENT,
                "La autorización independiente está incompleta (quién, cuándo y alcance)",
            ));
        }
        if autorizacion.quien == self.estado.cliente_id {
            return Err(TramiteError::new(
                SIN_AUTORIZACION_INDEPENDIENTE,
                "Quien autoriza la certificación es el mismo cliente que tramitó: no es independiente de la autorización del trabajo",
            ));
        }
        self.estado.certificacion = Some(CertificacionRegistrada {
            comprobante_quien: comprobante.quien.clone(),
            comprobante_fecha: comprobante.fecha.clone(),
            comprobante_huella_blake3: comprobante.huella_blake3.clone(),
            autorizante_quien: autorizacion.quien.clone(),
            autorizante_fecha: autorizacion.fecha.clone(),
        });
        self.estado.capacidad_remota = CapacidadRemota::VerificadaExterna.nombre().to_string();
        self.persistir()?;
        Ok(self.informe())
    }

    /// Recorrido feliz completo en una llamada: preparación,
    /// presupuesto, autorización, envío y consulta hasta el
    /// resultado, recepción y comparador. Cualquier detención
    /// nombrada devuelve el informe detenido (no un error); las
    /// transiciones imposibles y los errores de contrato sí son
    /// `Err`. No concilia caídas: eso exige `conciliar_explicita`.
    pub fn ejecutar_completo(
        &mut self,
        almacen: &AlmacenAutorizacion,
        adaptador: &mut dyn AdaptadorTransporte,
        max_consultas: u32,
    ) -> Result<InformeTramite, TramiteError> {
        let informe = self.preparar()?;
        if informe.fase != FASE_PREPARADA {
            return Ok(informe);
        }
        let informe = self.evaluar_presupuesto()?;
        if informe.fase != FASE_PRESUPUESTO_OK {
            return Ok(informe);
        }
        let informe = self.autorizar(almacen)?;
        if informe.fase != FASE_AUTORIZADA {
            return Ok(informe);
        }
        let informe = self.enviar(almacen, adaptador)?;
        if matches!(
            informe.fase.as_str(),
            FASE_ENVIADA_INCIERTA | FASE_ENVIADA_RECHAZADA_PREVIA | FASE_DETENIDA_ENVIO
        ) {
            return Ok(informe);
        }
        self.consultar_hasta_listo(almacen, adaptador, max_consultas)
    }
}

fn compared_status(report: &crate::received::CompareReport) -> String {
    report.status.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::autorizacion::{RespuestaProveedor as RespProv, ResultadoProveedor};
    use crate::estilo::Rol;
    use crate::peticion::{
        Control, DuracionDeclarada, Modo, PoliticaFraccionario, RefAspecto, RefMovimiento,
        Resolucion as ResolucionPeticion, catalogo_referencia,
    };
    use crate::presupuesto::{Concepto, Escenario, oferta_simulada};
    use std::process::{Command, Stdio};
    use std::sync::atomic::{AtomicU64, Ordering};

    static SEQ: AtomicU64 = AtomicU64::new(0);

    fn tmpdir(nombre: &str) -> PathBuf {
        let n = SEQ.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!(
            "sai036-tramite-{nombre}-{}-{n}",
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

    fn make_clip(dir: &Path, nombre: &str, filtro: &str) -> PathBuf {
        let dest = dir.join(nombre);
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
            "clip sintetico",
        );
        dest
    }

    fn hash_de(etiqueta: &str) -> String {
        blake3::hash(etiqueta.as_bytes()).to_hex().to_string()
    }

    fn solicitud_referencia(ancho: u32, alto: u32) -> Solicitud {
        Solicitud {
            modo: Modo::Referencia,
            fuente: DuracionDeclarada {
                fotogramas: 72,
                ritmo: Ritmo {
                    numerador: 24,
                    denominador: 1,
                },
            },
            resolucion_objetivo: ResolucionPeticion { ancho, alto },
            referencias_movimiento: vec![RefMovimiento {
                id: "guia-movimiento-paso".to_string(),
                duracion: DuracionDeclarada {
                    fotogramas: 72,
                    ritmo: Ritmo {
                        numerador: 24,
                        denominador: 1,
                    },
                },
            }],
            referencias_aspecto: vec![RefAspecto {
                id: "aspecto-puerto-escena".to_string(),
                rol: Rol::Escena,
            }],
            fotograma_inicial: None,
            fotograma_final: None,
            controles_exigidos: vec![Control::Camara, Control::Movimiento],
            politica_fraccionario: PoliticaFraccionario::Conservar,
        }
    }

    fn entradas_base(dir: &Path, guia: &Path) -> EntradasTramite {
        let oferta = oferta_simulada().unwrap();
        let importe = oferta
            .lineas
            .iter()
            .find(|l| l.concepto == Concepto::PasadaCompleta)
            .and_then(|l| l.importe.clone())
            .expect("la oferta simulada cotiza la pasada completa");
        EntradasTramite {
            cliente_id: "cliente-tramite-036".to_string(),
            fecha: "2026-12-18".to_string(),
            catalogo: catalogo_referencia().unwrap(),
            solicitud: solicitud_referencia(1920, 1080),
            fecha_referencia: "2026-12-18".to_string(),
            oferta: oferta.clone(),
            comparacion: SolicitudComparacion {
                trabajo_id: oferta.trabajo_id.clone(),
                secuencia_id: "secuencia-paso".to_string(),
                plano_id: "plano-puerto".to_string(),
                sustitucion_segundos: 3,
                identidad_actual: oferta.identidad.clone(),
                gasto_previo: Importe {
                    cantidad: 40,
                    unidad: "creditos".to_string(),
                },
                reservado: Importe {
                    cantidad: 0,
                    unidad: "creditos".to_string(),
                },
                limite_total: None,
                escenario_elegido: Escenario::PasadaCompleta,
            },
            fecha_evaluacion: "2026-12-18".to_string(),
            base_revision: "revision-puerto-v1".to_string(),
            materiales: vec![
                MaterialDeclarado {
                    identificador: "guia-movimiento-paso".to_string(),
                    blake3_hex: hash_de("material-guia-movimiento-paso"),
                    tamano_bytes: 2048,
                    clasificacion: Clasificacion::NoReveladora,
                },
                MaterialDeclarado {
                    identificador: "aspecto-puerto-escena".to_string(),
                    blake3_hex: hash_de("material-aspecto-puerto-escena"),
                    tamano_bytes: 1024,
                    clasificacion: Clasificacion::SinClasificar,
                },
            ],
            importe,
            cuenta_destino_id: "cuenta-tesoro-42".to_string(),
            vigencia: Vigencia {
                desde: "2026-12-01".to_string(),
                hasta: "2026-12-31".to_string(),
            },
            permiso_envio: true,
            credenciales_declaradas: true,
            guia: GuideRef {
                clip: guia.to_path_buf(),
                manifest: None,
            },
            destino_recibida: dir.join("registro-recibida"),
            procedencia: DeclaredProvenance {
                origin: "simulador-transporte-sai036".to_string(),
                declared_by: "prueba-contractual-sai036".to_string(),
            },
        }
    }

    fn almacen_en(dir: &Path) -> AlmacenAutorizacion {
        AlmacenAutorizacion::abrir(
            dir.join("libro"),
            Importe {
                cantidad: 1000,
                unidad: "creditos".to_string(),
            },
        )
        .unwrap()
    }

    fn hasta_autorizada(tramite: &mut Tramite, almacen: &AlmacenAutorizacion) {
        let informe = tramite.preparar().unwrap();
        assert_eq!(informe.fase, FASE_PREPARADA, "{informe:?}");
        let informe = tramite.evaluar_presupuesto().unwrap();
        assert_eq!(informe.fase, FASE_PRESUPUESTO_OK, "{informe:?}");
        assert_eq!(informe.presupuesto.oferta_valida, Some(true));
        let maximo = informe
            .presupuesto
            .maximo_adicional_elegido
            .clone()
            .expect("escenario elegido cerrado");
        assert_eq!((maximo.cantidad, maximo.unidad.as_str()), (160, "creditos"));
        let informe = tramite.autorizar(almacen).unwrap();
        assert_eq!(informe.fase, FASE_AUTORIZADA, "{informe:?}");
    }

    /// AC1: recorrido feliz completo con el sobre exacto que recibe
    /// el falso, recepción con identidad nueva y comparador sin desvío.
    #[test]
    fn recorrido_feliz_sobre_exacto_recepcion_y_comparador() {
        if !ffmpeg_present() {
            return;
        }
        let dir = tmpdir("feliz");
        let guia = make_clip(&dir, "guia.mp4", "testsrc=duration=2:size=576x324:rate=24");
        let resultado = dir.join("resultado.mp4");
        std::fs::copy(&guia, &resultado).unwrap();
        let almacen = almacen_en(&dir);
        let mut simulador = SimuladorTransporte::nuevo();
        simulador.programar(RespuestaProgramadaTransporte::ExitoInmediato);
        simulador.resultado_para_proximo_envio(&resultado);
        let mut tramite = Tramite::nuevo(dir.join("tramite"), entradas_base(&dir, &guia)).unwrap();
        hasta_autorizada(&mut tramite, &almacen);
        let comprometido = almacen.comprometido().unwrap();
        assert_eq!(comprometido.cantidad, 160);
        assert_eq!(comprometido.unidad, "creditos");

        let informe = tramite.enviar(&almacen, &mut simulador).unwrap();
        assert_eq!(informe.fase, FASE_ENVIADA_CONFIRMADA, "{informe:?}");
        assert_eq!(simulador.cargas(), 1);
        assert_eq!(simulador.generaciones(), 1);
        assert_eq!(simulador.envios().len(), 1);
        let sobre = &simulador.envios()[0].sobre;
        eprintln!("sobre: {}", serde_json::to_string(sobre).unwrap());
        eprintln!(
            "operacion={:?} proveedor={:?} respuesta={:?}",
            informe.autorizacion.operacion_id, informe.proveedor_id, informe.respuesta_id
        );
        let op = informe.autorizacion.operacion_id.clone().unwrap();
        assert!(op.starts_with("op-"));
        assert_eq!(sobre.operacion_id, op);
        assert_eq!(sobre.trabajo_id, "paso-sustituir-plano");
        assert_eq!(sobre.modo, "referencia");
        assert_eq!(sobre.catalogo_id, "happywan-ref-2026-12");
        assert_eq!(sobre.catalogo_version, 1);
        assert_eq!(
            (sobre.resolucion_ancho, sobre.resolucion_alto),
            (1920, 1080)
        );
        assert_eq!(sobre.fotogramas_fuente, 72);
        assert_eq!(
            (sobre.ritmo_fuente.numerador, sobre.ritmo_fuente.denominador),
            (24, 1)
        );
        assert_eq!(sobre.fotogramas_resultantes, 72);
        assert_eq!(
            (
                sobre.segundos_resultantes_numerador,
                sobre.segundos_resultantes_denominador
            ),
            (3, 1)
        );
        assert_eq!(sobre.referencias_movimiento.len(), 1);
        let mov = &sobre.referencias_movimiento[0];
        assert_eq!(mov.id, "guia-movimiento-paso");
        assert_eq!(mov.blake3_hex, hash_de("material-guia-movimiento-paso"));
        assert_eq!(mov.tamano_bytes, 2048);
        assert_eq!(mov.fotogramas, 72);
        assert_eq!((mov.ritmo.numerador, mov.ritmo.denominador), (24, 1));
        assert_eq!(sobre.referencias_aspecto.len(), 1);
        let asp = &sobre.referencias_aspecto[0];
        assert_eq!(asp.id, "aspecto-puerto-escena");
        assert_eq!(asp.rol, Rol::Escena);
        assert_eq!(asp.blake3_hex, hash_de("material-aspecto-puerto-escena"));
        assert_eq!(asp.tamano_bytes, 1024);
        assert_eq!(sobre.fotograma_inicial, None);
        assert_eq!(sobre.fotograma_final, None);
        assert_eq!(sobre.prompt_id, "prompt-paso-v1");
        assert_eq!(sobre.calidad_final, "1080p");
        assert_eq!(sobre.importe_reservado.cantidad, 160);
        assert_eq!(sobre.importe_reservado.unidad, "creditos");
        let sobre_json = serde_json::to_string(sobre).unwrap();
        assert!(!sobre_json.contains("cuenta-tesoro-42"), "{sobre_json}");
        assert!(
            !sobre_json.to_lowercase().contains("credencial"),
            "{sobre_json}"
        );
        assert_eq!(informe.sobre_enviado.as_ref(), Some(sobre));
        assert_eq!(
            informe.referencias_sin_clasificar,
            vec!["aspecto-puerto-escena".to_string()]
        );
        assert_eq!(informe.idempotencia_proveedor_declarada, Some(false));
        assert!(!informe.exige_conciliacion);

        let informe = tramite
            .consultar_hasta_listo(&almacen, &mut simulador, 5)
            .unwrap();
        assert_eq!(informe.fase, FASE_COMPARADA, "{informe:?}");
        eprintln!(
            "recibida={:?} blake3={:?} desvio={:?} estado={:?}",
            informe.recibida_identity,
            informe.recibida_blake3,
            informe.primer_desvio,
            informe.estado_comparador
        );
        assert_eq!(informe.primer_desvio, None);
        assert_eq!(
            informe.estado_comparador.as_deref(),
            Some("pendiente_inspeccion")
        );
        let recibida_id = informe.recibida_identity.clone().unwrap();
        assert_eq!(informe.recibida_blake3, Some(hash_de_bytes(&resultado)));
        let manifest = crate::received::load_record(&dir.join("registro-recibida")).unwrap();
        assert_eq!(manifest.identity, recibida_id);
        assert_ne!(manifest.identity, manifest.guide.identity);
        assert_eq!(
            tramite.estado().guide_identity.as_deref(),
            Some(manifest.guide.identity.as_str())
        );
        assert_eq!(tramite.estado().recibida_frames, Some(48));
        assert_eq!(
            informe.naturaleza_ejecucion,
            NaturalezaEjecucion::ContratoSimulado
        );
        assert_eq!(informe.capacidad_remota, CapacidadRemota::SinVerificar);
        assert!(informe.adaptador_es_simulador);
        assert_eq!(informe.cargas_transporte, 1);
        assert_eq!(informe.generaciones_transporte, 1);
        assert_eq!(informe.llamadas_espejo_libro, 1);
        let libro = almacen.estado_actual().unwrap();
        assert_eq!(libro.operaciones.len(), 1);
        assert_eq!(libro.operaciones[0].estado, EstadoOperacion::Confirmada);
        assert_eq!(libro.comprometido_cantidad(), 160);
        let informe_json = serde_json::to_string(&informe).unwrap();
        assert!(informe_json.contains("contrato_simulado"), "{informe_json}");
        assert!(informe_json.contains("sin_verificar"), "{informe_json}");
        assert!(!informe_json.contains("cuenta-tesoro-42"), "{informe_json}");
        assert!(
            informe
                .autorizacion
                .cuenta_destino_ref
                .starts_with("opaca:")
        );
        assert_eq!(
            informe.autorizacion.cuenta_destino_ref.len(),
            "opaca:".len() + 8
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn hash_de_bytes(ruta: &Path) -> String {
        let bytes = std::fs::read(ruta).unwrap();
        blake3::hash(&bytes).to_hex().to_string()
    }

    /// AC1/AC2: poleo pendiente y recuperación del identificador tras
    /// reabrir el trámite (nuevo proceso lógica sobre el mismo estado).
    #[test]
    fn pendiente_y_recuperacion_tras_reabrir() {
        if !ffmpeg_present() {
            return;
        }
        let dir = tmpdir("pendiente");
        let guia = make_clip(&dir, "guia.mp4", "testsrc=duration=2:size=576x324:rate=24");
        let resultado = dir.join("resultado.mp4");
        std::fs::copy(&guia, &resultado).unwrap();
        let almacen = almacen_en(&dir);
        let mut simulador = SimuladorTransporte::nuevo();
        simulador.programar(RespuestaProgramadaTransporte::Pendiente {
            consultas_hasta_listo: 2,
        });
        simulador.resultado_para_proximo_envio(&resultado);
        let dir_tramite = dir.join("tramite");
        let (op_id, proveedor_id) = {
            let mut tramite = Tramite::nuevo(&dir_tramite, entradas_base(&dir, &guia)).unwrap();
            hasta_autorizada(&mut tramite, &almacen);
            let informe = tramite.enviar(&almacen, &mut simulador).unwrap();
            assert_eq!(informe.fase, FASE_ENVIADA_PENDIENTE, "{informe:?}");
            assert_eq!(
                almacen.estado_actual().unwrap().operaciones[0].estado,
                EstadoOperacion::EnviadaIncierta
            );
            (
                informe.autorizacion.operacion_id.clone().unwrap(),
                informe.proveedor_id.clone().unwrap(),
            )
        };
        // Reinicio del trámite: instancia nueva sobre el mismo estado.
        let mut reabierto = Tramite::abrir(&dir_tramite).unwrap();
        let antes = reabierto.informe();
        assert_eq!(
            antes.autorizacion.operacion_id.as_deref(),
            Some(op_id.as_str())
        );
        assert_eq!(antes.proveedor_id.as_deref(), Some(proveedor_id.as_str()));
        assert_eq!(antes.fase, FASE_ENVIADA_PENDIENTE);
        assert_eq!(
            antes
                .sobre_enviado
                .as_ref()
                .map(|s| s.operacion_id.as_str()),
            Some(op_id.as_str())
        );
        assert_eq!(simulador.cargas(), 1, "reabrir no reenvía nada");

        let informe = reabierto
            .consultar_hasta_listo(&almacen, &mut simulador, 5)
            .unwrap();
        assert_eq!(informe.fase, FASE_COMPARADA, "{informe:?}");
        assert_eq!(simulador.consultas(), 3);
        assert_eq!(informe.consultas_transporte, 3);
        assert_eq!(simulador.cargas(), 1);
        assert_eq!(informe.primer_desvio, None);
        assert_eq!(
            almacen.estado_actual().unwrap().operaciones[0].estado,
            EstadoOperacion::Confirmada
        );

        // Límite declarado: un simulador nuevo (otro proceso) no
        // conoce el trabajo aceptado por el anterior.
        let mut fresco = SimuladorTransporte::nuevo();
        let consulta = ConsultaTransporte {
            operacion_id: op_id.clone(),
            proveedor_id: Some(proveedor_id.clone()),
        };
        assert_eq!(
            fresco.consultar(&consulta),
            EstadoConsultaTransporte::NoEncontrada
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// AC2: sin permiso de envío, cero cargas y cero generaciones;
    /// la denegación queda en el libro y el doble espejo en cero.
    #[test]
    fn sin_permiso_cero_llamadas() {
        let dir = tmpdir("sin-permiso");
        let guia = dir.join("guia.mp4");
        std::fs::write(&guia, b"").unwrap();
        let almacen = almacen_en(&dir);
        let mut simulador = SimuladorTransporte::nuevo();
        simulador.programar(RespuestaProgramadaTransporte::ExitoInmediato);
        let mut entradas = entradas_base(&dir, &guia);
        entradas.permiso_envio = false;
        let mut tramite = Tramite::nuevo(dir.join("tramite"), entradas).unwrap();
        hasta_autorizada(&mut tramite, &almacen);
        let informe = tramite.enviar(&almacen, &mut simulador).unwrap();
        assert_eq!(informe.fase, FASE_DETENIDA_ENVIO, "{informe:?}");
        assert_eq!(informe.motivo_detenido.as_deref(), Some("permiso_denegado"));
        assert_eq!((simulador.cargas(), simulador.generaciones()), (0, 0));
        assert_eq!(informe.cargas_transporte, 0);
        assert_eq!(informe.generaciones_transporte, 0);
        assert_eq!(informe.llamadas_espejo_libro, 0);
        assert!(
            informe.sobre_enviado.is_some(),
            "el sobre existe pero nunca salió"
        );
        assert_eq!(simulador.envios().len(), 0);
        let libro = almacen.estado_actual().unwrap();
        assert_eq!(libro.operaciones[0].estado, EstadoOperacion::Reservada);
        assert!(
            libro
                .denegaciones
                .iter()
                .any(|d| d.motivo == "sin_permiso_envio"),
            "{:?}",
            libro.denegaciones
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// AC2: sin credenciales declaradas, cero cargas/generaciones y
    /// ni siquiera la denegación del libro: no se tocó nada.
    #[test]
    fn sin_credenciales_cero_llamadas() {
        let dir = tmpdir("sin-cred");
        let guia = dir.join("guia.mp4");
        std::fs::write(&guia, b"").unwrap();
        let almacen = almacen_en(&dir);
        let mut simulador = SimuladorTransporte::nuevo();
        simulador.programar(RespuestaProgramadaTransporte::ExitoInmediato);
        let mut entradas = entradas_base(&dir, &guia);
        entradas.credenciales_declaradas = false;
        let mut tramite = Tramite::nuevo(dir.join("tramite"), entradas).unwrap();
        hasta_autorizada(&mut tramite, &almacen);
        let informe = tramite.enviar(&almacen, &mut simulador).unwrap();
        assert_eq!(informe.fase, FASE_DETENIDA_ENVIO, "{informe:?}");
        assert_eq!(
            informe.motivo_detenido.as_deref(),
            Some("sin_credenciales_declaradas")
        );
        assert_eq!((simulador.cargas(), simulador.generaciones()), (0, 0));
        assert_eq!(informe.llamadas_espejo_libro, 0);
        let libro = almacen.estado_actual().unwrap();
        assert_eq!(libro.operaciones[0].estado, EstadoOperacion::Reservada);
        assert!(libro.denegaciones.is_empty(), "{:?}", libro.denegaciones);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// AC2: presupuesto caducado detiene antes de autorizar: el
    /// libro queda vacío y el adaptador en cero.
    #[test]
    fn presupuesto_caducado_detiene_antes_de_autorizar() {
        let dir = tmpdir("pres-cad");
        let guia = dir.join("guia.mp4");
        std::fs::write(&guia, b"").unwrap();
        let almacen = almacen_en(&dir);
        let simulador = SimuladorTransporte::nuevo();
        let mut entradas = entradas_base(&dir, &guia);
        entradas.fecha_evaluacion = "2027-01-15".to_string();
        let mut tramite = Tramite::nuevo(dir.join("tramite"), entradas).unwrap();
        let informe = tramite.preparar().unwrap();
        assert_eq!(informe.fase, FASE_PREPARADA);
        let informe = tramite.evaluar_presupuesto().unwrap();
        assert_eq!(informe.fase, FASE_DETENIDA_PRESUPUESTO, "{informe:?}");
        assert_eq!(informe.motivo_detenido.as_deref(), Some("oferta_caducada"));
        assert_eq!(informe.presupuesto.oferta_valida, Some(false));
        assert!(
            informe
                .presupuesto
                .motivos_invalidacion
                .contains(&"oferta_caducada".to_string())
        );
        assert_eq!((simulador.cargas(), simulador.generaciones()), (0, 0));
        let libro = almacen.estado_actual().unwrap();
        assert!(libro.operaciones.is_empty());
        assert_eq!(libro.comprometido_cantidad(), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// AC1: preparación incompatible y sin verificar detienen sin
    /// llamar a nada en ninguno de los dos casos.
    #[test]
    fn preparacion_no_compatible_detiene() {
        for (nombre, ancho, alto, fecha_ref, veredicto, motivo) in [
            (
                "incompatible",
                800,
                600,
                "2026-12-18",
                "incompatible",
                "preparacion_incompatible",
            ),
            (
                "sin-verificar",
                1920,
                1080,
                "2027-02-01",
                "sin_verificar",
                "preparacion_sin_verificar",
            ),
        ] {
            let dir = tmpdir(nombre);
            let guia = dir.join("guia.mp4");
            std::fs::write(&guia, b"").unwrap();
            let almacen = almacen_en(&dir);
            let simulador = SimuladorTransporte::nuevo();
            let mut entradas = entradas_base(&dir, &guia);
            entradas.solicitud = solicitud_referencia(ancho, alto);
            entradas.fecha_referencia = fecha_ref.to_string();
            let mut tramite = Tramite::nuevo(dir.join("tramite"), entradas).unwrap();
            let informe = tramite.preparar().unwrap();
            assert_eq!(informe.fase, FASE_DETENIDA_PREPARACION, "{informe:?}");
            assert_eq!(informe.motivo_detenido.as_deref(), Some(motivo));
            assert_eq!(informe.preparacion.veredicto.as_deref(), Some(veredicto));
            assert!(!informe.preparacion.motivos.is_empty());
            assert_eq!(informe.preparacion.efectos_cargas, 0);
            assert_eq!(informe.preparacion.efectos_generaciones, 0);
            assert_eq!((simulador.cargas(), simulador.generaciones()), (0, 0));
            assert!(almacen.estado_actual().unwrap().operaciones.is_empty());
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    /// AC2: caída tras el envío sin clave de idempotencia declarada:
    /// estado incierto, sin reenvío automático, conciliación única.
    #[test]
    fn caida_tras_envio_exige_conciliacion_sin_reenvio() {
        if !ffmpeg_present() {
            return;
        }
        let dir = tmpdir("caida");
        let guia = make_clip(&dir, "guia.mp4", "testsrc=duration=2:size=576x324:rate=24");
        let resultado = dir.join("resultado.mp4");
        std::fs::copy(&guia, &resultado).unwrap();
        let almacen = almacen_en(&dir);
        let mut simulador = SimuladorTransporte::nuevo();
        assert!(!simulador.idempotencia_declarada());
        simulador.programar(RespuestaProgramadaTransporte::TimeoutTrasAceptar);
        simulador.resultado_para_proximo_envio(&resultado);
        let mut tramite = Tramite::nuevo(dir.join("tramite"), entradas_base(&dir, &guia)).unwrap();
        hasta_autorizada(&mut tramite, &almacen);
        let informe = tramite.enviar(&almacen, &mut simulador).unwrap();
        assert_eq!(informe.fase, FASE_ENVIADA_INCIERTA, "{informe:?}");
        assert!(informe.exige_conciliacion);
        assert_eq!(informe.idempotencia_proveedor_declarada, Some(false));
        let op_id = informe.autorizacion.operacion_id.clone().unwrap();
        let proveedor_id = informe.proveedor_id.clone().unwrap();
        let respuesta_id = informe.respuesta_id.clone().unwrap();
        eprintln!("caida: op={op_id} proveedor={proveedor_id} respuesta={respuesta_id}");
        assert_eq!(proveedor_id, format!("sim-{op_id}-1"));
        assert_eq!(respuesta_id, format!("fake-{op_id}-1"));
        assert_eq!((simulador.cargas(), simulador.generaciones()), (1, 1));
        let libro = almacen.estado_actual().unwrap();
        assert_eq!(
            libro.operaciones[0].estado,
            EstadoOperacion::EnviadaIncierta
        );
        assert_eq!(libro.comprometido_cantidad(), 160);
        let asientos_incierta = libro.asientos.len();

        // Sin conciliación no hay reenvío: denegado, conteos intactos.
        let error = tramite.enviar(&almacen, &mut simulador).unwrap_err();
        assert_eq!(error.code, REENVIO_DENEGADO, "{error}");
        assert_eq!((simulador.cargas(), simulador.generaciones()), (1, 1));

        let informe = tramite
            .conciliar_explicita(&almacen, &mut simulador)
            .unwrap();
        assert_eq!(informe.fase, FASE_CONCILIADA, "{informe:?}");
        assert!(!informe.exige_conciliacion);
        let libro = almacen.estado_actual().unwrap();
        assert_eq!(libro.operaciones[0].estado, EstadoOperacion::Confirmada);
        assert_eq!(libro.comprometido_cantidad(), 160);
        let asientos_confirmada = libro.asientos.len();
        assert!(asientos_confirmada > asientos_incierta);

        // Segunda conciliación del trámite: rechazada, libro intacto.
        let error = tramite
            .conciliar_explicita(&almacen, &mut simulador)
            .unwrap_err();
        assert_eq!(error.code, TRANSICION_INVALIDA, "{error}");
        // Y en el libro, la misma respuesta es un no-op duplicado.
        let misma = RespProv {
            respuesta_id: respuesta_id.clone(),
            operacion_id: op_id.clone(),
            resultado: ResultadoProveedor::Confirmada,
        };
        let duplicada = almacen
            .conciliar("cliente-tramite-036", &op_id, &misma, "2026-12-18")
            .unwrap();
        assert!(!duplicada.aplicada);
        assert_eq!(duplicada.motivo, "respuesta_duplicada");
        assert_eq!(
            almacen.estado_actual().unwrap().asientos.len(),
            asientos_confirmada
        );
        assert_eq!(almacen.comprometido().unwrap().cantidad, 160);

        // Enviar de nuevo sin autorización nueva: denegado también.
        let error = tramite.enviar(&almacen, &mut simulador).unwrap_err();
        assert_eq!(error.code, REENVIO_DENEGADO, "{error}");
        assert_eq!((simulador.cargas(), simulador.generaciones()), (1, 1));

        let informe = tramite.recibir_y_comparar().unwrap();
        assert_eq!(informe.fase, FASE_COMPARADA, "{informe:?}");
        assert_eq!(informe.primer_desvio, None);
        assert_eq!((simulador.cargas(), simulador.generaciones()), (1, 1));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// AC3: la certificación externa exige comprobante atribuible y
    /// autorización independiente; sin ambos, sin verificar siempre.
    /// Con ambos, la capacidad se verifica pero esta ejecución sigue
    /// siendo un contrato simulado.
    #[test]
    fn certificacion_externa_exige_comprobante_y_autorizacion() {
        let dir = tmpdir("cert");
        let guia = dir.join("guia.mp4");
        std::fs::write(&guia, b"").unwrap();
        let mut tramite = Tramite::nuevo(dir.join("tramite"), entradas_base(&dir, &guia)).unwrap();
        let comprobante = ComprobanteAtribuible {
            quien: "operadora-externa-036".to_string(),
            fecha: "2026-12-18".to_string(),
            que_se_ejecuto: "generacion real de prueba contra el proveedor".to_string(),
            huella_blake3: hash_de("comprobante-certificacion-036"),
        };
        let autorizacion = AutorizacionIndependiente {
            quien: "autorizante-externo-036".to_string(),
            fecha: "2026-12-18".to_string(),
            alcance: "certificar la capacidad remota".to_string(),
        };

        let sin_comprobante = tramite
            .registrar_certificacion_externa(CertificacionExterna {
                comprobante: None,
                autorizacion_independiente: Some(autorizacion.clone()),
            })
            .unwrap_err();
        assert_eq!(sin_comprobante.code, SIN_COMPROBANTE, "{sin_comprobante}");
        assert_eq!(
            tramite.informe().capacidad_remota,
            CapacidadRemota::SinVerificar
        );

        let sin_autorizacion = tramite
            .registrar_certificacion_externa(CertificacionExterna {
                comprobante: Some(comprobante.clone()),
                autorizacion_independiente: None,
            })
            .unwrap_err();
        assert_eq!(
            sin_autorizacion.code, SIN_AUTORIZACION_INDEPENDIENTE,
            "{sin_autorizacion}"
        );
        assert_eq!(
            tramite.informe().capacidad_remota,
            CapacidadRemota::SinVerificar
        );

        let no_independiente = tramite
            .registrar_certificacion_externa(CertificacionExterna {
                comprobante: Some(comprobante.clone()),
                autorizacion_independiente: Some(AutorizacionIndependiente {
                    quien: "cliente-tramite-036".to_string(),
                    ..autorizacion.clone()
                }),
            })
            .unwrap_err();
        assert_eq!(
            no_independiente.code, SIN_AUTORIZACION_INDEPENDIENTE,
            "{no_independiente}"
        );
        assert_eq!(
            tramite.informe().capacidad_remota,
            CapacidadRemota::SinVerificar
        );
        assert_eq!(tramite.informe().certificacion, None);

        let informe = tramite
            .registrar_certificacion_externa(CertificacionExterna {
                comprobante: Some(comprobante),
                autorizacion_independiente: Some(autorizacion),
            })
            .unwrap();
        assert_eq!(informe.capacidad_remota, CapacidadRemota::VerificadaExterna);
        assert_eq!(
            informe.naturaleza_ejecucion,
            NaturalezaEjecucion::ContratoSimulado
        );
        let registrada = informe.certificacion.expect("certificacion registrada");
        assert_eq!(registrada.comprobante_quien, "operadora-externa-036");
        assert_eq!(registrada.autorizante_quien, "autorizante-externo-036");
        assert_eq!(
            registrada.comprobante_huella_blake3,
            hash_de("comprobante-certificacion-036")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// AC1 (variante): con una fixture distinta, el comparador
    /// localiza el primer desvío en ambas escalas.
    #[test]
    fn primer_desvio_con_fixture_distinta() {
        if !ffmpeg_present() {
            return;
        }
        let dir = tmpdir("desvio");
        let guia = make_clip(&dir, "guia.mp4", "testsrc=duration=2:size=576x324:rate=24");
        let resultado = make_clip(
            &dir,
            "resultado-rojo.mp4",
            "color=c=red:duration=2:size=576x324:rate=24",
        );
        let almacen = almacen_en(&dir);
        let mut simulador = SimuladorTransporte::nuevo();
        simulador.programar(RespuestaProgramadaTransporte::ExitoInmediato);
        simulador.resultado_para_proximo_envio(&resultado);
        let mut tramite = Tramite::nuevo(dir.join("tramite"), entradas_base(&dir, &guia)).unwrap();
        let informe = tramite
            .ejecutar_completo(&almacen, &mut simulador, 5)
            .unwrap();
        assert_eq!(informe.fase, FASE_COMPARADA, "{informe:?}");
        let desvio = informe.primer_desvio.expect("debe haber primer desvio");
        eprintln!("desvio: {desvio:?}");
        assert_eq!(desvio.guide_frame, 0);
        assert_eq!(desvio.received_frame, 0);
        assert_eq!(desvio.drift_frames, 0);
        assert!(informe.recibida_identity.is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Guardián de estilo: una referencia declarada `Reveladora`
    /// detiene el trámite antes de autorizar, sin reserva ni envío.
    #[test]
    fn guardian_reveladora_detiene_sin_reserva() {
        let dir = tmpdir("guardian");
        let guia = dir.join("guia.mp4");
        std::fs::write(&guia, b"").unwrap();
        let almacen = almacen_en(&dir);
        let simulador = SimuladorTransporte::nuevo();
        let mut entradas = entradas_base(&dir, &guia);
        entradas.materiales[1].clasificacion = Clasificacion::Reveladora;
        let mut tramite = Tramite::nuevo(dir.join("tramite"), entradas).unwrap();
        tramite.preparar().unwrap();
        tramite.evaluar_presupuesto().unwrap();
        let informe = tramite.autorizar(&almacen).unwrap();
        assert_eq!(informe.fase, FASE_DETENIDA_GUARDIAN, "{informe:?}");
        assert_eq!(
            informe.motivo_detenido.as_deref(),
            Some("referencia_reveladora:aspecto-puerto-escena")
        );
        assert_eq!((simulador.cargas(), simulador.generaciones()), (0, 0));
        assert!(almacen.estado_actual().unwrap().operaciones.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
