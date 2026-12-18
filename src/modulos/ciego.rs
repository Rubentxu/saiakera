//! Ensayo de la sorpresa con un espectador que desconoce el desenlace
//! (SAI-017): paquete ciego, captura de respuesta y entrega del resto.
//!
//! Este módulo NO ejerce de espectador: quien lo opera conoce los
//! internos del ensayo. Su entrega es el paquete ciego y el protocolo
//! de captura; la sesión ciega real la ejecuta después una persona sin
//! contexto (humana o sintética) sobre el paquete verificado.
//!
//! Forma del paquete (directorio nuevo, nunca sobrescrito):
//!
//! ```text
//! <destino>/
//!   proyeccion.json       manifiesto neutro, con huellas
//!   proyeccion01.mp4      primera proyección: fotogramas [0, corte)
//!   preguntas.txt         preguntas neutras, sin respuestas esperadas
//!   respuesta.json        respuesta libre, creada tras la primera
//!                         proyección y ANTES de entregar el resto
//!   proyeccion02.mp4      resto desde `corte`; solo aparece con
//!                         `entregar_revelacion`, tras la respuesta
//!   entrega.json          sello de la entrega del resto
//!   comparacion.json      hipótesis antes/después, tras ver el resto
//! ```
//!
//! Reglas que el código hace cumplir:
//!
//! - El corte debe caer en una frontera de plano del reloj de montaje
//!   (`corte_valido`): la primera proyección incluye hasta
//!   `corte - 1` y ningún fotograma `>= corte` entra en su contenido.
//!   En El paso, `corte = 576`: último fotograma incluido, F575, y el
//!   plano que arranca en F576 queda fuera del paquete inicial.
//! - El paquete inicial no contiene el resto: `generar_revelacion`
//!   escribe el MP4 del resto en custodia del operador, fuera del
//!   paquete, y `entregar_revelacion` lo copia dentro solo si ya
//!   existe una respuesta válida guardada antes (reloj inyectable:
//!   `guardada_en <= entregada_en`). Sin respuesta, error y sin copia.
//! - La respuesta es inmutable: una segunda escritura se rechaza, y
//!   guardar una respuesta «antes» después de entregar el resto
//!   también. El instante de cada registro sale del reloj inyectado
//!   por el llamante; este módulo nunca lee el reloj del sistema.
//! - Separación geométrica (AC3): ningún registro de espectador tiene
//!   campos de veredicto ni alimenta `check-film`. La función
//!   `estado_evaluacion_geometrica` declara `sin_evaluar` cuando no se
//!   aporta la revisión geométrica asociada, diga lo que diga la
//!   opinión guardada. Una opinión nunca aprueba un plano.
//!
//! Limpieza (AC1): el manifiesto no lleva identificadores de plano ni
//! de película ni títulos (solo fotogramas, fps, duración y huellas),
//! los nombres son neutros y el MP4 se remuxa sin metadatos de entrada
//! (`-map_metadata -1`, copia de flujo sin recodificar). El único TAG
//! que puede quedar en el contenedor es `encoder=Lavf<versión>` de
//! ffmpeg, que no nombra el ensayo ni ninguna secuencia. Las notas de
//! cámara del documento de ensayo solo existen en el manifiesto de
//! ensayo intermedio, que vive en un directorio temporal de trabajo
//! y se retira: nunca entra en el paquete.
//!
//! Superficie deliberadamente sin CLI en este incremento: este módulo
//! se declara desde `modulos` —no desde `main.rs`, reservado a la ola
//! paralela de SAI-026— y el cableado de comandos queda como paso
//! siguiente tras integrar aquella (criterio SAI-019). La API es la
//! que ese cableado consumirá tal cual.
use super::MontajeError;
use super::ensayo::{self, Ensayo};
use crate::film::FilmError;
use crate::package::DurationSeconds;
use crate::render::Apariencia;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::error::Error;
use std::fmt;
use std::fs;
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::process::Command;

/// Identificador del esquema del manifiesto del paquete ciego.
pub const SCHEMA: &str = "saiakera.ciego.v1";
/// Versión del manifiesto que este código escribe y acepta.
pub const VERSION: u32 = 1;
/// Identificador del esquema de la respuesta del espectador.
pub const RESPONSE_SCHEMA: &str = "saiakera.ciego-respuesta.v1";
/// Identificador del esquema del sello de entrega del resto.
pub const DELIVERY_SCHEMA: &str = "saiakera.ciego-entrega.v1";
/// Identificador del esquema de la comparación antes/después.
pub const COMPARISON_SCHEMA: &str = "saiakera.ciego-comparacion.v1";

/// El destino ya existe y no se toca.
pub const DESTINATION_EXISTS: &str = "destination_exists";
/// Los argumentos no son utilizables.
pub const INVALID_ARGUMENT: &str = "invalid_argument";
/// El directorio no es un paquete ciego (falta o sobra el manifiesto).
pub const INVALID_PACKAGE: &str = "invalid_package";
/// El manifiesto no cumple el contrato o declara otra versión.
pub const INVALID_MANIFEST: &str = "invalid_manifest";
/// El registro de respuesta no cumple su contrato.
pub const INVALID_RESPONSE: &str = "invalid_response";
/// La procedencia declarada no cumple su contrato.
pub const INVALID_PROVENANCE: &str = "invalid_provenance";
/// El corte no coincide con una frontera de plano del montaje.
pub const CUT_NOT_ALIGNED: &str = "cut_not_aligned";
/// Se pide entregar el resto sin respuesta previa guardada.
pub const RESPONSE_REQUIRED: &str = "response_required";
/// Ya hay una respuesta guardada: es inmutable.
pub const RESPONSE_EXISTS: &str = "response_exists";
/// El resto ya se entregó: no cabe respuesta «antes» a posteriori.
pub const REVELATION_ALREADY_DELIVERED: &str = "revelation_already_delivered";
/// Se pide comparar antes de entregar el resto.
pub const REVELATION_NOT_DELIVERED: &str = "revelation_not_delivered";
/// Ya hay una comparación guardada: es inmutable.
pub const COMPARISON_EXISTS: &str = "comparison_exists";
/// El reloj inyectado contradice el orden guardar → entregar.
pub const CLOCK_INCONSISTENT: &str = "clock_inconsistent";
/// La huella de un fichero no coincide con la del manifiesto.
pub const HASH_MISMATCH: &str = "hash_mismatch";
/// Un fichero declarado no está en el paquete.
pub const MISSING_FILE: &str = "missing_file";
/// Aparece un fichero ajeno a las formas del paquete.
pub const UNEXPECTED_FILE: &str = "unexpected_file";
/// Una ruta sale del paquete o tiene forma sospechosa.
pub const PATH_OUTSIDE_PACKAGE: &str = "path_outside_package";
/// No se puede lanzar el codificador o el limpiador de metadatos.
pub const ENCODER_UNAVAILABLE: &str = "encoder_unavailable";
/// El codificador o el limpiador terminaron con error.
pub const ENCODER_FAILED: &str = "encoder_failed";
/// El MP4 publicado no lleva los fotogramas esperados.
pub const FRAME_COUNT_MISMATCH: &str = "frame_count_mismatch";
/// Fallo de entrada/salida al publicar el paquete o un registro.
pub const IO_ERROR: &str = "io_error";

/// Nombre del manifiesto neutro dentro del paquete.
pub const MANIFEST_NAME: &str = "proyeccion.json";
/// Nombre de la primera proyección dentro del paquete.
pub const FIRST_VIDEO_NAME: &str = "proyeccion01.mp4";
/// Nombre del resto dentro del paquete, solo tras la entrega.
pub const REST_VIDEO_NAME: &str = "proyeccion02.mp4";
/// Nombre de las preguntas neutras dentro del paquete.
pub const QUESTIONS_NAME: &str = "preguntas.txt";
/// Nombre del registro de respuesta dentro del paquete.
pub const RESPONSE_NAME: &str = "respuesta.json";
/// Nombre del sello de entrega dentro del paquete.
pub const DELIVERY_NAME: &str = "entrega.json";
/// Nombre de la comparación dentro del paquete.
pub const COMPARISON_NAME: &str = "comparacion.json";

/// Ficheros que pueden existir en un paquete ciego. Cualquier otro
/// nombre al validar es una anomalía detectable, no un detalle.
const KNOWN_NAMES: [&str; 7] = [
    MANIFEST_NAME,
    FIRST_VIDEO_NAME,
    REST_VIDEO_NAME,
    QUESTIONS_NAME,
    RESPONSE_NAME,
    DELIVERY_NAME,
    COMPARISON_NAME,
];

/// Tokens que ningún texto visible del paquete inicial puede contener:
/// nombrarían el ensayo, su guion o el momento que se reserva. La
/// validación los busca en el manifiesto y en las preguntas.
const FORBIDDEN_TOKENS: [&str; 7] = [
    "el-paso", "el_paso", "sorpresa", "revelac", "s09", "guion", "puente",
];

/// Estado de la evaluación geométrica cuando no se aporta revisión:
/// la opinión del espectador nunca lo cambia.
pub const SIN_EVALUAR: &str = "sin_evaluar";
/// Estado cuando el llamante aporta la revisión geométrica asociada.
/// Este módulo no la computa ni la modifica: solo la declara presente.
pub const CON_REVISION: &str = "con_revision";

