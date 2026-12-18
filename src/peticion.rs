//! Preparación local de una petición compatible con un proveedor de
//! generación de vídeo, sin subir recursos ni generar nada (SAI-031).
//!
//! La preparación es una función pura sobre datos: recibe una
//! solicitud (modo, duración declarada por fotogramas y ritmo
//! racional, resolución objetivo, referencias separadas por rol,
//! fotogramas inicial y final pedidos y controles exigidos) y un
//! catálogo de proveedor fechable y sustituible, y produce un plan
//! serializable con veredicto, motivos, pérdidas de control,
//! ajuste fraccionario con números y presupuesto en unidades de la
//! operación. Por construcción no existe camino de red, de proceso
//! ni de escritura en este módulo: ningún envío es posible desde
//! aquí, y el plan declara `efectos` con cero cargas y cero
//! generaciones siempre.
//!
//! El catálogo de referencia (`happywan-ref-2026-12`, fixture
//! sintética fechada en `tests/fixtures/`) codifica únicamente
//! condiciones de prueba documentadas; no son condiciones reales de
//! HappyWan ni de ningún proveedor, y la compatibilidad real con un
//! proveedor no se verifica en este incremento. Otro catálogo se
//! sustituye como dato, sin tocar código; un catálogo desconocido
//! (identificador o versión no reconocidos) o fuera de su vigencia
//! declarada nunca produce un veredicto de compatible.
//!
//! Los roles de aspecto reutilizan el vocabulario de SAI-029
//! (`estilo`, `escena`, `sujeto`, nombres de cable idénticos a
//! `crate::estilo::Rol`); el tipo local existe solo porque en este
//! incremento `src/main.rs` no se toca y el cableado CLI queda
//! pendiente tras integrar SAI-027 (criterio SAI-019): al cablear,
//! los roles declarados en estilo se convertirán a estos nombres
//! sin cambiar el JSON del plan.
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::error::Error;
use std::fmt;

/// Identificador del esquema del plan de petición.
pub const SCHEMA: &str = "saiakera.peticion.v1";
/// Identificador del esquema del catálogo de proveedor.
pub const CATALOGO_SCHEMA: &str = "saiakera.catalogo-proveedor.v1";
/// Identificador del catálogo de referencia sintético fechado.
pub const CATALOGO_REFERENCIA_ID: &str = "happywan-ref-2026-12";
/// Versión reconocida del catálogo de referencia.
pub const CATALOGO_VERSION_RECONOCIDA: u32 = 1;
/// Catálogo de referencia sintético, como dato fechado sustituible.
pub const CATALOGO_REFERENCIA_JSON: &str =
    include_str!("../tests/fixtures/catalogo-happywan-ref-2026-12.json");

/// Los argumentos no son utilizables.
pub const INVALID_ARGUMENT: &str = "invalid_argument";
/// El catálogo no cumple el contrato (estructura o fechas inválidas).
pub const INVALID_CATALOG: &str = "invalid_catalog";
/// Un ritmo declarado es nulo o sale del presupuesto de componentes.
pub const INVALID_RITMO: &str = "invalid_ritmo";
/// Dos referencias declaran el mismo identificador.
pub const DUPLICATE_ID: &str = "duplicate_id";

/// Presupuesto de cada componente de un ritmo racional (como en `film`).
pub const MAX_RATE_COMPONENT: u32 = 1_000_000;

/// Error de preparación con código estable, mensaje y ruta del dato.
#[derive(Debug, Clone)]
pub struct PeticionError {
    /// Código estable, legible sin interpretar texto humano.
    pub code: &'static str,
    /// Explicación para la persona que lee el error.
    pub message: String,
    /// Ruta del dato que falla, como `referencias_movimiento[1].id`.
    pub path: Option<String>,
}
impl PeticionError {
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
impl fmt::Display for PeticionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.path {
            Some(p) => write!(f, "{}: {} ({})", self.code, self.message, p),
            None => write!(f, "{}: {}", self.code, self.message),
        }
    }
}
impl Error for PeticionError {}
impl Serialize for PeticionError {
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

/// Máximo común divisor por Euclides, para reducir fracciones exactas.
fn gcd(mut a: u128, mut b: u128) -> u128 {
    while b != 0 {
        let r = a % b;
        a = b;
        b = r;
    }
    a
}

/// Fecha ISO `AAAA-MM-DD` válida en forma (dígitos y guiones en su
/// sitio); la comparación lexicográfica de este formato es cronológica.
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

/// Tasa de fotogramas racional exacta, en fotogramas por segundo:
/// la misma superficie de reloj que `film::FrameRate`, repetida aquí
/// porque este incremento no cablea módulos entre sí (ver cabecera).
/// `24000/1001` se guarda sin pasar por un entero ni por un flotante.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Ritmo {
    /// Numerador de la tasa (fotogramas por periodo declarado).
    pub numerador: u32,
    /// Denominador de la tasa.
    pub denominador: u32,
}
impl Ritmo {
    fn validar(self, ruta: &str) -> Result<(), PeticionError> {
        if self.numerador == 0
            || self.denominador == 0
            || self.numerador > MAX_RATE_COMPONENT
            || self.denominador > MAX_RATE_COMPONENT
        {
            return Err(PeticionError::con_ruta(
                INVALID_RITMO,
                format!(
                    "El ritmo {}/{} es nulo o sale del presupuesto de componentes (máximo {MAX_RATE_COMPONENT})",
                    self.numerador, self.denominador
                ),
                ruta.to_string(),
            ));
        }
        Ok(())
    }
}

