//! Almacén local de tomas: guardar y revertir una propuesta aceptada
//! sin perder la anterior (SAI-008).
//!
//! Una toma es la aceptación explícita y local de una propuesta ya
//! comprobada con la superficie de SAI-007 (`repair`/`check-film`): el
//! documento de la película original nunca se escribe. El almacén es un
//! directorio aparte con esta forma:
//!
//! ```text
//! <store>/
//!   selection.json        selección vigente: {"schema","film","take_id"}
//!   selection.lock        cerrojo de escritor, solo mientras se escribe
//!   takes/<take_id>.json  tomas inmutables, una por fichero
//! ```
//!
//! Identidad e idempotencia: el identificador de una toma es el Blake3
//! de la toma padre, la revisión de origen y el parche serializado. La
//! misma operación reconocida produce el mismo identificador, así que
//! repetirla reutiliza el fichero ya publicado y no crea duplicados.
//! La caché de medidas de SAI-019 no entra en la identidad: es un
//! detalle de ejecución detrás de `Film::revision`, no procedencia.
//!
//! Concurrencia: aceptar exige que la revisión del parche sea la del
//! montaje efectivamente seleccionado. Si otro escritor ya movió la
//! selección, el segundo recibe `selection_conflict` y no escribe nada.
//! La zona crítica (releer la selección, publicar la toma y mover el
//! puntero) va bajo un cerrojo de fichero creado con `create_new`;
//! quien lo encuentra ocupado con un pid vivo también falla, y quien
//! lo encuentra con un pid muerto lo roba (un proceso cortado a mitad
//! de escritura no debe bloquear el almacén para siempre).
//!
//! Atomicidad: el orden de escritura es toma primero, selección
//! después. La toma se escribe en un temporal del mismo directorio, se
//! sincroniza y se publica con enlace duro sin sobrescribir (el
//! criterio de `guide`); solo entonces se escribe la selección en otro
//! temporal sincronizado y se renombra sobre `selection.json` (el de
//! la caché de medidas). Un corte entre ambos pasos deja la selección
//! anterior íntegra y, a lo sumo, una toma huérfana no seleccionada o
//! un temporal `.part-*` que el listado ignora. El renombrado de la
//! selección es el punto de compromiso: antes manda la toma anterior,
//! después la nueva completa, nunca una parcial.
//!
//! Procedencia: cada toma guarda la revisión de origen, la toma padre
//! (cadena hasta el original), el parche completo y el resultado de la
//! comprobación con que fue aceptada. Reabrir una toma reconstruye el
//! montaje recorriendo la cadena y reaplica la comprobación sobre la
//! base: si las medidas ya no se reproducen, la reapertura lo dice en
//! vez de fingir que la toma sigue valiendo.

use crate::film::{Film, FilmError, FilmId, FilmPatch, FilmReport, ShotId, TakeId};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::error::Error;
use std::fmt;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

/// Esquema del fichero de cada toma.
pub const TAKE_SCHEMA: &str = "saiakera.take.v1";
/// Esquema del fichero de selección.
pub const SELECTION_SCHEMA: &str = "saiakera.selection.v1";
/// La selección ya no corresponde a la revisión que el escritor creía:
/// otro escritor se le ha adelantado y no se sustituye en silencio.
pub const SELECTION_CONFLICT: &str = "selection_conflict";
/// La comprobación independiente de la propuesta no pasa: no se acepta.
pub const CHECK_FAILED: &str = "check_failed";
/// La toma pedida no existe en el almacén.
pub const TAKE_NOT_FOUND: &str = "take_not_found";
/// La toma pedida está alterada o su cadena no reconstruye el montaje.
pub const TAKE_CORRUPT: &str = "take_corrupt";
/// El almacén pertenece a otra película.
pub const STORE_MISMATCH: &str = "store_mismatch";
/// Error de lectura o escritura del almacén.
pub const STORE_ERROR: &str = "take_store_error";
/// Fallo inyectado por las pruebas del módulo en un punto de corte.
pub const INJECTED_FAILURE: &str = "injected_failure";

/// Longitud máxima de la cadena de tomas al reconstruir un montaje.
const MAX_CHAIN: usize = 64;
/// Espera máxima por el cerrojo de escritor, en milisegundos.
const LOCK_TIMEOUT_MS: u64 = 2_000;

/// Error del almacén de tomas, con código estable para el cliente.
#[derive(Debug, Clone)]
pub struct TomasError {
    /// Código estable, legible sin interpretar texto humano.
    pub code: &'static str,
    /// Explicación para la persona que lee el error.
    pub message: String,
}
impl TomasError {
    fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
    /// Traduce un error de la película conservando su código estable
    /// (`stale_revision`, `unauthorized_shot`, `end_not_allowed`, ...).
    fn from_film(e: FilmError) -> Self {
        Self {
            code: e.code,
            message: e.message,
        }
    }
    fn injected() -> Self {
        Self::new(INJECTED_FAILURE, "fallo inyectado en el guardado (prueba)")
    }
}
impl fmt::Display for TomasError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}
impl Error for TomasError {}
impl Serialize for TomasError {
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

/// Una toma guardada: procedencia completa de una aceptación.
///
/// Inmutable una vez publicada: el fichero se crea sin sobrescribir y
/// su identificador se recomputa desde el contenido al leerlo.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TakeRecord {
    /// Identificador del esquema de la toma.
    pub schema: String,
    /// Identificador de la película de origen.
    pub film: FilmId,
    /// Identificador de esta toma (deriva del contenido, ver el módulo).
    pub take_id: TakeId,
    /// Toma seleccionada al aceptar esta, o `null` si partía del original.
    pub parent_take_id: Option<TakeId>,
    /// Revisión de la película sobre la que se aplicó el parche.
    pub base_revision: String,
    /// Parche aceptado, tal como lo comprobó `check-film`.
    pub patch: FilmPatch,
    /// Resultado de la comprobación con que se aceptó.
    pub check: serde_json::Value,
}

/// Selección vigente del almacén: a qué toma apunta, si alguna.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Selection {
    /// Identificador del esquema de la selección.
    pub schema: String,
    /// Identificador de la película dueña del almacén.
    pub film: FilmId,
    /// Toma seleccionada, o `null` para el montaje original.
    pub take_id: Option<TakeId>,
}