/// Preguntas neutras para el espectador, tal cual se publican en
/// `preguntas.txt`. Sin opciones dirigidas ni respuestas esperadas y
/// sin nombrar el resto por su contenido: solo «el resto».
pub const PREGUNTAS_TEXTO: &str = "\
Preguntas para responder después de la proyección

Vea la proyección completa sin pausas. Cuando termine, escriba su
respuesta donde se le indique. Más tarde se le mostrará el resto y
podrá anotar si su interpretación cambió.

1. ¿Qué cree que ha estado viendo?
2. ¿Qué espera que ocurra a continuación?
3. ¿En qué instante de la proyección se formó su interpretación
   principal? Si lo recuerda, incluya también el instante en que
   cambió, si es que cambió.
";

/// Error del paquete ciego con código estable para el cliente.
#[derive(Debug, Clone)]
pub struct CiegoError {
    /// Código estable, legible sin interpretar texto humano.
    pub code: &'static str,
    /// Explicación para la persona que lee el error.
    pub message: String,
}
impl CiegoError {
    fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
    fn from_montaje(e: MontajeError) -> Self {
        Self {
            code: e.code,
            message: e.message,
        }
    }
    fn from_film(e: FilmError) -> Self {
        Self {
            code: e.code,
            message: e.message,
        }
    }
}
impl fmt::Display for CiegoError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}
impl Error for CiegoError {}
impl Serialize for CiegoError {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        #[derive(Serialize)]
        struct Body<'a> {
            error: Detail<'a>,
        }
        #[derive(Serialize)]
        struct Detail<'a> {
            code: &'a str,
            message: &'a str,
        }
        Body {
            error: Detail {
                code: self.code,
                message: &self.message,
            },
        }
        .serialize(serializer)
    }
}

/// Un fichero del paquete con su huella. El manifiesto no se lista a
/// sí mismo: se sella después de calcular todas las demás huellas.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SealedFile {
    /// Ruta relativa al paquete.
    pub path: String,
    /// Huella Blake3 del contenido.
    pub blake3: String,
    /// Tamaño en bytes.
    pub bytes: u64,
}

/// Manifiesto neutro del paquete (`proyeccion.json`). No lleva
/// identificador de película, ni de planos, ni títulos: solo lo que
/// la proyección observable confirma (fotogramas, tasa, duración,
/// huellas). Los registros posteriores no se listan aquí; cada uno
/// sella en el siguiente al que referencia.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BlindManifest {
    /// Identificador del esquema del manifiesto.
    pub schema: String,
    /// Versión del formato del manifiesto.
    pub version: u32,
    /// Nombre neutro de esta proyección.
    pub proyeccion: String,
    /// Vídeo de la primera proyección, relativo al paquete.
    pub video: String,
    /// Fotogramas de la primera proyección (`ultimo_fotograma + 1`).
    pub fotogramas: u32,
    /// Último fotograma del montaje incluido en la proyección.
    pub ultimo_fotograma: u32,
    /// Fotogramas por segundo de la codificación.
    pub fps: u16,
    /// Duración exacta a la tasa del montaje, como fracción reducida.
    pub duracion_segundos: DurationSeconds,
    /// Preguntas neutras, relativas al paquete.
    pub preguntas: String,
    /// Huella de cada fichero inicial salvo el manifiesto.
    pub archivos: Vec<SealedFile>,
}

/// Procedencia declarada de un registro de espectador. `kind` distingue
/// a la persona externa del agente sintético; `descripcion` es una
/// etiqueta libre y breve, sin identidad real exigible.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Procedencia {
    /// `humano` (espectador externo) o `sintetico` (agente o sistema).
    pub kind: String,
    /// Etiqueta libre de quién responde, sin identidad real requerida.
    pub descripcion: String,
}

/// Respuesta libre del espectador (`respuesta.json`), guardada antes
/// de entregar el resto. Sin campos de veredicto: este documento
/// nunca aprueba ni suspende plano alguno.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RespuestaEspectador {
    /// Identificador del esquema de la respuesta.
    pub schema: String,
    /// Versión del formato de la respuesta.
    pub version: u32,
    /// Texto libre de la respuesta.
    pub texto: String,
    /// Instante de la proyección que el espectador anota, libre
    /// (p. ej. «minuto 0:12» o un fotograma), si lo anotó.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instante_en_proyeccion: Option<String>,
    /// Instante de guardado, del reloj inyectado por el llamante.
    pub guardada_en: String,
    /// Marcador calculado al guardar: el resto aún no se había
    /// entregado. No es un dato que el espectador declare.
    pub antes_de_revelacion: bool,
    /// Quién responde, según lo declarado al guardar.
    pub procedencia: Procedencia,
}

/// Sello de entrega del resto (`entrega.json`): prueba de que la
/// respuesta precedió a la entrega, con las huellas de ambos.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Entrega {
    /// Identificador del esquema del sello.
    pub schema: String,
    /// Versión del formato del sello.
    pub version: u32,
    /// Instante de entrega, del reloj inyectado por el llamante.
    pub entregada_en: String,
    /// Instante en que se guardó la respuesta previa.
    pub respuesta_guardada_en: String,
    /// Huella Blake3 de `respuesta.json` al entregar.
    pub respuesta_blake3: String,
    /// Vídeo del resto entregado, relativo al paquete.
    pub video: String,
    /// Huella Blake3 del vídeo entregado.
    pub video_blake3: String,
}

/// Referencia sellada a la respuesta previa, para la comparación.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ReferenciaRespuesta {
    /// Fichero de la respuesta, relativo al paquete.
    pub archivo: String,
    /// Instante de guardado de la respuesta referenciada.
    pub guardada_en: String,
    /// Huella Blake3 de la respuesta referenciada.
    pub blake3: String,
}

/// Comparación antes/después (`comparacion.json`), en documento
/// separado del resultado geométrico y sin veredictos.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Comparacion {
    /// Identificador del esquema de la comparación.
    pub schema: String,
    /// Versión del formato de la comparación.
    pub version: u32,
    /// Hipótesis anterior: copia del texto de la respuesta previa.
    pub hipotesis_antes: String,
    /// Hipótesis posterior, escrita tras ver el resto.
    pub hipotesis_despues: String,
    /// Instante del cambio que anota el espectador, si lo anotó.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instante_del_cambio: Option<String>,
    /// Referencia sellada a la respuesta previa.
    pub respuesta: ReferenciaRespuesta,
    /// Instante de guardado de esta comparación, del reloj inyectado.
    pub guardada_en: String,
    /// Quién compara, según lo declarado al guardar.
    pub procedencia: Procedencia,
}

/// Informe de construcción del paquete (`construir`).
#[derive(Clone, Debug, Serialize)]
pub struct ConstruirReport {
    /// Identificador del esquema del informe.
    pub schema: &'static str,
    /// Directorio del paquete creado, tal como lo pidió el operador.
    pub paquete: String,
    /// Manifiesto neutro publicado, relativo al paquete.
    pub manifiesto: &'static str,
    /// Vídeo de la primera proyección, relativo al paquete.
    pub video: &'static str,
    /// Fotogramas incluidos en la primera proyección.
    pub fotogramas: u32,
    /// Último fotograma del montaje incluido.
    pub ultimo_fotograma: u32,
    /// Fotogramas por segundo.
    pub fps: u16,
    /// Ficheros sellados en el manifiesto, el manifiesto no cuenta.
    pub archivos: usize,
}

/// Informe de generación del resto en custodia (`generar_revelacion`).
#[derive(Clone, Debug, Serialize)]
pub struct GenerarRestoReport {
    /// Identificador del esquema del informe.
    pub schema: &'static str,
    /// Vídeo del resto generado, tal como lo pidió el operador.
    pub video: String,
    /// Fotogramas del resto, desde el corte hasta el final.
    pub fotogramas: u32,
    /// Primer fotograma del montaje incluido en el resto.
    pub primer_fotograma: u32,
}

/// Informe de respuesta guardada (`guardar_respuesta`).
#[derive(Clone, Debug, Serialize)]
pub struct GuardarRespuestaReport {
    /// Identificador del esquema del informe.
    pub schema: &'static str,
    /// Registro publicado, relativo al paquete.
    pub respuesta: &'static str,
    /// Instante de guardado, del reloj inyectado.
    pub guardada_en: String,
    /// Huella Blake3 del registro publicado.
    pub blake3: String,
}

/// Informe de entrega del resto (`entregar_revelacion`).
#[derive(Clone, Debug, Serialize)]
pub struct EntregarReport {
    /// Identificador del esquema del informe.
    pub schema: &'static str,
    /// Vídeo del resto entregado, relativo al paquete.
    pub video: &'static str,
    /// Sello de entrega, relativo al paquete.
    pub entrega: &'static str,
    /// Instante de entrega, del reloj inyectado.
    pub entregada_en: String,
    /// Instante de guardado de la respuesta previa.
    pub respuesta_guardada_en: String,
}

