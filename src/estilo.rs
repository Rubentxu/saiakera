//! Aspecto visual declarado sin adelantar la revelación (SAI-029):
//! referencias locales de estilo, escena y sujeto asignadas a planos.
//!
//! El operador declara un catálogo de imágenes (identidad por ruta
//! relativa y huella de contenido, procedencia declarada, rol,
//! instante declarado en el reloj del montaje, clasificación y
//! elementos que deben conservarse) y asignaciones a planos o rangos.
//! Ninguna clasificación se infiere del nombre de fichero: lo que no
//! se declara es «sin clasificar» y queda marcado para revisión.
//!
//! La frontera de revelación es la misma del paquete ciego (SAI-017):
//! un corte alineado con una frontera de plano del reloj del montaje
//! (por defecto F576 en El paso, fin de S08 e inicio de S09). Aquí se
//! comprueba con la superficie pública `Film::locate`, sin duplicar
//! relojes: una referencia posterior a la revelación —por instante
//! declarado en o tras el corte, o por clasificación declarada
//! reveladora— se marca POSTERIOR A LA REVELACIÓN en la vista previa
//! y no puede adjuntarse a un destino que empiece antes del corte.
//!
//! «Enviar» en esta tarea es adjuntar: materializa un manifiesto de
//! estilo nuevo (nunca sobrescribe) donde cada toma lleva la huella
//! de su cámara —intacta al sustituir referencias— y la huella de la
//! toma completa, que sí incluye las referencias adjuntas. Sustituir
//! una imagen crea una declaración y un manifiesto nuevos; los
//! originales (ensayo, declaración, imágenes) nunca se escriben.
//! Reutilizando el enfoque de huellas de `lab --compare` (SAI-022),
//! comparar dos manifiestos marca para re-revisión solo las tomas
//! cuya huella cambió y sus uniones pertinentes.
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
use std::io::Write;
use std::path::{Path, PathBuf};

/// Identificador del esquema de la declaración de estilo.
#[allow(dead_code)]
pub const SCHEMA: &str = "saiakera.estilo.v1";
/// Identificador del esquema del manifiesto de estilo adjunto.
pub const MANIFEST_SCHEMA: &str = "saiakera.estilo-manifest.v1";

/// El destino ya existe y no se toca.
pub const DESTINATION_EXISTS: &str = "destination_exists";
/// Los argumentos no son utilizables.
pub const INVALID_ARGUMENT: &str = "invalid_argument";
/// La declaración de estilo no cumple el contrato.
pub const INVALID_DECLARATION: &str = "invalid_declaration";
/// Dos referencias o asignaciones declaran el mismo identificador.
pub const DUPLICATE_ID: &str = "duplicate_id";
/// La asignación nombra un plano que el montaje no declara.
pub const UNKNOWN_SHOT: &str = "unknown_shot";
/// La asignación nombra una referencia no declarada.
pub const UNKNOWN_REFERENCE: &str = "unknown_reference";
/// El alcance temporal es vacío o sale del montaje.
pub const INVALID_SCOPE: &str = "invalid_scope";
/// No se puede leer la imagen declarada de una referencia.
pub const MISSING_IMAGE: &str = "missing_image";
/// El corte no coincide con una frontera de plano del montaje.
pub const CUT_NOT_ALIGNED: &str = "cut_not_aligned";
/// Una referencia posterior a la revelación se adjunta antes del corte.
pub const SPOILER_ATTACHMENT: &str = "spoiler_attachment";
/// Fallo de entrada/salida al publicar el informe o el manifiesto.
pub const IO_ERROR: &str = "io_error";

/// Error de estilo con código estable, mensaje y ruta del dato.
#[derive(Debug, Clone)]
pub struct EstiloError {
    /// Código estable, legible sin interpretar texto humano.
    pub code: &'static str,
    /// Explicación para la persona que lee el error.
    pub message: String,
    /// Ruta del dato que falla, como `referencias[1].id`.
    pub path: Option<String>,
}
impl EstiloError {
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
    fn desde_montaje(e: &MontajeError) -> Self {
        Self {
            code: IO_ERROR,
            message: e.message.clone(),
            path: e.path.clone(),
        }
    }
}
impl fmt::Display for EstiloError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.path {
            Some(p) => write!(f, "{}: {} ({})", self.code, self.message, p),
            None => write!(f, "{}: {}", self.code, self.message),
        }
    }
}
impl Error for EstiloError {}
impl Serialize for EstiloError {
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

/// Rol declarado de una imagen de referencia.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Rol {
    /// Aspecto visual general del plano o rango.
    Estilo,
    /// La escena en la que transcurre la acción.
    Escena,
    /// El sujeto de la acción.
    Sujeto,
}
impl Rol {
    /// Nombre estable del rol, para el informe.
    pub fn nombre(self) -> &'static str {
        match self {
            Rol::Estilo => "estilo",
            Rol::Escena => "escena",
            Rol::Sujeto => "sujeto",
        }
    }
}

/// Clasificación declarada de una referencia respecto a la revelación.
///
/// La ausencia de declaración es `SinClasificar`: nunca se infiere del
/// nombre de fichero ni del plano al que se asigna.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Clasificacion {
    /// Declarada reveladora: su contenido pertenece a la revelación o
    /// a lo que viene después.
    Reveladora,
    /// Declarada no reveladora: no contiene lo que la revelación esconde.
    NoReveladora,
    /// Sin declarar: se adjunta solo marcada para revisión.
    #[default]
    SinClasificar,
}
impl Clasificacion {
    /// Nombre estable de la clasificación, para el informe.
    pub fn nombre(self) -> &'static str {
        match self {
            Clasificacion::Reveladora => "reveladora",
            Clasificacion::NoReveladora => "no_reveladora",
            Clasificacion::SinClasificar => "sin_clasificar",
        }
    }
}

/// Una imagen local declarada como referencia de aspecto.
///
/// `imagen` se declara con ruta relativa al directorio de la
/// declaración; la identidad de contenido es la huella Blake3 de sus
/// bytes, calculada al resolverla, nunca declarada a mano ni derivada
/// del nombre.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ReferenciaDeclarada {
    /// Identificador único de la referencia en esta declaración.
    pub id: String,
    /// Ruta local relativa de la imagen, junto a la declaración.
    pub imagen: String,
    /// Procedencia declarada por el operador: de dónde sale la imagen.
    pub procedencia: String,
    /// Rol de la imagen: estilo, escena o sujeto.
    pub rol: Rol,
    /// Instante declarado de la imagen en el reloj del montaje, si el
    /// operador lo conoce. Ausente: se desconoce, no se adivina.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instante_frame: Option<u32>,
    /// Clasificación declarada frente a la revelación. Sin declarar:
    /// sin clasificar, para revisión.
    #[serde(default, skip_serializing_if = "es_sin_clasificar")]
    pub clasificacion: Clasificacion,
    /// Elementos que la referencia debe conservar, declarados por el
    /// operador («la posición de la esfera», «el horizonte»…). La
    /// vista previa y el manifiesto los muestran siempre: ningún
    /// adjuntado puede perderlos en silencio.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub conservar: Vec<String>,
}
fn es_sin_clasificar(c: &Clasificacion) -> bool {
    *c == Clasificacion::SinClasificar
}

/// Alcance temporal declarado de una asignación.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "tipo", rename_all = "snake_case", deny_unknown_fields)]
pub enum AlcanceDeclarado {
    /// Un solo plano del montaje.
    Plano {
        /// Identificador del plano.
        plano: String,
    },
    /// Rango de planos, ambos inclusive, en el orden del montaje.
    RangoPlanos {
        /// Primer plano del rango.
        desde: String,
        /// Último plano del rango, inclusive.
        hasta: String,
    },
    /// Intervalo de fotogramas del reloj del montaje, `[desde, hasta)`.
    Fotogramas {
        /// Primer fotograma, inclusive.
        desde: u32,
        /// Fotograma siguiente al último, exclusivo.
        hasta: u32,
    },
}

/// Adjuntado declarado: una referencia del catálogo a un alcance.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AsignacionDeclarada {
    /// Identificador de la referencia declarada.
    pub referencia: String,
    /// Dónde se aplicará la referencia.
    pub alcance: AlcanceDeclarado,
}

