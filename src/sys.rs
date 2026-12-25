//! Raw bindings to the isar-community core shared library (`libisar.so`).
//!
//! All `unsafe` FFI lives here; the rest of the crate calls these function
//! pointers through the safe wrappers in `db.rs`.

use std::ffi::{CStr, c_char, c_void};
use std::path::Path;

use anyhow::{Result, anyhow};
use libloading::Library;

/// Opaque isar instance handle.
pub type Instance = c_void;
/// Opaque isar collection handle.
pub type Collection = c_void;
/// Opaque isar transaction handle.
pub type Txn = c_void;

/// Mirrors `CObject` in the isar C ABI.
#[repr(C)]
#[derive(Debug)]
pub struct CObject {
    pub id: i64,
    pub buffer: *mut u8,
    pub buffer_length: u32,
}

/// Mirrors `CObjectSet` in the isar C ABI.
#[repr(C)]
#[derive(Debug)]
pub struct CObjectSet {
    pub objects: *mut CObject,
    pub length: u32,
}

/// Loaded `libisar.so` symbols; keeps the library mapped for its lifetime.
pub struct Sys {
    _lib: Library,
    pub version: unsafe extern "C" fn() -> *const c_char,
    pub mdbx_version: unsafe extern "C" fn() -> *const c_char,
    pub get_error: unsafe extern "C" fn(i64) -> *const c_char,
    pub free_string: unsafe extern "C" fn(*mut c_char),
    pub instance_create: unsafe extern "C" fn(
        *mut *mut Instance,
        *const c_char,
        *const c_char,
        *const c_char,
        i64,
        bool,
        u32,
        u32,
        f64,
    ) -> i64,
    pub instance_close: unsafe extern "C" fn(*mut Instance) -> bool,
    pub instance_verify: unsafe extern "C" fn(*mut Instance, *mut Txn) -> i64,
    pub instance_get_collection:
        unsafe extern "C" fn(*mut Instance, *mut *mut Collection, u64) -> i64,
    pub get_offsets: unsafe extern "C" fn(*mut Collection, u64, *mut u32) -> u32,
    pub txn_begin: unsafe extern "C" fn(*mut Instance, *mut *mut Txn, bool, bool, bool, i64) -> i64,
    pub txn_finish: unsafe extern "C" fn(*mut Txn, bool) -> i64,
    pub count: unsafe extern "C" fn(*mut Collection, *mut Txn, *mut i64) -> i64,
    pub qb_create: unsafe extern "C" fn(*mut Collection) -> *mut c_void,
    pub qb_add_id_where_clause: unsafe extern "C" fn(*mut c_void, i64, i64) -> i64,
    pub qb_build: unsafe extern "C" fn(*mut c_void) -> *mut c_void,
    pub q_free: unsafe extern "C" fn(*mut c_void),
    pub q_find: unsafe extern "C" fn(*mut c_void, *mut Txn, *mut CObjectSet, u32) -> i64,
    pub q_export_json: unsafe extern "C" fn(
        *mut c_void,
        *mut Collection,
        *mut Txn,
        *const c_char,
        *mut *mut u8,
        *mut u32,
    ) -> i64,
    pub free_json: unsafe extern "C" fn(*mut u8, u32),
    pub free_c_object_set: unsafe extern "C" fn(*mut CObjectSet),
    pub json_import:
        unsafe extern "C" fn(*mut Collection, *mut Txn, *const c_char, *mut u8, u32) -> i64,
    pub delete_all:
        unsafe extern "C" fn(*mut Collection, *mut Txn, *const i64, u32, *mut u32) -> i64,
}