/// Informe de comparación guardada (`guardar_comparacion`).
#[derive(Clone, Debug, Serialize)]
pub struct GuardarComparacionReport {
    /// Identificador del esquema del informe.
    pub schema: &'static str,
    /// Comparación publicada, relativa al paquete.
    pub comparacion: &'static str,
    /// Instante de guardado, del reloj inyectado.
    pub guardada_en: String,
    /// Huella Blake3 de la comparación publicada.
    pub blake3: String,
}

/// Un problema al validar un paquete.
#[derive(Clone, Debug, Serialize)]
pub struct ValidationIssue {
    /// Código estable del problema.
    pub code: &'static str,
    /// Explicación legible del problema.
    pub message: String,
}

/// Informe de validación (`validar_paquete`): integridad del paquete
/// tal como está ahora, movido o no. Nunca mezcla veredictos
/// geométricos: este paquete no contiene ninguno.
#[derive(Clone, Debug, Serialize)]
pub struct ValidateReport {
    /// Identificador del esquema del informe.
    pub schema: &'static str,
    /// Directorio validado, tal como lo pidió el operador.
    pub paquete: String,
    /// Fotogramas declarados de la primera proyección.
    pub fotogramas: u32,
    /// Último fotograma del montaje incluido en ella.
    pub ultimo_fotograma: u32,
    /// Si la respuesta previa existe en el paquete.
    pub hay_respuesta: bool,
    /// Si el resto ya se entregó en el paquete.
    pub resto_entregado: bool,
    /// Si estructura, rutas y huellas son íntegras.
    pub valid: bool,
    /// Problemas encontrados; vacío cuando no hay ninguno.
    pub errors: Vec<ValidationIssue>,
}

fn io_err(message: impl Into<String>) -> CiegoError {
    CiegoError::new(IO_ERROR, message)
}

/// Huella Blake3 y tamaño de un fichero ya escrito.
fn hash_file(path: &Path) -> Result<(String, u64), CiegoError> {
    let bytes = fs::read(path).map_err(|e| {
        io_err(format!(
            "No se puede leer {} para sellarlo: {e}",
            path.display()
        ))
    })?;
    Ok((
        blake3::hash(&bytes).to_hex().to_string(),
        bytes.len() as u64,
    ))
}

/// Ruta relativa y contenida: sin absolutos, sin `..`, sin anclas.
fn safe_relative(raw: &str) -> Result<PathBuf, CiegoError> {
    let path = Path::new(raw);
    let contained = !raw.is_empty()
        && !path.is_absolute()
        && path.components().all(|c| matches!(c, Component::Normal(_)));
    if contained {
        Ok(path.to_path_buf())
    } else {
        Err(CiegoError::new(
            PATH_OUTSIDE_PACKAGE,
            format!("La ruta {raw:?} no es una ruta relativa dentro del paquete"),
        ))
    }
}

fn remove_quiet(path: &Path) {
    let _ = fs::remove_file(path);
}

/// Publica un temporal junto a su destino sin sobrescribir: el
/// enlace duro falla si el destino apareció entretanto.
fn publish_new(temp: &Path, dest: &Path, exists_code: &'static str) -> Result<(), CiegoError> {
    match fs::hard_link(temp, dest) {
        Ok(()) => {
            remove_quiet(temp);
            Ok(())
        }
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Err(CiegoError::new(
            exists_code,
            format!("El destino ya existe: {}", dest.display()),
        )),
        Err(e) => Err(io_err(format!(
            "No se puede publicar {}: {e}",
            dest.display()
        ))),
    }
}

/// Escribe un documento JSON en un destino nuevo del directorio dado,
/// sin sobrescribir nunca lo que ya hubiera (temporal + enlace duro).
fn write_new_json(
    dir: &Path,
    name: &str,
    value: &impl Serialize,
    exists_code: &'static str,
) -> Result<(String, u64), CiegoError> {
    let dest = dir.join(name);
    if dest.exists() {
        return Err(CiegoError::new(
            exists_code,
            format!("El destino ya existe: {}", dest.display()),
        ));
    }
    let temp = dir.join(format!(".ciego-tmp-{}-{name}.part", std::process::id()));
    let written = (|| -> Result<(), CiegoError> {
        let mut file = fs::File::create(&temp)
            .map_err(|e| io_err(format!("No se puede crear el temporal de {name}: {e}")))?;
        serde_json::to_writer_pretty(&mut file, value)
            .map_err(|e| io_err(format!("No se puede escribir {name}: {e}")))?;
        file.write_all(b"\n")
            .map_err(|e| io_err(format!("No se puede escribir {name}: {e}")))?;
        file.sync_all()
            .map_err(|e| io_err(format!("No se puede cerrar {name}: {e}")))
    })();
    if let Err(e) = written {
        remove_quiet(&temp);
        return Err(e);
    }
    if let Err(e) = publish_new(&temp, &dest, exists_code) {
        remove_quiet(&temp);
        return Err(e);
    }
    hash_file(&dest)
}

/// Reserva un directorio temporal de trabajo junto al destino, sin
/// pisar nada existente; el llamante lo retira al terminar.
fn reserve_workdir(parent: &Path) -> Result<PathBuf, CiegoError> {
    if !parent.as_os_str().is_empty() {
        fs::create_dir_all(parent).map_err(|e| {
            io_err(format!(
                "No se puede crear el directorio {}: {e}",
                parent.display()
            ))
        })?;
    }
    for i in 0..1000u32 {
        let candidate = parent.join(format!(".ciego-trabajo-{}-{i}", std::process::id()));
        match fs::create_dir(&candidate) {
            Ok(()) => return Ok(candidate),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => {
                return Err(io_err(format!(
                    "No se puede crear el directorio temporal junto a {}: {e}",
                    parent.display()
                )));
            }
        }
    }
    Err(io_err(format!(
        "No queda un nombre temporal libre junto a {}",
        parent.display()
    )))
}

/// Comprueba el corte en el reloj del montaje: `corte` es la frontera
/// entre la primera proyección y el resto, y debe coincidir con el
/// fin de un plano y el inicio del siguiente. Devuelve el último
/// fotograma de la primera proyección (`corte - 1`).
fn comprobar_corte(doc: &Ensayo, corte: u32) -> Result<u32, CiegoError> {
    let film = &doc.pelicula;
    let frames = film.frames();
    if corte == 0 || corte >= frames {
        return Err(CiegoError::new(
            INVALID_ARGUMENT,
            format!(
                "El corte {corte} no parte el montaje de {frames} fotogramas: \
                 la primera proyección y el resto necesitan fotogramas"
            ),
        ));
    }
    let antes = film.locate(corte - 1).map_err(CiegoError::from_film)?;
    let despues = film.locate(corte).map_err(CiegoError::from_film)?;
    if antes.shot.end != corte || despues.shot.start != corte {
        return Err(CiegoError::new(
            CUT_NOT_ALIGNED,
            format!(
                "El corte F{corte} cae dentro de un plano: el plano anterior \
                 sigue hasta F{} y el siguiente arranca en F{}; la primera \
                 proyección debe terminar exactamente en una frontera",
                antes.shot.end, despues.shot.start
            ),
        ));
    }
    Ok(corte - 1)
}

/// Documento de ensayo recortado a los planos `[0, corte)`, para
/// codificar solo la primera proyección reutilizando `ensayo`.
/// Es un documento interno de trabajo: su manifiesto de ensayo vive
/// en el directorio temporal y nunca entra en el paquete. Se retiran
/// las notas de cámara y las reglas/acontecimientos, que describen
/// el montaje completo y no hacen falta para codificar el tramo.
fn subdoc_hasta(doc: &Ensayo, corte: u32) -> Ensayo {
    let mut sub = doc.clone();
    sub.name = "proyeccion-a".to_string();
    sub.pelicula.film = "proyeccion-a".into();
    sub.pelicula.shots.retain(|s| s.end <= corte);
    let ids: BTreeSet<&str> = sub.pelicula.shots.iter().map(|s| s.id.as_str()).collect();
    sub.camaras.retain(|c| ids.contains(c.id.as_str()));
    for plano in &mut sub.camaras {
        plano.nota = None;
    }
    sub.muestras.retain(|m| *m < corte);
    sub.pelicula.rules = None;
    sub.pelicula.events.clear();
    sub
}

/// Documento de ensayo recortado a los planos `[corte, total)`, con
/// el montaje rebased a 0 y el reloj del mundo intacto en cada
/// plano, para codificar solo el resto reutilizando `ensayo`.
fn subdoc_desde(doc: &Ensayo, corte: u32) -> Ensayo {
    let mut sub = doc.clone();
    sub.name = "proyeccion-b".to_string();
    sub.pelicula.film = "proyeccion-b".into();
    sub.pelicula.shots.retain(|s| s.start >= corte);
    for shot in &mut sub.pelicula.shots {
        shot.start -= corte;
        shot.end -= corte;
    }
    let ids: BTreeSet<&str> = sub.pelicula.shots.iter().map(|s| s.id.as_str()).collect();
    sub.camaras.retain(|c| ids.contains(c.id.as_str()));
    for plano in &mut sub.camaras {
        plano.nota = None;
    }
    sub.muestras = sub
        .muestras
        .iter()
        .filter(|m| **m >= corte)
        .map(|m| m - corte)
        .collect();
    sub.pelicula.rules = None;
    sub.pelicula.events.clear();
    sub
}

