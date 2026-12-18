//! Comparador local de presupuestos importados o simulados por
//! trabajo, versión y vigencia (SAI-032).
//!
//! El módulo compara el coste de repetir un plano sustituyendo solo
//! un tramo («borrador + sustitución parcial») frente a regenerar la
//! secuencia completa («nueva pasada completa»). Es una función
//! pura sobre datos declarados: no consulta cuentas, no estima
//! tarifas y no tiene camino de red, de proceso ni de escritura
//! salvo la lectura opcional de una oferta desde un fichero local
//! (`cargar_oferta`). Ningún importe simulado se presenta como
//! tarifa real: el origen de la oferta viaja en el informe y todo
//! importe cotizado se nombra «cotización», jamás como gasto
//! incurrido por esa oferta.
//!
//! **Seam con `peticion` (SAI-031).** El `Presupuesto` de
//! `PlanPeticion` cuenta unidades de la operación (referencias,
//! fotogramas, segundos), sin precios ni unidad monetaria: convertir
//! esos conteos en importes exigiría la tarifa de un proveedor, y
//! estimarla requeriría consultar al proveedor, fuera del límite de
//! este incremento. Por eso el comparador consume un documento de
//! oferta autónomo (importado de fichero o simulado como fixture),
//! cuyos importes llevan siempre unidad exacta declarada. La
//! identidad cotizada (resolución, prompt, referencias, calidad)
//! espeja como dato los campos que `PlanPeticion` ya declara
//! (`resolucion_objetivo`, referencias por rol, modo), sin
//! duplicar el catálogo: quien tenga un plan puede volcar su
//! resolución y sus referencias en la identidad actual a comparar,
//! y el comparador solo coteja igualdad y vigencia. `peticion.rs`
//! no se modifica.
//!
//! **Superficie.** Este módulo se declara en el binario
//! (`mod presupuesto;` en `main.rs`) y el comando `presupuesto`
//! de la CLI lo cablea sobre esta API: oferta importada de un
//! fichero local o simulada con `--simulada`, solicitud JSON de
//! fichero e informe por stdout. La biblioteca provisional
//! `src/lib.rs` de la fase de API se retiró al cablear; los tests
//! viven en el módulo `presupuesto_tests` de `main.rs`.
//!
//! Los valores ilustrativos de la fixture simulada
//! (`tests/fixtures/presupuesto-simulado-40-160-12.json`) son
//! 40 (borrador) + 12 (parcial de 3 s) = 52 frente a
//! 40 + 160 (pasada completa) = 200, en la unidad declarada
//! `creditos`. Son datos de prueba, no condiciones de ningún
//! proveedor.
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::error::Error;
use std::fmt;
use std::path::Path;

/// Identificador del esquema de la oferta de presupuesto.
pub const SCHEMA_OFERTA: &str = "saiakera.presupuesto-oferta.v1";
/// Identificador del esquema del informe de comparación.
pub const SCHEMA_INFORME: &str = "saiakera.presupuesto-informe.v1";
/// Oferta simulada de referencia, como dato fechado sustituible.
#[allow(dead_code)]
pub const OFERTA_SIMULADA_JSON: &str =
    include_str!("../tests/fixtures/presupuesto-simulado-40-160-12.json");

/// Los argumentos de la comparación no son utilizables.
pub const INVALID_ARGUMENT: &str = "invalid_argument";
/// La oferta de presupuesto no cumple el contrato.
pub const INVALID_OFERTA: &str = "invalid_oferta";
/// Dos importes a sumar declaran unidades distintas.
pub const UNIDADES_MEZCLADAS: &str = "unidades_mezcladas";

/// Error de comparación con código estable, mensaje y ruta del dato.
#[derive(Debug, Clone)]
pub struct PresupuestoError {
    /// Código estable, legible sin interpretar texto humano.
    pub code: &'static str,
    /// Explicación para la persona que lee el error.
    pub message: String,
    /// Ruta del dato que falla, como `gasto_previo.unidad`.
    pub path: Option<String>,
}
impl PresupuestoError {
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
impl fmt::Display for PresupuestoError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.path {
            Some(p) => write!(f, "{}: {} ({})", self.code, self.message, p),
            None => write!(f, "{}: {}", self.code, self.message),
        }
    }
}
impl Error for PresupuestoError {}
impl Serialize for PresupuestoError {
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

/// Fecha ISO `AAAA-MM-DD` válida en forma; la comparación
/// lexicográfica de este formato es cronológica (como en `peticion`).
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

fn unidad_valida(unidad: &str) -> bool {
    !unidad.is_empty()
        && unidad.len() <= 32
        && unidad
            .chars()
            .all(|c| !c.is_whitespace() && !c.is_control())
}

/// Importe exacto con su unidad declarada: nunca un número pelado.
/// La cantidad es un entero de la unidad (`creditos`, la unidad que
/// declare la oferta); sin unidad no hay importe utilizable.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Importe {
    /// Cantidad entera en la unidad declarada.
    pub cantidad: u64,
    /// Unidad exacta del importe (p. ej. `creditos`).
    pub unidad: String,
}
impl Importe {
    /// El importe como texto con unidad, p. ej. `52 creditos`.
    pub fn texto(&self) -> String {
        format!("{} {}", self.cantidad, self.unidad)
    }
    fn validar(&self, ruta: &str) -> Result<(), PresupuestoError> {
        if !unidad_valida(&self.unidad) {
            return Err(PresupuestoError::con_ruta(
                INVALID_ARGUMENT,
                format!(
                    "La unidad «{}» está vacía, supera 32 caracteres o contiene espacios: todo importe declara su unidad exacta",
                    self.unidad
                ),
                format!("{ruta}.unidad"),
            ));
        }
        Ok(())
    }
    fn sumar(&self, otro: &Importe, ruta: &str) -> Result<Importe, PresupuestoError> {
        debug_assert_eq!(self.unidad, otro.unidad);
        self.cantidad
            .checked_add(otro.cantidad)
            .map(|cantidad| Importe {
                cantidad,
                unidad: self.unidad.clone(),
            })
            .ok_or_else(|| {
                PresupuestoError::con_ruta(
                    INVALID_ARGUMENT,
                    "La suma sale del presupuesto de representación exacta",
                    ruta.to_string(),
                )
            })
    }
}

