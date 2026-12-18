//! Publishing new files without partial results (SAI-040, consolidated in
//! SAI-049).
//!
//! Writing directly to the final destination leaves a half-written report
//! if the write fails midway, and occupying the name prevents
//! retrying. This module's pattern writes first to a temporary file
//! in the same directory, syncs it and publishes it with a hard
//! link: the destination appears complete or does not appear, and two
//! concurrent writers do not clobber each other — the second link fails with
//! [`std::io::ErrorKind::AlreadyExists`] and the first one stays intact —.
//! It is the same pattern that `guide`, `sound` and `modules::blind`
//! already applied to their MP4s and documents, extracted for reuse in
//! the reports that used to write with `create_new` to the destination.
//!
//! The error keeps its `kind`: the caller maps
//! `AlreadyExists` to its destination-exists code and the rest to its
//! I/O error, without changing the codes each path already emitted.
//!
//! # Guarantees and limits
//!
//! - The temporary file is synced (`sync_all`) before the link; a sync
//!   failure is fatal, removes the temporary and publishes nothing.
//! - After a successful link the parent directory is synced on a
//!   best-effort basis ([`sync_dir`]): several platforms reject syncing a
//!   directory, so a directory-sync failure is ignored and only the file
//!   sync above is promised everywhere. Power-loss durability of the
//!   directory entry is therefore NOT promised on those platforms, and
//!   power-loss testing itself is NOT_RUN (only the sync calls are tested).
//! - There is deliberately no fallback from a failed hard link to rename
//!   or copy: rename could overwrite a destination that appeared meanwhile
//!   and copy would leave a partial occupying the name. On a filesystem
//!   without hard links publication fails explicitly with the link error
//!   and the temporary is removed. (That filesystem case is NOT_RUN here;
//!   the link-failure cleanup is tested with an un-linkable destination.)
//!
//! # Own-temp recovery
//!
//! A process killed between reserving and publishing leaves a
//! `.saiakera-tmp-<pid>-<i>.part` (or a consumer-prefixed twin such as
//! `.guide.tmp-<pid>-<i>.mp4.part` from [`reserve_temp_path`]) next to the
//! destination. Such leftovers are never results — only a completed hard
//! link publishes — and [`recover_stale_temps`] reclaims the provably
//! stale ones. The rule is conservative: a candidate is removed only when
//! it is a regular file whose name parses under the given prefix and
//! either (a) its pid is this process's pid and it is not registered live
//! in [`reserve_temp_path`]-created state, or (b) on Linux its pid is
//! provably dead (`/proc/<pid>` absent). Live other-process temps, own
//!pid temps still in use by a concurrent caller, symlinks, directories
//! and unparseable names are always preserved; off Linux other-pid temps
//! are preserved because liveness cannot be proven with `std` alone.
//! [`publish_new`] runs recovery for its own prefix in the destination
//! directory before reserving; `guide` does the same for its prefix.
//!
//! # Directories: claim, marker, residual window
//!
//! `std` cannot hard-link a directory, so directory destinations cannot
//! get the file pattern's atomic appearance. The honest `std` pattern —
//! the one `package`, `received` import and `blind` build already apply
//! by hand — is [`DirClaim`]: claim the name with `create_dir`, build
//! inside it, roll back with `remove_dir_all` on any handled error, and
//! [`DirClaim::commit`] a marker file last, so completeness is checkable
//! with [`dir_is_complete`]. The residual window is precise: between the
//! claim and the marker the destination name is occupied by an
//! incomplete directory, and a `kill -9` in that window leaves it there
//! (no rollback runs); a retry is then rejected with `AlreadyExists`
//! until an operator removes the unmarked directory after confirming no
//! live owner remains. Building in a sibling temp directory and renaming
//! instead would make appearance atomic but on Unix rename onto an
//! existing empty directory replaces it, and the check-then-rename race
//! remains, so it is not claimed as a fix here.
//!
//! # Consumer inventory (SAI-049)
//!
//! On this mechanism: `style`, `modules::assembly` (manifest, sound,
//! report), `modules::environment` (copy and JSON), `modules::blind`
//! (rest copy), `received` (index and viewer), `lab` (both HTML writers,
//! migrated in SAI-049) and `guide` (video, manifest and sound temps now
//! reserved and linked through [`reserve_temp_path`] and
//! [`publish_linked_temp`]). Still on their own temp-plus-hard-link
//! helpers with the same semantics (not migrated: outside SAI-049 scope):
//! `sound`, `modules::rehearsal`, `modules::blind` package files,
//! `modules::assembly` final video, and the take files in `takes`.
//! Rename-overwrite state files (`authorization` ledger, `processing`
//! state, planner measure cache, `takes` selection) replace their own
//! state by design and are not new-file publication. Directory
//! destinations (`package`, `received` import, `blind` build) claim and
//! roll back as described above; [`DirClaim`] consolidates that pattern
//! for them to adopt without changing their behaviour in this task.
use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