/// Remuxa un MP4 ya codificado sin metadatos de entrada (copia de
/// flujo, sin recodificar): el destino conserva los fotogramas
/// exactos y ningún título o comentario heredado. El TAG `encoder`
/// que escribe el muxer solo lleva la versión de ffmpeg.
fn limpiar_metadatos(origen: &Path, destino: &Path) -> Result<(), CiegoError> {
    let status = Command::new("ffmpeg")
        .args(["-v", "error", "-y", "-i"])
        .arg(origen)
        .args([
            "-map",
            "0:v:0",
            "-c:v",
            "copy",
            "-an",
            "-map_metadata",
            "-1",
            "-f",
            "mp4",
        ])
        .arg(destino)
        .status()
        .map_err(|e| {
            CiegoError::new(
                ENCODER_UNAVAILABLE,
                format!("No se puede lanzar el limpiador de metadatos ffmpeg: {e}"),
            )
        })?;
    if !status.success() {
        return Err(CiegoError::new(
            ENCODER_FAILED,
            format!(
                "El limpiador de metadatos terminó con {status} sobre {}",
                origen.display()
            ),
        ));
    }
    Ok(())
}

/// Cuenta los fotogramas del MP4 con ffprobe si está disponible
/// (`None` si no: la atribución previa al códec ya fijó el recuento
/// y el llamante la comprueba siempre).
fn contar_fotogramas(path: &Path) -> Option<u32> {
    let output = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-count_frames",
            "-select_streams",
            "v:0",
            "-show_entries",
            "stream=nb_read_frames",
            "-of",
            "csv=p=0",
        ])
        .arg(path)
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let texto = String::from_utf8_lossy(&output.stdout);
    texto.trim().parse::<u32>().ok()
}

/// Codifica un documento recortado reutilizando `ensayo::generar`
/// hacia el directorio de trabajo, limpia los metadatos del
/// resultado y comprueba el recuento de fotogramas de tres maneras:
/// el informe de ensayo, ffprobe si está, y el recuento esperado.
/// Devuelve la ruta del MP4 limpio dentro del directorio de trabajo;
/// el manifiesto de ensayo intermedio queda allí y se retira fuera.
fn codificar_tramo(
    subdoc: &Ensayo,
    trabajo: &Path,
    nombre: &str,
    esperados: u32,
    apariencia: &Apariencia,
) -> Result<PathBuf, CiegoError> {
    let origen = trabajo.join(format!("{nombre}.origen.mp4"));
    let limpio = trabajo.join(format!("{nombre}.mp4"));
    let report = ensayo::generar(
        subdoc,
        origen
            .to_str()
            .ok_or_else(|| io_err("La ruta temporal de codificación no es UTF-8"))?,
        apariencia,
    )
    .map_err(CiegoError::from_montaje)?;
    if report.frames != esperados {
        return Err(CiegoError::new(
            FRAME_COUNT_MISMATCH,
            format!(
                "El ensayo recortado codificó {} fotogramas y se esperaban {esperados}",
                report.frames
            ),
        ));
    }
    limpiar_metadatos(&origen, &limpio)?;
    if let Some(n) = contar_fotogramas(&limpio)
        && n != esperados
    {
        return Err(CiegoError::new(
            FRAME_COUNT_MISMATCH,
            format!("El MP4 limpio lleva {n} fotogramas decodificados y se esperaban {esperados}"),
        ));
    }
    remove_quiet(&origen);
    remove_quiet(Path::new(&report.manifest));
    Ok(limpio)
}

/// Construye el paquete ciego en `destino` (directorio nuevo, nunca
/// sobrescrito): primera proyección con los fotogramas `[0, corte)`
/// del montaje, preguntas neutras y manifiesto neutro con huellas.
/// El resto no se genera aquí: queda en custodia del operador con
/// [`generar_revelacion`] y solo entra con [`entregar_revelacion`]
/// tras la respuesta. Ante cualquier fallo no queda paquete parcial.
pub fn construir(
    doc: &Ensayo,
    destino: &Path,
    corte: u32,
    apariencia: &Apariencia,
) -> Result<ConstruirReport, CiegoError> {
    doc.validar().map_err(CiegoError::from_montaje)?;
    if destino.exists() {
        return Err(CiegoError::new(
            DESTINATION_EXISTS,
            format!("El destino ya existe: {}", destino.display()),
        ));
    }
    let ultimo = comprobar_corte(doc, corte)?;
    let parent = destino.parent().unwrap_or_else(|| Path::new(""));
    let trabajo = reserve_workdir(parent)?;
    let resultado = (|| -> Result<ConstruirReport, CiegoError> {
        let subdoc = subdoc_hasta(doc, corte);
        let limpio = codificar_tramo(&subdoc, &trabajo, "primera", corte, apariencia)?;
        fs::create_dir(destino).map_err(|e| {
            io_err(format!(
                "No se puede crear el paquete en {}: {e}",
                destino.display()
            ))
        })?;
        let dentro = (|| -> Result<ConstruirReport, CiegoError> {
            fs::copy(&limpio, destino.join(FIRST_VIDEO_NAME)).map_err(|e| {
                io_err(format!(
                    "No se puede copiar la primera proyección al paquete: {e}"
                ))
            })?;
            fs::write(destino.join(QUESTIONS_NAME), PREGUNTAS_TEXTO)
                .map_err(|e| io_err(format!("No se puede escribir {QUESTIONS_NAME}: {e}")))?;
            let mut archivos = Vec::new();
            for name in [FIRST_VIDEO_NAME, QUESTIONS_NAME] {
                let (blake3, bytes) = hash_file(&destino.join(name))?;
                archivos.push(SealedFile {
                    path: name.to_string(),
                    blake3,
                    bytes,
                });
            }
            let manifest = BlindManifest {
                schema: SCHEMA.to_string(),
                version: VERSION,
                proyeccion: "proyeccion01".to_string(),
                video: FIRST_VIDEO_NAME.to_string(),
                fotogramas: corte,
                ultimo_fotograma: ultimo,
                fps: doc.pelicula.fps,
                duracion_segundos: DurationSeconds::from(
                    doc.pelicula.time_at_frame(u64::from(corte)),
                ),
                preguntas: QUESTIONS_NAME.to_string(),
                archivos,
            };
            let total = manifest.archivos.len();
            write_new_json(destino, MANIFEST_NAME, &manifest, DESTINATION_EXISTS)?;
            Ok(ConstruirReport {
                schema: SCHEMA,
                paquete: destino.display().to_string(),
                manifiesto: MANIFEST_NAME,
                video: FIRST_VIDEO_NAME,
                fotogramas: corte,
                ultimo_fotograma: ultimo,
                fps: doc.pelicula.fps,
                archivos: total,
            })
        })();
        if dentro.is_err() {
            let _ = fs::remove_dir_all(destino);
        }
        dentro
    })();
    let _ = fs::remove_dir_all(&trabajo);
    resultado
}

/// Genera el resto del montaje desde `corte` en `destino_video`
/// (fichero nuevo, fuera del paquete, en custodia del operador),
/// con los metadatos limpiados igual que la primera proyección.
/// No entrega nada al espectador: eso es [`entregar_revelacion`].
pub fn generar_revelacion(
    doc: &Ensayo,
    destino_video: &Path,
    corte: u32,
    apariencia: &Apariencia,
) -> Result<GenerarRestoReport, CiegoError> {
    doc.validar().map_err(CiegoError::from_montaje)?;
    if destino_video.exists() {
        return Err(CiegoError::new(
            DESTINATION_EXISTS,
            format!("El destino ya existe: {}", destino_video.display()),
        ));
    }
    comprobar_corte(doc, corte)?;
    let total = doc.pelicula.frames();
    let esperados = total - corte;
    let parent = destino_video.parent().unwrap_or_else(|| Path::new(""));
    if !parent.as_os_str().is_empty() {
        fs::create_dir_all(parent).map_err(|e| {
            io_err(format!(
                "No se puede crear el directorio {}: {e}",
                parent.display()
            ))
        })?;
    }
    let trabajo = reserve_workdir(parent)?;
    let resultado = (|| -> Result<GenerarRestoReport, CiegoError> {
        let subdoc = subdoc_desde(doc, corte);
        let limpio = codificar_tramo(&subdoc, &trabajo, "resto", esperados, apariencia)?;
        // Sin parciales ni sobrescritura en carrera (SAI-040): la
        // copia va a un temporal junto al destino y se publica por
        // enlace (`crate::publicar`); un destino que aparezca
        // entretanto se respeta en vez de truncarse con `fs::copy`.
        crate::publicar::publicar_copia(&limpio, destino_video).map_err(|e| {
            io_err(format!(
                "No se puede copiar el resto a {}: {e}",
                destino_video.display()
            ))
        })?;
        Ok(GenerarRestoReport {
            schema: SCHEMA,
            video: destino_video.display().to_string(),
            fotogramas: esperados,
            primer_fotograma: corte,
        })
    })();
    let _ = fs::remove_dir_all(&trabajo);
    resultado
}