/// Informe de una aceptación (`accept`).
#[derive(Clone, Debug, Serialize, JsonSchema)]
pub struct AcceptReport {
    /// Identificador del esquema del informe.
    pub schema: &'static str,
    /// Identificador de la película.
    pub film: FilmId,
    /// Identificador de la toma aceptada.
    pub take_id: TakeId,
    /// Toma que estaba seleccionada, o `null` si era el original.
    pub parent_take_id: Option<TakeId>,
    /// Revisión de origen de la propuesta.
    pub base_revision: String,
    /// Revisión del montaje tras aplicar el parche.
    pub patched_revision: String,
    /// Si la toma quedó seleccionada.
    pub selected: bool,
    /// Si esta llamada repitió una operación ya reconocida.
    pub idempotent_replay: bool,
    /// Resultado de la comprobación con que se aceptó.
    pub check: serde_json::Value,
}

/// Resumen de una toma para el listado (`takes`).
#[derive(Clone, Debug, Serialize, JsonSchema)]
pub struct TakeSummary {
    /// Identificador de la toma.
    pub take_id: TakeId,
    /// Toma padre, si la hay.
    pub parent_take_id: Option<TakeId>,
    /// Revisión de origen.
    pub base_revision: String,
    /// Plano reparado por el parche.
    pub shot: ShotId,
    /// Final de cámara aplicado, en centímetros.
    pub end_cm: u16,
}

/// Informe del listado de tomas (`takes`).
#[derive(Clone, Debug, Serialize, JsonSchema)]
pub struct TakesReport {
    /// Identificador del esquema del informe.
    pub schema: &'static str,
    /// Identificador de la película.
    pub film: FilmId,
    /// Ruta del almacén consultado.
    pub store: String,
    /// Toma seleccionada, o `null` si manda el original.
    pub selected_take_id: Option<TakeId>,
    /// Tomas guardadas, por identificador.
    pub takes: Vec<TakeSummary>,
}

/// Informe de selección (`select`): qué mandaba y qué manda ahora.
#[derive(Clone, Debug, Serialize, JsonSchema)]
pub struct SelectionReport {
    /// Identificador del esquema del informe.
    pub schema: &'static str,
    /// Identificador de la película.
    pub film: FilmId,
    /// Toma seleccionada antes del cambio, si la había.
    pub previous_take_id: Option<TakeId>,
    /// Toma seleccionada ahora, o `null` para el original.
    pub selected_take_id: Option<TakeId>,
    /// Revisión del montaje que queda seleccionado.
    pub selected_revision: String,
}

/// Informe de reapertura de una toma (`open-take`).
#[derive(Clone, Debug, Serialize)]
pub struct OpenReport {
    /// Identificador del esquema del informe.
    pub schema: &'static str,
    /// Identificador de la toma.
    pub take_id: TakeId,
    /// Identificador de la película.
    pub film: FilmId,
    /// Toma padre, si la hay.
    pub parent_take_id: Option<TakeId>,
    /// Revisión de origen guardada en la toma.
    pub base_revision: String,
    /// Parche guardado en la toma.
    pub patch: FilmPatch,
    /// Revisión del montaje reconstruido desde la toma.
    pub patched_revision: String,
    /// Comprobación guardada al aceptar.
    pub check: serde_json::Value,
    /// Comprobación recomputada sobre la base reconstruida, si aplica.
    pub check_recomputed: Option<serde_json::Value>,
    /// Código del error al recomprobar, si no se pudo aplicar el parche.
    pub check_error: Option<String>,
    /// Si lo recomputado reproduce lo guardado al aceptar.
    pub check_matches: bool,
    /// Informe del montaje reconstruido.
    pub report: FilmReport,
}

/// Punto de interrupción simulada durante el guardado. Lo construyen
/// solo las pruebas del módulo; la CLI nunca lo activa.
#[allow(dead_code)]
#[derive(Clone, Copy, PartialEq, Eq)]
enum FailPoint {
    /// Corte tras publicar la toma y antes de mover la selección.
    AfterTakePublished,
    /// Corte con el temporal de la toma a medio escribir.
    DuringTakeWrite,
}

fn store_err(message: impl Into<String>) -> TomasError {
    TomasError::new(STORE_ERROR, message)
}

/// Partes útiles de un parche: plano, revisión de origen y final.
fn patch_parts(patch: &FilmPatch) -> (&str, &str, u16) {
    let FilmPatch::SetCameraEnd {
        shot,
        base_revision,
        end_cm,
        ..
    } = patch;
    (shot.as_str(), base_revision, *end_cm)
}

/// Identificador de una toma: Blake3 de la toma padre (o de su
/// ausencia), la revisión de origen y el parche serializado. Es lo
/// que hace reconocible una operación repetida.
pub fn take_id_for(parent_take_id: Option<&str>, base_revision: &str, patch: &FilmPatch) -> TakeId {
    let mut h = blake3::Hasher::new();
    h.update(b"saiakera:take:v1");
    h.update(parent_take_id.unwrap_or("").as_bytes());
    h.update(&[0]);
    h.update(base_revision.as_bytes());
    h.update(&[0]);
    h.update(&serde_json::to_vec(patch).expect("Serialización de parche"));
    TakeId::new(h.finalize().to_hex().to_string())
}