/// Segundos exactos como fracción reducida `numerador / denominador`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FraccionSegundos {
    /// Numerador tras reducir.
    pub numerador: u64,
    /// Denominador tras reducir.
    pub denominador: u64,
}
impl FraccionSegundos {
    /// La fracción es un número entero de segundos.
    pub fn es_entero(self) -> bool {
        self.denominador == 1
    }
    /// `true` si la fracción supera estrictamente `entero` segundos.
    fn supera_entero(self, entero: u64) -> bool {
        u128::from(self.numerador) > u128::from(entero) * u128::from(self.denominador)
    }
}

/// Duración declarada de un material: fotogramas sobre un ritmo
/// racional. Es el mismo par (fotogramas, ritmo) que producen la
/// guía y el ensayo; el plan trabaja sobre estos metadatos, nunca
/// sobre píxeles ni sobre ficheros.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DuracionDeclarada {
    /// Fotogramas del material.
    pub fotogramas: u64,
    /// Ritmo del material.
    pub ritmo: Ritmo,
}
impl DuracionDeclarada {
    /// Segundos exactos del material, como fracción reducida.
    pub fn segundos(self) -> Result<FraccionSegundos, PeticionError> {
        let num = u128::from(self.ritmo.denominador) * u128::from(self.fotogramas);
        let den = u128::from(self.ritmo.numerador.max(1));
        let g = gcd(num, den).max(1);
        let (n, d) = (num / g, den / g);
        let a_u64 = |v: u128| {
            u64::try_from(v).map_err(|_| {
                PeticionError::new(
                    INVALID_ARGUMENT,
                    "La duración declarada sale del presupuesto de representación exacta",
                )
            })
        };
        Ok(FraccionSegundos {
            numerador: a_u64(n)?,
            denominador: a_u64(d)?,
        })
    }
    fn validar(self, ruta: &str) -> Result<(), PeticionError> {
        self.ritmo.validar(&format!("{ruta}.ritmo"))?;
        if self.fotogramas == 0 {
            return Err(PeticionError::con_ruta(
                INVALID_ARGUMENT,
                "Una duración declarada con cero fotogramas no describe material alguno",
                format!("{ruta}.fotogramas"),
            ));
        }
        let _ = self.segundos()?;
        Ok(())
    }
}

/// Modo de la petición preparada. `edicion` es el único modo que
/// conserva por contrato la duración exacta de la fuente.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Modo {
    /// Generar desde una descripción, sin material de partida.
    TextoAVideo,
    /// Generar a partir de un fotograma inicial declarado.
    ImagenAVideo,
    /// Generar guiado por referencias de movimiento y de aspecto.
    Referencia,
    /// Editar la fuente conservando su duración exacta.
    Edicion,
}
impl Modo {
    /// Nombre estable del modo, para motivos y pérdidas.
    pub fn nombre(self) -> &'static str {
        match self {
            Modo::TextoAVideo => "texto_a_video",
            Modo::ImagenAVideo => "imagen_a_video",
            Modo::Referencia => "referencia",
            Modo::Edicion => "edicion",
        }
    }
}

/// Control cuyo soporte se exige o se declara perdido. El universo
/// es cerrado a propósito: una exigencia fuera de este vocabulario
/// no se puede preparar, y una pérdida fuera de él no se puede
/// declarar; ambas imposibilidades son visibles, no silenciosas.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Control {
    /// Conservar la trayectoria de cámara declarada.
    Camara,
    /// Conservar el movimiento del sujeto de la fuente.
    Movimiento,
    /// Conservar la duración exacta de la fuente.
    DuracionFuente,
    /// Conservar el aspecto de las referencias declaradas.
    Aspecto,
}
impl Control {
    /// Nombre estable del control.
    pub fn nombre(self) -> &'static str {
        match self {
            Control::Camara => "camara",
            Control::Movimiento => "movimiento",
            Control::DuracionFuente => "duracion_fuente",
            Control::Aspecto => "aspecto",
        }
    }
    /// Todo el universo declarado, en orden estable.
    pub const TODOS: [Control; 4] = [
        Control::Camara,
        Control::Movimiento,
        Control::DuracionFuente,
        Control::Aspecto,
    ];
}

/// Rol de una referencia de aspecto. Los nombres de cable son los
/// de `crate::estilo::Rol` (SAI-029): esta enumeración no introduce
/// una segunda taxonomía, es el mismo vocabulario esperado en el
/// cableado posterior (ver la cabecera del módulo).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum RolAspecto {
    /// Aspecto visual general del plano o rango.
    Estilo,
    /// La escena en la que transcurre la acción.
    Escena,
    /// El sujeto de la acción.
    Sujeto,
}
impl RolAspecto {
    /// Nombre estable del rol, idéntico a `estilo::Rol::nombre`.
    pub fn nombre(self) -> &'static str {
        match self {
            RolAspecto::Estilo => "estilo",
            RolAspecto::Escena => "escena",
            RolAspecto::Sujeto => "sujeto",
        }
    }
    /// Rol desde su nombre de cable (`estilo`, `escena`, `sujeto`).
    pub fn desde_nombre(nombre: &str) -> Option<Self> {
        match nombre {
            "estilo" => Some(RolAspecto::Estilo),
            "escena" => Some(RolAspecto::Escena),
            "sujeto" => Some(RolAspecto::Sujeto),
            _ => None,
        }
    }
}

/// Política explícita ante una duración no entera en segundos,
/// cuando el catálogo exige segundos enteros. El plan declara
/// siempre la política aplicada y sus números; sin política
/// declarada no hay ajuste silencioso.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "tipo", rename_all = "snake_case", deny_unknown_fields)]
pub enum PoliticaFraccionario {
    /// Recortar al número entero de segundos inferior, en
    /// fotogramas enteros; el plan declara el desplazamiento.
    RecortarAlEntero,
    /// Ampliar hasta el segundo entero superior y añadir el margen
    /// de fotogramas declarado; el plan declara la ampliación.
    AmpliarConMargen {
        /// Fotogramas de margen añadidos tras alcanzar el entero.
        margen_fotogramas: u64,
    },
    /// No ajustar: válido solo si la duración ya es entera (o en
    /// modo edición, que conserva la fuente exacta por contrato).
    Conservar,
    /// Rechazar la combinación si la duración no es entera.
    RechazarSiFraccionario,
}

