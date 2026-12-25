//! Database handle: opens the isar instance, runs transactions, queries.

use crate::ffi::*;
use crate::schema_data::*;
use crate::util::{check, cstr_bytes};

pub struct Table {
    pub ptr: *mut u8,
    pub offsets: Vec<u32>,
}

pub struct Db {
    pub instance: *mut u8,
    pub sources: Table,
    pub settings: Table,
}

pub struct Txn {
    pub ptr: *mut u8,
    pub done: bool,
}

impl Drop for Txn {
    fn drop(&mut self) {
        if !self.done {
            unsafe { isar_txn_finish(self.ptr, false); }
        }
    }
}

impl Db {
    pub fn open(dir: &str) -> Result<Db, String> {
        let name = cstr_bytes("mangayomiDb");
        let path = cstr_bytes(dir);
        let schema = cstr_bytes(SCHEMA_JSON);
        let mut instance: *mut u8 = core::ptr::null_mut();
        let rc = unsafe {
            isar_instance_create(
                &mut instance,
                name.as_ptr(),
                path.as_ptr(),
                schema.as_ptr(),
                4096,
                false,
                0,
                0,
                0.0,
            )
        };
        check(rc)?;
        let sources = load_table(instance, SOURCES_ID, SOURCE_PROPS)?;
        let settings = load_table(instance, SETTINGS_ID, SETTINGS_PROPS)?;
        Ok(Db {
            instance,
            sources,
            settings,
        })
    }

    pub fn begin(&self, write: bool) -> Result<Txn, String> {
        let mut ptr: *mut u8 = core::ptr::null_mut();
        let rc = unsafe { isar_txn_begin(self.instance, &mut ptr, true, write, true, 0) };
        check(rc)?;
        Ok(Txn { ptr, done: false })
    }

    pub fn commit(&self, txn: &mut Txn) -> Result<(), String> {
        let rc = unsafe { isar_txn_finish(txn.ptr, true) };
        txn.done = true;
        check(rc)
    }

    pub fn count_sources(&self, txn: &Txn) -> Result<i64, String> {
        let mut n: i64 = 0;
        let rc = unsafe { isar_count(self.sources.ptr, txn.ptr, &mut n) };
        check(rc)?;
        Ok(n)
    }

    pub fn find_all_sources(&self, txn: &Txn) -> Result<Vec<(i64, Vec<u8>)>, String> {
        let builder = unsafe { isar_qb_create(self.sources.ptr) };
        if builder.is_null() {
            return Err(String::from("isar_qb_create returned null"));
        }
        let rc = unsafe { isar_qb_add_id_where_clause(builder, i64::MIN, i64::MAX) };
        check(rc)?;
        let query = unsafe { isar_qb_build(builder) };
        if query.is_null() {
            return Err(String::from("isar_qb_build returned null"));
        }
        let mut set = CObjectSet {
            objects: core::ptr::null_mut(),
            length: 0,
        };
        let rc = unsafe { isar_q_find(query, txn.ptr, &mut set, 4294967295) };
        let outcome = match check(rc) {
            Ok(()) => Ok(copy_objects(&set)),
            Err(err) => Err(err),
        };
        unsafe { isar_q_free(query); }
        unsafe { isar_free_c_object_set(&mut set); }
        outcome
    }

    pub fn export_settings_json(&self, txn: &Txn) -> Result<Vec<u8>, String> {
        let builder = unsafe { isar_qb_create(self.settings.ptr) };
        if builder.is_null() {
            return Err(String::from("isar_qb_create returned null"));
        }
        let rc = unsafe { isar_qb_add_id_where_clause(builder, i64::MIN, i64::MAX) };
        check(rc)?;
        let query = unsafe { isar_qb_build(builder) };
        if query.is_null() {
            return Err(String::from("isar_qb_build returned null"));
        }
        let id_name = cstr_bytes("id");
        let mut out: *mut u8 = core::ptr::null_mut();
        let mut len: u32 = 0;
        let rc = unsafe {
            isar_q_export_json(
                query,
                self.settings.ptr,
                txn.ptr,
                id_name.as_ptr(),
                &mut out,
                &mut len,
            )
        };
        let outcome = match check(rc) {
            Ok(()) => Ok(copy_bytes(out, len)),
            Err(err) => Err(err),
        };
        if !out.is_null() {
            unsafe { isar_free_json(out, len); }
        }
        unsafe { isar_q_free(query); }
        outcome
    }

    pub fn import_sources_json(&self, txn: &Txn, json: &mut Vec<u8>) -> Result<(), String> {
        let id_name = cstr_bytes("id");
        let len = json.len() as u32;
        let rc = unsafe {
            isar_json_import(self.sources.ptr, txn.ptr, id_name.as_ptr(), json.as_mut_ptr(), len)
        };
        check(rc)
    }

    pub fn import_settings_json(&self, txn: &Txn, json: &mut Vec<u8>) -> Result<(), String> {
        let id_name = cstr_bytes("id");
        let len = json.len() as u32;
        let rc = unsafe {
            isar_json_import(self.settings.ptr, txn.ptr, id_name.as_ptr(), json.as_mut_ptr(), len)
        };
        check(rc)
    }

    pub fn verify(&self, txn: &Txn) -> Result<(), String> {
        let rc = unsafe { isar_instance_verify(self.instance, txn.ptr) };
        check(rc)
    }

    pub fn delete_sources(&self, txn: &Txn, ids: &Vec<i64>) -> Result<u32, String> {
        if ids.len() == 0 {
            return Ok(0);
        }
        let mut count: u32 = 0;
        let len = ids.len() as u32;
        let rc = unsafe { isar_delete_all(self.sources.ptr, txn.ptr, ids.as_ptr(), len, &mut count) };
        check(rc)?;
        Ok(count)
    }
}

impl Drop for Db {
    fn drop(&mut self) {
        let ok = unsafe { isar_instance_close(self.instance) };
        if !ok {
            println!("warning: isar_instance_close reported a failure");
        }
    }
}

fn load_table(instance: *mut u8, id: u64, props: usize) -> Result<Table, String> {
    let mut ptr: *mut u8 = core::ptr::null_mut();
    let rc = unsafe { isar_instance_get_collection(instance, &mut ptr, id) };
    check(rc)?;
    let mut offsets: Vec<u32> = Vec::new();
    let mut i: usize = 0;
    while i < props {
        offsets.push(0);
        i += 1;
    }
    if props > 0 {
        unsafe { isar_get_offsets(ptr, 0, offsets.as_mut_ptr()); }
    }
    Ok(Table { ptr, offsets })
}

fn copy_bytes(ptr: *const u8, len: u32) -> Vec<u8> {
    let mut out = Vec::new();
    if ptr.is_null() {
        return out;
    }
    let n = len as usize;
    let mut i: usize = 0;
    while i < n {
        out.push(unsafe { *ptr.add(i) });
        i += 1;
    }
    out
}

fn copy_objects(set: &CObjectSet) -> Vec<(i64, Vec<u8>)> {
    let mut out = Vec::new();
    if set.length == 0 || set.objects.is_null() {
        return out;
    }
    let n = set.length as usize;
    let mut i: usize = 0;
    while i < n {
        let item = unsafe { &*set.objects.add(i) };
        if !item.buffer.is_null() {
            out.push((item.id, copy_bytes(item.buffer, item.buffer_length)));
        }
        i += 1;
    }
    out
}
