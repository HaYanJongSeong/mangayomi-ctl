//! Safe database handle: opens the isar instance, runs transactions, queries.

use std::ffi::{CString, c_void};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::ptr::null_mut;

use anyhow::{Context, Result, anyhow, bail};

use crate::schema::{self, SchemaInfo};
use crate::sys::{CObjectSet, Sys};

const MAX_SIZE_MIB: i64 = 4096;
const ALL: u32 = u32::MAX;

/// One isar collection: handle, property offsets and static size.
pub struct Table {
    ptr: *mut c_void,
    offsets: Vec<u32>,
}

impl Table {
    /// Property offsets indexed by property id (valid for this collection).
    pub fn offsets(&self) -> &[u32] {
        &self.offsets
    }
}

/// Open isar database plus the collections the CLI works with.
pub struct Db {
    sys: Sys,
    instance: *mut c_void,
    /// `Sources` collection.
    pub sources: Table,
    /// `Settings` collection.
    pub settings: Table,
    /// Embedded schema metadata.
    pub schema: SchemaInfo,
}

/// Transaction guard; aborts on drop unless [`Txn::commit`] was called.
pub struct Txn<'a> {
    db: &'a Db,
    ptr: *mut c_void,
    finished: bool,
}

impl Db {
    /// Opens `mangayomiDb` in `dir` using the isar core from `libisar`.
    pub fn open(libisar: &Path, dir: &Path) -> Result<Self> {
        let sys = Sys::load(libisar)?;
        let schema = SchemaInfo::load()?;
        let name = CString::new("mangayomiDb")?;
        let dir_c = CString::new(dir.as_os_str().as_bytes())
            .with_context(|| format!("database path contains NUL: {}", dir.display()))?;
        let schema_c = CString::new(schema::SCHEMA_JSON)
            .map_err(|_| anyhow!("embedded schema JSON contains NUL"))?;
        let mut instance = null_mut();
        // SAFETY: all C strings outlive the call and `instance` is a valid
        // out-pointer; relaxed_durability=false matches the app's Isar.open.
        let rc = unsafe {
            (sys.instance_create)(
                &raw mut instance,
                name.as_ptr(),
                dir_c.as_ptr(),
                schema_c.as_ptr(),
                MAX_SIZE_MIB,
                false,
                0,
                0,
                0.0,
            )
        };
        if let Err(err) = sys.check(rc) {
            return Err(err.context(format!("cannot open isar database in {}", dir.display())));
        }
        let sources = table(
            &sys,
            instance,
            schema::SOURCES_ID,
            schema.sources_property_count(),
        )?;
        let settings = table(&sys, instance, schema::SETTINGS_ID, 0)?;
        Ok(Self {
            sys,
            instance,
            sources,
            settings,
            schema,
        })
    }

    /// Loaded core handle (versions, error checking, raw symbols).
    pub fn sys(&self) -> &Sys {
        &self.sys
    }

