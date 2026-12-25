//! Database file backup and lock detection.

use std::fs::{self, OpenOptions};
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail};

/// Name of the isar database file inside the DB directory.
pub const DB_FILE: &str = "mangayomiDb.isar";

const LOCK_EX: i32 = 2;
const LOCK_UN: i32 = 8;

unsafe extern "C" {
    fn flock(fd: i32, operation: i32) -> i32;
}

/// Holds an exclusive advisory lock on `<db_dir>/.mgctl.lock`.
///
/// Every write command takes this lock before checking/backing up/opening the
/// DB, so parallel `mgctl` processes serialize instead of racing on the same
/// ms backup name or hitting `MdbxError (17): File exists`.
pub struct DbLock {
    file: fs::File,
}

/// Acquires the per-DB exclusive lock, blocking until it is free.
pub fn lock_db(db_dir: &Path) -> Result<DbLock> {
    fs::create_dir_all(db_dir)
        .with_context(|| format!("cannot create db dir {}", db_dir.display()))?;
    let path = db_dir.join(".mgctl.lock");
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(&path)
        .with_context(|| format!("cannot open lock file {}", path.display()))?;
    // SAFETY: `file` owns a valid descriptor for the duration of the call and
    // `flock` only takes an advisory lock without touching memory.
    let rc = unsafe { flock(file.as_raw_fd(), LOCK_EX) };
    if rc != 0 {
        bail!(
            "cannot lock {}: {}",
            path.display(),
            std::io::Error::last_os_error()
        );
    }
    Ok(DbLock { file })
}

impl Drop for DbLock {
    fn drop(&mut self) {
        // SAFETY: the descriptor is still owned by `self.file`; LOCK_UN releases
        // the advisory lock held by this process.
        let _ = unsafe { flock(self.file.as_raw_fd(), LOCK_UN) };
    }
}

/// Copies the isar database file into `backup_dir` and returns the new path.
pub fn backup_db(db_dir: &Path, backup_dir: &Path) -> Result<PathBuf> {
    let src = db_dir.join(DB_FILE);
    if !src.is_file() {
        bail!("database file not found: {}", src.display());
    }
    fs::create_dir_all(backup_dir)
        .with_context(|| format!("cannot create backup dir {}", backup_dir.display()))?;
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis());
    let dest = backup_dir.join(format!("mangayomiDb-{millis}-{}.isar", std::process::id()));
    fs::copy(&src, &dest)
        .with_context(|| format!("cannot copy {} to {}", src.display(), dest.display()))?;
    Ok(dest)
}

/// Fails when any process (e.g. the running Mangayomi app) holds the DB open.
///
/// libmdbx keeps the database file open while an instance is alive, so an
/// open file descriptor on `mangayomiDb.isar` is the exact lock indicator.
pub fn ensure_db_free(db_dir: &Path) -> Result<()> {
    let db_file =
        fs::canonicalize(db_dir.join(DB_FILE)).unwrap_or_else(|_| normalize(db_dir).join(DB_FILE));
    let mut holders: Vec<(String, String)> = Vec::new();
    let Ok(entries) = fs::read_dir("/proc") else {
        return Ok(());
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(pid) = name
            .to_str()
            .filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
        else {
            continue;
        };
        let comm = fs::read_to_string(entry.path().join("comm")).unwrap_or_default();
        let lower = comm.to_ascii_lowercase();
        if !(lower.contains("mangayomi") || lower.contains("mgctl")) {
            continue;
        }
        let Ok(fds) = fs::read_dir(entry.path().join("fd")) else {
            continue;
        };
        for fd in fds.flatten() {
            if fs::read_link(fd.path()).ok().as_deref() != Some(db_file.as_path()) {
                continue;
            }
            holders.push((pid.to_owned(), comm.trim().to_owned()));
            break;
        }
    }
    if holders.is_empty() {
        Ok(())
    } else {
        let list: Vec<String> = holders
            .iter()
            .map(|(pid, comm)| format!("{pid}({comm})"))
            .collect();
        bail!(
            "database {} is open by {} — close Mangayomi first",
            db_file.display(),
            list.join(", ")
        )
    }
}

fn normalize(path: &Path) -> PathBuf {
    fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

#[cfg(test)]
mod tests {
    use super::{DB_FILE, ensure_db_free};
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir(tag: &str) -> std::path::PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("mgctl-{tag}-{}-{nanos}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn reports_holder_and_clears_after_close() {
        let dir = temp_dir("lock");
        let file_path = dir.join(DB_FILE);
        fs::write(&file_path, b"x").unwrap();
        let held = fs::File::open(&file_path).unwrap();
        let err = ensure_db_free(&dir).unwrap_err();
        assert!(err.to_string().contains("is open by"));
        drop(held);
        ensure_db_free(&dir).unwrap();
        fs::remove_dir_all(&dir).unwrap();
    }
}
