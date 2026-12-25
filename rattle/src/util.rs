//! Small helpers shared by the Rattle port modules.

use crate::ffi::*;

/// Copies a Rust string into a NUL-terminated byte buffer for C.
pub fn cstr_bytes(text: &str) -> Vec<u8> {
    let mut out = text.as_bytes().to_vec();
    out.push(0);
    out
}

/// Reads a NUL-terminated C string into an owned String.
pub fn read_c_str(ptr: *const u8) -> String {
    if ptr.is_null() {
        return String::new();
    }
    let mut len: usize = 0;
    loop {
        let b = unsafe { *ptr.add(len) };
        if b == 0 {
            break;
        }
        len += 1;
    }
    let mut bytes = Vec::new();
    let mut i: usize = 0;
    while i < len {
        bytes.push(unsafe { *ptr.add(i) });
        i += 1;
    }
    String::from_utf8_lossy(&bytes).to_string()
}

/// Message for an isar result code (frees the core-owned string).
pub fn error_text(rc: i64) -> String {
    let ptr = unsafe { isar_get_error(rc) };
    if ptr.is_null() {
        return format!("unknown isar error {}", rc);
    }
    let msg = read_c_str(ptr);
    unsafe { isar_free_string(ptr); }
    msg
}

/// Converts a non-zero isar result code into an error string.
pub fn check(rc: i64) -> Result<(), String> {
    if rc == 0 {
        Ok(())
    } else {
        Err(format!("isar error {}: {}", rc, error_text(rc)))
    }
}

pub fn version_text() -> String {
    let ptr = unsafe { isar_version() };
    read_c_str(ptr)
}

pub fn mdbx_version_text() -> String {
    let ptr = unsafe { isar_mdbx_version() };
    read_c_str(ptr)
}

pub fn ascii_lower(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut i: usize = 0;
    while i < bytes.len() {
        let mut c = bytes[i];
        if c >= b'A' && c <= b'Z' {
            c = c + 32;
        }
        out.push(c);
        i += 1;
    }
    String::from_utf8_lossy(&out).to_string()
}

pub fn join_strings(items: &Vec<String>, sep: &str) -> String {
    let mut out = String::new();
    let mut i: usize = 0;
    while i < items.len() {
        if i > 0 {
            out.push_str(sep);
        }
        out.push_str(items[i].as_str());
        i += 1;
    }
    out
}