/// Resolución declarada, en píxeles: el mismo par que
/// `peticion::Resolucion`, repetido porque este incremento no cablea
/// módulos entre sí (ver cabecera).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ResolucionCotizada {
    /// Ancho en píxeles.
    pub ancho: u32,
    /// Alto en píxeles.
    pub alto: u32,
}
impl ResolucionCotizada {
    /// La resolución como texto, p. ej. `1920x1080`.
    pub fn texto(self) -> String {
        format!("{}x{}", self.ancho, self.alto)
    }
}

/// Identidad de lo cotizado: aquello a lo que la oferta quedó ligada.
/// Cambiar cualquiera de estos datos invalida la oferta anterior
/// (otra resolución, edición del prompt, cambio de referencia o de
/// calidad) y exige una oferta nueva, nunca reutilizar importes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct IdentidadCotizada {
    /// Resolución cotizada.
    pub resolucion: ResolucionCotizada,
    /// Identidad declarada del prompt cotizado (identificador u
    /// opaco; nunca el texto del prompt, que no sube a ningún sitio).
    pub prompt_id: String,
    /// Identificadores de las referencias usadas, en el orden
    /// declarado: la comparación es sensible al conjunto y al orden.
    pub referencias: Vec<String>,
    /// Calidad final cotizada, como etiqueta declarada (`1080p`).
    pub calidad_final: String,
}

/// Concepto de una línea de la oferta.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Concepto {
    /// La pasada de borrador, ya realizada en el caso ilustrativo.
    Borrador,
    /// Sustituir solo el tramo del plano sobre el borrador.
    SustitucionParcial,
    /// Regenerar la secuencia completa con una pasada nueva.
    PasadaCompleta,
}
impl Concepto {
    /// Nombre estable del concepto, para motivos y líneas sin cotizar.
    pub fn nombre(self) -> &'static str {
        match self {
            Concepto::Borrador => "borrador",
            Concepto::SustitucionParcial => "sustitucion_parcial",
            Concepto::PasadaCompleta => "pasada_completa",
        }
    }
}

/// Una línea de la oferta. Sin importe (`None`) la línea queda
/// «sin cotizar»: jamás se valora en cero ni se suma como cero.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LineaOferta {
    /// Concepto cotizado en esta línea.
    pub concepto: Concepto,
    /// Importe cotizado, o ausencia de cotización declarada.
    pub importe: Option<Importe>,
    /// Calidad con la que termina el escenario que usa esta línea.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub calidad_final: Option<String>,
    /// Descripción declarada de la línea.
    #[serde(default)]
    pub descripcion: String,
}

/// Origen declarado de la oferta. Lo simulado se etiqueta como tal
/// en el informe, siempre.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum OrigenOferta {
    /// Valores simulados localmente (fixture), sin proveedor.
    Simulado,
    /// Documento importado desde un fichero local, tal cual.
    Importado,
}
impl OrigenOferta {
    /// Nombre estable del origen.
    #[allow(dead_code)]
    pub fn nombre(self) -> &'static str {
        match self {
            OrigenOferta::Simulado => "simulado",
            OrigenOferta::Importado => "importado",
        }
    }
}

/// Documento de oferta o presupuesto de un trabajo: identificador y
/// versión de la oferta, vigencia declarada, la identidad cotizada
/// y las líneas con importe y unidad exacta. Es un dato importado o
/// simulado; el comparador no lo produce ni lo contrasta con ningún
/// proveedor.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct OfertaPresupuesto {
    /// Esquema del documento de oferta.
    pub schema: String,
    /// Identificador de la oferta.
    pub oferta_id: String,
    /// Versión de la oferta.
    pub oferta_version: u32,
    /// Identificador del trabajo al que cotiza.
    pub trabajo_id: String,
    /// Origen declarado del documento (simulado o importado).
    pub origen: OrigenOferta,
    /// Primer día de vigencia, inclusive (`AAAA-MM-DD`).
    pub vigente_desde: String,
    /// Último día de vigencia, inclusive (`AAAA-MM-DD`).
    pub vigente_hasta: String,
    /// Identidad de lo cotizado, a la que la oferta queda ligada.
    pub identidad: IdentidadCotizada,
    /// Líneas cotizadas, sin conceptos repetidos.
    pub lineas: Vec<LineaOferta>,
}