/// Resolución objetivo declarada, en píxeles.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Resolucion {
    /// Ancho en píxeles.
    pub ancho: u32,
    /// Alto en píxeles.
    pub alto: u32,
}

/// Referencia de movimiento: un vídeo declarado del que se pide
/// guiar el movimiento o la cámara. Cuenta contra el límite de
/// referencias de movimiento independientes del catálogo, no contra
/// el de aspecto: los roles nunca se funden en un solo recuento.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RefMovimiento {
    /// Identificador declarado de la referencia.
    pub id: String,
    /// Duración declarada de la referencia (fotogramas y ritmo).
    pub duracion: DuracionDeclarada,
}

/// Referencia de aspecto: una imagen declarada con su rol de
/// SAI-029 (estilo, escena o sujeto).
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RefAspecto {
    /// Identificador declarado de la referencia.
    pub id: String,
    /// Rol declarado de la imagen.
    pub rol: RolAspecto,
}

/// Solicitud de preparación: el material declarado del que se
/// deriva el plan. Todos los campos son datos declarados por el
/// operador; ninguno se lee de un fichero ni se infiere.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Solicitud {
    /// Modo de la petición.
    pub modo: Modo,
    /// Duración declarada de la fuente (guía, ensayo o film).
    pub fuente: DuracionDeclarada,
    /// Resolución objetivo.
    pub resolucion_objetivo: Resolucion,
    /// Referencias de movimiento, en orden declarado.
    #[serde(default)]
    pub referencias_movimiento: Vec<RefMovimiento>,
    /// Referencias de aspecto, con su rol, en orden declarado.
    #[serde(default)]
    pub referencias_aspecto: Vec<RefAspecto>,
    /// Fotograma inicial pedido, como etiqueta declarada.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fotograma_inicial: Option<String>,
    /// Fotograma final pedido, como etiqueta declarada.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fotograma_final: Option<String>,
    /// Controles que esta petición exige; si el modo o el catálogo
    /// no los soportan, el plan es incompatible con la pérdida
    /// nombrada, nunca compatible en silencio.
    #[serde(default)]
    pub controles_exigidos: Vec<Control>,
    /// Política ante una duración fraccionaria.
    #[serde(default = "PoliticaFraccionario::predeterminada")]
    pub politica_fraccionario: PoliticaFraccionario,
}
impl PoliticaFraccionario {
    fn predeterminada() -> Self {
        PoliticaFraccionario::Conservar
    }
}

/// Límites declarados de un modo en un catálogo: todo dato, nada en
/// código. Sustituir un catálogo es sustituir este documento.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LimitesModo {
    /// Modo al que aplican los límites.
    pub modo: Modo,
    /// Duración máxima de salida, en segundos enteros.
    pub duracion_maxima_s: u64,
    /// Duración máxima de cada referencia de movimiento, en
    /// segundos enteros. Una única guía larga dentro de este límite
    /// es una referencia válida; partirla no la hace más compatible.
    pub duracion_maxima_referencia_s: u64,
    /// Máximo de referencias de movimiento independientes.
    pub max_referencias_movimiento: usize,
    /// Máximo de referencias de aspecto.
    pub max_referencias_aspecto: usize,
    /// El modo admite un fotograma inicial declarado.
    pub admite_fotograma_inicial: bool,
    /// El modo admite un fotograma final declarado.
    pub admite_fotograma_final: bool,
    /// Resoluciones objetivo admitidas.
    pub resoluciones: Vec<Resolucion>,
    /// Controles que el modo garantiza en esta declaración.
    pub controles_soportados: Vec<Control>,
}

/// Documento de catálogo de un proveedor, fechable y sustituible:
/// identificador, versión, fecha de declaración y ventana de
/// vigencia, más los límites por modo. La ventana manda: fuera de
/// ella el catálogo no anuncia compatibilidad de nada.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CatalogoProveedor {
    /// Esquema del documento de catálogo.
    pub schema: String,
    /// Identificador del catálogo.
    pub id: String,
    /// Versión del catálogo.
    pub version: u32,
    /// Nombre declarado del catálogo.
    pub nombre: String,
    /// Fecha de declaración del catálogo, `AAAA-MM-DD`.
    pub fecha: String,
    /// Primer día de vigencia, inclusive.
    pub vigente_desde: String,
    /// Último día de vigencia, inclusive.
    pub vigente_hasta: String,
    /// El catálogo exige duraciones enteras en segundos; ante una
    /// duración fraccionaria manda la política declarada en la
    /// solicitud, y el plan muestra sus números.
    pub duraciones_en_segundos_enteros: bool,
    /// Límites por modo declarados.
    pub modos: Vec<LimitesModo>,
}
impl CatalogoProveedor {
    fn limites(&self, modo: Modo) -> Option<&LimitesModo> {
        self.modos.iter().find(|m| m.modo == modo)
    }
    fn validar(&self) -> Result<(), PeticionError> {
        if self.schema != CATALOGO_SCHEMA {
            return Err(PeticionError::new(
                INVALID_CATALOG,
                format!(
                    "El esquema del catálogo es «{}», no «{CATALOGO_SCHEMA}»",
                    self.schema
                ),
            ));
        }
        if !identificador_valido(&self.id) {
            return Err(PeticionError::con_ruta(
                INVALID_CATALOG,
                "El identificador del catálogo está vacío o contiene espacios",
                "id".to_string(),
            ));
        }
        for (campo, valor) in [
            ("fecha", &self.fecha),
            ("vigente_desde", &self.vigente_desde),
            ("vigente_hasta", &self.vigente_hasta),
        ] {
            if !fecha_valida(valor) {
                return Err(PeticionError::con_ruta(
                    INVALID_CATALOG,
                    format!("La fecha {campo} «{valor}» no tiene la forma AAAA-MM-DD"),
                    campo.to_string(),
                ));
            }
        }
        if self.vigente_desde > self.vigente_hasta {
            return Err(PeticionError::new(
                INVALID_CATALOG,
                format!(
                    "La ventana de vigencia está invertida: {} .. {}",
                    self.vigente_desde, self.vigente_hasta
                ),
            ));
        }
        for (i, limite) in self.modos.iter().enumerate() {
            for (j, res) in limite.resoluciones.iter().enumerate() {
                if res.ancho == 0 || res.alto == 0 {
                    return Err(PeticionError::con_ruta(
                        INVALID_CATALOG,
                        "Una resolución admitida no puede tener píxeles a cero",
                        format!("modos[{i}].resoluciones[{j}]"),
                    ));
                }
            }
        }
        Ok(())
    }
}