/// Declaración de estilo/aspecto de un proyecto: catálogo de
/// referencias locales y asignaciones a planos o rangos. La declara
/// el operador; este módulo solo la resuelve, la marca y la adjunta.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Declaracion {
    /// Versión del esquema de la declaración.
    pub version: u8,
    /// Nombre declarado del proyecto de estilo, si se quiere nombrar.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nombre: Option<String>,
    /// Catálogo de imágenes de referencia.
    #[serde(default)]
    pub referencias: Vec<ReferenciaDeclarada>,
    /// Asignaciones de referencias a alcances del montaje.
    #[serde(default)]
    pub asignaciones: Vec<AsignacionDeclarada>,
}

/// Referencia resuelta: la declaración más su identidad de contenido
/// y las marcas derivadas solo de lo declarado. Es lo que se
/// serializa en informes y manifiestos: ruta relativa declarada,
/// nunca una ruta absoluta de la máquina.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ReferenciaResuelta {
    /// Identificador declarado de la referencia.
    pub id: String,
    /// Ruta relativa declarada de la imagen.
    pub imagen: String,
    /// Huella Blake3 del contenido de la imagen, al resolverla.
    pub hash: String,
    /// Procedencia declarada por el operador.
    pub procedencia: String,
    /// Rol declarado.
    pub rol: Rol,
    /// Instante declarado en el reloj del montaje, si se declaró.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instante_frame: Option<u32>,
    /// Clasificación declarada; sin declarar, `sin_clasificar`.
    pub clasificacion: Clasificacion,
    /// Elementos que debe conservar, declarados por el operador.
    pub conservar: Vec<String>,
    /// Posterior a la revelación por lo declarado: instante en o tras
    /// el corte, o clasificación reveladora. Nunca por el nombre.
    pub posterior_a_revelacion: bool,
    /// Motivo legible de la marca posterior, si la hay.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub motivo_posterior: Option<String>,
    /// Sin clasificar: requiere revisión humana antes de fiarse.
    pub requiere_revision: bool,
    /// Motivo legible de la revisión, si la hay.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub motivo_revision: Option<String>,
}

/// Alcance de una asignación ya resuelto en el reloj del montaje.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AlcanceResuelto {
    /// Primer fotograma del alcance, inclusive.
    pub desde: u32,
    /// Fotograma siguiente al último, exclusivo.
    pub hasta: u32,
    /// Descripción legible del alcance declarado y resuelto.
    pub descripcion: String,
}

/// Referencia adjunta a un alcance, tal como entra en una toma y en
/// el manifiesto. `estado` es `adjunta` o `para_revision` (sin
/// clasificar): una referencia para revisión nunca se presenta como
/// limpia.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ReferenciaAdjunta {
    /// Referencia resuelta completa.
    #[serde(flatten)]
    pub referencia: ReferenciaResuelta,
    /// Alcance resuelto de esta asignación.
    pub alcance: AlcanceResuelto,
    /// `adjunta` o `para_revision`.
    pub estado: String,
}

/// Toma de estilo de un plano: su cámara intacta y las referencias
/// adjuntas a ese plano. La huella de la toma incluye ambas; la de
/// la cámara, solo la cámara declarada en el ensayo.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TomaEstilo {
    /// Identificador del plano.
    pub plano: String,
    /// Primer fotograma de salida.
    pub start: u32,
    /// Último fotograma de salida, exclusivo.
    pub end: u32,
    /// Fotogramas del plano.
    pub frames: u32,
    /// Fotograma del mundo en que arranca.
    pub world_origin: u32,
    /// Huella de la cámara del plano (intervalo y declaración de
    /// cámara en el ensayo). Sustituir referencias no la toca.
    pub huella_camara: String,
    /// Huella de la toma completa: plano, cámara y referencias
    /// adjuntas (contenido, rol, clasificación, estado y elementos
    /// a conservar).
    pub huella_toma: String,
    /// Referencias cuyo alcance solapa este plano.
    pub referencias: Vec<ReferenciaAdjunta>,
    /// `vigente` o `requiere_revision` si alguna adjunta lo está.
    pub estado: String,
}

/// Unión entre dos planos consecutivos del montaje.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct UnionEstilo {
    /// Plano anterior.
    pub desde: String,
    /// Plano siguiente.
    pub hasta: String,
}

/// Manifiesto de estilo: el adjuntado materializado de una
/// declaración sobre un ensayo. Se escribe en destino nuevo y no
/// sobrescribe nada; sustituir es publicar otro manifiesto.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ManifiestoEstilo {
    /// Esquema del manifiesto.
    pub schema: String,
    /// Versión del manifiesto que este código escribe y acepta.
    pub version: u8,
    /// Identificador del ensayo de origen.
    pub ensayo: String,
    /// Identificador de la película del montaje.
    pub pelicula: String,
    /// Corte de revelación en el reloj del montaje.
    pub corte: u32,
    /// Plano que arranca en el corte: el de la revelación.
    pub plano_revelacion: String,
    /// Catálogo de referencias resueltas de la declaración.
    pub referencias: Vec<ReferenciaResuelta>,
    /// Una toma por plano del montaje, con o sin referencias.
    pub tomas: Vec<TomaEstilo>,
    /// Uniones entre planos consecutivos.
    pub uniones: Vec<UnionEstilo>,
}

/// Contexto resuelto de una declaración: catálogo con rutas locales
/// (nunca serializadas) y asignaciones con alcance ya resuelto.
struct Contexto {
    catalogo: Vec<(ReferenciaResuelta, PathBuf)>,
    asignaciones: Vec<ReferenciaAdjunta>,
}

fn identificador_valido(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 48
        && id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
}

/// Comprueba el corte en el reloj del montaje, con la misma regla del
/// paquete ciego (SAI-017): frontera entre dos planos, vía `locate`.
/// Devuelve el identificador del plano que arranca en el corte.
fn comprobar_corte(film: &Film, corte: u32) -> Result<String, EstiloError> {
    let frames = film.frames();
    if corte == 0 || corte >= frames {
        return Err(EstiloError::new(
            INVALID_ARGUMENT,
            format!(
                "El corte {corte} no parte el montaje de {frames} fotogramas: \
                 la revelación necesita fotogramas antes y después"
            ),
        ));
    }
    let antes = film.locate(corte - 1).map_err(|e| {
        EstiloError::new(
            INVALID_DECLARATION,
            format!("El montaje no se puede situar: {e}"),
        )
    })?;
    let despues = film.locate(corte).map_err(|e| {
        EstiloError::new(
            INVALID_DECLARATION,
            format!("El montaje no se puede situar: {e}"),
        )
    })?;
    if antes.shot.end != corte || despues.shot.start != corte {
        return Err(EstiloError::new(
            CUT_NOT_ALIGNED,
            format!(
                "El corte F{corte} cae dentro de un plano: el plano anterior \
                 sigue hasta F{} y el siguiente arranca en F{}; la frontera de \
                 revelación debe terminar exactamente en una frontera",
                antes.shot.end, despues.shot.start
            ),
        ));
    }
    Ok(despues.shot.id.to_string())
}

fn plano_por_id<'a>(film: &'a Film, id: &str, ruta: &str) -> Result<&'a Shot, EstiloError> {
    film.shots.iter().find(|s| s.id == id).ok_or_else(|| {
        EstiloError::con_ruta(
            UNKNOWN_SHOT,
            format!("El montaje no declara el plano {id}"),
            ruta.to_string(),
        )
    })
}