/// Un identificador de toma con forma válida puede nombrar un fichero.
fn valid_take_id(id: &str) -> bool {
    id.len() == 64
        && id
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn selection_path(store: &Path) -> PathBuf {
    store.join("selection.json")
}

fn takes_dir(store: &Path) -> PathBuf {
    store.join("takes")
}

fn take_path(store: &Path, take_id: &str) -> PathBuf {
    takes_dir(store).join(format!("{take_id}.json"))
}

/// Lee la selección sin crear nada: un almacén ausente es "el original".
fn read_selection(store: &Path, film_id: &str) -> Result<Option<Selection>, TomasError> {
    let raw = match fs::read(selection_path(store)) {
        Ok(raw) => raw,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => {
            return Err(store_err(format!(
                "No se puede leer la selección en {}: {e}",
                store.display()
            )));
        }
    };
    let sel: Selection = serde_json::from_slice(&raw).map_err(|e| {
        TomasError::new(
            TAKE_CORRUPT,
            format!("La selección del almacén no es legible: {e}"),
        )
    })?;
    if sel.schema != SELECTION_SCHEMA {
        return Err(TomasError::new(
            TAKE_CORRUPT,
            format!(
                "La selección declara el esquema {} y no {SELECTION_SCHEMA}",
                sel.schema
            ),
        ));
    }
    if sel.film != film_id {
        return Err(TomasError::new(
            STORE_MISMATCH,
            format!(
                "El almacén es de la película {} y no de {film_id}",
                sel.film
            ),
        ));
    }
    Ok(Some(sel))
}

/// Parsea y verifica una toma ya leída: esquema, identidad derivada y
/// coherencia entre la revisión guardada y la del parche.
fn parse_take(raw: &[u8], file_take_id: &str) -> Result<TakeRecord, TomasError> {
    let rec: TakeRecord = serde_json::from_slice(raw).map_err(|e| {
        TomasError::new(
            TAKE_CORRUPT,
            format!("La toma {file_take_id} no es legible: {e}"),
        )
    })?;
    if rec.schema != TAKE_SCHEMA || rec.take_id != file_take_id {
        return Err(TomasError::new(
            TAKE_CORRUPT,
            format!("La toma {file_take_id} no coincide con su contenido"),
        ));
    }
    let (_, patch_base, _) = patch_parts(&rec.patch);
    if patch_base != rec.base_revision
        || rec.take_id
            != take_id_for(
                rec.parent_take_id.as_ref().map(|t| t.as_str()),
                &rec.base_revision,
                &rec.patch,
            )
    {
        return Err(TomasError::new(
            TAKE_CORRUPT,
            format!("La toma {file_take_id} no coincide con su contenido"),
        ));
    }
    Ok(rec)
}

fn load_take(store: &Path, take_id: &str) -> Result<TakeRecord, TomasError> {
    if !valid_take_id(take_id) {
        return Err(TomasError::new(
            TAKE_NOT_FOUND,
            format!("No hay ninguna toma {take_id} en el almacén"),
        ));
    }
    let raw = fs::read(take_path(store, take_id)).map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            TomasError::new(
                TAKE_NOT_FOUND,
                format!("No hay ninguna toma {take_id} en el almacén"),
            )
        } else {
            store_err(format!("No se puede leer la toma {take_id}: {e}"))
        }
    })?;
    parse_take(&raw, take_id)
}

/// Reconstruye el montaje de una toma recorriendo su cadena hasta el
/// original y aplicando cada parche sobre la base que le corresponde.
/// Devuelve la película reconstruida y el registro de la toma pedida.
fn resolve_take(
    film: &Film,
    store: &Path,
    take_id: &str,
) -> Result<(Film, TakeRecord), TomasError> {
    let mut chain: Vec<TakeRecord> = Vec::new();
    let mut seen: BTreeSet<String> = BTreeSet::new();
    let mut current = take_id.to_string();
    loop {
        if chain.len() >= MAX_CHAIN || !seen.insert(current.clone()) {
            return Err(TomasError::new(
                TAKE_CORRUPT,
                format!("La cadena de la toma {take_id} es demasiado larga o circular"),
            ));
        }
        let rec = load_take(store, &current)?;
        if rec.film != film.film {
            return Err(TomasError::new(
                TAKE_CORRUPT,
                format!(
                    "La toma {} es de la película {} y no de {}",
                    rec.take_id, rec.film, film.film
                ),
            ));
        }
        let parent = rec.parent_take_id.clone();
        chain.push(rec);
        match parent {
            Some(p) => current = p.to_string(),
            None => break,
        }
    }
    let mut rebuilt = film.clone();
    for rec in chain.iter().rev() {
        let (shot, _, end_cm) = patch_parts(&rec.patch);
        rebuilt = rebuilt
            .apply_film_patch(&rec.patch, shot, &[end_cm])
            .map_err(|e| {
                TomasError::new(
                    TAKE_CORRUPT,
                    format!(
                        "La cadena de la toma {take_id} no reconstruye: {} ({})",
                        e.message, e.code
                    ),
                )
            })?;
    }
    let newest = chain.into_iter().next().expect("cadena no vacía");
    Ok((rebuilt, newest))
}

/// Montaje efectivamente seleccionado y la toma padre para una nueva
/// aceptación: el original si no hay selección o apunta a `null`.
fn resolve_effective(
    film: &Film,
    store: &Path,
    selection: Option<&Selection>,
) -> Result<(Film, Option<TakeId>), TomasError> {
    match selection.and_then(|s| s.take_id.clone()) {
        None => Ok((film.clone(), None)),
        Some(id) => {
            let (patched, _) = resolve_take(film, store, id.as_str())?;
            Ok((patched, Some(id)))
        }
    }
}

/// Cerrojo de escritor del almacén. Al soltarlo lo retira solo si
/// sigue siendo el suyo.
#[derive(Debug)]
struct LockGuard {
    path: PathBuf,
    pid: u32,
}
impl Drop for LockGuard {
    fn drop(&mut self) {
        if let Ok(owner) = fs::read_to_string(&self.path)
            && owner.trim() == self.pid.to_string()
        {
            let _ = fs::remove_file(&self.path);
        }
    }
}

/// ¿Sigue vivo ese pid? En un sistema sin `/proc` se presume vivo:
/// robar un cerrojo en duda sería peor que esperar.
fn pid_alive(pid: u32) -> bool {
    if !Path::new("/proc").exists() {
        return true;
    }
    Path::new(&format!("/proc/{pid}")).exists()
}

