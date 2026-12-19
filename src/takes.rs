//! Local take store: saving and reverting an accepted proposal
//! without losing the previous one (SAI-008).
//!
//! A take is the explicit, local acceptance of a proposal already
//! checked with the SAI-007 surface (`repair`/`check-film`): the
//! original film document is never written. The store is a separate
//! directory with this shape:
//!
//! ```text
//! <store>/
//!   selection.json        current selection: {"schema","film","take_id"}
//!   selection.lock        writer lock, only while writing
//!   takes/<take_id>.json  immutable takes, one per file
//! ```
//!
//! Identity and idempotence: a take's identifier is the Blake3
//! of the parent take, the base revision and the serialized patch. The
//! same recognized operation produces the same identifier, so
//! repeating it reuses the already published file and creates no duplicates.
//! The SAI-019 measure cache does not enter the identity: it is an
//! execution detail behind `Film::revision`, not provenance.
//!
//! Concurrency: accepting requires the patch revision to be that of
//! the effectively selected montage. If another writer already moved the
//! selection, the second one gets `selection_conflict` and writes nothing.
//! The critical section (re-reading the selection, publishing the take and moving the
//! pointer) runs under a file lock created with `create_new`;
//! whoever finds it occupied by a live pid also fails, and whoever
//! finds it with a dead pid steals it (a process cut midway
//! through writing must not block the store forever).
//!
//! Atomicity: the write order is take first, selection
//! second. The take is written to a temporary file in the same directory,
//! synced and published with a hard link without overwriting (the
//! `guide` criterion); only then is the selection written to another
//! synced temporary file and renamed over `selection.json` (the measure
//! cache's pattern). A cut between both steps leaves the previous
//! selection intact and, at most, an unselected orphan take or
//! a `.part-*` temporary file that listings ignore. Renaming the
//! selection is the commit point: before it the previous take rules,
//! after it the new complete one, never a partial one.
//!
//! Provenance: each take stores the base revision, the parent take
//! (chain up to the original), the full patch and the result of the
//! check it was accepted with. Reopening a take rebuilds the
//! montage by walking the chain and reapplies the check on the
//! base: if the measures no longer reproduce, the reopening says so
//! instead of pretending the take still holds.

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

/// Schema of each take file.
pub const TAKE_SCHEMA: &str = "saiakera.take.v1";
/// Schema of the selection file.
pub const SELECTION_SCHEMA: &str = "saiakera.selection.v1";
/// The selection no longer matches the revision the writer believed in:
/// another writer got ahead and nothing is substituted silently.
pub const SELECTION_CONFLICT: &str = "selection_conflict";
/// The independent check of the proposal does not pass: it is not accepted.
pub const CHECK_FAILED: &str = "check_failed";
/// The requested take does not exist in the store.
pub const TAKE_NOT_FOUND: &str = "take_not_found";
/// The requested take is altered or its chain does not rebuild the montage.
pub const TAKE_CORRUPT: &str = "take_corrupt";
/// The store belongs to another film.
pub const STORE_MISMATCH: &str = "store_mismatch";
/// Read or write failure of the store.
pub const STORE_ERROR: &str = "take_store_error";
/// Failure injected by the module tests at a cut point.
pub const INJECTED_FAILURE: &str = "injected_failure";

/// Maximum length of the take chain when rebuilding a montage.
const MAX_CHAIN: usize = 64;
/// Maximum wait for the writer lock, in milliseconds.
const LOCK_TIMEOUT_MS: u64 = 2_000;

/// Take store error, with a stable code for the client.
#[derive(Debug, Clone)]
pub struct TakesError {
    /// Stable code, readable without interpreting human text.
    pub code: &'static str,
    /// Explanation for the person reading the error.
    pub message: String,
}
impl TakesError {
    fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
    /// Translates a film error keeping its stable code
    /// (`stale_revision`, `unauthorized_shot`, `end_not_allowed`, ...).
    fn from_film(e: FilmError) -> Self {
        Self {
            code: e.code,
            message: e.message,
        }
    }
    fn injected() -> Self {
        Self::new(INJECTED_FAILURE, "injected failure during saving (test)")
    }
}
impl fmt::Display for TakesError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}
impl Error for TakesError {}
impl Serialize for TakesError {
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

/// A stored take: full provenance of an acceptance.
///
/// Immutable once published: the file is created without overwriting and
/// its identifier is recomputed from the content when read.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TakeRecord {
    /// Identifier of the take schema.
    pub schema: String,
    /// Identifier of the source film.
    pub film: FilmId,
    /// Identifier of this take (derived from the content, see the module).
    pub take_id: TakeId,
    /// Take selected when this one was accepted, or `null` if it started from the original.
    pub parent_take_id: Option<TakeId>,
    /// Revision of the film the patch was applied on.
    pub base_revision: String,
    /// Accepted patch, exactly as `check-film` checked it.
    pub patch: FilmPatch,
    /// Result of the check it was accepted with.
    pub check: serde_json::Value,
}