fn resolver_alcance(
    film: &Film,
    alcance: &AlcanceDeclarado,
    ruta: &str,
) -> Result<AlcanceResuelto, EstiloError> {
    match alcance {
        AlcanceDeclarado::Plano { plano } => {
            let s = plano_por_id(film, plano, &format!("{ruta}.plano"))?;
            Ok(AlcanceResuelto {
                desde: s.start,
                hasta: s.end,
                descripcion: format!("plano {plano} [F{}, F{})", s.start, s.end),
            })
        }
        AlcanceDeclarado::RangoPlanos { desde, hasta } => {
            let i = film
                .shots
                .iter()
                .position(|s| s.id == *desde)
                .ok_or_else(|| {
                    EstiloError::con_ruta(
                        UNKNOWN_SHOT,
                        format!("El montaje no declara el plano {desde}"),
                        format!("{ruta}.desde"),
                    )
                })?;
            let j = film
                .shots
                .iter()
                .position(|s| s.id == *hasta)
                .ok_or_else(|| {
                    EstiloError::con_ruta(
                        UNKNOWN_SHOT,
                        format!("El montaje no declara el plano {hasta}"),
                        format!("{ruta}.hasta"),
                    )
                })?;
            if j < i {
                return Err(EstiloError::con_ruta(
                    INVALID_SCOPE,
                    format!("El rango {desde}..{hasta} va al revés en el montaje"),
                    ruta.to_string(),
                ));
            }
            Ok(AlcanceResuelto {
                desde: film.shots[i].start,
                hasta: film.shots[j].end,
                descripcion: format!(
                    "planos {desde}..{hasta} [F{}, F{})",
                    film.shots[i].start, film.shots[j].end
                ),
            })
        }
        AlcanceDeclarado::Fotogramas { desde, hasta } => {
            let frames = film.frames();
            if desde >= hasta || *hasta > frames {
                return Err(EstiloError::con_ruta(
                    INVALID_SCOPE,
                    format!(
                        "El intervalo [F{desde}, F{hasta}) es vacío o sale del \
                         montaje de {frames} fotogramas"
                    ),
                    ruta.to_string(),
                ));
            }
            Ok(AlcanceResuelto {
                desde: *desde,
                hasta: *hasta,
                descripcion: format!("fotogramas [F{desde}, F{hasta})"),
            })
        }
    }
}

/// Resuelve la declaración contra el montaje: identidad de cada
/// imagen por su contenido, marcas posteriores y de revisión
/// derivadas solo de lo declarado, y alcances en fotogramas.
fn resolver(
    declaracion: &Declaracion,
    dir: &Path,
    film: &Film,
    corte: u32,
) -> Result<Contexto, EstiloError> {
    if declaracion.version != 1 {
        return Err(EstiloError::con_ruta(
            INVALID_DECLARATION,
            "Solo se admite la versión 1 de la declaración de estilo",
            "version",
        ));
    }
    let frames = film.frames();
    let mut catalogo: Vec<(ReferenciaResuelta, PathBuf)> = Vec::new();
    let mut por_id: BTreeMap<String, ReferenciaResuelta> = BTreeMap::new();
    for (i, ref_decl) in declaracion.referencias.iter().enumerate() {
        let base = format!("referencias[{i}]");
        if !identificador_valido(&ref_decl.id) {
            return Err(EstiloError::con_ruta(
                INVALID_DECLARATION,
                format!("Identificador de referencia incorrecto: {}", ref_decl.id),
                format!("{base}.id"),
            ));
        }
        if por_id.contains_key(&ref_decl.id) {
            return Err(EstiloError::con_ruta(
                DUPLICATE_ID,
                format!("La referencia {} está repetida", ref_decl.id),
                format!("{base}.id"),
            ));
        }
        if ref_decl.procedencia.trim().is_empty() {
            return Err(EstiloError::con_ruta(
                INVALID_DECLARATION,
                format!("La referencia {} no declara su procedencia", ref_decl.id),
                format!("{base}.procedencia"),
            ));
        }
        let imagen_path = Path::new(&ref_decl.imagen);
        if ref_decl.imagen.trim().is_empty() || imagen_path.is_absolute() {
            return Err(EstiloError::con_ruta(
                INVALID_DECLARATION,
                format!(
                    "La imagen de {} debe declararse con ruta relativa al \
                     proyecto o paquete, no {:?}",
                    ref_decl.id, ref_decl.imagen
                ),
                format!("{base}.imagen"),
            ));
        }
        if let Some(instante) = ref_decl.instante_frame
            && instante >= frames
        {
            return Err(EstiloError::con_ruta(
                INVALID_DECLARATION,
                format!(
                    "El instante F{instante} de {} sale del montaje de \
                     {frames} fotogramas",
                    ref_decl.id
                ),
                format!("{base}.instante_frame"),
            ));
        }
        for (k, elemento) in ref_decl.conservar.iter().enumerate() {
            if elemento.trim().is_empty() {
                return Err(EstiloError::con_ruta(
                    INVALID_DECLARATION,
                    format!(
                        "El elemento a conservar de {} no puede estar vacío",
                        ref_decl.id
                    ),
                    format!("{base}.conservar[{k}]"),
                ));
            }
        }
        let ruta_local = dir.join(imagen_path);
        let bytes = fs::read(&ruta_local).map_err(|e| {
            EstiloError::con_ruta(
                MISSING_IMAGE,
                format!(
                    "No se puede leer la imagen declarada de {} en {:?}: {e}",
                    ref_decl.id, ref_decl.imagen
                ),
                format!("{base}.imagen"),
            )
        })?;
        let hash = blake3::hash(&bytes).to_hex().to_string();
        let por_instante = ref_decl.instante_frame.is_some_and(|f| f >= corte);
        let por_clasificacion = ref_decl.clasificacion == Clasificacion::Reveladora;
        let posterior = por_instante || por_clasificacion;
        let motivo_posterior = if por_instante && por_clasificacion {
            Some(format!(
                "instante declarado F{} en o tras el corte F{corte} y \
                 clasificación declarada reveladora",
                ref_decl.instante_frame.unwrap_or(corte)
            ))
        } else if por_instante {
            Some(format!(
                "instante declarado F{} en o tras el corte F{corte}",
                ref_decl.instante_frame.unwrap_or(corte)
            ))
        } else if por_clasificacion {
            Some("clasificación declarada reveladora".to_string())
        } else {
            None
        };
        let requiere_revision = ref_decl.clasificacion == Clasificacion::SinClasificar;
        let resuelta = ReferenciaResuelta {
            id: ref_decl.id.clone(),
            imagen: ref_decl.imagen.clone(),
            hash,
            procedencia: ref_decl.procedencia.clone(),
            rol: ref_decl.rol,
            instante_frame: ref_decl.instante_frame,
            clasificacion: ref_decl.clasificacion,
            conservar: ref_decl.conservar.clone(),
            posterior_a_revelacion: posterior,
            motivo_posterior,
            requiere_revision,
            motivo_revision: requiere_revision.then(|| {
                format!(
                    "sin clasificar: el operador debe declarar si revela \
                     contenido en o tras F{corte}; no se infiere del nombre"
                )
            }),
        };
        por_id.insert(resuelta.id.clone(), resuelta.clone());
        catalogo.push((resuelta, ruta_local));
    }
    let mut asignaciones: Vec<ReferenciaAdjunta> = Vec::new();
    let mut vistas: BTreeSet<(String, u32, u32)> = BTreeSet::new();
    for (i, asig) in declaracion.asignaciones.iter().enumerate() {
        let base = format!("asignaciones[{i}]");
        let referencia = por_id.get(&asig.referencia).ok_or_else(|| {
            EstiloError::con_ruta(
                UNKNOWN_REFERENCE,
                format!(
                    "La asignación nombra la referencia {} no declarada",
                    asig.referencia
                ),
                format!("{base}.referencia"),
            )
        })?;
        let alcance = resolver_alcance(film, &asig.alcance, &format!("{base}.alcance"))?;
        if !vistas.insert((asig.referencia.clone(), alcance.desde, alcance.hasta)) {
            return Err(EstiloError::con_ruta(
                DUPLICATE_ID,
                format!(
                    "La referencia {} ya está asignada a {}",
                    asig.referencia, alcance.descripcion
                ),
                base.clone(),
            ));
        }
        asignaciones.push(ReferenciaAdjunta {
            referencia: referencia.clone(),
            estado: if referencia.requiere_revision {
                "para_revision".to_string()
            } else {
                "adjunta".to_string()
            },
            alcance,
        });
    }
    Ok(Contexto {
        catalogo,
        asignaciones,
    })
}