/// Lee el manifiesto neutro de un paquete, con su contrato estricto.
fn leer_manifiesto(paquete: &Path) -> Result<BlindManifest, CiegoError> {
    let ruta = paquete.join(MANIFEST_NAME);
    let dir = paquete.display();
    let raw = fs::read(&ruta).map_err(|e| {
        CiegoError::new(
            INVALID_PACKAGE,
            format!(
                "No se puede leer el manifiesto {}: {e}; \
                 ¿es {dir} un paquete ciego?",
                ruta.display()
            ),
        )
    })?;
    let manifest: BlindManifest = serde_json::from_slice(&raw).map_err(|e| {
        CiegoError::new(
            INVALID_MANIFEST,
            format!("El manifiesto no cumple el contrato: {e}"),
        )
    })?;
    if manifest.schema != SCHEMA || manifest.version != VERSION {
        return Err(CiegoError::new(
            INVALID_MANIFEST,
            format!(
                "El manifiesto declara {}/{} y se esperaba {SCHEMA}/{VERSION}",
                manifest.schema, manifest.version
            ),
        ));
    }
    Ok(manifest)
}

/// Valida la procedencia declarada: clase conocida y etiqueta no vacía.
fn validar_procedencia(p: &Procedencia) -> Result<(), CiegoError> {
    if !matches!(p.kind.as_str(), "humano" | "sintetico") {
        return Err(CiegoError::new(
            INVALID_PROVENANCE,
            format!(
                "La procedencia declara kind={:?} y se esperaba humano o sintetico",
                p.kind
            ),
        ));
    }
    if p.descripcion.trim().is_empty() {
        return Err(CiegoError::new(
            INVALID_PROVENANCE,
            "La procedencia necesita una descripcion no vacia",
        ));
    }
    Ok(())
}

/// Lee la respuesta guardada en un paquete, con su contrato estricto.
pub fn leer_respuesta(paquete: &Path) -> Result<RespuestaEspectador, CiegoError> {
    let ruta = paquete.join(RESPONSE_NAME);
    let raw = fs::read(&ruta).map_err(|e| {
        CiegoError::new(
            INVALID_RESPONSE,
            format!("No se puede leer la respuesta {}: {e}", ruta.display()),
        )
    })?;
    let respuesta: RespuestaEspectador = serde_json::from_slice(&raw).map_err(|e| {
        CiegoError::new(
            INVALID_RESPONSE,
            format!("La respuesta no cumple el contrato: {e}"),
        )
    })?;
    if respuesta.schema != RESPONSE_SCHEMA || respuesta.version != VERSION {
        return Err(CiegoError::new(
            INVALID_RESPONSE,
            format!(
                "La respuesta declara {}/{} y se esperaba {RESPONSE_SCHEMA}/{VERSION}",
                respuesta.schema, respuesta.version
            ),
        ));
    }
    validar_procedencia(&respuesta.procedencia)?;
    Ok(respuesta)
}

/// Guarda la respuesta libre del espectador ANTES de entregar el
/// resto. El instante sale de `reloj` (inyectable; en tests, fijo).
/// Es inmutable: si ya hay respuesta se rechaza la segunda, y si el
/// resto ya se entregó se rechaza también, porque ya no sería una
/// respuesta previa.
pub fn guardar_respuesta(
    paquete: &Path,
    texto: &str,
    instante_en_proyeccion: Option<&str>,
    procedencia: &Procedencia,
    reloj: &dyn Fn() -> String,
) -> Result<GuardarRespuestaReport, CiegoError> {
    leer_manifiesto(paquete)?;
    if paquete.join(DELIVERY_NAME).exists() || paquete.join(REST_VIDEO_NAME).exists() {
        return Err(CiegoError::new(
            REVELATION_ALREADY_DELIVERED,
            "El resto ya se entregó en este paquete: una respuesta guardada \
             ahora ya no es previa y no se acepta como tal",
        ));
    }
    if texto.trim().is_empty() {
        return Err(CiegoError::new(
            INVALID_ARGUMENT,
            "La respuesta libre no puede estar vacía",
        ));
    }
    validar_procedencia(procedencia)?;
    let guardada_en = reloj();
    if guardada_en.trim().is_empty() {
        return Err(CiegoError::new(
            INVALID_ARGUMENT,
            "El reloj inyectado devolvió un instante vacío",
        ));
    }
    let respuesta = RespuestaEspectador {
        schema: RESPONSE_SCHEMA.to_string(),
        version: VERSION,
        texto: texto.to_string(),
        instante_en_proyeccion: instante_en_proyeccion.map(str::to_string),
        guardada_en: guardada_en.clone(),
        antes_de_revelacion: true,
        procedencia: procedencia.clone(),
    };
    let (blake3, _) = write_new_json(paquete, RESPONSE_NAME, &respuesta, RESPONSE_EXISTS)?;
    Ok(GuardarRespuestaReport {
        schema: RESPONSE_SCHEMA,
        respuesta: RESPONSE_NAME,
        guardada_en,
        blake3,
    })
}

/// Entrega el resto al paquete: copia el vídeo en custodia como
/// `proyeccion02.mp4` y sella la entrega. Exige una respuesta previa
/// válida y un instante de entrega no anterior a su guardado, ambos
/// del reloj inyectado. Sin respuesta no se copia nada.
pub fn entregar_revelacion(
    paquete: &Path,
    origen: &Path,
    reloj: &dyn Fn() -> String,
) -> Result<EntregarReport, CiegoError> {
    leer_manifiesto(paquete)?;
    if paquete.join(DELIVERY_NAME).exists() || paquete.join(REST_VIDEO_NAME).exists() {
        return Err(CiegoError::new(
            REVELATION_ALREADY_DELIVERED,
            "El resto ya se entregó en este paquete",
        ));
    }
    if !paquete.join(RESPONSE_NAME).exists() {
        return Err(CiegoError::new(
            RESPONSE_REQUIRED,
            "No hay respuesta guardada: el resto no se entrega antes \
             de guardar la respuesta libre del espectador",
        ));
    }
    let respuesta = leer_respuesta(paquete)?;
    if !respuesta.antes_de_revelacion {
        return Err(CiegoError::new(
            INVALID_RESPONSE,
            "La respuesta guardada no está marcada como previa a la entrega",
        ));
    }
    if !origen.exists() {
        return Err(CiegoError::new(
            INVALID_ARGUMENT,
            format!(
                "El vídeo del resto en custodia no existe: {}",
                origen.display()
            ),
        ));
    }
    let entregada_en = reloj();
    if entregada_en.trim().is_empty() {
        return Err(CiegoError::new(
            INVALID_ARGUMENT,
            "El reloj inyectado devolvió un instante vacío",
        ));
    }
    if respuesta.guardada_en > entregada_en {
        return Err(CiegoError::new(
            CLOCK_INCONSISTENT,
            format!(
                "La respuesta se guardó en {} y la entrega sería en {entregada_en}: \
                 el orden guardar → entregar no se cumple con este reloj",
                respuesta.guardada_en
            ),
        ));
    }
    let (respuesta_blake3, _) = hash_file(&paquete.join(RESPONSE_NAME))?;
    let temp = paquete.join(format!(
        ".ciego-tmp-{}-{REST_VIDEO_NAME}.part",
        std::process::id()
    ));
    let copiado = fs::copy(origen, &temp).map_err(|e| {
        io_err(format!(
            "No se puede copiar el resto {} al paquete: {e}",
            origen.display()
        ))
    });
    if let Err(e) = copiado {
        remove_quiet(&temp);
        return Err(e);
    }
    if let Err(e) = publish_new(
        &temp,
        &paquete.join(REST_VIDEO_NAME),
        REVELATION_ALREADY_DELIVERED,
    ) {
        remove_quiet(&temp);
        return Err(e);
    }
    let (video_blake3, _) = hash_file(&paquete.join(REST_VIDEO_NAME))?;
    let entrega = Entrega {
        schema: DELIVERY_SCHEMA.to_string(),
        version: VERSION,
        entregada_en: entregada_en.clone(),
        respuesta_guardada_en: respuesta.guardada_en.clone(),
        respuesta_blake3,
        video: REST_VIDEO_NAME.to_string(),
        video_blake3,
    };
    write_new_json(
        paquete,
        DELIVERY_NAME,
        &entrega,
        REVELATION_ALREADY_DELIVERED,
    )?;
    Ok(EntregarReport {
        schema: DELIVERY_SCHEMA,
        video: REST_VIDEO_NAME,
        entrega: DELIVERY_NAME,
        entregada_en,
        respuesta_guardada_en: respuesta.guardada_en,
    })
}