/// Current selection of the store: which take it points to, if any.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Selection {
    /// Identifier of the selection schema.
    pub schema: String,
    /// Identifier of the film owning the store.
    pub film: FilmId,
    /// Selected take, or `null` for the original montage.
    pub take_id: Option<TakeId>,
}

/// Report of an acceptance (`accept`).
#[derive(Clone, Debug, Serialize, JsonSchema)]
pub struct AcceptReport {
    /// Identifier of the report schema.
    pub schema: &'static str,
    /// Identifier of the film.
    pub film: FilmId,
    /// Identifier of the accepted take.
    pub take_id: TakeId,
    /// Take that was selected, or `null` if it was the original.
    pub parent_take_id: Option<TakeId>,
    /// Base revision of the proposal.
    pub base_revision: String,
    /// Revision of the montage after applying the patch.
    pub patched_revision: String,
    /// Whether the take ended up selected.
    pub selected: bool,
    /// Whether this call replayed an already recognized operation.
    pub idempotent_replay: bool,
    /// Result of the check it was accepted with.
    pub check: serde_json::Value,
}

/// Summary of a take for the listing (`takes`).
#[derive(Clone, Debug, Serialize, JsonSchema)]
pub struct TakeSummary {
    /// Identifier of the take.
    pub take_id: TakeId,
    /// Parent take, if any.
    pub parent_take_id: Option<TakeId>,
    /// Base revision.
    pub base_revision: String,
    /// Shot repaired by the patch.
    pub shot: ShotId,
    /// Camera end applied, in centimeters.
    pub end_cm: u16,
}

/// Report of the take listing (`takes`).
#[derive(Clone, Debug, Serialize, JsonSchema)]
pub struct TakesReport {
    /// Identifier of the report schema.
    pub schema: &'static str,
    /// Identifier of the film.
    pub film: FilmId,
    /// Path of the consulted store.
    pub store: String,
    /// Selected take, or `null` if the original rules.
    pub selected_take_id: Option<TakeId>,
    /// Stored takes, by identifier.
    pub takes: Vec<TakeSummary>,
}

/// Report of a selection (`select`): what ruled and what rules now.
#[derive(Clone, Debug, Serialize, JsonSchema)]
pub struct SelectionReport {
    /// Identifier of the report schema.
    pub schema: &'static str,
    /// Identifier of the film.
    pub film: FilmId,
    /// Take selected before the change, if there was one.
    pub previous_take_id: Option<TakeId>,
    /// Take selected now, or `null` for the original.
    pub selected_take_id: Option<TakeId>,
    /// Revision of the montage that stays selected.
    pub selected_revision: String,
}

/// Report of reopening a take (`open-take`).
#[derive(Clone, Debug, Serialize)]
pub struct OpenReport {
    /// Identifier of the report schema.
    pub schema: &'static str,
    /// Identifier of the take.
    pub take_id: TakeId,
    /// Identifier of the film.
    pub film: FilmId,
    /// Parent take, if any.
    pub parent_take_id: Option<TakeId>,
    /// Base revision stored in the take.
    pub base_revision: String,
    /// Patch stored in the take.
    pub patch: FilmPatch,
    /// Revision of the montage rebuilt from the take.
    pub patched_revision: String,
    /// Check stored at acceptance.
    pub check: serde_json::Value,
    /// Check recomputed on the rebuilt base, if applicable.
    pub check_recomputed: Option<serde_json::Value>,
    /// Code of the error when rechecking, if the patch could not be applied.
    pub check_error: Option<String>,
    /// Whether the recomputed check reproduces the stored one.
    pub check_matches: bool,
    /// Report of the rebuilt montage.
    pub report: FilmReport,
}

/// Simulated interruption point during saving. Only the module
/// tests build it; the CLI never activates it.
#[allow(dead_code)]
#[derive(Clone, Copy, PartialEq, Eq)]
enum FailPoint {
    /// Cut after publishing the take and before moving the selection.
    AfterTakePublished,
    /// Cut with the take temporary file half-written.
    DuringTakeWrite,
}

fn store_err(message: impl Into<String>) -> TakesError {
    TakesError::new(STORE_ERROR, message)
}

/// Useful parts of a patch: shot, base revision and end.
fn patch_parts(patch: &FilmPatch) -> (&str, &str, u16) {
    let FilmPatch::SetCameraEnd {
        shot,
        base_revision,
        end_cm,
        ..
    } = patch;
    (shot.as_str(), base_revision, *end_cm)
}

/// Identifier of a take: Blake3 of the parent take (or of its
/// absence), the base revision and the serialized patch. It is what
/// makes a repeated operation recognizable.
pub fn take_id_for(parent_take_id: Option<&str>, base_revision: &str, patch: &FilmPatch) -> TakeId {
    let mut h = blake3::Hasher::new();
    h.update(b"saiakera:take:v1");
    h.update(parent_take_id.unwrap_or("").as_bytes());
    h.update(&[0]);
    h.update(base_revision.as_bytes());
    h.update(&[0]);
    h.update(&serde_json::to_vec(patch).expect("Patch serialization"));
    TakeId::new(h.finalize().to_hex().to_string())
}