/// Prefix of this module's own temporaries (see [`recover_stale_temps`]).
const TEMP_PREFIX: &str = ".saiakera-tmp-";

/// File names of temporaries currently live in this process (any
/// directory): recovery must never reclaim one of these, because a
/// concurrent caller in the same process may still be writing it.
fn live_temps() -> &'static Mutex<HashSet<String>> {
    static LIVE: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
    LIVE.get_or_init(|| Mutex::new(HashSet::new()))
}

fn register_live(path: &Path) {
    if let Some(name) = path.file_name() {
        let _ = live_temps()
            .lock()
            .map(|mut set| set.insert(name.to_string_lossy().into_owned()));
    }
}

fn unregister_live(path: &Path) {
    if let Some(name) = path.file_name() {
        let _ = live_temps()
            .lock()
            .map(|mut set| set.remove(&name.to_string_lossy().into_owned()));
    }
}

/// Sync a directory so a new entry in it is asked to reach stable storage.
/// Errors are returned to callers that can test the platform support;
/// publication itself only uses it best-effort (see the module docs).
pub fn sync_dir(dir: &Path) -> io::Result<()> {
    File::open(dir)?.sync_all()
}

fn sync_dir_best_effort(dir: &Path) {
    let _ = sync_dir(dir);
}

/// The destination's parent directory, or `.` for a bare file name.
fn parent_dir(destination: &Path) -> &Path {
    destination
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
}