/// Guardia anti-spoiler (AC2): una referencia posterior a la
/// revelación por lo declarado no se adjunta a un destino que
/// empiece antes del corte. El error nombra la referencia y el
/// destino; no se publica manifiesto alguno.
fn comprobar_guardia(ctx: &Contexto, corte: u32) -> Result<(), EstiloError> {
    for adjunta in &ctx.asignaciones {
        let r = &adjunta.referencia;
        if r.posterior_a_revelacion && adjunta.alcance.desde < corte {
            return Err(EstiloError::new(
                SPOILER_ATTACHMENT,
                format!(
                    "La referencia {id} es posterior a la revelación ({motivo}) y no \
                     se adjunta a {destino}, que empieza en F{desde} antes del corte \
                     F{corte}: adjuntarla adelantaría la revelación",
                    id = r.id,
                    motivo = r.motivo_posterior.as_deref().unwrap_or("marcada posterior"),
                    destino = adjunta.alcance.descripcion,
                    desde = adjunta.alcance.desde,
                ),
            ));
        }
    }
    Ok(())
}

fn actualizar(h: &mut blake3::Hasher, bytes: &[u8]) {
    h.update(&(bytes.len() as u64).to_le_bytes());
    h.update(bytes);
}

/// Huella de la cámara de un plano: intervalo, origen en el mundo y
/// declaración de cámara del ensayo. Sustituir referencias de estilo
/// no la toca: es la prueba de que el operador sustituye sin cambiar
/// la cámara (AC2).
fn huella_camara(shot: &Shot, camera: &Camera) -> String {
    let mut h = blake3::Hasher::new();
    h.update(b"saiakera:estilo-camara:v1");
    h.update(shot.id.as_bytes());
    h.update(&shot.start.to_le_bytes());
    h.update(&shot.end.to_le_bytes());
    h.update(&shot.world_origin.to_le_bytes());
    let declarada = serde_json::to_vec(camera).unwrap_or_default();
    actualizar(&mut h, &declarada);
    h.finalize().to_hex().to_string()
}

/// Huella de la toma completa de un plano, con el enfoque de SAI-022:
/// entra la cámara y cada referencia adjunta (contenido, rol,
/// clasificación, estado e elementos a conservar), así que sin
/// cambio de referencia la huella se conserva y con sustitución
/// cambia solo donde la referencia se usa.
fn huella_toma(shot: &Shot, camara: &str, referencias: &[ReferenciaAdjunta]) -> String {
    let mut h = blake3::Hasher::new();
    h.update(b"saiakera:estilo-toma:v1");
    h.update(shot.id.as_bytes());
    h.update(&shot.start.to_le_bytes());
    h.update(&shot.end.to_le_bytes());
    h.update(&shot.world_origin.to_le_bytes());
    actualizar(&mut h, camara.as_bytes());
    let mut ordenadas: Vec<&ReferenciaAdjunta> = referencias.iter().collect();
    ordenadas.sort_by(|a, b| {
        (a.alcance.desde, &a.referencia.id).cmp(&(b.alcance.desde, &b.referencia.id))
    });
    h.update(&(ordenadas.len() as u64).to_le_bytes());
    for adjunta in ordenadas {
        let r = &adjunta.referencia;
        actualizar(&mut h, r.hash.as_bytes());
        actualizar(&mut h, r.rol.nombre().as_bytes());
        actualizar(&mut h, r.clasificacion.nombre().as_bytes());
        actualizar(&mut h, adjunta.estado.as_bytes());
        h.update(&r.instante_frame.unwrap_or(u32::MAX).to_le_bytes());
        h.update(&(r.conservar.len() as u64).to_le_bytes());
        for elemento in &r.conservar {
            actualizar(&mut h, elemento.as_bytes());
        }
        h.update(&adjunta.alcance.desde.to_le_bytes());
        h.update(&adjunta.alcance.hasta.to_le_bytes());
    }
    h.finalize().to_hex().to_string()
}

/// Manifiesto de una declaración ya resuelta y guardada: una toma
/// por plano, con las referencias cuyo alcance solapa ese plano.
fn manifiesto_desde(
    doc: &Ensayo,
    ctx: &Contexto,
    corte: u32,
    plano_revelacion: &str,
) -> ManifiestoEstilo {
    let film = &doc.pelicula;
    let mut tomas = Vec::with_capacity(film.shots.len());
    for shot in &film.shots {
        let camera = &doc
            .camaras
            .iter()
            .find(|p| p.id == shot.id)
            .expect("validar garantiza la cámara")
            .camera;
        let camara = huella_camara(shot, camera);
        let referencias: Vec<ReferenciaAdjunta> = ctx
            .asignaciones
            .iter()
            .filter(|a| a.alcance.desde < shot.end && shot.start < a.alcance.hasta)
            .cloned()
            .collect();
        let estado = if referencias.iter().any(|a| a.referencia.requiere_revision) {
            "requiere_revision".to_string()
        } else {
            "vigente".to_string()
        };
        let toma = huella_toma(shot, &camara, &referencias);
        tomas.push(TomaEstilo {
            plano: shot.id.to_string(),
            start: shot.start,
            end: shot.end,
            frames: shot.end - shot.start,
            world_origin: shot.world_origin,
            huella_camara: camara,
            huella_toma: toma,
            referencias,
            estado,
        });
    }
    ManifiestoEstilo {
        schema: MANIFEST_SCHEMA.to_string(),
        version: 1,
        ensayo: doc.name.clone(),
        pelicula: film.film.to_string(),
        corte,
        plano_revelacion: plano_revelacion.to_string(),
        referencias: ctx.catalogo.iter().map(|(r, _)| r.clone()).collect(),
        tomas,
        uniones: film
            .shots
            .windows(2)
            .map(|par| UnionEstilo {
                desde: par[0].id.to_string(),
                hasta: par[1].id.to_string(),
            })
            .collect(),
    }
}

/// Escribe un JSON en destino nuevo, nunca sobre uno existente.
fn escribir_nuevo(destino: &Path, contenido: &[u8]) -> Result<(), EstiloError> {
    if destino.exists() {
        return Err(EstiloError::new(
            DESTINATION_EXISTS,
            format!("El destino ya existe: {}", destino.display()),
        ));
    }
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(destino)
        .map_err(|e| {
            if e.kind() == std::io::ErrorKind::AlreadyExists {
                EstiloError::new(
                    DESTINATION_EXISTS,
                    format!("El destino ya existe: {}", destino.display()),
                )
            } else {
                EstiloError::new(
                    IO_ERROR,
                    format!("No se puede crear {}: {e}", destino.display()),
                )
            }
        })?;
    file.write_all(contenido).map_err(|e| {
        EstiloError::new(
            IO_ERROR,
            format!("No se puede escribir {}: {e}", destino.display()),
        )
    })?;
    Ok(())
}

/// Lee la declaración de un fichero; las imágenes se resuelven junto
/// a él. Devuelve el directorio de la declaración para resolverlas.
pub fn cargar_declaracion(ruta: &Path) -> Result<(Declaracion, PathBuf), EstiloError> {
    let bytes = fs::read(ruta).map_err(|e| {
        EstiloError::new(
            INVALID_DECLARATION,
            format!("No se puede leer la declaración {}: {e}", ruta.display()),
        )
    })?;
    let declaracion: Declaracion = serde_json::from_slice(&bytes).map_err(|e| {
        EstiloError::new(
            INVALID_DECLARATION,
            format!(
                "La declaración {} no cumple el contrato: {e}",
                ruta.display()
            ),
        )
    })?;
    let dir = ruta
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."));
    Ok((declaracion, dir))
}

/// Valida el ensayo, resuelve la declaración y el corte, y devuelve
/// el contexto junto al identificador del plano de la revelación.
fn preparar(
    doc: &Ensayo,
    declaracion: &Declaracion,
    dir: &Path,
    corte: u32,
) -> Result<(Contexto, String), EstiloError> {
    doc.validar().map_err(|e| EstiloError::desde_montaje(&e))?;
    let plano_revelacion = comprobar_corte(&doc.pelicula, corte)?;
    let ctx = resolver(declaracion, dir, &doc.pelicula, corte)?;
    Ok((ctx, plano_revelacion))
}