/// El catálogo de referencia sintético fechado, parseado desde su
/// fixture declarada. Es un dato sustituible: quien prepare otra
/// petición puede pasar otro `CatalogoProveedor` sin tocar código.
pub fn catalogo_referencia() -> Result<CatalogoProveedor, PeticionError> {
    let catalogo: CatalogoProveedor = serde_json::from_str(CATALOGO_REFERENCIA_JSON)
        .map_err(|e| PeticionError::new(INVALID_CATALOG, e.to_string()))?;
    catalogo.validar()?;
    Ok(catalogo)
}

/// Veredicto del plan. `sin_verificar` es el resultado ante un
/// catálogo desconocido o fuera de vigencia: nunca se anuncia
/// compatibilidad que no se ha podido comprobar contra un catálogo
/// reconocido y vigente.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Veredicto {
    /// La combinación cumple el catálogo aplicado, con las pérdidas declaradas.
    Compatible,
    /// La combinación única se rechaza, con los motivos nombrados.
    Incompatible,
    /// No se anuncia compatibilidad: catálogo desconocido, fuera de
    /// vigencia, o sin límites declarados para el modo pedido.
    SinVerificar,
}
impl Veredicto {
    /// Nombre estable del veredicto.
    pub fn nombre(self) -> &'static str {
        match self {
            Veredicto::Compatible => "compatible",
            Veredicto::Incompatible => "incompatible",
            Veredicto::SinVerificar => "sin_verificar",
        }
    }
}

/// Estado del catálogo aplicado en la fecha de referencia.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum EstadoCatalogo {
    /// Identificador y versión reconocidos, dentro de la vigencia.
    Vigente,
    /// Identificador o versión no reconocidos.
    Desconocido,
    /// Reconocido, pero la fecha de referencia sale de la ventana.
    FueraDeVigencia,
}

/// Pérdida de control explícita: qué no puede garantizarse en este
/// modo y catálogo, nombrado. Nunca se omite en silencio.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PerdidaControl {
    /// Nombre del control o del elemento perdido (`camara`,
    /// `movimiento`, `duracion_fuente`, `aspecto`,
    /// `fotograma_final`, …).
    pub nombre: String,
    /// Qué significa la pérdida para esta petición.
    pub descripcion: String,
}

/// Ajuste fraccionario aplicado, con los números antes y después:
/// fotogramas, desplazamiento y segundos exactos de cada lado.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AjusteFraccionario {
    /// Política aplicada (en edición, siempre la conservación exacta).
    pub politica: PoliticaFraccionario,
    /// Fotogramas de la fuente, antes del ajuste.
    pub fotogramas_antes: u64,
    /// Fotogramas resultantes, después del ajuste.
    pub fotogramas_despues: u64,
    /// Desplazamiento en fotogramas (`despues - antes`).
    pub diferencia_fotogramas: i64,
    /// Segundos exactos de la fuente, antes del ajuste.
    pub segundos_antes: FraccionSegundos,
    /// Segundos exactos resultantes, después del ajuste.
    pub segundos_despues: FraccionSegundos,
    /// La duración de la fuente ya era entera en segundos.
    pub ya_era_entera: bool,
    /// Descripción legible del ajuste y de su desplazamiento.
    pub descripcion: String,
}

/// Presupuesto de la operación en unidades declaradas (decision-005
/// del home: producción sustituible con presupuesto por operación),
/// sin convertirlo en requisito ni precio de ningún proveedor
/// concreto: conteos de referencias y segundos de la operación.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Presupuesto {
    /// Referencias de movimiento de la petición única.
    pub referencias_movimiento: usize,
    /// Referencias de aspecto de la petición única.
    pub referencias_aspecto: usize,
    /// Fotogramas resultantes de la petición única.
    pub fotogramas_resultantes: u64,
    /// Segundos resultantes (unidades de operación temporal).
    pub segundos_resultantes: FraccionSegundos,
    /// Peticiones viables si la combinación única se divide:
    /// una única petición cuando no hace falta dividir.
    pub peticiones_en_la_division: usize,
}

/// Una petición viable dentro de una división ofrecida.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GrupoDivision {
    /// Identificadores de las referencias de movimiento del grupo,
    /// en el orden declarado.
    pub referencias_movimiento: Vec<String>,
}

/// División ofrecida por separado: la combinación única se rechaza
/// y el plan declara en qué peticiones viables se descompone,
/// conservando el orden y el resto de parámetros de la solicitud.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DivisionSugerida {
    /// Peticiones viables resultantes, en orden.
    pub peticiones: Vec<GrupoDivision>,
}

/// Efectos de la preparación, declarados por construcción: el
/// módulo no tiene camino de red, proceso ni escritura, así que
/// toda preparación sale con cero cargas y cero generaciones.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EfectosDeclarados {
    /// Cargas de material a un proveedor: siempre cero aquí.
    pub cargas: u64,
    /// Generaciones solicitadas: siempre cero aquí.
    pub generaciones: u64,
}