/// Reserve a temporary path in `dir` named `{prefix}{i}{suffix}` with
/// `create_new` (stepping on nothing existing), register it live for
/// recovery, and return its path. The caller owns the (empty) file:
/// external writers such as the FFmpeg child in `guide` fill it by path
/// and then publish it with [`publish_linked_temp`]. Errors keep their
/// `kind`; exhausting the name space yields [`io::ErrorKind::Other`].
pub fn reserve_temp_path(dir: &Path, prefix: &str, suffix: &str) -> io::Result<PathBuf> {
    let dir = if dir.as_os_str().is_empty() {
        Path::new(".")
    } else {
        dir
    };
    for i in 0..1000u32 {
        let candidate = dir.join(format!("{prefix}{i}{suffix}"));
        match File::create_new(&candidate) {
            Ok(_) => {
                register_live(&candidate);
                return Ok(candidate);
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::other(format!(
        "No free temporary name remains in {}",
        dir.display()
    )))
}

/// Publish an already-filled temporary file at `destination` without
/// overwriting: re-syncs the temporary, publishes it with a hard link
/// (same directory, same volume), best-effort syncs the parent directory
/// and removes the temporary name. This function owns the temporary in
/// every outcome: on success the name is gone (the content lives at the
/// destination) and on any failure the temporary is removed and the
/// destination is left exactly as it was. A failed link is returned with
/// its `kind` intact and is never retried via rename or copy (see the
/// module docs). For temporaries written by this process through a
/// `File`, prefer [`publish_new`], which syncs before closing.
pub fn publish_linked_temp(temp: &Path, destination: &Path) -> io::Result<()> {
    let synced = File::open(temp).and_then(|file| file.sync_all());
    if let Err(e) = synced {
        let _ = fs::remove_file(temp);
        unregister_live(temp);
        return Err(e);
    }
    match fs::hard_link(temp, destination) {
        Ok(()) => {
            sync_dir_best_effort(parent_dir(destination));
            let _ = fs::remove_file(temp);
            unregister_live(temp);
            Ok(())
        }
        Err(e) => {
            let _ = fs::remove_file(temp);
            unregister_live(temp);
            Err(e)
        }
    }
}

/// Write a new file to `destination` without leaving partial results: the
/// content goes to a temporary file in the same directory (written by
/// `writer`), is synced and published with a hard link. If
/// the write or the sync fails, the temporary file is removed and
/// the destination never comes to exist through this call. If the destination
/// already exists — beforehand or appearing meanwhile — the link fails with
/// `AlreadyExists` and the previous content is not touched.
pub fn publish_new(
    destination: &Path,
    writer: impl FnOnce(&mut File) -> io::Result<()>,
) -> io::Result<()> {
    let dir = parent_dir(destination);
    // Reclaim provably stale own-prefix leftovers from killed processes
    // before reserving; failures here never block publication.
    let _ = recover_stale_temps(dir, TEMP_PREFIX);
    let prefix = format!("{TEMP_PREFIX}{}-", std::process::id());
    let temp_path = reserve_temp_path(dir, &prefix, ".part").map_err(|e| {
        io::Error::new(
            e.kind(),
            format!(
                "Cannot create the temporary file next to {}: {e}",
                destination.display()
            ),
        )
    })?;
    let mut file = File::options()
        .write(true)
        .open(&temp_path)
        .map_err(|e| io::Error::new(e.kind(), e.to_string()))?;
    let written = writer(&mut file).and_then(|()| file.sync_all());
    drop(file);
    if let Err(e) = written {
        let _ = fs::remove_file(&temp_path);
        unregister_live(&temp_path);
        return Err(e);
    }
    publish_linked_temp(&temp_path, destination)
}

/// Publish `content`, already complete in memory, to a new destination
/// (see [`publish_new`]).
pub fn publish_bytes(destination: &Path, content: &[u8]) -> io::Result<()> {
    publish_new(destination, |file| file.write_all(content))
}

/// Copy the `source` file, complete on disk, to a new destination
/// without leaving a partial copy occupying the final name.
pub fn publish_copy(source: &Path, destination: &Path) -> io::Result<()> {
    let mut input = File::open(source)?;
    publish_new(destination, |output| {
        io::copy(&mut input, output)?;
        Ok(())
    })
}

/// Pid embedded in a `{prefix}<pid>-<rest>` temporary name, when it parses.
fn temp_pid(name: &str, prefix: &str) -> Option<u32> {
    let rest = name.strip_prefix(prefix)?;
    let (pid, tail) = rest.split_once('-')?;
    if tail.is_empty() || !pid.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    pid.parse().ok()
}

/// Whether `pid` is provably dead to `std` eyes: on Linux a dead pid has
/// no `/proc/<pid>` (a zombie still has one and is preserved, which is
/// the safe direction). Everywhere else liveness cannot be proven here,
/// so nothing is ever claimed dead.
#[cfg(all(unix, target_os = "linux"))]
fn pid_is_dead(pid: u32) -> bool {
    pid != 0 && !Path::new(&format!("/proc/{pid}")).exists()
}

/// Non-Linux fallback: see [`pid_is_dead`] on Linux.
#[cfg(not(all(unix, target_os = "linux")))]
fn pid_is_dead(_pid: u32) -> bool {
    false
}

/// Remove provably stale temporaries named `{prefix}<pid>-<rest>` from
/// `dir` and return how many were removed. Conservative by construction
/// (see the module docs): own-pid names still registered live in this
/// process, live other pids, symlinks, directories and unparseable names
/// are preserved; only regular files are ever unlinked. Races with a
/// concurrent cleanup are ignored per entry; a failure to list `dir`
/// is returned as an error.
pub fn recover_stale_temps(dir: &Path, prefix: &str) -> io::Result<usize> {
    let own = std::process::id();
    let mut removed = 0usize;
    for entry in fs::read_dir(dir)? {
        let Ok(entry) = entry else { continue };
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        let Some(pid) = temp_pid(name, prefix) else {
            continue;
        };
        let stale = if pid == own {
            !live_temps()
                .lock()
                .map(|set| set.contains(name))
                .unwrap_or(true)
        } else {
            pid_is_dead(pid)
        };
        if !stale {
            continue;
        }
        let is_file = entry.file_type().map(|t| t.is_file()).unwrap_or(false);
        if is_file && fs::remove_file(entry.path()).is_ok() {
            removed += 1;
        }
    }
    Ok(removed)
}

/// Marker file name written by [`DirClaim::commit`] by default in tests
/// and documentation examples; callers choose their own marker.
pub const DIR_COMPLETE_MARKER: &str = ".saiakera-complete";

/// Write `marker` inside `dir` (a new file, synced, then the directory
/// synced best-effort) to attest that the directory's build completed.
pub fn mark_dir_complete(dir: &Path, marker: &str) -> io::Result<()> {
    let mut file = File::create_new(dir.join(marker))?;
    file.write_all(b"saiakera-dir-complete\n")?;
    file.sync_all()?;
    drop(file);
    sync_dir_best_effort(dir);
    Ok(())
}

/// Whether `marker` exists in `dir` as a regular file: the completeness
/// check paired with [`DirClaim`]. Absence means either still building
/// or abandoned by a killed owner — never a completed directory.
pub fn dir_is_complete(dir: &Path, marker: &str) -> bool {
    dir.join(marker).is_file()
}

/// A claimed directory destination: the name is taken with `create_dir`
/// (failing with `AlreadyExists` when occupied, touching nothing),
/// the caller builds inside it, and dropping without [`commit`] rolls
/// the whole directory back. `commit` writes the marker last and
/// disarms the rollback. The residual kill-9 window is documented in
/// the module docs: a killed owner leaves the claimed, unmarked
/// directory occupying the name.
pub struct DirClaim {
    path: PathBuf,
    committed: bool,
}

impl DirClaim {
    /// Claim `destination` as a new directory (see the type docs).
    pub fn claim(destination: &Path) -> io::Result<Self> {
        fs::create_dir(destination)?;
        Ok(Self {
            path: destination.to_path_buf(),
            committed: false,
        })
    }

    /// The claimed directory path.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Mark the build complete and keep the directory. On failure the
    /// claim is still uncommitted, so dropping rolls back.
    pub fn commit(mut self, marker: &str) -> io::Result<()> {
        mark_dir_complete(&self.path, marker)?;
        self.committed = true;
        Ok(())
    }
}

impl Drop for DirClaim {
    fn drop(&mut self) {
        if !self.committed {
            let _ = fs::remove_dir_all(&self.path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    static SEQ: AtomicU32 = AtomicU32::new(0);

    fn tmpdir(name: &str) -> PathBuf {
        let n = SEQ.fetch_add(1, Ordering::SeqCst);
        let dir =
            std::env::temp_dir().join(format!("sai049-publish-{name}-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn entries(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(dir)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    /// Success: the full content is published and no orphaned
    /// temporary file remains next to the destination.
    #[test]
    fn success_publishes_full_content_without_temp() {
        let dir = tmpdir("success");
        let dest = dir.join("report.json");
        publish_bytes(&dest, b"{\"ok\":true}\n").unwrap();
        assert_eq!(fs::read(&dest).unwrap(), b"{\"ok\":true}\n");
        assert_eq!(entries(&dir), ["report.json"]);
        let _ = fs::remove_dir_all(&dir);
    }

    /// Existing destination: rejected with `AlreadyExists` and the
    /// previous content stays intact, with no orphaned temporary file.
    #[test]
    fn existing_destination_stays_intact() {
        let dir = tmpdir("existing");
        let dest = dir.join("report.json");
        fs::write(&dest, b"previous content\n").unwrap();
        let err = publish_bytes(&dest, b"new content\n").unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read(&dest).unwrap(), b"previous content\n");
        assert_eq!(entries(&dir), ["report.json"]);
        let _ = fs::remove_dir_all(&dir);
    }

    /// Simulated failure midway through writing: neither the final
    /// destination appears nor an orphaned temporary file stays visible as final.
    #[test]
    fn mid_write_failure_leaves_no_final_or_temp() {
        let dir = tmpdir("failure");
        let dest = dir.join("report.html");
        let err = publish_new(&dest, |file| {
            file.write_all(b"half of the report")?;
            Err(io::Error::other("simulated write failure"))
        })
        .unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::Other);
        assert!(!dest.exists());
        assert!(
            entries(&dir).is_empty(),
            "no temp files: {:?}",
            entries(&dir)
        );
        let _ = fs::remove_dir_all(&dir);
    }

    /// Concurrency: two writers on the same destination; one
    /// publishes complete and the other fails, without clobbering or mixing.
    #[test]
    fn concurrent_writers_do_not_clobber_each_other() {
        let dir = tmpdir("concurrency");
        let dest = dir.join("report.txt");
        let a = dest.clone();
        let thread_a = std::thread::spawn(move || publish_bytes(&a, b"full content A\n"));
        let b = dest.clone();
        let thread_b = std::thread::spawn(move || publish_bytes(&b, b"full content B\n"));
        let ra = thread_a.join().unwrap();
        let rb = thread_b.join().unwrap();
        assert_eq!([ra.is_ok(), rb.is_ok()].iter().filter(|ok| **ok).count(), 1);
        let loser = if ra.is_ok() { &rb } else { &ra };
        assert_eq!(
            loser.as_ref().unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        let published = fs::read(&dest).unwrap();
        assert!(
            published == b"full content A\n" || published == b"full content B\n",
            "full content from a single writer: {:?}",
            String::from_utf8_lossy(&published)
        );
        assert_eq!(entries(&dir), ["report.txt"]);
        let _ = fs::remove_dir_all(&dir);
    }

    /// The copy publishes the full source content.
    #[test]
    fn copy_publishes_full_source() {
        let dir = tmpdir("copy");
        let source = dir.join("source.bin");
        fs::write(&source, b"source bytes").unwrap();
        let dest = dir.join("copy.bin");
        publish_copy(&source, &dest).unwrap();
        assert_eq!(fs::read(&dest).unwrap(), b"source bytes");
        assert_eq!(fs::read(&source).unwrap(), b"source bytes");
        let _ = fs::remove_dir_all(&dir);
    }

    /// Link failure (destination is an existing directory, so the hard
    /// link cannot succeed): nothing is published, the destination
    /// stays intact and the temporary is removed — the explicit-failure
    /// path a filesystem without hard links would take.
    #[test]
    fn link_failure_removes_temp_and_publishes_nothing() {
        let dir = tmpdir("link-failure");
        let dest = dir.join("report.json");
        fs::create_dir(&dest).unwrap();
        fs::write(dest.join("sentinel.txt"), b"keep me").unwrap();
        let err = publish_bytes(&dest, b"new content\n").unwrap_err();
        let _ = err;
        assert!(dest.is_dir());
        assert_eq!(fs::read(dest.join("sentinel.txt")).unwrap(), b"keep me");
        assert_eq!(entries(&dir), ["report.json"]);
        let _ = fs::remove_dir_all(&dir);
    }

    /// `publish_linked_temp` (external-writer path, as in `guide`):
    /// fills by path, links without overwriting, temp always consumed.
    #[test]
    fn linked_temp_publishes_and_never_overwrites() {
        let dir = tmpdir("linked");
        let dest = dir.join("guide.mp4");
        let prefix = format!(".guide.tmp-{}-", std::process::id());
        let temp = reserve_temp_path(&dir, &prefix, ".mp4.part").unwrap();
        fs::write(&temp, b"encoded bytes").unwrap();
        publish_linked_temp(&temp, &dest).unwrap();
        assert_eq!(fs::read(&dest).unwrap(), b"encoded bytes");
        assert_eq!(entries(&dir), ["guide.mp4"]);
        let temp2 = reserve_temp_path(&dir, &prefix, ".mp4.part").unwrap();
        fs::write(&temp2, b"other bytes").unwrap();
        let err = publish_linked_temp(&temp2, &dest).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read(&dest).unwrap(), b"encoded bytes");
        assert_eq!(entries(&dir), ["guide.mp4"]);
        let _ = fs::remove_dir_all(&dir);
    }

    /// Recovery: an own-pid orphan (never registered live, as a killed
    /// or panicked writer leaves) is removed, while a temp reserved
    /// live in this process, a foreign-prefixed name, an unparseable
    /// name and a directory with a temp-like name all survive.
    #[test]
    fn recovery_removes_own_orphans_and_preserves_live() {
        let dir = tmpdir("recovery-own");
        let own = std::process::id();
        let prefix = format!("{TEMP_PREFIX}{own}-");
        let live = reserve_temp_path(&dir, &prefix, ".part").unwrap();
        let orphan = dir.join(format!("{TEMP_PREFIX}{own}-7.part"));
        fs::write(&orphan, b"half").unwrap();
        let foreign = dir.join(".saiakera-tmp-notapid-1.part");
        fs::write(&foreign, b"not ours").unwrap();
        let unrelated = dir.join("report.txt");
        fs::write(&unrelated, b"result").unwrap();
        let temp_named_dir = dir.join(format!("{TEMP_PREFIX}{own}-9.part"));
        fs::create_dir(&temp_named_dir).unwrap();
        assert_eq!(recover_stale_temps(&dir, TEMP_PREFIX).unwrap(), 1);
        assert!(live.exists(), "live temp preserved");
        assert!(!orphan.exists(), "own orphan removed");
        assert!(foreign.exists() && unrelated.exists() && temp_named_dir.exists());
        let _ = fs::remove_dir_all(&dir);
    }

    /// Recovery (Linux): a temp whose pid is provably dead is removed;
    /// one owned by a live process is preserved.
    #[cfg(all(unix, target_os = "linux"))]
    #[test]
    fn recovery_reclaims_dead_pid_temps_and_spares_live_ones() {
        let dir = tmpdir("recovery-pids");
        let mut dead = std::process::Command::new("true")
            .spawn()
            .expect("true runs");
        let dead_pid = dead.id();
        dead.wait().unwrap();
        let dead_temp = dir.join(format!("{TEMP_PREFIX}{dead_pid}-0.part"));
        fs::write(&dead_temp, b"half").unwrap();
        let mut live = std::process::Command::new("sleep")
            .arg("30")
            .spawn()
            .expect("sleep runs");
        let live_pid = live.id();
        let live_temp = dir.join(format!("{TEMP_PREFIX}{live_pid}-0.part"));
        fs::write(&live_temp, b"writing").unwrap();
        assert_eq!(recover_stale_temps(&dir, TEMP_PREFIX).unwrap(), 1);
        assert!(!dead_temp.exists(), "dead-pid temp removed");
        assert!(live_temp.exists(), "live-pid temp preserved");
        live.kill().unwrap();
        let _ = live.wait();
        let _ = fs::remove_dir_all(&dir);
    }

    /// Directory sync is accepted on Unix (the platform support the
    /// best-effort publication sync relies on).
    #[cfg(unix)]
    #[test]
    fn sync_dir_accepts_a_directory() {
        let dir = tmpdir("sync-dir");
        sync_dir(&dir).unwrap();
        let _ = fs::remove_dir_all(&dir);
    }

    /// Directory claim: commit marks completeness and keeps the build.
    #[test]
    fn dir_claim_commit_keeps_marked_directory() {
        let dir = tmpdir("claim-commit");
        let dest = dir.join("package");
        let claim = DirClaim::claim(&dest).unwrap();
        fs::write(claim.path().join("video.mp4"), b"bytes").unwrap();
        assert!(!dir_is_complete(&dest, DIR_COMPLETE_MARKER));
        claim.commit(DIR_COMPLETE_MARKER).unwrap();
        assert!(dir_is_complete(&dest, DIR_COMPLETE_MARKER));
        assert_eq!(fs::read(dest.join("video.mp4")).unwrap(), b"bytes");
        let _ = fs::remove_dir_all(&dir);
    }

    /// Directory claim: dropping without commit rolls the directory
    /// back completely (the handled-error path of existing consumers).
    #[test]
    fn dir_claim_drop_without_commit_rolls_back() {
        let dir = tmpdir("claim-rollback");
        let dest = dir.join("package");
        {
            let claim = DirClaim::claim(&dest).unwrap();
            fs::write(claim.path().join("partial.txt"), b"half").unwrap();
        }
        assert!(!dest.exists());
        let _ = fs::remove_dir_all(&dir);
    }

    /// Directory claim residual window: an owner killed before commit
    /// (modelled with `forget`, so no drop/rollback can run) leaves the
    /// claimed directory in place, unmarked, and a retry claim is
    /// rejected with `AlreadyExists` until the operator removes it.
    #[test]
    fn dir_claim_killed_owner_leaves_unmarked_directory() {
        let dir = tmpdir("claim-killed");
        let dest = dir.join("package");
        let claim = DirClaim::claim(&dest).unwrap();
        fs::write(claim.path().join("partial.txt"), b"half").unwrap();
        std::mem::forget(claim);
        assert!(dest.exists());
        assert!(!dir_is_complete(&dest, DIR_COMPLETE_MARKER));
        let err = DirClaim::claim(&dest).err().unwrap();
        assert_eq!(err.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read(dest.join("partial.txt")).unwrap(), b"half");
        let _ = fs::remove_dir_all(&dir);
    }

    /// Directory claim on an occupied destination: rejected and untouched.
    #[test]
    fn dir_claim_occupied_destination_stays_intact() {
        let dir = tmpdir("claim-occupied");
        let dest = dir.join("package");
        fs::create_dir(&dest).unwrap();
        fs::write(dest.join("previous.txt"), b"no tocar").unwrap();
        let err = DirClaim::claim(&dest).err().unwrap();
        assert_eq!(err.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read(dest.join("previous.txt")).unwrap(), b"no tocar");
        let _ = fs::remove_dir_all(&dir);
    }
}