fn acquire_lock(store: &Path, timeout: Duration) -> Result<LockGuard, TomasError> {
    fs::create_dir_all(store).map_err(|e| {
        store_err(format!(
            "No se puede crear el almacén {}: {e}",
            store.display()
        ))
    })?;
    let path = store.join("selection.lock");
    let pid = std::process::id();
    let deadline = Instant::now() + timeout;
    loop {
        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(mut file) => {
                file.write_all(pid.to_string().as_bytes())
                    .and_then(|()| file.sync_all())
                    .map_err(|e| store_err(format!("No se puede escribir el cerrojo: {e}")))?;
                return Ok(LockGuard { path, pid });
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                let owner = fs::read_to_string(&path)
                    .ok()
                    .and_then(|text| text.trim().parse::<u32>().ok());
                if let Some(owner_pid) = owner
                    && owner_pid != pid
                    && !pid_alive(owner_pid)
                {
                    // El dueño murió a mitad de escritura: se roba
                    // el cerrojo en vez de bloquear el almacén.
                    let _ = fs::remove_file(&path);
                    continue;
                }
                if Instant::now() >= deadline {
                    return Err(TomasError::new(
                        SELECTION_CONFLICT,
                        "Otro escritor mantiene el almacén ocupado; inténtalo de nuevo",
                    ));
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(e) => {
                return Err(store_err(format!(
                    "No se puede tomar el cerrojo del almacén: {e}"
                )));
            }
        }
    }
}

/// Nombre temporal único en el mismo directorio que su destino.
fn temp_path(dir: &Path, stem: &str) -> PathBuf {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    dir.join(format!(".{stem}.part-{}-{n}", std::process::id()))
}

/// Sincroniza un directorio para que el renombrado sea durable. Es un
/// refuerzo: si el sistema no lo admite, el renombrado ya es atómico.
fn sync_dir(dir: &Path) {
    if let Ok(file) = fs::File::open(dir) {
        let _ = file.sync_all();
    }
}

/// Publica una toma sin sobrescribir: temporal sincronizado en el
/// mismo directorio y enlace duro al destino. Si el destino ya existe
/// con el mismo contenido, la operación es una repetición reconocida.
fn publish_take(
    store: &Path,
    record: &TakeRecord,
    failpoint: Option<FailPoint>,
) -> Result<(), TomasError> {
    let dir = takes_dir(store);
    let dest = take_path(store, &record.take_id);
    if dest.exists() {
        let existing = load_take(store, &record.take_id)?;
        let same_patch =
            serde_json::to_value(&existing.patch).ok() == serde_json::to_value(&record.patch).ok();
        if same_patch && existing.check == record.check {
            return Ok(());
        }
        return Err(TomasError::new(
            TAKE_CORRUPT,
            format!("La toma {} ya existe con otro contenido", record.take_id),
        ));
    }
    fs::create_dir_all(&dir).map_err(|e| {
        store_err(format!(
            "No se puede crear el directorio de tomas {}: {e}",
            dir.display()
        ))
    })?;
    let bytes = serde_json::to_vec_pretty(record).map_err(|e| {
        store_err(format!(
            "No se puede serializar la toma {}: {e}",
            record.take_id
        ))
    })?;
    let temp = temp_path(&dir, &record.take_id);
    {
        let mut file = fs::File::create_new(&temp)
            .map_err(|e| store_err(format!("No se puede crear el temporal de la toma: {e}")))?;
        file.write_all(&bytes)
            .map_err(|e| store_err(format!("No se puede escribir la toma: {e}")))?;
        if failpoint == Some(FailPoint::DuringTakeWrite) {
            // Corte simulado: el temporal queda a medio publicar.
            return Err(TomasError::injected());
        }
        file.sync_all()
            .map_err(|e| store_err(format!("No se puede sincronizar la toma: {e}")))?;
    }
    match fs::hard_link(&temp, &dest) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            // Otro escritor publicó la misma toma mientras tanto; el
            // contenido es el mismo por identidad, no un duplicado.
            let _ = fs::remove_file(&temp);
            return Ok(());
        }
        Err(e) => {
            let _ = fs::remove_file(&temp);
            return Err(store_err(format!(
                "No se puede publicar la toma {}: {e}",
                record.take_id
            )));
        }
    }
    let _ = fs::remove_file(&temp);
    sync_dir(&dir);
    Ok(())
}

/// Mueve el puntero de selección: temporal sincronizado y renombrado
/// atómico sobre `selection.json`. Es el punto de compromiso.
fn write_selection(
    store: &Path,
    film_id: &str,
    take_id: Option<&str>,
    failpoint: Option<FailPoint>,
) -> Result<(), TomasError> {
    let selection = Selection {
        schema: SELECTION_SCHEMA.to_string(),
        film: FilmId::from(film_id),
        take_id: take_id.map(TakeId::from),
    };
    let bytes = serde_json::to_vec_pretty(&selection)
        .map_err(|e| store_err(format!("No se puede serializar la selección: {e}")))?;
    let temp = temp_path(store, "selection");
    {
        let mut file = fs::File::create_new(&temp).map_err(|e| {
            store_err(format!(
                "No se puede crear el temporal de la selección: {e}"
            ))
        })?;
        file.write_all(&bytes)
            .map_err(|e| store_err(format!("No se puede escribir la selección: {e}")))?;
        file.sync_all()
            .map_err(|e| store_err(format!("No se puede sincronizar la selección: {e}")))?;
    }
    if failpoint == Some(FailPoint::AfterTakePublished) {
        // Corte simulado tras publicar la toma: manda la selección vieja.
        return Err(TomasError::injected());
    }
    fs::rename(&temp, selection_path(store)).map_err(|e| {
        let _ = fs::remove_file(&temp);
        store_err(format!("No se puede publicar la selección: {e}"))
    })?;
    sync_dir(store);
    Ok(())
}

/// Acepta una propuesta vigente y la vuelve durable como toma
/// seleccionada, sin tocar el documento original.
///
/// La propuesta se comprueba contra el montaje efectivamente
/// seleccionado con la misma vía independiente de `check-film`; solo
/// una comprobación en verde se guarda. Cualquier rechazo (parche
/// desfasado, plano o final no autorizados, medidas que no cuadran o
/// selección movida por otro escritor) deja el almacén intacto.
pub fn accept(
    film: &Film,
    patch: &FilmPatch,
    authorized_shot: &str,
    authorized_ends_cm: &[u16],
    store: &Path,
) -> Result<AcceptReport, TomasError> {
    accept_inner(
        film,
        patch,
        authorized_shot,
        authorized_ends_cm,
        store,
        None,
    )
}