/// Adjunta la declaración al ensayo (AC2/AC3) y publica el manifiesto
/// en un destino nuevo. La guardia anti-spoiler se comprueba antes
/// de escribir nada: si se rechaza, no hay manifiesto y ninguna
/// referencia queda adjunta. Una referencia sin clasificar se
/// adjunta marcada `para_revision`, nunca como limpia. El ensayo, la
/// declaración y las imágenes no se escriben.
pub fn adjuntar(
    doc: &Ensayo,
    declaracion: &Declaracion,
    dir: &Path,
    corte: u32,
    destino: &Path,
) -> Result<ManifiestoEstilo, EstiloError> {
    let (ctx, plano_revelacion) = preparar(doc, declaracion, dir, corte)?;
    comprobar_guardia(&ctx, corte)?;
    let manifiesto = manifiesto_desde(doc, &ctx, corte, &plano_revelacion);
    let mut contenido = serde_json::to_vec_pretty(&manifiesto).map_err(|e| {
        EstiloError::new(
            IO_ERROR,
            format!("No se puede serializar el manifiesto: {e}"),
        )
    })?;
    contenido.push(b'\n');
    escribir_nuevo(destino, &contenido)?;
    Ok(manifiesto)
}

/// Lee un manifiesto de estilo publicado por [`adjuntar`].
pub fn cargar_manifiesto(ruta: &Path) -> Result<ManifiestoEstilo, EstiloError> {
    let bytes = fs::read(ruta).map_err(|e| {
        EstiloError::new(
            INVALID_ARGUMENT,
            format!("No se puede leer el manifiesto {}: {e}", ruta.display()),
        )
    })?;
    let manifiesto: ManifiestoEstilo = serde_json::from_slice(&bytes).map_err(|e| {
        EstiloError::new(
            INVALID_ARGUMENT,
            format!(
                "El manifiesto {} no cumple el contrato: {e}",
                ruta.display()
            ),
        )
    })?;
    if manifiesto.schema != MANIFEST_SCHEMA || manifiesto.version != 1 {
        return Err(EstiloError::new(
            INVALID_ARGUMENT,
            format!(
                "El manifiesto {} declara {} v{} y se esperaba \
                 {MANIFEST_SCHEMA} v1",
                ruta.display(),
                manifiesto.schema,
                manifiesto.version
            ),
        ));
    }
    Ok(manifiesto)
}

/// Comparación de una toma entre dos manifiestos.
#[derive(Clone, Debug, Serialize)]
pub struct TomaCompare {
    /// Identificador del plano.
    pub plano: String,
    /// Huella de la toma en el manifiesto anterior, si existía.
    pub huella_toma_antes: Option<String>,
    /// Huella de la toma en el manifiesto posterior, si existe.
    pub huella_toma_despues: Option<String>,
    /// Huella de la cámara antes, si el plano existía.
    pub huella_camara_antes: Option<String>,
    /// Huella de la cámara después, si el plano existe.
    pub huella_camara_despues: Option<String>,
    /// `unchanged`, `changed`, `added` o `removed`.
    pub estado: &'static str,
    /// Huella de toma idéntica: la toma no hay que re-revisarla.
    pub reusable: bool,
    /// La huella de cámara no cambió (o el plano es nuevo).
    pub camara_intacta: bool,
}

/// Unión afectada entre dos manifiestos.
#[derive(Clone, Debug, Serialize)]
pub struct UnionCompare {
    /// Plano anterior.
    pub desde: String,
    /// Plano siguiente.
    pub hasta: String,
    /// Algún extremo cambió de huella: hay que re-revisarla.
    pub afectada: bool,
}

/// Informe de comparar dos manifiestos de estilo (AC3): qué tomas
/// y qué uniones quedan marcadas para re-revisión al sustituir una
/// referencia, y qué cámaras permanecen intactas.
#[derive(Clone, Debug, Serialize)]
pub struct CompareReport {
    /// Identificador del esquema del informe.
    pub schema: &'static str,
    /// Identificador del ensayo comparado.
    pub ensayo: String,
    /// Identificador de la película comparada.
    pub pelicula: String,
    /// Corte de revelación común a ambos manifiestos.
    pub corte: u32,
    /// Plano de la revelación.
    pub plano_revelacion: String,
    /// Una fila por plano de la unión de ambos montajes.
    pub tomas: Vec<TomaCompare>,
    /// Planos cuya toma cambió, se añadió o se retiró.
    pub affected_shots: Vec<String>,
    /// Uniones con algún extremo afectado.
    pub affected_cuts: Vec<UnionCompare>,
    /// Todas las uniones, con su marca.
    pub uniones: Vec<UnionCompare>,
    /// Planos presentes en ambos cuya huella de cámara no cambió.
    pub camaras_intactas: Vec<String>,
    /// Resumen legible de la invalidación selectiva.
    pub resumen: String,
}

/// Compara dos manifiestos del mismo ensayo y montaje. Solo las
/// tomas cuya huella cambió —porque usan la referencia sustituida—
/// y sus uniones quedan afectadas; las demás conservan huella (AC3).
pub fn comparar(
    antes: &ManifiestoEstilo,
    despues: &ManifiestoEstilo,
) -> Result<CompareReport, EstiloError> {
    if antes.ensayo != despues.ensayo || antes.pelicula != despues.pelicula {
        return Err(EstiloError::new(
            INVALID_ARGUMENT,
            format!(
                "Los manifiestos son de ensayos o películas distintas \
                 ({} / {} frente a {} / {})",
                antes.ensayo, antes.pelicula, despues.ensayo, despues.pelicula
            ),
        ));
    }
    if antes.corte != despues.corte {
        return Err(EstiloError::new(
            INVALID_ARGUMENT,
            format!(
                "Los manifiestos declaran cortes distintos (F{} frente a F{}): \
                 la comparación no mezclaría dos fronteras",
                antes.corte, despues.corte
            ),
        ));
    }
    let antes_por_id: BTreeMap<&str, &TomaEstilo> =
        antes.tomas.iter().map(|t| (t.plano.as_str(), t)).collect();
    let despues_por_id: BTreeMap<&str, &TomaEstilo> = despues
        .tomas
        .iter()
        .map(|t| (t.plano.as_str(), t))
        .collect();
    let mut orden: Vec<String> = Vec::new();
    for toma in &despues.tomas {
        orden.push(toma.plano.clone());
    }
    for toma in &antes.tomas {
        if !despues_por_id.contains_key(toma.plano.as_str()) {
            orden.push(toma.plano.clone());
        }
    }
    let mut tomas = Vec::new();
    let mut affected_shots = Vec::new();
    let mut camaras_intactas = Vec::new();
    for plano in &orden {
        let (a, d) = (
            antes_por_id.get(plano.as_str()),
            despues_por_id.get(plano.as_str()),
        );
        let (estado, reusable, camara_intacta) = match (a, d) {
            (Some(a), Some(d)) => {
                let cambiada = a.huella_toma != d.huella_toma;
                let intacta = a.huella_camara == d.huella_camara;
                if intacta {
                    camaras_intactas.push(plano.clone());
                }
                (
                    if cambiada { "changed" } else { "unchanged" },
                    !cambiada,
                    intacta,
                )
            }
            (None, Some(_)) => ("added", false, true),
            (Some(_), None) => ("removed", false, false),
            (None, None) => unreachable!("el plano sale de alguno de los dos"),
        };
        if !reusable {
            affected_shots.push(plano.clone());
        }
        tomas.push(TomaCompare {
            plano: plano.clone(),
            huella_toma_antes: a.map(|t| t.huella_toma.clone()),
            huella_toma_despues: d.map(|t| t.huella_toma.clone()),
            huella_camara_antes: a.map(|t| t.huella_camara.clone()),
            huella_camara_despues: d.map(|t| t.huella_camara.clone()),
            estado,
            reusable,
            camara_intacta,
        });
    }
    let afectadas: BTreeSet<&str> = affected_shots.iter().map(String::as_str).collect();
    let mut uniones = Vec::new();
    let mut affected_cuts = Vec::new();
    for par in despues.tomas.windows(2) {
        let union = UnionCompare {
            desde: par[0].plano.clone(),
            hasta: par[1].plano.clone(),
            afectada: afectadas.contains(par[0].plano.as_str())
                || afectadas.contains(par[1].plano.as_str()),
        };
        if union.afectada {
            affected_cuts.push(union.clone());
        }
        uniones.push(union);
    }
    let resumen = if affected_shots.is_empty() {
        "ninguna toma cambió: todas las huellas se conservan".to_string()
    } else {
        format!(
            "re-revisar solo las tomas [{}] y sus uniones afectadas [{}]; \
             las demás conservan su huella y la cámara de cada plano \
             comparada permanece intacta donde se declara",
            affected_shots.join(", "),
            affected_cuts
                .iter()
                .map(|u| format!("{}-{}", u.desde, u.hasta))
                .collect::<Vec<_>>()
                .join(", ")
        )
    };
    Ok(CompareReport {
        schema: "saiakera.estilo-compare.v1",
        ensayo: despues.ensayo.clone(),
        pelicula: despues.pelicula.clone(),
        corte: despues.corte,
        plano_revelacion: despues.plano_revelacion.clone(),
        tomas,
        affected_shots,
        affected_cuts,
        uniones,
        camaras_intactas,
        resumen,
    })
}