fn validar_identidad(identidad: &IdentidadCotizada, ruta: &str) -> Result<(), PresupuestoError> {
    if identidad.resolucion.ancho == 0 || identidad.resolucion.alto == 0 {
        return Err(PresupuestoError::con_ruta(
            INVALID_ARGUMENT,
            "La resolución cotizada no puede tener píxeles a cero",
            format!("{ruta}.resolucion"),
        ));
    }
    if !identificador_valido(&identidad.prompt_id) {
        return Err(PresupuestoError::con_ruta(
            INVALID_ARGUMENT,
            "La identidad del prompt está vacía o contiene espacios",
            format!("{ruta}.prompt_id"),
        ));
    }
    let mut vistas: Vec<&str> = Vec::new();
    for (i, referencia) in identidad.referencias.iter().enumerate() {
        if !identificador_valido(referencia) {
            return Err(PresupuestoError::con_ruta(
                INVALID_ARGUMENT,
                "El identificador de una referencia está vacío o contiene espacios",
                format!("{ruta}.referencias[{i}]"),
            ));
        }
        if vistas.contains(&referencia.as_str()) {
            return Err(PresupuestoError::con_ruta(
                INVALID_ARGUMENT,
                format!("La referencia «{referencia}» está declarada dos veces"),
                format!("{ruta}.referencias[{i}]"),
            ));
        }
        vistas.push(referencia);
    }
    if !identificador_valido(&identidad.calidad_final) {
        return Err(PresupuestoError::con_ruta(
            INVALID_ARGUMENT,
            "La calidad final cotizada está vacía o contiene espacios",
            format!("{ruta}.calidad_final"),
        ));
    }
    Ok(())
}

impl OfertaPresupuesto {
    fn linea(&self, concepto: Concepto) -> Option<&LineaOferta> {
        self.lineas.iter().find(|l| l.concepto == concepto)
    }
    fn validar(&self) -> Result<(), PresupuestoError> {
        if self.schema != SCHEMA_OFERTA {
            return Err(PresupuestoError::new(
                INVALID_OFERTA,
                format!(
                    "El esquema de la oferta es «{}», no «{SCHEMA_OFERTA}»",
                    self.schema
                ),
            ));
        }
        if !identificador_valido(&self.oferta_id) {
            return Err(PresupuestoError::con_ruta(
                INVALID_OFERTA,
                "El identificador de la oferta está vacío o contiene espacios",
                "oferta_id".to_string(),
            ));
        }
        if self.oferta_version == 0 {
            return Err(PresupuestoError::con_ruta(
                INVALID_OFERTA,
                "La versión de la oferta no puede ser cero",
                "oferta_version".to_string(),
            ));
        }
        if !identificador_valido(&self.trabajo_id) {
            return Err(PresupuestoError::con_ruta(
                INVALID_OFERTA,
                "El identificador del trabajo está vacío o contiene espacios",
                "trabajo_id".to_string(),
            ));
        }
        for (campo, valor) in [
            ("vigente_desde", &self.vigente_desde),
            ("vigente_hasta", &self.vigente_hasta),
        ] {
            if !fecha_valida(valor) {
                return Err(PresupuestoError::con_ruta(
                    INVALID_OFERTA,
                    format!("La fecha {campo} «{valor}» no tiene la forma AAAA-MM-DD"),
                    campo.to_string(),
                ));
            }
        }
        if self.vigente_desde > self.vigente_hasta {
            return Err(PresupuestoError::new(
                INVALID_OFERTA,
                format!(
                    "La ventana de vigencia está invertida: {} .. {}",
                    self.vigente_desde, self.vigente_hasta
                ),
            ));
        }
        validar_identidad(&self.identidad, "identidad")?;
        let mut vistos: Vec<Concepto> = Vec::new();
        for (i, linea) in self.lineas.iter().enumerate() {
            if vistos.contains(&linea.concepto) {
                return Err(PresupuestoError::con_ruta(
                    INVALID_OFERTA,
                    format!(
                        "El concepto «{}» tiene dos líneas en la oferta",
                        linea.concepto.nombre()
                    ),
                    format!("lineas[{i}].concepto"),
                ));
            }
            vistos.push(linea.concepto);
            if let Some(importe) = &linea.importe {
                importe.validar(&format!("lineas[{i}].importe"))?;
            }
            if let Some(calidad) = &linea.calidad_final
                && !identificador_valido(calidad)
            {
                return Err(PresupuestoError::con_ruta(
                    INVALID_OFERTA,
                    "La calidad final de la línea está vacía o contiene espacios",
                    format!("lineas[{i}].calidad_final"),
                ));
            }
        }
        Ok(())
    }
}

/// La oferta simulada de referencia, parseada desde su fixture
/// declarada. Es un dato sustituible: otra oferta se pasa como
/// documento, sin tocar código.
pub fn oferta_simulada() -> Result<OfertaPresupuesto, PresupuestoError> {
    oferta_desde_str(OFERTA_SIMULADA_JSON)
}

/// Parsea una oferta desde texto JSON local y la valida entera.
pub fn oferta_desde_str(texto: &str) -> Result<OfertaPresupuesto, PresupuestoError> {
    let oferta: OfertaPresupuesto = serde_json::from_str(texto)
        .map_err(|e| PresupuestoError::new(INVALID_OFERTA, e.to_string()))?;
    oferta.validar()?;
    Ok(oferta)
}

/// Lee y parsea una oferta desde un fichero local. Es la única
/// lectura de disco del módulo: ningún acceso a red ni a cuentas.
pub fn cargar_oferta(ruta: &Path) -> Result<OfertaPresupuesto, PresupuestoError> {
    let texto = std::fs::read_to_string(ruta).map_err(|e| {
        PresupuestoError::con_ruta(
            INVALID_OFERTA,
            format!("No se pudo leer la oferta local «{}»: {e}", ruta.display()),
            ruta.display().to_string(),
        )
    })?;
    oferta_desde_str(&texto)
}