fn accept_inner(
    film: &Film,
    patch: &FilmPatch,
    authorized_shot: &str,
    authorized_ends_cm: &[u16],
    store: &Path,
    failpoint: Option<FailPoint>,
) -> Result<AcceptReport, TomasError> {
    let (_, patch_base, end_cm) = patch_parts(patch);
    // Foto inicial sin crear nada: si la propuesta no vale sobre el
    // montaje seleccionado, se rechaza antes de tocar el almacén.
    let before = read_selection(store, &film.film)?;
    // Repetición reconocida: si la toma seleccionada ya es exactamente
    // esta operación, no hay nada que comprobar contra el montaje
    // seleccionado (su revisión ya es la del parche aplicado) ni que
    // escribir. Se verifica contra su propia base y bajo el cerrojo:
    // si la selección se movió mientras tanto, es un conflicto normal.
    if let Some(selected_id) = before.as_ref().and_then(|s| s.take_id.clone())
        && let Ok(record) = load_take(store, &selected_id)
    {
        let same_patch =
            serde_json::to_value(&record.patch).ok() == serde_json::to_value(patch).ok();
        if same_patch && record.base_revision == patch_base {
            let base = match &record.parent_take_id {
                Some(parent) => resolve_take(film, store, parent)?.0,
                None => film.clone(),
            };
            let check = base
                .check_film_patch(patch, authorized_shot, authorized_ends_cm)
                .map_err(TomasError::from_film)?;
            if !check.passed {
                return Err(TomasError::new(
                    CHECK_FAILED,
                    format!(
                        "La comprobación del parche para {authorized_shot} no pasa \
                             (medidas reproducidas: {}, candidata válida: {}); no se acepta",
                        check.measures_match, check.selectable
                    ),
                ));
            }
            let patched_revision = resolve_take(film, store, &selected_id)?.0.revision();
            let _lock = acquire_lock(store, Duration::from_millis(LOCK_TIMEOUT_MS))?;
            let now = read_selection(store, &film.film)?;
            if now
                .as_ref()
                .and_then(|s| s.take_id.as_ref().map(|t| t.as_str()))
                == Some(selected_id.as_str())
            {
                return Ok(AcceptReport {
                    schema: "saiakera.take-accept.v1",
                    film: film.film.clone(),
                    take_id: selected_id,
                    parent_take_id: record.parent_take_id.clone(),
                    base_revision: patch_base.to_string(),
                    patched_revision,
                    selected: true,
                    idempotent_replay: true,
                    check: record.check.clone(),
                });
            }
            return Err(TomasError::new(
                SELECTION_CONFLICT,
                "La selección cambió mientras se repetía la aceptación; no se toca nada",
            ));
        }
    }
    let (effective, parent_id) = resolve_effective(film, store, before.as_ref())?;
    let check = effective
        .check_film_patch(patch, authorized_shot, authorized_ends_cm)
        .map_err(TomasError::from_film)?;
    if !check.passed {
        return Err(TomasError::new(
            CHECK_FAILED,
            format!(
                "La comprobación del parche para {authorized_shot} no pasa \
                 (medidas reproducidas: {}, candidata válida: {}); no se acepta",
                check.measures_match, check.selectable
            ),
        ));
    }
    let take_id = take_id_for(parent_id.as_ref().map(|t| t.as_str()), patch_base, patch);
    let patched = effective
        .apply_film_patch(patch, authorized_shot, &[end_cm])
        .map_err(TomasError::from_film)?;
    let patched_revision = patched.revision();
    let check_value =
        serde_json::to_value(&check).map_err(|e| store_err(format!("Comprobación: {e}")))?;

    // Zona crítica: releer la selección por si otro escritor se movió
    // mientras se comprobaba. Sin este segundo vistazo, dos escritores
    // podrían sustituirse el uno al otro en silencio.
    let _lock = acquire_lock(store, Duration::from_millis(LOCK_TIMEOUT_MS))?;
    let now = read_selection(store, &film.film)?;
    if now
        .as_ref()
        .and_then(|s| s.take_id.as_ref().map(|t| t.as_str()))
        == Some(take_id.as_str())
    {
        // La misma operación ya está aceptada y seleccionada: repetirla
        // no crea otra toma ni mueve nada.
        load_take(store, &take_id)?;
        return Ok(AcceptReport {
            schema: "saiakera.take-accept.v1",
            film: film.film.clone(),
            take_id,
            parent_take_id: parent_id,
            base_revision: patch_base.to_string(),
            patched_revision,
            selected: true,
            idempotent_replay: true,
            check: check_value,
        });
    }
    let (effective_now, parent_now) = resolve_effective(film, store, now.as_ref())?;
    if effective_now.revision() != patch_base {
        return Err(TomasError::new(
            SELECTION_CONFLICT,
            format!(
                "La selección ya no está en la revisión {}; otro escritor la movió \
                 (seleccionada: {}); esta aceptación no sustituye en silencio",
                patch_base,
                parent_now
                    .as_ref()
                    .map(|t| t.as_str())
                    .unwrap_or("el original")
            ),
        ));
    }
    let record = TakeRecord {
        schema: TAKE_SCHEMA.to_string(),
        film: film.film.clone(),
        take_id: take_id.clone(),
        parent_take_id: parent_now.clone(),
        base_revision: patch_base.to_string(),
        patch: patch.clone(),
        check: check_value.clone(),
    };
    publish_take(store, &record, failpoint)?;
    write_selection(store, &film.film, Some(&take_id), failpoint)?;
    Ok(AcceptReport {
        schema: "saiakera.take-accept.v1",
        film: film.film.clone(),
        take_id,
        parent_take_id: parent_now,
        base_revision: patch_base.to_string(),
        patched_revision,
        selected: true,
        idempotent_replay: false,
        check: check_value,
    })
}

