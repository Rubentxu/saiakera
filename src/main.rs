// Binario fino (SAI-044): los módulos de dominio viven una sola vez en
// la biblioteca (`src/lib.rs`) y aquí se consumen como crate
// `saiakera`. Solo quedan en este fichero el cableado CLI (banderas,
// lectores acotados, tipos de la nota del director) y sus tests de
// cableado. `publicar` no se enlaza: el binario no lo nombra.
use planner::{Brief, MeasureCache, Patch};
use saiakera::autorizacion;
use saiakera::diagnose;
use saiakera::estilo;
use saiakera::film;
use saiakera::guide;
use saiakera::lab;
#[cfg(feature = "mcp")]
use saiakera::mcp;
use saiakera::modulos;
use saiakera::package;
use saiakera::peticion;
use saiakera::planner;
use saiakera::presupuesto;
use saiakera::recibida;
use saiakera::render;
use saiakera::scene;
use saiakera::sonido;
use saiakera::tomas;
use saiakera::tramite;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::BTreeSet;
use std::error::Error;
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

fn emit(value: impl serde::Serialize) -> Result<(), Box<dyn Error>> {
    serde_json::to_writer_pretty(io::stdout().lock(), &value)?;
    println!();
    Ok(())
}

/// Bytes máximos de un fichero de entrada JSON o de texto que la CLI
/// lee antes de deserializar (SAI-039 AC1). 16 MiB queda muy por
/// encima de cualquier declaración legítima actual (el ejemplo
/// mayor, `el-paso-ensayo.json`, ocupa ~16 KiB) y acota la memoria
/// que una entrada hostil puede forzar antes de tocar el contrato.
const MAX_INPUT_BYTES: u64 = 16 * 1024 * 1024;

/// Código estable (tipo «entrada»): la entrada supera
/// [`MAX_INPUT_BYTES`] y se rechaza antes de deserializar.
const INPUT_TOO_LARGE: &str = "input_too_large";
/// Código estable (tipo «entrada»): el fichero no se puede leer o
/// no cumple el contrato JSON declarado.
const INVALID_INPUT: &str = "invalid_input";
/// Código estable (tipo «presupuesto»): la operación exigiría más
/// muestras que el presupuesto explícito [`MAX_SAMPLES`].
const SAMPLE_BUDGET_EXCEEDED: &str = "sample_budget_exceeded";
/// Código estable (tipo «restricciones»): la entrada se lee y cabe
/// en el presupuesto, pero incumple una restricción declarada.
const CONSTRAINT_VIOLATION: &str = "constraint_violation";

/// Presupuesto explícito de muestras del plano v1 (SAI-039 AC2):
/// fotogramas × candidatas. Es el producto de los máximos que
/// `Brief::validate` ya imponía por separado (240 fotogramas y 24
/// candidatas), hecho explícito como presupuesto único: ninguna
/// entrada válida hasta hoy lo supera (5760 muestras), así que
/// ningún veredicto legítimo cambia; lo que cambia es que el
/// exceso se nombra y se rechaza antes de evaluar.
const MAX_SAMPLES: u64 = 240 * 24;

/// Error de entrada de la CLI con código estable (SAI-039 AC3),
/// con la misma forma serializada que los errores de módulo:
/// `{"error": {"code", "message", "path"}}` por stderr, salida 1.
#[derive(Debug, Clone)]
struct EntradaError {
    /// Código estable, legible sin interpretar texto humano.
    code: &'static str,
    /// Explicación para la persona que lee el error.
    message: String,
    /// Ruta del dato que falla (fichero o campo JSON).
    path: Option<String>,
}
impl EntradaError {
    fn en(code: &'static str, message: String, path: impl Into<String>) -> Self {
        Self {
            code,
            message,
            path: Some(path.into()),
        }
    }
}
impl std::fmt::Display for EntradaError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.path {
            Some(p) => write!(f, "{}: {} ({})", self.code, self.message, p),
            None => write!(f, "{}: {}", self.code, self.message),
        }
    }
}
impl Error for EntradaError {}
impl Serialize for EntradaError {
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

/// Lee un fichero acotado a `max_bytes`: lee como mucho un byte más
/// del límite y, si hay más, rechaza con [`INPUT_TOO_LARGE`] sin
/// haber deserializado nada (SAI-039 AC1). Un fallo de lectura se
/// nombra [`INVALID_INPUT`], nunca como presupuesto.
fn leer_bytes_acotado(ruta: &Path, max_bytes: u64) -> Result<Vec<u8>, EntradaError> {
    let en_fichero =
        |mensaje: String| EntradaError::en(INVALID_INPUT, mensaje, ruta.display().to_string());
    let mut fichero = fs::File::open(ruta)
        .map_err(|e| en_fichero(format!("No se puede leer {}: {e}", ruta.display())))?;
    let mut bytes = Vec::new();
    Read::take(&mut fichero, max_bytes.saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(|e| en_fichero(format!("No se puede leer {}: {e}", ruta.display())))?;
    if bytes.len() as u64 > max_bytes {
        return Err(EntradaError::en(
            INPUT_TOO_LARGE,
            format!(
                "{} supera el máximo de {max_bytes} bytes de entrada",
                ruta.display()
            ),
            ruta.display().to_string(),
        ));
    }
    Ok(bytes)
}

/// Lee un fichero de entrada con el tope general [`MAX_INPUT_BYTES`].
fn leer_bytes(ruta: &Path) -> Result<Vec<u8>, EntradaError> {
    leer_bytes_acotado(ruta, MAX_INPUT_BYTES)
}

/// Lee y deserializa un JSON ya acotado por [`leer_bytes_acotado`]:
/// el tamaño se comprueba antes de parsear, así que un fichero
/// sobredimensionado se rechaza como [`INPUT_TOO_LARGE`] aunque su
/// contenido tampoco fuera JSON válido.
fn leer_json_acotado<T: serde::de::DeserializeOwned>(
    ruta: &Path,
    max_bytes: u64,
) -> Result<T, EntradaError> {
    let bytes = leer_bytes_acotado(ruta, max_bytes)?;
    serde_json::from_slice(&bytes).map_err(|e| {
        EntradaError::en(
            INVALID_INPUT,
            format!("{} no cumple el contrato: {e}", ruta.display()),
            ruta.display().to_string(),
        )
    })
}

/// Lee y deserializa un JSON con el tope general [`MAX_INPUT_BYTES`].
fn leer_json<T: serde::de::DeserializeOwned>(ruta: &Path) -> Result<T, EntradaError> {
    leer_json_acotado(ruta, MAX_INPUT_BYTES)
}

/// Presupuesto explícito de muestras de un plano v1 (SAI-039 AC2):
/// `frames × candidatas` no puede superar [`MAX_SAMPLES`]. Se
/// comprueba antes que las restricciones concretas, así que el
/// exceso de cómputo se nombra como presupuesto y no como
/// restricción; dentro del presupuesto, `validate` sigue siendo
/// quien nombra las restricciones incumplidas.
fn presupuesto_muestras(b: &Brief) -> Result<(), EntradaError> {
    let muestras = u64::from(b.frames) * b.candidate_ends_cm.len() as u64;
    if muestras > MAX_SAMPLES {
        return Err(EntradaError::en(
            SAMPLE_BUDGET_EXCEEDED,
            format!(
                "la operación exige {muestras} muestras ({} fotogramas × {} candidatas) \
                 y el presupuesto explícito es {MAX_SAMPLES}",
                b.frames,
                b.candidate_ends_cm.len()
            ),
            "$.candidate_ends_cm",
        ));
    }
    Ok(())
}

/// Carga un plano v1 acotado (SAI-039): bytes antes de deserializar,
/// presupuesto de muestras antes de evaluar y restricciones con su
/// código estable [`CONSTRAINT_VIOLATION`] en vez del mensaje suelto.
fn cargar_brief(ruta: &Path) -> Result<Brief, Box<dyn Error>> {
    let b: Brief = leer_json(ruta)?;
    presupuesto_muestras(&b)?;
    b.validate()
        .map_err(|e| EntradaError::en(CONSTRAINT_VIOLATION, e, ruta.display().to_string()))?;
    Ok(b)
}

/// Directorio de la caché de medidas cuando `--cache` va sin valor.
const DEFAULT_CACHE_DIR: &str = ".saiakera-cache";

/// Directorio del almacén de tomas cuando `--store` va sin valor.
const DEFAULT_STORE_DIR: &str = ".saiakera-takes";

/// Separa `--cache` / `--cache=DIR` de los posicionales de `inspect`,
/// `plan` y `check`. Sin la opción no hay caché (`None`) y la salida es
/// la habitual; con ella, la evaluación reutiliza las medidas ya
/// publicadas en ese directorio.
fn split_cache(args: &[String]) -> Result<(Option<PathBuf>, Vec<String>), Box<dyn Error>> {
    let mut cache: Option<PathBuf> = None;
    let mut positional: Vec<String> = Vec::new();
    for arg in args {
        let dir = if arg == "--cache" {
            Some(PathBuf::from(DEFAULT_CACHE_DIR))
        } else if let Some(value) = arg.strip_prefix("--cache=") {
            if value.is_empty() {
                return Err("Falta el directorio en --cache=DIR".into());
            }
            Some(PathBuf::from(value))
        } else {
            positional.push(arg.clone());
            continue;
        };
        if cache.is_some() {
            return Err("La opción --cache solo puede aparecer una vez".into());
        }
        cache = dir;
    }
    Ok((cache, positional))
}

/// Separa `--store` / `--store=DIR` de los posicionales de `accept`,
/// `takes`, `open-take` y `select`. Sin la opción el almacén es
/// `.saiakera-takes` en el directorio actual; el original nunca se
/// escribe, la aceptación vive solo en ese almacén local.
fn split_store(args: &[String]) -> Result<(PathBuf, Vec<String>), Box<dyn Error>> {
    let mut store: Option<PathBuf> = None;
    let mut positional: Vec<String> = Vec::new();
    for arg in args {
        let dir = if arg == "--store" {
            Some(PathBuf::from(DEFAULT_STORE_DIR))
        } else if let Some(value) = arg.strip_prefix("--store=") {
            if value.is_empty() {
                return Err("Falta el directorio en --store=DIR".into());
            }
            Some(PathBuf::from(value))
        } else {
            positional.push(arg.clone());
            continue;
        };
        if store.is_some() {
            return Err("La opción --store solo puede aparecer una vez".into());
        }
        store = dir;
    }
    Ok((
        store.unwrap_or_else(|| PathBuf::from(DEFAULT_STORE_DIR)),
        positional,
    ))
}

/// Banderas del comando `package` (SAI-028), ya separadas de los
/// posicionales. `--toma`, `--original` y `--patch` son excluyentes;
/// `--validate` lleva su propio directorio y no admite las demás
/// banderas de creación.
struct PackageFlags {
    store: PathBuf,
    toma: Option<String>,
    original: bool,
    patch: Option<PathBuf>,
    expected_revision: Option<String>,
    sound: bool,
    marks: Option<PathBuf>,
    validate: Option<PathBuf>,
    positional: Vec<String>,
}

fn split_package(args: &[String]) -> Result<PackageFlags, Box<dyn Error>> {
    let mut flags = PackageFlags {
        store: PathBuf::from(DEFAULT_STORE_DIR),
        toma: None,
        original: false,
        patch: None,
        expected_revision: None,
        sound: false,
        marks: None,
        validate: None,
        positional: Vec::new(),
    };
    let mut store_seen = false;
    let mut i = 0;
    while i < args.len() {
        let arg = &args[i];
        let mut take_value = |name: &str| -> Result<String, Box<dyn Error>> {
            if let Some(value) = arg.strip_prefix(&format!("{name}=")) {
                if value.is_empty() {
                    return Err(format!("Falta el valor en {name}=VALOR").into());
                }
                return Ok(value.to_string());
            }
            i += 1;
            args.get(i)
                .cloned()
                .ok_or_else(|| format!("Falta el valor de {name}").into())
        };
        match arg.as_str() {
            "--original" => flags.original = true,
            "--sonido" => flags.sound = true,
            _ if arg == "--store" || arg.starts_with("--store=") => {
                if store_seen {
                    return Err("La opción --store solo puede aparecer una vez".into());
                }
                store_seen = true;
                if arg == "--store" {
                    flags.store = PathBuf::from(DEFAULT_STORE_DIR);
                } else {
                    flags.store = PathBuf::from(take_value("--store")?);
                }
            }
            _ if arg == "--toma" || arg.starts_with("--toma=") => {
                if flags.toma.is_some() {
                    return Err("La opción --toma solo puede aparecer una vez".into());
                }
                flags.toma = Some(take_value("--toma")?);
            }
            _ if arg == "--patch" || arg.starts_with("--patch=") => {
                if flags.patch.is_some() {
                    return Err("La opción --patch solo puede aparecer una vez".into());
                }
                flags.patch = Some(PathBuf::from(take_value("--patch")?));
            }
            _ if arg == "--expected-revision" || arg.starts_with("--expected-revision=") => {
                if flags.expected_revision.is_some() {
                    return Err("La opción --expected-revision solo puede aparecer una vez".into());
                }
                flags.expected_revision = Some(take_value("--expected-revision")?);
            }
            _ if arg == "--marcas" || arg.starts_with("--marcas=") => {
                if flags.marks.is_some() {
                    return Err("La opción --marcas solo puede aparecer una vez".into());
                }
                flags.marks = Some(PathBuf::from(take_value("--marcas")?));
            }
            _ if arg == "--validate" || arg.starts_with("--validate=") => {
                if flags.validate.is_some() {
                    return Err("La opción --validate solo puede aparecer una vez".into());
                }
                flags.validate = Some(PathBuf::from(take_value("--validate")?));
            }
            _ if arg.starts_with("--") => {
                return Err(format!("Opción no reconocida: {arg}. Prueba saiakera help").into());
            }
            _ => flags.positional.push(arg.clone()),
        }
        i += 1;
    }
    Ok(flags)
}

/// Separa `--sonido` y `--marcas` / `--marcas=RUTA` de los posicionales
/// de `sonido` y `guide` (SAI-015). Sin `--sonido`, `guide` no publica
/// pista alguna y su salida es la habitual sin audio; `--marcas` exige
/// `--sonido` en `guide` y en `sonido` manda por sí sola.
type SoundSplit = (bool, Option<PathBuf>, Vec<String>);

fn split_sound(args: &[String], allow_sonido: bool) -> Result<SoundSplit, Box<dyn Error>> {
    let mut sonido_flag = false;
    let mut marks: Option<PathBuf> = None;
    let mut positional: Vec<String> = Vec::new();
    let mut index = 0;
    while index < args.len() {
        let arg = &args[index];
        if arg == "--sonido" {
            if !allow_sonido {
                return Err("La opción --sonido no aplica a este comando".into());
            }
            if sonido_flag {
                return Err("La opción --sonido solo puede aparecer una vez".into());
            }
            sonido_flag = true;
        } else if arg == "--marcas" {
            if marks.is_some() {
                return Err("La opción --marcas solo puede aparecer una vez".into());
            }
            index += 1;
            let value = args
                .get(index)
                .ok_or("Falta la ruta en --marcas".to_string())?;
            marks = Some(PathBuf::from(value));
        } else if let Some(value) = arg.strip_prefix("--marcas=") {
            if marks.is_some() {
                return Err("La opción --marcas solo puede aparecer una vez".into());
            }
            if value.is_empty() {
                return Err("Falta la ruta en --marcas=RUTA".into());
            }
            marks = Some(PathBuf::from(value));
        } else if arg.starts_with("--") {
            return Err(format!("Opción no reconocida: {arg}").into());
        } else {
            positional.push(arg.clone());
        }
        index += 1;
    }
    Ok((sonido_flag, marks, positional))
}

/// Intención declarada de una nota del director (SAI-020).
///
/// La nota entra como datos tipados, nunca como instrucciones
/// ejecutables: el texto libre se conserva solo como procedencia y
/// la única intención que la receta interpreta hoy es revelar a más
/// tardar en el fotograma declarado, dentro del reloj de las reglas.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum NoteIntent {
    /// Cumplir la revelación en `required_reveal_frame` o antes, sin
    /// desplazar ese fotograma ni tocar los planos bloqueados.
    RevealByFrame,
}

fn default_max_attempts() -> usize {
    3
}

/// Nota del director transformada a datos de restricción (SAI-020).
///
/// Transformar la nota es tiparla y comprobar sus permisos antes de
/// buscar: plano destino existente y distinto de los bloqueados,
/// finales dentro del carril autorizado (1..=24, hasta 900 cm) y, si
/// se declara reloj, el mismo que el de las reglas. El texto literal
/// nunca se ejecuta ni compila código de escena.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DirectorNote {
    pub version: u8,
    /// Texto literal de la nota, conservado solo como procedencia.
    pub text: String,
    /// Plano sobre el que puede proponerse la única propiedad autorizada.
    pub target_shot: String,
    /// Planos que la dirección declara intocables en esta nota.
    #[serde(default)]
    pub locked_shots: Vec<String>,
    pub intent: NoteIntent,
    /// Fotograma límite de la revelación, en el reloj de las reglas.
    pub required_reveal_frame: u32,
    /// Reloj declarado por la nota; si no es el de las reglas, la nota
    /// se rechaza en vez de convertir el instante en silencio.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clock: Option<film::Clock>,
    /// Finales de cámara autorizados para las propuestas.
    pub candidate_ends_cm: Vec<u16>,
    /// Presupuesto de intentos del bucle; `--budget` lo sobrescribe.
    #[serde(default = "default_max_attempts")]
    pub max_attempts: usize,
}

/// Propuesta registrada de un agente externo, tal como quedó en una
/// sesión. En la repetición local de SAI-020 estos ficheros son
/// fixtures fabricados por quien implementa la receta: reproducen
/// el formato, no la comprensión de ningún modelo.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RecordedProposal {
    pub end_cm: u16,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub rationale: String,
}

/// Respuestas registradas que la repetición local consume sin red.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RecordedProposals {
    pub version: u8,
    /// Procedencia declarada de las respuestas (fixture, sesión real…).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub source: String,
    #[serde(default)]
    pub proposals: Vec<RecordedProposal>,
}

/// Solicitud de decisión editorial: la nota pide mover el instante
/// bloqueado de la revelación. No se emite parche alguno y la
/// película queda intacta (la decisión de permisos de decision-004:
/// si falta permiso, devolver opciones y dejar intacto el original).
#[derive(Clone, Debug, Serialize, JsonSchema)]
pub struct EditorialDecision {
    /// Fotograma exigido por la nota, en el reloj de las reglas.
    pub requested_frame: u32,
    /// Fotograma bloqueado por las reglas, en el mismo reloj.
    pub held_frame: u32,
    pub clock: film::Clock,
    pub target_shot: String,
    pub locked_shots: Vec<String>,
    pub message: String,
}

/// Un intento del bucle nota→opciones, con el veredicto del motor.
#[derive(Clone, Debug, Serialize, JsonSchema)]
pub struct NoteAttempt {
    pub n: usize,
    pub end_cm: u16,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub rationale: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub visibility_passed: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reveal_min_pct: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub eligible: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub discard_code: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub discard_detail: Option<String>,
    /// Si este final ya se había probado en un intento anterior.
    pub repeated: bool,
    /// Si mejora al mejor intento previo (visibilidad, revelación, fallos).
    pub improved: bool,
    /// Si la comprobación independiente reprodujo la candidata elegible.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub check_passed: Option<bool>,
}

/// Opción presentada, ya verificada por la vía independiente.
#[derive(Clone, Debug, Serialize, JsonSchema)]
pub struct NoteOption {
    /// `minimal_change`, `max_visibility_margin` o ambas si coinciden.
    pub role: String,
    pub end_cm: u16,
    pub check: film::CheckReport,
}

/// Informe de transformar una nota en alternativas acotadas (SAI-020).
#[derive(Clone, Debug, Serialize, JsonSchema)]
pub struct NoteReport {
    pub schema: &'static str,
    pub film: String,
    /// Revisión real de la película sobre la que valen las propuestas.
    pub base_revision: String,
    pub note: DirectorNote,
    pub target_shot: String,
    pub locked_shots: Vec<String>,
    /// Única propiedad que la búsqueda puede proponer, como en `repair`.
    pub authorized_properties: Vec<&'static str>,
    pub budget: usize,
    /// `options_ready`, `candidate_verified`, `no_options`,
    /// `editorial_decision_required`, `repeated_proposal`,
    /// `budget_exhausted` o `no_eligible_proposal`.
    pub outcome: &'static str,
    /// Explicación legible del resultado, incluido el motivo cuando no
    /// hay opciones: qué se probó y por qué se descartó cada cosa.
    pub outcome_detail: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub editorial_decision: Option<EditorialDecision>,
    /// Estado de la búsqueda `repair` subyacente, si llegó a ejecutarse.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub repair_status: Option<&'static str>,
    /// Instantes de montaje consultados del lado del agente: el primer
    /// fallo, los dos lados del corte de entrada y el instante exigido
    /// dentro del plano destino. El motor evalúa el montaje completo
    /// en `repair` y `check-film`; la consulta queda acotada a esto.
    pub consulted_instants: Vec<u32>,
    pub attempts: Vec<NoteAttempt>,
    pub options: Vec<NoteOption>,
    /// Planos conservados tal cual: la nota nunca escribe la película.
    pub preserved_shots: Vec<String>,
}

impl NoteReport {
    fn passed(&self) -> bool {
        matches!(self.outcome, "options_ready" | "candidate_verified")
    }
}

/// Separa `--recorded` / `--recorded=FICHERO` y `--budget` /
/// `--budget=N` de los posicionales de `note`, como `--store` en las
/// tomas. Sin `--recorded` no hay propuestas externas que repetir:
/// la búsqueda se limita a las opciones de `repair` verificadas.
/// Resultado de separar las opciones de `note`: respuestas
/// registradas, presupuesto y posicionales (película, nota).
type NoteFlags = (Option<PathBuf>, Option<usize>, Vec<String>);

fn split_note_flags(args: &[String]) -> Result<NoteFlags, Box<dyn Error>> {
    let mut recorded: Option<PathBuf> = None;
    let mut budget: Option<usize> = None;
    let mut positional: Vec<String> = Vec::new();
    let mut i = 0;
    while i < args.len() {
        let arg = &args[i];
        let inline = |prefix: &str| arg.strip_prefix(prefix).filter(|v| !v.is_empty());
        if arg == "--recorded" || arg.starts_with("--recorded=") {
            if recorded.is_some() {
                return Err("La opción --recorded solo puede aparecer una vez".into());
            }
            if arg == "--recorded" {
                i += 1;
                let value = args
                    .get(i)
                    .ok_or("Falta el fichero de respuestas en --recorded")?;
                recorded = Some(PathBuf::from(value));
            } else {
                let value = inline("--recorded=")
                    .ok_or("Falta el fichero de respuestas en --recorded=FICHERO")?;
                recorded = Some(PathBuf::from(value));
            }
        } else if arg == "--budget" || arg.starts_with("--budget=") {
            if budget.is_some() {
                return Err("La opción --budget solo puede aparecer una vez".into());
            }
            let value: String = if arg == "--budget" {
                i += 1;
                args.get(i)
                    .ok_or("Falta el número de intentos en --budget")?
                    .clone()
            } else {
                inline("--budget=")
                    .ok_or("Falta el número de intentos en --budget=N")?
                    .to_string()
            };
            budget = Some(
                value
                    .parse::<usize>()
                    .map_err(|_| format!("--budget debe ser un entero positivo, no `{value}`"))?,
            );
        } else {
            positional.push(arg.clone());
        }
        i += 1;
    }
    Ok((recorded, budget, positional))
}

/// Banderas del comando `glb` (SAI-026/027), ya separadas de los
/// posicionales. `--at`/`--clip` piden la medida posada (SAI-027):
/// no cambian el comportamiento sin `--at`, que sigue siendo la
/// medida en reposo de SAI-026.
struct GlbFlags {
    view: scene::SubjectView,
    /// Instante de pose en segundos; sin `--at` no hay muestreo.
    at: Option<f32>,
    /// Clip pedido explícitamente; sin `--clip` lo resuelve
    /// [`resolver_clip_glb`].
    clip: Option<usize>,
    positional: Vec<String>,
}

/// Separa `--vista` / `--vista=detallada|simplificada`, `--at` /
/// `--at=SEGUNDOS` y `--clip` / `--clip=N` de los posicionales de
/// `glb` (SAI-026). Sin la opción la vista es la detallada: es la
/// vista natural de un sujeto GLB (mide el recurso declarado, no su
/// caja de reserva); la simplificada recupera la caja sin leer el
/// `.glb`. Un sujeto caja mide igual en ambas.
///
/// SAI-027: `--at` muestrea la pose articulada y exige la vista
/// detallada (`--vista=simplificada` con `--at` se rechaza, nunca se
/// mezcla en silencio); `--clip` solo tiene efecto con `--at`. El
/// instante debe ser finito y no negativo.
fn split_glb_flags(args: &[String]) -> Result<GlbFlags, Box<dyn Error>> {
    let mut flags = GlbFlags {
        view: scene::SubjectView::Detailed,
        at: None,
        clip: None,
        positional: Vec::new(),
    };
    let mut view_seen = false;
    let mut i = 0;
    while i < args.len() {
        let arg = &args[i];
        // Valor de una bandera con valor: `--nombre=VALOR` o el
        // argumento siguiente. Vacío o ausente es error de uso.
        let mut take_value = |name: &str| -> Result<String, Box<dyn Error>> {
            if let Some(value) = arg.strip_prefix(&format!("{name}=")) {
                if value.is_empty() {
                    return Err(format!("Falta el valor en {name}=VALOR").into());
                }
                return Ok(value.to_string());
            }
            i += 1;
            args.get(i)
                .cloned()
                .ok_or_else(|| format!("Falta el valor de {name}").into())
        };
        match arg.as_str() {
            _ if arg == "--vista" || arg.starts_with("--vista=") => {
                if view_seen {
                    return Err("La opción --vista solo puede aparecer una vez".into());
                }
                view_seen = true;
                let value = take_value("--vista")?;
                flags.view = match value.as_str() {
                    "detallada" => scene::SubjectView::Detailed,
                    "simplificada" => scene::SubjectView::Simplified,
                    _ => {
                        return Err(format!(
                            "--vista debe ser detallada o simplificada, no `{value}`"
                        )
                        .into());
                    }
                };
            }
            _ if arg == "--at" || arg.starts_with("--at=") => {
                if flags.at.is_some() {
                    return Err("La opción --at solo puede aparecer una vez".into());
                }
                let value = take_value("--at")?;
                let seconds: f32 = value
                    .parse()
                    .map_err(|_| format!("--at debe ser un número de segundos, no `{value}`"))?;
                if !seconds.is_finite() || seconds < 0.0 {
                    return Err(format!(
                        "--at debe ser un instante finito no negativo, no `{value}`"
                    )
                    .into());
                }
                flags.at = Some(seconds);
            }
            _ if arg == "--clip" || arg.starts_with("--clip=") => {
                if flags.clip.is_some() {
                    return Err("La opción --clip solo puede aparecer una vez".into());
                }
                let value = take_value("--clip")?;
                flags.clip = Some(value.parse::<usize>().map_err(|_| {
                    format!("--clip debe ser un índice entero no negativo, no `{value}`")
                })?);
            }
            _ if arg.starts_with("--") => {
                return Err(format!("Opción no reconocida: {arg}. Prueba saiakera help").into());
            }
            _ => flags.positional.push(arg.clone()),
        }
        i += 1;
    }
    if flags.clip.is_some() && flags.at.is_none() {
        return Err(
            "--clip solo tiene efecto con --at; sin --at el comando mide en reposo como hasta ahora"
                .into(),
        );
    }
    if flags.at.is_some() && flags.view == scene::SubjectView::Simplified {
        return Err(
            "--vista=simplificada no muestrea pose; pide --vista=detallada (o sin --vista) con --at"
                .into(),
        );
    }
    Ok(flags)
}

/// Clip que se muestrea sin `--clip` explícito (SAI-027): en
/// `t == 0` el reposo (`None`, el único instante que un recurso sin
/// clip certifica); en `t > 0` el primer clip declarado (índice 0).
/// Si el recurso no declara clips, [`scene::glb::GlbGeometry::pose_at`]
/// lo nombra como error; si declara varios, el defecto es siempre
/// el primero y `--clip=N` elige otro.
fn resolver_clip_glb(time: f32, clip: Option<usize>) -> Option<usize> {
    match clip {
        Some(explicito) => Some(explicito),
        None => {
            if time == 0.0 {
                None
            } else {
                Some(0)
            }
        }
    }
}

/// Lee la declaración de un sujeto y la valida (SAI-026). El
/// rechazo de lectura o de contrato no nombra a ningún recurso: la
/// declaración todavía no es un sujeto del que hablar.
fn leer_declaracion(declaracion: &Path) -> Result<scene::Subject, Box<dyn Error>> {
    let bytes = leer_bytes(declaracion)?;
    let subject: scene::Subject = serde_json::from_slice(&bytes).map_err(|e| {
        EntradaError::en(
            INVALID_INPUT,
            format!("La declaración del sujeto no cumple el contrato: {e}"),
            declaracion.display().to_string(),
        )
    })?;
    subject.validate()?;
    Ok(subject)
}

/// Lee los bytes del `.glb` declarado por un sujeto GLB. La ruta
/// declarada se resuelve RELATIVA al directorio del fichero de
/// declaración (una ruta absoluta se usa tal cual). Solo se llama
/// con un sujeto GLB: un fallo de lectura es un `GlbError` que
/// nombra al sujeto.
fn leer_recurso_glb(
    subject: &scene::Subject,
    declaracion: &Path,
) -> Result<Vec<u8>, Box<dyn Error>> {
    let path = match &subject.shape {
        scene::SubjectShape::Glb { path, .. } => path,
        scene::SubjectShape::Box { .. } => {
            unreachable!("leer_recurso_glb solo se llama con un sujeto GLB")
        }
    };
    let declared = Path::new(path);
    let resolved = if declared.is_absolute() {
        declared.to_path_buf()
    } else {
        match declaracion.parent() {
            Some(dir) => dir.join(declared),
            None => declared.to_path_buf(),
        }
    };
    // SAI-039 AC1: el recurso se lee acotado al presupuesto de bytes
    // del propio importador GLB, antes de parsear nada; el exceso se
    // nombra con el código de presupuesto ya existente.
    let max_bytes = scene::glb::GlbBudget::default().max_bytes as u64;
    match leer_bytes_acotado(&resolved, max_bytes) {
        Ok(bytes) => Ok(bytes),
        Err(e) if e.code == INPUT_TOO_LARGE => Err(scene::glb::GlbError::new(
            subject.id.clone(),
            scene::glb::GLB_OVER_BUDGET,
            format!(
                "el recurso local {} supera el presupuesto de {max_bytes} bytes",
                resolved.display()
            ),
        )
        .into()),
        Err(e) => Err(scene::glb::GlbError::new(
            subject.id.clone(),
            scene::glb::GLB_IO,
            format!(
                "no se puede leer el recurso local {} (declarado {path:?} junto a {}): {}",
                resolved.display(),
                declaracion.display(),
                e.message
            ),
        )
        .into()),
    }
}

/// Lee la declaración de un sujeto, la valida y la mide en la vista
/// pedida (SAI-026). La ruta del `.glb` declarada se resuelve
/// RELATIVA al directorio del fichero de declaración (una ruta
/// absoluta se usa tal cual); en la vista simplificada no se toca el
/// disco del recurso. Cualquier rechazo es un `GlbError` localizado
/// que nombra al sujeto y no produce medida alguna.
fn run_glb(
    declaracion: &Path,
    view: scene::SubjectView,
) -> Result<scene::SubjectMeasure, Box<dyn Error>> {
    let subject = leer_declaracion(declaracion)?;
    if view == scene::SubjectView::Simplified {
        return Ok(subject.measure(scene::SubjectView::Simplified)?);
    }
    match &subject.shape {
        scene::SubjectShape::Box { .. } => Ok(subject.measure(scene::SubjectView::Detailed)?),
        scene::SubjectShape::Glb { .. } => {
            let glb_bytes = leer_recurso_glb(&subject, declaracion)?;
            // `measure_with_glb` conserva la ruta declarada en el
            // recurso y en la huella: la medida depende del contenido
            // y del nombre declarado, no de la ruta de la máquina.
            Ok(subject.measure_with_glb(&glb_bytes, &scene::glb::GlbBudget::default())?)
        }
    }
}

/// Lee la declaración de un sujeto GLB, la valida y mide su pose
/// articulada en el instante pedido (SAI-027). El clip lo resuelve
/// [`resolver_clip_glb`] salvo petición explícita. Cualquier
/// rechazo del muestreo (canal no admitido, instante sin clip,
/// índice inexistente, recurso corrupto o ausente) es el `GlbError`
/// localizado de la API y no produce medida alguna: quien llama no
/// emite nada por stdout en ese caso.
fn run_glb_at(
    declaracion: &Path,
    time: f32,
    clip: Option<usize>,
) -> Result<scene::glb::PosedSubjectMeasure, Box<dyn Error>> {
    let subject = leer_declaracion(declaracion)?;
    let resolved = resolver_clip_glb(time, clip);
    let budget = scene::glb::GlbBudget::default();
    match &subject.shape {
        // La API responde `subject_invalid` sin tocar bytes: un
        // sujeto caja no tiene recurso que muestrear.
        scene::SubjectShape::Box { .. } => {
            match subject.measure_with_glb_at_time(&[], &budget, resolved, time) {
                Ok(_) => Err(scene::glb::GlbError::new(
                    subject.id.clone(),
                    scene::glb::SUBJECT_INVALID,
                    "measure_with_glb_at_time sobre un sujeto caja: sobran los bytes del recurso",
                )
                .into()),
                Err(e) => Err(e.into()),
            }
        }
        scene::SubjectShape::Glb { .. } => {
            let glb_bytes = leer_recurso_glb(&subject, declaracion)?;
            Ok(subject.measure_with_glb_at_time(&glb_bytes, &budget, resolved, time)?)
        }
    }
}

/// Forma JSON de la medida posada que publica `glb --at` por stdout
/// (SAI-027): la medida del sujeto más el clip e instante muestreados,
/// el marcador (última articulación de la primera piel, o nulo si el
/// recurso no tiene piel) y las posiciones de todas las
/// articulaciones, todo en el mundo del sujeto.
fn glb_pose_json(posed: &scene::glb::PosedSubjectMeasure) -> serde_json::Value {
    json!({
        "measure": posed.measure,
        "clip": posed.clip,
        "time": posed.time,
        "marker": posed.marker.map(|p| p.to_array()),
        "joint_positions": posed
            .joint_positions
            .iter()
            .map(|p| p.to_array())
            .collect::<Vec<[f32; 3]>>(),
    })
}

/// Corte por defecto del comando `ciego` (SAI-017): la frontera
/// F576 de El paso (último fotograma incluido, F575). Otro ensayo
/// exige `--corte` explícito alineado con su montaje; un corte
/// desalineado lo rechaza la API (`cut_not_aligned`).
const CIEGO_CORTE_DEFECTO: u32 = 576;

/// Formatea segundos desde la época Unix como instante UTC
/// ISO-8601 `AAAA-MM-DDTHH:MM:SSZ`, de ancho fijo: la comparación
/// léxica de estos textos es la comparación cronológica, que es
/// la que el protocolo ciego necesita (guardada ≤ entregada).
fn formatear_instante_utc(segundos: u64) -> String {
    let dias = (segundos / 86_400) as i64;
    let resto = segundos % 86_400;
    let (hora, minuto, segundo) = (resto / 3600, (resto % 3600) / 60, resto % 60);
    // Civil desde días (algoritmo de Hinnant, época 1970-01-01).
    let z = dias + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let anio_en_era = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let dia = doy - (153 * mp + 2) / 5 + 1;
    let mes = if mp < 10 { mp + 3 } else { mp - 9 };
    let anio = if mes <= 2 {
        anio_en_era + 1
    } else {
        anio_en_era
    };
    format!("{anio:04}-{mes:02}-{dia:02}T{hora:02}:{minuto:02}:{segundo:02}Z")
}

/// Hora real UTC para el reloj que la CLI inyecta en la API ciega.
/// El módulo `ciego` nunca lee el reloj del sistema: este es el
/// único punto donde la pared pasa a ser un texto comparable.
fn ahora_utc_iso8601() -> String {
    let segundos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    formatear_instante_utc(segundos)
}

/// Banderas del comando `ciego` (SAI-017), ya separadas de los
/// posicionales. La primera posición es la suboperación
/// (`construir`, `resto`, `respuesta`, `entregar`, `comparar`);
/// `--validate` lleva su propio directorio y no admite
/// suboperación ni las demás banderas, como en `package`.
struct CiegoFlags {
    corte: Option<u32>,
    vista: Option<render::Vista>,
    instante: Option<String>,
    procedencia_kind: Option<String>,
    procedencia_desc: Option<String>,
    validate: Option<PathBuf>,
    positional: Vec<String>,
}

fn split_ciego(args: &[String]) -> Result<CiegoFlags, Box<dyn Error>> {
    let mut flags = CiegoFlags {
        corte: None,
        vista: None,
        instante: None,
        procedencia_kind: None,
        procedencia_desc: None,
        validate: None,
        positional: Vec::new(),
    };
    let mut i = 0;
    while i < args.len() {
        let arg = &args[i];
        let mut take_value = |name: &str| -> Result<String, Box<dyn Error>> {
            if let Some(value) = arg.strip_prefix(&format!("{name}=")) {
                if value.is_empty() {
                    return Err(format!("Falta el valor en {name}=VALOR").into());
                }
                return Ok(value.to_string());
            }
            i += 1;
            args.get(i)
                .cloned()
                .ok_or_else(|| format!("Falta el valor de {name}").into())
        };
        match arg.as_str() {
            _ if arg == "--corte" || arg.starts_with("--corte=") => {
                if flags.corte.is_some() {
                    return Err("La opción --corte solo puede aparecer una vez".into());
                }
                let valor = take_value("--corte")?;
                flags.corte =
                    Some(valor.parse::<u32>().map_err(|_| {
                        format!("--corte debe ser un fotograma entero, no `{valor}`")
                    })?);
            }
            _ if arg == "--vista" || arg.starts_with("--vista=") => {
                if flags.vista.is_some() {
                    return Err("La opción --vista solo puede aparecer una vez".into());
                }
                let valor = take_value("--vista")?;
                flags.vista = Some(match valor.as_str() {
                    "neutra" => render::Vista::Neutra,
                    "noche-azul" => render::Vista::NocheAzul,
                    _ => {
                        return Err(
                            format!("--vista debe ser neutra o noche-azul, no `{valor}`").into(),
                        );
                    }
                });
            }
            _ if arg == "--instante" || arg.starts_with("--instante=") => {
                if flags.instante.is_some() {
                    return Err("La opción --instante solo puede aparecer una vez".into());
                }
                flags.instante = Some(take_value("--instante")?);
            }
            _ if arg == "--procedencia-kind" || arg.starts_with("--procedencia-kind=") => {
                if flags.procedencia_kind.is_some() {
                    return Err("La opción --procedencia-kind solo puede aparecer una vez".into());
                }
                flags.procedencia_kind = Some(take_value("--procedencia-kind")?);
            }
            _ if arg == "--procedencia-desc" || arg.starts_with("--procedencia-desc=") => {
                if flags.procedencia_desc.is_some() {
                    return Err("La opción --procedencia-desc solo puede aparecer una vez".into());
                }
                flags.procedencia_desc = Some(take_value("--procedencia-desc")?);
            }
            _ if arg == "--validate" || arg.starts_with("--validate=") => {
                if flags.validate.is_some() {
                    return Err("La opción --validate solo puede aparecer una vez".into());
                }
                flags.validate = Some(PathBuf::from(take_value("--validate")?));
            }
            _ if arg.starts_with("--") => {
                return Err(format!("Opción no reconocida: {arg}. Prueba saiakera help").into());
            }
            _ => flags.positional.push(arg.clone()),
        }
        i += 1;
    }
    Ok(flags)
}

/// Procedencia declarada de un registro ciego. Por defecto nadie
/// se declara humano en silencio: el kind es `sintetico` y la
/// descripción lo dice; `humano` solo entra si el operador lo
/// pasa explícito con `--procedencia-kind=humano`. La API valida
/// clase y etiqueta (`invalid_provenance`).
fn ciego_procedencia(flags: &CiegoFlags) -> modulos::ciego::Procedencia {
    let kind = flags
        .procedencia_kind
        .clone()
        .unwrap_or_else(|| "sintetico".to_string());
    let descripcion = flags.procedencia_desc.clone().unwrap_or_else(|| {
        if kind == "humano" {
            "humano declarado por el operador via CLI ciego".to_string()
        } else {
            "sintetico por defecto de la CLI ciego (demo)".to_string()
        }
    });
    modulos::ciego::Procedencia { kind, descripcion }
}

/// Apariencia de codificación del paquete ciego: la neutra sin
/// efectos de siempre, o la noche azul por defecto de `modulos`
/// (semilla 0, instante 0, niebla 0.35, agua simplificada).
fn ciego_apariencia(flags: &CiegoFlags) -> Result<render::Apariencia, Box<dyn Error>> {
    let apariencia = match flags.vista {
        Some(render::Vista::NocheAzul) => render::Apariencia::noche(0, 0.0, 0.35),
        _ => render::Apariencia::sin_efectos(),
    };
    apariencia.validar()?;
    Ok(apariencia)
}

/// Lee el documento de ensayo de `construir`/`resto`; su contrato
/// lo valida la API al construir (`invalid_scene` y afines).
fn cargar_ensayo(ruta: &str) -> Result<modulos::ensayo::Ensayo, Box<dyn Error>> {
    let bytes = leer_bytes(Path::new(ruta))?;
    let ensayo: modulos::ensayo::Ensayo = serde_json::from_slice(&bytes).map_err(|e| {
        EntradaError::en(
            INVALID_INPUT,
            format!("El ensayo {ruta} no cumple el contrato: {e}"),
            ruta.to_string(),
        )
    })?;
    Ok(ensayo)
}

/// Lee el texto libre de `respuesta`/`comparar` desde un fichero.
fn leer_texto_ciego(ruta: &str, que: &str) -> Result<String, Box<dyn Error>> {
    let bytes = leer_bytes(Path::new(ruta))?;
    let texto = String::from_utf8(bytes).map_err(|e| {
        EntradaError::en(
            INVALID_INPUT,
            format!("{que} {ruta} no es texto UTF-8: {e}"),
            ruta.to_string(),
        )
    })?;
    Ok(texto)
}

fn clock_name(clock: film::Clock) -> &'static str {
    match clock {
        film::Clock::World => "world",
        film::Clock::Montage => "montage",
    }
}

/// Instante exigido por la nota en fotogramas de montaje, si cae
/// dentro del plano destino bajo el reloj de las reglas.
fn required_montage_frame(
    target: &film::Shot,
    rules: &film::FilmRules,
    required: u32,
) -> Option<u32> {
    match rules.clock {
        film::Clock::World => {
            let frames = target.end - target.start;
            (target.world_origin..target.world_origin + frames)
                .contains(&required)
                .then(|| target.start + (required - target.world_origin))
        }
        film::Clock::Montage => (target.start..target.end)
            .contains(&required)
            .then_some(required),
    }
}

/// ¿La nota exige desplazar el instante bloqueado de la revelación?
/// Solo la cámara del plano destino es propiedad autorizada: mover
/// `show_from` es una decisión editorial, nunca una corrección.
fn editorial_decision(note: &DirectorNote, rules: &film::FilmRules) -> Option<EditorialDecision> {
    if note.required_reveal_frame == rules.show_from {
        return None;
    }
    Some(EditorialDecision {
        requested_frame: note.required_reveal_frame,
        held_frame: rules.show_from,
        clock: rules.clock,
        target_shot: note.target_shot.clone(),
        locked_shots: note.locked_shots.clone(),
        message: format!(
            "la nota exige revelar en {} ({}) pero las reglas bloquean la revelación en {} ({}); \
             desplazar ese instante exige una decisión editorial y no se emite parche",
            note.required_reveal_frame,
            clock_name(rules.clock),
            rules.show_from,
            clock_name(rules.clock),
        ),
    })
}

/// Clave de mejora entre intentos: visibilidad primero, después
/// revelación mínima y, al final, menos fotogramas fallidos.
fn improvement_key(c: &film::RepairCandidate) -> (bool, i64, i64) {
    (
        c.visibility_passed.unwrap_or(false),
        (c.reveal_min_pct.unwrap_or(-1.0) * 1000.0) as i64,
        -i64::from(c.failed_frames.unwrap_or(u32::MAX)),
    )
}

/// Verifica una candidata elegible por la vía independiente de
/// `check-film`, construyendo su parche esperado desde la búsqueda.
fn verify_candidate(
    f: &film::Film,
    repair: &film::RepairReport,
    candidate: &film::RepairCandidate,
    authorized_ends_cm: &[u16],
) -> Result<film::CheckReport, Box<dyn Error>> {
    let patch = film::FilmPatch::SetCameraEnd {
        shot: repair.target_shot.clone(),
        base_revision: repair.base_revision.clone(),
        end_cm: candidate.end_cm,
        expected: film::ExpectedMeasures {
            visibility_passed: true,
            failed_frames: candidate
                .failed_frames
                .ok_or("candidata elegible sin recuento de fallos")?,
            reveal_min_pct: candidate
                .reveal_min_pct
                .ok_or("candidata elegible sin revelación medida")?,
            hidden_max_pct: candidate
                .hidden_max_pct
                .ok_or("candidata elegible sin ventana oculta medida")?,
            continuity_verdict: candidate.continuity_verdict.clone(),
            continuity_certified: candidate.continuity_certified,
        },
    };
    Ok(f.check_film_patch(&patch, &repair.target_shot, authorized_ends_cm)?)
}

/// Transforma una nota en datos, comprueba sus permisos y orquesta
/// las capacidades existentes (`repair` y `check-film`) sin escribir
/// nunca la película. Con respuestas registradas consume las
/// propuestas de un fichero local una a una, dentro del presupuesto;
/// no invoca agente ni red alguna.
fn run_note(
    pelicula: &str,
    nota_path: &str,
    recorded_path: Option<&std::path::Path>,
    budget_override: Option<usize>,
) -> Result<NoteReport, Box<dyn Error>> {
    let f = film::load(pelicula)?;
    let note: DirectorNote =
        serde_json::from_slice(&leer_bytes(Path::new(nota_path))?).map_err(|e| {
            EntradaError::en(
                INVALID_INPUT,
                format!("La nota no cumple el contrato: {e}"),
                nota_path.to_string(),
            )
        })?;
    if note.version != 1 {
        return Err("La nota debe declarar version 1".into());
    }
    let target_idx = f
        .shots
        .iter()
        .position(|s| s.id == note.target_shot)
        .ok_or_else(|| {
            format!(
                "$.target_shot: el plano {} no existe en la película",
                note.target_shot
            )
        })?;
    let mut locked_sorted = note.locked_shots.clone();
    locked_sorted.sort();
    locked_sorted.dedup();
    if locked_sorted.len() != note.locked_shots.len() {
        return Err("$.locked_shots: hay planos bloqueados repetidos".into());
    }
    for locked in &note.locked_shots {
        if locked == &note.target_shot {
            return Err(format!(
                "$.locked_shots: el plano destino {locked} no puede estar bloqueado"
            )
            .into());
        }
        if !f.shots.iter().any(|s| s.id == *locked) {
            return Err(
                format!("$.locked_shots: el plano {locked} no existe en la película").into(),
            );
        }
    }
    if note.candidate_ends_cm.is_empty() || note.candidate_ends_cm.len() > 24 {
        return Err("Entre 1 y 24 finales de cámara autorizados".into());
    }
    if note.candidate_ends_cm.iter().any(|&v| v > 900) {
        return Err("Los finales autorizados están en un carril de 0 a 900 cm".into());
    }
    let budget = budget_override.unwrap_or(note.max_attempts);
    if !(1..=24).contains(&budget) {
        return Err(
            format!("El presupuesto de intentos debe estar entre 1 y 24, no {budget}").into(),
        );
    }
    let base_revision = f.revision();
    let preserved_shots: Vec<String> = f.shots.iter().map(|s| s.id.to_string()).collect();
    let target = &f.shots[target_idx];
    let cut_instants: Vec<u32> = if target_idx > 0 {
        vec![target.start - 1, target.start]
    } else {
        Vec::new()
    };
    let mut report = NoteReport {
        schema: "saiakera.note.v1",
        film: f.film.to_string(),
        base_revision,
        note: note.clone(),
        target_shot: note.target_shot.clone(),
        locked_shots: note.locked_shots.clone(),
        authorized_properties: vec![film::AUTHORIZED_PROPERTY],
        budget,
        outcome: "",
        outcome_detail: String::new(),
        editorial_decision: None,
        repair_status: None,
        consulted_instants: cut_instants.clone(),
        attempts: Vec::new(),
        options: Vec::new(),
        preserved_shots,
    };
    let Some(rules) = &f.rules else {
        report.outcome = "no_options";
        report.outcome_detail =
            "sin reglas declaradas: no hay evidencia de visibilidad para verificar ninguna \
             candidata; se conservan todos los planos"
                .to_string();
        return Ok(report);
    };
    if let Some(clock) = note.clock
        && clock != rules.clock
    {
        return Err(format!(
            "La nota expresa el instante en el reloj {} pero las reglas usan {}; \
             no se convierte en silencio",
            clock_name(clock),
            clock_name(rules.clock),
        )
        .into());
    }
    if let Some(decision) = editorial_decision(&note, rules) {
        let mut consulted = cut_instants.clone();
        if let Some(m) = required_montage_frame(target, rules, note.required_reveal_frame) {
            consulted.push(m);
        }
        consulted.sort();
        consulted.dedup();
        report.consulted_instants = consulted;
        report.outcome_detail = decision.message.clone();
        report.editorial_decision = Some(decision);
        report.outcome = "editorial_decision_required";
        return Ok(report);
    }
    let repair = f.repair(&note.target_shot, &note.candidate_ends_cm)?;
    report.repair_status = Some(repair.status);
    let mut consulted = cut_instants.clone();
    if let Some(m) = repair.diagnosis.montage_frame {
        consulted.push(m);
    }
    if let Some(m) = required_montage_frame(target, rules, note.required_reveal_frame) {
        consulted.push(m);
    }
    consulted.sort();
    consulted.dedup();
    report.consulted_instants = consulted;
    let current = target.camera_end_cm;
    let eligible: Vec<&film::RepairCandidate> =
        repair.candidates.iter().filter(|c| c.eligible).collect();
    // Dos opciones como mucho, verificadas: la que menos cambia el
    // final declarado y la de mayor margen de visibilidad (mayor
    // revelación mínima; el empate se resuelve por el mayor
    // desplazamiento desde el final actual, declarado aquí y no
    // presentado como margen de fotogramas, que `repair` no mide).
    let minimal = eligible
        .iter()
        .min_by_key(|c| (c.end_cm.abs_diff(current), c.end_cm));
    let max_margin = eligible.iter().max_by(|a, b| {
        a.reveal_min_pct
            .unwrap_or(-1.0)
            .total_cmp(&b.reveal_min_pct.unwrap_or(-1.0))
            .then_with(|| a.end_cm.abs_diff(current).cmp(&b.end_cm.abs_diff(current)))
            .then_with(|| a.end_cm.cmp(&b.end_cm))
    });
    let mut chosen: Vec<(&'static str, &film::RepairCandidate)> = Vec::new();
    match (minimal, max_margin) {
        (Some(min_c), Some(max_c)) if min_c.end_cm == max_c.end_cm => {
            chosen.push(("minimal_change_and_max_visibility_margin", min_c));
        }
        (Some(min_c), Some(max_c)) => {
            chosen.push(("minimal_change", min_c));
            chosen.push(("max_visibility_margin", max_c));
        }
        _ => {}
    }
    for (role, candidate) in chosen {
        let check = verify_candidate(&f, &repair, candidate, &note.candidate_ends_cm)?;
        report.options.push(NoteOption {
            role: role.to_string(),
            end_cm: candidate.end_cm,
            check,
        });
    }
    if let Some(path) = recorded_path {
        let recorded: RecordedProposals =
            serde_json::from_slice(&leer_bytes(path)?).map_err(|e| {
                EntradaError::en(
                    INVALID_INPUT,
                    format!("Las respuestas registradas no cumplen el contrato: {e}"),
                    path.display().to_string(),
                )
            })?;
        if recorded.version != 1 {
            return Err("Las respuestas registradas deben declarar version 1".into());
        }
        if recorded.proposals.is_empty() {
            return Err("Las respuestas registradas no contienen propuestas".into());
        }
        let mut seen: BTreeSet<u16> = BTreeSet::new();
        let mut best: Option<(bool, i64, i64)> = None;
        let mut outcome: Option<(&'static str, String)> = None;
        for (idx, proposal) in recorded.proposals.iter().take(budget).enumerate() {
            let repeated = !seen.insert(proposal.end_cm);
            let candidate = repair
                .candidates
                .iter()
                .find(|c| c.end_cm == proposal.end_cm);
            let key = candidate.map(improvement_key);
            let improved = match (candidate, best) {
                (Some(_), None) => true,
                (Some(_), Some(b)) => key.is_some_and(|k| k > b),
                (None, _) => false,
            };
            if improved {
                best = key;
            }
            let mut attempt = NoteAttempt {
                n: idx + 1,
                end_cm: proposal.end_cm,
                rationale: proposal.rationale.clone(),
                visibility_passed: candidate.and_then(|c| c.visibility_passed),
                reveal_min_pct: candidate.and_then(|c| c.reveal_min_pct),
                eligible: candidate.map(|c| c.eligible),
                discard_code: match candidate {
                    Some(c) => c.discard_code.map(str::to_string),
                    None => Some("end_not_authorized".to_string()),
                },
                discard_detail: match candidate {
                    Some(c) => c.discard_detail.clone(),
                    None => Some(format!(
                        "el final {} cm no está entre los autorizados por la nota",
                        proposal.end_cm
                    )),
                },
                repeated,
                improved,
                check_passed: None,
            };
            if repeated {
                report.attempts.push(attempt);
                outcome = Some((
                    "repeated_proposal",
                    format!(
                        "la propuesta de {} cm repite un final ya probado sobre la misma \
                         revisión, sin información nueva; el bucle se detiene en el intento {} \
                         y el original se conserva",
                        proposal.end_cm,
                        idx + 1
                    ),
                ));
                break;
            }
            if let Some(c) = candidate.filter(|c| c.eligible) {
                let check = verify_candidate(&f, &repair, c, &note.candidate_ends_cm)?;
                attempt.check_passed = Some(check.passed);
                let passed = check.passed;
                report.attempts.push(attempt);
                outcome = Some(if passed {
                    (
                        "candidate_verified",
                        format!(
                            "la propuesta registrada de {} cm se reproduce en check-film \
                             (medidas, visibilidad y corte certificado)",
                            proposal.end_cm
                        ),
                    )
                } else {
                    (
                        "no_eligible_proposal",
                        format!(
                            "la propuesta elegible de {} cm no reprodujo las medidas \
                             esperadas en check-film",
                            proposal.end_cm
                        ),
                    )
                });
                break;
            }
            report.attempts.push(attempt);
        }
        let (outcome_name, detail) = match outcome {
            Some(o) => o,
            None if report.attempts.len() >= budget => (
                "budget_exhausted",
                format!(
                    "presupuesto de {budget} intentos agotado sin candidata verificada; \
                     la búsqueda es determinista sobre la revisión y seguir insistiendo \
                     no aporta información nueva"
                ),
            ),
            None => (
                "no_eligible_proposal",
                format!(
                    "las respuestas registradas se agotaron tras {} intento(s) sin \
                     candidata verificada",
                    report.attempts.len()
                ),
            ),
        };
        report.outcome = outcome_name;
        report.outcome_detail = detail;
        return Ok(report);
    }
    let verified = !report.options.is_empty() && report.options.iter().all(|o| o.check.passed);
    if verified {
        report.outcome = "options_ready";
        report.outcome_detail = format!(
            "{} opción(es) verificadas con check-film sobre la revisión {}; la película \
             no se escribe",
            report.options.len(),
            report.base_revision
        );
    } else if report.options.is_empty() {
        let discards: Vec<String> = repair
            .candidates
            .iter()
            .filter_map(|c| {
                c.discard_code
                    .map(|code| format!("{} cm: {code}", c.end_cm))
            })
            .collect();
        report.outcome = "no_options";
        report.outcome_detail = format!(
            "ninguna candidata autorizada cumple a la vez la revelación en {} y el corte \
             certificado ({})",
            note.required_reveal_frame,
            discards.join("; ")
        );
    } else {
        report.outcome = "no_options";
        report.outcome_detail =
            "las opciones de la búsqueda no se reprodujeron en check-film".to_string();
    }
    Ok(report)
}

/// Separa `--corte` / `--corte=N` de los posicionales de `estilo`
/// (SAI-029). Sin la opción manda el corte por defecto de la
/// revelación en El paso (F576, el mismo que `ciego`); otro ensayo
/// pide su corte alineado explícito y la API lo comprueba.
fn split_estilo(args: &[String]) -> Result<(Option<u32>, Vec<String>), Box<dyn Error>> {
    let mut corte: Option<u32> = None;
    let mut positional: Vec<String> = Vec::new();
    let mut i = 0;
    while i < args.len() {
        let arg = &args[i];
        if arg == "--corte" || arg.starts_with("--corte=") {
            if corte.is_some() {
                return Err("La opción --corte solo puede aparecer una vez".into());
            }
            let valor: String = if arg == "--corte" {
                i += 1;
                args.get(i).ok_or("Falta el valor en --corte=N")?.clone()
            } else {
                let valor = arg.strip_prefix("--corte=").unwrap_or("");
                if valor.is_empty() {
                    return Err("Falta el valor en --corte=N".into());
                }
                valor.to_string()
            };
            corte = Some(
                valor
                    .parse::<u32>()
                    .map_err(|_| format!("--corte debe ser un fotograma entero, no `{valor}`"))?,
            );
        } else if arg.starts_with("--") {
            return Err(format!("Opción no reconocida: {arg}. Prueba saiakera help").into());
        } else {
            positional.push(arg.clone());
        }
        i += 1;
    }
    Ok((corte, positional))
}

/// Separa `--fecha` / `--fecha=AAAA-MM-DD` de los posicionales de
/// `peticion` (SAI-031). Sin la opción manda la fecha UTC real de
/// la CLI; la API de preparación nunca lee el reloj del sistema.
fn split_peticion(args: &[String]) -> Result<(Option<String>, Vec<String>), Box<dyn Error>> {
    let mut fecha: Option<String> = None;
    let mut positional: Vec<String> = Vec::new();
    let mut i = 0;
    while i < args.len() {
        let arg = &args[i];
        if arg == "--fecha" || arg.starts_with("--fecha=") {
            if fecha.is_some() {
                return Err("La opción --fecha solo puede aparecer una vez".into());
            }
            let valor: String = if arg == "--fecha" {
                i += 1;
                args.get(i)
                    .ok_or("Falta el valor en --fecha=AAAA-MM-DD")?
                    .clone()
            } else {
                let valor = arg.strip_prefix("--fecha=").unwrap_or("");
                if valor.is_empty() {
                    return Err("Falta el valor en --fecha=AAAA-MM-DD".into());
                }
                valor.to_string()
            };
            fecha = Some(valor);
        } else if arg.starts_with("--") {
            return Err(format!("Opción no reconocida: {arg}. Prueba saiakera help").into());
        } else {
            positional.push(arg.clone());
        }
        i += 1;
    }
    Ok((fecha, positional))
}

/// Separa `--fecha` / `--fecha=AAAA-MM-DD` y `--simulada` de los
/// posicionales de `presupuesto` (SAI-032). Con `--simulada` la
/// oferta es la simulada empaquetada y solo queda la solicitud;
/// sin ella van oferta y solicitud. Sin `--fecha` manda la fecha
/// UTC real de la CLI; la API de comparación nunca lee el reloj.
type PresupuestoSplit = (Option<String>, bool, Vec<String>);

fn split_presupuesto(args: &[String]) -> Result<PresupuestoSplit, Box<dyn Error>> {
    let mut fecha: Option<String> = None;
    let mut simulada = false;
    let mut positional: Vec<String> = Vec::new();
    let mut i = 0;
    while i < args.len() {
        let arg = &args[i];
        if arg == "--simulada" {
            if simulada {
                return Err("La opción --simulada solo puede aparecer una vez".into());
            }
            simulada = true;
        } else if arg == "--fecha" || arg.starts_with("--fecha=") {
            if fecha.is_some() {
                return Err("La opción --fecha solo puede aparecer una vez".into());
            }
            let valor: String = if arg == "--fecha" {
                i += 1;
                args.get(i)
                    .ok_or("Falta el valor en --fecha=AAAA-MM-DD")?
                    .clone()
            } else {
                let valor = arg.strip_prefix("--fecha=").unwrap_or("");
                if valor.is_empty() {
                    return Err("Falta el valor en --fecha=AAAA-MM-DD".into());
                }
                valor.to_string()
            };
            fecha = Some(valor);
        } else if arg.starts_with("--") {
            return Err(format!("Opción no reconocida: {arg}. Prueba saiakera help").into());
        } else {
            positional.push(arg.clone());
        }
        i += 1;
    }
    Ok((fecha, simulada, positional))
}

/// Banderas del comando `autorizacion` (SAI-033), ya separadas de
/// los posicionales. La primera posicional es la suboperación
/// (`abrir`, `autorizar`, `enviar`, `conciliar`, `cancelar` o
/// `estado`); el despacho admite en cada una solo sus banderas.
struct AutorizacionFlags {
    tope: Option<presupuesto::Importe>,
    fecha: Option<String>,
    cliente: String,
    proveedor: Option<String>,
    motivo: Option<String>,
    resultado: Option<String>,
    respuesta: Option<String>,
    positional: Vec<String>,
}

/// Lee `CANTIDAD:UNIDAD` (p. ej. `20:creditos`) como el tope del
/// libro. Sin dos puntos, con cantidad no numérica o unidad vacía
/// es uso inválido (1), nunca un número pelado silencioso.
fn parse_tope_autorizacion(texto: &str) -> Result<presupuesto::Importe, Box<dyn Error>> {
    let (cantidad, unidad) = texto.split_once(':').ok_or_else(|| {
        format!("El tope «{texto}» no tiene la forma CANTIDAD:UNIDAD (p. ej. 20:creditos)")
    })?;
    let cantidad: u64 = cantidad
        .trim()
        .parse()
        .map_err(|_| format!("La cantidad del tope «{texto}» no es un entero no negativo"))?;
    if unidad.is_empty() || unidad.chars().any(|c| c.is_whitespace()) {
        return Err(format!("La unidad del tope «{texto}» está vacía o contiene espacios").into());
    }
    Ok(presupuesto::Importe {
        cantidad,
        unidad: unidad.to_string(),
    })
}

fn split_autorizacion(args: &[String]) -> Result<AutorizacionFlags, Box<dyn Error>> {
    let mut flags = AutorizacionFlags {
        tope: None,
        fecha: None,
        cliente: "cli".to_string(),
        proveedor: None,
        motivo: None,
        resultado: None,
        respuesta: None,
        positional: Vec::new(),
    };
    let mut i = 0;
    while i < args.len() {
        let arg = &args[i];
        let nombre = [
            "--tope",
            "--fecha",
            "--cliente",
            "--proveedor",
            "--motivo",
            "--resultado",
            "--respuesta",
        ]
        .iter()
        .find(|op| arg == **op || arg.starts_with(&format!("{op}=")));
        let Some(nombre) = nombre else {
            if arg.starts_with("--") {
                return Err(format!("Opción no reconocida: {arg}. Prueba saiakera help").into());
            }
            flags.positional.push(arg.clone());
            i += 1;
            continue;
        };
        let valor: String = if arg == *nombre {
            i += 1;
            let valor = args
                .get(i)
                .ok_or_else(|| format!("Falta el valor en {nombre}=..."))?;
            valor.clone()
        } else {
            let valor = arg.strip_prefix(&format!("{nombre}=")).unwrap_or("");
            if valor.is_empty() {
                return Err(format!("Falta el valor en {nombre}=...").into());
            }
            valor.to_string()
        };
        let destino = match *nombre {
            "--tope" => {
                if flags.tope.is_some() {
                    return Err("La opción --tope solo puede aparecer una vez".into());
                }
                flags.tope = Some(parse_tope_autorizacion(&valor)?);
                i += 1;
                continue;
            }
            "--fecha" => &mut flags.fecha,
            "--cliente" => {
                flags.cliente = valor;
                i += 1;
                continue;
            }
            "--proveedor" => &mut flags.proveedor,
            "--motivo" => &mut flags.motivo,
            "--resultado" => &mut flags.resultado,
            _ => &mut flags.respuesta,
        };
        if destino.is_some() {
            return Err(format!("La opción {nombre} solo puede aparecer una vez").into());
        }
        *destino = Some(valor);
        i += 1;
    }
    Ok(flags)
}

/// Respuesta programada del doble falso que declara la CLI en
/// `enviar --proveedor=`. Es un simulador local: la respuesta se
/// programa por bandera porque el proveedor vive en proceso y
/// ningún proceso CLI conserva estado del doble entre llamadas.
fn proveedor_programado(nombre: &str) -> Result<autorizacion::RespuestaProgramada, Box<dyn Error>> {
    match nombre {
        "ok" => Ok(autorizacion::RespuestaProgramada::Exito),
        "timeout" => Ok(autorizacion::RespuestaProgramada::TimeoutTrasEnvio),
        "rechazo" => Ok(autorizacion::RespuestaProgramada::RechazoAntesDeAceptar),
        otro => Err(format!("--proveedor={otro} no vale: usa ok, timeout o rechazo").into()),
    }
}

/// Respuesta tardía que `conciliar` aplica. El doble falso no
/// persiste entre procesos CLI, así que sin `--respuesta` se
/// re-deriva la que un doble recién creado genera para su primer
/// envío aceptado de esta operación (`fake-<operacion>-1`, el
/// esquema de `ProveedorFalso::registrar_envio`): es la misma
/// respuesta siempre, y conciliar dos veces es un no-op.
fn respuesta_autorizacion_cli(
    operacion_id: &str,
    respuesta: Option<&str>,
    resultado: Option<&str>,
) -> Result<autorizacion::RespuestaProveedor, Box<dyn Error>> {
    let resultado = match resultado.unwrap_or("confirmada") {
        "confirmada" => autorizacion::ResultadoProveedor::Confirmada,
        "rechazada" => autorizacion::ResultadoProveedor::Rechazada,
        otro => {
            return Err(format!("--resultado={otro} no vale: usa confirmada o rechazada").into());
        }
    };
    Ok(autorizacion::RespuestaProveedor {
        respuesta_id: respuesta
            .map(str::to_string)
            .unwrap_or_else(|| format!("fake-{operacion_id}-1")),
        operacion_id: operacion_id.to_string(),
        resultado,
    })
}

/// Códigos de autorización que son resultados del simulador (0 con
/// informe: el intento quedó registrado o el estado es el
/// declarado), no errores de ejecución. El resto —uso o entrada
/// inválida, operación inexistente, libro ilegible— sale como 1
/// con el error estructurado por stderr.
fn autorizacion_es_resultado(codigo: &str) -> bool {
    matches!(
        codigo,
        autorizacion::FONDOS_INSUFICIENTES
            | autorizacion::PERMISO_DENEGADO
            | autorizacion::VIGENCIA_EXPIRADA
            | autorizacion::ESTADO_INCIERTO
            | autorizacion::OPERACION_YA_CONFIRMADA
            | autorizacion::ESTADO_NO_ENVIABLE
    )
}

/// Abre el almacén de autorización de `directorio`. Con `--tope`
/// lo declara (y debe coincidir con el libro si ya existe, como
/// exige la API); sin él se lee el tope del libro existente, y si
/// no hay libro todavía se exige declararlo en `abrir`.
fn abrir_autorizacion(
    directorio: &Path,
    tope: Option<&presupuesto::Importe>,
) -> Result<autorizacion::AlmacenAutorizacion, Box<dyn Error>> {
    let tope = match tope {
        Some(tope) => tope.clone(),
        None => {
            let ruta = directorio.join(autorizacion::FICHERO_ESTADO);
            if !ruta.exists() {
                return Err(autorizacion::AutorizacionError {
                    code: autorizacion::INVALID_ARGUMENT,
                    message: format!(
                        "No hay libro de autorización en «{}»: créalo con \
                         `autorizacion abrir DIR --tope=CANT:UNIDAD`",
                        directorio.display()
                    ),
                    path: Some(ruta.display().to_string()),
                }
                .into());
            }
            let libro_bytes = leer_bytes_acotado(&ruta, MAX_INPUT_BYTES).map_err(|e| {
                autorizacion::AutorizacionError {
                    code: if e.code == INPUT_TOO_LARGE {
                        INPUT_TOO_LARGE
                    } else {
                        autorizacion::ALMACEN_INVALIDO
                    },
                    message: e.message,
                    path: Some(ruta.display().to_string()),
                }
            })?;
            let libro_texto =
                String::from_utf8(libro_bytes).map_err(|e| autorizacion::AutorizacionError {
                    code: autorizacion::ALMACEN_INVALIDO,
                    message: format!("El libro local no es texto UTF-8: {e}"),
                    path: Some(ruta.display().to_string()),
                })?;
            let libro: autorizacion::LibroSimulado =
                serde_json::from_str(&libro_texto).map_err(|e| {
                    autorizacion::AutorizacionError {
                        code: autorizacion::ALMACEN_INVALIDO,
                        message: format!("El libro local no cumple el contrato: {e}"),
                        path: Some(ruta.display().to_string()),
                    }
                })?;
            libro.tope
        }
    };
    Ok(autorizacion::AlmacenAutorizacion::abrir(
        directorio.to_path_buf(),
        tope,
    )?)
}

/// Publica por stdout el informe público (sin secretos: la cuenta
/// de destino solo viaja como huella opaca) con los campos extra
/// de la suboperación ya ejecutada o denegada.
fn emitir_autorizacion(
    almacen: &autorizacion::AlmacenAutorizacion,
    extras: serde_json::Value,
) -> Result<(), Box<dyn Error>> {
    let mut valor = serde_json::to_value(almacen.informe_publico()?)?;
    if let (serde_json::Value::Object(mapa), serde_json::Value::Object(extras)) =
        (&mut valor, extras)
    {
        for (clave, extra) in extras {
            mapa.insert(clave, extra);
        }
    }
    emit(&valor)
}

/// Esquema de la declaración del operador para `tramite ejecutar`
/// (SAI-036): un solo documento con las entradas ya tipadas de
/// `peticion`, `presupuesto` y `autorizacion` más los materiales
/// declarados, la guía y la procedencia de `recibida`. Las rutas
/// relativas se resuelven contra el directorio de la declaración
/// (como `entorno` y `montaje`).
const TRAMITE_DECLARACION_SCHEMA: &str = "saiakera.tramite-declaracion.v1";

/// Consultas máximas de poleo por llamada a `tramite ejecutar`
/// (SAI-036): un `pendiente:N` más allá de este tope queda en
/// `consultando_pendiente`, nunca en un éxito fingido.
const TRAMITE_MAX_CONSULTAS: u32 = 10;

/// Guía declarada del trámite: el clip y, si existe, su manifiesto
/// público. `recibida::GuideRef` no es un documento JSON (es un
/// par de rutas del módulo), así que la declaración lleva su
/// propia forma y la CLI la traduce.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct TramiteGuiaDeclarada {
    clip: PathBuf,
    #[serde(default)]
    manifest: Option<PathBuf>,
}

/// Procedencia declarada de la toma recibida, con la misma
/// salvedad que la guía: `recibida::DeclaredProvenance` no es un
/// documento JSON y la CLI traduce esta forma declarada.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct TramiteProcedenciaDeclarada {
    origin: String,
    declared_by: String,
}

/// Declaración del operador de un trámite (SAI-036). Reúne, sin
/// inventar semántica nueva, el catálogo y la solicitud de
/// `peticion`, la oferta y la comparación de `presupuesto`, los
/// materiales con su clasificación de estilo, el importe exacto
/// a reservar, la cuenta de destino como identificador opaco
/// (el informe solo publica su huella `opaca:<8hex>`), la ventana
/// de vigencia, el permiso de envío, la bandera de credenciales
/// declaradas (nunca su valor), la guía y el destino de la
/// recepción con su procedencia. `cliente_id` es opcional y por
/// defecto es `cli`, como en `autorizacion`.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct TramiteDeclaracion {
    schema: String,
    #[serde(default)]
    cliente_id: Option<String>,
    catalogo: peticion::CatalogoProveedor,
    solicitud: peticion::Solicitud,
    oferta: presupuesto::OfertaPresupuesto,
    comparacion: presupuesto::SolicitudComparacion,
    base_revision: String,
    materiales: Vec<tramite::MaterialDeclarado>,
    importe: presupuesto::Importe,
    cuenta_destino_id: String,
    vigencia: autorizacion::Vigencia,
    permiso_envio: bool,
    credenciales_declaradas: bool,
    guia: TramiteGuiaDeclarada,
    destino_recibida: PathBuf,
    procedencia: TramiteProcedenciaDeclarada,
}

/// Resuelve una ruta de la declaración contra su directorio: una
/// ruta absoluta se usa tal cual y una relativa cuelga del
/// directorio del fichero de declaración, como en `entorno`.
fn tramite_ruta_resuelta(base: &Path, ruta: &Path) -> PathBuf {
    if ruta.is_absolute() {
        ruta.to_path_buf()
    } else {
        base.join(ruta)
    }
}

/// Lee la declaración de `tramite ejecutar` y comprueba su
/// esquema, con el `TramiteError` estructurado (1) si el fichero
/// no se puede leer o no cumple el contrato.
fn tramite_leer_declaracion(ruta: &Path) -> Result<TramiteDeclaracion, tramite::TramiteError> {
    let bytes = leer_bytes_acotado(ruta, MAX_INPUT_BYTES).map_err(|e| tramite::TramiteError {
        code: if e.code == INPUT_TOO_LARGE {
            INPUT_TOO_LARGE
        } else {
            tramite::INVALID_ARGUMENT
        },
        message: e.message,
        path: Some(ruta.display().to_string()),
    })?;
    let texto = String::from_utf8(bytes).map_err(|e| tramite::TramiteError {
        code: tramite::INVALID_ARGUMENT,
        message: format!(
            "La declaración de trámite {} no es texto UTF-8: {e}",
            ruta.display()
        ),
        path: Some(ruta.display().to_string()),
    })?;
    let declaracion: TramiteDeclaracion =
        serde_json::from_str(&texto).map_err(|e| tramite::TramiteError {
            code: tramite::INVALID_ARGUMENT,
            message: format!(
                "La declaración de trámite {} no cumple el contrato: {e}",
                ruta.display()
            ),
            path: Some(ruta.display().to_string()),
        })?;
    if declaracion.schema != TRAMITE_DECLARACION_SCHEMA {
        return Err(tramite::TramiteError {
            code: tramite::INVALID_ARGUMENT,
            message: format!(
                "El esquema de la declaración es «{}», no «{TRAMITE_DECLARACION_SCHEMA}»",
                declaracion.schema
            ),
            path: Some(ruta.display().to_string()),
        });
    }
    Ok(declaracion)
}

/// Traduce la declaración a las entradas del trámite: la fecha
/// inyectada por la CLI (`--fecha` o la UTC real) manda en los
/// tres campos de fecha de la API y las rutas relativas de guía
/// y destino se resuelven contra el directorio de la declaración.
fn tramite_entradas(
    declaracion: TramiteDeclaracion,
    base: &Path,
    fecha: &str,
) -> tramite::EntradasTramite {
    tramite::EntradasTramite {
        cliente_id: declaracion.cliente_id.unwrap_or_else(|| "cli".to_string()),
        fecha: fecha.to_string(),
        catalogo: declaracion.catalogo,
        solicitud: declaracion.solicitud,
        fecha_referencia: fecha.to_string(),
        oferta: declaracion.oferta,
        comparacion: declaracion.comparacion,
        fecha_evaluacion: fecha.to_string(),
        base_revision: declaracion.base_revision,
        materiales: declaracion.materiales,
        importe: declaracion.importe,
        cuenta_destino_id: declaracion.cuenta_destino_id,
        vigencia: declaracion.vigencia,
        permiso_envio: declaracion.permiso_envio,
        credenciales_declaradas: declaracion.credenciales_declaradas,
        guia: recibida::GuideRef {
            clip: tramite_ruta_resuelta(base, &declaracion.guia.clip),
            manifest: declaracion
                .guia
                .manifest
                .as_ref()
                .map(|ruta| tramite_ruta_resuelta(base, ruta)),
        },
        destino_recibida: tramite_ruta_resuelta(base, &declaracion.destino_recibida),
        procedencia: recibida::DeclaredProvenance {
            origin: declaracion.procedencia.origin,
            declared_by: declaracion.procedencia.declared_by,
        },
    }
}

/// Banderas del comando `tramite` (SAI-036), ya separadas de los
/// posicionales. La primera posicional es la suboperación
/// (`ejecutar` o `estado`); el despacho admite en cada una solo
/// sus banderas ([`validar_banderas_tramite`]).
struct TramiteFlags {
    fecha: Option<String>,
    proveedor: Option<String>,
    tope: Option<presupuesto::Importe>,
    resultado: Option<PathBuf>,
    conciliar: bool,
    positional: Vec<String>,
}

fn split_tramite(args: &[String]) -> Result<TramiteFlags, Box<dyn Error>> {
    let mut flags = TramiteFlags {
        fecha: None,
        proveedor: None,
        tope: None,
        resultado: None,
        conciliar: false,
        positional: Vec::new(),
    };
    let mut i = 0;
    while i < args.len() {
        let arg = &args[i];
        if arg == "--conciliar" {
            if flags.conciliar {
                return Err("La opción --conciliar solo puede aparecer una vez".into());
            }
            flags.conciliar = true;
            i += 1;
            continue;
        }
        let nombre = ["--fecha", "--proveedor", "--tope", "--resultado"]
            .iter()
            .find(|op| arg == **op || arg.starts_with(&format!("{op}=")));
        let Some(nombre) = nombre else {
            if arg.starts_with("--") {
                return Err(format!("Opción no reconocida: {arg}. Prueba saiakera help").into());
            }
            flags.positional.push(arg.clone());
            i += 1;
            continue;
        };
        let valor: String = if arg == *nombre {
            i += 1;
            let valor = args
                .get(i)
                .ok_or_else(|| format!("Falta el valor en {nombre}=..."))?;
            valor.clone()
        } else {
            let valor = arg.strip_prefix(&format!("{nombre}=")).unwrap_or("");
            if valor.is_empty() {
                return Err(format!("Falta el valor en {nombre}=...").into());
            }
            valor.to_string()
        };
        match *nombre {
            "--tope" => {
                if flags.tope.is_some() {
                    return Err("La opción --tope solo puede aparecer una vez".into());
                }
                flags.tope = Some(parse_tope_autorizacion(&valor)?);
            }
            "--fecha" => {
                if flags.fecha.is_some() {
                    return Err("La opción --fecha solo puede aparecer una vez".into());
                }
                flags.fecha = Some(valor);
            }
            "--proveedor" => {
                if flags.proveedor.is_some() {
                    return Err("La opción --proveedor solo puede aparecer una vez".into());
                }
                flags.proveedor = Some(valor);
            }
            _ => {
                if flags.resultado.is_some() {
                    return Err("La opción --resultado solo puede aparecer una vez".into());
                }
                flags.resultado = Some(PathBuf::from(valor));
            }
        }
        i += 1;
    }
    Ok(flags)
}

/// Respuesta programada del simulador de transporte que declara
/// la CLI en `ejecutar --proveedor=` (SAI-036). Es un simulador
/// local en proceso: la respuesta se programa por bandera porque
/// ningún proceso CLI conserva su memoria entre llamadas (como
/// el doble de `autorizacion`). `pendiente` sin N son 2 consultas
/// hasta el resultado; `pendiente:N` pide N.
fn proveedor_tramite_programado(
    nombre: &str,
) -> Result<tramite::RespuestaProgramadaTransporte, Box<dyn Error>> {
    match nombre {
        "ok" => Ok(tramite::RespuestaProgramadaTransporte::ExitoInmediato),
        "timeout" => Ok(tramite::RespuestaProgramadaTransporte::TimeoutTrasAceptar),
        "rechazo" => Ok(tramite::RespuestaProgramadaTransporte::RechazoPrevio),
        "pendiente" => Ok(tramite::RespuestaProgramadaTransporte::Pendiente {
            consultas_hasta_listo: 2,
        }),
        otro => match otro.strip_prefix("pendiente:") {
            Some(n) => n
                .parse::<u32>()
                .map(
                    |consultas_hasta_listo| tramite::RespuestaProgramadaTransporte::Pendiente {
                        consultas_hasta_listo,
                    },
                )
                .map_err(|_| {
                    format!("--proveedor={otro} no vale: N debe ser un entero de consultas").into()
                }),
            None => Err(format!(
                "--proveedor={otro} no vale: usa ok, timeout, rechazo o pendiente[:N]"
            )
            .into()),
        },
    }
}

/// Banderas admitidas por suboperación de `tramite`: `estado`
/// solo lee el estado persistido y no admite ninguna bandera;
/// `ejecutar` admite todas las suyas.
fn validar_banderas_tramite(sub: &str, flags: &TramiteFlags) -> Result<(), Box<dyn Error>> {
    if sub == "estado" {
        for (nombre, presente) in [
            ("--fecha", flags.fecha.is_some()),
            ("--proveedor", flags.proveedor.is_some()),
            ("--tope", flags.tope.is_some()),
            ("--resultado", flags.resultado.is_some()),
            ("--conciliar", flags.conciliar),
        ] {
            if presente {
                return Err(format!(
                    "La opción {nombre} no aplica a tramite estado. Prueba saiakera help"
                )
                .into());
            }
        }
    }
    Ok(())
}

/// Banderas del comando `recibida` (SAI-034), ya separadas de los
/// posicionales. Cada suboperación admite solo las suyas
/// ([`validar_banderas_recibida`]), como `--validate` en `ciego`.
struct RecibidaFlags {
    procedencia_origen: Option<String>,
    procedencia_declara: Option<String>,
    guia_manifiesto: Option<PathBuf>,
    anotacion: Option<PathBuf>,
    clase: Option<String>,
    texto: Option<String>,
    motivo: Option<String>,
    positional: Vec<String>,
}

fn split_recibida(args: &[String]) -> Result<RecibidaFlags, Box<dyn Error>> {
    let mut flags = RecibidaFlags {
        procedencia_origen: None,
        procedencia_declara: None,
        guia_manifiesto: None,
        anotacion: None,
        clase: None,
        texto: None,
        motivo: None,
        positional: Vec::new(),
    };
    let mut i = 0;
    while i < args.len() {
        let arg = &args[i];
        let mut take_value = |name: &str| -> Result<String, Box<dyn Error>> {
            if let Some(value) = arg.strip_prefix(&format!("{name}=")) {
                if value.is_empty() {
                    return Err(format!("Falta el valor en {name}=VALOR").into());
                }
                return Ok(value.to_string());
            }
            i += 1;
            args.get(i)
                .cloned()
                .ok_or_else(|| format!("Falta el valor de {name}").into())
        };
        match arg.as_str() {
            _ if arg == "--procedencia-origen" || arg.starts_with("--procedencia-origen=") => {
                if flags.procedencia_origen.is_some() {
                    return Err("La opción --procedencia-origen solo puede aparecer una vez".into());
                }
                flags.procedencia_origen = Some(take_value("--procedencia-origen")?);
            }
            _ if arg == "--procedencia-declara" || arg.starts_with("--procedencia-declara=") => {
                if flags.procedencia_declara.is_some() {
                    return Err(
                        "La opción --procedencia-declara solo puede aparecer una vez".into(),
                    );
                }
                flags.procedencia_declara = Some(take_value("--procedencia-declara")?);
            }
            _ if arg == "--guia-manifiesto" || arg.starts_with("--guia-manifiesto=") => {
                if flags.guia_manifiesto.is_some() {
                    return Err("La opción --guia-manifiesto solo puede aparecer una vez".into());
                }
                flags.guia_manifiesto = Some(PathBuf::from(take_value("--guia-manifiesto")?));
            }
            _ if arg == "--anotacion" || arg.starts_with("--anotacion=") => {
                if flags.anotacion.is_some() {
                    return Err("La opción --anotacion solo puede aparecer una vez".into());
                }
                flags.anotacion = Some(PathBuf::from(take_value("--anotacion")?));
            }
            _ if arg == "--clase" || arg.starts_with("--clase=") => {
                if flags.clase.is_some() {
                    return Err("La opción --clase solo puede aparecer una vez".into());
                }
                flags.clase = Some(take_value("--clase")?);
            }
            _ if arg == "--texto" || arg.starts_with("--texto=") => {
                if flags.texto.is_some() {
                    return Err("La opción --texto solo puede aparecer una vez".into());
                }
                flags.texto = Some(take_value("--texto")?);
            }
            _ if arg == "--motivo" || arg.starts_with("--motivo=") => {
                if flags.motivo.is_some() {
                    return Err("La opción --motivo solo puede aparecer una vez".into());
                }
                flags.motivo = Some(take_value("--motivo")?);
            }
            _ if arg.starts_with("--") => {
                return Err(format!("Opción no reconocida: {arg}. Prueba saiakera help").into());
            }
            _ => flags.positional.push(arg.clone()),
        }
        i += 1;
    }
    Ok(flags)
}

/// Procedencia declarada de una toma importada por la CLI. Por
/// defecto nadie declara un origen concreto en silencio: el
/// origen dice que la CLI no lo conoce y quien declara es el
/// operador; `--procedencia-origen` y `--procedencia-declara`
/// sustituyen ambos valores. La API valida que no sean vacíos.
fn recibida_procedencia(flags: &RecibidaFlags) -> recibida::DeclaredProvenance {
    recibida::DeclaredProvenance {
        origin: flags
            .procedencia_origen
            .clone()
            .unwrap_or_else(|| "sin-origen-declarado (defecto de la CLI recibida)".to_string()),
        declared_by: flags
            .procedencia_declara
            .clone()
            .unwrap_or_else(|| "operador via CLI recibida".to_string()),
    }
}

/// Referencia a la guía de `recibida`: el MP4 pedido y su
/// manifiesto público, explícito con `--guia-manifiesto` o el
/// hermano `<guia>.manifest.json` que publica `guide` si existe.
fn recibida_guia(clip: &str, manifiesto: Option<&PathBuf>) -> recibida::GuideRef {
    let clip = PathBuf::from(clip);
    let manifest = manifiesto.cloned().or_else(|| {
        let sibling = match clip.file_stem() {
            Some(stem) => clip.with_file_name(format!("{}.manifest.json", stem.to_string_lossy())),
            None => clip.with_extension("manifest.json"),
        };
        sibling.exists().then_some(sibling)
    });
    recibida::GuideRef { clip, manifest }
}

/// Banderas admitidas por suboperación de `recibida`: las ajenas
/// se rechazan como en `ciego --validate`, y `clasificar` exige
/// `--clase` (la taxonomía la valida el módulo). El resto de
/// valores por defecto se resuelven al despachar.
fn validar_banderas_recibida(sub: &str, flags: &RecibidaFlags) -> Result<(), Box<dyn Error>> {
    let sobra = |nombre: &str| -> Box<dyn Error> {
        format!("La opción {nombre} no aplica a recibida {sub}. Prueba saiakera help").into()
    };
    match sub {
        "importar" => {
            if flags.anotacion.is_some() {
                return Err(sobra("--anotacion"));
            }
            if flags.clase.is_some() {
                return Err(sobra("--clase"));
            }
            if flags.texto.is_some() {
                return Err(sobra("--texto"));
            }
            if flags.motivo.is_some() {
                return Err(sobra("--motivo"));
            }
        }
        "comparar" => {
            if flags.procedencia_origen.is_some() {
                return Err(sobra("--procedencia-origen"));
            }
            if flags.procedencia_declara.is_some() {
                return Err(sobra("--procedencia-declara"));
            }
            if flags.clase.is_some() {
                return Err(sobra("--clase"));
            }
            if flags.texto.is_some() {
                return Err(sobra("--texto"));
            }
            if flags.motivo.is_some() {
                return Err(sobra("--motivo"));
            }
        }
        "clasificar" => {
            if flags.procedencia_origen.is_some() {
                return Err(sobra("--procedencia-origen"));
            }
            if flags.procedencia_declara.is_some() {
                return Err(sobra("--procedencia-declara"));
            }
            if flags.anotacion.is_some() {
                return Err(sobra("--anotacion"));
            }
            if flags.motivo.is_some() {
                return Err(sobra("--motivo"));
            }
            if flags.clase.is_none() {
                return Err("recibida clasificar exige --clase=CLASE. Prueba saiakera help".into());
            }
        }
        "rechazar" => {
            if flags.procedencia_origen.is_some() {
                return Err(sobra("--procedencia-origen"));
            }
            if flags.procedencia_declara.is_some() {
                return Err(sobra("--procedencia-declara"));
            }
            if flags.anotacion.is_some() {
                return Err(sobra("--anotacion"));
            }
            if flags.clase.is_some() {
                return Err(sobra("--clase"));
            }
            if flags.texto.is_some() {
                return Err(sobra("--texto"));
            }
        }
        "visor" => {
            if flags.procedencia_origen.is_some() {
                return Err(sobra("--procedencia-origen"));
            }
            if flags.procedencia_declara.is_some() {
                return Err(sobra("--procedencia-declara"));
            }
            if flags.anotacion.is_some() {
                return Err(sobra("--anotacion"));
            }
            if flags.clase.is_some() {
                return Err(sobra("--clase"));
            }
            if flags.texto.is_some() {
                return Err(sobra("--texto"));
            }
            if flags.motivo.is_some() {
                return Err(sobra("--motivo"));
            }
        }
        "previo" => {
            if flags.procedencia_origen.is_some() {
                return Err(sobra("--procedencia-origen"));
            }
            if flags.procedencia_declara.is_some() {
                return Err(sobra("--procedencia-declara"));
            }
            if flags.guia_manifiesto.is_some() {
                return Err(sobra("--guia-manifiesto"));
            }
            if flags.anotacion.is_some() {
                return Err(sobra("--anotacion"));
            }
            if flags.clase.is_some() {
                return Err(sobra("--clase"));
            }
            if flags.texto.is_some() {
                return Err(sobra("--texto"));
            }
            if flags.motivo.is_some() {
                return Err(sobra("--motivo"));
            }
        }
        _ => {
            return Err(format!(
                "Suboperación de recibida desconocida: {sub}. Prueba saiakera help"
            )
            .into());
        }
    }
    Ok(())
}

/// Esquema de la declaración del operador para `montaje construir`.
const MONTAJE_DECLARACION_SCHEMA: &str = "saiakera.montaje-declaracion.v1";

/// Declaración del operador de un montaje inicial (SAI-035): el
/// identificador, la tasa y la geometría del montaje, sus segmentos
/// en orden con la fuente aprobada de cada uno y, si lo hay, el
/// sonido lateral con sus marcas. Los intervalos no se declaran:
/// salen de contar los fotogramas decodificados de cada fuente, en
/// orden, como exige `build_manifest`; declarar duraciones sería
/// declarar el `nb_frames` del contenedor, no medir.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct MontajeDeclaracion {
    schema: String,
    id: String,
    fps_num: u32,
    fps_den: u32,
    width: u32,
    height: u32,
    segments: Vec<MontajeDeclaracionSegmento>,
    #[serde(default)]
    sound: Option<MontajeDeclaracionSonido>,
}

/// Una fuente declarada, por clase. `guia` y `local` apuntan a un
/// clip aprobado (`path`; la guía además declara su `identity`);
/// `recibida` apunta al directorio del registro (`record`), del que
/// salen identidad y huella verificadas, nunca declaradas a mano.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct MontajeDeclaracionSegmento {
    shot: String,
    kind: String,
    #[serde(default)]
    path: Option<String>,
    #[serde(default)]
    identity: Option<String>,
    #[serde(default)]
    record: Option<String>,
}

/// El sonido lateral declarado: pista y marcas del reloj del
/// montaje. La pista solo se lee; al exportar se copia como
/// hermano, nunca muxada dentro del MP4.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct MontajeDeclaracionSonido {
    path: String,
    #[serde(default)]
    marks: Vec<u32>,
}

/// Banderas del comando `montaje` (SAI-035), ya separadas de los
/// posicionales. Cada suboperación admite solo las suyas
/// ([`validar_banderas_montaje`]), como en `recibida`.
struct MontajeFlags {
    kind: Option<String>,
    identity: Option<String>,
    normalizar: Option<String>,
    declared_by: Option<String>,
    motivo: Option<String>,
    positional: Vec<String>,
}

fn split_montaje(args: &[String]) -> Result<MontajeFlags, Box<dyn Error>> {
    let mut flags = MontajeFlags {
        kind: None,
        identity: None,
        normalizar: None,
        declared_by: None,
        motivo: None,
        positional: Vec::new(),
    };
    let mut i = 0;
    while i < args.len() {
        let arg = &args[i];
        let mut take_value = |name: &str| -> Result<String, Box<dyn Error>> {
            if let Some(value) = arg.strip_prefix(&format!("{name}=")) {
                if value.is_empty() {
                    return Err(format!("Falta el valor en {name}=VALOR").into());
                }
                return Ok(value.to_string());
            }
            i += 1;
            args.get(i)
                .cloned()
                .ok_or_else(|| format!("Falta el valor de {name}").into())
        };
        match arg.as_str() {
            _ if arg == "--kind" || arg.starts_with("--kind=") => {
                if flags.kind.is_some() {
                    return Err("La opción --kind solo puede aparecer una vez".into());
                }
                flags.kind = Some(take_value("--kind")?);
            }
            _ if arg == "--identity" || arg.starts_with("--identity=") => {
                if flags.identity.is_some() {
                    return Err("La opción --identity solo puede aparecer una vez".into());
                }
                flags.identity = Some(take_value("--identity")?);
            }
            _ if arg == "--normalizar" || arg.starts_with("--normalizar=") => {
                if flags.normalizar.is_some() {
                    return Err("La opción --normalizar solo puede aparecer una vez".into());
                }
                flags.normalizar = Some(take_value("--normalizar")?);
            }
            _ if arg == "--declared-by" || arg.starts_with("--declared-by=") => {
                if flags.declared_by.is_some() {
                    return Err("La opción --declared-by solo puede aparecer una vez".into());
                }
                flags.declared_by = Some(take_value("--declared-by")?);
            }
            _ if arg == "--motivo" || arg.starts_with("--motivo=") => {
                if flags.motivo.is_some() {
                    return Err("La opción --motivo solo puede aparecer una vez".into());
                }
                flags.motivo = Some(take_value("--motivo")?);
            }
            _ if arg.starts_with("--") => {
                return Err(format!("Opción no reconocida: {arg}. Prueba saiakera help").into());
            }
            _ => flags.positional.push(arg.clone()),
        }
        i += 1;
    }
    Ok(flags)
}

/// Banderas admitidas por suboperación de `montaje`: las ajenas se
/// rechazan como en `recibida`. Solo `sustituir` admite banderas:
/// `--kind` elige qué es FUENTE (clip local por defecto, clip de
/// guía con `--identity`, o directorio de registro `recibida`), y
/// la decisión de normalización llega completa o no llega:
/// `--normalizar` exige `--declared-by` y `--motivo`, y ninguno de
/// los dos tiene sentido sin ella.
fn validar_banderas_montaje(sub: &str, flags: &MontajeFlags) -> Result<(), Box<dyn Error>> {
    let sobra = |nombre: &str| -> Box<dyn Error> {
        format!("La opción {nombre} no aplica a montaje {sub}. Prueba saiakera help").into()
    };
    match sub {
        "construir" | "revertir" | "uniones" | "exportar" => {
            if flags.kind.is_some() {
                return Err(sobra("--kind"));
            }
            if flags.identity.is_some() {
                return Err(sobra("--identity"));
            }
            if flags.normalizar.is_some() {
                return Err(sobra("--normalizar"));
            }
            if flags.declared_by.is_some() {
                return Err(sobra("--declared-by"));
            }
            if flags.motivo.is_some() {
                return Err(sobra("--motivo"));
            }
        }
        "sustituir" => {
            match flags.kind.as_deref() {
                None | Some("local") => {
                    if flags.identity.is_some() {
                        return Err("La opción --identity solo aplica con --kind=guia en \
                             montaje sustituir. Prueba saiakera help"
                            .into());
                    }
                }
                Some("guia") => {
                    if flags.identity.is_none() {
                        return Err("montaje sustituir con --kind=guia exige --identity=ID. \
                             Prueba saiakera help"
                            .into());
                    }
                }
                Some("recibida") => {
                    if flags.identity.is_some() {
                        return Err("La opción --identity no aplica con --kind=recibida: \
                             la identidad sale del registro. Prueba saiakera help"
                            .into());
                    }
                }
                Some(otra) => {
                    return Err(format!(
                        "--kind debe ser local, guia o recibida, no `{otra}`. \
                         Prueba saiakera help"
                    )
                    .into());
                }
            }
            if flags.normalizar.is_some() {
                if flags.declared_by.is_none() {
                    return Err("montaje sustituir con --normalizar exige \
                         --declared-by=QUIEN. Prueba saiakera help"
                        .into());
                }
                if flags.motivo.is_none() {
                    return Err("montaje sustituir con --normalizar exige --motivo=TEXTO. \
                         Prueba saiakera help"
                        .into());
                }
            } else {
                if flags.declared_by.is_some() {
                    return Err(sobra("--declared-by"));
                }
                if flags.motivo.is_some() {
                    return Err(sobra("--motivo"));
                }
            }
        }
        _ => {
            return Err(format!(
                "Suboperación de montaje desconocida: {sub}. Prueba saiakera help"
            )
            .into());
        }
    }
    Ok(())
}

/// Las banderas de `--normalizar` (lista separada por comas) como
/// terna del módulo: remuestrear la tasa, escalar/recortar la
/// geometría, ajustar la duración. Un nombre desconocido o vacío
/// se rechaza nombrándolo: una decisión incompleta no se adivina.
fn montaje_banderas_normalizacion(valor: &str) -> Result<(bool, bool, bool), Box<dyn Error>> {
    let mut flags = (false, false, false);
    for token in valor.split(',') {
        match token.trim() {
            "remuestrear_tasa" => flags.0 = true,
            "escalar_recortar_geometria" => flags.1 = true,
            "ajustar_duracion" => flags.2 = true,
            otro => {
                return Err(format!(
                    "Bandera de normalización desconocida: `{otro}`. Vale: \
                     remuestrear_tasa, escalar_recortar_geometria, ajustar_duracion. \
                     Prueba saiakera help"
                )
                .into());
            }
        }
    }
    Ok(flags)
}

/// Lee la declaración del operador de `montaje construir` y
/// comprueba su esquema antes de medir nada.
fn montaje_leer_declaracion(ruta: &Path) -> Result<MontajeDeclaracion, Box<dyn Error>> {
    let bytes = leer_bytes(ruta)?;
    let declaracion: MontajeDeclaracion = serde_json::from_slice(&bytes).map_err(|e| {
        EntradaError::en(
            INVALID_INPUT,
            format!(
                "La declaración {} no cumple el contrato: {e}",
                ruta.display()
            ),
            ruta.display().to_string(),
        )
    })?;
    if declaracion.schema != MONTAJE_DECLARACION_SCHEMA {
        return Err(format!(
            "La declaración {} declara el esquema {:?}, no {MONTAJE_DECLARACION_SCHEMA:?}",
            ruta.display(),
            declaracion.schema
        )
        .into());
    }
    Ok(declaracion)
}

/// La fuente aprobada de un segmento declarado, resolviendo su
/// ruta contra el directorio de la declaración (como `glb`): la
/// declaración y sus clips pueden vivir juntos y el comando
/// ejecutarse desde otro directorio. Los campos ajenos a la clase
/// se rechazan en vez de ignorarse en silencio.
fn montaje_fuente_declarada(
    base: &Path,
    seg: &MontajeDeclaracionSegmento,
) -> Result<modulos::montaje::ApprovedSource, Box<dyn Error>> {
    let exige_sin = |campo: Option<&str>, nombre: &str, kind: &str| -> Result<(), Box<dyn Error>> {
        if campo.is_some() {
            return Err(format!(
                "El segmento {} ({kind}) no admite `{nombre}` en la declaración",
                seg.shot
            )
            .into());
        }
        Ok(())
    };
    let exige_path = |path: &Option<String>| -> Result<String, Box<dyn Error>> {
        path.clone().ok_or_else(|| {
            format!("El segmento {} exige `path` en la declaración", seg.shot).into()
        })
    };
    match seg.kind.as_str() {
        "local" => {
            exige_sin(seg.identity.as_deref(), "identity", "local")?;
            exige_sin(seg.record.as_deref(), "record", "local")?;
            Ok(modulos::montaje::ApprovedSource::local_clip(
                base.join(exige_path(&seg.path)?),
            ))
        }
        "guia" => {
            exige_sin(seg.record.as_deref(), "record", "guia")?;
            let identity = seg.identity.clone().ok_or_else(|| -> Box<dyn Error> {
                format!(
                    "El segmento {} (guia) exige `identity` en la declaración",
                    seg.shot
                )
                .into()
            })?;
            Ok(modulos::montaje::ApprovedSource::guide_clip(
                base.join(exige_path(&seg.path)?),
                identity,
            )?)
        }
        "recibida" => {
            exige_sin(seg.path.as_deref(), "path", "recibida")?;
            exige_sin(seg.identity.as_deref(), "identity", "recibida")?;
            let record = seg.record.clone().ok_or_else(|| -> Box<dyn Error> {
                format!(
                    "El segmento {} (recibida) exige `record` en la declaración",
                    seg.shot
                )
                .into()
            })?;
            Ok(modulos::montaje::ApprovedSource::from_received_record(
                &base.join(record),
            )?)
        }
        otra => Err(format!(
            "El segmento {} declara la clase `{otra}`; vale guia, local o recibida",
            seg.shot
        )
        .into()),
    }
}

/// La fuente aprobada de `montaje sustituir`: FUENTE es el clip
/// (local, o de guía con `--kind=guia --identity=ID`) o el
/// directorio del registro `recibida` según `--kind` (local por
/// defecto; `validar_banderas_montaje` ya exigió `--identity` con
/// `guia` y rechazó las combinaciones ajenas).
fn montaje_fuente_sustituir(
    fuente: &str,
    flags: &MontajeFlags,
) -> Result<modulos::montaje::ApprovedSource, Box<dyn Error>> {
    match flags.kind.as_deref() {
        None | Some("local") => Ok(modulos::montaje::ApprovedSource::local_clip(fuente)),
        Some("guia") => {
            let identity = flags
                .identity
                .as_deref()
                .ok_or("montaje sustituir con --kind=guia exige --identity=ID")?;
            Ok(modulos::montaje::ApprovedSource::guide_clip(
                fuente, identity,
            )?)
        }
        Some("recibida") => Ok(modulos::montaje::ApprovedSource::from_received_record(
            Path::new(fuente),
        )?),
        Some(otra) => Err(format!("--kind debe ser local, guia o recibida, no `{otra}`").into()),
    }
}

/// Esquema de la declaración del operador para `entorno componer`.
const ENTORNO_DECLARACION_SCHEMA: &str = "saiakera.entorno-declaracion.v1";

/// Fuente declarada de una composición (SAI-030): clip, procedencia
/// y licencia/permiso opcional como datos del material. Sin
/// `license` (o con permiso solo local) la composición local puede
/// existir marcada interna, pero la exportación externa se niega:
/// ningún defecto de la CLI autoriza en silencio y
/// `permite_uso_externo` solo vale explícito en esta declaración.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct EntornoFuenteDeclarada {
    path: String,
    origin: String,
    declared_by: String,
    #[serde(default)]
    license: Option<modulos::entorno::License>,
}

/// Propuesta de correspondencia por tiempo más cercano: la CLI
/// genera la tabla con `TemporalCorrespondence::nearest` y la pasa
/// declarada al módulo, que la valida igual que una tabla escrita
/// a mano. Sin correspondencia (declarada o propuesta) ante tasas
/// distintas el módulo rechaza: nada se remuestrea en silencio.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct EntornoNearestDeclarada {
    declared_by: String,
    reason: String,
    output_frames: u32,
}

/// Declaración del operador de una composición de entorno
/// (SAI-030): la fuente registrada con procedencia y licencia, la
/// máscara y el fondo proporcionados por fichero, la tasa de
/// salida opcional y, solo si hace falta, la correspondencia
/// temporal explícita —tabla declarada o propuesta por tiempo más
/// cercano, nunca ambas—. Las rutas relativas se resuelven contra
/// el directorio de la declaración (como `montaje` y `glb`).
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct EntornoDeclaracion {
    schema: String,
    source: EntornoFuenteDeclarada,
    mask: String,
    background: String,
    #[serde(default)]
    output_fps_num: Option<u32>,
    #[serde(default)]
    output_fps_den: Option<u32>,
    #[serde(default)]
    correspondence: Option<modulos::entorno::TemporalCorrespondence>,
    #[serde(default)]
    correspondence_nearest: Option<EntornoNearestDeclarada>,
}

/// Banderas del comando `entorno` (SAI-030), ya separadas de los
/// posicionales. Solo `componer` admite `--fps`
/// ([`validar_banderas_entorno`]), como en `montaje`.
struct EntornoFlags {
    fps: Option<(u32, u32)>,
    positional: Vec<String>,
}

fn entorno_parse_fps(valor: &str) -> Result<(u32, u32), Box<dyn Error>> {
    let (num, den) = valor
        .split_once('/')
        .ok_or_else(|| format!("--fps debe tener la forma NUM/DEN, no `{valor}`"))?;
    let num: u32 = num
        .trim()
        .parse()
        .map_err(|_| format!("--fps debe ser NUM/DEN con enteros positivos, no `{valor}`"))?;
    let den: u32 = den
        .trim()
        .parse()
        .map_err(|_| format!("--fps debe ser NUM/DEN con enteros positivos, no `{valor}`"))?;
    if num == 0 || den == 0 {
        return Err(format!("--fps debe ser una tasa positiva NUM/DEN, no `{valor}`").into());
    }
    Ok((num, den))
}

fn split_entorno(args: &[String]) -> Result<EntornoFlags, Box<dyn Error>> {
    let mut flags = EntornoFlags {
        fps: None,
        positional: Vec::new(),
    };
    let mut i = 0;
    while i < args.len() {
        let arg = &args[i];
        let mut take_value = |name: &str| -> Result<String, Box<dyn Error>> {
            if let Some(value) = arg.strip_prefix(&format!("{name}=")) {
                if value.is_empty() {
                    return Err(format!("Falta el valor en {name}=VALOR").into());
                }
                return Ok(value.to_string());
            }
            i += 1;
            args.get(i)
                .cloned()
                .ok_or_else(|| format!("Falta el valor de {name}").into())
        };
        match arg.as_str() {
            _ if arg == "--fps" || arg.starts_with("--fps=") => {
                if flags.fps.is_some() {
                    return Err("La opción --fps solo puede aparecer una vez".into());
                }
                flags.fps = Some(entorno_parse_fps(&take_value("--fps")?)?);
            }
            _ if arg.starts_with("--") => {
                return Err(format!("Opción no reconocida: {arg}. Prueba saiakera help").into());
            }
            _ => flags.positional.push(arg.clone()),
        }
        i += 1;
    }
    Ok(flags)
}

/// Banderas admitidas por suboperación de `entorno`: solo
/// `componer` admite `--fps` (tasa de salida); en `exportar` sobra.
fn validar_banderas_entorno(sub: &str, flags: &EntornoFlags) -> Result<(), Box<dyn Error>> {
    match sub {
        "componer" => Ok(()),
        "exportar" => {
            if flags.fps.is_some() {
                return Err("La opción --fps no aplica a entorno exportar. \
                     Prueba saiakera help"
                    .into());
            }
            Ok(())
        }
        _ => {
            Err(format!("Suboperación de entorno desconocida: {sub}. Prueba saiakera help").into())
        }
    }
}

/// Lee la declaración del operador de `entorno componer` y
/// comprueba su esquema antes de medir nada.
fn entorno_leer_declaracion(ruta: &Path) -> Result<EntornoDeclaracion, Box<dyn Error>> {
    let bytes = leer_bytes(ruta)?;
    let declaracion: EntornoDeclaracion = serde_json::from_slice(&bytes).map_err(|e| {
        EntradaError::en(
            INVALID_INPUT,
            format!(
                "La declaración {} no cumple el contrato: {e}",
                ruta.display()
            ),
            ruta.display().to_string(),
        )
    })?;
    if declaracion.schema != ENTORNO_DECLARACION_SCHEMA {
        return Err(format!(
            "La declaración {} declara el esquema {:?}, no {ENTORNO_DECLARACION_SCHEMA:?}",
            ruta.display(),
            declaracion.schema
        )
        .into());
    }
    Ok(declaracion)
}

/// El material registrado de la declaración, resolviendo la ruta
/// del clip contra el directorio de la declaración. La validación
/// de procedencia/licencia no vacías es del módulo.
fn entorno_material(
    base: &Path,
    fuente: &EntornoFuenteDeclarada,
) -> Result<modulos::entorno::Material, Box<dyn Error>> {
    Ok(modulos::entorno::Material::new(
        base.join(&fuente.path),
        modulos::entorno::Provenance {
            origin: fuente.origin.clone(),
            declared_by: fuente.declared_by.clone(),
        },
        fuente.license.clone(),
    )?)
}

/// Tasa de salida de la composición: manda `--fps`; sin él, la
/// declarada en `output_fps_num`/`output_fps_den` (ambos o
/// ninguno); sin ninguno, la tasa medida de la fuente. Un solo
/// componente declarado o una tasa nula se rechazan nombrándola.
fn entorno_fps_salida(
    declaracion: &EntornoDeclaracion,
    bandera: Option<(u32, u32)>,
    fuente: (u32, u32),
) -> Result<(u32, u32), Box<dyn Error>> {
    if let Some(fps) = bandera {
        return Ok(fps);
    }
    match (declaracion.output_fps_num, declaracion.output_fps_den) {
        (Some(num), Some(den)) => {
            if num == 0 || den == 0 {
                return Err("La tasa de salida declarada debe ser positiva \
                     (output_fps_num/output_fps_den)"
                    .into());
            }
            Ok((num, den))
        }
        (None, None) => {
            if fuente.0 == 0 || fuente.1 == 0 {
                return Err("Sin --fps ni tasa declarada hace falta medir la fuente".into());
            }
            Ok(fuente)
        }
        _ => Err(
            "La declaración trae solo uno de output_fps_num/output_fps_den: \
             declara ambos o ninguno. Prueba saiakera help"
                .into(),
        ),
    }
}

/// Tasa y fotogramas contados de un clip para proponer la tabla
/// por tiempo más cercano: la sonda externa cuenta decodificando
/// (`nb_read_frames` bajo `-count_frames`), nunca el `nb_frames`
/// declarado por el contenedor. La tabla propuesta la valida el
/// módulo contra sus propios conteos antes de componer.
fn entorno_medida_para_nearest(ruta: &Path) -> Result<((u32, u32), u32), Box<dyn Error>> {
    let out = std::process::Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-select_streams",
            "v:0",
            "-count_frames",
            "-show_entries",
            "stream=avg_frame_rate,r_frame_rate,nb_read_frames",
            "-of",
            "json",
        ])
        .arg(ruta)
        .output()
        .map_err(|e| {
            format!(
                "No se puede lanzar la sonda externa sobre {}: {e}",
                ruta.display()
            )
        })?;
    if !out.status.success() {
        return Err(format!(
            "La sonda externa no pudo medir {} para la correspondencia por tiempo más cercano",
            ruta.display()
        )
        .into());
    }
    let value: serde_json::Value = serde_json::from_slice(&out.stdout).map_err(|e| {
        format!(
            "La sonda devolvió una medida ilegible sobre {}: {e}",
            ruta.display()
        )
    })?;
    let stream = value
        .get("streams")
        .and_then(serde_json::Value::as_array)
        .and_then(|v| v.first())
        .cloned()
        .unwrap_or(serde_json::Value::Null);
    let rate_text = ["avg_frame_rate", "r_frame_rate"]
        .iter()
        .find_map(|key| stream.get(*key).and_then(serde_json::Value::as_str))
        .unwrap_or("");
    let rate = rate_text
        .split_once('/')
        .and_then(|(num, den)| {
            let num: u32 = num.trim().parse().ok()?;
            let den: u32 = den.trim().parse().ok()?;
            (num > 0 && den > 0).then_some((num, den))
        })
        .ok_or_else(|| {
            format!(
                "{} no declara una tasa de fotogramas utilizable para la correspondencia",
                ruta.display()
            )
        })?;
    let frames = stream
        .get("nb_read_frames")
        .and_then(|v| {
            v.as_u64()
                .and_then(|n| u32::try_from(n).ok())
                .or_else(|| v.as_str().and_then(|t| t.trim().parse().ok()))
        })
        .filter(|n| *n > 0)
        .ok_or_else(|| {
            format!(
                "{} no declara fotogramas contados utilizables para la correspondencia",
                ruta.display()
            )
        })?;
    Ok((rate, frames))
}

/// La correspondencia a pasar al módulo: la tabla declarada tal
/// cual, o la propuesta por tiempo más cercano ya generada con su
/// declarante y motivo (la validación fina sigue siendo del
/// módulo). Ambas formas a la vez se rechazan; ninguna devuelve
/// `None` y ante tasas distintas el módulo exigirá la suya.
#[allow(clippy::too_many_arguments)]
fn entorno_correspondencia(
    declaracion: &EntornoDeclaracion,
    salida: (u32, u32),
    fuente: &Path,
    mascara: &Path,
    fondo: &Path,
) -> Result<Option<modulos::entorno::TemporalCorrespondence>, Box<dyn Error>> {
    if declaracion.correspondence.is_some() && declaracion.correspondence_nearest.is_some() {
        return Err(
            "La declaración trae correspondence y correspondence_nearest \
             a la vez: declara solo una forma de correspondencia"
                .into(),
        );
    }
    if let Some(tabla) = &declaracion.correspondence {
        return Ok(Some(tabla.clone()));
    }
    if let Some(nearest) = &declaracion.correspondence_nearest {
        let (tasa_fuente, frames_fuente) = entorno_medida_para_nearest(fuente)?;
        let (tasa_mascara, frames_mascara) = entorno_medida_para_nearest(mascara)?;
        let (tasa_fondo, frames_fondo) = entorno_medida_para_nearest(fondo)?;
        let tabla = modulos::entorno::TemporalCorrespondence::nearest(
            nearest.declared_by.clone(),
            nearest.reason.clone(),
            salida.0,
            salida.1,
            nearest.output_frames,
            tasa_fuente.0,
            tasa_fuente.1,
            frames_fuente,
            tasa_mascara.0,
            tasa_mascara.1,
            frames_mascara,
            tasa_fondo.0,
            tasa_fondo.1,
            frames_fondo,
        )?;
        return Ok(Some(tabla));
    }
    Ok(None)
}

/// Reconstruye el informe de composición desde su JSON lateral
/// (`<compuesto>.entorno.json`) para `exportar`: el esquema debe
/// ser el de composición y cada campo se lee con su tipo, sin
/// inventar ninguno. La ruta del compuesto se rehace junto al
/// informe desde `output_file_name` —el informe no guarda rutas
/// de máquina—, y la autorización la vuelve a decidir el módulo
/// desde la licencia registrada, no desde este fichero.
fn entorno_cargar_informe(
    ruta: &Path,
) -> Result<modulos::entorno::CompositionReport, Box<dyn Error>> {
    use modulos::entorno as ent;
    let bytes = leer_bytes(ruta)?;
    let value: serde_json::Value = serde_json::from_slice(&bytes).map_err(|e| {
        EntradaError::en(
            INVALID_INPUT,
            format!("El informe {} no es JSON válido: {e}", ruta.display()),
            ruta.display().to_string(),
        )
    })?;
    let objeto = value.as_object().ok_or_else(|| -> Box<dyn Error> {
        format!(
            "El informe {} no es un objeto JSON de composición",
            ruta.display()
        )
        .into()
    })?;
    let texto = |campo: &str| -> Result<String, Box<dyn Error>> {
        objeto
            .get(campo)
            .and_then(serde_json::Value::as_str)
            .map(str::to_string)
            .ok_or_else(|| {
                format!(
                    "El informe {} no declara `{campo}` como texto",
                    ruta.display()
                )
                .into()
            })
    };
    let entero = |campo: &str| -> Result<u32, Box<dyn Error>> {
        objeto
            .get(campo)
            .and_then(serde_json::Value::as_u64)
            .and_then(|n| u32::try_from(n).ok())
            .ok_or_else(|| {
                format!(
                    "El informe {} no declara `{campo}` como entero",
                    ruta.display()
                )
                .into()
            })
    };
    let logico = |campo: &str| -> Result<bool, Box<dyn Error>> {
        objeto
            .get(campo)
            .and_then(serde_json::Value::as_bool)
            .ok_or_else(|| {
                format!(
                    "El informe {} no declara `{campo}` como lógico",
                    ruta.display()
                )
                .into()
            })
    };
    let extrae = |campo: &str| -> Result<serde_json::Value, Box<dyn Error>> {
        objeto
            .get(campo)
            .cloned()
            .ok_or_else(|| format!("El informe {} no declara `{campo}`", ruta.display()).into())
    };
    if texto("schema")? != ent::COMPOSITION_SCHEMA {
        return Err(format!(
            "El informe {} no es un informe de composición {}",
            ruta.display(),
            ent::COMPOSITION_SCHEMA
        )
        .into());
    }
    if texto("classification")? != ent::LOCAL_CLASSIFICATION {
        return Err(format!(
            "El informe {} no declara la clasificación interna de composición",
            ruta.display()
        )
        .into());
    }
    let output_file_name = texto("output_file_name")?;
    let base = ruta
        .parent()
        .map_or_else(|| Path::new(".").to_path_buf(), Path::to_path_buf);
    let output_path = base.join(&output_file_name);
    Ok(ent::CompositionReport {
        schema: ent::COMPOSITION_SCHEMA,
        classification: ent::LOCAL_CLASSIFICATION,
        external_export_authorized: logico("external_export_authorized")?,
        source: serde_json::from_value(extrae("source")?).map_err(|e| {
            format!(
                "El campo `source` del informe {} no cumple su contrato: {e}",
                ruta.display()
            )
        })?,
        source_blake3_before: texto("source_blake3_before")?,
        source_blake3_after: texto("source_blake3_after")?,
        original_intact: logico("original_intact")?,
        mask: serde_json::from_value(extrae("mask")?).map_err(|e| {
            format!(
                "El campo `mask` del informe {} no cumple su contrato: {e}",
                ruta.display()
            )
        })?,
        background: serde_json::from_value(extrae("background")?).map_err(|e| {
            format!(
                "El campo `background` del informe {} no cumple su contrato: {e}",
                ruta.display()
            )
        })?,
        width: entero("width")?,
        height: entero("height")?,
        output_fps_num: entero("output_fps_num")?,
        output_fps_den: entero("output_fps_den")?,
        output_codec_name: texto("output_codec_name")?,
        output_file_name,
        output_blake3: texto("output_blake3")?,
        sidecar_file_name: texto("sidecar_file_name")?,
        correspondence: serde_json::from_value(extrae("correspondence")?).map_err(|e| {
            format!(
                "El campo `correspondence` del informe {} no cumple su contrato: {e}",
                ruta.display()
            )
        })?,
        verification: serde_json::from_value(extrae("verification")?).map_err(|e| {
            format!(
                "El campo `verification` del informe {} no cumple su contrato: {e}",
                ruta.display()
            )
        })?,
        output_path,
    })
}

/// Fecha UTC de hoy en forma `AAAA-MM-DD`, para la vigencia del
/// catálogo cuando `peticion` va sin `--fecha`: la CLI inyecta la
/// pared una sola vez, como el reloj del paquete ciego.
fn hoy_utc_aaaa_mm_dd() -> String {
    ahora_utc_iso8601()[..10].to_string()
}

fn run() -> Result<bool, Box<dyn Error>> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let command = args.first().map_or("help", String::as_str);
    if command == "schema" {
        emit(json!({
            "brief": schemars::schema_for!(Brief),
            "patch": schemars::schema_for!(Patch),
            "diagnose": schemars::schema_for!(diagnose::Report),
            "diagnose_error": schemars::schema_for!(diagnose::ErrorResponse),
            "film": schemars::schema_for!(film::Film),
            "film_patch": schemars::schema_for!(film::FilmPatch),
            "repair_report": schemars::schema_for!(film::RepairReport),
            "check_report": schemars::schema_for!(film::CheckReport),
            "package_manifest": schemars::schema_for!(package::PackageManifest),
            "take": schemars::schema_for!(tomas::TakeRecord),
            "selection": schemars::schema_for!(tomas::Selection),
            "accept_report": schemars::schema_for!(tomas::AcceptReport),
            "takes_report": schemars::schema_for!(tomas::TakesReport),
            "selection_report": schemars::schema_for!(tomas::SelectionReport),
            "modulos": schemars::schema_for!(modulos::Ensamblaje),
            "estilo_declaracion": schemars::schema_for!(estilo::Declaracion),
            "estilo_manifest": schemars::schema_for!(estilo::ManifiestoEstilo),
            "peticion_catalogo": schemars::schema_for!(peticion::CatalogoProveedor),
            "peticion_solicitud": schemars::schema_for!(peticion::Solicitud),
            "peticion_plan": schemars::schema_for!(peticion::PlanPeticion),
            "presupuesto_oferta": schemars::schema_for!(presupuesto::OfertaPresupuesto),
            "presupuesto_solicitud": schemars::schema_for!(presupuesto::SolicitudComparacion),
            "presupuesto_informe": schemars::schema_for!(presupuesto::InformeComparacion),
            "autorizacion_intencion": schemars::schema_for!(autorizacion::IdentidadIntencion),
            "autorizacion_libro": schemars::schema_for!(autorizacion::LibroSimulado),
            "autorizacion_informe": schemars::schema_for!(autorizacion::InformePublico),
            "tramite_informe": schemars::schema_for!(tramite::InformeTramite),
            "tramite_estado": schemars::schema_for!(tramite::EstadoPersistido),
            "director_note": schemars::schema_for!(DirectorNote),
            "recorded_proposals": schemars::schema_for!(RecordedProposals),
            "note_report": schemars::schema_for!(NoteReport),
        }))?;
        return Ok(true);
    }
    if command == "mcp" {
        // SAI-021: superficie MCP local por stdio, solo con --features mcp;
        // sin la feature el comando se rechaza y la CLI v1 no cambia.
        #[cfg(feature = "mcp")]
        {
            let config = mcp::Config::parse(&args[1..])?;
            mcp::run_stdio(&config)?;
            return Ok(true);
        }
        #[cfg(not(feature = "mcp"))]
        {
            return Err(
                "El comando mcp requiere compilar con --features mcp (SAI-021); sin la feature la CLI habitual no cambia"
                    .into(),
            );
        }
    }
    if matches!(command, "help" | "--help" | "-h") {
        println!(
            "saiakera schema | mcp --root DIR [--scene REL] [--film REL] [--store DIR] (solo con --features mcp; superficie MCP local por stdio) | inspect ESCENA [--cache[=DIR]] | plan ESCENA [--cache[=DIR]] | check ESCENA PARCHE [--cache[=DIR]] | diagnose ESCENA [PARCHE] [F] | still ESCENA F [PARCHE] | rgb ESCENA [PARCHE] | lab ESCENA INFORME.html | lab --compare ANTES.json DESPUES.json INFORME.html | film ESCENA | frame ESCENA F | repair PELICULA PLANO FINES | check-film PELICULA PARCHE PLANO FINES | accept PELICULA PARCHE PLANO FINES [--store[=DIR]] | takes PELICULA [--store[=DIR]] | open-take PELICULA TOMA [--store[=DIR]] | select PELICULA TOMA|--original [--store[=DIR]] | guide ESCENA DESTINO.mp4 [PARCHE] [--sonido] [--marcas=RUTA] | sonido PELICULA DESTINO.wav [--marcas=RUTA] | modulos ESCENA [--preview RUTA] [--move ID=DX,DY,DZ] [--vista=neutra|noche-azul] [--niebla=0..1] [--ambar=R,G,B] [--semilla=N] [--instante=S] [--agua-simple] [--legibilidad] [--fotograma=N] [--ensayo DESTINO.mp4] | note PELICULA NOTA [--recorded=R] [--budget=N] | glb SUJETO.json [--vista=detallada|simplificada] [--at=SEGUNDOS [--clip=N]] | ciego construir ENSAYO.json DESTINO [--corte=N] [--vista=neutra|noche-azul] | ciego resto ENSAYO.json CUSTODIA.mp4 [--corte=N] [--vista=neutra|noche-azul] | ciego respuesta PAQUETE TEXTO.txt [--instante=TEXTO] [--procedencia-kind=humano|sintetico] [--procedencia-desc=TEXTO] | ciego entregar PAQUETE CUSTODIA.mp4 | ciego comparar PAQUETE TEXTO.txt [--instante=TEXTO] [--procedencia-kind=humano|sintetico] [--procedencia-desc=TEXTO] | ciego --validate PAQUETE | estilo preview ENSAYO DECLARACION INFORME.html [--corte=N] | estilo adjuntar ENSAYO DECLARACION MANIFIESTO.json [--corte=N] | estilo comparar ANTES.json DESPUES.json | peticion CATALOGO.json SOLICITUD.json [--fecha=AAAA-MM-DD] | recibida importar GUIA.mp4 RECIBIDA.mp4 REGISTRO_DIR [--procedencia-origen=TEXTO] [--procedencia-declara=TEXTO] [--guia-manifiesto=RUTA] | recibida comparar GUIA.mp4 REGISTRO_DIR|RECIBIDA.mp4 [--anotacion=FICHERO] [--guia-manifiesto=RUTA] | recibida clasificar REGISTRO_DIR GUIA.mp4 --clase=CLASE [--texto=TEXTO] [--guia-manifiesto=RUTA] | recibida rechazar REGISTRO_DIR GUIA.mp4 [--motivo=TEXTO] [--guia-manifiesto=RUTA] | recibida visor REGISTRO_DIR GUIA.mp4 INFORME.html [--guia-manifiesto=RUTA] | recibida previo REGISTRO_DIR | montaje construir DECLARACION.json MANIFIESTO.json | montaje sustituir MANIFIESTO.json PLANO FUENTE NUEVO.json [--kind=local|guia|recibida [--identity=ID]] [--normalizar=remuestrear_tasa,escalar_recortar_geometria,ajustar_duracion --declared-by=QUIEN --motivo=TEXTO] | montaje revertir MANIFIESTO.json NUEVO.json | montaje uniones MANIFIESTO.json EXPORTADO.mp4 PLANO | montaje exportar MANIFIESTO.json DESTINO.mp4 | presupuesto OFERTA.json SOLICITUD.json [--fecha=AAAA-MM-DD] | presupuesto --simulada SOLICITUD.json [--fecha=AAAA-MM-DD] | autorizacion abrir DIR --tope=CANT:UNIDAD | autorizacion autorizar DIR INTENCION.json | autorizacion enviar DIR OPERACION [--proveedor=ok|timeout|rechazo] | autorizacion conciliar DIR OPERACION [--resultado=confirmada|rechazada] [--respuesta=ID] | autorizacion cancelar DIR OPERACION --motivo=CODIGO | autorizacion estado DIR [--tope=CANT:UNIDAD] [--fecha=AAAA-MM-DD] [--cliente=ID] | tramite ejecutar TRAMITE_DIR LIBRO_DIR DECLARACION.json --resultado=RESULTADO.mp4 [--proveedor=ok|timeout|rechazo|pendiente[:N]] [--conciliar] [--tope=CANT:UNIDAD] [--fecha=AAAA-MM-DD] | tramite estado TRAMITE_DIR | entorno componer DECLARACION.json DESTINO.mp4 [--fps=NUM/DEN] | entorno exportar INFORME.json DESTINO.mp4\n--cache activa la caché local de medidas en inspect, plan y check; sin valor usa .saiakera-cache en el directorio actual y sin la opción no hay caché. diagnose y film no la admiten en este incremento.\n--store fija el almacén local de tomas de accept, takes, open-take y select; sin valor usa .saiakera-takes en el directorio actual. accept vuelve durable una propuesta ya comprobada con check-film (0 si se guarda o si ya estaba guardada, 1 si se rechaza sin tocar el almacén); el documento original nunca se escribe. open-take devuelve 0 solo si la comprobación guardada se reproduce, y 2 si ya no.\nnote PELICULA NOTA [--recorded=R] [--budget=N] transforma una nota del director en datos y devuelve opciones acotadas verificadas con check-film (0 si hay opciones o una propuesta registrada pasa, 2 si no hay opciones, si la nota exige mover el instante bloqueado —pide una decisión editorial sin emitir parche— o si el bucle se detiene por repetición o presupuesto, 1 si la nota o las respuestas no cumplen el contrato). --recorded repite propuestas registradas de un fichero local, sin red ni agente; la película nunca se escribe.\nsonido PELICULA DESTINO.wav [--marcas=RUTA] publica una pista guía WAV PCM s16le a 48 kHz estéreo con un pulso de 20 ms en cada marca; sin --marcas las marcas son los cortes (inicios de plano salvo el primero) y con --marcas mandan los fotogramas del reloj de montaje de un JSON [576, 720] o {{\"marks\": [576, 720]}}, validados contra la duración. El onset de cada fotograma es round-half-even exacto (sin flotantes ni acumulación) de fotograma*48000*tasa inversa: a 24 fps, F576→1152000 y F720→1440000. guide admite [--sonido] [--marcas=RUTA] y publica además <guía>.sound.wav junto al MP4, nunca muxado dentro (un AAC desplazaría el onset); sin --sonido la guía es la de siempre, sin audio ni pista, y --marcas sin --sonido se rechaza.\nlab --compare ANTES.json DESPUES.json INFORME.html compara dos revisiones del mismo montaje, escribe la hoja en un destino nuevo (nunca sobrescribe uno existente) y publica el informe JSON de la comparación por stdout; devuelve 0 si la hoja se generó, aunque las revisiones comparadas tengan fallos, y 1 si el uso es incorrecto, falta una entrada o el destino ya existe. Sin --compare, lab ESCENA INFORME.html conserva su comportamiento habitual.\npackage PELICULA PLANO DESTINO [--toma ID | --original] [--store[=DIR]] [--expected-revision=R] [--sonido] [--marcas=RUTA] | package PELICULA PLANO DESTINO FINES --patch PARCHE [--expected-revision=R] | package --validate DIR [--expected-revision=R]\npackage escribe un paquete local nuevo (nunca sobrescribe un destino existente) con la guía del montaje efectivo, tres imágenes clave reales del intervalo del plano, las mediciones y un manifiesto versionado (saiakera.package.v1) con película, revisión, plano, toma, frecuencia, intervalo, cámara, permisos de uso, procedencia sin rutas de máquina y huella Blake3 de cada fichero; el audio va como canal lateral opcional con --sonido y se declara presente o ausente con motivo, igual que los mapas. Con --toma el paquete se declara aprobada solo si la toma del almacén se reproduce; --original, --patch (una propuesta comprobada con check-film, sin aceptar) y el modo por defecto sin toma seleccionada se declaran ensayo, nunca aprobada. --expected-revision, si no coincide con la revisión del paquete, rechaza la creación o la validación; sin ella, la validación declara la vigencia sin verificar (freshness unverified). package --validate DIR no necesita la película: sobre el paquete ya movido comprueba el manifiesto, que ninguna ruta salga del paquete y que todas las huellas coinciden (0 si es válido, incluido unverified; 2 si hay un problema de integridad o la revisión esperada no coincide; 1 si el manifiesto no se puede leer).\nglb SUJETO.json [--vista=detallada|simplificada] [--at=SEGUNDOS [--clip=N]] mide un sujeto declarado (caja o GLB local autocontenido) y publica su medida por stdout (0 si la medida se emite; 1 si el uso, la declaración o el recurso no son válidos, con un error que nombra al sujeto y sin medida parcial). Sin --vista la medida es la detallada, la natural de un sujeto GLB (importa el recurso con el presupuesto por defecto, acotado antes de medir); --vista=simplificada mide la caja de reserva sin leer el .glb, con la misma pose y una sola primitiva. Un sujeto caja mide igual en ambas vistas. La ruta del .glb declarada en el JSON se resuelve relativa al directorio del fichero de declaración (una ruta absoluta se usa tal cual): declaración y recurso pueden vivir juntos en el mismo directorio y el comando ejecutarse desde otro. La medida detallada conserva la ruta declarada e identifica el recurso por su huella blake3 del contenido: sustituir los bytes con el mismo nombre cambia la huella. Con --at=SEGUNDOS (o --at SEGUNDOS) el comando muestrea la pose articulada de un sujeto GLB y publica por stdout la medida posada como JSON con campos measure, clip, time, marker y joint_positions (0 si se emite; 1 con el GlbError estructurado y stdout vacío si el muestreo se rechaza, sin medida parcial): subconjunto LINEAR y STEP sobre translation/rotation/scale, tolerancia declarada 1e-4 m; CUBICSPLINE, la ruta weights, un canal duplicado o un nodo Matrix animado fallan al muestrear ese clip nombrando recurso y canal. Sin --clip, --at=0 certifica la pose de reposo (clip nulo) y --at mayor que 0 muestrea el primer clip declarado (índice 0), con error si el recurso no declara clips; --clip=N pide ese índice y falla si no existe. --vista=simplificada no admite --at y --clip sin --at también se rechaza; sin --at el comportamiento es el habitual de SAI-026. La silueta rasterizada del recurso sigue fuera de este comando (NOT_RUN).\nciego ejecuta el protocolo ciego (SAI-017) sobre la API de modulos::ciego y publica el informe JSON por stdout (0 éxito; 1 uso incorrecto, entrada inválida o error del protocolo —con su código estable response_required, response_exists, revelation_already_delivered, cut_not_aligned, destination_exists… en el JSON de error—; 2 solo en --validate con valid:false). construir ENSAYO DESTINO escribe un paquete nuevo (nunca sobrescribe) con la primera proyección hasta el corte —por defecto 576, la frontera F576 de El paso (último fotograma F575); otro ensayo pide --corte alineado con su montaje—, las preguntas neutras y el manifiesto neutro; resto ENSAYO CUSTODIA.mp4 genera el resto en custodia fuera del paquete; respuesta PAQUETE TEXTO.txt guarda la respuesta libre sellada con la hora real UTC que inyecta la CLI (la API nunca lee el reloj del sistema) y es inmutable; entregar PAQUETE CUSTODIA.mp4 copia proyeccion02.mp4 al paquete y sella la entrega, pero sin respuesta previa falla con response_required y no copia nada; comparar PAQUETE TEXTO.txt guarda la hipótesis posterior tras ver el resto; --validate PAQUETE no admite suboperación ni banderas y comprueba integridad y orden de sellos. --vista elige la apariencia de codificación (neutra por defecto, sin efectos; noche-azul con los defectos de modulos). La procedencia por defecto es sintetico con descripción de demo de la CLI: nadie se declara humano en silencio, humano solo si se pasa --procedencia-kind=humano explícito. La sesión ciega real la ejecuta después una persona sin contexto sobre el paquete verificado; este comando no ejerce de espectador.\nestilo asigna aspecto visual declarado sin adelantar la revelación (SAI-029) y publica el informe JSON por stdout (0 éxito; 1 uso incorrecto, declaración inválida o guardia anti-spoiler —con su código estable en el JSON de error—). La declaración (saiakera.estilo.v1) lleva un catálogo de imágenes locales con ruta relativa, procedencia declarada, rol (estilo|escena|sujeto), instante declarado en el reloj del montaje si se declara, clasificación (reveladora|no_reveladora; sin declarar queda sin clasificar y marcada para revisión, nunca inferida del nombre de fichero), elementos que debe conservar, y asignaciones a plano, rango de planos o intervalo de fotogramas. El corte por defecto es 576, la frontera F576 de El paso (la misma regla que ciego: frontera exacta de plano; otro ensayo pide --corte alineado). preview ENSAYO DECLARACION INFORME.html escribe en destino nuevo una hoja autónoma lado a lado —guía, muestra real del fotograma central del plano dibujada con su cámara, a la izquierda e imagen de estilo elegida a la derecha, con ID, huella de contenido, procedencia, rol, alcance temporal resuelto y elementos a conservar— marcando POSTERIOR A LA REVELACIÓN toda referencia cuyo instante declarado cae en o tras el corte o declarada reveladora, y REQUIERE REVISIÓN toda sin clasificar; preview no adjunta nada. adjuntar ENSAYO DECLARACION MANIFIESTO.json materializa el manifiesto de estilo (saiakera.estilo-manifest.v1, destino nuevo, sin rutas absolutas) con una toma por plano: huella de cámara intacta al sustituir y huella de toma que incluye las referencias (contenido, rol, clasificación, estado y conservar); si una referencia posterior a la revelación se asigna a un destino que empieza antes del corte, la adjunta se rechaza con spoiler_attachment nombrando referencia y destino y no se publica manifiesto. comparar ANTES.json DESPUES.json marca para re-revisión solo las tomas cuya huella cambió y sus uniones pertinentes (como lab --compare), declarando qué cámaras permanecen intactas; sustituir es publicar otra declaración y otro manifiesto sin tocar ensayo, imágenes ni mediciones originales.\npeticion CATALOGO.json SOLICITUD.json [--fecha=AAAA-MM-DD] prepara localmente (SAI-031) el plan de una petición contra el catálogo declarado y publica el PlanPeticion JSON por stdout: 0 si el plan se emite, incluidos los veredictos incompatible y sin_verificar como resultado —son datos del plan, no errores de ejecución—; 1 si el uso o la entrada no son válidos (ficheros ilegibles, JSON roto, catálogo o solicitud que no cumplen su contrato, fecha mal formada); nunca 2. La solicitud lleva modo (texto_a_video, imagen_a_video, referencia o edicion), fuente declarada por fotogramas y ritmo racional, resolución objetivo, referencias de movimiento y de aspecto con rol (estilo, escena o sujeto) en campos separados, fotogramas inicial y final pedidos, controles exigidos y política fraccionaria; el catálogo es un documento fechable y sustituible con límites por modo. El plan declara veredicto con motivos, pérdidas de control nombradas, ajuste fraccionario con números antes y después, división ofrecida si la combinación única no cabe y presupuesto en unidades de la operación. --fecha fija la fecha de evaluación de la vigencia del catálogo en forma AAAA-MM-DD; sin ella, la fecha UTC real de la CLI. La preparación es local y sin red: el plan declara siempre efectos con cero cargas y cero generaciones. NOT_RUN: la compatibilidad real con HappyWan no se verifica —el único catálogo ejercitado es el sintético fechado happywan-ref-2026-12— y un catálogo desconocido o fuera de vigencia nunca se anuncia compatible.\nrecibida importa, compara, clasifica y rechaza una toma recibida (SAI-034) y publica el informe JSON por stdout: 0 si la operación se ejecuta —en comparar, un primer desvío localizado o el estado pendiente_inspeccion sin anotación son resultados del informe, no errores de ejecución, y jamás un aprobado heredado—; 1 si el uso o la entrada no son válidos, con el código estable del módulo en el JSON de error; nunca 2. importar GUIA.mp4 RECIBIDA.mp4 REGISTRO_DIR copia el clip a un registro nuevo (nunca sobrescribe un destino existente) con identidad y huella propias, la guía enlazada y la procedencia declarada (--procedencia-origen/--procedencia-declara; por defecto la CLI declara «sin-origen-declarado (defecto de la CLI recibida)» y «operador via CLI recibida»: nadie declara un origen concreto en silencio), y medidas contadas decodificando, nunca del nb_frames declarado. comparar GUIA.mp4 REGISTRO_DIR [--anotacion=FICHERO] verifica ambas huellas y localiza el primer desvío en ambas escalas (huella gris 48x27, umbral 1.0 y margen de resincronización 0.20 declarados en cada informe); con un fichero .mp4 suelto en lugar del registro compara sin procedencia declarada. clasificar REGISTRO_DIR GUIA.mp4 --clase=desfase_temporal|sujeto_ausente|sujeto_duplicado|camara_distinta|otro [--texto=TEXTO] y rechazar REGISTRO_DIR GUIA.mp4 [--motivo=TEXTO] (por defecto «rechazo registrado via CLI recibida») recomputan la comparación del registro y escriben solo el registro local (clasificacion.json o rechazo.json con efecto sin_generacion): ningún camino genera una toma nueva. visor REGISTRO_DIR GUIA.mp4 INFORME.html escribe en destino nuevo el visor autónomo lado a lado en el primer desvío, con los instantes adyacentes y la vuelta a la toma anterior; previo REGISTRO_DIR devuelve la guía enlazada por identidad sin mutar nada. La guía se identifica por su MP4 y, si existe junto a él, su manifiesto público <guia>.manifest.json, o el pedido con --guia-manifiesto. NOT_RUN: la pulsación real del visor no la ejerce este comando y no hay detector universal más allá del material sintético demostrado.\npresupuesto OFERTA.json SOLICITUD.json [--fecha=AAAA-MM-DD] | presupuesto --simulada SOLICITUD.json [--fecha=AAAA-MM-DD] compara localmente (SAI-032) el coste de «borrador + sustitución parcial» frente a «pasada completa» sobre una oferta declarada y publica el InformeComparacion JSON por stdout: 0 siempre que el informe se emite —oferta inválida por identidad o caducidad, línea sin cotizar y exceso de límite son datos del informe, no errores de ejecución—; 1 si el uso o la entrada no son válidos (ficheros ilegibles, JSON roto, contrato incumplido, unidades mezcladas, fecha mal formada), con el PresupuestoError estructurado (code y path) en el JSON de error; nunca 2. La solicitud declara trabajo, secuencia y plano a sustituir, identidad actual a cotejar, gasto previo y reservado con unidad exacta, límite total opcional y escenario elegido; el informe desglosa gasto previo, reservado y máximo adicional por escenario, advierte cuando las calidades finales difieren y, si el límite no alcanza, muestra el exceso exacto con una alternativa local. --simulada usa la oferta simulada de referencia empaquetada sin fichero de oferta; sin --simulada la oferta se lee del fichero local indicado, tal cual fue importada. --fecha fija la fecha de evaluación de la vigencia en forma AAAA-MM-DD; sin ella, la fecha UTC real de la CLI. Todos los importes son cotizaciones simuladas o importadas, jamás cargos: el informe declara siempre naturaleza «cotizacion» y ninguna línea sin cotizar vale cero. La comparación es local y sin red: ningún importe se contrasta con cuentas ni tarifas reales. NOT_RUN: ninguna consulta a proveedores; los valores simulados son datos de prueba, no tarifas.\nmontaje construye el manifiesto de un montaje local, sustituye un único plano y recupera el anterior (SAI-035) sobre la API de modulos::montaje, y publica el informe JSON por stdout: 0 si la operación se ejecuta; 1 si el uso o la entrada no son válidos o el módulo rechaza —una fuente incompatible sin decisión de normalización completa se rechaza con el código normalization_required nombrando cada choque (tasa, geometría o duración, con ambos valores) y no publica manifiesto nuevo—; nunca 2. construir DECLARACION MANIFIESTO mide cada fuente declarada contando fotogramas decodificados (nunca el nb_frames declarado) y publica el manifiesto nuevo (saiakera.montaje.v1): la declaración lleva schema saiakera.montaje-declaracion.v1, id, fps_num/fps_den, width/height, los segmentos en orden con su fuente —kind guia con path e identity, kind local con path, o kind recibida con record, el directorio del registro de recibida— y un sound opcional {{path, marks}}; las rutas relativas se resuelven contra el directorio de la declaración y los intervalos salen del conteo, contiguos desde 0. sustituir MANIFIESTO PLANO FUENTE NUEVO publica la versión siguiente con el plano cambiado y las demás fuentes intactas: FUENTE es un clip local por defecto, un clip de guía con --kind=guia --identity=ID, o el registro recibida con --kind=recibida; si la fuente choca en tasa, geometría o duración, exige la decisión completa --normalizar=remuestrear_tasa,escalar_recortar_geometria,ajustar_duracion (solo las banderas que cubran cada choque) con --declared-by y --motivo, y la decisión queda registrada con sus números. revertir MANIFIESTO NUEVO publica una versión nueva con el contenido del manifiesto anterior enlazado, verificando su huella. uniones MANIFIESTO EXPORTADO PLANO revisa las uniones del plano en la exportación con el comparador de recibida (huellas 48x27 y umbral declarados en cada informe). exportar MANIFIESTO DESTINO.mp4 publica el MP4 nuevo, verificado contando antes de publicar, y su informe lateral DESTINO.montaje-export.json con reutilizado/recodificado y motivo por segmento; el sonido lateral, si el manifiesto lo tiene, se copia como hermano y nunca se muxa. Ningún destino se sobrescribe y ninguna fuente se escribe. Alcance: cortes directos, sin transiciones (NOT_RUN: el render real de El paso no se ejercita por este comando; la maqueta sintética de las pruebas basta para el cableado).\nautorizacion es el simulador local persistente de autorización, reserva, envío, conciliación y cancelación (SAI-033) sobre la API de autorizacion, y publica el informe público JSON por stdout: 0 si la operación se ejecuta —fondos_insuficientes, permiso_denegado, vigencia_expirada, estado_incierto, operacion_ya_confirmada y estado_no_enviable son resultados con su código en el informe (codigo y mensaje junto a las denegaciones registradas), no errores de ejecución—; 1 si el uso o la entrada no son válidos (suboperación o banderas que no aplican, --tope sin la forma CANTIDAD:UNIDAD, fichero de intención ilegible o fuera de contrato, operación inexistente, libro ilegible o tope distinto del declarado), con el AutorizacionError estructurado (code, message, path) en el JSON de error por stderr; nunca 2. SIN envío real ni red en ningún caso: el proveedor es el doble falso en proceso (ProveedorFalso) y la respuesta se programa por proceso CLI con --proveedor=ok|timeout|rechazo (sin la bandera, ok); conciliar aplica la respuesta tardía de ese doble —sin --respuesta se re-deriva fake-<operacion>-1, la de su primer envío aceptado, y repetirla es un no-op—. abrir DIR --tope=CANT:UNIDAD crea el libro (autorizacion.json en el directorio declarado) o lo abre si el tope coincide; el resto de suboperaciones lee el tope del libro existente si no se pasa --tope, y sin libro exigen abrir primero. autorizar DIR INTENCION.json reserva el importe de la intención exacta declarada (trabajo, base_revision espejada como dato, identidad cotizada de presupuesto, hashes de material, importe, cuenta opaca y vigencia; el permiso de envío va en la intención y no entra en la identidad): repetir la intención activa devuelve la misma operación (creada:false) y un cambio de intención del mismo trabajo invalida la reserva anterior. cancelar exige --motivo=CODIGO explícito y solo libera desde reservada; la incierta se deniega (estado_incierto): se concilia, no se libera por silencio. --fecha=AAAA-MM-DD fija la fecha de evaluación de la vigencia; sin ella manda la fecha UTC real de la CLI (la API nunca lee el reloj). --cliente=ID declara quién ejecuta (defecto: cli). El informe nunca contiene secretos: la cuenta de destino sale solo como huella opaca:<8hex> y los motivos libres de cancelación no salen; ningún secreto va a stdout ni a los errores. NOT_RUN: ninguna garantía sobre proveedores reales ni respuestas inciertas reales —el doble es un simulador en proceso—; concurrencia serial en proceso sin lock multiproceso (cada operación relee el libro, pero dos procesos CLI simultáneos no se excluyen).\ntramite ejecuta por CLI el trámite completo de una generación autorizada (SAI-036) sobre la API de tramite y publica el InformeTramite JSON por stdout: 0 si el recorrido se ejecuta —incluidas las detenciones nombradas (preparación no compatible, presupuesto inválido, guardián de estilo, autorización denegada, cortafuegos de envío sin permiso o sin credenciales declaradas, rechazo previo del adaptador y caída tras el envío), que son datos del informe con su fase y motivo_detenido, como las denegaciones de autorizacion—; 1 si el uso o la entrada no son válidos (declaración ilegible o fuera de contrato, --proveedor desconocido, libro sin tope, trámite ya existente en el directorio), con el TramiteError estructurado (code, message, path) en el JSON de error por stderr; nunca 2. SIN red ni adaptador real en ningún caso: el transporte es SimuladorTransporte en proceso, programado por proceso con --proveedor=ok|timeout|rechazo|pendiente[:N] (sin la bandera, ok; pendiente sin N son 2 consultas), y el material que el simulador entrega al consultar se declara con --resultado=RUTA.mp4. ejecutar TRAMITE_DIR LIBRO_DIR DECLARACION.json corre en un solo proceso el recorrido entero —preparación contra el catálogo, presupuesto contra la oferta, autorización sobre el libro de autorizacion de LIBRO_DIR (con --tope=CANT:UNIDAD si el libro aún no existe), envío del sobre al simulador, consulta, recepción de la toma y comparación con la guía— porque las entradas declaradas y la memoria del simulador viven solo en proceso; con --conciliar, si el envío quedó incierto (timeout tras aceptar), la CLI aplica en el mismo proceso la conciliación explícita y completa la recepción sin reenviar jamás. estado TRAMITE_DIR reabre el estado persistido (tramite.json) y publica su informe sin mutar nada. La declaración (saiakera.tramite-declaracion.v1) lleva el catálogo y la solicitud de peticion, la oferta y la comparación de presupuesto, los materiales declarados con su clasificación frente a la revelación, el importe exacto a reservar, la cuenta de destino como identificador opaco, la vigencia, el permiso de envío, la bandera de credenciales declaradas (nunca su valor), la guía con su manifiesto opcional y el destino de la recepción con su procedencia; las rutas relativas se resuelven contra el directorio de la declaración. --fecha=AAAA-MM-DD fija la fecha inyectada del trámite (defecto: la UTC real de la CLI; la API nunca lee el reloj). El informe declara siempre naturaleza_ejecucion contrato_simulado, capacidad_remota sin_verificar y adaptador_es_simulador, y la cuenta de destino sale solo como huella opaca:<8hex>: ningún importe es un cargo y ningún secreto va a stdout ni a los errores. NOT_RUN: la capacidad remota queda sin verificar por construcción —no existe adaptador real— y la memoria del simulador no sobrevive a un proceso nuevo, así que tras un reinicio una consulta no encuentra el trabajo y el trámite se detiene sin reenviar en lugar de fingir recuperación; la certificación externa de la API no se expone por este comando.\nentorno reemplaza el entorno conservando el interior (SAI-030) sobre la API de modulos::entorno y publica el informe JSON por stdout: 0 si la operación se ejecuta; 1 si el uso o la declaración no son válidos o el módulo rechaza —mask_duration_mismatch, mask_geometry_mismatch, mask_misaligned, temporal_correspondence_required, invalid_correspondence, destination_exists, external_export_not_authorized… con su código estable en el JSON de error y sin fichero de salida—; nunca 2. componer DECLARACION.json DESTINO.mp4 [--fps=NUM/DEN] publica el clip compuesto sin pérdida y su informe lateral <destino>.entorno.json: la declaración (saiakera.entorno-declaracion.v1) lleva source {{path, origin, declared_by, license opcional {{license, permite_uso_externo, declared_by}}}}, mask, background, output_fps_num/output_fps_den opcionales (ambos o ninguno; sin ellos ni --fps manda la tasa medida de la fuente) y correspondence —tabla declarada {{declared_by, reason, output_fps_num, output_fps_den, entries}}— o correspondence_nearest {{declared_by, reason, output_frames}}, que la CLI genera por tiempo más cercano y pasa declarada al módulo para que la valide; nunca las dos formas a la vez y jamás se remuestrea sin correspondencia. Las rutas relativas de source, mask y background se resuelven contra el directorio de la declaración. Sin licencia registrada la composición local puede hacerse marcada interna, pero exportar se niega: ningún defecto autoriza en silencio y permite_uso_externo solo vale explícito en la declaración. exportar INFORME.json DESTINO.mp4 lee el informe lateral de una composición y, solo si la licencia registrada autoriza el uso externo, copia el compuesto verificado a un destino nuevo citando procedencia y licencia en su informe <destino>.entorno-export.json; sin autorización no crea ni el clip ni su informe. Alcance solo-vídeo: la máscara la proporciona el operador (gris ≥128 es interior conservado), sin segmentación automática ni biometría, y ninguna pista de audio se lee ni se conserva (NOT_RUN audio). Ninguna fuente se abre en escritura y ningún destino se sobrescribe."
        );
        return Ok(true);
    }
    if command == "film" {
        if args.len() != 2 {
            return Err("Comando o número de argumentos incorrecto. Prueba saiakera help".into());
        }
        let f = film::load(&args[1])?;
        emit(&f.report()?)?;
        return Ok(true);
    }
    if command == "guide" {
        let (sound, marks, pos) = split_sound(&args[1..], true)?;
        if !(2..=3).contains(&pos.len()) {
            return Err("Comando o número de argumentos incorrecto. Prueba saiakera help".into());
        }
        if marks.is_some() && !sound {
            return Err(
                "--marcas solo tiene efecto con --sonido en guide; sin --sonido la guía no lleva pista"
                    .into(),
            );
        }
        let request = sound.then_some(guide::SoundRequest { marks });
        let report = match &request {
            Some(request) => guide::run_with_sound(
                &pos[0],
                &pos[1],
                pos.get(2).map(String::as_str),
                Some(request),
            )?,
            None => guide::run(&pos[0], &pos[1], pos.get(2).map(String::as_str))?,
        };
        emit(&report)?;
        return Ok(true);
    }
    if command == "sonido" {
        let (_, marks, pos) = split_sound(&args[1..], false)?;
        if pos.len() != 2 {
            return Err("Comando o número de argumentos incorrecto. Prueba saiakera help".into());
        }
        let report = sonido::run(&pos[0], &pos[1], marks.as_deref())?;
        emit(&report)?;
        return Ok(true);
    }
    if command == "modulos" {
        let opts = modulos::parse(&args[1..])?;
        let report = modulos::run(&opts)?;
        emit(&report)?;
        return Ok(report.measurement.passed);
    }
    if command == "frame" {
        if args.len() != 3 {
            return Err("Comando o número de argumentos incorrecto. Prueba saiakera help".into());
        }
        let frame = film::parse_frame(&args[2])?;
        let f = film::load(&args[1])?;
        emit(&f.query(frame)?)?;
        return Ok(true);
    }
    if command == "repair" {
        if args.len() != 4 {
            return Err("Comando o número de argumentos incorrecto. Prueba saiakera help".into());
        }
        let f = film::load(&args[1])?;
        let ends = film::parse_candidate_ends(&args[3])?;
        let report = f.repair(&args[2], &ends)?;
        emit(&report)?;
        return Ok(report.status != "conflict");
    }
    if command == "check-film" {
        if args.len() != 5 {
            return Err("Comando o número de argumentos incorrecto. Prueba saiakera help".into());
        }
        let f = film::load(&args[1])?;
        let patch = film::load_patch(&args[2])?;
        let ends = film::parse_candidate_ends(&args[4])?;
        let report = f.check_film_patch(&patch, &args[3], &ends)?;
        emit(&report)?;
        return Ok(report.passed);
    }
    if matches!(command, "accept" | "takes" | "open-take" | "select") {
        let (store, pos) = split_store(&args[1..])?;
        let (pelicula, resto) = pos
            .split_first()
            .ok_or("Comando o número de argumentos incorrecto. Prueba saiakera help")?;
        let f = film::load(pelicula)?;
        match (command, resto.len()) {
            ("accept", 3) => {
                let patch = film::load_patch(&resto[0])?;
                let ends = film::parse_candidate_ends(&resto[2])?;
                let report = tomas::accept(&f, &patch, &resto[1], &ends, &store)?;
                emit(&report)?;
                return Ok(report.selected);
            }
            ("takes", 0) => {
                emit(&tomas::list(&f, &store)?)?;
                return Ok(true);
            }
            ("open-take", 1) => {
                let report = tomas::open_take(&f, &resto[0], &store)?;
                let reproduced = report.check_matches
                    && report
                        .check_recomputed
                        .as_ref()
                        .is_some_and(|c| c.get("passed").and_then(|p| p.as_bool()) == Some(true));
                emit(&report)?;
                return Ok(reproduced);
            }
            ("select", 1) => {
                let target = if resto[0] == "--original" {
                    None
                } else {
                    Some(resto[0].as_str())
                };
                emit(&tomas::select(&f, target, &store)?)?;
                return Ok(true);
            }
            _ => {
                return Err(
                    "Comando o número de argumentos incorrecto. Prueba saiakera help".into(),
                );
            }
        }
    }
    if command == "diagnose" {
        // `diagnose` queda en frío en este incremento (su informe no
        // declara contadores); pedírselo sería mentir en silencio.
        if args[1..]
            .iter()
            .any(|a| a == "--cache" || a.starts_with("--cache="))
        {
            return Err(
                "diagnose no admite --cache en este incremento; la caché está en inspect, plan y check"
                    .into(),
            );
        }
        let opts = diagnose::parse(&args[1..])?;
        let report = diagnose::run(&opts)?;
        println!("{}", serde_json::to_string(&report)?);
        return Ok(report.passed);
    }
    if command == "package" {
        // SAI-028: paquete local de ensayo con manifiesto versionado.
        // Crear devuelve 0 con el paquete sellado; validar devuelve 0
        // solo si el paquete es íntegro y la vigencia, si se pidió,
        // coincide (sin revisión esperada, `unverified` declarado).
        let flags = split_package(&args[1..])?;
        let modes = u8::from(flags.toma.is_some())
            + u8::from(flags.original)
            + u8::from(flags.patch.is_some());
        if modes > 1 {
            return Err(
                "--toma, --original y --patch son excluyentes: elige un solo origen".into(),
            );
        }
        if let Some(dir) = &flags.validate {
            if !flags.positional.is_empty() || modes > 0 || flags.sound || flags.marks.is_some() {
                return Err(
                    "package --validate DIR no admite posicionales ni --toma/--original/--patch/--sonido/--marcas"
                        .into(),
                );
            }
            let report = package::run_validate(dir, flags.expected_revision.as_deref())?;
            let valid = report.valid;
            emit(&report)?;
            return Ok(valid);
        }
        if flags.marks.is_some() && !flags.sound {
            return Err(
                "--marcas solo tiene efecto con --sonido en package; sin --sonido el paquete no lleva pista"
                    .into(),
            );
        }
        let source = if let Some(id) = &flags.toma {
            package::SourceKind::Take(id.clone())
        } else if flags.original {
            package::SourceKind::Original
        } else if let Some(patch_path) = &flags.patch {
            let fines = flags
                .positional
                .get(3)
                .ok_or("package --patch PARCHE exige PELICULA PLANO DESTINO FINES")?;
            package::SourceKind::Patch {
                patch_path: patch_path.clone(),
                authorized_ends_cm: film::parse_candidate_ends(fines)?,
            }
        } else {
            package::SourceKind::Auto
        };
        let (pelicula, plano, destino) = match (flags.patch.is_some(), flags.positional.len()) {
            (false, 3) => (
                flags.positional[0].clone(),
                flags.positional[1].clone(),
                flags.positional[2].clone(),
            ),
            (true, 4) => (
                flags.positional[0].clone(),
                flags.positional[1].clone(),
                flags.positional[2].clone(),
            ),
            _ => {
                return Err(
                    "Comando o número de argumentos incorrecto. Prueba saiakera help".into(),
                );
            }
        };
        let opts = package::CreateOptions {
            film_path: pelicula,
            shot: plano,
            dest: PathBuf::from(destino),
            source,
            store: flags.store.clone(),
            expected_revision: flags.expected_revision.clone(),
            sound: flags.sound.then_some(guide::SoundRequest {
                marks: flags.marks.clone(),
            }),
        };
        emit(&package::run_create(&opts)?)?;
        return Ok(true);
    }
    if command == "note" {
        let (recorded, budget, pos) = split_note_flags(&args[1..])?;
        if pos.len() != 2 {
            return Err("Comando o número de argumentos incorrecto. Prueba saiakera help".into());
        }
        let report = run_note(&pos[0], &pos[1], recorded.as_deref(), budget)?;
        let passed = report.passed();
        emit(&report)?;
        return Ok(passed);
    }
    if command == "glb" {
        // SAI-026: medir un sujeto declarado (caja o GLB local). La
        // medida va a stdout; cualquier rechazo nombra al sujeto y
        // sale con 1 sin medida parcial. SAI-027: con `--at` se
        // muestrea la pose articulada y se publica la medida posada;
        // sin `--at` el comportamiento es el de SAI-026 intacto.
        let flags = split_glb_flags(&args[1..])?;
        if flags.positional.len() != 1 {
            return Err("Comando o número de argumentos incorrecto. Prueba saiakera help".into());
        }
        if let Some(time) = flags.at {
            let posed = run_glb_at(Path::new(&flags.positional[0]), time, flags.clip)?;
            emit(glb_pose_json(&posed))?;
        } else {
            let measure = run_glb(Path::new(&flags.positional[0]), flags.view)?;
            emit(&measure)?;
        }
        return Ok(true);
    }
    if command == "ciego" {
        // SAI-017: paquete ciego y protocolo de captura. La CLI solo
        // despacha a la API de `modulos::ciego` inyectando la hora
        // real UTC como reloj; el informe va a stdout (0 éxito) y
        // los errores del protocolo conservan su código estable en
        // el JSON de error (1). `--validate` devuelve 0 si el
        // paquete es válido y 2 si no (`valid:false`).
        let flags = split_ciego(&args[1..])?;
        if let Some(dir) = &flags.validate {
            if !flags.positional.is_empty()
                || flags.corte.is_some()
                || flags.vista.is_some()
                || flags.instante.is_some()
                || flags.procedencia_kind.is_some()
                || flags.procedencia_desc.is_some()
            {
                return Err(
                    "ciego --validate PAQUETE no admite suboperación ni --corte/--vista/--instante/--procedencia-*"
                        .into(),
                );
            }
            let report = modulos::ciego::validar_paquete(dir)?;
            let valid = report.valid;
            emit(&report)?;
            return Ok(valid);
        }
        let corte = flags.corte.unwrap_or(CIEGO_CORTE_DEFECTO);
        let apariencia = ciego_apariencia(&flags)?;
        let procedencia = ciego_procedencia(&flags);
        let reloj = || ahora_utc_iso8601();
        let pos = &flags.positional;
        match pos.first().map(String::as_str) {
            Some("construir") if pos.len() == 3 => {
                let doc = cargar_ensayo(&pos[1])?;
                let report =
                    modulos::ciego::construir(&doc, Path::new(&pos[2]), corte, &apariencia)?;
                emit(&report)?;
                return Ok(true);
            }
            Some("resto") if pos.len() == 3 => {
                let doc = cargar_ensayo(&pos[1])?;
                let report = modulos::ciego::generar_revelacion(
                    &doc,
                    Path::new(&pos[2]),
                    corte,
                    &apariencia,
                )?;
                emit(&report)?;
                return Ok(true);
            }
            Some("respuesta") if pos.len() == 3 => {
                let texto = leer_texto_ciego(&pos[2], "la respuesta")?;
                let report = modulos::ciego::guardar_respuesta(
                    Path::new(&pos[1]),
                    &texto,
                    flags.instante.as_deref(),
                    &procedencia,
                    &reloj,
                )?;
                emit(&report)?;
                return Ok(true);
            }
            Some("entregar") if pos.len() == 3 => {
                let report = modulos::ciego::entregar_revelacion(
                    Path::new(&pos[1]),
                    Path::new(&pos[2]),
                    &reloj,
                )?;
                emit(&report)?;
                return Ok(true);
            }
            Some("comparar") if pos.len() == 3 => {
                let texto = leer_texto_ciego(&pos[2], "la comparación")?;
                let report = modulos::ciego::guardar_comparacion(
                    Path::new(&pos[1]),
                    &texto,
                    flags.instante.as_deref(),
                    &procedencia,
                    &reloj,
                )?;
                emit(&report)?;
                return Ok(true);
            }
            _ => {
                return Err(
                    "Uso de ciego: construir ENSAYO DESTINO | resto ENSAYO CUSTODIA.mp4 | \
                     respuesta PAQUETE TEXTO.txt | entregar PAQUETE CUSTODIA.mp4 | \
                     comparar PAQUETE TEXTO.txt | --validate PAQUETE. Prueba saiakera help"
                        .into(),
                );
            }
        }
    }
    if command == "estilo" {
        // SAI-029: aspecto visual declarado sin adelantar la
        // revelación. `preview` escribe la hoja lado a lado sin
        // adjuntar nada; `adjuntar` materializa el manifiesto (la
        // guardia rechaza sin publicar); `comparar` marca solo las
        // tomas y uniones afectadas al sustituir. El informe JSON
        // va a stdout (0 éxito; 1 uso, contrato o guardia).
        let (corte, pos) = split_estilo(&args[1..])?;
        let corte = corte.unwrap_or(CIEGO_CORTE_DEFECTO);
        match pos.first().map(String::as_str) {
            Some("preview") if pos.len() == 4 => {
                let doc = cargar_ensayo(&pos[1])?;
                let (decl, dir) = estilo::cargar_declaracion(Path::new(&pos[2]))?;
                let report =
                    estilo::escribir_preview(&doc, &decl, &dir, corte, Path::new(&pos[3]))?;
                emit(&report)?;
                return Ok(true);
            }
            Some("adjuntar") if pos.len() == 4 => {
                let doc = cargar_ensayo(&pos[1])?;
                let (decl, dir) = estilo::cargar_declaracion(Path::new(&pos[2]))?;
                let manifiesto = estilo::adjuntar(&doc, &decl, &dir, corte, Path::new(&pos[3]))?;
                emit(&manifiesto)?;
                return Ok(true);
            }
            Some("comparar") if pos.len() == 3 => {
                let antes = estilo::cargar_manifiesto(Path::new(&pos[1]))?;
                let despues = estilo::cargar_manifiesto(Path::new(&pos[2]))?;
                emit(&estilo::comparar(&antes, &despues)?)?;
                return Ok(true);
            }
            _ => {
                return Err("Uso de estilo: preview ENSAYO DECLARACION INFORME.html | \
                     adjuntar ENSAYO DECLARACION MANIFIESTO.json | \
                     comparar ANTES.json DESPUES.json [--corte=N]. Prueba saiakera help"
                    .into());
            }
        }
    }
    if command == "peticion" {
        // SAI-031: preparación local de una petición contra un
        // catálogo declarado. El plan va a stdout y emitirlo es
        // éxito (0), incluidos los veredictos incompatible y
        // sin_verificar, que son datos del plan; 1 solo si el uso
        // o la entrada no son válidos. Nunca hay red: el plan
        // declara cero cargas y cero generaciones.
        let (fecha, pos) = split_peticion(&args[1..])?;
        if pos.len() != 2 {
            return Err("Comando o número de argumentos incorrecto. Prueba saiakera help".into());
        }
        let catalogo: peticion::CatalogoProveedor = leer_json(Path::new(&pos[0]))?;
        let solicitud: peticion::Solicitud = leer_json(Path::new(&pos[1]))?;
        let fecha_referencia = fecha.unwrap_or_else(hoy_utc_aaaa_mm_dd);
        let plan = peticion::preparar(&catalogo, &solicitud, &fecha_referencia)?;
        emit(&plan)?;
        return Ok(true);
    }
    if command == "presupuesto" {
        // SAI-032: comparación local de presupuestos importados o
        // simulados sobre la API de `presupuesto`. El informe va a
        // stdout y emitirlo es éxito (0), incluidos una oferta
        // inválida por identidad o caducidad, una línea sin
        // cotizar y un exceso de límite, que son datos del
        // informe y no errores de ejecución; 1 solo si el uso o
        // la entrada no son válidos, con el PresupuestoError
        // estructurado (code y path) en el JSON de error. Nunca
        // hay red ni cuentas: la oferta se lee de un fichero
        // local o es la simulada empaquetada con --simulada, y
        // la API nunca lee el reloj (la fecha la inyecta la CLI).
        // Todos los importes del informe son cotizaciones
        // (naturaleza «cotizacion»), jamás cargos.
        let (fecha, simulada, pos) = split_presupuesto(&args[1..])?;
        let (oferta, solicitud_ruta) = match (simulada, pos.len()) {
            (true, 1) => (presupuesto::oferta_simulada()?, pos[0].clone()),
            (false, 2) => (
                presupuesto::cargar_oferta(Path::new(&pos[0]))?,
                pos[1].clone(),
            ),
            _ => {
                return Err(
                    "Comando o número de argumentos incorrecto. Prueba saiakera help".into(),
                );
            }
        };
        let solicitud_bytes = leer_bytes_acotado(Path::new(&solicitud_ruta), MAX_INPUT_BYTES)
            .map_err(|e| presupuesto::PresupuestoError {
                code: if e.code == INPUT_TOO_LARGE {
                    INPUT_TOO_LARGE
                } else {
                    presupuesto::INVALID_ARGUMENT
                },
                message: e.message,
                path: Some(solicitud_ruta.clone()),
            })?;
        let solicitud: presupuesto::SolicitudComparacion = serde_json::from_slice(&solicitud_bytes)
            .map_err(|e| presupuesto::PresupuestoError {
                code: presupuesto::INVALID_ARGUMENT,
                message: format!("La solicitud {solicitud_ruta} no cumple el contrato: {e}"),
                path: None,
            })?;
        let fecha_referencia = fecha.unwrap_or_else(hoy_utc_aaaa_mm_dd);
        let informe = presupuesto::comparar(&oferta, &solicitud, &fecha_referencia)?;
        emit(&informe)?;
        return Ok(true);
    }
    if command == "autorizacion" {
        // SAI-033: simulador local persistente de autorización,
        // reserva, envío al doble falso, conciliación y
        // cancelación sobre la API de `autorizacion`. SIN envío
        // real ni red: el proveedor es `ProveedorFalso` en proceso
        // y su respuesta se programa por --proveedor. El informe
        // público va a stdout sin secretos (la cuenta de destino
        // solo viaja como huella opaca, los motivos libres no
        // salen): 0 si la operación se ejecuta —incluidas las
        // denegaciones fondos_insuficientes, permiso_denegado,
        // vigencia_expirada, estado_incierto,
        // operacion_ya_confirmada y estado_no_enviable, que son
        // resultados con su código en el informe—; 1 si el uso o
        // la entrada no son válidos, con el AutorizacionError
        // estructurado (code, message, path) en el JSON de error;
        // nunca 2. La fecha de evaluación la inyecta la CLI
        // (--fecha o la UTC real); la API nunca lee el reloj.
        let flags = split_autorizacion(&args[1..])?;
        let pos = &flags.positional;
        let uso = "Uso de autorizacion: abrir DIR --tope=CANT:UNIDAD | \
             autorizar DIR INTENCION.json | \
             enviar DIR OPERACION [--proveedor=ok|timeout|rechazo] | \
             conciliar DIR OPERACION [--resultado=confirmada|rechazada] [--respuesta=ID] | \
             cancelar DIR OPERACION --motivo=CODIGO | estado DIR \
             [--tope=CANT:UNIDAD] [--fecha=AAAA-MM-DD] [--cliente=ID]. \
             Prueba saiakera help";
        let Some(subop) = pos.first().map(String::as_str) else {
            return Err(uso.into());
        };
        let prohibidas = |nombres: &[&str]| -> Result<(), Box<dyn Error>> {
            for (opcion, presente) in [
                ("--proveedor", flags.proveedor.is_some()),
                ("--motivo", flags.motivo.is_some()),
                ("--resultado", flags.resultado.is_some()),
                ("--respuesta", flags.respuesta.is_some()),
            ] {
                if presente && nombres.contains(&opcion) {
                    return Err(format!("{opcion} no aplica a `autorizacion {subop}`").into());
                }
            }
            Ok(())
        };
        let fecha = flags.fecha.clone().unwrap_or_else(hoy_utc_aaaa_mm_dd);
        let cliente = flags.cliente.as_str();
        match subop {
            "abrir" => {
                prohibidas(&["--proveedor", "--motivo", "--resultado", "--respuesta"])?;
                if pos.len() != 2 || flags.tope.is_none() {
                    return Err(uso.into());
                }
                let almacen = abrir_autorizacion(Path::new(&pos[1]), flags.tope.as_ref())?;
                emitir_autorizacion(&almacen, json!({"suboperacion": "abrir", "codigo": "ok"}))?;
            }
            "autorizar" => {
                prohibidas(&["--proveedor", "--motivo", "--resultado", "--respuesta"])?;
                if pos.len() != 3 {
                    return Err(uso.into());
                }
                let almacen = abrir_autorizacion(Path::new(&pos[1]), flags.tope.as_ref())?;
                let intencion_bytes = leer_bytes_acotado(Path::new(&pos[2]), MAX_INPUT_BYTES)
                    .map_err(|e| autorizacion::AutorizacionError {
                        code: if e.code == INPUT_TOO_LARGE {
                            INPUT_TOO_LARGE
                        } else {
                            autorizacion::INVALID_ARGUMENT
                        },
                        message: e.message,
                        path: Some(pos[2].clone()),
                    })?;
                let intencion: autorizacion::IdentidadIntencion =
                    serde_json::from_slice(&intencion_bytes).map_err(|e| {
                        autorizacion::AutorizacionError {
                            code: autorizacion::INVALID_ARGUMENT,
                            message: format!("La intención {} no cumple el contrato: {e}", pos[2]),
                            path: Some(pos[2].clone()),
                        }
                    })?;
                match almacen.autorizar(cliente, &intencion, &fecha) {
                    Ok(resultado) => {
                        emitir_autorizacion(
                            &almacen,
                            json!({
                                "suboperacion": "autorizar",
                                "codigo": "ok",
                                "operacion_id": resultado.operacion.operacion_id,
                                "estado": resultado.operacion.estado.nombre(),
                                "creada": resultado.creada,
                            }),
                        )?;
                    }
                    Err(e) if autorizacion_es_resultado(e.code) => {
                        emitir_autorizacion(
                            &almacen,
                            json!({"suboperacion": "autorizar", "codigo": e.code, "mensaje": e.message}),
                        )?;
                    }
                    Err(e) => return Err(Box::new(e)),
                }
            }
            "enviar" => {
                prohibidas(&["--motivo", "--resultado", "--respuesta"])?;
                if pos.len() != 3 {
                    return Err(uso.into());
                }
                let almacen = abrir_autorizacion(Path::new(&pos[1]), flags.tope.as_ref())?;
                let mut proveedor = autorizacion::ProveedorFalso::nuevo();
                proveedor.programar(proveedor_programado(
                    flags.proveedor.as_deref().unwrap_or("ok"),
                )?);
                match almacen.enviar(cliente, &pos[2], &fecha, &mut proveedor) {
                    Ok(resultado) => {
                        let (estado, envio) = match &resultado {
                            autorizacion::ResultadoEnvio::Confirmada(_) => {
                                ("confirmada", "confirmada")
                            }
                            autorizacion::ResultadoEnvio::Incierta(op) => {
                                (op.estado.nombre(), "incierta")
                            }
                            autorizacion::ResultadoEnvio::RechazadaAntesDeAceptar(op) => {
                                (op.estado.nombre(), "rechazada_antes_de_aceptar")
                            }
                            autorizacion::ResultadoEnvio::YaConfirmada(_) => {
                                ("confirmada", "ya_confirmada")
                            }
                        };
                        emitir_autorizacion(
                            &almacen,
                            json!({
                                "suboperacion": "enviar",
                                "codigo": "ok",
                                "operacion_id": pos[2],
                                "estado": estado,
                                "envio": envio,
                                "proveedor_llamadas": proveedor.llamadas(),
                                "proveedor_envios": proveedor.envios().len(),
                            }),
                        )?;
                    }
                    Err(e) if autorizacion_es_resultado(e.code) => {
                        emitir_autorizacion(
                            &almacen,
                            json!({
                                "suboperacion": "enviar",
                                "codigo": e.code,
                                "mensaje": e.message,
                                "operacion_id": pos[2],
                                "proveedor_llamadas": proveedor.llamadas(),
                                "proveedor_envios": proveedor.envios().len(),
                            }),
                        )?;
                    }
                    Err(e) => return Err(Box::new(e)),
                }
            }
            "conciliar" => {
                prohibidas(&["--proveedor", "--motivo"])?;
                if pos.len() != 3 {
                    return Err(uso.into());
                }
                let almacen = abrir_autorizacion(Path::new(&pos[1]), flags.tope.as_ref())?;
                let respuesta = respuesta_autorizacion_cli(
                    &pos[2],
                    flags.respuesta.as_deref(),
                    flags.resultado.as_deref(),
                )?;
                match almacen.conciliar(cliente, &pos[2], &respuesta, &fecha) {
                    Ok(resultado) => {
                        emitir_autorizacion(
                            &almacen,
                            json!({
                                "suboperacion": "conciliar",
                                "codigo": "ok",
                                "operacion_id": pos[2],
                                "estado": resultado.operacion.estado.nombre(),
                                "aplicada": resultado.aplicada,
                                "motivo": resultado.motivo,
                            }),
                        )?;
                    }
                    Err(e) if autorizacion_es_resultado(e.code) => {
                        emitir_autorizacion(
                            &almacen,
                            json!({"suboperacion": "conciliar", "codigo": e.code, "mensaje": e.message, "operacion_id": pos[2]}),
                        )?;
                    }
                    Err(e) => return Err(Box::new(e)),
                }
            }
            "cancelar" => {
                prohibidas(&["--proveedor", "--resultado", "--respuesta"])?;
                if pos.len() != 3 {
                    return Err(uso.into());
                }
                let Some(motivo) = flags.motivo.as_deref() else {
                    return Err(format!("cancelar exige --motivo=CODIGO explícito: {uso}").into());
                };
                let almacen = abrir_autorizacion(Path::new(&pos[1]), flags.tope.as_ref())?;
                match almacen.cancelar(cliente, &pos[2], &fecha, motivo) {
                    Ok(resultado) => {
                        emitir_autorizacion(
                            &almacen,
                            json!({
                                "suboperacion": "cancelar",
                                "codigo": "ok",
                                "operacion_id": pos[2],
                                "estado": resultado.operacion.estado.nombre(),
                                "aplicada": resultado.aplicada,
                            }),
                        )?;
                    }
                    Err(e) if autorizacion_es_resultado(e.code) => {
                        emitir_autorizacion(
                            &almacen,
                            json!({"suboperacion": "cancelar", "codigo": e.code, "mensaje": e.message, "operacion_id": pos[2]}),
                        )?;
                    }
                    Err(e) => return Err(Box::new(e)),
                }
            }
            "estado" => {
                prohibidas(&["--proveedor", "--motivo", "--resultado", "--respuesta"])?;
                if pos.len() != 2 {
                    return Err(uso.into());
                }
                let almacen = abrir_autorizacion(Path::new(&pos[1]), flags.tope.as_ref())?;
                emitir_autorizacion(&almacen, json!({"suboperacion": "estado", "codigo": "ok"}))?;
            }
            _ => return Err(uso.into()),
        }
        return Ok(true);
    }
    if command == "tramite" {
        // SAI-036: trámite completo de una generación autorizada
        // sobre la API de `tramite`, con `SimuladorTransporte` como
        // único adaptador. SIN red ni envío real en ningún caso:
        // la respuesta del simulador se programa por proceso con
        // --proveedor y el material que entrega se declara con
        // --resultado. El informe del trámite va a stdout: 0 si el
        // recorrido se ejecuta —incluidas las detenciones nombradas
        // (preparación, presupuesto, guardián, autorización,
        // cortafuegos de envío, rechazo previo y caída tras el
        // envío), que son datos del informe con su fase y
        // motivo_detenido, como las denegaciones de
        // `autorizacion`—; 1 si el uso o la entrada no son válidos
        // (declaración ilegible o fuera de contrato, --proveedor
        // desconocido, libro sin tope, trámite ya existente), con
        // el TramiteError estructurado (code, message, path) en el
        // JSON de error por stderr; nunca 2. `ejecutar` corre en
        // un solo proceso (preparación → presupuesto →
        // autorización sobre el libro de LIBRO_DIR → envío →
        // consulta → recepción → comparación) porque las entradas
        // declaradas y la memoria del simulador viven solo en
        // proceso: tras un reinicio, `estado` publica el informe
        // persistido sin reenviar jamás. Con --conciliar, si el
        // envío quedó incierto (timeout), se aplica además la
        // conciliación explícita en el mismo proceso y se
        // completa la recepción. La fecha la inyecta la CLI
        // (--fecha o la UTC real); la API nunca lee el reloj.
        let flags = split_tramite(&args[1..])?;
        let pos = &flags.positional;
        let uso = "Uso de tramite: ejecutar TRAMITE_DIR LIBRO_DIR DECLARACION.json \
             --resultado=RESULTADO.mp4 [--proveedor=ok|timeout|rechazo|pendiente[:N]] \
             [--conciliar] [--tope=CANT:UNIDAD] [--fecha=AAAA-MM-DD] | \
             estado TRAMITE_DIR. Prueba saiakera help";
        let Some(subop) = pos.first().map(String::as_str) else {
            return Err(uso.into());
        };
        if !matches!(subop, "ejecutar" | "estado") {
            return Err(uso.into());
        }
        validar_banderas_tramite(subop, &flags)?;
        match subop {
            "ejecutar" => {
                if pos.len() != 4 {
                    return Err(uso.into());
                }
                let Some(resultado) = flags.resultado.as_ref() else {
                    return Err(format!(
                        "tramite ejecutar exige --resultado=RESULTADO.mp4 (el material \
                         que el simulador entrega al consultar): {uso}"
                    )
                    .into());
                };
                let almacen = abrir_autorizacion(Path::new(&pos[2]), flags.tope.as_ref())?;
                let declaracion_ruta = Path::new(&pos[3]);
                let base = declaracion_ruta
                    .parent()
                    .unwrap_or_else(|| Path::new("."))
                    .to_path_buf();
                let declaracion = tramite_leer_declaracion(declaracion_ruta)?;
                let fecha = flags.fecha.clone().unwrap_or_else(hoy_utc_aaaa_mm_dd);
                let entradas = tramite_entradas(declaracion, &base, &fecha);
                let mut simulador = tramite::SimuladorTransporte::nuevo();
                simulador.programar(proveedor_tramite_programado(
                    flags.proveedor.as_deref().unwrap_or("ok"),
                )?);
                simulador.resultado_para_proximo_envio(resultado.clone());
                let mut tramite = tramite::Tramite::nuevo(Path::new(&pos[1]), entradas)?;
                let mut informe =
                    tramite.ejecutar_completo(&almacen, &mut simulador, TRAMITE_MAX_CONSULTAS)?;
                if flags.conciliar && informe.fase == tramite::FASE_ENVIADA_INCIERTA {
                    match tramite.conciliar_explicita(&almacen, &mut simulador) {
                        Ok(_) => {
                            informe = tramite.recibir_y_comparar()?;
                        }
                        Err(e) if e.code == autorizacion::ESTADO_INCIERTO => {
                            informe = tramite.informe();
                        }
                        Err(e) => return Err(Box::new(e)),
                    }
                }
                emit(&informe)?;
            }
            "estado" => {
                if pos.len() != 2 {
                    return Err(uso.into());
                }
                let tramite = tramite::Tramite::abrir(Path::new(&pos[1]))?;
                emit(tramite.informe())?;
            }
            _ => return Err(uso.into()),
        }
        return Ok(true);
    }
    if command == "recibida" {
        // SAI-034: toma recibida comparada con la guía. El informe
        // JSON va a stdout y emitirlo es éxito (0), incluidos un
        // primer desvío localizado o el estado
        // `pendiente_inspeccion` sin anotación, que son resultados
        // del informe y jamás un aprobado heredado; 1 si el uso o
        // la entrada no son válidos, con el código estable del
        // módulo en el JSON de error; nunca 2. Clasificar,
        // rechazar y el visor recomputan la comparación del
        // registro antes de escribir su registro local: ningún
        // camino genera una toma nueva.
        let flags = split_recibida(&args[1..])?;
        let pos = &flags.positional;
        let usage = "Uso de recibida: importar GUIA.mp4 RECIBIDA.mp4 REGISTRO_DIR \
             [--procedencia-origen=TEXTO] [--procedencia-declara=TEXTO] \
             [--guia-manifiesto=RUTA] | comparar GUIA.mp4 REGISTRO_DIR|RECIBIDA.mp4 \
             [--anotacion=FICHERO] [--guia-manifiesto=RUTA] | \
             clasificar REGISTRO_DIR GUIA.mp4 --clase=CLASE [--texto=TEXTO] \
             [--guia-manifiesto=RUTA] | rechazar REGISTRO_DIR GUIA.mp4 \
             [--motivo=TEXTO] [--guia-manifiesto=RUTA] | \
             visor REGISTRO_DIR GUIA.mp4 INFORME.html [--guia-manifiesto=RUTA] | \
             previo REGISTRO_DIR. Prueba saiakera help";
        let Some(sub) = pos.first().map(String::as_str) else {
            return Err(usage.into());
        };
        if !matches!(
            sub,
            "importar" | "comparar" | "clasificar" | "rechazar" | "visor" | "previo"
        ) {
            return Err(usage.into());
        }
        validar_banderas_recibida(sub, &flags)?;
        match (sub, pos.len()) {
            ("importar", 4) => {
                let guia = recibida_guia(&pos[1], flags.guia_manifiesto.as_ref());
                let procedencia = recibida_procedencia(&flags);
                let report = recibida::import_received(
                    Path::new(&pos[2]),
                    Path::new(&pos[3]),
                    &procedencia,
                    &guia,
                )?;
                emit(&report)?;
                return Ok(true);
            }
            ("comparar", 3) => {
                let guia = recibida_guia(&pos[1], flags.guia_manifiesto.as_ref());
                let annotation = match &flags.anotacion {
                    Some(ruta) => Some(recibida::load_annotation(ruta)?),
                    None => None,
                };
                let destino = Path::new(&pos[2]);
                let report = if destino.is_dir() {
                    recibida::compare_record(destino, &guia, annotation.as_ref())?
                } else {
                    recibida::compare_clips(&guia, destino, annotation.as_ref())?
                };
                emit(&report)?;
                return Ok(true);
            }
            ("clasificar", 3) => {
                let guia = recibida_guia(&pos[2], flags.guia_manifiesto.as_ref());
                let clase = flags
                    .clase
                    .as_deref()
                    .ok_or("recibida clasificar exige --clase=CLASE")?;
                let kind = recibida::DeviationKind::parse(clase)?;
                let record = Path::new(&pos[1]);
                let report = recibida::compare_record(record, &guia, None)?;
                let out = recibida::classify(
                    record,
                    &report,
                    kind,
                    flags.texto.as_deref().unwrap_or(""),
                )?;
                emit(&out)?;
                return Ok(true);
            }
            ("rechazar", 3) => {
                let guia = recibida_guia(&pos[2], flags.guia_manifiesto.as_ref());
                let motivo = flags
                    .motivo
                    .as_deref()
                    .unwrap_or("rechazo registrado via CLI recibida");
                let record = Path::new(&pos[1]);
                let report = recibida::compare_record(record, &guia, None)?;
                let out = recibida::reject(record, &report, motivo)?;
                emit(&out)?;
                return Ok(true);
            }
            ("visor", 4) => {
                let guia = recibida_guia(&pos[2], flags.guia_manifiesto.as_ref());
                let record = Path::new(&pos[1]);
                let report = recibida::compare_record(record, &guia, None)?;
                let previous = recibida::previous_take(record)?;
                let out = recibida::write_viewer(
                    Path::new(&pos[3]),
                    &guia.clip,
                    &record.join(recibida::CLIP_NAME),
                    &report,
                    &previous,
                )?;
                emit(&out)?;
                return Ok(true);
            }
            ("previo", 2) => {
                emit(&recibida::previous_take(Path::new(&pos[1]))?)?;
                return Ok(true);
            }
            _ => return Err(usage.into()),
        }
    }
    if command == "montaje" {
        // SAI-035: montaje local con sustitución de un plano y
        // recuperación del anterior, sobre la API de
        // `modulos::montaje`. El informe JSON va a stdout y emitirlo
        // es éxito (0); 1 si el uso o la entrada no son válidos o el
        // módulo rechaza la operación, con su código estable en el
        // JSON de error —una incompatibilidad sin decisión de
        // normalización completa es `normalization_required`, nunca
        // un informe: no se publica manifiesto nuevo—; nunca 2.
        // Ningún destino se sobrescribe: construir, sustituir,
        // revertir y exportar exigen destino nuevo y ninguna fuente
        // se abre en escritura.
        let flags = split_montaje(&args[1..])?;
        let pos = &flags.positional;
        let usage = "Uso de montaje: construir DECLARACION.json MANIFIESTO.json | \
             sustituir MANIFIESTO.json PLANO FUENTE NUEVO.json \
             [--kind=local|guia|recibida [--identity=ID]] \
             [--normalizar=remuestrear_tasa,escalar_recortar_geometria,ajustar_duracion \
             --declared-by=QUIEN --motivo=TEXTO] | \
             revertir MANIFIESTO.json NUEVO.json | \
             uniones MANIFIESTO.json EXPORTADO.mp4 PLANO | \
             exportar MANIFIESTO.json DESTINO.mp4. Prueba saiakera help";
        let Some(sub) = pos.first().map(String::as_str) else {
            return Err(usage.into());
        };
        if !matches!(
            sub,
            "construir" | "sustituir" | "revertir" | "uniones" | "exportar"
        ) {
            return Err(usage.into());
        }
        validar_banderas_montaje(sub, &flags)?;
        match (sub, pos.len()) {
            ("construir", 3) => {
                let ruta = Path::new(&pos[1]);
                let declaracion = montaje_leer_declaracion(ruta)?;
                let base = ruta
                    .parent()
                    .map_or_else(|| Path::new(".").to_path_buf(), Path::to_path_buf);
                let mut specs = Vec::with_capacity(declaracion.segments.len());
                for seg in &declaracion.segments {
                    let candidata = montaje_fuente_declarada(&base, seg)?;
                    let medida = modulos::montaje::measure_approved_source(&candidata)?;
                    specs.push((seg.shot.clone(), medida));
                }
                let total: u32 = specs
                    .iter()
                    .map(|(_, medida)| medida.measured.frames_counted)
                    .sum();
                let sonido = match &declaracion.sound {
                    Some(s) => Some(modulos::montaje::sound_ref(
                        &base.join(&s.path),
                        declaracion.fps_num,
                        declaracion.fps_den,
                        total,
                        &s.marks,
                    )?),
                    None => None,
                };
                let manifiesto = modulos::montaje::build_manifest(
                    declaracion.id,
                    declaracion.fps_num,
                    declaracion.fps_den,
                    declaracion.width,
                    declaracion.height,
                    specs,
                    sonido,
                )?;
                let destino = Path::new(&pos[2]);
                let huella = modulos::montaje::write_manifest(&manifiesto, destino)?;
                emit(json!({
                    "operation": "construir",
                    "manifest": destino.display().to_string(),
                    "manifest_blake3": huella,
                    "id": manifiesto.id,
                    "revision": manifiesto.revision,
                    "total_frames": manifiesto.total_frames,
                    "segments": manifiesto
                        .segments
                        .iter()
                        .map(|s| json!({
                            "shot": s.shot,
                            "start": s.start,
                            "end": s.end,
                            "frames": s.frames,
                            "identity": s.source.identity,
                            "blake3": s.source.blake3,
                        }))
                        .collect::<Vec<_>>(),
                }))?;
                return Ok(true);
            }
            ("sustituir", 5) => {
                let candidata = montaje_fuente_sustituir(&pos[3], &flags)?;
                let decision = match &flags.normalizar {
                    Some(valor) => {
                        let (remuestrear, geometria, duracion) =
                            montaje_banderas_normalizacion(valor)?;
                        Some(modulos::montaje::NormalizationDecision {
                            declared_by: flags.declared_by.clone().unwrap_or_default(),
                            reason: flags.motivo.clone().unwrap_or_default(),
                            remuestrear_tasa: remuestrear,
                            escalar_recortar_geometria: geometria,
                            ajustar_duracion: duracion,
                        })
                    }
                    None => None,
                };
                let report = modulos::montaje::substitute(
                    Path::new(&pos[1]),
                    &pos[2],
                    &candidata,
                    decision.as_ref(),
                    Path::new(&pos[4]),
                )?;
                emit(&report)?;
                return Ok(true);
            }
            ("revertir", 3) => {
                let report = modulos::montaje::revert(Path::new(&pos[1]), Path::new(&pos[2]))?;
                emit(&report)?;
                return Ok(true);
            }
            ("uniones", 4) => {
                let manifiesto = modulos::montaje::load_manifest(Path::new(&pos[1]))?;
                let junctions =
                    modulos::montaje::review_junctions(Path::new(&pos[2]), &manifiesto, &pos[3])?;
                emit(json!({
                    "operation": "uniones",
                    "schema": modulos::montaje::SCHEMA,
                    "shot": pos[3],
                    "exported": Path::new(&pos[2]).display().to_string(),
                    "junctions": junctions,
                }))?;
                return Ok(true);
            }
            ("exportar", 3) => {
                let manifiesto = modulos::montaje::load_manifest(Path::new(&pos[1]))?;
                let report = modulos::montaje::export_montage(
                    &manifiesto,
                    Path::new(&pos[1]),
                    Path::new(&pos[2]),
                )?;
                emit(&report)?;
                return Ok(true);
            }
            _ => return Err(usage.into()),
        }
    }
    if command == "entorno" {
        // SAI-030: reemplazo del entorno conservando el interior,
        // sobre la API de `modulos::entorno`. El informe JSON va a
        // stdout y emitirlo es éxito (0); 1 si el uso o la
        // declaración no son válidos o el módulo rechaza la
        // operación, con su código estable en el JSON de error
        // (`mask_duration_mismatch`, `mask_geometry_mismatch`,
        // `mask_misaligned`, `temporal_correspondence_required`,
        // `invalid_correspondence`, `destination_exists`,
        // `external_export_not_authorized`…) y sin fichero de
        // salida; nunca 2. Ninguna fuente se abre en escritura y
        // ningún destino se sobrescribe. La licencia/procedencia
        // siempre viaja en el informe: sin licencia la composición
        // local puede hacerse (marcada interna), pero exportar se
        // niega —ningún defecto autoriza en silencio—.
        let flags = split_entorno(&args[1..])?;
        let pos = &flags.positional;
        let usage = "Uso de entorno: componer DECLARACION.json DESTINO.mp4 \
             [--fps=NUM/DEN] | exportar INFORME.json DESTINO.mp4. \
             Prueba saiakera help";
        let Some(sub) = pos.first().map(String::as_str) else {
            return Err(usage.into());
        };
        if !matches!(sub, "componer" | "exportar") {
            return Err(usage.into());
        }
        validar_banderas_entorno(sub, &flags)?;
        match (sub, pos.len()) {
            ("componer", 3) => {
                let ruta = Path::new(&pos[1]);
                let declaracion = entorno_leer_declaracion(ruta)?;
                let base = ruta
                    .parent()
                    .map_or_else(|| Path::new(".").to_path_buf(), Path::to_path_buf);
                let material = entorno_material(&base, &declaracion.source)?;
                let mascara = base.join(&declaracion.mask);
                let fondo = base.join(&declaracion.background);
                // La medida de la fuente solo hace falta para la
                // tasa por defecto; con --fps o tasa declarada el
                // módulo mide y verifica lo suyo al componer.
                let necesita_medida = flags.fps.is_none()
                    && declaracion.output_fps_num.is_none()
                    && declaracion.output_fps_den.is_none();
                let fps_fuente = if necesita_medida {
                    let medida = modulos::entorno::measure_material(&material)?;
                    (medida.fps_num, medida.fps_den)
                } else {
                    (0, 0)
                };
                let salida = entorno_fps_salida(&declaracion, flags.fps, fps_fuente)?;
                let correspondencia = entorno_correspondencia(
                    &declaracion,
                    salida,
                    &material.path,
                    &mascara,
                    &fondo,
                )?;
                let report = modulos::entorno::compose(
                    &material,
                    &mascara,
                    &fondo,
                    Path::new(&pos[2]),
                    salida.0,
                    salida.1,
                    correspondencia.as_ref(),
                )?;
                emit(&report)?;
                return Ok(true);
            }
            ("exportar", 3) => {
                let informe = entorno_cargar_informe(Path::new(&pos[1]))?;
                let report =
                    modulos::entorno::export_for_external_use(&informe, Path::new(&pos[2]))?;
                emit(&report)?;
                return Ok(true);
            }
            _ => return Err(usage.into()),
        }
    }
    if matches!(command, "inspect" | "plan" | "check") {
        let (cache_dir, pos) = split_cache(&args[1..])?;
        let b = cargar_brief(Path::new(pos.first().ok_or("Falta la escena")?))?;
        let cache = cache_dir.map(MeasureCache::open);
        match (command, pos.len()) {
            ("inspect", 1) => {
                let result = match &cache {
                    Some(c) => b.evaluate_cached(b.camera_end_cm, c),
                    None => b.evaluate(b.camera_end_cm),
                };
                emit(json!({"base_revision":b.revision(),"evaluation":result}))?;
                return Ok(result.passed);
            }
            ("plan", 1) => {
                let plan = match &cache {
                    Some(c) => b.plan_cached(c),
                    None => b.plan(),
                };
                emit(&plan)?;
                return Ok(plan.status != "unsatisfied");
            }
            ("check", 2) => {
                let p: Patch = leer_json(Path::new(&pos[1]))?;
                let result = match &cache {
                    Some(c) => b.check_cached(&p, c)?,
                    None => b.check(&p)?,
                };
                emit(&result)?;
                return Ok(result.passed);
            }
            _ => {
                return Err(
                    "Comando o número de argumentos incorrecto. Prueba saiakera help".into(),
                );
            }
        }
    }
    if command == "lab" && args.get(1).map(String::as_str) == Some("--compare") {
        // SAI-022: comparar dos revisiones y escribir la hoja; el
        // informe JSON va a stdout y generar la hoja es éxito (0)
        // aunque las revisiones comparadas tengan fallos.
        let opts = lab::parse_compare(&args[1..])?;
        let report = lab::run_compare(&opts)?;
        emit(&report)?;
        return Ok(true);
    }
    let b = cargar_brief(Path::new(args.get(1).ok_or("Falta la escena")?))?;
    match (command, args.len()) {
        ("still", 3 | 4) => {
            let frame = args[2].parse::<u16>()?;
            if frame >= b.frames {
                return Err("Fotograma fuera del plano".into());
            }
            // Permite ver el fallo incluso si la alternativa no cumple los umbrales.
            let end = if let Some(path) = args.get(3) {
                let p: Patch = leer_json(Path::new(path))?;
                b.check(&p)?.end_cm
            } else {
                b.camera_end_cm
            };
            io::stdout()
                .lock()
                .write_all(&render::jpeg(&b.view(frame, end))?)?;
        }
        ("rgb", 2 | 3) => {
            let end = if let Some(path) = args.get(2) {
                let p: Patch = leer_json(Path::new(path))?;
                let e = b.check(&p)?;
                if !e.passed {
                    return Err("El parche incumple las reglas".into());
                }
                e.end_cm
            } else {
                b.camera_end_cm
            };
            let mut out = io::stdout().lock();
            for f in 0..b.frames {
                out.write_all(&render::rgb(&b.view(f, end)))?;
            }
        }
        ("lab", 3) => lab::write(&b, &args[2])?,
        _ => return Err("Comando o número de argumentos incorrecto. Prueba saiakera help".into()),
    }
    Ok(true)
}

fn main() -> std::process::ExitCode {
    match run() {
        Ok(true) => std::process::ExitCode::SUCCESS,
        Ok(false) => std::process::ExitCode::from(2),
        Err(e) => {
            let value = match e.downcast_ref::<diagnose::DiagnoseError>() {
                Some(d) => json!(d),
                None => match e.downcast_ref::<film::FilmError>() {
                    Some(f) => json!(f),
                    None => match e.downcast_ref::<modulos::MontajeError>() {
                        Some(m) => json!(m),
                        None => match e.downcast_ref::<guide::GuideError>() {
                            Some(g) => json!(g),
                            None => match e.downcast_ref::<sonido::SoundError>() {
                                Some(s) => json!(s),
                                None => match e.downcast_ref::<tomas::TomasError>() {
                                    Some(t) => json!(t),
                                    None => match e.downcast_ref::<package::PackageError>() {
                                        Some(p) => json!(p),
                                        None => {
                                            match e.downcast_ref::<modulos::ciego::CiegoError>() {
                                                Some(c) => json!(c),
                                                None => {
                                                    match e.downcast_ref::<scene::glb::GlbError>() {
                                                        Some(g) => {
                                                            json!({"error": {"subject": g.subject, "code": g.code, "message": g.message}})
                                                        }
                                                        None => match e
                                                            .downcast_ref::<estilo::EstiloError>()
                                                        {
                                                            Some(s) => json!(s),
                                                            None => match e
                                                                .downcast_ref::<peticion::PeticionError>()
                                                            {
                                                                Some(p) => json!(p),
                                                                None => match e
                                                                    .downcast_ref::<recibida::RecibidaError>()
                                                                {
                                                                    Some(r) => json!(r),
                                                                    None => match e
                                                                        .downcast_ref::<presupuesto::PresupuestoError>()
                                                                    {
                                                                        Some(p) => json!(p),
                                                                        None => match e
                                                                            .downcast_ref::<modulos::montaje::MontajeError>()
                                                                        {
                                                                            Some(m) => json!(m),
                                                                            None => {
                                                                                match e.downcast_ref::<autorizacion::AutorizacionError>() {
Some(a) => json!({"code": a.code, "message": a.message, "path": a.path}),
None => match e.downcast_ref::<tramite::TramiteError>() {
Some(t) => json!(t),
None => match e.downcast_ref::<modulos::entorno::EntornoError>() {
Some(en) => json!(en),
None => match e.downcast_ref::<EntradaError>() {
Some(en) => json!(en),
None => json!({"error": e.to_string()}),
},
},
},
}
                                                                            }
                                                                        },
                                                                    },
                                                                },
                                                            },
                                                        },
                                                    }
                                                }
                                            }
                                        }
                                    },
                                },
                            },
                        },
                    },
                },
            };
            eprintln!("{}", value);
            std::process::ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod note_tests {
    use super::*;

    fn example(name: &str) -> String {
        format!("{}/examples/{name}", env!("CARGO_MANIFEST_DIR"))
    }

    fn temp_file(name: &str, content: &str) -> PathBuf {
        let path =
            std::env::temp_dir().join(format!("saiakera-sai020-{name}-{}", std::process::id()));
        fs::write(&path, content).expect("escribir fixture temporal");
        path
    }

    fn note_json(required: u32) -> String {
        serde_json::json!({
            "version": 1,
            "text": "descubre la sonda antes sin tocar A",
            "target_shot": "B",
            "locked_shots": ["A"],
            "intent": "reveal_by_frame",
            "required_reveal_frame": required,
            "clock": "world",
            "candidate_ends_cm": [400, 500, 550, 900],
            "max_attempts": 3
        })
        .to_string()
    }

    #[test]
    fn mover_f72_exige_decision_editorial() {
        let film: film::Film =
            serde_json::from_str(&fs::read_to_string(example("film-repara.json")).unwrap())
                .unwrap();
        let rules = film.rules.clone().expect("reglas declaradas");
        let note = note_json(72);
        let note: DirectorNote = serde_json::from_str(&note).unwrap();
        assert!(editorial_decision(&note, &rules).is_none());
        let note71: DirectorNote = serde_json::from_str(&note_json(71)).unwrap();
        let decision = editorial_decision(&note71, &rules).expect("F71 mueve el instante");
        assert_eq!(decision.held_frame, 72);
        assert_eq!(decision.requested_frame, 71);
    }

    #[test]
    fn nota_sin_mover_f72_pide_decision_editorial_sin_parche() {
        let nota = temp_file("f71", &note_json(71));
        let report = run_note(
            &example("film-repara.json"),
            nota.to_str().unwrap(),
            None,
            None,
        )
        .unwrap();
        assert_eq!(report.outcome, "editorial_decision_required");
        assert!(!report.passed());
        assert!(report.options.is_empty());
        assert!(report.attempts.is_empty());
        assert_eq!(report.editorial_decision.expect("decision").held_frame, 72);
        assert_eq!(report.preserved_shots, ["A", "B"]);
    }

    #[test]
    fn nota_permitida_libre_devuelve_dos_opciones_verificadas() {
        let report = run_note(
            &example("film-repara-libre.json"),
            &example("nota-descubre-b.json"),
            None,
            None,
        )
        .unwrap();
        assert_eq!(report.outcome, "options_ready");
        assert!(report.passed());
        let roles: Vec<(&str, u16)> = report
            .options
            .iter()
            .map(|o| (o.role.as_str(), o.end_cm))
            .collect();
        assert_eq!(
            roles,
            [("minimal_change", 500), ("max_visibility_margin", 900)]
        );
        assert!(report.options.iter().all(|o| o.check.passed));
        assert_eq!(report.consulted_instants, [59, 60, 102]);
        assert_eq!(
            report.base_revision,
            film::load(&example("film-repara-libre.json"))
                .unwrap()
                .revision()
        );
    }

    #[test]
    fn propuesta_repetida_y_presupuesto_agotado_terminan_explicables() {
        let repetidas = run_note(
            &example("film-repara-libre.json"),
            &example("nota-descubre-b.json"),
            Some(std::path::Path::new(&example("respuestas-repetidas.json"))),
            None,
        )
        .unwrap();
        assert_eq!(repetidas.outcome, "repeated_proposal");
        assert_eq!(repetidas.attempts.len(), 2);
        assert!(repetidas.attempts[1].repeated);
        assert!(!repetidas.attempts[1].improved);

        let agotada = run_note(
            &example("film-repara.json"),
            &example("nota-descubre-b.json"),
            Some(std::path::Path::new(&example("respuestas-agotada.json"))),
            Some(2),
        )
        .unwrap();
        assert_eq!(agotada.outcome, "budget_exhausted");
        assert_eq!(agotada.attempts.len(), 2);
        assert!(agotada.options.is_empty());
    }

    #[test]
    fn propuesta_registrada_verificada_en_dos_intentos() {
        let report = run_note(
            &example("film-repara-libre.json"),
            &example("nota-descubre-b.json"),
            Some(std::path::Path::new(&example("respuestas-b-libre.json"))),
            None,
        )
        .unwrap();
        assert_eq!(report.outcome, "candidate_verified");
        assert_eq!(report.attempts.len(), 2);
        assert_eq!(report.attempts[1].check_passed, Some(true));
        assert!(report.attempts[1].improved);
    }

    #[test]
    fn final_no_autorizado_se_descarta_sin_verificar() {
        let registradas = temp_file(
            "no-autorizado",
            r#"{"version":1,"proposals":[{"end_cm":123,"rationale":"final inventado"}]}"#,
        );
        let report = run_note(
            &example("film-repara-libre.json"),
            &example("nota-descubre-b.json"),
            Some(registradas.as_path()),
            None,
        )
        .unwrap();
        assert_eq!(report.outcome, "no_eligible_proposal");
        assert_eq!(
            report.attempts[0].discard_code.as_deref(),
            Some("end_not_authorized")
        );
        assert_eq!(report.attempts[0].check_passed, None);
    }
}

#[cfg(test)]
mod sound_wiring_tests {
    use super::split_sound;
    use std::path::PathBuf;

    fn args(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    /// SAI-015: las opciones de sonido se separan de los posicionales
    /// en cualquier posición y no admiten duplicados ni huérfanas.
    #[test]
    fn split_sound_separa_banderas_y_posicionales() {
        let (sound, marks, pos) = split_sound(
            &args(&["escena.json", "guia.mp4", "--sonido", "--marcas=m.json"]),
            true,
        )
        .unwrap();
        assert!(sound);
        assert_eq!(marks, Some(PathBuf::from("m.json")));
        assert_eq!(pos, args(&["escena.json", "guia.mp4"]));
        let (sound, marks, pos) = split_sound(
            &args(&["--marcas", "m.json", "pelicula.json", "pista.wav"]),
            false,
        )
        .unwrap();
        assert!(!sound);
        assert_eq!(marks, Some(PathBuf::from("m.json")));
        assert_eq!(pos, args(&["pelicula.json", "pista.wav"]));
        // guide sin banderas conserva sus posicionales de siempre.
        let (sound, marks, pos) =
            split_sound(&args(&["escena.json", "guia.mp4", "parche.json"]), true).unwrap();
        assert!(!sound);
        assert_eq!(marks, None);
        assert_eq!(pos, args(&["escena.json", "guia.mp4", "parche.json"]));
        assert!(split_sound(&args(&["--sonido"]), false).is_err());
        assert!(split_sound(&args(&["--sonido", "--sonido"]), true).is_err());
        assert!(split_sound(&args(&["--marcas"]), true).is_err());
        assert!(split_sound(&args(&["--marcas="]), true).is_err());
        assert!(split_sound(&args(&["--otra"]), true).is_err());
    }
}

#[cfg(test)]
mod glb_wiring_tests {
    use super::{glb_pose_json, resolver_clip_glb, run_glb, run_glb_at, split_glb_flags};
    use std::path::PathBuf;

    fn args(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    /// SAI-026: `--vista` se separa en ambas formas, la detallada es
    /// el defecto y se rechazan duplicados, valores ajenos y opciones
    /// desconocidas.
    #[test]
    fn split_glb_separa_vista_y_posicionales() {
        let flags = split_glb_flags(&args(&["sujeto.json"])).unwrap();
        assert_eq!(flags.view, super::scene::SubjectView::Detailed);
        assert_eq!(flags.at, None);
        assert_eq!(flags.clip, None);
        assert_eq!(flags.positional, args(&["sujeto.json"]));
        let flags = split_glb_flags(&args(&["sujeto.json", "--vista=simplificada"])).unwrap();
        assert_eq!(flags.view, super::scene::SubjectView::Simplified);
        assert_eq!(flags.positional, args(&["sujeto.json"]));
        let flags = split_glb_flags(&args(&["--vista", "detallada", "sujeto.json"])).unwrap();
        assert_eq!(flags.view, super::scene::SubjectView::Detailed);
        assert!(split_glb_flags(&args(&["--vista="])).is_err());
        assert!(split_glb_flags(&args(&["--vista"])).is_err());
        assert!(split_glb_flags(&args(&["--vista=otra"])).is_err());
        assert!(split_glb_flags(&args(&["--vista=detallada", "--vista=simplificada"])).is_err());
        assert!(split_glb_flags(&args(&["--otra"])).is_err());
    }

    /// SAI-027: `--at`/`--clip` se separan en ambas formas, el
    /// instante debe ser finito y no negativo, el índice entero, y
    /// las combinaciones sin sentido se rechazan como uso.
    #[test]
    fn split_glb_separa_at_y_clip_y_rechaza_defectos() {
        let flags = split_glb_flags(&args(&["sujeto.json", "--at=1.5"])).unwrap();
        assert_eq!(flags.at, Some(1.5));
        assert_eq!(flags.clip, None);
        let flags = split_glb_flags(&args(&["--at", "2", "--clip", "0", "sujeto.json"])).unwrap();
        assert_eq!(flags.at, Some(2.0));
        assert_eq!(flags.clip, Some(0));
        assert_eq!(flags.positional, args(&["sujeto.json"]));
        let flags = split_glb_flags(&args(&["sujeto.json", "--at=0", "--clip=3"])).unwrap();
        assert_eq!(flags.clip, Some(3));
        // `--vista=detallada` explícita sí admite `--at`.
        assert!(split_glb_flags(&args(&["sujeto.json", "--vista=detallada", "--at=1"])).is_ok());
        // Defectos de valor y duplicados.
        assert!(split_glb_flags(&args(&["--at="])).is_err());
        assert!(split_glb_flags(&args(&["--at"])).is_err());
        assert!(split_glb_flags(&args(&["--at=abc"])).is_err());
        assert!(split_glb_flags(&args(&["--at=-1"])).is_err());
        assert!(split_glb_flags(&args(&["--at", "-1"])).is_err());
        assert!(split_glb_flags(&args(&["--at=inf"])).is_err());
        assert!(split_glb_flags(&args(&["--at=NaN"])).is_err());
        assert!(split_glb_flags(&args(&["--at=1", "--at=2"])).is_err());
        assert!(split_glb_flags(&args(&["--at=1", "--clip="])).is_err());
        assert!(split_glb_flags(&args(&["--at=1", "--clip"])).is_err());
        assert!(split_glb_flags(&args(&["--at=1", "--clip=-1"])).is_err());
        assert!(split_glb_flags(&args(&["--at=1", "--clip=1.5"])).is_err());
        assert!(split_glb_flags(&args(&["--at=1", "--clip=0", "--clip=1"])).is_err());
        // Combinaciones: `--clip` sin `--at` y simplificada con pose.
        assert!(split_glb_flags(&args(&["sujeto.json", "--clip=0"])).is_err());
        assert!(
            split_glb_flags(&args(&["sujeto.json", "--at=1", "--vista=simplificada"])).is_err()
        );
        assert!(
            split_glb_flags(&args(&["sujeto.json", "--vista=simplificada", "--at=1"])).is_err()
        );
        // El defecto de clip: reposo en t=0, primer clip después.
        assert_eq!(resolver_clip_glb(0.0, None), None);
        assert_eq!(resolver_clip_glb(1.0, None), Some(0));
        assert_eq!(resolver_clip_glb(0.0, Some(3)), Some(3));
        assert_eq!(resolver_clip_glb(2.0, Some(3)), Some(3));
    }

    fn carro_glb(cabina_alta: f32) -> Vec<u8> {
        super::scene::glb::write_test_glb(
            &[
                ([-2.0, 0.0, -1.0], [2.0, 0.6, 1.0]),
                ([-1.0, 0.6, -0.8], [1.0, cabina_alta, 0.8]),
            ],
            &[[0.0; 3], [0.0; 3]],
            &|_| {},
        )
    }

    const CARRO_JSON: &str = r#"{
      "id": "carro",
      "shape": { "glb": { "path": "carro.glb", "fallback_size": [2.4, 1.4, 1.6] } },
      "position": [-11, 0, 0],
      "anchor": "bottom"
    }"#;

    /// SAI-026: la ruta del `.glb` se resuelve junto a la declaración
    /// (el cwd del proceso de pruebas no es ese directorio), la
    /// simplificada no toca el recurso y lo corrupto nombra al sujeto.
    #[test]
    fn run_glb_resuelve_junto_a_la_declaracion_y_localiza_errores() {
        let dir = std::env::temp_dir().join(format!("saiakera-sai026-glb-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let glb = dir.join("carro.glb");
        let decl = dir.join("sujeto.json");
        std::fs::write(&glb, carro_glb(1.0)).unwrap();
        std::fs::write(&decl, CARRO_JSON).unwrap();

        let detallada = run_glb(&decl, super::scene::SubjectView::Detailed).unwrap();
        assert_eq!(detallada.id, "carro");
        assert_eq!(detallada.primitives.len(), 2);
        let recurso = detallada
            .resource
            .as_ref()
            .expect("vista detallada con recurso");
        assert_eq!(recurso.path, "carro.glb");
        for (got, want) in detallada.world_min.iter().zip([-12.2, 0.0, -0.8]) {
            assert!((got - want).abs() < 1e-4, "world_min {got} lejos de {want}");
        }
        for (got, want) in detallada.world_max.iter().zip([-9.8, 1.4, 0.8]) {
            assert!((got - want).abs() < 1e-4, "world_max {got} lejos de {want}");
        }

        let simple = run_glb(&decl, super::scene::SubjectView::Simplified).unwrap();
        assert_eq!(simple.position, detallada.position);
        assert_eq!(simple.rotation, detallada.rotation);
        assert_eq!(simple.primitives.len(), 1);
        assert!(simple.resource.is_none());

        // Mismo nombre, bytes nuevos: otra huella.
        std::fs::write(&glb, carro_glb(1.6)).unwrap();
        let variante = run_glb(&decl, super::scene::SubjectView::Detailed).unwrap();
        assert_ne!(variante.fingerprint, detallada.fingerprint);
        assert_ne!(variante.resource.expect("recurso").hash, recurso.hash);

        // Corrupto: error localizado con el sujeto y sin medida; la
        // simplificada ni siquiera abre el recurso.
        std::fs::write(&glb, b"basura no glb").unwrap();
        let err = run_glb(&decl, super::scene::SubjectView::Detailed).unwrap_err();
        let texto = err.to_string();
        assert!(texto.contains("carro"), "{texto}");
        assert!(texto.contains("glb_corrupt"), "{texto}");
        assert!(run_glb(&decl, super::scene::SubjectView::Simplified).is_ok());

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// SAI-026: un sujeto caja mide en ambas vistas sin recurso.
    #[test]
    fn run_glb_sujeto_caja_en_ambas_vistas() {
        let dir = std::env::temp_dir().join(format!("saiakera-sai026-box-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let decl: PathBuf = dir.join("caja.json");
        std::fs::write(
            &decl,
            r#"{ "id": "carro", "shape": { "box": { "size": [2.4, 1.4, 1.6] } },
                 "position": [-11, 0, 0], "anchor": "bottom" }"#,
        )
        .unwrap();
        for view in [
            super::scene::SubjectView::Detailed,
            super::scene::SubjectView::Simplified,
        ] {
            let m = run_glb(&decl, view).unwrap();
            assert_eq!(m.primitives.len(), 1);
            assert!(m.resource.is_none());
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    // --- SAI-027: cableado de la pose (`glb --at`) ---

    /// Claves del brazo de prueba de `glb.rs`: (instante, grados
    /// sobre Z) del hombro y del codo; el clip dura 2 s.
    const BRAZO_HOMBRO: [(f32, f32); 3] = [(0.0, 0.0), (1.0, 0.0), (2.0, 90.0)];
    const BRAZO_CODO: [(f32, f32); 3] = [(0.0, 0.0), (1.0, 90.0), (2.0, 90.0)];

    fn brazo_glb(interpolation: &str) -> Vec<u8> {
        super::scene::glb::write_test_glb_arm(
            &BRAZO_HOMBRO,
            &BRAZO_CODO,
            interpolation,
            false,
            1.0,
            None,
        )
    }

    /// Declaración del brazo idéntica a la de los tests de `glb.rs`:
    /// ajuste identidad `fit(p) = (p.x - 1, p.y + 0.05, p.z)`, así que
    /// el marcador (el codo) en el mundo vale (0, 0.05, 0) en t=0 y
    /// t=1, y (-1, 1.05, 0) en t=2.
    const BRAZO_JSON: &str = r#"{
      "id": "brazo",
      "shape": { "glb": { "path": "brazo.glb", "fallback_size": [2.0, 0.1, 0.1] } },
      "position": [0, 0, 0],
      "anchor": "bottom"
    }"#;

    fn cerca(atributo: [f32; 3], esperado: [f32; 3], que: &str) {
        for eje in 0..3 {
            assert!(
                (atributo[eje] - esperado[eje]).abs() < 1e-4,
                "{que}: eje {eje} {} lejos de {}",
                atributo[eje],
                esperado[eje]
            );
        }
    }

    /// SAI-027: `run_glb_at` muestrea el brazo junto a la declaración,
    /// el defecto de clip es el reposo en t=0 y el primer clip
    /// después, saltar y rebobinar reproduce la huella, y cada
    /// rechazo del muestreo llega como `GlbError` sin medida.
    #[test]
    fn run_glb_at_muestrea_el_brazo_y_localiza_errores() {
        let dir = std::env::temp_dir().join(format!("saiakera-sai027-glb-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let glb = dir.join("brazo.glb");
        let decl = dir.join("sujeto.json");
        std::fs::write(&glb, brazo_glb("LINEAR")).unwrap();
        std::fs::write(&decl, BRAZO_JSON).unwrap();

        // t=0 sin --clip: reposo certificado (clip nulo).
        let m0 = run_glb_at(&decl, 0.0, None).unwrap();
        assert_eq!(m0.clip, None);
        assert_eq!(m0.time, 0.0);
        cerca(
            m0.marker.expect("marcador con piel").to_array(),
            [0.0, 0.05, 0.0],
            "marcador t=0",
        );
        assert_eq!(m0.joint_positions.len(), 2);
        cerca(
            m0.joint_positions[0].to_array(),
            [-1.0, 0.05, 0.0],
            "hombro mundo t=0",
        );
        // Con --clip=0 explícito el instante 0 se muestrea del clip:
        // mismo marcador, otra huella (el clip forma parte de ella).
        let m0_clip = run_glb_at(&decl, 0.0, Some(0)).unwrap();
        assert_eq!(m0_clip.clip, Some(0));
        assert_eq!(m0_clip.marker, m0.marker);
        assert_ne!(m0_clip.measure.fingerprint, m0.measure.fingerprint);

        // t=1 y t=2 sin --clip: el primer clip (índice 0).
        let m1 = run_glb_at(&decl, 1.0, None).unwrap();
        assert_eq!(m1.clip, Some(0));
        cerca(
            m1.marker.expect("marcador t=1").to_array(),
            [0.0, 0.05, 0.0],
            "marcador t=1",
        );
        assert!(
            m1.measure.world_max[1] > m0.measure.world_max[1] + 0.5,
            "la envolvente no subió a mitad de clip"
        );
        let m2 = run_glb_at(&decl, 2.0, None).unwrap();
        cerca(
            m2.marker.expect("marcador t=2").to_array(),
            [-1.0, 1.05, 0.0],
            "marcador t=2",
        );

        // Saltar y rebobinar: la misma huella posada que la primera vez.
        let _ = run_glb_at(&decl, 2.0, None).unwrap();
        let _ = run_glb_at(&decl, 0.0, None).unwrap();
        let otra_vez = run_glb_at(&decl, 1.0, None).unwrap();
        assert_eq!(otra_vez.measure.fingerprint, m1.measure.fingerprint);
        assert_eq!(otra_vez.marker, m1.marker);
        assert_eq!(otra_vez.joint_positions, m1.joint_positions);
        assert_ne!(m0.measure.fingerprint, m1.measure.fingerprint);
        assert_ne!(m1.measure.fingerprint, m2.measure.fingerprint);

        // La forma JSON conserva medida, clip, instante, marcador y
        // articulaciones en el mundo del sujeto.
        let valor = glb_pose_json(&m2);
        assert_eq!(valor["clip"], 0);
        assert_eq!(valor["time"], 2.0);
        assert_eq!(valor["measure"]["id"], "brazo");
        assert_eq!(valor["measure"]["fingerprint"], m2.measure.fingerprint);
        let marcador = valor["marker"].as_array().expect("marcador JSON");
        assert_eq!(marcador.len(), 3);

        // Índice inexistente: error nombrado, sin medida.
        let err = run_glb_at(&decl, 1.0, Some(9)).unwrap_err();
        let texto = err.to_string();
        assert!(texto.contains("brazo"), "{texto}");
        assert!(texto.contains("glb_unsupported"), "{texto}");
        assert!(texto.contains("clip 9"), "{texto}");
        assert!(texto.contains("brazo.glb"), "{texto}");

        // CUBICSPLINE: carga en reposo, pero muestrear falla nombrando
        // recurso y canal exacto.
        std::fs::write(&glb, brazo_glb("CUBICSPLINE")).unwrap();
        let err = run_glb_at(&decl, 1.0, Some(0)).unwrap_err();
        let texto = err.to_string();
        assert!(texto.contains("brazo"), "{texto}");
        assert!(texto.contains("CUBICSPLINE"), "{texto}");
        assert!(texto.contains("animations[0].channels[0]"), "{texto}");
        assert!(texto.contains("brazo.glb"), "{texto}");
        assert!(texto.contains("hash"), "{texto}");
        assert!(run_glb(&decl, super::scene::SubjectView::Detailed).is_ok());

        // Corrupto y ausente: también sin medida aprobada.
        std::fs::write(&glb, b"basura no glb").unwrap();
        let err = run_glb_at(&decl, 0.0, None).unwrap_err();
        assert!(err.to_string().contains("glb_corrupt"), "{err}");
        std::fs::remove_file(&glb).unwrap();
        let err = run_glb_at(&decl, 1.0, None).unwrap_err();
        assert!(err.to_string().contains("glb_io"), "{err}");

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// SAI-027: sin clip solo t=0 certifica (el reposo de un recurso
    /// sin animación mide, con marcador nulo), y un sujeto caja no
    /// tiene pose de recurso que muestrear.
    #[test]
    fn run_glb_at_sin_clip_solo_certifica_t0_y_la_caja_falla() {
        let dir = std::env::temp_dir().join(format!("saiakera-sai027-box-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        // El carro de SAI-026 no declara clips.
        std::fs::write(dir.join("carro.glb"), carro_glb(1.0)).unwrap();
        let decl_carro = dir.join("carro.json");
        std::fs::write(&decl_carro, CARRO_JSON).unwrap();
        let m0 = run_glb_at(&decl_carro, 0.0, None).unwrap();
        assert_eq!(m0.clip, None);
        assert!(m0.marker.is_none());
        assert!(m0.joint_positions.is_empty());
        let err = run_glb_at(&decl_carro, 1.0, None).unwrap_err();
        let texto = err.to_string();
        assert!(texto.contains("no declara el clip 0"), "{texto}");
        assert!(texto.contains("0 clips"), "{texto}");

        // Un sujeto caja con `--at` es `subject_invalid`.
        let decl_caja = dir.join("caja.json");
        std::fs::write(
            &decl_caja,
            r#"{ "id": "caja", "shape": { "box": { "size": [1.0, 1.0, 1.0] } },
                 "position": [0, 0, 0] }"#,
        )
        .unwrap();
        let err = run_glb_at(&decl_caja, 0.0, None).unwrap_err();
        let texto = err.to_string();
        assert!(texto.contains("caja"), "{texto}");
        assert!(texto.contains("subject_invalid"), "{texto}");

        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod ciego_wiring_tests {
    use super::*;

    fn args(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    /// SAI-017: el reloj de la CLI formatea UTC ISO-8601 de ancho
    /// fijo; los instantes conocidos fijan el calendario civil.
    #[test]
    fn formatear_instante_utc_conoce_el_calendario() {
        assert_eq!(formatear_instante_utc(0), "1970-01-01T00:00:00Z");
        assert_eq!(
            formatear_instante_utc(1_704_067_200),
            "2024-01-01T00:00:00Z"
        );
        assert_eq!(
            formatear_instante_utc(1_709_210_096),
            "2024-02-29T12:34:56Z"
        );
        assert_eq!(
            formatear_instante_utc(1_893_456_000),
            "2030-01-01T00:00:00Z"
        );
        // El orden guardada ≤ entregada se decide leyendo el texto.
        assert!(formatear_instante_utc(1_704_067_200) <= formatear_instante_utc(1_704_067_201));
        assert!(ahora_utc_iso8601().ends_with('Z'));
    }

    /// SAI-017: las banderas se separan en ambas formas, el
    /// defecto nunca declara humano y lo ajeno se rechaza.
    #[test]
    fn split_ciego_separa_banderas_y_defectos() {
        let flags = split_ciego(&args(&["construir", "ensayo.json", "paquete"])).unwrap();
        assert_eq!(
            flags.positional,
            args(&["construir", "ensayo.json", "paquete"])
        );
        assert_eq!(flags.corte, None);
        let procedencia = ciego_procedencia(&flags);
        assert_eq!(procedencia.kind, "sintetico");
        assert!(procedencia.descripcion.contains("demo"));

        let flags = split_ciego(&args(&[
            "respuesta",
            "paquete",
            "texto.txt",
            "--instante=minuto 0:12",
            "--procedencia-kind",
            "humano",
        ]))
        .unwrap();
        assert_eq!(flags.instante.as_deref(), Some("minuto 0:12"));
        let procedencia = ciego_procedencia(&flags);
        assert_eq!(procedencia.kind, "humano");

        let flags = split_ciego(&args(&["--validate", "paquete"])).unwrap();
        assert_eq!(flags.validate, Some(PathBuf::from("paquete")));
        assert!(flags.positional.is_empty());

        let flags = split_ciego(&args(&["construir", "e.json", "p", "--corte=4"])).unwrap();
        assert_eq!(flags.corte, Some(4));
        assert!(split_ciego(&args(&["--corte="])).is_err());
        assert!(split_ciego(&args(&["--corte", "x"])).is_err());
        assert!(split_ciego(&args(&["--vista=otra"])).is_err());
        assert!(split_ciego(&args(&["--corte=4", "--corte=8"])).is_err());
        assert!(split_ciego(&args(&["--otra"])).is_err());
    }
}

#[cfg(test)]
mod estilo_wiring_tests {
    use super::split_estilo;

    fn args(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    /// SAI-029: `--corte` se separa en ambas formas y lo ajeno,
    /// duplicado o vacío se rechaza como en `ciego`.
    #[test]
    fn split_estilo_separa_corte_y_posicionales() {
        let (corte, pos) = split_estilo(&args(&["preview", "e.json", "d.json", "p.html"])).unwrap();
        assert_eq!(corte, None);
        assert_eq!(pos, args(&["preview", "e.json", "d.json", "p.html"]));

        let (corte, pos) =
            split_estilo(&args(&["preview", "e.json", "--corte=576", "d.json"])).unwrap();
        assert_eq!(corte, Some(576));
        assert_eq!(pos, args(&["preview", "e.json", "d.json"]));

        let (corte, _) = split_estilo(&args(&["--corte", "8", "comparar", "a", "b"])).unwrap();
        assert_eq!(corte, Some(8));
        assert!(split_estilo(&args(&["--corte="])).is_err());
        assert!(split_estilo(&args(&["--corte", "x"])).is_err());
        assert!(split_estilo(&args(&["--corte=4", "--corte=8"])).is_err());
        assert!(split_estilo(&args(&["--otra"])).is_err());
    }
}

#[cfg(test)]
mod peticion_tests {
    // SAI-031: preparación local de peticiones contra el catálogo
    // de referencia sintético fechado, sobre la API cableada en
    // `crate::peticion` con el rol único de `crate::estilo` (la
    // conversión de rol sustituye al tipo local duplicado; el JSON
    // del plan no cambia). Estos tests vivían en
    // `tests/peticion_local.rs` incluidos por ruta mientras
    // `main.rs` estaba reservado: ese arnés no puede resolver
    // `crate::estilo` sin arrastrar el resto del crate, así que al
    // cablear pasan aquí contra el tipo real, con las mismas
    // aserciones. Datos sintéticos, sin red: a este módulo no se
    // puede llegar desde fuera de la preparación local.
    use super::estilo::Rol;
    use super::peticion::{
        self, Control, DuracionDeclarada, Modo, PoliticaFraccionario, RefAspecto, RefMovimiento,
        Resolucion, Ritmo, Solicitud, Veredicto, catalogo_referencia, preparar,
    };
    use std::collections::BTreeSet;
    use std::path::{Path, PathBuf};

    fn args(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    fn ritmo25() -> Ritmo {
        Ritmo {
            numerador: 25,
            denominador: 1,
        }
    }

    fn duracion(fotogramas: u64, ritmo: Ritmo) -> DuracionDeclarada {
        DuracionDeclarada { fotogramas, ritmo }
    }

    fn ref_mov(id: &str, fotogramas: u64) -> RefMovimiento {
        RefMovimiento {
            id: id.to_string(),
            duracion: duracion(fotogramas, ritmo25()),
        }
    }

    fn base(modo: Modo, fotogramas: u64) -> Solicitud {
        Solicitud {
            modo,
            fuente: duracion(fotogramas, ritmo25()),
            resolucion_objetivo: Resolucion {
                ancho: 1280,
                alto: 720,
            },
            referencias_movimiento: Vec::new(),
            referencias_aspecto: Vec::new(),
            fotograma_inicial: None,
            fotograma_final: None,
            controles_exigidos: Vec::new(),
            politica_fraccionario: PoliticaFraccionario::Conservar,
        }
    }

    fn nombres_perdidas(plan: &peticion::PlanPeticion) -> Vec<&str> {
        plan.perdidas_control
            .iter()
            .map(|p| p.nombre.as_str())
            .collect()
    }

    /// SAI-031: `--fecha` se separa en ambas formas y lo ajeno,
    /// duplicado o vacío se rechaza como en `estilo`.
    #[test]
    fn split_peticion_separa_fecha_y_posicionales() {
        let (fecha, pos) = super::split_peticion(&args(&["c.json", "s.json"])).unwrap();
        assert_eq!(fecha, None);
        assert_eq!(pos, args(&["c.json", "s.json"]));

        let (fecha, pos) =
            super::split_peticion(&args(&["c.json", "--fecha=2026-12-18", "s.json"])).unwrap();
        assert_eq!(fecha.as_deref(), Some("2026-12-18"));
        assert_eq!(pos, args(&["c.json", "s.json"]));

        let (fecha, _) =
            super::split_peticion(&args(&["--fecha", "2026-12-18", "c.json", "s.json"])).unwrap();
        assert_eq!(fecha.as_deref(), Some("2026-12-18"));
        assert!(super::split_peticion(&args(&["--fecha="])).is_err());
        assert!(
            super::split_peticion(&args(&["--fecha=2026-01-01", "--fecha=2026-01-02"])).is_err()
        );
        assert!(super::split_peticion(&args(&["--otra"])).is_err());
    }

    /// (a) Plan feliz multi-referencia: roles separados y pérdidas declaradas.
    #[test]
    fn plan_feliz_roles_separados_y_perdidas_declaradas() {
        let catalogo = catalogo_referencia().expect("catálogo de referencia válido");
        let mut solicitud = base(Modo::Referencia, 200);
        solicitud.referencias_movimiento = vec![ref_mov("guia-plano-1", 200)];
        solicitud.referencias_aspecto = vec![
            RefAspecto {
                id: "atmósfera".to_string(),
                rol: Rol::Estilo,
            },
            RefAspecto {
                id: "sujeto-1".to_string(),
                rol: Rol::Sujeto,
            },
        ];
        solicitud.fotograma_inicial = Some("F0000".to_string());
        solicitud.controles_exigidos = vec![Control::Camara];

        let plan = preparar(&catalogo, &solicitud, "2026-12-18").expect("preparación local");
        assert_eq!(plan.veredicto, Veredicto::Compatible);
        assert_eq!(plan.veredicto.nombre(), "compatible");
        assert_eq!(plan.schema, peticion::SCHEMA);
        assert_eq!(plan.catalogo_id, "happywan-ref-2026-12");
        assert_eq!(plan.catalogo_fecha, "2026-12-18");
        assert_eq!(plan.modo, Modo::Referencia);
        assert_eq!(plan.fotogramas_resultantes, 200);
        assert_eq!(plan.segundos_resultantes.numerador, 8);
        assert_eq!(plan.segundos_resultantes.denominador, 1);
        assert_eq!(plan.resolucion_objetivo.ancho, 1280);

        // Roles en campos separados: movimiento ≠ aspecto ≠ fotogramas.
        assert_eq!(plan.referencias_movimiento.len(), 1);
        assert_eq!(plan.referencias_movimiento[0].id, "guia-plano-1");
        assert_eq!(plan.referencias_aspecto.len(), 2);
        assert_eq!(plan.referencias_aspecto[0].rol, Rol::Estilo);
        assert_eq!(plan.referencias_aspecto[1].rol, Rol::Sujeto);
        assert_eq!(plan.fotograma_inicial.as_deref(), Some("F0000"));
        assert_eq!(plan.fotograma_final, None);

        // Pérdidas explícitas: en referencia no se garantizan aspecto ni
        // duración de fuente; cámara exigida sí está soportada.
        let perdidas = nombres_perdidas(&plan);
        assert!(perdidas.contains(&"aspecto"), "{perdidas:?}");
        assert!(perdidas.contains(&"duracion_fuente"), "{perdidas:?}");
        assert!(!perdidas.contains(&"camara"), "{perdidas:?}");

        // Presupuesto en unidades declaradas, sin proveedor concreto.
        assert_eq!(plan.presupuesto.referencias_movimiento, 1);
        assert_eq!(plan.presupuesto.referencias_aspecto, 2);
        assert_eq!(plan.presupuesto.peticiones_en_la_division, 1);
        assert_eq!(plan.efectos.cargas, 0);
        assert_eq!(plan.efectos.generaciones, 0);

        // El plan es un documento JSON local serializable.
        let json = serde_json::to_string(&plan).expect("serializar el plan");
        assert!(json.contains("\"compatible\""), "{json}");
        assert!(json.contains("\"estilo\""), "{json}");
        let relectura: peticion::PlanPeticion =
            serde_json::from_str(&json).expect("releer el plan");
        assert_eq!(relectura.veredicto, Veredicto::Compatible);
    }

    /// (b) 13 referencias de movimiento independientes: la combinación
    /// única se rechaza y el plan ofrece la división por separado.
    #[test]
    fn trece_referencias_se_rechazan_y_se_ofrece_division() {
        let catalogo = catalogo_referencia().expect("catálogo de referencia válido");
        let mut solicitud = base(Modo::Referencia, 100);
        solicitud.referencias_movimiento = (1..=13)
            .map(|i| ref_mov(&format!("guia-{i:02}"), 100))
            .collect();

        let plan = preparar(&catalogo, &solicitud, "2026-12-18").expect("preparación local");
        assert_eq!(plan.veredicto, Veredicto::Incompatible);
        assert!(
            plan.motivos
                .iter()
                .any(|m| m.contains("13 referencias de movimiento")
                    && m.contains("máximo del modo referencia es 3")),
            "{:?}",
            plan.motivos
        );
        let division = plan.division.as_ref().expect("división ofrecida");
        let tamanos: Vec<usize> = division
            .peticiones
            .iter()
            .map(|g| g.referencias_movimiento.len())
            .collect();
        assert_eq!(tamanos, vec![3, 3, 3, 3, 1]);
        assert_eq!(plan.presupuesto.peticiones_en_la_division, 5);
        // La división conserva el orden declarado, sin perder ninguna.
        let todas: Vec<&str> = division
            .peticiones
            .iter()
            .flat_map(|g| g.referencias_movimiento.iter().map(String::as_str))
            .collect();
        assert_eq!(todas.len(), 13);
        assert_eq!(todas[0], "guia-01");
        assert_eq!(todas[12], "guia-13");
    }

    /// (c) Una única guía de 40 s como referencia de movimiento cabe si
    /// el resto de restricciones se cumplen; una de 61 s no.
    #[test]
    fn guia_unica_de_40s_cabe_y_la_de_61s_no() {
        let catalogo = catalogo_referencia().expect("catálogo de referencia válido");
        let mut solicitud = base(Modo::Referencia, 1000);
        solicitud.referencias_movimiento = vec![ref_mov("guia-40s", 1000)];
        solicitud.controles_exigidos = vec![Control::Camara, Control::Movimiento];

        let plan = preparar(&catalogo, &solicitud, "2026-12-18").expect("preparación local");
        assert_eq!(plan.veredicto, Veredicto::Compatible, "{:?}", plan.motivos);
        assert_eq!(plan.segundos_resultantes.numerador, 40);
        assert_eq!(plan.referencias_movimiento.len(), 1);

        let mut larga = solicitud.clone();
        larga.referencias_movimiento = vec![ref_mov("guia-61s", 1525)];
        let plan_larga = preparar(&catalogo, &larga, "2026-12-18").expect("preparación local");
        assert_eq!(plan_larga.veredicto, Veredicto::Incompatible);
        assert!(
            plan_larga
                .motivos
                .iter()
                .any(|m| m.contains("guia-61s") && m.contains("supera el máximo por referencia")),
            "{:?}",
            plan_larga.motivos
        );
    }

    /// (d) Plano fraccionario (24000/1001): política explícita de margen
    /// y recorte con números de fotogramas antes y después.
    #[test]
    fn fraccionario_declara_recorte_ampliacion_y_rechazo() {
        let catalogo = catalogo_referencia().expect("catálogo de referencia válido");
        let ritmo = Ritmo {
            numerador: 24000,
            denominador: 1001,
        };
        // 240 fotogramas a 24000/1001 fps = 1001/100 s = 10,01 s.
        let mut solicitud = base(Modo::Referencia, 240);
        solicitud.fuente = duracion(240, ritmo);
        solicitud.referencias_movimiento = vec![RefMovimiento {
            id: "guia-fraccionaria".to_string(),
            duracion: duracion(240, ritmo),
        }];

        // Recortar al entero: 10 s -> floor(10 * 24000/1001) = 239 fotogramas.
        solicitud.politica_fraccionario = PoliticaFraccionario::RecortarAlEntero;
        let recorte = preparar(&catalogo, &solicitud, "2026-12-18").expect("preparación local");
        assert_eq!(
            recorte.veredicto,
            Veredicto::Compatible,
            "{:?}",
            recorte.motivos
        );
        let ajuste = &recorte.ajuste_fraccionario;
        assert!(!ajuste.ya_era_entera);
        assert_eq!(ajuste.fotogramas_antes, 240);
        assert_eq!(ajuste.fotogramas_despues, 239);
        assert_eq!(ajuste.diferencia_fotogramas, -1);
        assert_eq!(ajuste.segundos_antes.numerador, 1001);
        assert_eq!(ajuste.segundos_antes.denominador, 100);
        assert_eq!(ajuste.segundos_despues.numerador, 239239);
        assert_eq!(ajuste.segundos_despues.denominador, 24000);
        assert!(ajuste.descripcion.contains("239"), "{}", ajuste.descripcion);

        // Ampliar con margen de 5: techo 11 s -> ceil(11*24000/1001)=264, +5 = 269.
        solicitud.politica_fraccionario = PoliticaFraccionario::AmpliarConMargen {
            margen_fotogramas: 5,
        };
        let ampliado = preparar(&catalogo, &solicitud, "2026-12-18").expect("preparación local");
        assert_eq!(
            ampliado.veredicto,
            Veredicto::Compatible,
            "{:?}",
            ampliado.motivos
        );
        assert_eq!(ampliado.ajuste_fraccionario.fotogramas_despues, 269);
        assert_eq!(ampliado.ajuste_fraccionario.diferencia_fotogramas, 29);

        // Rechazar si fraccionario: incompatible con el motivo nombrado.
        solicitud.politica_fraccionario = PoliticaFraccionario::RechazarSiFraccionario;
        let rechazado = preparar(&catalogo, &solicitud, "2026-12-18").expect("preparación local");
        assert_eq!(rechazado.veredicto, Veredicto::Incompatible);
        assert!(
            rechazado
                .motivos
                .iter()
                .any(|m| m.contains("rechazar_si_fraccionario")),
            "{:?}",
            rechazado.motivos
        );

        // Conservar sin política ante segundos enteros exigidos: también
        // se rechaza, nunca se ajusta en silencio.
        solicitud.politica_fraccionario = PoliticaFraccionario::Conservar;
        let conservado = preparar(&catalogo, &solicitud, "2026-12-18").expect("preparación local");
        assert_eq!(conservado.veredicto, Veredicto::Incompatible);
        assert!(
            conservado
                .motivos
                .iter()
                .any(|m| m.contains("sin ajuste silencioso")),
            "{:?}",
            conservado.motivos
        );
    }

    /// (e) El modo edición conserva la duración exacta de la fuente,
    /// mismo intervalo del reloj, aunque la fuente sea fraccionaria y
    /// se declare una política de recorte.
    #[test]
    fn edicion_conserva_la_duracion_exacta() {
        let catalogo = catalogo_referencia().expect("catálogo de referencia válido");
        let ritmo = Ritmo {
            numerador: 24000,
            denominador: 1001,
        };
        let mut solicitud = base(Modo::Edicion, 240);
        solicitud.fuente = duracion(240, ritmo);
        solicitud.politica_fraccionario = PoliticaFraccionario::RecortarAlEntero;
        solicitud.controles_exigidos = vec![Control::DuracionFuente];

        let plan = preparar(&catalogo, &solicitud, "2026-12-18").expect("preparación local");
        assert_eq!(plan.veredicto, Veredicto::Compatible, "{:?}", plan.motivos);
        assert_eq!(plan.ajuste_fraccionario.fotogramas_antes, 240);
        assert_eq!(plan.ajuste_fraccionario.fotogramas_despues, 240);
        assert_eq!(plan.ajuste_fraccionario.diferencia_fotogramas, 0);
        assert_eq!(plan.segundos_resultantes, plan.segundos_fuente);
        assert_eq!(plan.segundos_resultantes.numerador, 1001);
        assert_eq!(plan.segundos_resultantes.denominador, 100);
        assert_eq!(
            plan.ajuste_fraccionario.politica,
            PoliticaFraccionario::Conservar
        );
        assert!(
            nombres_perdidas(&plan).contains(&"politica_fraccionario"),
            "{:?}",
            nombres_perdidas(&plan)
        );
    }

    /// (f) Catálogo desconocido o fuera de vigencia y control exigido
    /// sin soporte: nunca compatible, siempre con el motivo nombrado.
    #[test]
    fn catalogo_desconocido_y_control_sin_soporte_no_anuncian_compatibilidad() {
        let catalogo = catalogo_referencia().expect("catálogo de referencia válido");
        let mut solicitud = base(Modo::Referencia, 200);
        solicitud.referencias_movimiento = vec![ref_mov("guia-1", 200)];

        // Identificador desconocido: los límites del dato se aplican para
        // diagnosticar, pero el veredicto nunca es compatible.
        let mut desconocido = catalogo.clone();
        desconocido.id = "catalogo-inventado-2099".to_string();
        let plan = preparar(&desconocido, &solicitud, "2026-12-18").expect("preparación local");
        assert_eq!(plan.veredicto, Veredicto::SinVerificar);
        assert_eq!(plan.estado_catalogo, peticion::EstadoCatalogo::Desconocido);
        assert!(
            plan.motivos.iter().any(|m| m.contains("desconocido")),
            "{:?}",
            plan.motivos
        );

        // Fecha de referencia fuera de la ventana de vigencia declarada.
        let plan_fuera = preparar(&catalogo, &solicitud, "2027-01-15").expect("preparación local");
        assert_eq!(plan_fuera.veredicto, Veredicto::SinVerificar);
        assert_eq!(
            plan_fuera.estado_catalogo,
            peticion::EstadoCatalogo::FueraDeVigencia
        );
        assert!(
            plan_fuera
                .motivos
                .iter()
                .any(|m| m.contains("fuera de vigencia")),
            "{:?}",
            plan_fuera.motivos
        );

        // Control exigido sin soporte en el modo: incompatible y la
        // pérdida queda nombrada entre las pérdidas de control.
        let mut texto = base(Modo::TextoAVideo, 125);
        texto.controles_exigidos = vec![Control::Camara];
        let plan_texto = preparar(&catalogo, &texto, "2026-12-18").expect("preparación local");
        assert_eq!(plan_texto.veredicto, Veredicto::Incompatible);
        assert!(
            plan_texto
                .motivos
                .iter()
                .any(|m| m.contains("«camara»") && m.contains("no tiene soporte")),
            "{:?}",
            plan_texto.motivos
        );
        assert!(nombres_perdidas(&plan_texto).contains(&"camara"));

        // Fotograma final pedido en un modo que no lo admite: incompatible.
        let mut imagen = base(Modo::ImagenAVideo, 125);
        imagen.fotograma_inicial = Some("F0000".to_string());
        imagen.fotograma_final = Some("F0124".to_string());
        let plan_imagen = preparar(&catalogo, &imagen, "2026-12-18").expect("preparación local");
        assert_eq!(plan_imagen.veredicto, Veredicto::Incompatible);
        assert!(
            plan_imagen
                .motivos
                .iter()
                .any(|m| m.contains("fotograma final")),
            "{:?}",
            plan_imagen.motivos
        );
        assert!(nombres_perdidas(&plan_imagen).contains(&"fotograma_final"));
    }

    /// El catálogo es un dato sustituible: con el mismo identificador
    /// reconocido pero un límite mayor declarado en los datos, las 13
    /// referencias dejan de rechazarse sin tocar código.
    #[test]
    fn el_catalogo_es_un_dato_sustituible_sin_tocar_codigo() {
        let mut catalogo = catalogo_referencia().expect("catálogo de referencia válido");
        for limite in catalogo.modos.iter_mut() {
            if limite.modo == Modo::Referencia {
                limite.max_referencias_movimiento = 13;
            }
        }
        let mut solicitud = base(Modo::Referencia, 100);
        solicitud.referencias_movimiento = (1..=13)
            .map(|i| ref_mov(&format!("guia-{i:02}"), 100))
            .collect();
        let plan = preparar(&catalogo, &solicitud, "2026-12-18").expect("preparación local");
        assert_eq!(plan.veredicto, Veredicto::Compatible, "{:?}", plan.motivos);
        assert!(plan.division.is_none());
    }

    fn arbol(base_dir: &Path, actual: &Path, salida: &mut BTreeSet<PathBuf>) {
        if let Ok(entradas) = std::fs::read_dir(actual) {
            for entrada in entradas.flatten() {
                let ruta = entrada.path();
                salida.insert(ruta.strip_prefix(base_dir).unwrap_or(&ruta).to_path_buf());
                if ruta.is_dir() {
                    arbol(base_dir, &ruta, salida);
                }
            }
        }
    }

    /// (g) Cero cargas y cero generaciones, verificado por construcción:
    /// el módulo no referencia red ni proceso ni escritura, el manifiesto
    /// de dependencias no declara crate de red, y preparar un plan no
    /// crea ningún fichero.
    #[test]
    fn cero_cargas_cero_generaciones_por_construccion() {
        let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let fuente = std::fs::read_to_string(manifest_dir.join("src/peticion.rs"))
            .expect("leer el módulo bajo prueba");
        for prohibido in [
            "std::net",
            "TcpStream",
            "UdpSocket",
            "reqwest",
            "ureq",
            "std::process",
            "process::Command",
            "fs::write",
            "File::create",
            "OpenOptions",
        ] {
            assert!(
                !fuente.contains(prohibido),
                "el módulo no debe referenciar {prohibido}"
            );
        }
        let manifiesto = std::fs::read_to_string(manifest_dir.join("Cargo.toml"))
            .expect("leer el manifiesto del paquete");
        for prohibido in ["reqwest", "ureq", "hyper", "tokio"] {
            assert!(
                !manifiesto.contains(prohibido),
                "sin dependencia de red: {prohibido}"
            );
        }

        let intercambio =
            std::env::temp_dir().join(format!("sai031-sin-efectos-{}", std::process::id()));
        std::fs::create_dir_all(&intercambio).expect("crear el directorio de observación");
        let antes: BTreeSet<PathBuf> = {
            let mut conjunto = BTreeSet::new();
            arbol(&intercambio, &intercambio, &mut conjunto);
            conjunto
        };

        let catalogo = catalogo_referencia().expect("catálogo de referencia válido");
        let mut solicitud = base(Modo::Referencia, 200);
        solicitud.referencias_movimiento = vec![ref_mov("guia-1", 200)];
        let plan = preparar(&catalogo, &solicitud, "2026-12-18").expect("preparación local");
        let _json = serde_json::to_string(&plan).expect("serializar sin escribir");
        assert_eq!(plan.efectos.cargas, 0);
        assert_eq!(plan.efectos.generaciones, 0);

        let despues: BTreeSet<PathBuf> = {
            let mut conjunto = BTreeSet::new();
            arbol(&intercambio, &intercambio, &mut conjunto);
            conjunto
        };
        assert_eq!(antes, despues, "preparar no debe crear ningún fichero");
        let _ = std::fs::remove_dir(&intercambio);
    }

    /// Los errores estructurales son `Err` con código estable; los
    /// conflictos de compatibilidad son planes con veredicto.
    #[test]
    fn errores_estructurales_distintos_de_incompatibilidades() {
        let catalogo = catalogo_referencia().expect("catálogo de referencia válido");
        let mut solicitud = base(Modo::Referencia, 200);
        solicitud.referencias_movimiento = vec![ref_mov("repetida", 100), ref_mov("repetida", 100)];
        let error = preparar(&catalogo, &solicitud, "2026-12-18").expect_err("duplicada");
        assert_eq!(error.code, peticion::DUPLICATE_ID);

        let error_fecha = preparar(&catalogo, &base(Modo::Referencia, 200), "18/12/2026")
            .expect_err("fecha mal formada");
        assert_eq!(error_fecha.code, peticion::INVALID_ARGUMENT);

        // Rol es el tipo único de SAI-029: los nombres de cable son
        // los mismos en el plan y «movimiento» no es un rol de aspecto.
        assert_eq!(Rol::Estilo.nombre(), "estilo");
        assert_eq!(Rol::Escena.nombre(), "escena");
        assert_eq!(Rol::Sujeto.nombre(), "sujeto");
        assert_eq!(
            serde_json::from_str::<Rol>("\"estilo\"").unwrap(),
            Rol::Estilo
        );
        assert_eq!(
            serde_json::from_str::<Rol>("\"sujeto\"").unwrap(),
            Rol::Sujeto
        );
        assert!(serde_json::from_str::<Rol>("\"movimiento\"").is_err());
    }
}

#[cfg(test)]
mod recibida_wiring_tests {
    use super::{recibida_guia, recibida_procedencia, split_recibida, validar_banderas_recibida};
    use std::path::PathBuf;

    fn args(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    /// SAI-034: las banderas se separan en ambas formas y lo ajeno,
    /// duplicado, vacío o sin valor se rechaza como en `ciego`.
    #[test]
    fn split_recibida_separa_banderas_y_posicionales() {
        let flags = split_recibida(&args(&["comparar", "g.mp4", "reg"])).unwrap();
        assert_eq!(flags.positional, args(&["comparar", "g.mp4", "reg"]));
        assert!(flags.anotacion.is_none());
        assert!(flags.guia_manifiesto.is_none());

        let flags = split_recibida(&args(&[
            "comparar",
            "g.mp4",
            "--anotacion=a.json",
            "reg",
            "--guia-manifiesto",
            "g.manifest.json",
        ]))
        .unwrap();
        assert_eq!(flags.anotacion, Some(PathBuf::from("a.json")));
        assert_eq!(
            flags.guia_manifiesto,
            Some(PathBuf::from("g.manifest.json"))
        );
        assert_eq!(flags.positional, args(&["comparar", "g.mp4", "reg"]));

        let flags = split_recibida(&args(&[
            "importar",
            "g.mp4",
            "r.mp4",
            "reg",
            "--procedencia-origen=generador-x",
            "--procedencia-declara",
            "operadora",
        ]))
        .unwrap();
        assert_eq!(flags.procedencia_origen.as_deref(), Some("generador-x"));
        assert_eq!(flags.procedencia_declara.as_deref(), Some("operadora"));

        assert!(split_recibida(&args(&["--clase="])).is_err());
        assert!(split_recibida(&args(&["--motivo"])).is_err());
        assert!(split_recibida(&args(&["--texto=a", "--texto=b"])).is_err());
        assert!(split_recibida(&args(&["--otra"])).is_err());
    }

    /// SAI-034: cada suboperación admite solo sus banderas y
    /// `clasificar` exige `--clase`, como `ciego --validate`.
    #[test]
    fn validar_banderas_rechaza_las_ajenas_por_suboperacion() {
        let flags = split_recibida(&args(&["importar", "g", "r", "reg"])).unwrap();
        assert!(validar_banderas_recibida("importar", &flags).is_ok());
        let flags = split_recibida(&args(&["importar", "g", "r", "reg", "--clase=otro"])).unwrap();
        assert!(validar_banderas_recibida("importar", &flags).is_err());

        let flags = split_recibida(&args(&["clasificar", "reg", "g.mp4"])).unwrap();
        assert!(validar_banderas_recibida("clasificar", &flags).is_err());
        let flags = split_recibida(&args(&[
            "clasificar",
            "reg",
            "g.mp4",
            "--clase=otro",
            "--texto=t",
        ]))
        .unwrap();
        assert!(validar_banderas_recibida("clasificar", &flags).is_ok());

        let flags = split_recibida(&args(&["previo", "reg", "--motivo=m"])).unwrap();
        assert!(validar_banderas_recibida("previo", &flags).is_err());
        let flags = split_recibida(&args(&["previo", "reg"])).unwrap();
        assert!(validar_banderas_recibida("previo", &flags).is_ok());
        assert!(validar_banderas_recibida("inventada", &flags).is_err());
    }

    /// SAI-034: sin banderas nadie declara un origen concreto en
    /// silencio; las banderas sustituyen ambos valores.
    #[test]
    fn procedencia_por_defecto_queda_declarada() {
        let flags = split_recibida(&args(&[])).unwrap();
        let procedencia = recibida_procedencia(&flags);
        assert_eq!(
            procedencia.origin,
            "sin-origen-declarado (defecto de la CLI recibida)"
        );
        assert_eq!(procedencia.declared_by, "operador via CLI recibida");

        let flags = split_recibida(&args(&[
            "--procedencia-origen=externo",
            "--procedencia-declara=yo",
        ]))
        .unwrap();
        let procedencia = recibida_procedencia(&flags);
        assert_eq!(procedencia.origin, "externo");
        assert_eq!(procedencia.declared_by, "yo");
    }

    /// SAI-034: la guía resuelve su manifiesto explícito o el
    /// hermano `<guia>.manifest.json` si existe; si no, ninguno.
    #[test]
    fn guia_resuelve_el_manifiesto_hermano_si_existe() {
        let dir = std::env::temp_dir().join(format!("saiakera-sai034-guia-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let clip = dir.join("guia.mp4");
        std::fs::write(&clip, b"").unwrap();

        let guia = recibida_guia(clip.to_str().unwrap(), None);
        assert_eq!(guia.manifest, None);

        let sibling = dir.join("guia.manifest.json");
        std::fs::write(&sibling, b"{}").unwrap();
        let guia = recibida_guia(clip.to_str().unwrap(), None);
        assert_eq!(guia.manifest, Some(sibling.clone()));

        let explicito = dir.join("otro.json");
        let guia = recibida_guia(clip.to_str().unwrap(), Some(&explicito));
        assert_eq!(guia.manifest, Some(explicito));

        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod presupuesto_tests {
    // SAI-032: comparador local de presupuestos importados o
    // simulados, sin red ni cuentas, sobre la API cableada en
    // `crate::presupuesto`. Estos tests vivían en
    // `tests/presupuesto.rs` contra la biblioteca provisional
    // `src/lib.rs` mientras `main.rs` estaba reservado: al
    // cablear el comando el módulo se declara en el binario, la
    // biblioteca desaparece y los tests pasan aquí con las
    // mismas aserciones. Fixture simulada: 40 (borrador) + 12
    // (parcial de 3 s) = 52 frente a 40 + 160 (pasada completa)
    // = 200, en `creditos`. La fecha de evaluación se fija
    // siempre aquí (2026-12-18 dentro de la vigencia de la
    // fixture); ningún test lee el reloj.
    use super::presupuesto::{
        Concepto, Escenario, IdentidadCotizada, Importe, InformeComparacion, LineaOferta,
        OFERTA_SIMULADA_JSON, OfertaPresupuesto, ResolucionCotizada, SolicitudComparacion,
        TipoAlternativa, cargar_oferta, comparar, oferta_desde_str, oferta_simulada,
    };
    use std::path::PathBuf;

    const FECHA: &str = "2026-12-18";

    fn importe(cantidad: u64) -> Importe {
        Importe {
            cantidad,
            unidad: "creditos".to_string(),
        }
    }

    fn identidad_actual() -> IdentidadCotizada {
        IdentidadCotizada {
            resolucion: ResolucionCotizada {
                ancho: 1920,
                alto: 1080,
            },
            prompt_id: "prompt-paso-v1".to_string(),
            referencias: vec![
                "guia-movimiento-paso".to_string(),
                "aspecto-puerto-escena".to_string(),
            ],
            calidad_final: "1080p".to_string(),
        }
    }

    fn solicitud_base() -> SolicitudComparacion {
        SolicitudComparacion {
            trabajo_id: "paso-sustituir-plano".to_string(),
            secuencia_id: "paso".to_string(),
            plano_id: "S08".to_string(),
            sustitucion_segundos: 3,
            identidad_actual: identidad_actual(),
            gasto_previo: importe(40),
            reservado: importe(0),
            limite_total: None,
            escenario_elegido: Escenario::PasadaCompleta,
        }
    }

    fn informe_base() -> InformeComparacion {
        comparar(&oferta_simulada().unwrap(), &solicitud_base(), FECHA).unwrap()
    }

    fn linea_mut(oferta: &mut OfertaPresupuesto, concepto: Concepto) -> &mut LineaOferta {
        oferta
            .lineas
            .iter_mut()
            .find(|l| l.concepto == concepto)
            .unwrap()
    }

    fn codigos(informe: &InformeComparacion) -> Vec<String> {
        informe
            .motivos_invalidacion
            .iter()
            .map(|m| m.codigo.clone())
            .collect()
    }

    /// AC1 + AC2: 40 + 12 = 52 frente a 40 + 160 = 200, con el 40
    /// compartido como gasto previo y el máximo adicional separado.
    #[test]
    fn simulada_52_frente_a_200_con_desglose() {
        let informe = informe_base();
        assert!(informe.oferta_valida);
        assert!(informe.motivos_invalidacion.is_empty());
        assert!(!informe.requiere_oferta_nueva);
        assert!(informe.es_simulado);
        assert_eq!(informe.oferta_id, "oferta-simulada-paso-2026-12");

        let parcial = &informe.escenario_borrador_parcial;
        assert!(parcial.comparable);
        assert_eq!(parcial.gasto_previo, importe(40));
        assert_eq!(parcial.reservado, importe(0));
        assert_eq!(parcial.maximo_adicional, Some(importe(12)));
        assert_eq!(parcial.total, Some(importe(52)));
        assert!(parcial.total_minimo_conocido.is_none());
        assert_eq!(parcial.calidad_final.as_deref(), Some("480p"));
        assert_eq!(
            parcial.descripcion,
            "40 creditos (gasto previo) + 0 creditos (reservado) + 12 creditos (sustitución parcial de 3 s; cotización) = 52 creditos"
        );

        let completa = &informe.escenario_pasada_completa;
        assert!(completa.comparable);
        assert_eq!(completa.gasto_previo, importe(40));
        assert_eq!(completa.reservado, importe(0));
        assert_eq!(completa.maximo_adicional, Some(importe(160)));
        assert_eq!(completa.total, Some(importe(200)));
        assert_eq!(completa.calidad_final.as_deref(), Some("1080p"));

        let diferencia = informe
            .diferencia_entre_maximos_adicionales
            .as_ref()
            .unwrap();
        assert_eq!(diferencia.borrador_parcial, importe(12));
        assert_eq!(diferencia.pasada_completa, importe(160));
        assert_eq!(diferencia.diferencia_completa_menos_parcial, 148);
        assert_eq!(diferencia.unidad, "creditos");
    }

    /// AC1: las calidades finales difieren (480p frente a 1080p) y el
    /// informe lo advierte nombrando ambas; si coinciden, no hay aviso.
    #[test]
    fn aviso_de_calidades_solo_cuando_difieren() {
        let informe = informe_base();
        let aviso = informe.aviso_calidades.as_ref().unwrap();
        assert_eq!(
            aviso.calidad_final_borrador_parcial.as_deref(),
            Some("480p")
        );
        assert_eq!(
            aviso.calidad_final_pasada_completa.as_deref(),
            Some("1080p")
        );
        assert!(aviso.mensaje.contains("480p") && aviso.mensaje.contains("1080p"));

        let mut oferta = oferta_simulada().unwrap();
        linea_mut(&mut oferta, Concepto::SustitucionParcial).calidad_final =
            Some("1080p".to_string());
        let informe = comparar(&oferta, &solicitud_base(), FECHA).unwrap();
        assert!(informe.aviso_calidades.is_none());
        let json = serde_json::to_string(&informe).unwrap();
        assert!(!json.contains("aviso_calidades"), "{json}");
    }

    /// AC2: lo reservado se desglosa en ambos totales, nunca se funde
    /// con el gasto previo ni con el máximo adicional.
    #[test]
    fn reservado_se_desglosa_en_ambos_scenarios() {
        let mut solicitud = solicitud_base();
        solicitud.reservado = importe(5);
        let informe = comparar(&oferta_simulada().unwrap(), &solicitud, FECHA).unwrap();
        assert_eq!(informe.escenario_borrador_parcial.reservado, importe(5));
        assert_eq!(informe.escenario_borrador_parcial.total, Some(importe(57)));
        assert_eq!(informe.escenario_pasada_completa.total, Some(importe(205)));
        assert_eq!(
            informe.escenario_pasada_completa.maximo_adicional,
            Some(importe(160))
        );
    }

    /// AC2: una línea sin cotizar jamás vale cero: el total queda como
    /// suelo «al menos» y el escenario, no comparable, con la línea
    /// nombrada.
    #[test]
    fn sin_cotizar_nunca_es_cero() {
        let mut oferta = oferta_simulada().unwrap();
        linea_mut(&mut oferta, Concepto::SustitucionParcial).importe = None;
        let informe = comparar(&oferta, &solicitud_base(), FECHA).unwrap();
        let parcial = &informe.escenario_borrador_parcial;
        assert!(!parcial.comparable);
        assert!(parcial.maximo_adicional.is_none());
        assert!(parcial.total.is_none());
        assert_eq!(parcial.total_minimo_conocido, Some(importe(40)));
        assert_eq!(parcial.lineas_sin_cotizar.len(), 1);
        assert_eq!(
            parcial.lineas_sin_cotizar[0].concepto,
            "sustitucion_parcial"
        );
        assert!(parcial.descripcion.contains("al menos 40 creditos"));
        // El otro escenario sí se cierra y la diferencia ya no existe.
        assert_eq!(informe.escenario_pasada_completa.total, Some(importe(200)));
        assert!(informe.diferencia_entre_maximos_adicionales.is_none());

        // Línea ausente por completo: mismo trato, concepto nombrado.
        let mut oferta = oferta_simulada().unwrap();
        oferta
            .lineas
            .retain(|l| l.concepto != Concepto::PasadaCompleta);
        let informe = comparar(&oferta, &solicitud_base(), FECHA).unwrap();
        let completa = &informe.escenario_pasada_completa;
        assert!(!completa.comparable);
        assert_eq!(completa.lineas_sin_cotizar[0].concepto, "pasada_completa");
        assert_eq!(informe.escenario_borrador_parcial.total, Some(importe(52)));
    }

    /// AC3: invalidación por resolución, prompt, referencias, calidad,
    /// trabajo y caducidad, cada una con su motivo exacto y sin
    /// reutilizar importes.
    #[test]
    fn invalidacion_por_cada_causa_con_motivo_exacto() {
        type Caso = (
            &'static str,
            Box<dyn Fn(&mut SolicitudComparacion) -> String>,
        );
        let casos: Vec<Caso> = vec![
            (
                "resolucion_distinta",
                Box::new(|s| {
                    s.identidad_actual.resolucion = ResolucionCotizada {
                        ancho: 1280,
                        alto: 720,
                    };
                    FECHA.to_string()
                }),
            ),
            (
                "prompt_distinto",
                Box::new(|s| {
                    s.identidad_actual.prompt_id = "prompt-paso-v2".to_string();
                    FECHA.to_string()
                }),
            ),
            (
                "referencias_distintas",
                Box::new(|s| {
                    s.identidad_actual.referencias = vec!["guia-movimiento-paso".to_string()];
                    FECHA.to_string()
                }),
            ),
            (
                "calidad_distinta",
                Box::new(|s| {
                    s.identidad_actual.calidad_final = "720p".to_string();
                    FECHA.to_string()
                }),
            ),
            (
                "trabajo_distinto",
                Box::new(|s| {
                    s.trabajo_id = "otro-trabajo".to_string();
                    FECHA.to_string()
                }),
            ),
            ("oferta_caducada", Box::new(|_s| "2027-01-15".to_string())),
            (
                "oferta_aun_no_vigente",
                Box::new(|_s| "2026-11-01".to_string()),
            ),
        ];
        for (codigo, aplicar) in casos {
            let mut solicitud = solicitud_base();
            let oferta = oferta_simulada().unwrap();
            let fecha = aplicar(&mut solicitud);
            let informe = comparar(&oferta, &solicitud, &fecha).unwrap();
            assert!(!informe.oferta_valida, "{codigo}");
            assert!(informe.requiere_oferta_nueva, "{codigo}");
            assert!(
                codigos(&informe).contains(&codigo.to_string()),
                "{codigo}: {:?}",
                codigos(&informe)
            );
            // Ningún importe cotizado se reutiliza tras invalidar.
            assert!(
                informe.escenario_borrador_parcial.total.is_none(),
                "{codigo}"
            );
            assert!(
                informe.escenario_pasada_completa.total.is_none(),
                "{codigo}"
            );
            assert!(!informe.escenario_borrador_parcial.comparable, "{codigo}");
            assert!(informe.aviso_limite.is_none(), "{codigo}");
            assert!(informe.alternativa_local.is_none(), "{codigo}");
        }
        // El motivo de resolución nombra ambos lados.
        let mut solicitud = solicitud_base();
        solicitud.identidad_actual.resolucion = ResolucionCotizada {
            ancho: 1280,
            alto: 720,
        };
        let informe = comparar(&oferta_simulada().unwrap(), &solicitud, FECHA).unwrap();
        let mensaje = &informe.motivos_invalidacion[0].mensaje;
        assert!(
            mensaje.contains("1920x1080") && mensaje.contains("1280x720"),
            "{mensaje}"
        );
    }

    /// AC3: límite justo (el total lo iguala) no genera exceso ni
    /// alternativa.
    #[test]
    fn limite_justo_no_genera_exceso() {
        let mut solicitud = solicitud_base();
        solicitud.limite_total = Some(importe(200));
        let informe = comparar(&oferta_simulada().unwrap(), &solicitud, FECHA).unwrap();
        assert!(informe.aviso_limite.is_none());
        assert!(informe.alternativa_local.is_none());
    }

    /// AC3: límite insuficiente muestra el exceso exacto y ofrece la
    /// alternativa local ya cotizada (parcial, total 52 desglosado).
    #[test]
    fn limite_insuficiente_exceso_y_alternativa_parcial() {
        let mut solicitud = solicitud_base();
        solicitud.limite_total = Some(importe(150));
        let informe = comparar(&oferta_simulada().unwrap(), &solicitud, FECHA).unwrap();
        let aviso = informe.aviso_limite.as_ref().unwrap();
        assert_eq!(aviso.escenario_elegido, Escenario::PasadaCompleta);
        assert_eq!(aviso.total_escenario_elegido, importe(200));
        assert_eq!(aviso.limite, importe(150));
        assert_eq!(aviso.exceso, importe(50));
        assert!(aviso.mensaje.contains("50 creditos"));

        let alternativa = informe.alternativa_local.as_ref().unwrap();
        assert_eq!(alternativa.tipo, TipoAlternativa::SustitucionParcial);
        assert_eq!(alternativa.tipo.nombre(), "sustitucion_parcial");
        assert_eq!(alternativa.gasto_previo, importe(40));
        assert_eq!(alternativa.reservado, importe(0));
        assert_eq!(alternativa.maximo_adicional, importe(12));
        assert_eq!(alternativa.total, importe(52));
        assert!(alternativa.dentro_del_limite);
        assert_eq!(alternativa.calidad_final.as_deref(), Some("480p"));
    }

    /// AC3: si ni la parcial cabe en el límite, la alternativa local es
    /// quedarse en el borrador, sin gasto nuevo.
    #[test]
    fn limite_bajo_alternativa_quedarse_en_el_borrador() {
        let mut solicitud = solicitud_base();
        solicitud.limite_total = Some(importe(40));
        let informe = comparar(&oferta_simulada().unwrap(), &solicitud, FECHA).unwrap();
        assert_eq!(informe.aviso_limite.as_ref().unwrap().exceso, importe(160));
        let alternativa = informe.alternativa_local.as_ref().unwrap();
        assert_eq!(alternativa.tipo, TipoAlternativa::QuedarseEnElBorrador);
        assert_eq!(alternativa.maximo_adicional, importe(0));
        assert_eq!(alternativa.total, importe(40));
        assert!(alternativa.dentro_del_limite);
        assert_eq!(alternativa.calidad_final.as_deref(), Some("480p"));

        // Elegida la parcial con límite 50: exceso 2 y misma salida.
        let mut solicitud = solicitud_base();
        solicitud.escenario_elegido = Escenario::BorradorParcial;
        solicitud.limite_total = Some(importe(50));
        let informe = comparar(&oferta_simulada().unwrap(), &solicitud, FECHA).unwrap();
        assert_eq!(informe.aviso_limite.as_ref().unwrap().exceso, importe(2));
        assert_eq!(
            informe.alternativa_local.as_ref().unwrap().tipo,
            TipoAlternativa::QuedarseEnElBorrador
        );
    }

    /// AC2 (f): ninguna salida presenta la cotización como cargo; los
    /// nombres de campo lo impiden y el JSON serializado tampoco
    /// contiene esas palabras.
    #[test]
    fn ninguna_salida_presenta_la_cotizacion_como_cargo() {
        let mut solicitud = solicitud_base();
        solicitud.limite_total = Some(importe(150));
        let informe = comparar(&oferta_simulada().unwrap(), &solicitud, FECHA).unwrap();
        let json = serde_json::to_string_pretty(&informe).unwrap();
        for palabra in ["cobrado", "pagado", "\"cargo\""] {
            assert!(
                !json.contains(palabra),
                "el informe contiene «{palabra}»:\n{json}"
            );
        }
        assert_eq!(informe.naturaleza.nombre(), "cotizacion");
        assert!(json.contains("\"naturaleza\": \"cotizacion\""));
        assert!(json.contains("\"es_simulado\": true"));
        assert!(json.contains("\"unidad\": \"creditos\""));
    }

    /// AC2: mezclar unidades al sumar es un error explícito con código
    /// estable, tanto en el reservado como en el límite.
    #[test]
    fn unidades_mezcladas_es_error_explicito() {
        let mut solicitud = solicitud_base();
        solicitud.reservado = Importe {
            cantidad: 5,
            unidad: "euros".to_string(),
        };
        let error = comparar(&oferta_simulada().unwrap(), &solicitud, FECHA).unwrap_err();
        assert_eq!(error.code, "unidades_mezcladas");

        let mut solicitud = solicitud_base();
        solicitud.limite_total = Some(Importe {
            cantidad: 150,
            unidad: "euros".to_string(),
        });
        let error = comparar(&oferta_simulada().unwrap(), &solicitud, FECHA).unwrap_err();
        assert_eq!(error.code, "unidades_mezcladas");
    }

    /// Un importe sin unidad exacta no es utilizable, y la fecha de
    /// evaluación debe tener forma de fecha.
    #[test]
    fn importe_sin_unidad_y_fecha_invalida_son_error() {
        let mut solicitud = solicitud_base();
        solicitud.gasto_previo = Importe {
            cantidad: 40,
            unidad: String::new(),
        };
        let error = comparar(&oferta_simulada().unwrap(), &solicitud, FECHA).unwrap_err();
        assert_eq!(error.code, "invalid_argument");
        assert_eq!(error.path.as_deref(), Some("gasto_previo.unidad"));

        let error =
            comparar(&oferta_simulada().unwrap(), &solicitud_base(), "18/12/2026").unwrap_err();
        assert_eq!(error.code, "invalid_argument");
        assert_eq!(error.path.as_deref(), Some("fecha_evaluacion"));
    }

    /// Vías de entrada: texto JSON y fichero local; un esquema ajeno o
    /// un fichero ausente son errores de oferta, nunca un informe.
    #[test]
    fn oferta_desde_texto_y_desde_fichero() {
        let desde_texto = oferta_desde_str(OFERTA_SIMULADA_JSON).unwrap();
        assert_eq!(desde_texto.oferta_id, "oferta-simulada-paso-2026-12");
        assert_eq!(desde_texto.origen.nombre(), "simulado");

        let ruta: PathBuf = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/presupuesto-simulado-40-160-12.json");
        let desde_fichero = cargar_oferta(&ruta).unwrap();
        assert_eq!(desde_fichero, desde_texto);

        let ausente = ruta.with_file_name("no-existe-sai032.json");
        let error = cargar_oferta(&ausente).unwrap_err();
        assert_eq!(error.code, "invalid_oferta");

        let error = oferta_desde_str("{\"schema\": \"otra.cosa.v9\"}").unwrap_err();
        assert_eq!(error.code, "invalid_oferta");
        let error = oferta_desde_str("no es json").unwrap_err();
        assert_eq!(error.code, "invalid_oferta");
    }

    /// Imprime el informe simulado completo para lectura humana en la
    /// evidencia de la ejecución (salida de test con --nocapture).
    #[test]
    fn mostrar_informe_simulado() {
        let json = serde_json::to_string_pretty(&informe_base()).unwrap();
        println!("{json}");
    }

    fn args(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    /// SAI-032 (cableado): `--fecha` en ambas formas y `--simulada`
    /// se separan de los posicionales; lo ajeno, duplicado o vacío
    /// se rechaza como en `peticion`.
    #[test]
    fn split_presupuesto_separa_fecha_simulada_y_posicionales() {
        let (fecha, simulada, pos) =
            super::split_presupuesto(&args(&["o.json", "s.json"])).unwrap();
        assert_eq!(fecha, None);
        assert!(!simulada);
        assert_eq!(pos, args(&["o.json", "s.json"]));

        let (fecha, simulada, pos) =
            super::split_presupuesto(&args(&["--simulada", "s.json", "--fecha=2026-12-18"]))
                .unwrap();
        assert_eq!(fecha.as_deref(), Some("2026-12-18"));
        assert!(simulada);
        assert_eq!(pos, args(&["s.json"]));

        let (fecha, _, _) =
            super::split_presupuesto(&args(&["--fecha", "2026-12-18", "s.json"])).unwrap();
        assert_eq!(fecha.as_deref(), Some("2026-12-18"));
        assert!(super::split_presupuesto(&args(&["--fecha="])).is_err());
        assert!(super::split_presupuesto(&args(&["--fecha"])).is_err());
        assert!(
            super::split_presupuesto(&args(&["--fecha=2026-01-01", "--fecha=2026-01-02"])).is_err()
        );
        assert!(super::split_presupuesto(&args(&["--simulada", "--simulada"])).is_err());
        assert!(super::split_presupuesto(&args(&["--otra"])).is_err());
    }

    /// Solicitud sintética como JSON de fichero, coherente con la
    /// fixture simulada (identidad actual igual a la cotizada,
    /// gasto previo 40 creditos, escenario pasada completa).
    fn solicitud_json(limite_total: Option<u64>) -> String {
        let mut valor = serde_json::json!({
            "trabajo_id": "paso-sustituir-plano",
            "secuencia_id": "paso",
            "plano_id": "S08",
            "sustitucion_segundos": 3,
            "identidad_actual": {
                "resolucion": {"ancho": 1920, "alto": 1080},
                "prompt_id": "prompt-paso-v1",
                "referencias": ["guia-movimiento-paso", "aspecto-puerto-escena"],
                "calidad_final": "1080p"
            },
            "gasto_previo": {"cantidad": 40, "unidad": "creditos"},
            "reservado": {"cantidad": 0, "unidad": "creditos"},
            "escenario_elegido": "pasada_completa"
        });
        if let Some(cantidad) = limite_total {
            valor["limite_total"] = serde_json::json!({"cantidad": cantidad, "unidad": "creditos"});
        }
        valor.to_string()
    }

    /// SAI-032 (cableado): la solicitud entra como JSON (como por
    /// fichero en el comando) y la comparación da 52 frente a 200
    /// con el aviso de calidades 480p/1080p y naturaleza cotizacion.
    #[test]
    fn solicitud_json_sintetica_compara_52_frente_a_200() {
        let solicitud: SolicitudComparacion = serde_json::from_str(&solicitud_json(None)).unwrap();
        let informe = comparar(&oferta_simulada().unwrap(), &solicitud, FECHA).unwrap();
        assert!(informe.es_simulado);
        assert_eq!(informe.escenario_borrador_parcial.total, Some(importe(52)));
        assert_eq!(informe.escenario_pasada_completa.total, Some(importe(200)));
        let aviso = informe.aviso_calidades.as_ref().unwrap();
        assert_eq!(
            aviso.calidad_final_borrador_parcial.as_deref(),
            Some("480p")
        );
        assert_eq!(
            aviso.calidad_final_pasada_completa.as_deref(),
            Some("1080p")
        );
        assert_eq!(informe.naturaleza.nombre(), "cotizacion");
    }

    /// SAI-032 (cableado): con límite 150 y escenario pasada
    /// completa, el JSON comparado muestra el exceso exacto 50 y
    /// la alternativa local parcial con total 52.
    #[test]
    fn solicitud_json_con_limite_150_exceso_y_alternativa() {
        let solicitud: SolicitudComparacion =
            serde_json::from_str(&solicitud_json(Some(150))).unwrap();
        let informe = comparar(&oferta_simulada().unwrap(), &solicitud, FECHA).unwrap();
        assert_eq!(informe.aviso_limite.as_ref().unwrap().exceso, importe(50));
        let alternativa = informe.alternativa_local.as_ref().unwrap();
        assert_eq!(alternativa.tipo, TipoAlternativa::SustitucionParcial);
        assert_eq!(alternativa.total, importe(52));
    }
}

#[cfg(test)]
mod montaje_wiring_tests {
    use super::{
        MontajeDeclaracionSegmento, modulos, montaje_banderas_normalizacion,
        montaje_fuente_declarada, montaje_fuente_sustituir, montaje_leer_declaracion,
        split_montaje, validar_banderas_montaje,
    };
    use std::path::{Path, PathBuf};

    fn args(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    /// SAI-035: las banderas se separan en ambas formas y lo ajeno,
    /// duplicado, vacío o sin valor se rechaza como en `recibida`.
    #[test]
    fn split_montaje_separa_banderas_y_posicionales() {
        let flags = split_montaje(&args(&["construir", "d.json", "m.json"])).unwrap();
        assert_eq!(flags.positional, args(&["construir", "d.json", "m.json"]));
        assert!(flags.kind.is_none());
        assert!(flags.normalizar.is_none());

        let flags = split_montaje(&args(&[
            "sustituir",
            "v1.json",
            "S09",
            "clip.mp4",
            "v2.json",
            "--kind=guia",
            "--identity",
            "guia:S09",
            "--normalizar=remuestrear_tasa,ajustar_duracion",
            "--declared-by",
            "operadora",
            "--motivo=demo",
        ]))
        .unwrap();
        assert_eq!(
            flags.positional,
            args(&["sustituir", "v1.json", "S09", "clip.mp4", "v2.json"])
        );
        assert_eq!(flags.kind.as_deref(), Some("guia"));
        assert_eq!(flags.identity.as_deref(), Some("guia:S09"));
        assert_eq!(
            flags.normalizar.as_deref(),
            Some("remuestrear_tasa,ajustar_duracion")
        );
        assert_eq!(flags.declared_by.as_deref(), Some("operadora"));
        assert_eq!(flags.motivo.as_deref(), Some("demo"));

        assert!(split_montaje(&args(&["--kind="])).is_err());
        assert!(split_montaje(&args(&["--motivo"])).is_err());
        assert!(split_montaje(&args(&["--kind=local", "--kind=guia"])).is_err());
        assert!(split_montaje(&args(&["--otra"])).is_err());
    }

    /// SAI-035: solo `sustituir` admite banderas; la identidad solo
    /// va con guía y la decisión de normalización llega completa o
    /// no llega, como `--validate` en `ciego`.
    #[test]
    fn validar_banderas_rechaza_las_ajenas_por_suboperacion() {
        for sub in ["construir", "revertir", "uniones", "exportar"] {
            let flags = split_montaje(&args(&[sub, "x"])).unwrap();
            assert!(validar_banderas_montaje(sub, &flags).is_ok(), "{sub}");
            let flags = split_montaje(&args(&[sub, "x", "--kind=local"])).unwrap();
            assert!(validar_banderas_montaje(sub, &flags).is_err(), "{sub}");
        }

        let base = ["sustituir", "v1.json", "S09", "c.mp4", "v2.json"];
        let con = |extra: &[&str]| {
            let mut items = base.to_vec();
            items.extend_from_slice(extra);
            split_montaje(&args(&items)).unwrap()
        };
        assert!(validar_banderas_montaje("sustituir", &con(&[])).is_ok());
        assert!(validar_banderas_montaje("sustituir", &con(&["--kind=recibida"])).is_ok());
        assert!(validar_banderas_montaje("sustituir", &con(&["--identity=x"])).is_err());
        assert!(validar_banderas_montaje("sustituir", &con(&["--kind=guia"])).is_err());
        assert!(
            validar_banderas_montaje("sustituir", &con(&["--kind=guia", "--identity=x"])).is_ok()
        );
        assert!(
            validar_banderas_montaje("sustituir", &con(&["--kind=recibida", "--identity=x"]))
                .is_err()
        );
        assert!(validar_banderas_montaje("sustituir", &con(&["--kind=inventada"])).is_err());
        assert!(
            validar_banderas_montaje("sustituir", &con(&["--normalizar=remuestrear_tasa"]))
                .is_err()
        );
        assert!(
            validar_banderas_montaje(
                "sustituir",
                &con(&["--normalizar=remuestrear_tasa", "--declared-by=yo"])
            )
            .is_err()
        );
        assert!(
            validar_banderas_montaje(
                "sustituir",
                &con(&[
                    "--normalizar=remuestrear_tasa",
                    "--declared-by=yo",
                    "--motivo=m"
                ])
            )
            .is_ok()
        );
        assert!(validar_banderas_montaje("sustituir", &con(&["--declared-by=yo"])).is_err());
        assert!(validar_banderas_montaje("sustituir", &con(&["--motivo=m"])).is_err());

        let flags = split_montaje(&args(&["inventada", "x"])).unwrap();
        assert!(validar_banderas_montaje("inventada", &flags).is_err());
    }

    /// SAI-035: la lista de `--normalizar` se separa por comas y un
    /// nombre desconocido o vacío se rechaza nombrándolo.
    #[test]
    fn normalizar_separa_banderas_y_rechaza_las_desconocidas() {
        assert_eq!(
            montaje_banderas_normalizacion("remuestrear_tasa").unwrap(),
            (true, false, false)
        );
        assert_eq!(
            montaje_banderas_normalizacion("remuestrear_tasa,ajustar_duracion").unwrap(),
            (true, false, true)
        );
        assert_eq!(
            montaje_banderas_normalizacion("escalar_recortar_geometria, remuestrear_tasa").unwrap(),
            (true, true, false)
        );
        assert!(montaje_banderas_normalizacion("inventada").is_err());
        assert!(montaje_banderas_normalizacion("remuestrear_tasa,").is_err());
        assert!(montaje_banderas_normalizacion("").is_err());
    }

    fn segmento(json: &str) -> MontajeDeclaracionSegmento {
        serde_json::from_str(json).unwrap()
    }

    /// SAI-035: cada clase de fuente declarada exige sus campos y
    /// rechaza los ajenos; las rutas se resuelven contra el
    /// directorio de la declaración.
    #[test]
    fn declaracion_exige_los_campos_de_su_clase() {
        let base = Path::new("dir-decl");
        let local = montaje_fuente_declarada(
            base,
            &segmento(r#"{"shot":"S01","kind":"local","path":"S01.mp4"}"#),
        )
        .unwrap();
        assert_eq!(local.kind, modulos::montaje::SourceKind::Local);
        assert_eq!(local.path, PathBuf::from("dir-decl/S01.mp4"));
        assert!(local.identity.is_none());

        let guia = montaje_fuente_declarada(
            base,
            &segmento(r#"{"shot":"S01","kind":"guia","path":"S01.mp4","identity":"guia:S01"}"#),
        )
        .unwrap();
        assert_eq!(guia.kind, modulos::montaje::SourceKind::Guia);
        assert_eq!(guia.identity.as_deref(), Some("guia:S01"));

        let sin_identidad = montaje_fuente_declarada(
            base,
            &segmento(r#"{"shot":"S01","kind":"guia","path":"S01.mp4"}"#),
        )
        .unwrap_err();
        assert!(sin_identidad.to_string().contains("identity"));

        for json in [
            r#"{"shot":"S01","kind":"local","path":"S01.mp4","identity":"x"}"#,
            r#"{"shot":"S01","kind":"local","path":"S01.mp4","record":"r"}"#,
            r#"{"shot":"S01","kind":"local"}"#,
            r#"{"shot":"S01","kind":"guia","path":"S01.mp4","record":"r","identity":"x"}"#,
            r#"{"shot":"S01","kind":"recibida","record":"r","path":"S01.mp4"}"#,
            r#"{"shot":"S01","kind":"recibida","path":"S01.mp4"}"#,
            r#"{"shot":"S01","kind":"otra","path":"S01.mp4"}"#,
        ] {
            assert!(
                montaje_fuente_declarada(base, &segmento(json)).is_err(),
                "debía rechazar: {json}"
            );
        }
        // `recibida` con sus campos sí pasa la validación de la CLI y
        // falla al cargar el registro, que no existe en la prueba.
        assert!(
            montaje_fuente_declarada(
                base,
                &segmento(r#"{"shot":"S01","kind":"recibida","record":"sin-registro"}"#),
            )
            .is_err()
        );
        // Campos desconocidos: la declaración no los tolera.
        assert!(
            serde_json::from_str::<MontajeDeclaracionSegmento>(
                r#"{"shot":"S01","kind":"local","path":"S01.mp4","frames":72}"#
            )
            .is_err()
        );
    }

    /// SAI-035: la declaración completa se lee y su esquema se
    /// comprueba antes de medir; un esquema distinto se rechaza.
    #[test]
    fn declaracion_completa_exige_su_esquema() {
        let ruta =
            std::env::temp_dir().join(format!("saiakera-sai035-decl-{}.json", std::process::id()));
        let valida = r#"{
            "schema": "saiakera.montaje-declaracion.v1",
            "id": "paso-demo",
            "fps_num": 24,
            "fps_den": 1,
            "width": 256,
            "height": 144,
            "segments": [{"shot": "S01", "kind": "local", "path": "S01.mp4"}]
        }"#;
        std::fs::write(&ruta, valida).unwrap();
        let declaracion = montaje_leer_declaracion(&ruta).unwrap();
        assert_eq!(declaracion.id, "paso-demo");
        assert_eq!(declaracion.segments.len(), 1);
        assert!(declaracion.sound.is_none());

        let otro_esquema = valida.replace("montaje-declaracion.v1", "montaje-declaracion.v0");
        std::fs::write(&ruta, otro_esquema).unwrap();
        let err = montaje_leer_declaracion(&ruta).unwrap_err();
        assert!(err.to_string().contains("montaje-declaracion.v1"));

        let _ = std::fs::remove_file(&ruta);
    }

    /// SAI-035: FUENTE de `sustituir` se resuelve por clase; la guía
    /// exige identidad incluso al construir la fuente.
    #[test]
    fn fuente_sustituir_resuelve_la_clase() {
        let flags = split_montaje(&args(&["sustituir", "v1", "S09", "c.mp4", "v2"])).unwrap();
        let local = montaje_fuente_sustituir("c.mp4", &flags).unwrap();
        assert_eq!(local.kind, modulos::montaje::SourceKind::Local);
        assert_eq!(local.path, PathBuf::from("c.mp4"));

        let flags = split_montaje(&args(&[
            "sustituir",
            "v1",
            "S09",
            "c.mp4",
            "v2",
            "--kind=guia",
        ]))
        .unwrap();
        assert!(montaje_fuente_sustituir("c.mp4", &flags).is_err());

        let flags = split_montaje(&args(&[
            "sustituir",
            "v1",
            "S09",
            "c.mp4",
            "v2",
            "--kind=guia",
            "--identity=guia:S09",
        ]))
        .unwrap();
        let guia = montaje_fuente_sustituir("c.mp4", &flags).unwrap();
        assert_eq!(guia.kind, modulos::montaje::SourceKind::Guia);
        assert_eq!(guia.identity.as_deref(), Some("guia:S09"));

        let flags = split_montaje(&args(&[
            "sustituir",
            "v1",
            "S09",
            "reg",
            "v2",
            "--kind=recibida",
        ]))
        .unwrap();
        assert!(montaje_fuente_sustituir("sin-registro", &flags).is_err());

        let flags = split_montaje(&args(&["--kind=inventada"])).unwrap();
        assert!(montaje_fuente_sustituir("c.mp4", &flags).is_err());
    }
}

#[cfg(test)]
mod autorizacion_tests {
    // SAI-033: simulador local persistente de autorización,
    // reserva, conciliación y cancelación, ejercitado con dos
    // clientes (dos instancias del almacén sobre el mismo
    // directorio) y un proveedor falso en proceso. Estos tests
    // vivían en `tests/autorizacion.rs` contra la biblioteca
    // provisional `src/lib.rs` mientras `main.rs` estaba
    // reservado: al cablear el comando el módulo se declara en
    // el binario, la biblioteca desaparece y los tests pasan
    // aquí con las mismas aserciones (solo cambian los caminos
    // `saiakera::` por `super::`). Sin red ni cargos reales. Las
    // fechas se inyectan siempre (2026-12-18 dentro de la
    // vigencia declarada); ningún test lee el reloj. Los estados
    // viven en subdirectorios del worktree
    // (`target/test-state-sai033/…`). Al final van los tests del
    // cableado CLI (split, tope, clasificación y flujo con los
    // helpers del despacho).
    use super::autorizacion::{
        AlmacenAutorizacion, Denegacion, EstadoOperacion, FONDOS_INSUFICIENTES, IdentidadIntencion,
        MaterialAutorizado, OPERACION_YA_CONFIRMADA, PERMISO_DENEGADO, RESPUESTA_INVALIDA,
        RespuestaProgramada, RespuestaProveedor, ResultadoEnvio, ResultadoProveedor, TipoAsiento,
        VIGENCIA_EXPIRADA, Vigencia, operacion_id_para,
    };
    use super::presupuesto::{IdentidadCotizada, Importe, ResolucionCotizada};
    use std::path::PathBuf;

    const FECHA: &str = "2026-12-18";

    fn importe(cantidad: u64) -> Importe {
        Importe {
            cantidad,
            unidad: "creditos".to_string(),
        }
    }

    fn hash_de(semilla: &str) -> String {
        blake3::hash(semilla.as_bytes()).to_hex().to_string()
    }

    fn intencion(trabajo_id: &str, cantidad: u64) -> IdentidadIntencion {
        IdentidadIntencion {
            trabajo_id: trabajo_id.to_string(),
            base_revision: "rev-0001".to_string(),
            identidad_cotizada: IdentidadCotizada {
                resolucion: ResolucionCotizada {
                    ancho: 1920,
                    alto: 1080,
                },
                prompt_id: format!("prompt-{trabajo_id}"),
                referencias: vec!["ref-a".to_string(), "ref-b".to_string()],
                calidad_final: "1080p".to_string(),
            },
            materiales: vec![MaterialAutorizado {
                identificador: "material-1".to_string(),
                blake3_hex: hash_de(&format!("material-{trabajo_id}")),
                tamano_bytes: 128,
            }],
            importe: importe(cantidad),
            cuenta_destino_id: "cuenta-destino-a".to_string(),
            vigencia: Vigencia {
                desde: "2026-12-01".to_string(),
                hasta: "2026-12-31".to_string(),
            },
            permiso_envio: true,
        }
    }

    /// Directorio de estado propio de cada test, bajo el worktree.
    fn directorio(nombre: &str) -> PathBuf {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target/test-state-sai033")
            .join(format!("{nombre}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    fn abrir(dir: &std::path::Path, tope: u64) -> AlmacenAutorizacion {
        AlmacenAutorizacion::abrir(dir.to_path_buf(), importe(tope)).expect("abrir el almacén")
    }

    fn assert_invariante(almacen: &AlmacenAutorizacion, tope: u64) {
        let libro = almacen.estado_actual().expect("leer el libro");
        assert!(
            libro.comprometido_cantidad() <= tope,
            "comprometido {} supera el tope {tope}",
            libro.comprometido_cantidad()
        );
        assert_eq!(
            almacen.comprometido().expect("comprometido").cantidad,
            libro.comprometido_cantidad()
        );
    }

    #[test]
    fn ac1_saldo_20_dos_trabajos_de_12_solo_uno_reserva() {
        let dir = directorio("ac1");
        let cliente_a = abrir(&dir, 20);
        let cliente_b = abrir(&dir, 20);
        let trabajo_x = intencion("trabajo-x", 12);
        let trabajo_y = intencion("trabajo-y", 12);

        let reserva = cliente_a
            .autorizar("cliente-a", &trabajo_x, FECHA)
            .expect("A reserva X de 12 con saldo 20");
        assert!(reserva.creada);
        assert_eq!(reserva.comprometido, importe(12));
        assert_eq!(reserva.operacion.estado, EstadoOperacion::Reservada);
        assert_invariante(&cliente_b, 20);

        // B compite por otro trabajo distinto de 12: rechazado por tope,
        // sin tocar lo reservado por A.
        let rechazo = cliente_b
            .autorizar("cliente-b", &trabajo_y, FECHA)
            .expect_err("Y no cabe");
        assert_eq!(rechazo.code, FONDOS_INSUFICIENTES);
        assert_invariante(&cliente_a, 20);
        let libro = cliente_a.estado_actual().expect("libro");
        assert_eq!(libro.operaciones.len(), 1);
        assert_eq!(libro.comprometido_cantidad(), 12);
        assert!(
            libro
                .denegaciones
                .iter()
                .any(|d: &Denegacion| d.motivo == "fondos_insuficientes")
        );

        // Repetir la misma intención (mismo cliente u otro) devuelve la
        // operación existente: ni id nuevo ni segunda reserva.
        for (cliente, quien) in [(&cliente_a, "cliente-a"), (&cliente_b, "cliente-b")] {
            let repetida = cliente
                .autorizar(quien, &trabajo_x, FECHA)
                .expect("replay de X");
            assert!(!repetida.creada);
            assert_eq!(
                repetida.operacion.operacion_id,
                reserva.operacion.operacion_id
            );
            assert_eq!(repetida.comprometido, importe(12));
            assert_invariante(cliente, 20);
        }
        assert_eq!(
            cliente_b.estado_actual().expect("libro").operaciones.len(),
            1
        );
    }

    #[test]
    fn ac2_timeout_persiste_tras_reinicio_y_concilia_una_sola_vez() {
        let dir = directorio("ac2");
        let mut proveedor = super::autorizacion::ProveedorFalso::nuevo();
        proveedor.programar(RespuestaProgramada::TimeoutTrasEnvio);
        let operacion_id;
        {
            let almacen = abrir(&dir, 20);
            let reserva = almacen
                .autorizar("cliente-a", &intencion("trabajo-x", 12), FECHA)
                .expect("reservar X");
            operacion_id = reserva.operacion.operacion_id.clone();
            let envio = almacen
                .enviar("cliente-a", &operacion_id, FECHA, &mut proveedor)
                .expect("enviar con timeout");
            assert!(
                matches!(envio, ResultadoEnvio::Incierta(ref op) if op.estado == EstadoOperacion::EnviadaIncierta)
            );
            assert_eq!(proveedor.llamadas(), 1);
            assert_eq!(proveedor.envios().len(), 1);
            assert_invariante(&almacen, 20);
        }
        let bytes_antes = std::fs::read(abrir(&dir, 20).ruta_libro()).expect("leer estado");

        // Reinicio: nueva instancia sobre el mismo directorio. El
        // fichero no cambia al abrir y la operación incierta y su
        // reserva siguen idénticas.
        let almacen = abrir(&dir, 20);
        let bytes_despues = std::fs::read(almacen.ruta_libro()).expect("leer estado");
        assert_eq!(bytes_antes, bytes_despues);
        let libro = almacen.estado_actual().expect("libro tras reinicio");
        assert_eq!(libro.operaciones.len(), 1);
        let incierta = &libro.operaciones[0];
        assert_eq!(incierta.estado, EstadoOperacion::EnviadaIncierta);
        assert_eq!(incierta.importe_reservado, importe(12));
        assert_eq!(libro.comprometido_cantidad(), 12);

        // Incierta: ni reenvío (el doble no recibe otra llamada) ni
        // liberación por cancelar en silencio.
        proveedor.programar(RespuestaProgramada::Exito);
        let reenvio = almacen
            .enviar("cliente-b", &operacion_id, FECHA, &mut proveedor)
            .expect("reintento");
        assert!(matches!(reenvio, ResultadoEnvio::Incierta(_)));
        assert_eq!(proveedor.llamadas(), 1);
        assert_eq!(proveedor.envios().len(), 1);
        let cancel_incierta = almacen
            .cancelar("cliente-b", &operacion_id, FECHA, "me_arrepiento")
            .expect_err("cancelar lo incierto se deniega");
        assert_eq!(cancel_incierta.code, super::autorizacion::ESTADO_INCIERTO);
        assert_eq!(
            almacen
                .estado_actual()
                .expect("libro")
                .comprometido_cantidad(),
            12
        );
        assert_invariante(&almacen, 20);

        // Respuesta tardía: concilia una sola vez. Repetirla es no-op:
        // el libro no cambia y el doble sigue en 1 llamada.
        let tardia = proveedor
            .respuesta_tardia(&operacion_id)
            .expect("respuesta tardía");
        let primera = almacen
            .conciliar("cliente-b", &operacion_id, &tardia, FECHA)
            .expect("conciliar");
        assert!(primera.aplicada);
        assert_eq!(primera.operacion.estado, EstadoOperacion::Confirmada);
        let tras_primera = almacen.estado_actual().expect("libro");
        let confirmaciones = tras_primera
            .asientos
            .iter()
            .filter(|a| a.tipo == TipoAsiento::Confirmacion && a.operacion_id == operacion_id)
            .count();
        assert_eq!(confirmaciones, 1);

        let duplicada = almacen
            .conciliar("cliente-a", &operacion_id, &tardia, FECHA)
            .expect("conciliar duplicada");
        assert!(!duplicada.aplicada);
        assert_eq!(duplicada.motivo, "respuesta_duplicada");
        assert_eq!(almacen.estado_actual().expect("libro"), tras_primera);
        assert_eq!(proveedor.llamadas(), 1);
        assert_eq!(proveedor.envios().len(), 1);
        assert_invariante(&almacen, 20);

        // Reenviar lo confirmado tampoco llama al doble, y cancelarlo se deniega.
        let ya = almacen
            .enviar("cliente-a", &operacion_id, FECHA, &mut proveedor)
            .expect("envío replay");
        assert!(matches!(ya, ResultadoEnvio::YaConfirmada(_)));
        assert_eq!(proveedor.llamadas(), 1);
        let cancel_confirmada = almacen
            .cancelar("cliente-a", &operacion_id, FECHA, "tarde")
            .expect_err("no cancelable");
        assert_eq!(
            cancel_confirmada.code,
            super::autorizacion::ESTADO_NO_ENVIABLE
        );
        assert_eq!(almacen.comprometido().expect("comprometido"), importe(12));
    }

    #[test]
    fn ac3_cinco_invalidaciones_exigen_nueva_autorizacion() {
        // Una causa por escenario: revisión, bytes, coste, cuenta, vigencia.
        type Mutacion = Box<dyn Fn(&mut IdentidadIntencion)>;
        let causas: Vec<(&str, Mutacion)> = vec![
            (
                "revision",
                Box::new(|i| i.base_revision = "rev-0002".to_string()),
            ),
            (
                "bytes",
                Box::new(|i| i.materiales[0].blake3_hex = hash_de("material-distinto")),
            ),
            ("coste", Box::new(|i| i.importe = importe(13))),
            (
                "cuenta",
                Box::new(|i| i.cuenta_destino_id = "cuenta-destino-b".to_string()),
            ),
            (
                "vigencia",
                Box::new(|i| i.vigencia.hasta = "2026-12-30".to_string()),
            ),
        ];
        for (nombre, mutar) in causas {
            let dir = directorio(&format!("ac3-{nombre}"));
            let almacen = abrir(&dir, 20);
            let base = intencion("trabajo-x", 12);
            let primera = almacen
                .autorizar("cliente-a", &base, FECHA)
                .expect("autorizar base");
            assert!(primera.creada, "{nombre}");
            let mut variante = base.clone();
            mutar(&mut variante);
            assert_ne!(
                operacion_id_para(&variante),
                operacion_id_para(&base),
                "{nombre}"
            );

            let segunda = almacen
                .autorizar("cliente-b", &variante, FECHA)
                .expect("nueva autorización");
            assert!(segunda.creada, "{nombre}");
            assert_ne!(
                segunda.operacion.operacion_id, primera.operacion.operacion_id,
                "{nombre}"
            );
            // La vieja no se reutiliza ni se actualiza: queda invalidada
            // y solo cuenta la nueva reserva.
            let libro = almacen.estado_actual().expect("libro");
            let vieja = libro
                .operaciones
                .iter()
                .find(|op| op.operacion_id == primera.operacion.operacion_id)
                .expect("la vieja sigue registrada");
            assert_eq!(vieja.estado, EstadoOperacion::Invalidada, "{nombre}");
            assert_eq!(
                libro.comprometido_cantidad(),
                variante.importe.cantidad,
                "{nombre}"
            );
            // Repetir la variante devuelve la nueva operación existente.
            let repetida = almacen
                .autorizar("cliente-a", &variante, FECHA)
                .expect("replay variante");
            assert!(!repetida.creada, "{nombre}");
            assert_eq!(
                repetida.operacion.operacion_id, segunda.operacion.operacion_id,
                "{nombre}"
            );
            assert_invariante(&almacen, 20);
        }
    }

    #[test]
    fn ac3_vigencia_expirada_por_fecha_inyectada_no_reserva() {
        let dir = directorio("ac3-vigencia-fecha");
        let almacen = abrir(&dir, 20);
        let error = almacen
            .autorizar("cliente-a", &intencion("trabajo-x", 12), "2027-01-15")
            .expect_err("fecha tras el fin de vigencia");
        assert_eq!(error.code, VIGENCIA_EXPIRADA);
        let libro = almacen.estado_actual().expect("libro");
        assert!(libro.operaciones.is_empty());
        assert_eq!(libro.comprometido_cantidad(), 0);
        assert!(
            libro
                .denegaciones
                .iter()
                .any(|d| d.motivo == "vigencia_expirada")
        );
    }

    #[test]
    fn ac3_sin_permiso_de_envio_no_transmite_nada() {
        let dir = directorio("ac3-sin-permiso");
        let almacen = abrir(&dir, 20);
        let mut sin_permiso = intencion("trabajo-x", 12);
        sin_permiso.permiso_envio = false;
        let reserva = almacen
            .autorizar("cliente-a", &sin_permiso, FECHA)
            .expect("reservar sin permiso");
        assert_eq!(reserva.operacion.estado, EstadoOperacion::Reservada);

        let mut proveedor = super::autorizacion::ProveedorFalso::nuevo();
        proveedor.programar(RespuestaProgramada::Exito);
        let error = almacen
            .enviar(
                "cliente-a",
                &reserva.operacion.operacion_id,
                FECHA,
                &mut proveedor,
            )
            .expect_err("sin permiso no se envía");
        assert_eq!(error.code, PERMISO_DENEGADO);
        assert_eq!(proveedor.llamadas(), 0);
        assert!(proveedor.envios().is_empty());
        let libro = almacen.estado_actual().expect("libro");
        assert_eq!(libro.operaciones[0].estado, EstadoOperacion::Reservada);
        assert_eq!(libro.comprometido_cantidad(), 12);
        assert!(
            libro
                .denegaciones
                .iter()
                .any(|d| d.motivo == "sin_permiso_envio")
        );
        let informe = almacen.informe_publico().expect("informe");
        assert!(
            informe
                .denegaciones
                .iter()
                .any(|d| d.motivo == "sin_permiso_envio")
        );
        assert!(!informe.operaciones[0].permiso_envio);
    }

    #[test]
    fn ac3_informe_omite_secretos_y_enmascara_la_cuenta() {
        let dir = directorio("ac3-secretos");
        let almacen = abrir(&dir, 20);
        let mut con_secreto = intencion("trabajo-x", 12);
        con_secreto.cuenta_destino_id = "cuenta-secreta-XYZ987".to_string();
        let reserva = almacen
            .autorizar("cliente-a", &con_secreto, FECHA)
            .expect("reservar");
        // Un motivo libre con aspecto de secreto tampoco puede salir.
        let otra = almacen
            .autorizar("cliente-a", &intencion("trabajo-y", 5), FECHA)
            .expect("reservar Y");
        almacen
            .cancelar(
                "cliente-a",
                &otra.operacion.operacion_id,
                FECHA,
                "motivo-secreto-ABC123",
            )
            .expect("cancelar Y");

        let informe = almacen.informe_publico().expect("informe");
        let texto = serde_json::to_string(&informe).expect("serializar informe");
        assert!(
            !texto.contains("cuenta-secreta-XYZ987"),
            "la cuenta no viaja en claro"
        );
        assert!(
            !texto.contains("motivo-secreto-ABC123"),
            "el motivo libre no viaja"
        );
        let publica = informe
            .operaciones
            .iter()
            .find(|op| op.operacion_id == reserva.operacion.operacion_id)
            .expect("operación en el informe");
        assert!(publica.cuenta_destino_ref.starts_with("opaca:"));
        assert_eq!(publica.cuenta_destino_ref.len(), "opaca:".len() + 8);
        // El libro local sí conserva la identidad (es el registro de la
        // autorización); el informe es la superficie que enmascara.
        let libro = almacen.estado_actual().expect("libro");
        assert_eq!(
            libro.operaciones[0].identidad.cuenta_destino_id,
            "cuenta-secreta-XYZ987"
        );
        assert!(
            serde_json::to_string(&libro)
                .expect("libro")
                .contains("motivo-secreto-ABC123")
        );
    }

    #[test]
    fn cancelacion_explicita_libera_y_repetir_es_noop() {
        let dir = directorio("cancelar");
        let almacen = abrir(&dir, 20);
        let intento = intencion("trabajo-x", 12);
        let reserva = almacen
            .autorizar("cliente-a", &intento, FECHA)
            .expect("reservar");
        let cancelada = almacen
            .cancelar(
                "cliente-b",
                &reserva.operacion.operacion_id,
                FECHA,
                "ya_no_hace_falta",
            )
            .expect("cancelar");
        assert!(cancelada.aplicada);
        assert_eq!(cancelada.operacion.estado, EstadoOperacion::Cancelada);
        assert_eq!(almacen.comprometido().expect("comprometido"), importe(0));
        let tras_cancelar = almacen.estado_actual().expect("libro");

        // Cancelar dos veces: no-op declarado, libro intacto.
        let repetida = almacen
            .cancelar(
                "cliente-b",
                &reserva.operacion.operacion_id,
                FECHA,
                "ya_no_hace_falta",
            )
            .expect("re-cancelar");
        assert!(!repetida.aplicada);
        assert_eq!(almacen.estado_actual().expect("libro"), tras_cancelar);

        // Reautorizar la misma intención tras cancelar crea la generación 2.
        let nueva = almacen
            .autorizar("cliente-a", &intento, FECHA)
            .expect("reautorizar");
        assert!(nueva.creada);
        assert_eq!(
            nueva.operacion.operacion_id,
            format!("{}-g2", reserva.operacion.base_id)
        );
        assert_eq!(nueva.operacion.base_id, reserva.operacion.base_id);
        assert_eq!(almacen.comprometido().expect("comprometido"), importe(12));
        assert_invariante(&almacen, 20);
    }

    #[test]
    fn entrelazado_dos_clientes_nunca_supera_el_tope() {
        let dir = directorio("entrelazado");
        let cliente_a = abrir(&dir, 20);
        let cliente_b = abrir(&dir, 20);
        let x = intencion("trabajo-x", 8);
        let y = intencion("trabajo-y", 8);
        let z = intencion("trabajo-z", 8);
        let w = intencion("trabajo-w", 5);

        cliente_a
            .autorizar("cliente-a", &x, FECHA)
            .expect("A reserva X");
        assert_invariante(&cliente_b, 20);
        let reserva_y = cliente_b
            .autorizar("cliente-b", &y, FECHA)
            .expect("B reserva Y");
        assert_invariante(&cliente_a, 20);
        assert!(cliente_a.autorizar("cliente-a", &z, FECHA).is_err());
        assert_invariante(&cliente_b, 20);
        cliente_b
            .cancelar(
                "cliente-b",
                &reserva_y.operacion.operacion_id,
                FECHA,
                "libero",
            )
            .expect("B cancela Y");
        assert_invariante(&cliente_a, 20);
        cliente_a
            .autorizar("cliente-a", &z, FECHA)
            .expect("A reserva Z tras liberar");
        assert_invariante(&cliente_b, 20);
        // 8 + 8 + 5 = 21 > 20: W se rechaza siempre.
        let error_w = cliente_b
            .autorizar("cliente-b", &w, FECHA)
            .expect_err("W no cabe");
        assert_eq!(error_w.code, FONDOS_INSUFICIENTES);
        assert_invariante(&cliente_a, 20);
        let libro = cliente_a.estado_actual().expect("libro");
        assert_eq!(libro.comprometido_cantidad(), 16);
        assert_eq!(libro.operaciones.len(), 3);
    }

    #[test]
    fn rechazo_previo_del_doble_deja_la_reserva_reintentable() {
        let dir = directorio("rechazo-previo");
        let almacen = abrir(&dir, 20);
        let reserva = almacen
            .autorizar("cliente-a", &intencion("trabajo-x", 12), FECHA)
            .expect("reservar");
        let mut proveedor = super::autorizacion::ProveedorFalso::nuevo();
        proveedor.programar(RespuestaProgramada::RechazoAntesDeAceptar);
        proveedor.programar(RespuestaProgramada::Exito);
        let primero = almacen
            .enviar(
                "cliente-a",
                &reserva.operacion.operacion_id,
                FECHA,
                &mut proveedor,
            )
            .expect("primer envío");
        assert!(matches!(
            primero,
            ResultadoEnvio::RechazadaAntesDeAceptar(_)
        ));
        assert_eq!(
            almacen.estado_actual().expect("libro").operaciones[0].estado,
            EstadoOperacion::Reservada
        );
        assert_eq!(proveedor.llamadas(), 1);
        assert!(proveedor.envios().is_empty());

        let segundo = almacen
            .enviar(
                "cliente-a",
                &reserva.operacion.operacion_id,
                FECHA,
                &mut proveedor,
            )
            .expect("reintento");
        assert!(matches!(segundo, ResultadoEnvio::Confirmada(_)));
        assert_eq!(proveedor.llamadas(), 2);
        assert_eq!(proveedor.envios().len(), 1);
        assert_invariante(&almacen, 20);
    }

    #[test]
    fn conciliar_sin_envio_o_respuesta_ajena_se_rechaza() {
        let dir = directorio("conciliar-rechazos");
        let almacen = abrir(&dir, 20);
        let reserva = almacen
            .autorizar("cliente-a", &intencion("trabajo-x", 12), FECHA)
            .expect("reservar");
        let op = reserva.operacion.operacion_id.clone();
        let ajena = RespuestaProveedor {
            respuesta_id: "fake-otra-1".to_string(),
            operacion_id: "op-otra".to_string(),
            resultado: ResultadoProveedor::Confirmada,
        };
        let error_ajena = almacen
            .conciliar("cliente-a", &op, &ajena, FECHA)
            .expect_err("respuesta ajena");
        assert_eq!(error_ajena.code, RESPUESTA_INVALIDA);
        let propia = RespuestaProveedor {
            respuesta_id: "fake-x-1".to_string(),
            operacion_id: op.clone(),
            resultado: ResultadoProveedor::Confirmada,
        };
        let error_sin_envio = almacen
            .conciliar("cliente-a", &op, &propia, FECHA)
            .expect_err("sin envío");
        assert_eq!(
            error_sin_envio.code,
            super::autorizacion::ESTADO_NO_ENVIABLE
        );
        assert_eq!(
            almacen.estado_actual().expect("libro").operaciones[0].estado,
            EstadoOperacion::Reservada
        );
    }

    #[test]
    fn operacion_id_es_determinista_y_el_cambio_de_trabajo_confirmado_no_duplica() {
        let base = intencion("trabajo-x", 12);
        assert_eq!(operacion_id_para(&base), operacion_id_para(&base.clone()));
        let mut sin_permiso = base.clone();
        sin_permiso.permiso_envio = false;
        assert_eq!(operacion_id_para(&sin_permiso), operacion_id_para(&base));

        let dir = directorio("confirmado-no-duplica");
        let almacen = abrir(&dir, 20);
        let mut proveedor = super::autorizacion::ProveedorFalso::nuevo();
        proveedor.programar(RespuestaProgramada::Exito);
        let reserva = almacen
            .autorizar("cliente-a", &base, FECHA)
            .expect("reservar");
        almacen
            .enviar(
                "cliente-a",
                &reserva.operacion.operacion_id,
                FECHA,
                &mut proveedor,
            )
            .expect("confirmar");
        let variante = intencion("trabajo-x", 5);
        let error = almacen
            .autorizar("cliente-b", &variante, FECHA)
            .expect_err("no duplica lo confirmado");
        assert_eq!(error.code, OPERACION_YA_CONFIRMADA);
        assert_eq!(almacen.comprometido().expect("comprometido"), importe(12));
    }

    // Cableado CLI (SAI-033): el split de banderas, el tope textual,
    // la clasificación resultado/error y el flujo completo por los
    // helpers del despacho, sin spawnear el binario (patrón
    // presupuesto_tests). La demo por proceso real va en la entrega.

    fn args_cableado(valores: &[&str]) -> Vec<String> {
        valores.iter().map(|v| v.to_string()).collect()
    }

    #[test]
    fn cableado_split_separa_suboperacion_banderas_y_rechaza_desconocidas() {
        let flags = super::split_autorizacion(&args_cableado(&[
            "autorizar",
            "dir-estado",
            "intencion.json",
            "--tope=20:creditos",
            "--fecha",
            "2026-12-18",
            "--cliente=ana",
        ]))
        .expect("split válido");
        assert_eq!(
            flags.positional,
            vec!["autorizar", "dir-estado", "intencion.json"]
        );
        assert_eq!(flags.tope, Some(importe(20)));
        assert_eq!(flags.fecha.as_deref(), Some("2026-12-18"));
        assert_eq!(flags.cliente, "ana");
        assert!(flags.proveedor.is_none() && flags.motivo.is_none());

        let por_defecto = super::split_autorizacion(&args_cableado(&["estado", "dir-estado"]))
            .expect("split mínimo");
        assert_eq!(por_defecto.cliente, "cli");
        assert!(por_defecto.tope.is_none() && por_defecto.fecha.is_none());

        assert!(
            super::split_autorizacion(&args_cableado(&["estado", "dir", "--inventada"])).is_err()
        );
        assert!(super::split_autorizacion(&args_cableado(&["estado", "dir", "--fecha"])).is_err());
        assert!(
            super::split_autorizacion(&args_cableado(&[
                "estado",
                "dir",
                "--fecha=2026-12-18",
                "--fecha=2026-12-19",
            ]))
            .is_err()
        );
    }

    #[test]
    fn cableado_tope_texto_exige_cantidad_dos_puntos_unidad() {
        assert_eq!(
            super::parse_tope_autorizacion("20:creditos").expect("tope válido"),
            importe(20)
        );
        assert!(super::parse_tope_autorizacion("20creditos").is_err());
        assert!(super::parse_tope_autorizacion("veinte:creditos").is_err());
        assert!(super::parse_tope_autorizacion("20:").is_err());
        assert!(super::parse_tope_autorizacion(":creditos").is_err());
        assert!(super::parse_tope_autorizacion("20:cred itos").is_err());
    }

    #[test]
    fn cableado_clasifica_resultados_del_simulador_frente_a_errores() {
        for codigo in [
            super::autorizacion::FONDOS_INSUFICIENTES,
            super::autorizacion::PERMISO_DENEGADO,
            super::autorizacion::VIGENCIA_EXPIRADA,
            super::autorizacion::ESTADO_INCIERTO,
            super::autorizacion::OPERACION_YA_CONFIRMADA,
            super::autorizacion::ESTADO_NO_ENVIABLE,
        ] {
            assert!(super::autorizacion_es_resultado(codigo), "{codigo}");
        }
        for codigo in [
            super::autorizacion::INVALID_ARGUMENT,
            super::autorizacion::INVALID_INTENCION,
            super::autorizacion::OPERACION_NO_ENCONTRADA,
            super::autorizacion::RESPUESTA_INVALIDA,
            super::autorizacion::UNIDADES_MEZCLADAS,
            super::autorizacion::ALMACEN_INVALIDO,
        ] {
            assert!(!super::autorizacion_es_resultado(codigo), "{codigo}");
        }
    }

    #[test]
    fn cableado_abrir_sin_tope_lee_el_libro_y_sin_libro_lo_exige() {
        let dir = directorio("cableado-abrir");
        let tope = importe(20);
        let almacen = super::abrir_autorizacion(&dir, Some(&tope)).expect("abrir con tope");
        assert_eq!(almacen.comprometido().expect("comprometido"), importe(0));

        // Sin --tope, el proceso siguiente lee el tope del libro.
        let reabierto = super::abrir_autorizacion(&dir, None).expect("reabrir sin tope");
        assert_eq!(
            reabierto.informe_publico().expect("informe").tope,
            importe(20)
        );

        // Sin libro ni tope declarado: uso inválido estructurado.
        let error = super::abrir_autorizacion(&directorio("cableado-sin-libro"), None)
            .expect_err("sin libro ni tope");
        let error = error
            .downcast_ref::<super::autorizacion::AutorizacionError>()
            .expect("error estructurado");
        assert_eq!(error.code, super::autorizacion::INVALID_ARGUMENT);
    }

    #[test]
    fn cableado_flujo_timeout_y_conciliacion_derivada_sin_secretos() {
        let dir = directorio("cableado-flujo");
        let tope = importe(20);
        let almacen = super::abrir_autorizacion(&dir, Some(&tope)).expect("abrir");
        let reserva = almacen
            .autorizar("cli", &intencion("trabajo-x", 12), FECHA)
            .expect("reservar X");
        let operacion_id = reserva.operacion.operacion_id.clone();

        // El despacho programa el doble desde la bandera y envía: el
        // timeout deja la operación incierta persistida.
        assert_eq!(
            super::proveedor_programado("timeout").expect("timeout válido"),
            RespuestaProgramada::TimeoutTrasEnvio
        );
        assert!(super::proveedor_programado("inventado").is_err());
        let mut proveedor = super::autorizacion::ProveedorFalso::nuevo();
        proveedor.programar(super::proveedor_programado("timeout").expect("timeout"));
        let envio = almacen
            .enviar("cli", &operacion_id, FECHA, &mut proveedor)
            .expect("enviar con timeout");
        assert!(matches!(envio, ResultadoEnvio::Incierta(_)));
        assert_eq!(proveedor.llamadas(), 1);

        // Otro proceso (sin --tope): el estado incierto se conserva.
        let almacen = super::abrir_autorizacion(&dir, None).expect("reabrir");
        let libro = almacen.estado_actual().expect("libro");
        assert_eq!(
            libro.operaciones[0].estado,
            EstadoOperacion::EnviadaIncierta
        );

        // Conciliar re-deriva la respuesta tardía del doble y aplica
        // una sola vez; repetirla es no-op declarado.
        let tardia = super::respuesta_autorizacion_cli(&operacion_id, None, None)
            .expect("respuesta derivada");
        assert_eq!(tardia.respuesta_id, format!("fake-{operacion_id}-1"));
        assert_eq!(tardia.resultado, ResultadoProveedor::Confirmada);
        let explicita =
            super::respuesta_autorizacion_cli(&operacion_id, Some("otra"), Some("rechazada"))
                .expect("respuesta explícita");
        assert_eq!(explicita.respuesta_id, "otra");
        assert_eq!(explicita.resultado, ResultadoProveedor::Rechazada);
        assert!(super::respuesta_autorizacion_cli(&operacion_id, None, Some("inventado")).is_err());

        let primera = almacen
            .conciliar("cli", &operacion_id, &tardia, FECHA)
            .expect("conciliar");
        assert!(primera.aplicada);
        assert_eq!(primera.operacion.estado, EstadoOperacion::Confirmada);
        let duplicada = almacen
            .conciliar("cli", &operacion_id, &tardia, FECHA)
            .expect("conciliar duplicada");
        assert!(!duplicada.aplicada);
        assert_eq!(duplicada.motivo, "respuesta_duplicada");

        // El JSON que sale por stdout (informe público) no contiene la
        // cuenta en claro; solo su huella opaca.
        let texto = serde_json::to_string(&almacen.informe_publico().expect("informe"))
            .expect("serializar");
        assert!(
            !texto.contains("cuenta-destino-a"),
            "la cuenta no viaja en claro"
        );
        assert!(texto.contains("opaca:"));
    }
}

#[cfg(test)]
mod tramite_wiring_tests {
    // SAI-036: cableado CLI del trámite (split de banderas,
    // --proveedor, declaración saiakera.tramite-declaracion.v1 y
    // flujo con los helpers del despacho), con el mismo arnés que
    // `autorizacion_tests`: funciones del despacho y la API, sin
    // spawnear el binario. Las fechas se inyectan siempre
    // (2026-12-18 dentro de la vigencia declarada) y el estado
    // vive en target/test-state-sai036/… del worktree.
    use super::autorizacion::Vigencia;
    use super::estilo::{Clasificacion, Rol};
    use super::peticion::{
        Control, DuracionDeclarada, Modo, PoliticaFraccionario, RefAspecto, RefMovimiento,
        Resolucion as ResolucionPeticion, Ritmo,
    };
    use super::presupuesto::{Concepto, Escenario, Importe, SolicitudComparacion};
    use super::tramite::{MaterialDeclarado, RespuestaProgramadaTransporte};
    use std::path::{Path, PathBuf};
    use std::process::{Command, Stdio};

    const FECHA: &str = "2026-12-18";

    fn args_cableado(valores: &[&str]) -> Vec<String> {
        valores.iter().map(|v| v.to_string()).collect()
    }

    /// Directorio de estado propio de cada test, bajo el worktree.
    fn directorio(nombre: &str) -> PathBuf {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target/test-state-sai036")
            .join(format!("{nombre}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn hash_de(semilla: &str) -> String {
        blake3::hash(semilla.as_bytes()).to_hex().to_string()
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

    fn make_clip(dir: &Path, nombre: &str) -> PathBuf {
        let dest = dir.join(nombre);
        let out = Command::new("ffmpeg")
            .args([
                "-y",
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "testsrc=duration=2:size=576x324:rate=24",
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
            ])
            .arg(&dest)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "clip sintetico: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        dest
    }

    fn solicitud_referencia() -> super::peticion::Solicitud {
        super::peticion::Solicitud {
            modo: Modo::Referencia,
            fuente: DuracionDeclarada {
                fotogramas: 72,
                ritmo: Ritmo {
                    numerador: 24,
                    denominador: 1,
                },
            },
            resolucion_objetivo: ResolucionPeticion {
                ancho: 1920,
                alto: 1080,
            },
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

    fn declaracion() -> super::TramiteDeclaracion {
        let oferta = super::presupuesto::oferta_simulada().unwrap();
        let importe = oferta
            .lineas
            .iter()
            .find(|l| l.concepto == Concepto::PasadaCompleta)
            .and_then(|l| l.importe.clone())
            .expect("la oferta simulada cotiza la pasada completa");
        super::TramiteDeclaracion {
            schema: super::TRAMITE_DECLARACION_SCHEMA.to_string(),
            cliente_id: None,
            catalogo: super::peticion::catalogo_referencia().unwrap(),
            solicitud: solicitud_referencia(),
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
            guia: super::TramiteGuiaDeclarada {
                clip: PathBuf::from("guia.mp4"),
                manifest: None,
            },
            destino_recibida: PathBuf::from("registro-recibida"),
            procedencia: super::TramiteProcedenciaDeclarada {
                origin: "simulador-transporte-sai036".to_string(),
                declared_by: "cableado-cli-sai036".to_string(),
            },
        }
    }

    fn escribir_declaracion(dir: &Path, declaracion: &super::TramiteDeclaracion) -> PathBuf {
        let ruta = dir.join("declaracion.json");
        std::fs::write(&ruta, serde_json::to_string_pretty(declaracion).unwrap()).unwrap();
        ruta
    }

    fn entradas_desde(
        dir: &Path,
        declaracion: super::TramiteDeclaracion,
    ) -> super::tramite::EntradasTramite {
        super::tramite_entradas(declaracion, dir, FECHA)
    }
    #[test]
    fn cableado_split_separa_banderas_y_rechaza_desconocidas() {
        let flags = super::split_tramite(&args_cableado(&[
            "ejecutar",
            "dir-tramite",
            "dir-libro",
            "declaracion.json",
            "--resultado=resultado.mp4",
            "--proveedor=pendiente:3",
            "--tope=1000:creditos",
            "--fecha=2026-12-18",
            "--conciliar",
        ]))
        .expect("banderas de ejecutar");
        assert_eq!(
            flags.positional,
            vec!["ejecutar", "dir-tramite", "dir-libro", "declaracion.json"]
        );
        assert!(flags.conciliar);
        assert_eq!(flags.proveedor.as_deref(), Some("pendiente:3"));
        assert_eq!(flags.resultado.as_deref(), Some(Path::new("resultado.mp4")));
        let tope = flags.tope.expect("tope declarado");
        assert_eq!((tope.cantidad, tope.unidad.as_str()), (1000, "creditos"));
        assert_eq!(flags.fecha.as_deref(), Some(FECHA));

        assert!(super::split_tramite(&args_cableado(&["estado", "dir", "--inventada"])).is_err());
        assert!(
            super::split_tramite(&args_cableado(&[
                "ejecutar",
                "dir",
                "--conciliar",
                "--conciliar"
            ]))
            .is_err()
        );
        assert!(super::split_tramite(&args_cableado(&["estado", "dir", "--proveedor"])).is_err());
        assert!(
            super::split_tramite(&args_cableado(&["ejecutar", "dir", "--resultado="])).is_err()
        );

        let sin_flags = super::split_tramite(&args_cableado(&["estado", "dir-tramite"]))
            .expect("estado sin banderas");
        assert!(super::validar_banderas_tramite("estado", &sin_flags).is_ok());
        let con_conciliar =
            super::split_tramite(&args_cableado(&["estado", "dir-tramite", "--conciliar"]))
                .expect("split admite la bandera");
        assert!(super::validar_banderas_tramite("estado", &con_conciliar).is_err());
    }

    #[test]
    fn cableado_proveedor_programa_el_simulador_por_proceso() {
        assert_eq!(
            super::proveedor_tramite_programado("ok").unwrap(),
            RespuestaProgramadaTransporte::ExitoInmediato
        );
        assert_eq!(
            super::proveedor_tramite_programado("timeout").unwrap(),
            RespuestaProgramadaTransporte::TimeoutTrasAceptar
        );
        assert_eq!(
            super::proveedor_tramite_programado("rechazo").unwrap(),
            RespuestaProgramadaTransporte::RechazoPrevio
        );
        assert_eq!(
            super::proveedor_tramite_programado("pendiente").unwrap(),
            RespuestaProgramadaTransporte::Pendiente {
                consultas_hasta_listo: 2
            }
        );
        assert_eq!(
            super::proveedor_tramite_programado("pendiente:5").unwrap(),
            RespuestaProgramadaTransporte::Pendiente {
                consultas_hasta_listo: 5
            }
        );
        assert!(super::proveedor_tramite_programado("inventado").is_err());
        assert!(super::proveedor_tramite_programado("pendiente:x").is_err());
    }

    #[test]
    fn cableado_declaracion_resuelve_rutas_y_exige_esquema() {
        let dir = directorio("declaracion");
        let ruta = escribir_declaracion(&dir, &declaracion());
        let leida = super::tramite_leer_declaracion(&ruta).expect("declaración válida");
        let entradas = entradas_desde(&dir, leida);
        assert_eq!(entradas.cliente_id, "cli");
        assert_eq!(entradas.fecha, FECHA);
        assert_eq!(entradas.fecha_referencia, FECHA);
        assert_eq!(entradas.fecha_evaluacion, FECHA);
        assert_eq!(entradas.guia.clip, dir.join("guia.mp4"));
        assert_eq!(entradas.destino_recibida, dir.join("registro-recibida"));
        assert_eq!(entradas.materiales.len(), 2);

        let mut mala = declaracion();
        mala.schema = "saiakera.otra-declaracion.v9".to_string();
        let ruta_mala = escribir_declaracion(&dir, &mala);
        let error =
            super::tramite_leer_declaracion(&ruta_mala).expect_err("esquema ajeno rechazado");
        assert_eq!(error.code, super::tramite::INVALID_ARGUMENT);
    }

    fn almacen_cableado(dir: &Path) -> super::autorizacion::AlmacenAutorizacion {
        let tope = Importe {
            cantidad: 1000,
            unidad: "creditos".to_string(),
        };
        super::abrir_autorizacion(&dir.join("libro"), Some(&tope)).expect("abrir el libro")
    }

    fn simulador_cableado(
        nombre: &str,
        resultado: Option<&Path>,
    ) -> super::tramite::SimuladorTransporte {
        let mut simulador = super::tramite::SimuladorTransporte::nuevo();
        simulador.programar(super::proveedor_tramite_programado(nombre).unwrap());
        if let Some(ruta) = resultado {
            simulador.resultado_para_proximo_envio(ruta.to_path_buf());
        }
        simulador
    }
    #[test]
    fn cableado_flujo_ok_hasta_comparada_sin_secretos() {
        if !ffmpeg_present() {
            return;
        }
        let dir = directorio("feliz");
        let guia = make_clip(&dir, "guia.mp4");
        let resultado = dir.join("resultado.mp4");
        std::fs::copy(&guia, &resultado).unwrap();
        let ruta = escribir_declaracion(&dir, &declaracion());
        let leida = super::tramite_leer_declaracion(&ruta).unwrap();
        let almacen = almacen_cableado(&dir);
        let mut simulador = simulador_cableado("ok", Some(&resultado));
        let mut tramite =
            super::tramite::Tramite::nuevo(dir.join("tramite"), entradas_desde(&dir, leida))
                .unwrap();
        let informe = tramite
            .ejecutar_completo(&almacen, &mut simulador, super::TRAMITE_MAX_CONSULTAS)
            .unwrap();
        assert_eq!(informe.fase, super::tramite::FASE_COMPARADA, "{informe:?}");
        assert_eq!(
            informe.naturaleza_ejecucion,
            super::tramite::NaturalezaEjecucion::ContratoSimulado
        );
        assert_eq!(
            informe.capacidad_remota,
            super::tramite::CapacidadRemota::SinVerificar
        );
        assert!(informe.adaptador_es_simulador);
        assert_eq!(informe.cargas_transporte, 1);
        assert_eq!(informe.generaciones_transporte, 1);
        assert_eq!(simulador.cargas(), 1);
        assert_eq!(simulador.generaciones(), 1);
        let sobre = informe.sobre_enviado.as_ref().expect("sobre enviado");
        assert_eq!(
            Some(&sobre.operacion_id),
            informe.autorizacion.operacion_id.as_ref()
        );
        assert!(informe.recibida_identity.is_some());
        assert_eq!(informe.primer_desvio, None);
        let texto = serde_json::to_string(&informe).unwrap();
        assert!(!texto.contains("cuenta-tesoro-42"), "{texto}");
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
    }

    #[test]
    fn cableado_sin_permiso_detiene_el_envio_sin_cargas() {
        let dir = directorio("sin-permiso");
        let mut decl = declaracion();
        decl.permiso_envio = false;
        let ruta = escribir_declaracion(&dir, &decl);
        let leida = super::tramite_leer_declaracion(&ruta).unwrap();
        let almacen = almacen_cableado(&dir);
        let mut simulador = simulador_cableado("ok", None);
        let mut tramite =
            super::tramite::Tramite::nuevo(dir.join("tramite"), entradas_desde(&dir, leida))
                .unwrap();
        let informe = tramite
            .ejecutar_completo(&almacen, &mut simulador, super::TRAMITE_MAX_CONSULTAS)
            .unwrap();
        assert_eq!(
            informe.fase,
            super::tramite::FASE_DETENIDA_ENVIO,
            "{informe:?}"
        );
        assert_eq!(
            informe.motivo_detenido.as_deref(),
            Some(super::autorizacion::PERMISO_DENEGADO)
        );
        assert_eq!(informe.cargas_transporte, 0);
        assert_eq!(informe.generaciones_transporte, 0);
        assert_eq!(simulador.cargas(), 0);
        assert_eq!(simulador.generaciones(), 0);
        assert_eq!(simulador.envios().len(), 0);
    }

    #[test]
    fn cableado_timeout_exige_conciliacion_sin_reenviar() {
        if !ffmpeg_present() {
            return;
        }
        let dir = directorio("timeout");
        let guia = make_clip(&dir, "guia.mp4");
        let resultado = dir.join("resultado.mp4");
        std::fs::copy(&guia, &resultado).unwrap();
        let ruta = escribir_declaracion(&dir, &declaracion());
        let leida = super::tramite_leer_declaracion(&ruta).unwrap();
        let almacen = almacen_cableado(&dir);
        let mut simulador = simulador_cableado("timeout", Some(&resultado));
        let mut tramite =
            super::tramite::Tramite::nuevo(dir.join("tramite"), entradas_desde(&dir, leida))
                .unwrap();
        let informe = tramite
            .ejecutar_completo(&almacen, &mut simulador, super::TRAMITE_MAX_CONSULTAS)
            .unwrap();
        assert_eq!(
            informe.fase,
            super::tramite::FASE_ENVIADA_INCIERTA,
            "{informe:?}"
        );
        assert!(informe.exige_conciliacion);
        assert_eq!(simulador.cargas(), 1);
        let reenvio = tramite
            .enviar(&almacen, &mut simulador)
            .expect_err("reenviar tras aceptar se deniega");
        assert_eq!(reenvio.code, super::tramite::REENVIO_DENEGADO);
        assert_eq!(simulador.cargas(), 1);

        let informe = tramite
            .conciliar_explicita(&almacen, &mut simulador)
            .unwrap();
        assert_eq!(informe.fase, super::tramite::FASE_CONCILIADA, "{informe:?}");
        let informe = tramite.recibir_y_comparar().unwrap();
        assert_eq!(informe.fase, super::tramite::FASE_COMPARADA, "{informe:?}");
        assert!(!informe.exige_conciliacion);
    }

    #[test]
    fn cableado_estado_reabre_el_informe_persistido() {
        let dir = directorio("estado");
        let ruta = escribir_declaracion(&dir, &declaracion());
        let leida = super::tramite_leer_declaracion(&ruta).unwrap();
        let dir_tramite = dir.join("tramite");
        super::tramite::Tramite::nuevo(&dir_tramite, entradas_desde(&dir, leida)).unwrap();
        let reabierto = super::tramite::Tramite::abrir(&dir_tramite).unwrap();
        let informe = reabierto.informe();
        assert_eq!(informe.fase, super::tramite::FASE_INICIAL);
        assert_eq!(informe.trabajo_id, "paso-sustituir-plano");
        assert_eq!(informe.cargas_transporte, 0);
    }
}

#[cfg(test)]
mod entorno_wiring_tests {
    use super::{
        EntornoDeclaracion, entorno_correspondencia, entorno_fps_salida, entorno_leer_declaracion,
        entorno_parse_fps, split_entorno, validar_banderas_entorno,
    };
    use std::path::Path;

    fn args(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    const SIN_TASA: &str = r#"{
        "schema": "saiakera.entorno-declaracion.v1",
        "source": {"path": "fuente.mp4", "origin": "sintetico-propio",
                   "declared_by": "operador"},
        "mask": "mascara.mp4",
        "background": "fondo.mp4"
    }"#;

    fn declaracion(json: &str) -> EntornoDeclaracion {
        serde_json::from_str(json).unwrap()
    }

    /// SAI-030: `--fps` se separa en ambas formas y lo ajeno,
    /// duplicado, vacío, sin valor o mal formado se rechaza.
    #[test]
    fn split_entorno_separa_fps_y_posicionales() {
        let flags = split_entorno(&args(&["componer", "d.json", "salida.mp4"])).unwrap();
        assert_eq!(
            flags.positional,
            args(&["componer", "d.json", "salida.mp4"])
        );
        assert!(flags.fps.is_none());

        let flags =
            split_entorno(&args(&["componer", "d.json", "--fps=24/1", "salida.mp4"])).unwrap();
        assert_eq!(flags.fps, Some((24, 1)));
        assert_eq!(
            flags.positional,
            args(&["componer", "d.json", "salida.mp4"])
        );

        let flags = split_entorno(&args(&[
            "componer",
            "--fps",
            "30000/1001",
            "d.json",
            "s.mp4",
        ]))
        .unwrap();
        assert_eq!(flags.fps, Some((30000, 1001)));

        assert_eq!(entorno_parse_fps("24/1").unwrap(), (24, 1));
        assert!(entorno_parse_fps("24").is_err());
        assert!(entorno_parse_fps("0/1").is_err());
        assert!(entorno_parse_fps("24/0").is_err());
        assert!(entorno_parse_fps("a/b").is_err());
        assert!(entorno_parse_fps("24/1/2").is_err());

        assert!(split_entorno(&args(&["--fps="])).is_err());
        assert!(split_entorno(&args(&["--fps"])).is_err());
        assert!(split_entorno(&args(&["--fps=24/1", "--fps=30/1"])).is_err());
        assert!(split_entorno(&args(&["--otra"])).is_err());
    }

    /// SAI-030: solo `componer` admite `--fps`; `exportar` lo
    /// rechaza y una suboperación inventada también.
    #[test]
    fn validar_banderas_entorno_por_suboperacion() {
        let flags = split_entorno(&args(&["componer", "d.json", "s.mp4", "--fps=24/1"])).unwrap();
        assert!(validar_banderas_entorno("componer", &flags).is_ok());

        let flags = split_entorno(&args(&["exportar", "i.json", "s.mp4", "--fps=24/1"])).unwrap();
        assert!(validar_banderas_entorno("exportar", &flags).is_err());

        let flags = split_entorno(&args(&["exportar", "i.json", "s.mp4"])).unwrap();
        assert!(validar_banderas_entorno("exportar", &flags).is_ok());
        assert!(validar_banderas_entorno("inventada", &flags).is_err());
    }

    /// SAI-030: la tasa manda por precedencia --fps > declaración >
    /// medida de la fuente; medio par declarado o tasa nula se
    /// rechazan, nunca se completan en silencio.
    #[test]
    fn fps_salida_respeta_la_precedencia_declarada() {
        let decl = declaracion(SIN_TASA);
        assert_eq!(
            entorno_fps_salida(&decl, Some((30, 1)), (24, 1)).unwrap(),
            (30, 1)
        );
        assert_eq!(entorno_fps_salida(&decl, None, (24, 1)).unwrap(), (24, 1));
        assert!(entorno_fps_salida(&decl, None, (0, 0)).is_err());

        let decl = declaracion(
            r#"{"schema": "saiakera.entorno-declaracion.v1",
                "source": {"path": "f.mp4", "origin": "o", "declared_by": "yo"},
                "mask": "m.mp4", "background": "b.mp4",
                "output_fps_num": 25, "output_fps_den": 1}"#,
        );
        assert_eq!(entorno_fps_salida(&decl, None, (24, 1)).unwrap(), (25, 1));
        assert_eq!(
            entorno_fps_salida(&decl, Some((30, 1)), (24, 1)).unwrap(),
            (30, 1)
        );

        let decl = declaracion(
            r#"{"schema": "saiakera.entorno-declaracion.v1",
                "source": {"path": "f.mp4", "origin": "o", "declared_by": "yo"},
                "mask": "m.mp4", "background": "b.mp4",
                "output_fps_num": 25}"#,
        );
        assert!(entorno_fps_salida(&decl, None, (24, 1)).is_err());

        let decl = declaracion(
            r#"{"schema": "saiakera.entorno-declaracion.v1",
                "source": {"path": "f.mp4", "origin": "o", "declared_by": "yo"},
                "mask": "m.mp4", "background": "b.mp4",
                "output_fps_num": 0, "output_fps_den": 1}"#,
        );
        assert!(entorno_fps_salida(&decl, None, (24, 1)).is_err());
    }

    /// SAI-030: la declaración se lee con su esquema y su contrato
    /// (licencia explícita incluida); esquema distinto, campo
    /// desconocido o JSON roto se rechazan antes de medir nada.
    #[test]
    fn leer_declaracion_exige_esquema_y_contrato() {
        let dir = std::env::temp_dir().join(format!("saiakera-sai030-decl-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let valida = dir.join("valida.json");
        std::fs::write(
            &valida,
            r#"{"schema": "saiakera.entorno-declaracion.v1",
                "source": {"path": "fuente.mp4", "origin": "sintetico-propio",
                           "declared_by": "operadora",
                           "license": {"license": "sintetico-propio; uso externo permitido",
                                        "permite_uso_externo": true,
                                        "declared_by": "operadora"}},
                "mask": "mascara.mp4", "background": "fondo.mp4",
                "output_fps_num": 24, "output_fps_den": 1,
                "correspondence_nearest": {"declared_by": "operadora",
                    "reason": "entradas a 30 fps para salida a 24 fps",
                    "output_frames": 72}}"#,
        )
        .unwrap();
        let decl = entorno_leer_declaracion(&valida).unwrap();
        assert_eq!(decl.source.origin, "sintetico-propio");
        assert_eq!(decl.source.declared_by, "operadora");
        let licencia = decl.source.license.as_ref().expect("licencia declarada");
        assert!(licencia.permite_uso_externo);
        assert_eq!(licencia.declared_by, "operadora");
        assert_eq!(
            (decl.output_fps_num, decl.output_fps_den),
            (Some(24), Some(1))
        );
        assert_eq!(
            decl.correspondence_nearest
                .as_ref()
                .expect("nearest declarado")
                .output_frames,
            72
        );
        assert!(decl.correspondence.is_none());

        let sin_licencia = dir.join("sin-licencia.json");
        std::fs::write(&sin_licencia, SIN_TASA).unwrap();
        let decl = entorno_leer_declaracion(&sin_licencia).unwrap();
        assert!(decl.source.license.is_none());

        let esquema = dir.join("esquema.json");
        std::fs::write(&esquema, SIN_TASA.replace("v1", "v9")).unwrap();
        assert!(entorno_leer_declaracion(&esquema).is_err());

        let desconocido = dir.join("desconocido.json");
        std::fs::write(
            &desconocido,
            SIN_TASA.replace(
                "\"background\": \"fondo.mp4\"",
                "\"background\": \"fondo.mp4\", \"extra\": 1",
            ),
        )
        .unwrap();
        assert!(entorno_leer_declaracion(&desconocido).is_err());

        let roto = dir.join("roto.json");
        std::fs::write(&roto, "{no json").unwrap();
        assert!(entorno_leer_declaracion(&roto).is_err());

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// SAI-030: tabla declarada y propuesta nearest son formas
    /// excluyentes; la declarada pasa tal cual con su declarante.
    #[test]
    fn correspondencia_declara_una_sola_forma() {
        let decl = declaracion(
            r#"{"schema": "saiakera.entorno-declaracion.v1",
                "source": {"path": "f.mp4", "origin": "o", "declared_by": "yo"},
                "mask": "m.mp4", "background": "b.mp4",
                "correspondence": {"declared_by": "yo", "reason": "tabla manual",
                    "output_fps_num": 24, "output_fps_den": 1,
                    "entries": [{"output_frame": 0, "source_frame": 0,
                                  "mask_frame": 0, "background_frame": 0}]},
                "correspondence_nearest": {"declared_by": "yo", "reason": "r",
                    "output_frames": 1}}"#,
        );
        assert!(
            entorno_correspondencia(
                &decl,
                (24, 1),
                Path::new("f.mp4"),
                Path::new("m.mp4"),
                Path::new("b.mp4"),
            )
            .is_err()
        );

        let decl = declaracion(
            r#"{"schema": "saiakera.entorno-declaracion.v1",
                "source": {"path": "f.mp4", "origin": "o", "declared_by": "yo"},
                "mask": "m.mp4", "background": "b.mp4",
                "correspondence": {"declared_by": "yo", "reason": "tabla manual",
                    "output_fps_num": 24, "output_fps_den": 1,
                    "entries": [{"output_frame": 0, "source_frame": 0,
                                  "mask_frame": 0, "background_frame": 0}]}}"#,
        );
        let tabla = entorno_correspondencia(
            &decl,
            (24, 1),
            Path::new("f.mp4"),
            Path::new("m.mp4"),
            Path::new("b.mp4"),
        )
        .unwrap()
        .expect("tabla declarada");
        assert_eq!(tabla.declared_by, "yo");
        assert_eq!(tabla.entries.len(), 1);

        let decl = declaracion(SIN_TASA);
        assert!(
            entorno_correspondencia(
                &decl,
                (24, 1),
                Path::new("f.mp4"),
                Path::new("m.mp4"),
                Path::new("b.mp4"),
            )
            .unwrap()
            .is_none()
        );
    }
}

/// SAI-039: límites de entrada de la CLI cableados en `main`.
#[cfg(test)]
mod limites_tests {
    use super::*;

    fn temporal(nombre: &str, contenido: &str) -> PathBuf {
        // Bajo el directorio de compilación, no en el temporal del
        // sistema: esta suite se ejecuta con `/tmp` al 100 %.
        let base = std::env::var_os("CARGO_TARGET_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target"));
        let dir = base.join("sai039-fixtures");
        fs::create_dir_all(&dir).expect("crear el directorio de fixtures");
        let ruta = dir.join(format!("{nombre}-{}", std::process::id()));
        fs::write(&ruta, contenido).expect("escribir fixture temporal");
        ruta
    }

    fn puerto() -> Brief {
        serde_json::from_str(include_str!("../examples/puerto.json"))
            .expect("leer el ejemplo de Puerto")
    }

    // El `Box` es la forma de los errores que devuelve `cargar_brief`.
    #[allow(clippy::borrowed_box)]
    fn codigo_de(err: &Box<dyn Error>) -> &'static str {
        err.downcast_ref::<EntradaError>()
            .expect("error de entrada estructurado")
            .code
    }

    #[test]
    fn sobredimensionado_se_rechaza_antes_de_parsear() {
        // El contenido no es JSON válido: si se parseara antes de
        // acotar, el código sería `invalid_input`. El tope de prueba
        // es minúsculo para no fabricar 16 MiB en la suite; la ruta
        // de producción pasa por el mismo `leer_bytes_acotado`.
        let ruta = temporal(
            "grande",
            "esto no es JSON y ocupa más que el límite de prueba",
        );
        let err = leer_json_acotado::<serde_json::Value>(&ruta, 8).unwrap_err();
        assert_eq!(err.code, INPUT_TOO_LARGE);
        assert_ne!(err.code, INVALID_INPUT);
        assert!(err.message.contains("bytes"), "{err}");
        let _ = fs::remove_file(&ruta);
    }

    #[test]
    fn presupuesto_de_muestras_explicito_en_el_limite_y_encima() {
        let mut b = puerto();
        b.frames = 240;
        b.candidate_ends_cm = vec![550; 24];
        // 240 × 24 = 5760 = MAX_SAMPLES: dentro del presupuesto.
        assert!(presupuesto_muestras(&b).is_ok());
        b.candidate_ends_cm = vec![550; 25];
        // 240 × 25 = 6000 > 5760: fuera, con su código estable.
        let err = presupuesto_muestras(&b).unwrap_err();
        assert_eq!(err.code, SAMPLE_BUDGET_EXCEEDED);
        assert!(err.message.contains("6000"), "{err}");
        assert!(err.message.contains("5760"), "{err}");
    }

    #[test]
    fn entrada_presupuesto_y_restricciones_se_distinguen() {
        // Entrada: JSON roto (ni siquiera deserializa).
        let rota = temporal("rota", "{\"version\":");
        let err_entrada = cargar_brief(&rota).unwrap_err();
        assert_eq!(codigo_de(&err_entrada), INVALID_INPUT);

        // Presupuesto: deserializa, pero exige 6000 muestras > 5760.
        let mut b = puerto();
        b.frames = 240;
        b.candidate_ends_cm = vec![550; 25];
        let sobre = temporal("sobre", &serde_json::to_string(&b).unwrap());
        let err_presupuesto = cargar_brief(&sobre).unwrap_err();
        assert_eq!(codigo_de(&err_presupuesto), SAMPLE_BUDGET_EXCEEDED);

        // Restricciones: cabe en el presupuesto (120 × 11) pero la
        // frecuencia declarada no vale.
        let mut b = puerto();
        b.fps = 0;
        let restringida = temporal("restringida", &serde_json::to_string(&b).unwrap());
        let err_restricciones = cargar_brief(&restringida).unwrap_err();
        assert_eq!(codigo_de(&err_restricciones), CONSTRAINT_VIOLATION);

        // Los tres códigos son distintos y viajan en la forma
        // estructurada habitual: {"error": {"code", ...}}.
        let codigos = [INVALID_INPUT, SAMPLE_BUDGET_EXCEEDED, CONSTRAINT_VIOLATION];
        assert_ne!(codigos[0], codigos[1]);
        assert_ne!(codigos[1], codigos[2]);
        assert_ne!(codigos[0], codigos[2]);
        for (err, esperado) in [
            (&err_entrada, INVALID_INPUT),
            (&err_presupuesto, SAMPLE_BUDGET_EXCEEDED),
            (&err_restricciones, CONSTRAINT_VIOLATION),
        ] {
            let estructura = err
                .downcast_ref::<EntradaError>()
                .expect("error de entrada estructurado");
            let valor = serde_json::to_value(estructura).unwrap();
            assert_eq!(valor["error"]["code"], esperado);
            assert!(valor["error"]["message"].is_string());
            assert!(valor["error"]["path"].is_string());
        }
        for ruta in [rota, sobre, restringida] {
            let _ = fs::remove_file(ruta);
        }
    }
}

/// Cableado de `--cache` (SAI-044): este test vivía en `src/tests.rs`,
/// que pasó a la biblioteca con el núcleo único; `split_cache` es
/// cableado del binario y el test queda junto a su función, con el
/// mismo nombre y las mismas aserciones.
#[cfg(test)]
mod cache_wiring_tests {
    use super::split_cache;

    /// La superficie CLI separa `--cache`/`--cache=DIR` de los posicionales
    /// sin tocar su orden; sin la opción no hay caché y un directorio vacío
    /// o una opción repetida son error, nunca una caché silenciosa.
    #[test]
    fn la_cli_separa_la_opcion_de_cache_de_los_posicionales() {
        fn args(v: &[&str]) -> Vec<String> {
            v.iter().map(|s| (*s).to_string()).collect()
        }
        let (cache, pos) = split_cache(&args(&["examples/puerto.json"])).unwrap();
        assert!(cache.is_none());
        assert_eq!(pos, args(&["examples/puerto.json"]));
        let (cache, pos) = split_cache(&args(&["examples/puerto.json", "--cache"])).unwrap();
        assert_eq!(
            cache,
            Some(std::path::PathBuf::from(".saiakera-cache")),
            "--cache sin valor usa el directorio por defecto"
        );
        assert_eq!(pos, args(&["examples/puerto.json"]));
        let (cache, pos) = split_cache(&args(&["--cache=/tmp/x", "a.json", "p.json"])).unwrap();
        assert_eq!(cache, Some(std::path::PathBuf::from("/tmp/x")));
        assert_eq!(pos, args(&["a.json", "p.json"]));
        assert!(
            split_cache(&args(&["a.json", "--cache", "--cache=/tmp/x"])).is_err(),
            "repetir la opción es un error"
        );
        assert!(
            split_cache(&args(&["a.json", "--cache="])).is_err(),
            "--cache= sin directorio es un error"
        );
    }
}