/// Escenario de comparación.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Escenario {
    /// Borrador ya realizado más la sustitución parcial del tramo.
    BorradorParcial,
    /// Nueva pasada completa de la secuencia.
    PasadaCompleta,
}
impl Escenario {
    /// Nombre estable del escenario.
    pub fn nombre(self) -> &'static str {
        match self {
            Escenario::BorradorParcial => "borrador_parcial",
            Escenario::PasadaCompleta => "pasada_completa",
        }
    }
}

/// Solicitud de comparación: el trabajo declarado (secuencia y
/// plano a sustituir), la identidad actual a cotejar con la
/// cotizada, el gasto previo y lo reservado declarados por el
/// operador, el límite total opcional y el escenario elegido.
/// Todos los campos son datos declarados; ninguno se infiere.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SolicitudComparacion {
    /// Identificador del trabajo a comparar.
    pub trabajo_id: String,
    /// Identificador de la secuencia del trabajo.
    pub secuencia_id: String,
    /// Identificador del plano a sustituir.
    pub plano_id: String,
    /// Segundos del tramo a sustituir (p. ej. 3).
    pub sustitucion_segundos: u64,
    /// Identidad actual del trabajo, a cotejar con la cotizada.
    pub identidad_actual: IdentidadCotizada,
    /// Gasto ya incurrido y declarado (p. ej. el borrador), con su
    /// unidad exacta. No procede de ninguna cotización.
    pub gasto_previo: Importe,
    /// Importe reservado o comprometido sin gastar, con su unidad.
    pub reservado: Importe,
    /// Límite total opcional para el escenario elegido, con su
    /// unidad: el informe muestra el exceso exacto si lo supera.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limite_total: Option<Importe>,
    /// Escenario que el operador ha elegido.
    pub escenario_elegido: Escenario,
}
impl SolicitudComparacion {
    fn validar(&self) -> Result<(), PresupuestoError> {
        for (campo, valor) in [
            ("trabajo_id", &self.trabajo_id),
            ("secuencia_id", &self.secuencia_id),
            ("plano_id", &self.plano_id),
        ] {
            if !identificador_valido(valor) {
                return Err(PresupuestoError::con_ruta(
                    INVALID_ARGUMENT,
                    format!("El campo {campo} está vacío o contiene espacios"),
                    campo.to_string(),
                ));
            }
        }
        if self.sustitucion_segundos == 0 {
            return Err(PresupuestoError::con_ruta(
                INVALID_ARGUMENT,
                "Un trabajo con cero segundos de sustitución no compara nada",
                "sustitucion_segundos".to_string(),
            ));
        }
        validar_identidad(&self.identidad_actual, "identidad_actual")?;
        self.gasto_previo.validar("gasto_previo")?;
        self.reservado.validar("reservado")?;
        if let Some(limite) = &self.limite_total {
            limite.validar("limite_total")?;
        }
        Ok(())
    }
}

/// Naturaleza documental de los importes del informe: siempre una
/// cotización. Ningún campo del informe nombra un importe cotizado
/// como gasto incurrido por la oferta.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum NaturalezaDocumento {
    /// Los importes son una cotización: un techo declarado, no un
    /// gasto realizado.
    Cotizacion,
}
impl NaturalezaDocumento {
    /// Nombre estable de la naturaleza.
    #[allow(dead_code)]
    pub fn nombre(self) -> &'static str {
        match self {
            NaturalezaDocumento::Cotizacion => "cotizacion",
        }
    }
}

/// Motivo por el que la oferta ya no sirve para este trabajo: qué
/// cambió, con los valores de ambos lados nombrados.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MotivoInvalidacion {
    /// Código estable del motivo (`resolucion_distinta`, …).
    pub codigo: String,
    /// Explicación con los valores cotejados.
    pub mensaje: String,
}

/// Una línea necesaria sin cotizar, nombrada. Su importe jamás se
/// presenta como cero.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LineaSinCotizar {
    /// Concepto sin cotizar (`sustitucion_parcial`, …).
    pub concepto: String,
    /// Por qué falta: línea ausente o línea sin importe declarado.
    pub motivo: String,
}

/// Informe de un escenario: desglose siempre en gasto previo,
/// reservado y máximo adicional, con unidades exactas. Sin
/// cotización el máximo adicional y el total quedan ausentes y el
/// escenario se declara no comparable, con la línea nombrada.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EscenarioInforme {
    /// Escenario descrito.
    pub escenario: Escenario,
    /// Aritmética legible del escenario, con importes y unidades.
    pub descripcion: String,
    /// Gasto previo ya incurrido, declarado en la solicitud.
    pub gasto_previo: Importe,
    /// Importe ya reservado o comprometido sin gastar.
    pub reservado: Importe,
    /// Máximo adicional que este escenario añadiría: la línea
    /// cotizada correspondiente. Ausente si falta su cotización.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub maximo_adicional: Option<Importe>,
    /// Total del escenario (previo + reservado + máximo adicional).
    /// Ausente si alguna línea falta por cotizar.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub total: Option<Importe>,
    /// Suelo conocido del total cuando falta cotización: previo más
    /// reservado. El total real es al menos esta cantidad.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub total_minimo_conocido: Option<Importe>,
    /// `true` si el escenario puede compararse: oferta válida y
    /// línea cotizada con su unidad.
    pub comparable: bool,
    /// Líneas sin cotizar que impiden cerrar el total, nombradas.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub lineas_sin_cotizar: Vec<LineaSinCotizar>,
    /// Calidad con la que termina este escenario, si la línea la
    /// declara.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub calidad_final: Option<String>,
}