/// Lista las tomas del almacén y cuál está seleccionada.
pub fn list(film: &Film, store: &Path) -> Result<TakesReport, TomasError> {
    let selection = read_selection(store, &film.film)?;
    let mut summaries = Vec::new();
    let dir = takes_dir(store);
    if dir.exists() {
        let mut paths: Vec<PathBuf> = Vec::new();
        let entries = fs::read_dir(&dir).map_err(|e| {
            store_err(format!(
                "No se puede leer el directorio de tomas {}: {e}",
                dir.display()
            ))
        })?;
        for entry in entries {
            let entry =
                entry.map_err(|e| store_err(format!("No se puede leer el almacén: {e}")))?;
            let path = entry.path();
            let is_take = path.extension().is_some_and(|ext| ext == "json")
                && path
                    .file_stem()
                    .and_then(|stem| stem.to_str())
                    .is_some_and(valid_take_id);
            if is_take {
                paths.push(path);
            }
        }
        paths.sort();
        for path in paths {
            let stem = path
                .file_stem()
                .and_then(|s| s.to_str())
                .expect("stem ya validado")
                .to_string();
            let raw = fs::read(&path)
                .map_err(|e| store_err(format!("No se puede leer la toma {stem}: {e}")))?;
            let rec = parse_take(&raw, &stem)?;
            if rec.film != film.film {
                return Err(TomasError::new(
                    STORE_MISMATCH,
                    format!(
                        "La toma {stem} es de la película {} y no de {}",
                        rec.film, film.film
                    ),
                ));
            }
            let (shot, _, end_cm) = patch_parts(&rec.patch);
            summaries.push(TakeSummary {
                take_id: rec.take_id,
                parent_take_id: rec.parent_take_id,
                base_revision: rec.base_revision,
                shot: ShotId::from(shot),
                end_cm,
            });
        }
    }
    Ok(TakesReport {
        schema: "saiakera.takes.v1",
        film: film.film.clone(),
        store: store.display().to_string(),
        selected_take_id: selection.and_then(|s| s.take_id),
        takes: summaries,
    })
}

/// Reabre una toma: reconstruye su montaje, reaplica la comprobación
/// guardada sobre la base reconstruida y adjunta el informe completo.
pub fn open_take(film: &Film, take_id: &str, store: &Path) -> Result<OpenReport, TomasError> {
    let (patched, record) = resolve_take(film, store, take_id)?;
    let (shot, _, end_cm) = patch_parts(&record.patch);
    let base = match &record.parent_take_id {
        Some(parent) => resolve_take(film, store, parent)?.0,
        None => film.clone(),
    };
    let (check_recomputed, check_error) =
        match base.check_film_patch(&record.patch, shot, &[end_cm]) {
            Ok(check) => (
                Some(
                    serde_json::to_value(&check)
                        .map_err(|e| store_err(format!("Comprobación: {e}")))?,
                ),
                None,
            ),
            Err(e) => (None, Some(format!("{}: {}", e.code, e.message))),
        };
    let check_matches = check_recomputed.as_ref() == Some(&record.check);
    let report = patched.report().map_err(TomasError::from_film)?;
    Ok(OpenReport {
        schema: "saiakera.take-open.v1",
        take_id: record.take_id.clone(),
        film: record.film.clone(),
        parent_take_id: record.parent_take_id.clone(),
        base_revision: record.base_revision.clone(),
        patch: record.patch.clone(),
        patched_revision: patched.revision(),
        check: record.check.clone(),
        check_recomputed,
        check_error,
        check_matches,
        report,
    })
}