/// Guarda la comparación antes/después en documento separado, tras
/// entregar el resto. La hipótesis anterior se copia de la respuesta
/// previa y esta queda referenciada con su huella; sin campos de
/// veredicto geométrico. Es inmutable, como la respuesta.
pub fn guardar_comparacion(
    paquete: &Path,
    texto_despues: &str,
    instante_del_cambio: Option<&str>,
    procedencia: &Procedencia,
    reloj: &dyn Fn() -> String,
) -> Result<GuardarComparacionReport, CiegoError> {
    leer_manifiesto(paquete)?;
    if !paquete.join(DELIVERY_NAME).exists() {
        return Err(CiegoError::new(
            REVELATION_NOT_DELIVERED,
            "El resto aún no se entregó en este paquete: la comparación \
             antes/después solo se guarda tras verlo",
        ));
    }
    if texto_despues.trim().is_empty() {
        return Err(CiegoError::new(
            INVALID_ARGUMENT,
            "La hipótesis posterior no puede estar vacía",
        ));
    }
    validar_procedencia(procedencia)?;
    let respuesta = leer_respuesta(paquete)?;
    let (blake3_respuesta, _) = hash_file(&paquete.join(RESPONSE_NAME))?;
    let guardada_en = reloj();
    if guardada_en.trim().is_empty() {
        return Err(CiegoError::new(
            INVALID_ARGUMENT,
            "El reloj inyectado devolvió un instante vacío",
        ));
    }
    let comparacion = Comparacion {
        schema: COMPARISON_SCHEMA.to_string(),
        version: VERSION,
        hipotesis_antes: respuesta.texto.clone(),
        hipotesis_despues: texto_despues.to_string(),
        instante_del_cambio: instante_del_cambio.map(str::to_string),
        respuesta: ReferenciaRespuesta {
            archivo: RESPONSE_NAME.to_string(),
            guardada_en: respuesta.guardada_en.clone(),
            blake3: blake3_respuesta,
        },
        guardada_en: guardada_en.clone(),
        procedencia: procedencia.clone(),
    };
    let (blake3, _) = write_new_json(paquete, COMPARISON_NAME, &comparacion, COMPARISON_EXISTS)?;
    Ok(GuardarComparacionReport {
        schema: COMPARISON_SCHEMA,
        comparacion: COMPARISON_NAME,
        guardada_en,
        blake3,
    })
}

/// Estado de la evaluación geométrica asociada a un registro de
/// espectador. Sin revisión aportada es siempre `sin evaluar`, sea
/// cual sea la opinión guardada: este módulo no computa geometría
/// ni deja que un texto la sustituya. Con revisión presente lo
/// declara, sin tocarla.
pub fn estado_evaluacion_geometrica(revision: Option<&serde_json::Value>) -> &'static str {
    match revision {
        None => SIN_EVALUAR,
        Some(_) => CON_REVISION,
    }
}

fn issue(code: &'static str, message: impl Into<String>) -> ValidationIssue {
    ValidationIssue {
        code,
        message: message.into(),
    }
}

/// Busca tokens prohibidos en un texto visible del paquete.
fn contiene_token_prohibido(texto: &str) -> Option<&'static str> {
    let bajo = texto.to_lowercase();
    FORBIDDEN_TOKENS
        .iter()
        .find(|t| bajo.contains(**t))
        .copied()
}