/// Diferencia entre los máximos adicionales de ambos escenarios.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DiferenciaAdicionales {
    /// Máximo adicional del escenario «borrador + parcial».
    pub borrador_parcial: Importe,
    /// Máximo adicional del escenario «pasada completa».
    pub pasada_completa: Importe,
    /// Pasada completa menos parcial, con signo, en la unidad común.
    pub diferencia_completa_menos_parcial: i128,
    /// Unidad exacta de la diferencia.
    pub unidad: String,
}

/// Aviso de que las calidades finales de ambos escenarios difieren:
/// el escenario más barato no se presenta como equivalente sin este
/// aviso, con ambas calidades nombradas.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AvisoCalidades {
    /// Calidad final del escenario «borrador + parcial», si se
    /// declara; su ausencia también se avisa.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub calidad_final_borrador_parcial: Option<String>,
    /// Calidad final del escenario «pasada completa», si se declara.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub calidad_final_pasada_completa: Option<String>,
    /// Explicación legible con ambas calidades nombradas.
    pub mensaje: String,
}

/// Aviso de que el escenario elegido supera el límite dado, con el
/// exceso exacto en la unidad del límite.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AvisoLimite {
    /// Escenario elegido que supera el límite.
    pub escenario_elegido: Escenario,
    /// Total cotizado del escenario elegido.
    pub total_escenario_elegido: Importe,
    /// Límite total declarado.
    pub limite: Importe,
    /// Exceso exacto: total del escenario menos el límite.
    pub exceso: Importe,
    /// Explicación legible con los tres importes y sus unidades.
    pub mensaje: String,
}

/// Tipo de alternativa local ofrecida cuando el límite no alcanza.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TipoAlternativa {
    /// Sustituir solo el tramo sobre el borrador ya realizado.
    SustitucionParcial,
    /// No añadir gasto nuevo: quedarse con el borrador actual.
    QuedarseEnElBorrador,
}
impl TipoAlternativa {
    /// Nombre estable del tipo de alternativa.
    #[allow(dead_code)]
    pub fn nombre(self) -> &'static str {
        match self {
            TipoAlternativa::SustitucionParcial => "sustitucion_parcial",
            TipoAlternativa::QuedarseEnElBorrador => "quedarse_en_el_borrador",
        }
    }
}

/// Alternativa local construida solo con líneas ya cotizadas o con
/// gasto previo y reservado ya declarados: jamás inventa un precio
/// nuevo. Su total va desglosado igual que el de un escenario.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AlternativaLocal {
    /// Qué alternativa se ofrece.
    pub tipo: TipoAlternativa,
    /// Explicación legible de por qué es local y qué incluye.
    pub descripcion: String,
    /// Gasto previo ya incurrido, declarado en la solicitud.
    pub gasto_previo: Importe,
    /// Importe ya reservado o comprometido sin gastar.
    pub reservado: Importe,
    /// Máximo adicional de la alternativa. En «quedarse en el
    /// borrador» es cero de verdad (no se añade trabajo nuevo), no
    /// una línea sin cotizar.
    pub maximo_adicional: Importe,
    /// Total desglosado de la alternativa.
    pub total: Importe,
    /// `true` si el total de la alternativa no supera el límite.
    pub dentro_del_limite: bool,
    /// Calidad con la que termina la alternativa, si se conoce.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub calidad_final: Option<String>,
}

/// Informe completo de la comparación. La oferta puede quedar
/// inválida con sus motivos exactos: en ese caso ningún importe
/// cotizado se reutiliza y el informe exige una oferta nueva.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct InformeComparacion {
    /// Esquema del informe.
    pub schema: String,
    /// Identificador del trabajo comparado.
    pub trabajo_id: String,
    /// Identificador de la secuencia.
    pub secuencia_id: String,
    /// Identificador del plano a sustituir.
    pub plano_id: String,
    /// Segundos del tramo a sustituir.
    pub sustitucion_segundos: u64,
    /// Fecha de evaluación declarada (`AAAA-MM-DD`), inyectada por
    /// quien llama: la lógica nunca lee el reloj del sistema.
    pub fecha_evaluacion: String,
    /// Identificador de la oferta cotejada.
    pub oferta_id: String,
    /// Versión de la oferta cotejada.
    pub oferta_version: u32,
    /// Origen declarado de la oferta.
    pub origen_oferta: OrigenOferta,
    /// `true` si la oferta es simulada: sus importes son valores de
    /// prueba etiquetados, nunca tarifas reales.
    pub es_simulado: bool,
    /// Naturaleza de los importes: siempre «cotizacion».
    pub naturaleza: NaturalezaDocumento,
    /// `true` si la oferta sigue sirviendo para el trabajo actual:
    /// misma identidad cotizada y dentro de su vigencia.
    pub oferta_valida: bool,
    /// Motivos exactos de invalidez, si los hay.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub motivos_invalidacion: Vec<MotivoInvalidacion>,
    /// `true` si hace falta una oferta nueva: la anterior está
    /// invalidada y sus importes no se reutilizan.
    pub requiere_oferta_nueva: bool,
    /// Escenario «borrador + sustitución parcial».
    pub escenario_borrador_parcial: EscenarioInforme,
    /// Escenario «nueva pasada completa».
    pub escenario_pasada_completa: EscenarioInforme,
    /// Diferencia entre máximos adicionales, si ambos se cierran.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diferencia_entre_maximos_adicionales: Option<DiferenciaAdicionales>,
    /// Aviso de calidades finales distintas, si las hay y difieren.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub aviso_calidades: Option<AvisoCalidades>,
    /// Aviso de límite superado con el exceso exacto, si lo hay.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub aviso_limite: Option<AvisoLimite>,
    /// Alternativa local cuando el límite no alcanza, si la hay.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alternativa_local: Option<AlternativaLocal>,
}