/// Fila de la vista previa de un plano (AC1): su guía real y las
/// referencias asignadas que solapan el plano, con todos los campos
/// declarados de cada una.
#[derive(Clone, Debug, Serialize)]
pub struct FilaPreview {
    /// Identificador del plano.
    pub plano: String,
    /// Primer fotograma del plano.
    pub start: u32,
    /// Último fotograma del plano, exclusivo.
    pub end: u32,
    /// Fotograma de montaje cuya imagen es la guía mostrada.
    pub fotograma_muestra: u32,
    /// Referencias asignadas a este plano, tal como se adjuntarían.
    pub referencias: Vec<ReferenciaAdjunta>,
}

/// Informe estructurado de la vista previa (AC1), publicado por
/// stdout junto a la hoja HTML lado a lado.
#[derive(Clone, Debug, Serialize)]
pub struct PreviewReport {
    /// Identificador del esquema del informe.
    pub schema: &'static str,
    /// Identificador del ensayo.
    pub ensayo: String,
    /// Identificador de la película del montaje.
    pub pelicula: String,
    /// Corte de revelación en el reloj del montaje.
    pub corte: u32,
    /// Plano que arranca en el corte.
    pub plano_revelacion: String,
    /// Una fila por plano, en orden de montaje.
    pub filas: Vec<FilaPreview>,
    /// Referencias del catálogo sin ninguna asignación.
    pub referencias_sin_asignar: Vec<ReferenciaResuelta>,
}

/// Muestra real de un plano: el fotograma central del plano dibujado
/// con la cámara declarada del ensayo, como en la codificación del
/// ensayo (mismo muestreo `u`, misma pose del reloj del mundo).
fn muestra_guia(doc: &Ensayo, shot: &Shot) -> Result<(u32, Vec<u8>), EstiloError> {
    let len = shot.end - shot.start;
    let fotograma = shot.start + len / 2;
    let p = doc.pelicula.locate(fotograma).map_err(|e| {
        EstiloError::new(
            INVALID_DECLARATION,
            format!("El montaje no se puede situar en F{fotograma}: {e}"),
        )
    })?;
    let u = if len <= 1 {
        0.0
    } else {
        p.local_frame as f32 / (len - 1) as f32
    };
    let resueltas = resolver_en(&doc.escena, p.world_frame);
    let camera = &doc
        .camaras
        .iter()
        .find(|plano| plano.id == shot.id)
        .expect("validar garantiza la cámara")
        .camera;
    let camara = camara_en(camera, &resueltas, u).map_err(|e| EstiloError::desde_montaje(&e))?;
    let (imagen, _, _) = dibujar_con(
        &resueltas,
        &camara,
        &doc.escena.road,
        &doc.escena.subject,
        &Apariencia::sin_efectos(),
        false,
    );
    let mut jpeg = Vec::new();
    Encoder::new(&mut jpeg, 88)
        .encode(
            &imagen,
            crate::scene::W as u16,
            crate::scene::H as u16,
            ColorType::Rgb,
        )
        .map_err(|e| EstiloError::new(IO_ERROR, format!("No se puede codificar la guía: {e}")))?;
    Ok((fotograma, jpeg))
}

fn esc(texto: &str) -> String {
    let mut salida = String::with_capacity(texto.len());
    for c in texto.chars() {
        match c {
            '&' => salida.push_str("&amp;"),
            '<' => salida.push_str("&lt;"),
            '>' => salida.push_str("&gt;"),
            '"' => salida.push_str("&quot;"),
            '\'' => salida.push_str("&#39;"),
            _ => salida.push(c),
        }
    }
    salida
}

fn marcas_html(r: &ReferenciaResuelta) -> String {
    let mut marcas = String::new();
    if r.posterior_a_revelacion {
        marcas.push_str("<strong class=\"posterior\">POSTERIOR A LA REVELACIÓN</strong>");
        if let Some(motivo) = &r.motivo_posterior {
            marcas.push_str(&format!(" <small>({})</small>", esc(motivo)));
        }
        marcas.push(' ');
    }
    if r.requiere_revision {
        marcas.push_str("<strong class=\"revision\">REQUIERE REVISIÓN — para revisión</strong>");
        if let Some(motivo) = &r.motivo_revision {
            marcas.push_str(&format!(" <small>({})</small>", esc(motivo)));
        }
    }
    marcas
}

fn bloque_referencia_html(adjunta: &ReferenciaAdjunta, imagen_b64: &str) -> String {
    let r = &adjunta.referencia;
    let instante = match r.instante_frame {
        Some(f) => format!("F{f}"),
        None => "sin instante declarado".to_string(),
    };
    let conservar = if r.conservar.is_empty() {
        "<li>(ninguno declarado)</li>".to_string()
    } else {
        r.conservar
            .iter()
            .map(|e| format!("<li>{}</li>", esc(e)))
            .collect::<String>()
    };
    format!(
        "<figure><img alt=\"Referencia {id}\" src=\"data:image/jpeg;base64,{b64}\">\
         <figcaption><strong>{id}</strong> <code>{hash}</code> {marcas}</figcaption>\
         <dl><dt>Procedencia</dt><dd>{proc}</dd>\
         <dt>Rol</dt><dd>{rol}</dd>\
         <dt>Alcance temporal</dt><dd>{alcance} (adjunta en estado {estado})</dd>\
         <dt>Imagen</dt><dd><code>{imagen}</code></dd>\
         <dt>Clasificación</dt><dd>{clasificacion}</dd>\
         <dt>Instante declarado</dt><dd>{instante}</dd>\
         <dt>Elementos que debe conservar</dt><dd><ul>{conservar}</ul></dd></dl></figure>",
        id = esc(&r.id),
        b64 = imagen_b64,
        hash = esc(&r.hash),
        marcas = marcas_html(r),
        proc = esc(&r.procedencia),
        rol = r.rol.nombre(),
        alcance = esc(&adjunta.alcance.descripcion),
        estado = esc(&adjunta.estado),
        imagen = esc(&r.imagen),
        clasificacion = r.clasificacion.nombre(),
        instante = esc(&instante),
        conservar = conservar,
    )
}