/// Plan de petición preparado: el documento local completo. Describe
/// modo, duración resultante, resolución objetivo, referencias por
/// rol en campos separados (movimiento, aspecto, fotograma inicial
/// y fotograma final nunca se funden), pérdidas de control,
/// veredicto con motivos, división ofrecida si la hay, presupuesto
/// en unidades de la operación y efectos declarados (cero).
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PlanPeticion {
    /// Esquema del plan.
    pub schema: String,
    /// Catálogo aplicado: identificador declarado.
    pub catalogo_id: String,
    /// Catálogo aplicado: versión declarada.
    pub catalogo_version: u32,
    /// Catálogo aplicado: fecha de declaración.
    pub catalogo_fecha: String,
    /// Estado del catálogo en la fecha de referencia de la preparación.
    pub estado_catalogo: EstadoCatalogo,
    /// Fecha de referencia declarada para esta preparación.
    pub fecha_referencia: String,
    /// Modo de la petición.
    pub modo: Modo,
    /// Veredicto de la combinación única.
    pub veredicto: Veredicto,
    /// Motivos del rechazo o de la falta de verificación, si los hay.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub motivos: Vec<String>,
    /// Pérdidas de control explícitas de este modo y catálogo.
    pub perdidas_control: Vec<PerdidaControl>,
    /// Duración declarada de la fuente.
    pub duracion_fuente: DuracionDeclarada,
    /// Segundos exactos de la fuente.
    pub segundos_fuente: FraccionSegundos,
    /// Fotogramas resultantes tras el ajuste declarado.
    pub fotogramas_resultantes: u64,
    /// Segundos exactos resultantes.
    pub segundos_resultantes: FraccionSegundos,
    /// Ajuste fraccionario aplicado, con sus números.
    pub ajuste_fraccionario: AjusteFraccionario,
    /// Resolución objetivo de la petición.
    pub resolucion_objetivo: Resolucion,
    /// Referencias de movimiento declaradas, en orden.
    pub referencias_movimiento: Vec<RefMovimiento>,
    /// Referencias de aspecto declaradas, con su rol, en orden.
    pub referencias_aspecto: Vec<RefAspecto>,
    /// Fotograma inicial pedido, si lo hay.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fotograma_inicial: Option<String>,
    /// Fotograma final pedido, si lo hay.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fotograma_final: Option<String>,
    /// División ofrecida por separado, si la combinación única no cabe.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub division: Option<DivisionSugerida>,
    /// Presupuesto en unidades de la operación, sin proveedor concreto.
    pub presupuesto: Presupuesto,
    /// Efectos de la preparación: cero cargas, cero generaciones.
    pub efectos: EfectosDeclarados,
}

fn validar_solicitud(solicitud: &Solicitud) -> Result<(), PeticionError> {
    solicitud.fuente.validar("fuente")?;
    if solicitud.resolucion_objetivo.ancho == 0 || solicitud.resolucion_objetivo.alto == 0 {
        return Err(PeticionError::con_ruta(
            INVALID_ARGUMENT,
            "La resolución objetivo no puede tener píxeles a cero",
            "resolucion_objetivo".to_string(),
        ));
    }
    let mut vistos: Vec<&str> = Vec::new();
    for (i, referencia) in solicitud.referencias_movimiento.iter().enumerate() {
        let ruta = format!("referencias_movimiento[{i}]");
        if !identificador_valido(&referencia.id) {
            return Err(PeticionError::con_ruta(
                INVALID_ARGUMENT,
                "El identificador de la referencia de movimiento está vacío o contiene espacios",
                format!("{ruta}.id"),
            ));
        }
        if vistos.contains(&referencia.id.as_str()) {
            return Err(PeticionError::con_ruta(
                DUPLICATE_ID,
                format!(
                    "La referencia de movimiento «{}» está declarada dos veces",
                    referencia.id
                ),
                format!("{ruta}.id"),
            ));
        }
        vistos.push(&referencia.id);
        referencia.duracion.validar(&format!("{ruta}.duracion"))?;
    }
    let mut vistos_aspecto: Vec<&str> = Vec::new();
    for (i, referencia) in solicitud.referencias_aspecto.iter().enumerate() {
        let ruta = format!("referencias_aspecto[{i}]");
        if !identificador_valido(&referencia.id) {
            return Err(PeticionError::con_ruta(
                INVALID_ARGUMENT,
                "El identificador de la referencia de aspecto está vacío o contiene espacios",
                format!("{ruta}.id"),
            ));
        }
        if vistos_aspecto.contains(&referencia.id.as_str()) {
            return Err(PeticionError::con_ruta(
                DUPLICATE_ID,
                format!(
                    "La referencia de aspecto «{}» está declarada dos veces",
                    referencia.id
                ),
                format!("{ruta}.id"),
            ));
        }
        vistos_aspecto.push(&referencia.id);
    }
    for (campo, etiqueta) in [
        ("fotograma_inicial", &solicitud.fotograma_inicial),
        ("fotograma_final", &solicitud.fotograma_final),
    ] {
        if let Some(etiqueta) = etiqueta
            && !identificador_valido(etiqueta)
        {
            return Err(PeticionError::con_ruta(
                INVALID_ARGUMENT,
                "La etiqueta del fotograma pedido está vacía o contiene espacios",
                campo.to_string(),
            ));
        }
    }
    if let PoliticaFraccionario::AmpliarConMargen {
        margen_fotogramas: 0,
    } = solicitud.politica_fraccionario
    {
        return Err(PeticionError::con_ruta(
            INVALID_ARGUMENT,
            "Ampliar con margen exige un margen declarado de al menos un fotograma",
            "politica_fraccionario.margen_fotogramas".to_string(),
        ));
    }
    Ok(())
}