/// A take identifier with valid shape can name a file.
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

/// Reads the selection without creating anything: a missing store is "the original".
fn read_selection(store: &Path, film_id: &str) -> Result<Option<Selection>, TakesError> {
    let raw = match fs::read(selection_path(store)) {
        Ok(raw) => raw,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => {
            return Err(store_err(format!(
                "Cannot read the selection in {}: {e}",
                store.display()
            )));
        }
    };
    let sel: Selection = serde_json::from_slice(&raw).map_err(|e| {
        TakesError::new(
            TAKE_CORRUPT,
            format!("The store selection is not readable: {e}"),
        )
    })?;
    if sel.schema != SELECTION_SCHEMA {
        return Err(TakesError::new(
            TAKE_CORRUPT,
            format!(
                "The selection declares schema {} and not {SELECTION_SCHEMA}",
                sel.schema
            ),
        ));
    }
    if sel.film != film_id {
        return Err(TakesError::new(
            STORE_MISMATCH,
            format!(
                "The store belongs to film {} and not to {film_id}",
                sel.film
            ),
        ));
    }
    Ok(Some(sel))
}

/// Parses and verifies an already read take: schema, derived identity and
/// coherence between the stored revision and the patch's.
fn parse_take(raw: &[u8], file_take_id: &str) -> Result<TakeRecord, TakesError> {
    let rec: TakeRecord = serde_json::from_slice(raw).map_err(|e| {
        TakesError::new(
            TAKE_CORRUPT,
            format!("Take {file_take_id} is not readable: {e}"),
        )
    })?;
    if rec.schema != TAKE_SCHEMA || rec.take_id != file_take_id {
        return Err(TakesError::new(
            TAKE_CORRUPT,
            format!("Take {file_take_id} does not match its content"),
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
        return Err(TakesError::new(
            TAKE_CORRUPT,
            format!("Take {file_take_id} does not match its content"),
        ));
    }
    Ok(rec)
}

fn load_take(store: &Path, take_id: &str) -> Result<TakeRecord, TakesError> {
    if !valid_take_id(take_id) {
        return Err(TakesError::new(
            TAKE_NOT_FOUND,
            format!("There is no take {take_id} in the store"),
        ));
    }
    let raw = fs::read(take_path(store, take_id)).map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            TakesError::new(
                TAKE_NOT_FOUND,
                format!("There is no take {take_id} in the store"),
            )
        } else {
            store_err(format!("Cannot read take {take_id}: {e}"))
        }
    })?;
    parse_take(&raw, take_id)
}

/// Rebuilds the montage of a take by walking its chain up to the
/// original and applying each patch on its corresponding base.
/// Returns the rebuilt film and the record of the requested take.
fn resolve_take(
    film: &Film,
    store: &Path,
    take_id: &str,
) -> Result<(Film, TakeRecord), TakesError> {
    let mut chain: Vec<TakeRecord> = Vec::new();
    let mut seen: BTreeSet<String> = BTreeSet::new();
    let mut current = take_id.to_string();
    loop {
        if chain.len() >= MAX_CHAIN || !seen.insert(current.clone()) {
            return Err(TakesError::new(
                TAKE_CORRUPT,
                format!("The chain of take {take_id} is too long or circular"),
            ));
        }
        let rec = load_take(store, &current)?;
        if rec.film != film.film {
            return Err(TakesError::new(
                TAKE_CORRUPT,
                format!(
                    "Take {} belongs to film {} and not to {}",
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
                TakesError::new(
                    TAKE_CORRUPT,
                    format!(
                        "The chain of take {take_id} does not rebuild: {} ({})",
                        e.message, e.code
                    ),
                )
            })?;
    }
    let newest = chain.into_iter().next().expect("non-empty chain");
    Ok((rebuilt, newest))
}

/// Effectively selected montage and the parent take for a new
/// acceptance: the original if there is no selection or it points to `null`.
fn resolve_effective(
    film: &Film,
    store: &Path,
    selection: Option<&Selection>,
) -> Result<(Film, Option<TakeId>), TakesError> {
    match selection.and_then(|s| s.take_id.clone()) {
        None => Ok((film.clone(), None)),
        Some(id) => {
            let (patched, _) = resolve_take(film, store, id.as_str())?;
            Ok((patched, Some(id)))
        }
    }
}

/// Writer lock of the store. On drop it removes itself only if
/// it is still its own.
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

/// Is that pid still alive? On a system without `/proc` it is presumed alive:
/// stealing a lock in doubt would be worse than waiting.
fn pid_alive(pid: u32) -> bool {
    if !Path::new("/proc").exists() {
        return true;
    }
    Path::new(&format!("/proc/{pid}")).exists()
}

fn acquire_lock(store: &Path, timeout: Duration) -> Result<LockGuard, TakesError> {
    fs::create_dir_all(store)
        .map_err(|e| store_err(format!("Cannot create the store {}: {e}", store.display())))?;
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
                    .map_err(|e| store_err(format!("Cannot write the lock: {e}")))?;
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
                    // The owner died midway through writing: the lock is stolen
                    // instead of blocking the store.
                    let _ = fs::remove_file(&path);
                    continue;
                }
                if Instant::now() >= deadline {
                    return Err(TakesError::new(
                        SELECTION_CONFLICT,
                        "Another writer keeps the store busy; try again",
                    ));
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(e) => {
                return Err(store_err(format!("Cannot take the store lock: {e}")));
            }
        }
    }
}