/// Valida un paquete ciego tal como está ahora (movido o no): el
/// manifiesto neutro y su contrato, cada huella sellada, que no haya
/// ficheros ajenos ni tokens reveladores en los textos visibles, y
/// que el orden respuesta → entrega → comparación se sostenga en los
/// sellos presentes. No comprueba geometría: aquí no vive ninguna.
pub fn validar_paquete(paquete: &Path) -> Result<ValidateReport, CiegoError> {
    let manifest = leer_manifiesto(paquete)?;
    let mut errors: Vec<ValidationIssue> = Vec::new();
    if manifest.fotogramas.checked_sub(1) != Some(manifest.ultimo_fotograma) {
        errors.push(issue(
            INVALID_MANIFEST,
            format!(
                "El manifiesto declara {} fotogramas hasta el F{}",
                manifest.fotogramas, manifest.ultimo_fotograma
            ),
        ));
    }
    if manifest.video != FIRST_VIDEO_NAME {
        errors.push(issue(
            INVALID_MANIFEST,
            format!(
                "El manifiesto nombra el vídeo como {:?} y no con el nombre neutro esperado",
                manifest.video
            ),
        ));
    }
    for sealed in &manifest.archivos {
        let rel = match safe_relative(&sealed.path) {
            Ok(r) => r,
            Err(e) => {
                errors.push(issue(e.code, e.message));
                continue;
            }
        };
        let ruta = paquete.join(&rel);
        if !ruta.exists() {
            errors.push(issue(
                MISSING_FILE,
                format!("Falta el fichero declarado {}", sealed.path),
            ));
            continue;
        }
        match hash_file(&ruta) {
            Ok((blake3, bytes)) => {
                if blake3 != sealed.blake3 || bytes != sealed.bytes {
                    errors.push(issue(
                        HASH_MISMATCH,
                        format!("La huella de {} no coincide con el manifiesto", sealed.path),
                    ));
                }
            }
            Err(e) => errors.push(issue(e.code, e.message)),
        }
    }
    let entries = fs::read_dir(paquete).map_err(|e| {
        io_err(format!(
            "No se puede listar el paquete {}: {e}",
            paquete.display()
        ))
    })?;
    for entry in entries {
        let entry = entry.map_err(|e| {
            io_err(format!(
                "No se puede leer una entrada del paquete {}: {e}",
                paquete.display()
            ))
        })?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if !KNOWN_NAMES.contains(&name.as_str()) {
            errors.push(issue(
                UNEXPECTED_FILE,
                format!("Fichero ajeno a las formas del paquete: {name}"),
            ));
        }
        if let Some(token) = contiene_token_prohibido(&name) {
            errors.push(issue(
                INVALID_PACKAGE,
                format!("El nombre {name} contiene el token {token:?}"),
            ));
        }
    }
    for name in [MANIFEST_NAME, QUESTIONS_NAME] {
        let ruta = paquete.join(name);
        if let Ok(texto) = fs::read_to_string(&ruta)
            && let Some(token) = contiene_token_prohibido(&texto)
        {
            errors.push(issue(
                INVALID_PACKAGE,
                format!("{name} contiene el token {token:?}"),
            ));
        }
    }
    let hay_respuesta = paquete.join(RESPONSE_NAME).exists();
    let resto_entregado =
        paquete.join(REST_VIDEO_NAME).exists() || paquete.join(DELIVERY_NAME).exists();
    if paquete.join(REST_VIDEO_NAME).exists() && !paquete.join(DELIVERY_NAME).exists() {
        errors.push(issue(
            INVALID_PACKAGE,
            "El resto está en el paquete sin sello de entrega",
        ));
    }
    if resto_entregado {
        if !hay_respuesta {
            errors.push(issue(
                RESPONSE_REQUIRED,
                "El resto se entregó sin respuesta previa en el paquete",
            ));
        } else {
            match (
                leer_respuesta(paquete),
                fs::read(paquete.join(DELIVERY_NAME)),
            ) {
                (Ok(respuesta), Ok(raw)) => match serde_json::from_slice::<Entrega>(&raw) {
                    Ok(entrega)
                        if entrega.respuesta_guardada_en == respuesta.guardada_en
                            && respuesta.guardada_en <= entrega.entregada_en => {}
                    Ok(_) => errors.push(issue(
                        CLOCK_INCONSISTENT,
                        "Los sellos de respuesta y entrega no cuadran en orden ni en instante",
                    )),
                    Err(e) => errors.push(issue(
                        INVALID_RESPONSE,
                        format!("El sello de entrega no cumple su contrato: {e}"),
                    )),
                },
                (Err(e), _) => errors.push(issue(e.code, e.message)),
                (_, Err(e)) => errors.push(issue(
                    IO_ERROR,
                    format!("No se puede leer el sello de entrega: {e}"),
                )),
            }
        }
    }
    if paquete.join(COMPARISON_NAME).exists() && !resto_entregado {
        errors.push(issue(
            REVELATION_NOT_DELIVERED,
            "Hay comparación sin entrega previa del resto",
        ));
    }
    Ok(ValidateReport {
        schema: SCHEMA,
        paquete: paquete.display().to_string(),
        fotogramas: manifest.fotogramas,
        ultimo_fotograma: manifest.ultimo_fotograma,
        hay_respuesta,
        resto_entregado,
        valid: errors.is_empty(),
        errors,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::film::Film;
    use std::process::Stdio;
    use std::sync::atomic::{AtomicU32, Ordering};

    static SEQ: AtomicU32 = AtomicU32::new(0);

    /// Directorio temporal dentro del propio worktree (`target/`):
    /// /tmp va justo y los paquetes de prueba no deben poblarlo.
    fn tmpdir(name: &str) -> PathBuf {
        let n = SEQ.fetch_add(1, Ordering::SeqCst);
        let base = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target");
        let dir = base.join(format!("sai017-ciego-{name}-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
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

    /// Ensayo mínimo: dos planos de 4 fotogramas; el corte natural
    /// separa A de B en F4.
    fn mini() -> Ensayo {
        serde_json::from_value(serde_json::json!({
            "version": 1,
            "name": "mini",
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
                        { "fotograma": 7, "posicion": [3.5, 0, 0] }
                      ] } }
                ]
            },
            "pelicula": {
                "version": 1, "film": "mini", "fps": 24, "subject": "probe",
                "continuity": { "preserve_direction": true, "min_displacement_px": 0.5 },
                "shots": [
                    { "id": "A", "start": 0, "end": 4, "world_origin": 0, "camera_end_cm": 0 },
                    { "id": "B", "start": 4, "end": 8, "world_origin": 4, "camera_end_cm": 0 }
                ]
            },
            "camaras": [
                { "id": "A", "camera": { "eye": [0, 1, 8], "target": [0, 0, 0], "fov_deg": 38 } },
                { "id": "B", "camera": { "eye": [0, 1, 8], "target": [0, 0, 0], "fov_deg": 38 } }
            ],
            "muestras": [3, 4]
        }))
        .unwrap()
    }

    fn nombres(dir: &Path) -> Vec<String> {
        let mut v: Vec<String> = fs::read_dir(dir)
            .unwrap()
            .filter_map(|e| e.ok().map(|e| e.file_name().to_string_lossy().into_owned()))
            .collect();
        v.sort();
        v
    }

    fn sintetico() -> Procedencia {
        Procedencia {
            kind: "sintetico".to_string(),
            descripcion: "demostración sintética".to_string(),
        }
    }

    /// Ningún documento de espectador lleva campos de veredicto.
    fn sin_campos_de_veredicto(texto_json: &str) {
        for token in [
            "\"passed\"",
            "\"approved\"",
            "\"verdict\"",
            "\"selectable\"",
        ] {
            assert!(
                !texto_json.contains(token),
                "el registro no debe contener {token}: {texto_json}"
            );
        }
    }

    #[test]
    fn el_paquete_termina_en_la_frontera_y_es_neutro() {
        if !ffmpeg_present() {
            eprintln!("ffmpeg ausente: codificación omitida");
            return;
        }
        let dir = tmpdir("frontera");
        let paquete = dir.join("paquete");
        let report = construir(&mini(), &paquete, 4, &Apariencia::sin_efectos()).unwrap();
        assert_eq!(report.fotogramas, 4);
        assert_eq!(report.ultimo_fotograma, 3);
        // Sin resto, sin guion, sin manifiesto de ensayo: solo las
        // tres piezas neutras de la primera proyección.
        assert_eq!(
            nombres(&paquete),
            ["preguntas.txt", "proyeccion.json", "proyeccion01.mp4"]
        );
        let manifest_texto = fs::read_to_string(paquete.join(MANIFEST_NAME)).unwrap();
        let preguntas = fs::read_to_string(paquete.join(QUESTIONS_NAME)).unwrap();
        assert_eq!(contiene_token_prohibido(&manifest_texto), None);
        assert_eq!(contiene_token_prohibido(&preguntas), None);
        let manifest: serde_json::Value = serde_json::from_str(&manifest_texto).unwrap();
        assert_eq!(manifest["fotogramas"], 4);
        assert_eq!(manifest["ultimo_fotograma"], 3);
        assert!(manifest.get("shots").is_none(), "{manifest_texto}");
        assert!(manifest.get("film").is_none(), "{manifest_texto}");
        if let Some(n) = contar_fotogramas(&paquete.join(FIRST_VIDEO_NAME)) {
            assert_eq!(n, 4, "ffprobe debe contar solo hasta la frontera");
        }
        let validacion = validar_paquete(&paquete).unwrap();
        assert!(validacion.valid, "{:?}", validacion.errors);
        assert!(!validacion.hay_respuesta && !validacion.resto_entregado);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn corte_desalineado_y_destino_ocupado_no_crean_nada() {
        if !ffmpeg_present() {
            eprintln!("ffmpeg ausente: codificación omitida");
            return;
        }
        let dir = tmpdir("corte");
        let paquete = dir.join("paquete");
        let err = construir(&mini(), &paquete, 3, &Apariencia::sin_efectos()).unwrap_err();
        assert_eq!(err.code, CUT_NOT_ALIGNED, "{err}");
        assert!(!paquete.exists(), "un corte malo no deja paquete parcial");
        construir(&mini(), &paquete, 4, &Apariencia::sin_efectos()).unwrap();
        let (huella, _) = hash_file(&paquete.join(FIRST_VIDEO_NAME)).unwrap();
        let err = construir(&mini(), &paquete, 4, &Apariencia::sin_efectos()).unwrap_err();
        assert_eq!(err.code, DESTINATION_EXISTS, "{err}");
        let (despues, _) = hash_file(&paquete.join(FIRST_VIDEO_NAME)).unwrap();
        assert_eq!(huella, despues, "el destino ocupado queda intacto");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn flujo_guardar_antes_de_entregar_y_comparar() {
        if !ffmpeg_present() {
            eprintln!("ffmpeg ausente: codificación omitida");
            return;
        }
        let dir = tmpdir("flujo");
        let paquete = dir.join("paquete");
        let custodia = dir.join("custodia").join("resto.mp4");
        construir(&mini(), &paquete, 4, &Apariencia::sin_efectos()).unwrap();
        let t1 = || "2026-12-18T10:00:00Z".to_string();
        let t_temprano = || "2026-12-18T09:00:00Z".to_string();
        let t2 = || "2026-12-18T10:05:00Z".to_string();
        let t3 = || "2026-12-18T10:10:00Z".to_string();

        // Sin respuesta no hay entrega, y nada se copia al paquete.
        let err = entregar_revelacion(&paquete, &custodia, &t2).unwrap_err();
        assert_eq!(err.code, RESPONSE_REQUIRED, "{err}");
        assert!(!paquete.join(REST_VIDEO_NAME).exists());

        // Ni texto vacío ni procedencia desconocida cuelan un registro.
        let err = guardar_respuesta(&paquete, "  ", None, &sintetico(), &t1).unwrap_err();
        assert_eq!(err.code, INVALID_ARGUMENT, "{err}");
        let mala = Procedencia {
            kind: "robot".to_string(),
            descripcion: "x".to_string(),
        };
        let err = guardar_respuesta(&paquete, "algo", None, &mala, &t1).unwrap_err();
        assert_eq!(err.code, INVALID_PROVENANCE, "{err}");
        assert!(!paquete.join(RESPONSE_NAME).exists());

        // Respuesta favorable, guardada con el reloj inyectado.
        let favorable = "Se ve perfecto y nada me hace dudar de lo que creo ver.";
        let report =
            guardar_respuesta(&paquete, favorable, Some("minuto 0:02"), &sintetico(), &t1).unwrap();
        assert_eq!(report.guardada_en, "2026-12-18T10:00:00Z");
        let leida = leer_respuesta(&paquete).unwrap();
        assert!(leida.antes_de_revelacion);
        assert_eq!(leida.procedencia.kind, "sintetico");
        let texto_json = fs::read_to_string(paquete.join(RESPONSE_NAME)).unwrap();
        sin_campos_de_veredicto(&texto_json);
        // Una opinión favorable sin revisión sigue sin evaluar.
        assert_eq!(estado_evaluacion_geometrica(None), SIN_EVALUAR);
        assert_eq!(
            estado_evaluacion_geometrica(Some(&serde_json::json!({"passed": true}))),
            CON_REVISION
        );

        // Inmutable: la segunda respuesta no sobrescribe la primera.
        let err = guardar_respuesta(&paquete, "otra cosa", None, &sintetico(), &t2).unwrap_err();
        assert_eq!(err.code, RESPONSE_EXISTS, "{err}");
        assert_eq!(leer_respuesta(&paquete).unwrap().texto, favorable);

        // Comparar antes de entregar el resto se rechaza.
        let err = guardar_comparacion(&paquete, "después", None, &sintetico(), &t2).unwrap_err();
        assert_eq!(err.code, REVELATION_NOT_DELIVERED, "{err}");

        // El resto se genera fuera del paquete, en custodia.
        let resto = generar_revelacion(&mini(), &custodia, 4, &Apariencia::sin_efectos()).unwrap();
        assert_eq!(resto.fotogramas, 4);
        assert_eq!(resto.primer_fotograma, 4);
        assert!(!paquete.join(REST_VIDEO_NAME).exists());

        // Entregar con un reloj anterior al guardado no se acepta.
        let err = entregar_revelacion(&paquete, &custodia, &t_temprano).unwrap_err();
        assert_eq!(err.code, CLOCK_INCONSISTENT, "{err}");
        assert!(!paquete.join(REST_VIDEO_NAME).exists());

        // Entregar en orden: el resto entra y queda sellado.
        let entrega = entregar_revelacion(&paquete, &custodia, &t2).unwrap();
        assert_eq!(entrega.respuesta_guardada_en, "2026-12-18T10:00:00Z");
        assert_eq!(entrega.entregada_en, "2026-12-18T10:05:00Z");
        assert!(paquete.join(REST_VIDEO_NAME).exists());
        let sello: Entrega =
            serde_json::from_slice(&fs::read(paquete.join(DELIVERY_NAME)).unwrap()).unwrap();
        assert_eq!(sello.respuesta_guardada_en, leida.guardada_en);

        // Tras entregar, una respuesta «antes» ya no cabe.
        let err = guardar_respuesta(&paquete, "tarde", None, &sintetico(), &t3).unwrap_err();
        assert_eq!(err.code, REVELATION_ALREADY_DELIVERED, "{err}");

        // Comparación en documento separado, con la hipótesis previa
        // copiada y la respuesta referenciada por su huella.
        guardar_comparacion(
            &paquete,
            "ahora lo interpreto de otro modo",
            Some("minuto 0:03"),
            &sintetico(),
            &t3,
        )
        .unwrap();
        let comp_texto = fs::read_to_string(paquete.join(COMPARISON_NAME)).unwrap();
        sin_campos_de_veredicto(&comp_texto);
        let comparacion: Comparacion = serde_json::from_str(&comp_texto).unwrap();
        assert_eq!(comparacion.hipotesis_antes, favorable);
        assert_eq!(
            comparacion.hipotesis_despues,
            "ahora lo interpreto de otro modo"
        );
        assert_eq!(comparacion.respuesta.guardada_en, leida.guardada_en);
        let (huella_respuesta, _) = hash_file(&paquete.join(RESPONSE_NAME)).unwrap();
        assert_eq!(comparacion.respuesta.blake3, huella_respuesta);
        let err = guardar_comparacion(&paquete, "otra vez", None, &sintetico(), &t3).unwrap_err();
        assert_eq!(err.code, COMPARISON_EXISTS, "{err}");

        let validacion = validar_paquete(&paquete).unwrap();
        assert!(validacion.valid, "{:?}", validacion.errors);
        assert!(validacion.hay_respuesta && validacion.resto_entregado);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn guardar_no_cambia_ninguna_revision_geometrica() {
        if !ffmpeg_present() {
            eprintln!("ffmpeg ausente: codificación omitida");
            return;
        }
        let film: Film =
            serde_json::from_str(include_str!("../../examples/film-repara.json")).unwrap();
        let antes = film.revision();
        let dir = tmpdir("separacion");
        let paquete = dir.join("paquete");
        let custodia = dir.join("resto.mp4");
        construir(&mini(), &paquete, 4, &Apariencia::sin_efectos()).unwrap();
        assert_eq!(film.revision(), antes);
        let t1 = || "2026-12-18T10:00:00Z".to_string();
        let t2 = || "2026-12-18T10:05:00Z".to_string();
        guardar_respuesta(
            &paquete,
            "Todo correcto, no hay nada que revisar.",
            None,
            &sintetico(),
            &t1,
        )
        .unwrap();
        assert_eq!(film.revision(), antes);
        generar_revelacion(&mini(), &custodia, 4, &Apariencia::sin_efectos()).unwrap();
        entregar_revelacion(&paquete, &custodia, &t2).unwrap();
        guardar_comparacion(
            &paquete,
            "después también correcto",
            None,
            &sintetico(),
            &t2,
        )
        .unwrap();
        // La revisión de la película (base de check-film) no se mueve:
        // los registros viven en documentos separados del paquete.
        assert_eq!(film.revision(), antes);
        assert_eq!(estado_evaluacion_geometrica(None), SIN_EVALUAR);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn validar_detecta_manipulacion_y_acepta_mover_el_paquete() {
        if !ffmpeg_present() {
            eprintln!("ffmpeg ausente: codificación omitida");
            return;
        }
        let dir = tmpdir("validar");
        let paquete = dir.join("paquete");
        construir(&mini(), &paquete, 4, &Apariencia::sin_efectos()).unwrap();
        let movido = dir.join("movido");
        fs::rename(&paquete, &movido).unwrap();
        let validacion = validar_paquete(&movido).unwrap();
        assert!(validacion.valid, "{:?}", validacion.errors);
        // Tocar un fichero sellado rompe su huella.
        let mut texto = fs::read(movido.join(QUESTIONS_NAME)).unwrap();
        texto.push(b'!');
        fs::write(movido.join(QUESTIONS_NAME), &texto).unwrap();
        let validacion = validar_paquete(&movido).unwrap();
        assert!(!validacion.valid);
        assert!(
            validacion.errors.iter().any(|e| e.code == HASH_MISMATCH),
            "{:?}",
            validacion.errors
        );
        let _ = fs::remove_dir_all(&dir);
    }

    /// Ejercicio manual sobre El paso real (SAI-017): construye el
    /// paquete ciego con corte F576 en `SAI017_DEMO_DIR` (o en
    /// `target/ciego-ejercicio/paquete` del worktree), lo valida y
    /// ejercita el flujo con una respuesta sintética de
    /// demostración. Codifica 960 fotogramas, por eso va ignorado en
    /// la batería normal: ejecutar con `--ignored --nocapture`.
    /// NO es una sesión ciega real: quien lo corre conoce el ensayo.
    #[test]
    #[ignore = "ejercicio manual SAI-017 sobre El paso (960 fotogramas): cargo test --release --ignored -- --nocapture ejercicio_el_paso"]
    fn ejercicio_el_paso_paquete_ciego() {
        if !ffmpeg_present() {
            eprintln!("ffmpeg ausente: ejercicio omitido");
            return;
        }
        let doc: Ensayo =
            serde_json::from_str(include_str!("../../examples/el-paso-ensayo.json")).unwrap();
        doc.validar().unwrap();
        let base = std::env::var_os("SAI017_DEMO_DIR").map_or_else(
            || PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/ciego-ejercicio"),
            PathBuf::from,
        );
        let paquete = base.join("paquete");
        let custodia = base.join("custodia-resto.mp4");
        let _ = fs::remove_dir_all(&paquete);
        remove_quiet(&custodia);
        fs::create_dir_all(&base).unwrap();
        let ap = Apariencia::sin_efectos();

        let film: Film =
            serde_json::from_str(include_str!("../../examples/film-repara.json")).unwrap();
        let revision_antes = film.revision();

        let report = construir(&doc, &paquete, 576, &ap).unwrap();
        println!("construir: {report:?}");
        assert_eq!(report.fotogramas, 576);
        assert_eq!(report.ultimo_fotograma, 575);
        println!("listado del paquete: {:?}", nombres(&paquete));
        println!(
            "manifiesto:\n{}",
            fs::read_to_string(paquete.join(MANIFEST_NAME)).unwrap()
        );
        assert_eq!(
            contar_fotogramas(&paquete.join(FIRST_VIDEO_NAME)),
            Some(576),
            "la primera proyección debe contar 576 fotogramas (F0..F575)"
        );
        let probe = Command::new("ffprobe")
            .args(["-v", "quiet", "-show_format", "-show_streams"])
            .arg(paquete.join(FIRST_VIDEO_NAME))
            .output()
            .unwrap();
        let probe_texto = String::from_utf8_lossy(&probe.stdout).into_owned();
        for linea in probe_texto.lines() {
            if linea.contains("duration=")
                || linea.contains("nb_frames=")
                || linea.starts_with("TAG:")
            {
                println!("ffprobe: {linea}");
            }
        }
        assert!(
            !probe_texto.contains("TAG:title"),
            "sin título en el contenedor:\n{probe_texto}"
        );

        let t1 = || "2026-12-18T10:00:00Z".to_string();
        let t2 = || "2026-12-18T10:05:00Z".to_string();
        let t3 = || "2026-12-18T10:10:00Z".to_string();

        let err = entregar_revelacion(&paquete, &custodia, &t2).unwrap_err();
        println!("entregar sin respuesta (esperado): {err}");
        assert_eq!(err.code, RESPONSE_REQUIRED);

        let demo = Procedencia {
            kind: "sintetico".to_string(),
            descripcion: "demostración sintética del protocolo (no es una sesión ciega)"
                .to_string(),
        };
        let guardada = guardar_respuesta(
            &paquete,
            "Creo ver tres luces sobre el agua que se acercan poco a poco.",
            Some("minuto 0:02"),
            &demo,
            &t1,
        )
        .unwrap();
        println!("guardar_respuesta (sintética de demostración): {guardada:?}");
        assert_eq!(film.revision(), revision_antes);

        let resto = generar_revelacion(&doc, &custodia, 576, &ap).unwrap();
        println!("generar_revelacion en custodia: {resto:?}");
        assert_eq!(resto.fotogramas, 384);
        assert_eq!(resto.primer_fotograma, 576);
        assert_eq!(contar_fotogramas(&custodia), Some(384));

        let entrega = entregar_revelacion(&paquete, &custodia, &t2).unwrap();
        println!("entregar_revelacion: {entrega:?}");
        assert_eq!(contar_fotogramas(&paquete.join(REST_VIDEO_NAME)), Some(384));

        let comparada = guardar_comparacion(
            &paquete,
            "Con el resto, las luces quedan sobre una misma superficie continua.",
            Some("minuto 0:24"),
            &demo,
            &t3,
        )
        .unwrap();
        println!("guardar_comparacion: {comparada:?}");
        assert_eq!(film.revision(), revision_antes);
        assert_eq!(estado_evaluacion_geometrica(None), SIN_EVALUAR);

        let validacion = validar_paquete(&paquete).unwrap();
        println!(
            "validar_paquete: válido={} errores={:?}",
            validacion.valid, validacion.errors
        );
        assert!(validacion.valid);
        println!("listado final: {:?}", nombres(&paquete));
        println!("ejercicio SAI-017 completo en {}", paquete.display());
    }
}
