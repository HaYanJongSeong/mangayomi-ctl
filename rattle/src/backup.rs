//! Database file backup and running-app detection.

use crate::ffi::{creat, flock, time};
use crate::util::{ascii_lower, cstr_bytes};
use std::fs;

pub const DB_FILE: &str = "mangayomiDb.isar";

const LOCK_EX: i32 = 2;

/// Acquires the per-DB exclusive lock file and returns its descriptor.
///
/// The descriptor stays open for the life of the process, so the advisory lock
/// serializes parallel write commands until exit.
pub fn lock_db(db_dir: &str) -> Result<i32, String> {
    match fs::create_dir_all(db_dir) {
        Ok(()) => {}
        Err(e) => return Err(format!("cannot create db dir {}: {}", db_dir, e)),
    }
    let mut path = String::from(db_dir);
    path.push_str("/.mgctl.lock");
    let cpath = cstr_bytes(path.as_str());
    let fd = unsafe { creat(cpath.as_ptr(), 0o600) };
    if fd < 0 {
        return Err(format!("cannot open lock file {}", path));
    }
    let rc = unsafe { flock(fd, LOCK_EX) };
    if rc != 0 {
        return Err(format!("cannot lock {}", path));
    }
    Ok(fd)
}

/// Copies the isar database file into `backup_dir` and returns the new path.
pub fn backup_db(db_dir: &str, backup_dir: &str) -> Result<String, String> {
    let src = format!("{}/{}", db_dir, DB_FILE);
    match fs::create_dir_all(backup_dir) {
        Ok(()) => {}
        Err(e) => return Err(format!("cannot create backup dir {}: {}", backup_dir, e)),
    }
    let secs = unsafe { time(core::ptr::null_mut()) };
    let pid = std::process::id();
    let dest = format!("{}/mangayomiDb-{}-{}.isar", backup_dir, secs, pid);
    let bytes = match fs::read(src.as_str()) {
        Ok(b) => b,
        Err(e) => return Err(format!("cannot read {}: {}", src, e)),
    };
    match fs::write(dest.as_str(), &bytes) {
        Ok(()) => Ok(dest),
        Err(e) => Err(format!("cannot write {}: {}", dest, e)),
    }
}

/// Fails when any process (e.g. the running Mangayomi app) holds the DB open.
pub fn ensure_db_free(db_dir: &str) -> Result<(), String> {
    let db_path = format!("{}/{}", db_dir, DB_FILE);
    let target = match fs::canonicalize(db_path.as_str()) {
        Ok(p) => p.as_path().to_string_lossy().to_string(),
        Err(_) => db_path,
    };
    let mut holders: Vec<String> = Vec::new();
    let entries = match fs::read_dir("/proc") {
        Ok(entries) => entries,
        Err(_) => return Ok(()),
    };
    for entry in entries {
        let entry = match entry {
            Ok(e) => e,
            Err(_) => continue,
        };
        let name = match entry.file_name().into_string() {
            Ok(n) => n,
            Err(_) => continue,
        };
        if !is_pid(name.as_str()) {
            continue;
        }
        let comm_early = match fs::read_to_string(format!("/proc/{}/comm", name).as_str()) {
            Ok(c) => c,
            Err(_) => continue,
        };
        let comm_lower = ascii_lower(comm_early.as_str().trim());
        if !(comm_lower.contains("mangayomi") || comm_lower.contains("mgctl")) {
            continue;
        }
        let fd_dir = format!("/proc/{}/fd", name);
        let fds = match fs::read_dir(fd_dir.as_str()) {
            Ok(fds) => fds,
            Err(_) => continue,
        };
        let mut holds = false;
        for fd in fds {
            let fd = match fd {
                Ok(e) => e,
                Err(_) => continue,
            };
            let fd_name = match fd.file_name().into_string() {
                Ok(n) => n,
                Err(_) => continue,
            };
            let fd_path = format!("{}/{}", fd_dir, fd_name);
            let link = match fs::read_link(fd_path.as_str()) {
                Ok(p) => p.as_path().to_string_lossy().to_string(),
                Err(_) => continue,
            };
            if link.as_str() == target.as_str() {
                holds = true;
                break;
            }
        }
        if !holds {
            continue;
        }
        let comm = match fs::read_to_string(format!("/proc/{}/comm", name).as_str()) {
            Ok(c) => c,
            Err(_) => String::new(),
        };
        let comm_trimmed = comm.as_str().trim();
        let mut label = name;
        label.push('(');
        label.push_str(comm_trimmed);
        label.push(')');
        holders.push(label);
    }
    if holders.is_empty() {
        Ok(())
    } else {
        let mut list = String::new();
        let mut i: usize = 0;
        while i < holders.len() {
            if i > 0 {
                list.push_str(", ");
            }
            list.push_str(holders[i].as_str());
            i += 1;
        }
        Err(format!(
            "database {} is open by {} — close Mangayomi first",
            target, list
        ))
    }
}

fn is_pid(name: &str) -> bool {
    let bytes = name.as_bytes();
    if bytes.len() == 0 {
        return false;
    }
    let mut i: usize = 0;
    while i < bytes.len() {
        if bytes[i] < b'0' || bytes[i] > b'9' {
            return false;
        }
        i += 1;
    }
    true
}