/// Unique temporary name in the same directory as its destination.
fn temp_path(dir: &Path, stem: &str) -> PathBuf {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    dir.join(format!(".{stem}.part-{}-{n}", std::process::id()))
}

/// Syncs a directory so the rename is durable. It is a
/// reinforcement: if the system does not allow it, the rename is already atomic.
fn sync_dir(dir: &Path) {
    if let Ok(file) = fs::File::open(dir) {
        let _ = file.sync_all();
    }
}

/// Publishes a take without overwriting: synced temporary file in the
/// same directory and hard link to the destination. If the destination already exists
/// with the same content, the operation is a recognized replay.
fn publish_take(
    store: &Path,
    record: &TakeRecord,
    failpoint: Option<FailPoint>,
) -> Result<(), TakesError> {
    let dir = takes_dir(store);
    let dest = take_path(store, &record.take_id);
    if dest.exists() {
        let existing = load_take(store, &record.take_id)?;
        let same_patch =
            serde_json::to_value(&existing.patch).ok() == serde_json::to_value(&record.patch).ok();
        if same_patch && existing.check == record.check {
            return Ok(());
        }
        return Err(TakesError::new(
            TAKE_CORRUPT,
            format!(
                "Take {} already exists with different content",
                record.take_id
            ),
        ));
    }
    fs::create_dir_all(&dir).map_err(|e| {
        store_err(format!(
            "Cannot create the takes directory {}: {e}",
            dir.display()
        ))
    })?;
    let bytes = serde_json::to_vec_pretty(record)
        .map_err(|e| store_err(format!("Cannot serialize take {}: {e}", record.take_id)))?;
    let temp = temp_path(&dir, &record.take_id);
    {
        let mut file = fs::File::create_new(&temp)
            .map_err(|e| store_err(format!("Cannot create the take temporary file: {e}")))?;
        file.write_all(&bytes)
            .map_err(|e| store_err(format!("Cannot write the take: {e}")))?;
        if failpoint == Some(FailPoint::DuringTakeWrite) {
            // Simulated cut: the temporary file stays half-published.
            return Err(TakesError::injected());
        }
        file.sync_all()
            .map_err(|e| store_err(format!("Cannot sync the take: {e}")))?;
    }
    match fs::hard_link(&temp, &dest) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            // Another writer published the same take meanwhile; the
            // content is the same by identity, not a duplicate.
            let _ = fs::remove_file(&temp);
            return Ok(());
        }
        Err(e) => {
            let _ = fs::remove_file(&temp);
            return Err(store_err(format!(
                "Cannot publish take {}: {e}",
                record.take_id
            )));
        }
    }
    let _ = fs::remove_file(&temp);
    sync_dir(&dir);
    Ok(())
}

/// Moves the selection pointer: synced temporary file and atomic rename
/// over `selection.json`. It is the commit point.
fn write_selection(
    store: &Path,
    film_id: &str,
    take_id: Option<&str>,
    failpoint: Option<FailPoint>,
) -> Result<(), TakesError> {
    let selection = Selection {
        schema: SELECTION_SCHEMA.to_string(),
        film: FilmId::from(film_id),
        take_id: take_id.map(TakeId::from),
    };
    let bytes = serde_json::to_vec_pretty(&selection)
        .map_err(|e| store_err(format!("Cannot serialize the selection: {e}")))?;
    let temp = temp_path(store, "selection");
    {
        let mut file = fs::File::create_new(&temp)
            .map_err(|e| store_err(format!("Cannot create the selection temporary file: {e}")))?;
        file.write_all(&bytes)
            .map_err(|e| store_err(format!("Cannot write the selection: {e}")))?;
        file.sync_all()
            .map_err(|e| store_err(format!("Cannot sync the selection: {e}")))?;
    }
    if failpoint == Some(FailPoint::AfterTakePublished) {
        // Simulated cut after publishing the take: the old selection rules.
        return Err(TakesError::injected());
    }
    fs::rename(&temp, selection_path(store)).map_err(|e| {
        let _ = fs::remove_file(&temp);
        store_err(format!("Cannot publish the selection: {e}"))
    })?;
    sync_dir(store);
    Ok(())
}