/// Vista previa lado a lado (AC1): escribe la hoja HTML autónoma
/// (guía real de cada plano a un lado, imagen de estilo elegida al
/// otro) en un destino nuevo, y devuelve el informe estructurado
/// para publicarlo por stdout. La hoja es el patrón de `lab`: un
/// solo fichero autocontenido, destino nunca sobrescrito. Una
/// referencia posterior a la revelación se marca en la hoja antes de
/// cualquier adjuntado; la vista previa no adjunta nada.
pub fn escribir_preview(
    doc: &Ensayo,
    declaracion: &Declaracion,
    dir: &Path,
    corte: u32,
    destino: &Path,
) -> Result<PreviewReport, EstiloError> {
    if destino.exists() {
        return Err(EstiloError::new(
            DESTINATION_EXISTS,
            format!("El destino ya existe: {}", destino.display()),
        ));
    }
    let (ctx, plano_revelacion) = preparar(doc, declaracion, dir, corte)?;
    let bytes_por_id: BTreeMap<String, Vec<u8>> = ctx
        .catalogo
        .iter()
        .map(|(r, ruta)| {
            Ok((
                r.id.clone(),
                fs::read(ruta).map_err(|e| {
                    EstiloError::new(
                        MISSING_IMAGE,
                        format!("No se puede leer la imagen de {}: {e}", r.id),
                    )
                })?,
            ))
        })
        .collect::<Result<BTreeMap<_, _>, EstiloError>>()?;
    let mut filas = Vec::new();
    let mut secciones = String::new();
    for shot in &doc.pelicula.shots {
        let (fotograma_muestra, guia_jpeg) = muestra_guia(doc, shot)?;
        let referencias: Vec<ReferenciaAdjunta> = ctx
            .asignaciones
            .iter()
            .filter(|a| a.alcance.desde < shot.end && shot.start < a.alcance.hasta)
            .cloned()
            .collect();
        let mut bloques = String::new();
        for adjunta in &referencias {
            let b64 = STANDARD.encode(&bytes_por_id[&adjunta.referencia.id]);
            bloques.push_str(&bloque_referencia_html(adjunta, &b64));
        }
        if bloques.is_empty() {
            bloques.push_str("<p><em>Sin referencia de estilo asignada.</em></p>");
        }
        secciones.push_str(&format!(
            "<section><h2>Plano {plano} <small>[F{start}, F{end}) · guía F{muestra}</small></h2>\
             <div class=\"pair\">\
             <figure><img alt=\"Guía del plano {plano}\" src=\"data:image/jpeg;base64,{guia}\">\
             <figcaption><strong>Guía</strong> <small>muestra real F{muestra}</small></figcaption></figure>\
             {bloques}</div></section>",
            plano = esc(&shot.id),
            start = shot.start,
            end = shot.end,
            muestra = fotograma_muestra,
            guia = STANDARD.encode(&guia_jpeg),
            bloques = bloques,
        ));
        filas.push(FilaPreview {
            plano: shot.id.to_string(),
            start: shot.start,
            end: shot.end,
            fotograma_muestra,
            referencias,
        });
    }
    let asignadas: BTreeSet<&str> = ctx
        .asignaciones
        .iter()
        .map(|a| a.referencia.id.as_str())
        .collect();
    let sin_asignar: Vec<ReferenciaResuelta> = ctx
        .catalogo
        .iter()
        .map(|(r, _)| r.clone())
        .filter(|r| !asignadas.contains(r.id.as_str()))
        .collect();
    let html = format!(
        "<!doctype html>\n<html lang=\"es\"><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\
         <title>Saiakera · Aspecto visual y revelación</title>\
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
         </style><main><h1>Aspecto visual sin adelantar la revelación</h1>\
         <p>{ensayo} · {pelicula} · corte F{corte} (el plano {rev} arranca en la \
         revelación). A la izquierda, la guía real de cada plano; a la derecha, \
         la imagen de estilo elegida con su procedencia, rol, alcance y \
         elementos que debe conservar. La vista previa no adjunta nada.</p>\
         {secciones}</main></html>\n",
        ensayo = esc(&doc.name),
        pelicula = esc(&doc.pelicula.film),
        corte = corte,
        rev = esc(&plano_revelacion),
        secciones = secciones,
    );
    escribir_nuevo(destino, html.as_bytes())?;
    Ok(PreviewReport {
        schema: "saiakera.estilo-preview.v1",
        ensayo: doc.name.clone(),
        pelicula: doc.pelicula.film.to_string(),
        corte,
        plano_revelacion,
        filas,
        referencias_sin_asignar: sin_asignar,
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
            std::env::temp_dir().join(format!("sai029-estilo-{name}-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// Ensayo mínimo de tres planos: el corte F8 separa S02 de S03,
    /// como F576 separa S08 de S09 en El paso.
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
        let mut datos = vec![0u8; 8 * 8 * 3];
        for px in datos.as_chunks_mut::<3>().0 {
            px[0] = r;
            px[1] = g;
            px[2] = b;
        }
        let mut salida = Vec::new();
        Encoder::new(&mut salida, 90)
            .encode(&datos, 8, 8, ColorType::Rgb)
            .unwrap();
        salida
    }

    fn declaracion(valor: serde_json::Value) -> Declaracion {
        serde_json::from_value(valor).unwrap()
    }

    /// Declaración base: estilo no revelador en S02, reveladora de
    /// S03 en S03 y una sin clasificar en S01 con nombre de fichero
    /// que sugiere S09 (el nombre nunca clasifica).
    fn base(dir: &Path) -> Declaracion {
        fs::write(dir.join("estilo-s02.jpg"), jpeg(200, 30, 30)).unwrap();
        fs::write(dir.join("reveladora-s03.jpg"), jpeg(30, 200, 30)).unwrap();
        fs::write(dir.join("s09-sorpresa.jpg"), jpeg(30, 30, 200)).unwrap();
        declaracion(serde_json::json!({
            "version": 1,
            "referencias": [
                { "id": "estilo-s02", "imagen": "estilo-s02.jpg",
                  "procedencia": "still local de prueba F5", "rol": "estilo",
                  "instante_frame": 5, "clasificacion": "no_reveladora",
                  "conservar": ["la posición de la esfera", "el horizonte"] },
                { "id": "reveladora-s03", "imagen": "reveladora-s03.jpg",
                  "procedencia": "still local de prueba F9", "rol": "escena",
                  "instante_frame": 9, "clasificacion": "reveladora",
                  "conservar": ["el puente completo"] },
                { "id": "sin-clasificar", "imagen": "s09-sorpresa.jpg",
                  "procedencia": "still local sin declarar", "rol": "sujeto",
                  "conservar": ["la silueta del carro"] }
            ],
            "asignaciones": [
                { "referencia": "estilo-s02", "alcance": { "tipo": "plano", "plano": "S02" } },
                { "referencia": "reveladora-s03", "alcance": { "tipo": "plano", "plano": "S03" } },
                { "referencia": "sin-clasificar", "alcance": { "tipo": "plano", "plano": "S01" } }
            ]
        }))
    }

    #[test]
    fn ac1_preview_lado_a_lado_marca_posterior_y_revision() {
        let dir = tmpdir("preview");
        let doc = mini();
        let decl = base(&dir);
        let destino = dir.join("previa.html");
        let report = escribir_preview(&doc, &decl, &dir, 8, &destino).unwrap();
        assert_eq!(report.plano_revelacion, "S03");
        assert_eq!(report.corte, 8);
        let fila_s02 = report.filas.iter().find(|f| f.plano == "S02").unwrap();
        assert_eq!(fila_s02.referencias.len(), 1);
        let estilo = &fila_s02.referencias[0].referencia;
        assert_eq!(estilo.id, "estilo-s02");
        assert_eq!(estilo.procedencia, "still local de prueba F5");
        assert_eq!(estilo.rol, Rol::Estilo);
        assert_eq!(
            estilo.conservar,
            ["la posición de la esfera", "el horizonte"]
        );
        assert!(!estilo.posterior_a_revelacion);
        assert_eq!(
            fila_s02.referencias[0].alcance.descripcion,
            "plano S02 [F4, F8)"
        );
        assert_eq!(fila_s02.fotograma_muestra, 6);
        let fila_s03 = report.filas.iter().find(|f| f.plano == "S03").unwrap();
        let reveladora = &fila_s03.referencias[0].referencia;
        assert!(
            reveladora.posterior_a_revelacion,
            "S03 declarada: posterior"
        );
        let fila_s01 = report.filas.iter().find(|f| f.plano == "S01").unwrap();
        let sin = &fila_s01.referencias[0].referencia;
        assert_eq!(sin.clasificacion, Clasificacion::SinClasificar);
        assert!(sin.requiere_revision);
        assert!(
            !sin.posterior_a_revelacion,
            "el nombre s09-sorpresa.jpg no clasifica ni adelanta"
        );
        assert_eq!(fila_s01.referencias[0].estado, "para_revision");

        let html = fs::read_to_string(&destino).unwrap();
        for token in [
            "POSTERIOR A LA REVELACIÓN",
            "REQUIERE REVISIÓN",
            "estilo-s02",
            "still local de prueba F5",
            "la posición de la esfera",
            "el horizonte",
            "Guía",
            "sin-clasificar",
        ] {
            assert!(html.contains(token), "la hoja debe contener {token}");
        }
        // La hoja no sobrescribe: una segunda escritura se rechaza.
        let err = escribir_preview(&doc, &decl, &dir, 8, &destino).unwrap_err();
        assert_eq!(err.code, DESTINATION_EXISTS);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn ac2_reveladora_a_plano_anterior_se_rechaza_sin_adjuntar() {
        let dir = tmpdir("spoiler");
        let doc = mini();
        let _ = base(&dir);
        // La imagen de S03 (reveladora) asignada a S02, el plano
        // anterior al corte: rechazo localizado, nada adjunto.
        let mut decl = base(&dir);
        decl.asignaciones[1].alcance = AlcanceDeclarado::Plano {
            plano: "S02".to_string(),
        };
        decl.asignaciones.retain(|a| a.referencia != "estilo-s02");
        let destino = dir.join("manifiesto.json");
        let err = adjuntar(&doc, &decl, &dir, 8, &destino).unwrap_err();
        assert_eq!(err.code, SPOILER_ATTACHMENT);
        let texto = err.to_string();
        assert!(texto.contains("reveladora-s03"), "{texto}");
        assert!(texto.contains("S02"), "{texto}");
        assert!(!destino.exists(), "el rechazo no publica manifiesto");

        // Un instante tras el corte también bloquea aunque la
        // clasificación diga no reveladora: manda lo declarado.
        let mut decl2 = base(&dir);
        decl2.referencias[0].instante_frame = Some(9);
        decl2.asignaciones.retain(|a| a.referencia == "estilo-s02");
        let err = adjuntar(&doc, &decl2, &dir, 8, &destino).unwrap_err();
        assert_eq!(err.code, SPOILER_ATTACHMENT);
        assert!(err.to_string().contains("estilo-s02"));
        assert!(!destino.exists());

        // Un corte desalineado se rechaza con la regla de SAI-017.
        let decl3 = base(&dir);
        let err = adjuntar(&doc, &decl3, &dir, 6, &destino).unwrap_err();
        assert_eq!(err.code, CUT_NOT_ALIGNED);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn ac2_sin_clasificar_adjunta_para_revision_y_ac3_sustituir_solo_invalida_lo_que_usa() {
        let dir = tmpdir("sustituir");
        let doc = mini();
        let ensayo_bytes = serde_json::to_vec(&doc).unwrap();
        let ensayo_path = dir.join("ensayo.json");
        fs::write(&ensayo_path, &ensayo_bytes).unwrap();
        let decl = base(&dir);
        let img_v1 = fs::read(dir.join("estilo-s02.jpg")).unwrap();

        let m1_path = dir.join("manifiesto-v1.json");
        let m1 = adjuntar(&doc, &decl, &dir, 8, &m1_path).unwrap();
        let s01 = m1.tomas.iter().find(|t| t.plano == "S01").unwrap();
        assert_eq!(s01.referencias.len(), 1);
        assert_eq!(s01.referencias[0].estado, "para_revision");
        assert_eq!(s01.estado, "requiere_revision");
        let s02_v1 = m1.tomas.iter().find(|t| t.plano == "S02").unwrap();
        assert_eq!(s02_v1.referencias[0].estado, "adjunta");
        assert_eq!(s02_v1.estado, "vigente");
        // Nada serializado lleva una ruta absoluta de la máquina.
        let texto = fs::read_to_string(&m1_path).unwrap();
        assert!(
            !texto.contains(&dir.to_string_lossy().to_string()),
            "{texto}"
        );
        // El manifiesto se relee tal cual se escribió.
        let releido = cargar_manifiesto(&m1_path).unwrap();
        assert_eq!(releido.tomas.len(), 3);
        assert_eq!(releido.corte, 8);
        assert_eq!(releido.plano_revelacion, "S03");

        // Sustitución: la misma referencia con otros bytes. La
        // cámara de S02 no se toca y solo su toma cambia de huella.
        fs::write(dir.join("estilo-s02.jpg"), jpeg(200, 99, 30)).unwrap();
        let m2_path = dir.join("manifiesto-v2.json");
        let m2 = adjuntar(&doc, &decl, &dir, 8, &m2_path).unwrap();
        let s02_v2 = m2.tomas.iter().find(|t| t.plano == "S02").unwrap();
        assert_eq!(s02_v2.huella_camara, s02_v1.huella_camara, "cámara intacta");
        assert_ne!(s02_v2.huella_toma, s02_v1.huella_toma, "la toma sí cambia");
        assert_ne!(
            s02_v2.referencias[0].referencia.hash,
            s02_v1.referencias[0].referencia.hash
        );

        let informe = comparar(&m1, &m2).unwrap();
        assert_eq!(informe.affected_shots, ["S02"]);
        let cortes: Vec<(&str, &str)> = informe
            .affected_cuts
            .iter()
            .map(|u| (u.desde.as_str(), u.hasta.as_str()))
            .collect();
        assert_eq!(cortes, [("S01", "S02"), ("S02", "S03")]);
        assert_eq!(informe.camaras_intactas, ["S01", "S02", "S03"]);
        for plano in ["S01", "S03"] {
            let fila = informe.tomas.iter().find(|t| t.plano == plano).unwrap();
            assert!(fila.reusable, "{plano} conserva su huella");
            assert_eq!(fila.huella_toma_antes, fila.huella_toma_despues);
            assert!(fila.camara_intacta);
        }

        // Los originales siguen disponibles y sin tocar: el ensayo
        // conserva sus bytes y la imagen v1 se puede restaurar y
        // verificar por su huella (la sustitución no la borró: vive
        // en el manifiesto v1 y el fichero se reescribió fuera).
        assert_eq!(fs::read(&ensayo_path).unwrap(), ensayo_bytes);
        assert_ne!(fs::read(dir.join("estilo-s02.jpg")).unwrap(), img_v1);
        let hash_v1 = blake3::hash(&img_v1).to_hex().to_string();
        assert_eq!(s02_v1.referencias[0].referencia.hash, hash_v1);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn errores_localizados_plano_ref_y_destino() {
        let dir = tmpdir("errores");
        let doc = mini();
        let mut decl = base(&dir);
        decl.asignaciones[0].alcance = AlcanceDeclarado::Plano {
            plano: "S99".to_string(),
        };
        let err = adjuntar(&doc, &decl, &dir, 8, &dir.join("m.json")).unwrap_err();
        assert_eq!(err.code, UNKNOWN_SHOT);
        assert!(err.to_string().contains("S99"));

        let mut decl = base(&dir);
        decl.asignaciones[0].referencia = "no-esta".to_string();
        let err = adjuntar(&doc, &decl, &dir, 8, &dir.join("m.json")).unwrap_err();
        assert_eq!(err.code, UNKNOWN_REFERENCE);
        assert!(err.to_string().contains("no-esta"));

        let mut decl = base(&dir);
        decl.referencias[0].imagen = "/tmp/absoluta.jpg".to_string();
        let err = adjuntar(&doc, &decl, &dir, 8, &dir.join("m.json")).unwrap_err();
        assert_eq!(err.code, INVALID_DECLARATION);
        assert!(err.to_string().contains("estilo-s02"));

        let mut decl = base(&dir);
        decl.referencias[0].imagen = "falta.jpg".to_string();
        let err = adjuntar(&doc, &decl, &dir, 8, &dir.join("m.json")).unwrap_err();
        assert_eq!(err.code, MISSING_IMAGE);

        let decl = base(&dir);
        let destino = dir.join("m.json");
        adjuntar(&doc, &decl, &dir, 8, &destino).unwrap();
        let err = adjuntar(&doc, &decl, &dir, 8, &destino).unwrap_err();
        assert_eq!(err.code, DESTINATION_EXISTS);
        let _ = fs::remove_dir_all(&dir);
    }
}