    /// Starts a synchronous read or write transaction.
    pub fn begin(&self, write: bool) -> Result<Txn<'_>> {
        let mut ptr = null_mut();
        // SAFETY: `instance` is open, `ptr` is a valid out-pointer and sync1=true
        // requests the synchronous transaction that needs no Dart port.
        let rc = unsafe { (self.sys.txn_begin)(self.instance, &raw mut ptr, true, write, true, 0) };
        self.sys
            .check(rc)
            .context("cannot begin isar transaction")?;
        Ok(Txn {
            db: self,
            ptr,
            finished: false,
        })
    }

    /// Number of objects in `table`.
    pub fn count(&self, txn: &Txn<'_>, table: &Table) -> Result<i64> {
        let mut n = 0i64;
        // SAFETY: collection and transaction handles are live for this borrow.
        let rc = unsafe { (self.sys.count)(table.ptr, txn.ptr, &raw mut n) };
        self.sys.check(rc)?;
        Ok(n)
    }

    /// Returns every object of `table` as `(id, buffer)` pairs.
    pub fn find_all(&self, txn: &Txn<'_>, table: &Table) -> Result<Vec<(i64, Vec<u8>)>> {
        let query = self.build_all_query(table)?;
        let mut set = CObjectSet {
            objects: null_mut(),
            length: 0,
        };
        // SAFETY: query and txn are live and `set` is a valid out-parameter.
        let rc = unsafe { (self.sys.q_find)(query, txn.ptr, &raw mut set, ALL) };
        let outcome = self.sys.check(rc).map(|()| copy_objects(&set));
        // SAFETY: query came from qb_build and is freed exactly once here.
        unsafe { (self.sys.q_free)(query) };
        // SAFETY: result set was produced by q_find and is freed exactly once.
        unsafe { (self.sys.free_c_object_set)(&raw mut set) };
        outcome
    }

    /// Exports every object of `table` as a JSON array (isar's own format).
    pub fn export_json(&self, txn: &Txn<'_>, table: &Table, id_name: &str) -> Result<Vec<u8>> {
        let query = self.build_all_query(table)?;
        let id_c = CString::new(id_name)?;
        let mut out: *mut u8 = null_mut();
        let mut len = 0u32;
        // SAFETY: live handles, valid out-pointers, `id_c` is NUL-terminated.
        let rc = unsafe {
            (self.sys.q_export_json)(
                query,
                table.ptr,
                txn.ptr,
                id_c.as_ptr(),
                &raw mut out,
                &raw mut len,
            )
        };
        let outcome = self.sys.check(rc).map(|()| {
            if out.is_null() {
                Vec::new()
            } else {
                // SAFETY: core returned `len` bytes at `out` until isar_free_json.
                unsafe { std::slice::from_raw_parts(out, len_of(len)) }.to_vec()
            }
        });
        if !out.is_null() {
            // SAFETY: `out` came from q_export_json and is freed once with its length.
            unsafe { (self.sys.free_json)(out, len) };
        }
        // SAFETY: query came from qb_build and is freed exactly once here.
        unsafe { (self.sys.q_free)(query) };
        outcome
    }

    /// Imports a JSON array of objects into `table` (isar's own format).
    pub fn import_json(
        &self,
        txn: &Txn<'_>,
        table: &Table,
        id_name: &str,
        json: &[u8],
    ) -> Result<()> {
        let id_c = CString::new(id_name)?;
        let len = u32::try_from(json.len()).context("JSON payload exceeds 4 GiB")?;
        // SAFETY: core only reads the buffer for `len` bytes during the call;
        // the cast to *mut matches the C signature without allowing writes.
        let rc = unsafe {
            (self.sys.json_import)(
                table.ptr,
                txn.ptr,
                id_c.as_ptr(),
                json.as_ptr().cast_mut(),
                len,
            )
        };
        self.sys.check(rc)
    }

    /// Runs isar's database integrity check inside `txn`.
    pub fn verify(&self, txn: &Txn<'_>) -> Result<()> {
        // SAFETY: instance and transaction handles are live for this borrow.
        let rc = unsafe { (self.sys.instance_verify)(self.instance, txn.ptr) };
        self.sys.check(rc)
    }

    /// Deletes rows by id inside `txn` and returns the deleted count.
    pub fn delete_ids(&self, txn: &Txn<'_>, table: &Table, ids: &[i64]) -> Result<u32> {
        if ids.is_empty() {
            return Ok(0);
        }
        let len = u32::try_from(ids.len()).context("too many ids to delete")?;
        let mut count = 0u32;
        // SAFETY: `table` and `txn` are live for this borrow; `ids` holds `len`
        // elements and `count` is a valid out-pointer.
        let rc =
            unsafe { (self.sys.delete_all)(table.ptr, txn.ptr, ids.as_ptr(), len, &raw mut count) };
        self.sys.check(rc)?;
        Ok(count)
    }

    fn build_all_query(&self, table: &Table) -> Result<*mut c_void> {
        // SAFETY: `table.ptr` is a live collection for this borrow.
        let builder = unsafe { (self.sys.qb_create)(table.ptr) };
        if builder.is_null() {
            bail!("isar_qb_create returned null");
        }
        // SAFETY: builder is live; the full id range selects every row.
        let rc = unsafe { (self.sys.qb_add_id_where_clause)(builder, i64::MIN, i64::MAX) };
        self.sys.check(rc)?;
        // SAFETY: builder is consumed by qb_build into a freshly owned query.
        let query = unsafe { (self.sys.qb_build)(builder) };
        if query.is_null() {
            bail!("isar_qb_build returned null");
        }
        Ok(query)
    }
}

impl Drop for Db {
    fn drop(&mut self) {
        // SAFETY: `instance` came from isar_instance_create and is closed once.
        let ok = unsafe { (self.sys.instance_close)(self.instance) };
        if !ok {
            eprintln!("warning: isar_instance_close reported a failure");
        }
    }
}

impl Txn<'_> {
    /// Commits the transaction; consuming `self` prevents use-after-commit.
    pub fn commit(mut self) -> Result<()> {
        // SAFETY: transaction is live and finished exactly once.
        let rc = unsafe { (self.db.sys.txn_finish)(self.ptr, true) };
        self.finished = true;
        self.db.sys.check(rc).context("transaction commit failed")
    }
}

impl Drop for Txn<'_> {
    fn drop(&mut self) {
        if !self.finished {
            // SAFETY: roll back an unfinished transaction exactly once.
            let rc = unsafe { (self.db.sys.txn_finish)(self.ptr, false) };
            if rc != 0 {
                eprintln!("warning: transaction rollback failed (isar error {rc})");
            }
        }
    }
}

fn table(sys: &Sys, instance: *mut c_void, id: u64, props: usize) -> Result<Table> {
    let mut ptr = null_mut();
    // SAFETY: `instance` is an open isar instance and `ptr` is a valid out-pointer.
    let rc = unsafe { (sys.instance_get_collection)(instance, &raw mut ptr, id) };
    sys.check(rc)
        .with_context(|| format!("collection id {id} is not in the embedded schema"))?;
    if ptr.is_null() {
        bail!("collection id {id} resolved to null");
    }
    let mut offsets = vec![0u32; props];
    if props > 0 {
        // SAFETY: `offsets` has room for every property of this collection;
        // the return value is the collection's static object size.
        unsafe { (sys.get_offsets)(ptr, 0, offsets.as_mut_ptr()) };
    }
    Ok(Table { ptr, offsets })
}

fn len_of(n: u32) -> usize {
    usize::try_from(n).unwrap_or(usize::MAX)
}

fn copy_objects(set: &CObjectSet) -> Vec<(i64, Vec<u8>)> {
    if set.length == 0 || set.objects.is_null() {
        return Vec::new();
    }
    // SAFETY: core reports `length` CObject entries at `objects` for this txn.
    let items = unsafe { std::slice::from_raw_parts(set.objects, len_of(set.length)) };
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        if item.buffer.is_null() {
            continue;
        }
        // SAFETY: core reports `buffer_length` valid bytes for this transaction.
        let bytes = unsafe { std::slice::from_raw_parts(item.buffer, len_of(item.buffer_length)) };
        out.push((item.id, bytes.to_vec()));
    }
    out
}