impl Sys {
    /// Loads `libisar.so` from `path` and resolves every symbol the CLI uses.
    pub fn load(path: &Path) -> Result<Self> {
        // SAFETY: loading a shared object runs its initializers; `path` is the
        // user-selected library and the handle is stored in `Sys` to stay mapped.
        let lib = unsafe { Library::new(path) }
            .map_err(|e| anyhow!("cannot load libisar from {}: {e}", path.display()))?;
        Ok(Self {
            version: sym(&lib, "isar_version")?,
            mdbx_version: sym(&lib, "isar_mdbx_version")?,
            get_error: sym(&lib, "isar_get_error")?,
            free_string: sym(&lib, "isar_free_string")?,
            instance_create: sym(&lib, "isar_instance_create")?,
            instance_close: sym(&lib, "isar_instance_close")?,
            instance_verify: sym(&lib, "isar_instance_verify")?,
            instance_get_collection: sym(&lib, "isar_instance_get_collection")?,
            get_offsets: sym(&lib, "isar_get_offsets")?,
            txn_begin: sym(&lib, "isar_txn_begin")?,
            txn_finish: sym(&lib, "isar_txn_finish")?,
            count: sym(&lib, "isar_count")?,
            qb_create: sym(&lib, "isar_qb_create")?,
            qb_add_id_where_clause: sym(&lib, "isar_qb_add_id_where_clause")?,
            qb_build: sym(&lib, "isar_qb_build")?,
            q_free: sym(&lib, "isar_q_free")?,
            q_find: sym(&lib, "isar_q_find")?,
            q_export_json: sym(&lib, "isar_q_export_json")?,
            free_json: sym(&lib, "isar_free_json")?,
            free_c_object_set: sym(&lib, "isar_free_c_object_set")?,
            json_import: sym(&lib, "isar_json_import")?,
            delete_all: sym(&lib, "isar_delete_all")?,
            _lib: lib,
        })
    }

    /// Returns the message belonging to a non-zero isar result code.
    pub fn error_message(&self, rc: i64) -> String {
        // SAFETY: `isar_get_error` takes a result code and returns either null
        // or a NUL-terminated string that the caller frees with isar_free_string.
        let ptr = unsafe { (self.get_error)(rc) };
        if ptr.is_null() {
            return format!("unknown isar error {rc}");
        }
        // SAFETY: a non-null pointer from isar_get_error is a valid C string.
        let msg = unsafe { CStr::from_ptr(ptr) }
            .to_string_lossy()
            .into_owned();
        // SAFETY: the pointer came from isar_get_error and is freed exactly once.
        unsafe { (self.free_string)(ptr.cast_mut()) };
        msg
    }

    /// Converts a non-zero isar result code into an error.
    pub fn check(&self, rc: i64) -> Result<()> {
        if rc == 0 {
            Ok(())
        } else {
            Err(anyhow!("isar error {rc}: {}", self.error_message(rc)))
        }
    }

    /// Version string reported by the loaded core.
    pub fn version_text(&self) -> String {
        // SAFETY: isar_version returns a static NUL-terminated string owned by the core.
        let ptr = unsafe { (self.version)() };
        if ptr.is_null() {
            return "unknown".to_owned();
        }
        // SAFETY: non-null pointer returned by isar_version is a valid C string.
        unsafe { CStr::from_ptr(ptr) }
            .to_string_lossy()
            .into_owned()
    }

    /// libmdbx version string reported by the loaded core.
    pub fn mdbx_version_text(&self) -> String {
        // SAFETY: isar_mdbx_version returns a static NUL-terminated string owned by the core.
        let ptr = unsafe { (self.mdbx_version)() };
        if ptr.is_null() {
            return "unknown".to_owned();
        }
        // SAFETY: non-null pointer returned by isar_mdbx_version is a valid C string.
        unsafe { CStr::from_ptr(ptr) }
            .to_string_lossy()
            .into_owned()
    }
}

fn sym<T: Copy>(lib: &Library, name: &str) -> Result<T> {
    let cname = format!("{name}\0");
    // SAFETY: `lib` stays mapped for `Sys`'s lifetime and every name is looked up
    // with the exact `extern "C" fn` pointer type declared in `Sys`.
    let symbol = unsafe { lib.get::<T>(cname.as_bytes()) }
        .map_err(|e| anyhow!("libisar has no symbol `{name}`: {e}"))?;
    Ok(*symbol)
}