fn motivos_invalidacion(
    oferta: &OfertaPresupuesto,
    solicitud: &SolicitudComparacion,
    fecha_evaluacion: &str,
) -> Vec<MotivoInvalidacion> {
    let mut motivos = Vec::new();
    if oferta.trabajo_id != solicitud.trabajo_id {
        motivos.push(MotivoInvalidacion {
            codigo: "trabajo_distinto".to_string(),
            mensaje: format!(
                "La oferta cotiza el trabajo «{}» y el trabajo actual es «{}»",
                oferta.trabajo_id, solicitud.trabajo_id
            ),
        });
    }
    let cotizada = &oferta.identidad;
    let actual = &solicitud.identidad_actual;
    if cotizada.resolucion != actual.resolucion {
        motivos.push(MotivoInvalidacion {
            codigo: "resolucion_distinta".to_string(),
            mensaje: format!(
                "La resolución cotizada es {} y la actual es {}",
                cotizada.resolucion.texto(),
                actual.resolucion.texto()
            ),
        });
    }
    if cotizada.prompt_id != actual.prompt_id {
        motivos.push(MotivoInvalidacion {
            codigo: "prompt_distinto".to_string(),
            mensaje: format!(
                "El prompt cotizado es «{}» y el actual es «{}»: una edición del prompt exige una oferta nueva",
                cotizada.prompt_id, actual.prompt_id
            ),
        });
    }
    if cotizada.referencias != actual.referencias {
        motivos.push(MotivoInvalidacion {
            codigo: "referencias_distintas".to_string(),
            mensaje: format!(
                "Las referencias cotizadas son [{}] y las actuales son [{}]",
                cotizada.referencias.join(", "),
                actual.referencias.join(", ")
            ),
        });
    }
    if cotizada.calidad_final != actual.calidad_final {
        motivos.push(MotivoInvalidacion {
            codigo: "calidad_distinta".to_string(),
            mensaje: format!(
                "La calidad final cotizada es «{}» y la actual es «{}»",
                cotizada.calidad_final, actual.calidad_final
            ),
        });
    }
    if fecha_evaluacion < oferta.vigente_desde.as_str() {
        motivos.push(MotivoInvalidacion {
            codigo: "oferta_aun_no_vigente".to_string(),
            mensaje: format!(
                "La oferta rige de {} a {} y la evaluación es {}: aún no está vigente",
                oferta.vigente_desde, oferta.vigente_hasta, fecha_evaluacion
            ),
        });
    } else if fecha_evaluacion > oferta.vigente_hasta.as_str() {
        motivos.push(MotivoInvalidacion {
            codigo: "oferta_caducada".to_string(),
            mensaje: format!(
                "La oferta rigió de {} a {} y la evaluación es {}: caducada, exige una oferta nueva",
                oferta.vigente_desde, oferta.vigente_hasta, fecha_evaluacion
            ),
        });
    }
    motivos
}

/// Exige unidad común entre todo lo que se va a sumar; mezclar
/// unidades es un error explícito, nunca una suma silenciosa.
fn exigir_unidad_comun(importes: &[(&Importe, &str)]) -> Result<(), PresupuestoError> {
    if let Some((primero, _)) = importes.first() {
        for (importe, ruta) in &importes[1..] {
            if importe.unidad != primero.unidad {
                return Err(PresupuestoError::con_ruta(
                    UNIDADES_MEZCLADAS,
                    format!(
                        "No se suman importes de unidades distintas: «{}» frente a «{}»",
                        primero.unidad, importe.unidad
                    ),
                    (*ruta).to_string(),
                ));
            }
        }
    }
    Ok(())
}

fn escenario_informe(
    escenario: Escenario,
    concepto: Concepto,
    etiqueta_adicional: &str,
    oferta: &OfertaPresupuesto,
    solicitud: &SolicitudComparacion,
) -> Result<EscenarioInforme, PresupuestoError> {
    let linea = oferta.linea(concepto);
    let calidad_final = linea.and_then(|l| l.calidad_final.clone());
    let mut sin_cotizar: Vec<LineaSinCotizar> = Vec::new();
    let adicional: Option<Importe> = match linea {
        None => {
            sin_cotizar.push(LineaSinCotizar {
                concepto: concepto.nombre().to_string(),
                motivo: format!("La oferta no declara ninguna línea «{}»", concepto.nombre()),
            });
            None
        }
        Some(l) => match &l.importe {
            Some(importe) => Some(importe.clone()),
            None => {
                sin_cotizar.push(LineaSinCotizar {
                    concepto: concepto.nombre().to_string(),
                    motivo: format!(
                        "La línea «{}» de la oferta no declara importe",
                        concepto.nombre()
                    ),
                });
                None
            }
        },
    };
    let previo_reservado = solicitud
        .gasto_previo
        .sumar(&solicitud.reservado, "reservado")?;
    let (total, minimo, descripcion) = match &adicional {
        Some(adicional) => {
            let total = previo_reservado.sumar(adicional, "maximo_adicional")?;
            (
                Some(total.clone()),
                None,
                format!(
                    "{} (gasto previo) + {} (reservado) + {} ({}; cotización) = {}",
                    solicitud.gasto_previo.texto(),
                    solicitud.reservado.texto(),
                    adicional.texto(),
                    etiqueta_adicional,
                    total.texto()
                ),
            )
        }
        None => (
            None,
            Some(previo_reservado.clone()),
            format!(
                "{} (gasto previo) + {} (reservado) + sin cotizar ({}): el total es al menos {}",
                solicitud.gasto_previo.texto(),
                solicitud.reservado.texto(),
                concepto.nombre(),
                previo_reservado.texto()
            ),
        ),
    };
    Ok(EscenarioInforme {
        escenario,
        descripcion,
        gasto_previo: solicitud.gasto_previo.clone(),
        reservado: solicitud.reservado.clone(),
        maximo_adicional: adicional,
        total,
        total_minimo_conocido: minimo,
        comparable: sin_cotizar.is_empty(),
        lineas_sin_cotizar: sin_cotizar,
        calidad_final,
    })
}