/// Selecciona una toma (o el original con `None`) como montaje vigente.
///
/// Es una operación explícita del operador sobre una toma ya guardada:
/// antes de mover el puntero se comprueba que la toma existe y que su
/// cadena reconstruye el montaje. Serializa con `accept` por el mismo
/// cerrojo, así que nunca deja una selección a medias.
pub fn select(
    film: &Film,
    target: Option<&str>,
    store: &Path,
) -> Result<SelectionReport, TomasError> {
    let target_id = match target {
        Some("original") => None,
        Some(id) => Some(id),
        None => None,
    };
    if let Some(id) = target_id {
        // Falla antes de crear o tocar nada si la toma no reconstruye.
        resolve_take(film, store, id)?;
    }
    let _lock = acquire_lock(store, Duration::from_millis(LOCK_TIMEOUT_MS))?;
    let before = read_selection(store, &film.film)?;
    let previous_take_id = before.as_ref().and_then(|s| s.take_id.clone());
    if let Some(id) = target_id {
        resolve_take(film, store, id)?;
    }
    write_selection(store, &film.film, target_id, None)?;
    let (effective, _) =
        resolve_effective(film, store, read_selection(store, &film.film)?.as_ref())?;
    Ok(SelectionReport {
        schema: "saiakera.selection-report.v1",
        film: film.film.clone(),
        previous_take_id,
        selected_take_id: target_id.map(TakeId::from),
        selected_revision: effective.revision(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::film::ExpectedMeasures;

    /// Directorio de almacén temporal y único por prueba.
    fn store_dir(name: &str) -> PathBuf {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir =
            std::env::temp_dir().join(format!("sai008-tomas-{name}-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// La película de SAI-007 con la dirección declarada libre, que es
    /// donde `repair` propone un parche en vez de un conflicto.
    fn film_libre() -> Film {
        let mut f: Film =
            serde_json::from_str(include_str!("../examples/film-repara.json")).unwrap();
        f.continuity.as_mut().unwrap().preserve_direction = false;
        f
    }

    /// Parche verificable para un final elegible, construido desde la
    /// candidata de `repair` igual que hace la búsqueda.
    fn parche_para(f: &Film, shot: &str, ends: &[u16], end_cm: u16) -> FilmPatch {
        let report = f.repair(shot, ends).unwrap();
        let cand = report
            .candidates
            .iter()
            .find(|c| c.end_cm == end_cm)
            .expect("candidata evaluada");
        assert!(cand.eligible, "la candidata {end_cm} debe ser elegible");
        FilmPatch::SetCameraEnd {
            shot: ShotId::from(shot),
            base_revision: f.revision(),
            end_cm,
            expected: ExpectedMeasures {
                visibility_passed: true,
                failed_frames: cand.failed_frames.unwrap(),
                reveal_min_pct: cand.reveal_min_pct.unwrap(),
                hidden_max_pct: cand.hidden_max_pct.unwrap(),
                continuity_verdict: cand.continuity_verdict.clone(),
                continuity_certified: cand.continuity_certified,
            },
        }
    }

    /// Fotografía byte a byte del almacén: selección y ficheros de tomas.
    fn snapshot(store: &Path) -> Vec<(String, Vec<u8>)> {
        let mut out = Vec::new();
        let mut paths = Vec::new();
        if let Ok(entries) = fs::read_dir(store) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_file() && path.file_name().is_some_and(|n| n == "selection.json") {
                    paths.push(path);
                }
            }
        }
        if let Ok(entries) = fs::read_dir(takes_dir(store)) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_file() {
                    paths.push(path);
                }
            }
        }
        paths.sort();
        for path in paths {
            let rel = path
                .strip_prefix(store)
                .unwrap()
                .to_string_lossy()
                .to_string();
            out.push((rel, fs::read(&path).unwrap()));
        }
        out
    }

    fn camara_b(f: &Film) -> u16 {
        f.shots.iter().find(|s| s.id == "B").unwrap().camera_end_cm
    }

    /// AC1: aceptar una propuesta vigente crea una toma reabrible con
    /// revisión de origen, parche y comprobación; seleccionar la
    /// anterior (o el original) restaura su montaje exacto. El
    /// original en memoria no se toca nunca.
    #[test]
    #[cfg_attr(debug_assertions, ignore = "evalúa montajes completos en release")]
    fn ac1_aceptar_reabrir_y_seleccionar_la_anterior() {
        let f = film_libre();
        let original = serde_json::to_vec(&f).unwrap();
        let store = store_dir("ac1");
        let patch550 = parche_para(&f, "B", &[400, 550, 900], 550);

        let aceptada = accept(&f, &patch550, "B", &[400, 550, 900], &store).unwrap();
        assert!(aceptada.selected && !aceptada.idempotent_replay);
        assert_eq!(aceptada.base_revision, f.revision());
        assert_eq!(aceptada.check["passed"], true);
        assert_eq!(
            serde_json::to_vec(&f).unwrap(),
            original,
            "el original no se toca"
        );

        // Reapertura: misma comprobación reproducida y veredicto en verde.
        let abierta = open_take(&f, &aceptada.take_id, &store).unwrap();
        assert!(abierta.check_matches, "{abierta:?}");
        assert_eq!(abierta.patched_revision, aceptada.patched_revision);
        assert!(
            abierta.report.verdict.as_ref().unwrap().passed,
            "el montaje de la toma cumple"
        );
        let valor_toma1 = serde_json::to_value(&abierta.report).unwrap();

        // Segunda toma encadenada sobre la primera (550 -> 900).
        let montaje1 = resolve_take(&f, &store, &aceptada.take_id).unwrap().0;
        let patch900 = parche_para(&montaje1, "B", &[550, 900], 900);
        let segunda = accept(&f, &patch900, "B", &[550, 900], &store).unwrap();
        assert_eq!(
            segunda.parent_take_id.as_ref().map(|t| t.as_str()),
            Some(aceptada.take_id.as_str())
        );
        assert_ne!(segunda.take_id, aceptada.take_id);
        assert_eq!(
            camara_b(&resolve_take(&f, &store, &segunda.take_id).unwrap().0),
            900
        );

        // Seleccionar la anterior restaura el montaje previo exacto.
        let sel = select(&f, Some(&aceptada.take_id), &store).unwrap();
        assert_eq!(
            sel.previous_take_id.as_ref().map(|t| t.as_str()),
            Some(segunda.take_id.as_str())
        );
        assert_eq!(sel.selected_revision, aceptada.patched_revision);
        let restaurada = open_take(&f, &aceptada.take_id, &store).unwrap();
        assert_eq!(
            serde_json::to_value(&restaurada.report).unwrap(),
            valor_toma1
        );

        // Y el original sigue siendo seleccionable, sin perder las tomas.
        let sel = select(&f, None, &store).unwrap();
        assert_eq!(sel.selected_revision, f.revision());
        assert_eq!(list(&f, &store).unwrap().takes.len(), 2);
        let _ = fs::remove_dir_all(&store);
    }

    /// AC2: un segundo escritor desde la misma revisión no sustituye
    /// en silencio; un parche desfasado, no autorizado o con medidas
    /// que no cuadran deja el almacén byte a byte intacto.
    #[test]
    #[cfg_attr(debug_assertions, ignore = "evalúa montajes completos en release")]
    fn ac2_conflicto_y_rechazos_dejan_el_almacen_intacto() {
        let f = film_libre();
        let store = store_dir("ac2");
        let patch550 = parche_para(&f, "B", &[400, 550, 900], 550);
        let patch900 = parche_para(&f, "B", &[400, 550, 900], 900);
        let primera = accept(&f, &patch550, "B", &[400, 550, 900], &store).unwrap();
        let antes = snapshot(&store);

        // Segundo escritor desde la revisión original: conflicto explícito.
        let err = accept(&f, &patch900, "B", &[400, 550, 900], &store).unwrap_err();
        assert_eq!(err.code, crate::film::STALE_REVISION, "{err:?}");
        assert_eq!(snapshot(&store), antes, "sin sustitución silenciosa");

        // Parche desfasado a secas, sobre un almacén vacío.
        let store2 = store_dir("ac2b");
        let mut desfasado = patch550.clone();
        let FilmPatch::SetCameraEnd { base_revision, .. } = &mut desfasado;
        *base_revision = "0".repeat(64);
        let err = accept(&f, &desfasado, "B", &[550], &store2).unwrap_err();
        assert_eq!(err.code, crate::film::STALE_REVISION);
        assert!(
            snapshot(&store2).is_empty(),
            "ni el directorio de tomas se crea"
        );

        // Plano no autorizado (el anterior está bloqueado en SAI-007).
        let mut intruso = patch550.clone();
        let FilmPatch::SetCameraEnd { shot, .. } = &mut intruso;
        *shot = "A".into();
        let err = accept(&f, &intruso, "B", &[550], &store2).unwrap_err();
        assert_eq!(err.code, crate::film::UNAUTHORIZED_SHOT);
        assert!(snapshot(&store2).is_empty());

        // Final no autorizado para el plano.
        let err = accept(&f, &patch550, "B", &[900], &store2).unwrap_err();
        assert_eq!(err.code, crate::film::END_NOT_ALLOWED);
        assert!(snapshot(&store2).is_empty());

        // Medidas que no cuadran: la comprobación no pasa y no se guarda.
        let mut miente = patch550.clone();
        let FilmPatch::SetCameraEnd { expected, .. } = &mut miente;
        expected.failed_frames = 7;
        let err = accept(&f, &miente, "B", &[550], &store2).unwrap_err();
        assert_eq!(err.code, CHECK_FAILED);
        assert!(snapshot(&store2).is_empty());

        // La selección ganadora sigue siendo la primera.
        assert_eq!(
            list(&f, &store).unwrap().selected_take_id,
            Some(primera.take_id)
        );
        let _ = fs::remove_dir_all(&store);
        let _ = fs::remove_dir_all(&store2);
    }

    /// AC3: un corte durante el guardado deja la selección íntegra y
    /// repetir la misma operación no duplica tomas.
    #[test]
    #[cfg_attr(debug_assertions, ignore = "evalúa montajes completos en release")]
    fn ac3_corte_durante_el_guardado_y_repeticion_sin_duplicar() {
        let f = film_libre();
        let store = store_dir("ac3");
        let patch550 = parche_para(&f, "B", &[400, 550, 900], 550);
        let primera = accept(&f, &patch550, "B", &[400, 550, 900], &store).unwrap();
        let montaje1 = resolve_take(&f, &store, &primera.take_id).unwrap().0;
        let patch900 = parche_para(&montaje1, "B", &[550, 900], 900);
        let seleccion_previa = fs::read(selection_path(&store)).unwrap();

        // Corte tras publicar la toma y antes de mover la selección.
        let err = accept_inner(
            &f,
            &patch900,
            "B",
            &[550, 900],
            &store,
            Some(FailPoint::AfterTakePublished),
        )
        .unwrap_err();
        assert_eq!(err.code, INJECTED_FAILURE);
        assert_eq!(
            fs::read(selection_path(&store)).unwrap(),
            seleccion_previa,
            "la selección queda íntegra"
        );
        assert_eq!(
            list(&f, &store).unwrap().selected_take_id,
            Some(primera.take_id.clone())
        );

        // Repetir la operación cortada: misma toma, sin duplicar.
        let ids_tras_corte: Vec<String> = list(&f, &store)
            .unwrap()
            .takes
            .iter()
            .map(|t| t.take_id.to_string())
            .collect();
        let segunda = accept(&f, &patch900, "B", &[550, 900], &store).unwrap();
        assert!(ids_tras_corte.contains(&segunda.take_id));
        assert_eq!(list(&f, &store).unwrap().takes.len(), 2);
        assert_eq!(
            list(&f, &store).unwrap().selected_take_id,
            Some(segunda.take_id.clone())
        );

        // Repetir la ya aceptada y seleccionada: replay idempotente.
        let antes = snapshot(&store);
        let repetida = accept(&f, &patch900, "B", &[550, 900], &store).unwrap();
        assert!(repetida.idempotent_replay);
        assert_eq!(repetida.take_id, segunda.take_id);
        assert_eq!(snapshot(&store), antes);
        assert_eq!(list(&f, &store).unwrap().takes.len(), 2);

        // Corte con el temporal a medio escribir en un almacén nuevo.
        let store2 = store_dir("ac3b");
        let err = accept_inner(
            &f,
            &patch550,
            "B",
            &[550],
            &store2,
            Some(FailPoint::DuringTakeWrite),
        )
        .unwrap_err();
        assert_eq!(err.code, INJECTED_FAILURE);
        assert!(!selection_path(&store2).exists(), "sin selección parcial");
        assert!(list(&f, &store2).unwrap().takes.is_empty());
        let aceptada = accept(&f, &patch550, "B", &[550], &store2).unwrap();
        assert_eq!(list(&f, &store2).unwrap().takes.len(), 1);
        assert_eq!(aceptada.take_id, primera.take_id);
        let _ = fs::remove_dir_all(&store);
        let _ = fs::remove_dir_all(&store2);
    }

    /// El cerrojo de escritor: un dueño vivo bloquea con conflicto y
    /// uno muerto (proceso cortado) se roba para no bloquear siempre.
    #[test]
    fn cerrojo_roba_el_de_un_pid_muerto_y_respeta_el_vivo() {
        let store = store_dir("lock");
        let camino = store.join("selection.lock");
        fs::write(&camino, std::process::id().to_string()).unwrap();
        let err = acquire_lock(&store, Duration::from_millis(60)).unwrap_err();
        assert_eq!(err.code, SELECTION_CONFLICT);

        let muerto = 4_194_303u32;
        if !Path::new(&format!("/proc/{muerto}")).exists() {
            fs::write(&camino, muerto.to_string()).unwrap();
            let guard = acquire_lock(&store, Duration::from_millis(60)).unwrap();
            assert_eq!(
                fs::read_to_string(&camino).unwrap().trim(),
                std::process::id().to_string()
            );
            drop(guard);
            assert!(!camino.exists(), "al soltarlo retira solo el suyo");
        }
        let _ = fs::remove_dir_all(&store);
    }

    /// Una toma alterada (contenido que no deriva su identificador) se
    /// detecta al reabrir y al listar, sin fingir que vale.
    #[test]
    #[cfg_attr(debug_assertions, ignore = "evalúa montajes completos en release")]
    fn toma_alterada_se_detecta() {
        let f = film_libre();
        let store = store_dir("corrupt");
        let patch = parche_para(&f, "B", &[400, 550, 900], 550);
        let aceptada = accept(&f, &patch, "B", &[550], &store).unwrap();
        let path = take_path(&store, &aceptada.take_id);
        let mut rec: TakeRecord = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        let FilmPatch::SetCameraEnd { end_cm, .. } = &mut rec.patch;
        *end_cm = 900;
        fs::write(&path, serde_json::to_vec_pretty(&rec).unwrap()).unwrap();
        assert_eq!(
            open_take(&f, &aceptada.take_id, &store).unwrap_err().code,
            TAKE_CORRUPT
        );
        assert_eq!(list(&f, &store).unwrap_err().code, TAKE_CORRUPT);
        let _ = fs::remove_dir_all(&store);
    }
}