fn estado_del_catalogo(
    catalogo: &CatalogoProveedor,
    fecha_referencia: &str,
) -> (EstadoCatalogo, Option<String>) {
    if catalogo.id != CATALOGO_REFERENCIA_ID || catalogo.version != CATALOGO_VERSION_RECONOCIDA {
        return (
            EstadoCatalogo::Desconocido,
            Some(format!(
                "Catálogo desconocido «{}» versión {}: no se anuncia compatibilidad sin un catálogo reconocido",
                catalogo.id, catalogo.version
            )),
        );
    }
    if fecha_referencia < catalogo.vigente_desde.as_str()
        || fecha_referencia > catalogo.vigente_hasta.as_str()
    {
        return (
            EstadoCatalogo::FueraDeVigencia,
            Some(format!(
                "El catálogo «{}» rige de {} a {} y la fecha de referencia declarada es {}: fuera de vigencia no se anuncia compatibilidad",
                catalogo.id, catalogo.vigente_desde, catalogo.vigente_hasta, fecha_referencia
            )),
        );
    }
    (EstadoCatalogo::Vigente, None)
}

/// Fotogramas enteros que ocupan `segundos_enteros` segundos a un
/// ritmo dado, redondeando hacia abajo (`floor`) o hacia arriba
/// (`ceil`) según pida la política.
fn fotogramas_para_segundos(
    segundos_enteros: u128,
    ritmo: Ritmo,
    hacia_arriba: bool,
) -> Result<u64, PeticionError> {
    let num = segundos_enteros * u128::from(ritmo.numerador);
    let den = u128::from(ritmo.denominador);
    let valor = if hacia_arriba {
        num.div_ceil(den)
    } else {
        num / den
    };
    u64::try_from(valor).map_err(|_| {
        PeticionError::new(
            INVALID_ARGUMENT,
            "El ajuste fraccionario sale del presupuesto de representación exacta",
        )
    })
}

/// Calcula el ajuste fraccionario de la fuente. En modo edición la
/// política es siempre conservar: la duración resultante es la
/// duración fuente exacta, mismo intervalo del reloj. Fuera de
/// edición manda la política declarada; el llamador decide con los
/// números si esa política es admisible para el catálogo.
fn calcular_ajuste(solicitud: &Solicitud) -> Result<AjusteFraccionario, PeticionError> {
    let segundos_antes = solicitud.fuente.segundos()?;
    let ya_era_entera = segundos_antes.es_entero();
    let politica = if solicitud.modo == Modo::Edicion {
        PoliticaFraccionario::Conservar
    } else {
        solicitud.politica_fraccionario
    };
    let fotogramas_despues = match politica {
        PoliticaFraccionario::Conservar | PoliticaFraccionario::RechazarSiFraccionario => {
            solicitud.fuente.fotogramas
        }
        PoliticaFraccionario::RecortarAlEntero => {
            let enteros = u128::from(segundos_antes.numerador / segundos_antes.denominador);
            fotogramas_para_segundos(enteros, solicitud.fuente.ritmo, false)?
        }
        PoliticaFraccionario::AmpliarConMargen { margen_fotogramas } => {
            let techo = u128::from(segundos_antes.numerador)
                .div_ceil(u128::from(segundos_antes.denominador));
            fotogramas_para_segundos(techo, solicitud.fuente.ritmo, true)?
                .checked_add(margen_fotogramas)
                .ok_or_else(|| {
                    PeticionError::new(
                        INVALID_ARGUMENT,
                        "El ajuste fraccionario sale del presupuesto de representación exacta",
                    )
                })?
        }
    };
    let duracion_despues = DuracionDeclarada {
        fotogramas: fotogramas_despues,
        ritmo: solicitud.fuente.ritmo,
    };
    let segundos_despues = if fotogramas_despues == 0 {
        FraccionSegundos {
            numerador: 0,
            denominador: 1,
        }
    } else {
        duracion_despues.segundos()?
    };
    let diferencia = i64::try_from(fotogramas_despues).unwrap_or(i64::MAX)
        - i64::try_from(solicitud.fuente.fotogramas).unwrap_or(i64::MAX);
    let descripcion = match politica {
        PoliticaFraccionario::Conservar if solicitud.modo == Modo::Edicion => format!(
            "Edición: se conserva la duración exacta de la fuente ({} fotogramas, {}/{} s); ninguna política de recorte se aplica en este modo",
            solicitud.fuente.fotogramas, segundos_antes.numerador, segundos_antes.denominador
        ),
        PoliticaFraccionario::Conservar => {
            if ya_era_entera {
                format!(
                    "Sin ajuste: la fuente ya dura un número entero de segundos ({} fotogramas, {}/{} s)",
                    solicitud.fuente.fotogramas,
                    segundos_antes.numerador,
                    segundos_antes.denominador
                )
            } else {
                format!(
                    "Sin ajuste declarado: la fuente dura {}/{} s en {} fotogramas y la política es conservar; si el catálogo exige segundos enteros, la combinación se rechaza",
                    segundos_antes.numerador,
                    segundos_antes.denominador,
                    solicitud.fuente.fotogramas
                )
            }
        }
        PoliticaFraccionario::RechazarSiFraccionario => format!(
            "Política rechazar_si_fraccionario: la fuente dura {}/{} s en {} fotogramas; {}",
            segundos_antes.numerador,
            segundos_antes.denominador,
            solicitud.fuente.fotogramas,
            if ya_era_entera {
                "es entera y se conserva tal cual"
            } else {
                "no es entera y la combinación se rechaza"
            }
        ),
        PoliticaFraccionario::RecortarAlEntero => format!(
            "Recortar al entero: de {} fotogramas ({}/{} s) a {} fotogramas ({}/{} s), desplazamiento de {} fotogramas",
            solicitud.fuente.fotogramas,
            segundos_antes.numerador,
            segundos_antes.denominador,
            fotogramas_despues,
            segundos_despues.numerador,
            segundos_despues.denominador,
            diferencia
        ),
        PoliticaFraccionario::AmpliarConMargen { margen_fotogramas } => format!(
            "Ampliar con margen de {} fotogramas: de {} fotogramas ({}/{} s) a {} fotogramas ({}/{} s), desplazamiento de {} fotogramas",
            margen_fotogramas,
            solicitud.fuente.fotogramas,
            segundos_antes.numerador,
            segundos_antes.denominador,
            fotogramas_despues,
            segundos_despues.numerador,
            segundos_despues.denominador,
            diferencia
        ),
    };
    Ok(AjusteFraccionario {
        politica,
        fotogramas_antes: solicitud.fuente.fotogramas,
        fotogramas_despues,
        diferencia_fotogramas: diferencia,
        segundos_antes,
        segundos_despues,
        ya_era_entera,
        descripcion,
    })
}