fn escenario_invalidado(
    escenario: Escenario,
    solicitud: &SolicitudComparacion,
) -> EscenarioInforme {
    EscenarioInforme {
        escenario,
        descripcion: format!(
            "Oferta inválida para el trabajo actual: no se reutilizan sus importes; hace falta una oferta nueva (el gasto previo declarado es {}, el reservado {})",
            solicitud.gasto_previo.texto(),
            solicitud.reservado.texto()
        ),
        gasto_previo: solicitud.gasto_previo.clone(),
        reservado: solicitud.reservado.clone(),
        maximo_adicional: None,
        total: None,
        total_minimo_conocido: None,
        comparable: false,
        lineas_sin_cotizar: Vec::new(),
        calidad_final: None,
    }
}

fn nombre_calidad(calidad: &Option<String>) -> &str {
    calidad.as_deref().unwrap_or("sin declarar")
}

fn aviso_calidades(
    parcial: &EscenarioInforme,
    completa: &EscenarioInforme,
) -> Option<AvisoCalidades> {
    if parcial.calidad_final == completa.calidad_final {
        return None;
    }
    Some(AvisoCalidades {
        calidad_final_borrador_parcial: parcial.calidad_final.clone(),
        calidad_final_pasada_completa: completa.calidad_final.clone(),
        mensaje: format!(
            "Las calidades finales difieren: borrador + sustitución parcial termina en «{}» y la pasada completa en «{}»; el total menor no es equivalente sin este aviso",
            nombre_calidad(&parcial.calidad_final),
            nombre_calidad(&completa.calidad_final)
        ),
    })
}

fn alternativa_quedarse(
    oferta: &OfertaPresupuesto,
    solicitud: &SolicitudComparacion,
    limite: &Importe,
) -> Result<AlternativaLocal, PresupuestoError> {
    let total = solicitud
        .gasto_previo
        .sumar(&solicitud.reservado, "reservado")?;
    Ok(AlternativaLocal {
        tipo: TipoAlternativa::QuedarseEnElBorrador,
        descripcion: format!(
            "Alternativa local sin gasto nuevo: quedarse en el borrador actual ({} de gasto previo + {} reservado = {}), sin añadir ningún importe cotizado",
            solicitud.gasto_previo.texto(),
            solicitud.reservado.texto(),
            total.texto()
        ),
        gasto_previo: solicitud.gasto_previo.clone(),
        reservado: solicitud.reservado.clone(),
        maximo_adicional: Importe {
            cantidad: 0,
            unidad: total.unidad.clone(),
        },
        dentro_del_limite: total.cantidad <= limite.cantidad,
        calidad_final: oferta
            .linea(Concepto::Borrador)
            .and_then(|l| l.calidad_final.clone()),
        total,
    })
}

fn alternativa_parcial(parcial: &EscenarioInforme, limite: &Importe) -> AlternativaLocal {
    let total = parcial
        .total
        .clone()
        .expect("la alternativa parcial exige el escenario parcial cerrado");
    let adicional = parcial
        .maximo_adicional
        .clone()
        .expect("la alternativa parcial exige el máximo adicional cotizado");
    AlternativaLocal {
        tipo: TipoAlternativa::SustitucionParcial,
        descripcion: format!(
            "Alternativa local con lo ya cotizado: {} + {} + {} = {}, reutilizando la línea de sustitución parcial de la oferta sin inventar ningún precio",
            parcial.gasto_previo.texto(),
            parcial.reservado.texto(),
            adicional.texto(),
            total.texto()
        ),
        gasto_previo: parcial.gasto_previo.clone(),
        reservado: parcial.reservado.clone(),
        maximo_adicional: adicional,
        dentro_del_limite: total.cantidad <= limite.cantidad,
        calidad_final: parcial.calidad_final.clone(),
        total,
    }
}

