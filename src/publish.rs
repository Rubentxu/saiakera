//! Publishing new files without partial results (SAI-040).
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
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

/// Reserve a temporary file next to the destination with `create_new`, without
/// clobbering anything existing, and return its path and the open file.
fn reserve_temp(dir: &Path, destination: &Path) -> io::Result<(PathBuf, File)> {
    for i in 0..1000u32 {
        let candidate = dir.join(format!(".saiakera-tmp-{}-{i}.part", std::process::id()));
        match File::create_new(&candidate) {
            Ok(file) => return Ok((candidate, file)),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => {
                return Err(io::Error::new(
                    e.kind(),
                    format!(
                        "Cannot create the temporary file next to {}: {e}",
                        destination.display()
                    ),
                ));
            }
        }
    }
    Err(io::Error::other(format!(
        "No free temporary name remains next to {}",
        destination.display()
    )))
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
    let dir = destination
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let (temp_path, mut file) = reserve_temp(dir, destination)?;
    let written = writer(&mut file).and_then(|()| file.sync_all());
    drop(file);
    if let Err(e) = written {
        let _ = fs::remove_file(&temp_path);
        return Err(e);
    }
    match fs::hard_link(&temp_path, destination) {
        Ok(()) => {
            let _ = fs::remove_file(&temp_path);
            Ok(())
        }
        Err(e) => {
            let _ = fs::remove_file(&temp_path);
            Err(e)
        }
    }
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    static SEQ: AtomicU32 = AtomicU32::new(0);

    fn tmpdir(name: &str) -> PathBuf {
        let n = SEQ.fetch_add(1, Ordering::SeqCst);
        let dir =
            std::env::temp_dir().join(format!("sai040-publish-{name}-{}-{n}", std::process::id()));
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
}