/// Prepara el plan de petición de una solicitud contra un catálogo,
/// en una fecha de referencia declarada. Es una función pura sobre
/// datos: no lee ni escribe ficheros, no lanza procesos y no abre
/// camino de red alguno; el plan resultante declara cero cargas y
/// cero generaciones por construcción.
///
/// Errores estructurales (argumentos o catálogo inválidos) salen
/// como `Err` con código estable. Los conflictos de compatibilidad
/// salen como un plan `Ok` con veredicto incompatible o sin
/// verificar y los motivos nombrados: una combinación incompatible
/// nunca se marca compatible en silencio, y cuando el exceso es de
/// referencias de movimiento el plan ofrece la división por separado.
pub fn preparar(
    catalogo: &CatalogoProveedor,
    solicitud: &Solicitud,
    fecha_referencia: &str,
) -> Result<PlanPeticion, PeticionError> {
    if !fecha_valida(fecha_referencia) {
        return Err(PeticionError::con_ruta(
            INVALID_ARGUMENT,
            format!("La fecha de referencia «{fecha_referencia}» no tiene la forma AAAA-MM-DD"),
            "fecha_referencia".to_string(),
        ));
    }
    catalogo.validar()?;
    validar_solicitud(solicitud)?;
    let (estado, motivo_estado) = estado_del_catalogo(catalogo, fecha_referencia);
    let segundos_fuente = solicitud.fuente.segundos()?;
    let ajuste = calcular_ajuste(solicitud)?;
    let mut motivos: Vec<String> = Vec::new();
    if let Some(motivo) = motivo_estado {
        motivos.push(motivo);
    }
    let mut sin_verificar = estado != EstadoCatalogo::Vigente;
    let mut division: Option<DivisionSugerida> = None;
    let limites = catalogo.limites(solicitud.modo);
    let mut perdidas: Vec<PerdidaControl> = Vec::new();
    match limites {
        Some(l) => {
            if !l.resoluciones.contains(&solicitud.resolucion_objetivo) {
                motivos.push(format!(
                    "La resolución objetivo {}x{} no está admitida en el modo {} del catálogo «{}»",
                    solicitud.resolucion_objetivo.ancho,
                    solicitud.resolucion_objetivo.alto,
                    solicitud.modo.nombre(),
                    catalogo.id
                ));
            }
            let n_mov = solicitud.referencias_movimiento.len();
            if n_mov > l.max_referencias_movimiento {
                motivos.push(format!(
                    "La combinación única declara {n_mov} referencias de movimiento independientes y el máximo del modo {} es {}: se rechaza como petición única",
                    solicitud.modo.nombre(),
                    l.max_referencias_movimiento
                ));
                if l.max_referencias_movimiento >= 1 {
                    let peticiones = solicitud
                        .referencias_movimiento
                        .chunks(l.max_referencias_movimiento)
                        .map(|grupo| GrupoDivision {
                            referencias_movimiento: grupo.iter().map(|r| r.id.clone()).collect(),
                        })
                        .collect();
                    division = Some(DivisionSugerida { peticiones });
                }
            }
            let n_asp = solicitud.referencias_aspecto.len();
            if n_asp > l.max_referencias_aspecto {
                motivos.push(format!(
                    "La petición declara {n_asp} referencias de aspecto y el máximo del modo {} es {}",
                    solicitud.modo.nombre(),
                    l.max_referencias_aspecto
                ));
            }
            for referencia in &solicitud.referencias_movimiento {
                let segundos = referencia.duracion.segundos()?;
                if segundos.supera_entero(l.duracion_maxima_referencia_s) {
                    motivos.push(format!(
                        "La referencia de movimiento «{}» dura {}/{} s y supera el máximo por referencia de {} s del modo {}",
                        referencia.id,
                        segundos.numerador,
                        segundos.denominador,
                        l.duracion_maxima_referencia_s,
                        solicitud.modo.nombre()
                    ));
                }
            }
            if ajuste.segundos_despues.supera_entero(l.duracion_maxima_s) {
                motivos.push(format!(
                    "La duración resultante {}/{} s supera el máximo de {} s del modo {}",
                    ajuste.segundos_despues.numerador,
                    ajuste.segundos_despues.denominador,
                    l.duracion_maxima_s,
                    solicitud.modo.nombre()
                ));
            }
            if solicitud.fotograma_inicial.is_some() && !l.admite_fotograma_inicial {
                motivos.push(format!(
                    "Se pide un fotograma inicial y el modo {} no admite fotograma inicial en el catálogo «{}»",
                    solicitud.modo.nombre(),
                    catalogo.id
                ));
            }
            if solicitud.fotograma_final.is_some() && !l.admite_fotograma_final {
                motivos.push(format!(
                    "Se pide un fotograma final y el modo {} no admite fotograma final en el catálogo «{}»",
                    solicitud.modo.nombre(),
                    catalogo.id
                ));
            }
            for control in &solicitud.controles_exigidos {
                if !l.controles_soportados.contains(control) {
                    motivos.push(format!(
                        "El control exigido «{}» no tiene soporte en el modo {} del catálogo «{}»: no se anuncia compatibilidad con esa exigencia",
                        control.nombre(),
                        solicitud.modo.nombre(),
                        catalogo.id
                    ));
                }
            }
            if ajuste.fotogramas_despues == 0 {
                motivos.push(
                    "El ajuste declarado deja la petición en cero fotogramas: no hay operación que preparar"
                        .to_string(),
                );
            }
            if solicitud.modo != Modo::Edicion
                && catalogo.duraciones_en_segundos_enteros
                && !ajuste.ya_era_entera
            {
                match ajuste.politica {
                    PoliticaFraccionario::Conservar => {
                        motivos.push(format!(
                            "La fuente dura {}/{} s, el catálogo «{}» exige segundos enteros y la política declarada es conservar: se rechaza sin ajuste silencioso",
                            ajuste.segundos_antes.numerador,
                            ajuste.segundos_antes.denominador,
                            catalogo.id
                        ));
                    }
                    PoliticaFraccionario::RechazarSiFraccionario => {
                        motivos.push(format!(
                            "La fuente dura {}/{} s y la política declarada es rechazar_si_fraccionario",
                            ajuste.segundos_antes.numerador, ajuste.segundos_antes.denominador
                        ));
                    }
                    PoliticaFraccionario::RecortarAlEntero
                    | PoliticaFraccionario::AmpliarConMargen { .. } => {}
                }
            }
            for control in Control::TODOS {
                if !l.controles_soportados.contains(&control) {
                    perdidas.push(PerdidaControl {
                        nombre: control.nombre().to_string(),
                        descripcion: descripcion_perdida(control).to_string(),
                    });
                }
            }
            if solicitud.fotograma_inicial.is_some() && !l.admite_fotograma_inicial {
                perdidas.push(PerdidaControl {
                    nombre: "fotograma_inicial".to_string(),
                    descripcion: "se pidió un fotograma inicial y este modo no lo admite: el arranque declarado no se garantiza".to_string(),
                });
            }
            if solicitud.fotograma_final.is_some() && !l.admite_fotograma_final {
                perdidas.push(PerdidaControl {
                    nombre: "fotograma_final".to_string(),
                    descripcion: "se pidió un fotograma final y este modo no lo admite: la llegada declarada no se garantiza".to_string(),
                });
            }
            if solicitud.modo == Modo::Edicion
                && solicitud.politica_fraccionario != PoliticaFraccionario::Conservar
            {
                perdidas.push(PerdidaControl {
                    nombre: "politica_fraccionario".to_string(),
                    descripcion: "en edición no se aplica la política de recorte o ampliación declarada: se conserva la duración exacta de la fuente".to_string(),
                });
            }
        }
        None => {
            sin_verificar = true;
            motivos.push(format!(
                "El catálogo «{}» no declara límites para el modo {}: sin límites declarados no se anuncia compatibilidad",
                catalogo.id,
                solicitud.modo.nombre()
            ));
            for control in Control::TODOS {
                perdidas.push(PerdidaControl {
                    nombre: control.nombre().to_string(),
                    descripcion: format!(
                        "sin límites declarados para el modo {}: {}",
                        solicitud.modo.nombre(),
                        descripcion_perdida(control)
                    ),
                });
            }
        }
    }
    let veredicto = if sin_verificar {
        Veredicto::SinVerificar
    } else if motivos.is_empty() {
        Veredicto::Compatible
    } else {
        Veredicto::Incompatible
    };
    let fotogramas_resultantes = ajuste.fotogramas_despues;
    let segundos_resultantes = ajuste.segundos_despues;
    let peticiones_en_la_division = division.as_ref().map(|d| d.peticiones.len()).unwrap_or(1);
    Ok(PlanPeticion {
        schema: SCHEMA.to_string(),
        catalogo_id: catalogo.id.clone(),
        catalogo_version: catalogo.version,
        catalogo_fecha: catalogo.fecha.clone(),
        estado_catalogo: estado,
        fecha_referencia: fecha_referencia.to_string(),
        modo: solicitud.modo,
        veredicto,
        motivos,
        perdidas_control: perdidas,
        duracion_fuente: solicitud.fuente,
        segundos_fuente,
        fotogramas_resultantes: ajuste.fotogramas_despues,
        segundos_resultantes: ajuste.segundos_despues,
        ajuste_fraccionario: ajuste,
        resolucion_objetivo: solicitud.resolucion_objetivo,
        referencias_movimiento: solicitud.referencias_movimiento.clone(),
        referencias_aspecto: solicitud.referencias_aspecto.clone(),
        fotograma_inicial: solicitud.fotograma_inicial.clone(),
        fotograma_final: solicitud.fotograma_final.clone(),
        division,
        presupuesto: Presupuesto {
            referencias_movimiento: solicitud.referencias_movimiento.len(),
            referencias_aspecto: solicitud.referencias_aspecto.len(),
            fotogramas_resultantes,
            segundos_resultantes,
            peticiones_en_la_division,
        },
        efectos: EfectosDeclarados {
            cargas: 0,
            generaciones: 0,
        },
    })
}

fn descripcion_perdida(control: Control) -> &'static str {
    match control {
        Control::Camara => {
            "la trayectoria de cámara declarada no se garantiza en este modo y catálogo"
        }
        Control::Movimiento => {
            "el movimiento del sujeto de la fuente no se garantiza en este modo y catálogo"
        }
        Control::DuracionFuente => {
            "la duración exacta de la fuente no se conserva (solo el modo edición la preserva por contrato)"
        }
        Control::Aspecto => {
            "el aspecto de las referencias declaradas no se garantiza como identidad en este modo y catálogo"
        }
    }
}