/// Compara dos escenarios sobre una oferta y una solicitud
/// declaradas, en la fecha de evaluación inyectada.
///
/// Con la oferta válida, el informe desglosa siempre gasto previo,
/// reservado y máximo adicional por escenario, advierte si las
/// calidades finales difieren, y —si hay límite y el escenario
/// elegido lo supera— muestra el exceso exacto y ofrece una
/// alternativa local. Con la oferta inválida (identidad distinta o
/// fuera de vigencia en la fecha dada), ningún importe cotizado se
/// reutiliza: ambos escenarios quedan no comparables y el informe
/// exige una oferta nueva con los motivos exactos.
pub fn comparar(
    oferta: &OfertaPresupuesto,
    solicitud: &SolicitudComparacion,
    fecha_evaluacion: &str,
) -> Result<InformeComparacion, PresupuestoError> {
    if !fecha_valida(fecha_evaluacion) {
        return Err(PresupuestoError::con_ruta(
            INVALID_ARGUMENT,
            format!("La fecha de evaluación «{fecha_evaluacion}» no tiene la forma AAAA-MM-DD"),
            "fecha_evaluacion".to_string(),
        ));
    }
    oferta.validar()?;
    solicitud.validar()?;
    let motivos = motivos_invalidacion(oferta, solicitud, fecha_evaluacion);
    let oferta_valida = motivos.is_empty();
    let (parcial, completa, diferencia, aviso_cal, aviso_lim, alternativa) = if oferta_valida {
        let mut a_sumar: Vec<(&Importe, &str)> = vec![
            (&solicitud.gasto_previo, "gasto_previo"),
            (&solicitud.reservado, "reservado"),
        ];
        for concepto in [Concepto::SustitucionParcial, Concepto::PasadaCompleta] {
            if let Some(importe) = oferta.linea(concepto).and_then(|l| l.importe.as_ref()) {
                a_sumar.push((importe, "lineas.importe"));
            }
        }
        if let Some(limite) = &solicitud.limite_total {
            a_sumar.push((limite, "limite_total"));
        }
        exigir_unidad_comun(&a_sumar)?;
        let parcial = escenario_informe(
            Escenario::BorradorParcial,
            Concepto::SustitucionParcial,
            &format!(
                "sustitución parcial de {} s",
                solicitud.sustitucion_segundos
            ),
            oferta,
            solicitud,
        )?;
        let completa = escenario_informe(
            Escenario::PasadaCompleta,
            Concepto::PasadaCompleta,
            "nueva pasada completa",
            oferta,
            solicitud,
        )?;
        let diferencia = match (&parcial.maximo_adicional, &completa.maximo_adicional) {
            (Some(a), Some(b)) => Some(DiferenciaAdicionales {
                borrador_parcial: a.clone(),
                pasada_completa: b.clone(),
                diferencia_completa_menos_parcial: i128::from(b.cantidad) - i128::from(a.cantidad),
                unidad: b.unidad.clone(),
            }),
            _ => None,
        };
        let aviso_cal = aviso_calidades(&parcial, &completa);
        let (mut aviso_lim, mut alternativa) = (None, None);
        if let Some(limite) = &solicitud.limite_total {
            let elegido = match solicitud.escenario_elegido {
                Escenario::BorradorParcial => &parcial,
                Escenario::PasadaCompleta => &completa,
            };
            if let Some(total) = &elegido.total
                && total.cantidad > limite.cantidad
            {
                let exceso = Importe {
                    cantidad: total.cantidad - limite.cantidad,
                    unidad: total.unidad.clone(),
                };
                aviso_lim = Some(AvisoLimite {
                    escenario_elegido: solicitud.escenario_elegido,
                    total_escenario_elegido: total.clone(),
                    limite: limite.clone(),
                    exceso: exceso.clone(),
                    mensaje: format!(
                        "El escenario {} elegido suma {} y el límite total es {}; el exceso exacto es {}",
                        solicitud.escenario_elegido.nombre(),
                        total.texto(),
                        limite.texto(),
                        exceso.texto()
                    ),
                });
            }
            let elegido_cerrado_dentro = elegido
                .total
                .as_ref()
                .is_some_and(|t| t.cantidad <= limite.cantidad);
            if !elegido_cerrado_dentro {
                alternativa = Some(match solicitud.escenario_elegido {
                    Escenario::PasadaCompleta
                        if parcial.comparable
                            && parcial
                                .total
                                .as_ref()
                                .is_some_and(|t| t.cantidad <= limite.cantidad) =>
                    {
                        alternativa_parcial(&parcial, limite)
                    }
                    _ => alternativa_quedarse(oferta, solicitud, limite)?,
                });
            }
        }
        (
            parcial,
            completa,
            diferencia,
            aviso_cal,
            aviso_lim,
            alternativa,
        )
    } else {
        (
            escenario_invalidado(Escenario::BorradorParcial, solicitud),
            escenario_invalidado(Escenario::PasadaCompleta, solicitud),
            None,
            None,
            None,
            None,
        )
    };
    Ok(InformeComparacion {
        schema: SCHEMA_INFORME.to_string(),
        trabajo_id: solicitud.trabajo_id.clone(),
        secuencia_id: solicitud.secuencia_id.clone(),
        plano_id: solicitud.plano_id.clone(),
        sustitucion_segundos: solicitud.sustitucion_segundos,
        fecha_evaluacion: fecha_evaluacion.to_string(),
        oferta_id: oferta.oferta_id.clone(),
        oferta_version: oferta.oferta_version,
        origen_oferta: oferta.origen,
        es_simulado: oferta.origen == OrigenOferta::Simulado,
        naturaleza: NaturalezaDocumento::Cotizacion,
        oferta_valida,
        motivos_invalidacion: motivos,
        requiere_oferta_nueva: !oferta_valida,
        escenario_borrador_parcial: parcial,
        escenario_pasada_completa: completa,
        diferencia_entre_maximos_adicionales: diferencia,
        aviso_calidades: aviso_cal,
        aviso_limite: aviso_lim,
        alternativa_local: alternativa,
    })
}