/// Accepts a current proposal and makes it durable as the selected take,
/// without touching the original document.
///
/// The proposal is checked against the effectively selected montage
/// with the same independent `check-film` path; only a passing check
/// is stored. Any rejection (stale patch, unauthorized shot or end,
/// measures that do not square, or a selection moved by another writer)
/// leaves the store intact.
pub fn accept(
    film: &Film,
    patch: &FilmPatch,
    authorized_shot: &str,
    authorized_ends_cm: &[u16],
    store: &Path,
) -> Result<AcceptReport, TakesError> {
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
) -> Result<AcceptReport, TakesError> {
    let (_, patch_base, end_cm) = patch_parts(patch);
    // Initial snapshot without creating anything: if the proposal does not hold on the
    // selected montage, it is rejected before touching the store.
    let before = read_selection(store, &film.film)?;
    // Recognized replay: if the selected take is already exactly this
    // operation, there is nothing to check against the selected montage
    // (its revision already is that of the applied patch) nor to
    // write. It is verified against its own base and under the lock:
    // if the selection moved meanwhile, it is a normal conflict.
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
                .map_err(TakesError::from_film)?;
            if !check.passed {
                return Err(TakesError::new(
                    CHECK_FAILED,
                    format!(
                        "The check of the patch for {authorized_shot} does not pass \
                             (measures reproduced: {}, valid candidate: {}); it is not accepted",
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
            return Err(TakesError::new(
                SELECTION_CONFLICT,
                "The selection changed while replaying the acceptance; nothing is touched",
            ));
        }
    }
    let (effective, parent_id) = resolve_effective(film, store, before.as_ref())?;
    let check = effective
        .check_film_patch(patch, authorized_shot, authorized_ends_cm)
        .map_err(TakesError::from_film)?;
    if !check.passed {
        return Err(TakesError::new(
            CHECK_FAILED,
            format!(
                "The check of the patch for {authorized_shot} does not pass \
                 (measures reproduced: {}, valid candidate: {}); it is not accepted",
                check.measures_match, check.selectable
            ),
        ));
    }
    let take_id = take_id_for(parent_id.as_ref().map(|t| t.as_str()), patch_base, patch);
    let patched = effective
        .apply_film_patch(patch, authorized_shot, &[end_cm])
        .map_err(TakesError::from_film)?;
    let patched_revision = patched.revision();
    let check_value = serde_json::to_value(&check).map_err(|e| store_err(format!("Check: {e}")))?;

    // Critical section: re-reading the selection in case another writer moved
    // while checking. Without this second look, two writers
    // could substitute each other silently.
    let _lock = acquire_lock(store, Duration::from_millis(LOCK_TIMEOUT_MS))?;
    let now = read_selection(store, &film.film)?;
    if now
        .as_ref()
        .and_then(|s| s.take_id.as_ref().map(|t| t.as_str()))
        == Some(take_id.as_str())
    {
        // The same operation is already accepted and selected: repeating it
        // creates no other take and moves nothing.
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
        return Err(TakesError::new(
            SELECTION_CONFLICT,
            format!(
                "The selection is no longer at revision {}; another writer moved it \
                 (selected: {}); this acceptance does not substitute silently",
                patch_base,
                parent_now
                    .as_ref()
                    .map(|t| t.as_str())
                    .unwrap_or("the original")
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

/// Lists the takes of the store and which one is selected.
pub fn list(film: &Film, store: &Path) -> Result<TakesReport, TakesError> {
    let selection = read_selection(store, &film.film)?;
    let mut summaries = Vec::new();
    let dir = takes_dir(store);
    if dir.exists() {
        let mut paths: Vec<PathBuf> = Vec::new();
        let entries = fs::read_dir(&dir).map_err(|e| {
            store_err(format!(
                "Cannot read the takes directory {}: {e}",
                dir.display()
            ))
        })?;
        for entry in entries {
            let entry = entry.map_err(|e| store_err(format!("Cannot read the store: {e}")))?;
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
                .expect("stem already validated")
                .to_string();
            let raw =
                fs::read(&path).map_err(|e| store_err(format!("Cannot read take {stem}: {e}")))?;
            let rec = parse_take(&raw, &stem)?;
            if rec.film != film.film {
                return Err(TakesError::new(
                    STORE_MISMATCH,
                    format!(
                        "Take {stem} belongs to film {} and not to {}",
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

/// Reopens a take: rebuilds its montage, reapplies the stored check
/// on the rebuilt base and attaches the full report.
pub fn open_take(film: &Film, take_id: &str, store: &Path) -> Result<OpenReport, TakesError> {
    let (patched, record) = resolve_take(film, store, take_id)?;
    let (shot, _, end_cm) = patch_parts(&record.patch);
    let base = match &record.parent_take_id {
        Some(parent) => resolve_take(film, store, parent)?.0,
        None => film.clone(),
    };
    let (check_recomputed, check_error) =
        match base.check_film_patch(&record.patch, shot, &[end_cm]) {
            Ok(check) => (
                Some(serde_json::to_value(&check).map_err(|e| store_err(format!("Check: {e}")))?),
                None,
            ),
            Err(e) => (None, Some(format!("{}: {}", e.code, e.message))),
        };
    let check_matches = check_recomputed.as_ref() == Some(&record.check);
    let report = patched.report().map_err(TakesError::from_film)?;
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

/// Selects a take (or the original with `None`) as the current montage.
///
/// It is an explicit operator operation on an already stored take:
/// before moving the pointer it checks that the take exists and that its
/// chain rebuilds the montage. It serializes with `accept` through the same
/// lock, so it never leaves a half-done selection.
pub fn select(
    film: &Film,
    target: Option<&str>,
    store: &Path,
) -> Result<SelectionReport, TakesError> {
    let target_id = match target {
        Some("original") => None,
        Some(id) => Some(id),
        None => None,
    };
    if let Some(id) = target_id {
        // Fails before creating or touching anything if the take does not rebuild.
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

/// Actual take authority of a store for one film, read from the
/// store itself (SAI-063): which take is selected, the montage
/// effectively selected, and whether an approved take therefore
/// protects the document. Derived by [`authority`] from
/// `selection.json` plus the rebuilt take chain — callers never
/// supply it, and a missing store is the unprotected original.
#[derive(Clone, Debug)]
pub struct AuthoritySnapshot {
    /// Take selected in the store, or `None` for the original.
    pub selected_take_id: Option<TakeId>,
    /// SAI-047 revision of the effectively selected montage.
    pub effective_revision: String,
    /// Whether an approved take is selected and thus protects the
    /// effective document from proposals made against another base.
    pub protected: bool,
    /// The effectively selected montage, rebuilt from the store.
    pub effective: Film,
}

/// Reads the store's actual authority for `film` without creating
/// or modifying anything: a missing store is the original,
/// unprotected montage, and a store belonging to another film is
/// refused with [`STORE_MISMATCH`].
pub fn authority(film: &Film, store: &Path) -> Result<AuthoritySnapshot, TakesError> {
    let selection = read_selection(store, &film.film)?;
    let (effective, selected_take_id) = resolve_effective(film, store, selection.as_ref())?;
    Ok(AuthoritySnapshot {
        protected: selected_take_id.is_some(),
        effective_revision: effective.revision(),
        selected_take_id,
        effective,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::film::ExpectedMeasures;

    /// Temporary store directory, unique per test.
    fn store_dir(name: &str) -> PathBuf {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir =
            std::env::temp_dir().join(format!("sai008-takes-{name}-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// The SAI-007 film with the declared free direction, which is
    /// where `repair` proposes a patch instead of a conflict.
    fn free_film() -> Film {
        let mut f: Film =
            serde_json::from_str(include_str!("../examples/film-repara.json")).unwrap();
        f.continuity.as_mut().unwrap().preserve_direction = false;
        f
    }

    /// Verifiable patch for an eligible end, built from the
    /// `repair` candidate exactly as the search does.
    fn patch_for(f: &Film, shot: &str, ends: &[u16], end_cm: u16) -> FilmPatch {
        let report = f.repair(shot, ends).unwrap();
        let cand = report
            .candidates
            .iter()
            .find(|c| c.end_cm == end_cm)
            .expect("evaluated candidate");
        assert!(cand.eligible, "candidate {end_cm} must be eligible");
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

    /// Byte-by-byte snapshot of the store: selection and take files.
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

    fn camera_b(f: &Film) -> u16 {
        f.shots.iter().find(|s| s.id == "B").unwrap().camera_end_cm
    }

    /// AC1: accepting a current proposal creates a reopenable take with
    /// base revision, patch and check; selecting the previous one
    /// (or the original) restores its exact montage. The in-memory
    /// original is never touched.
    #[test]
    #[cfg_attr(debug_assertions, ignore = "evaluates full montages in release")]
    fn ac1_accept_reopen_and_select_the_previous_one() {
        let f = free_film();
        let original = serde_json::to_vec(&f).unwrap();
        let store = store_dir("ac1");
        let patch550 = patch_for(&f, "B", &[400, 550, 900], 550);

        let accepted = accept(&f, &patch550, "B", &[400, 550, 900], &store).unwrap();
        assert!(accepted.selected && !accepted.idempotent_replay);
        assert_eq!(accepted.base_revision, f.revision());
        assert_eq!(accepted.check["passed"], true);
        assert_eq!(
            serde_json::to_vec(&f).unwrap(),
            original,
            "the original is not touched"
        );

        // Reopening: same check reproduced and verdict passing.
        let opened = open_take(&f, &accepted.take_id, &store).unwrap();
        assert!(opened.check_matches, "{opened:?}");
        assert_eq!(opened.patched_revision, accepted.patched_revision);
        assert!(
            opened.report.verdict.as_ref().unwrap().passed,
            "the take montage passes"
        );
        let take1_value = serde_json::to_value(&opened.report).unwrap();

        // Second take chained on the first (550 -> 900).
        let film1 = resolve_take(&f, &store, &accepted.take_id).unwrap().0;
        let patch900 = patch_for(&film1, "B", &[550, 900], 900);
        let second_take = accept(&f, &patch900, "B", &[550, 900], &store).unwrap();
        assert_eq!(
            second_take.parent_take_id.as_ref().map(|t| t.as_str()),
            Some(accepted.take_id.as_str())
        );
        assert_ne!(second_take.take_id, accepted.take_id);
        assert_eq!(
            camera_b(&resolve_take(&f, &store, &second_take.take_id).unwrap().0),
            900
        );

        // Selecting the previous one restores the exact previous montage.
        let sel = select(&f, Some(&accepted.take_id), &store).unwrap();
        assert_eq!(
            sel.previous_take_id.as_ref().map(|t| t.as_str()),
            Some(second_take.take_id.as_str())
        );
        assert_eq!(sel.selected_revision, accepted.patched_revision);
        let restored_film = open_take(&f, &accepted.take_id, &store).unwrap();
        assert_eq!(
            serde_json::to_value(&restored_film.report).unwrap(),
            take1_value
        );

        // And the original stays selectable, without losing the takes.
        let sel = select(&f, None, &store).unwrap();
        assert_eq!(sel.selected_revision, f.revision());
        assert_eq!(list(&f, &store).unwrap().takes.len(), 2);
        let _ = fs::remove_dir_all(&store);
    }

    /// AC2: a second writer from the same revision does not substitute
    /// silently; a stale, unauthorized patch or one whose measures
    /// do not square leaves the store byte-by-byte intact.
    #[test]
    #[cfg_attr(debug_assertions, ignore = "evaluates full montages in release")]
    fn ac2_conflict_and_rejections_leave_the_store_intact() {
        let f = free_film();
        let store = store_dir("ac2");
        let patch550 = patch_for(&f, "B", &[400, 550, 900], 550);
        let patch900 = patch_for(&f, "B", &[400, 550, 900], 900);
        let first_take = accept(&f, &patch550, "B", &[400, 550, 900], &store).unwrap();
        let before_snapshot = snapshot(&store);

        // Second writer from the original revision: explicit conflict.
        let err = accept(&f, &patch900, "B", &[400, 550, 900], &store).unwrap_err();
        assert_eq!(err.code, crate::film::STALE_REVISION, "{err:?}");
        assert_eq!(
            snapshot(&store),
            before_snapshot,
            "without silent substitution"
        );

        // Plain stale patch, on an empty store.
        let store2 = store_dir("ac2b");
        let mut stale_patch = patch550.clone();
        let FilmPatch::SetCameraEnd { base_revision, .. } = &mut stale_patch;
        *base_revision = "0".repeat(64);
        let err = accept(&f, &stale_patch, "B", &[550], &store2).unwrap_err();
        assert_eq!(err.code, crate::film::STALE_REVISION);
        assert!(
            snapshot(&store2).is_empty(),
            "nor is the takes directory created"
        );

        // Unauthorized shot (the previous one is locked in SAI-007).
        let mut intruder_patch = patch550.clone();
        let FilmPatch::SetCameraEnd { shot, .. } = &mut intruder_patch;
        *shot = "A".into();
        let err = accept(&f, &intruder_patch, "B", &[550], &store2).unwrap_err();
        assert_eq!(err.code, crate::film::UNAUTHORIZED_SHOT);
        assert!(snapshot(&store2).is_empty());

        // Unauthorized end for the shot.
        let err = accept(&f, &patch550, "B", &[900], &store2).unwrap_err();
        assert_eq!(err.code, crate::film::END_NOT_ALLOWED);
        assert!(snapshot(&store2).is_empty());

        // Measures that do not square: the check does not pass and nothing is stored.
        let mut lying_patch = patch550.clone();
        let FilmPatch::SetCameraEnd { expected, .. } = &mut lying_patch;
        expected.failed_frames = 7;
        let err = accept(&f, &lying_patch, "B", &[550], &store2).unwrap_err();
        assert_eq!(err.code, CHECK_FAILED);
        assert!(snapshot(&store2).is_empty());

        // The winning selection is still the first one.
        assert_eq!(
            list(&f, &store).unwrap().selected_take_id,
            Some(first_take.take_id)
        );
        let _ = fs::remove_dir_all(&store);
        let _ = fs::remove_dir_all(&store2);
    }

    /// AC3: a cut during saving leaves the selection intact and
    /// repeating the same operation does not duplicate takes.
    #[test]
    #[cfg_attr(debug_assertions, ignore = "evaluates full montages in release")]
    fn ac3_cut_during_save_and_replay_without_duplicating() {
        let f = free_film();
        let store = store_dir("ac3");
        let patch550 = patch_for(&f, "B", &[400, 550, 900], 550);
        let first_take = accept(&f, &patch550, "B", &[400, 550, 900], &store).unwrap();
        let film1 = resolve_take(&f, &store, &first_take.take_id).unwrap().0;
        let patch900 = patch_for(&film1, "B", &[550, 900], 900);
        let previous_selection = fs::read(selection_path(&store)).unwrap();

        // Cut after publishing the take and before moving the selection.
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
            previous_selection,
            "the selection stays intact"
        );
        assert_eq!(
            list(&f, &store).unwrap().selected_take_id,
            Some(first_take.take_id.clone())
        );

        // Repeating the cut operation: same take, no duplication.
        let ids_after_cut: Vec<String> = list(&f, &store)
            .unwrap()
            .takes
            .iter()
            .map(|t| t.take_id.to_string())
            .collect();
        let second_take = accept(&f, &patch900, "B", &[550, 900], &store).unwrap();
        assert!(ids_after_cut.contains(&second_take.take_id));
        assert_eq!(list(&f, &store).unwrap().takes.len(), 2);
        assert_eq!(
            list(&f, &store).unwrap().selected_take_id,
            Some(second_take.take_id.clone())
        );

        // Repeating the already accepted and selected one: idempotent replay.
        let before_snapshot = snapshot(&store);
        let repeated = accept(&f, &patch900, "B", &[550, 900], &store).unwrap();
        assert!(repeated.idempotent_replay);
        assert_eq!(repeated.take_id, second_take.take_id);
        assert_eq!(snapshot(&store), before_snapshot);
        assert_eq!(list(&f, &store).unwrap().takes.len(), 2);

        // Cut with the temporary file half-written in a new store.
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
        assert!(
            !selection_path(&store2).exists(),
            "without partial selection"
        );
        assert!(list(&f, &store2).unwrap().takes.is_empty());
        let accepted = accept(&f, &patch550, "B", &[550], &store2).unwrap();
        assert_eq!(list(&f, &store2).unwrap().takes.len(), 1);
        assert_eq!(accepted.take_id, first_take.take_id);
        let _ = fs::remove_dir_all(&store);
        let _ = fs::remove_dir_all(&store2);
    }

    /// The writer lock: a live owner blocks with conflict and a dead one
    /// (cut process) is stolen so it does not block forever.
    #[test]
    fn lock_steals_a_dead_pids_and_respects_a_live_one() {
        let store = store_dir("lock");
        let lock_path = store.join("selection.lock");
        fs::write(&lock_path, std::process::id().to_string()).unwrap();
        let err = acquire_lock(&store, Duration::from_millis(60)).unwrap_err();
        assert_eq!(err.code, SELECTION_CONFLICT);

        let dead = 4_194_303u32;
        if !Path::new(&format!("/proc/{dead}")).exists() {
            fs::write(&lock_path, dead.to_string()).unwrap();
            let guard = acquire_lock(&store, Duration::from_millis(60)).unwrap();
            assert_eq!(
                fs::read_to_string(&lock_path).unwrap().trim(),
                std::process::id().to_string()
            );
            drop(guard);
            assert!(!lock_path.exists(), "on drop it removes only its own");
        }
        let _ = fs::remove_dir_all(&store);
    }

    /// SAI-063: authority over a missing store is the original,
    /// unprotected montage, and reading it creates nothing.
    #[test]
    fn authority_on_missing_store_is_the_original_and_creates_nothing() {
        let f = free_film();
        let store = store_dir("authority-missing").join("no-such-store");
        let auth = authority(&f, &store).unwrap();
        assert!(!auth.protected);
        assert_eq!(auth.selected_take_id, None);
        assert_eq!(auth.effective_revision, f.revision());
        assert_eq!(
            serde_json::to_value(&auth.effective).unwrap(),
            serde_json::to_value(&f).unwrap()
        );
        assert!(!store.exists(), "reading authority creates nothing");
    }

    /// An altered take (content not deriving its identifier) is
    /// detected on reopening and listing, without pretending it holds.
    #[test]
    #[cfg_attr(debug_assertions, ignore = "evaluates full montages in release")]
    fn altered_take_is_detected() {
        let f = free_film();
        let store = store_dir("corrupt");
        let patch = patch_for(&f, "B", &[400, 550, 900], 550);
        let accepted = accept(&f, &patch, "B", &[550], &store).unwrap();
        let path = take_path(&store, &accepted.take_id);
        let mut rec: TakeRecord = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        let FilmPatch::SetCameraEnd { end_cm, .. } = &mut rec.patch;
        *end_cm = 900;
        fs::write(&path, serde_json::to_vec_pretty(&rec).unwrap()).unwrap();
        assert_eq!(
            open_take(&f, &accepted.take_id, &store).unwrap_err().code,
            TAKE_CORRUPT
        );
        assert_eq!(list(&f, &store).unwrap_err().code, TAKE_CORRUPT);
        let _ = fs::remove_dir_all(&store);
    }
}
