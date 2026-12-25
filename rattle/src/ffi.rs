//! Raw FFI to `libisar.so` (isar-community core 3.4.1).

#[repr(C)]
pub struct CObject {
    pub id: i64,
    pub buffer: *mut u8,
    pub buffer_length: u32,
}

#[repr(C)]
pub struct CObjectSet {
    pub objects: *mut CObject,
    pub length: u32,
}

unsafe extern "C" {
    pub fn isar_version() -> *const u8;
    pub fn isar_mdbx_version() -> *const u8;
    pub fn isar_get_error(code: i64) -> *const u8;
    pub fn isar_free_string(text: *const u8);
    pub fn isar_instance_create(
        isar: *mut *mut u8,
        name: *const u8,
        path: *const u8,
        schema_json: *const u8,
        max_size_mib: i64,
        relaxed_durability: bool,
        compact_min_file_size: u32,
        compact_min_bytes: u32,
        compact_min_ratio: f64,
    ) -> i64;
    pub fn isar_instance_close(isar: *mut u8) -> bool;
    pub fn isar_instance_verify(isar: *mut u8, txn: *mut u8) -> i64;
    pub fn isar_instance_get_collection(isar: *mut u8, collection: *mut *mut u8, id: u64) -> i64;
    pub fn isar_get_offsets(collection: *mut u8, embedded_id: u64, offsets: *mut u32) -> u32;
    pub fn isar_txn_begin(
        isar: *mut u8,
        txn: *mut *mut u8,
        sync1: bool,
        write: bool,
        silent: bool,
        port: i64,
    ) -> i64;
    pub fn isar_txn_finish(txn: *mut u8, commit: bool) -> i64;
    pub fn isar_count(collection: *mut u8, txn: *mut u8, count: *mut i64) -> i64;
    pub fn isar_qb_create(collection: *mut u8) -> *mut u8;
    pub fn isar_qb_add_id_where_clause(builder: *mut u8, start: i64, end: i64) -> i64;
    pub fn isar_qb_build(builder: *mut u8) -> *mut u8;
    pub fn isar_q_free(query: *mut u8);
    pub fn isar_q_find(query: *mut u8, txn: *mut u8, result: *mut CObjectSet, limit: u32) -> i64;
    pub fn isar_q_export_json(
        query: *mut u8,
        collection: *mut u8,
        txn: *mut u8,
        id_name: *const u8,
        out: *mut *mut u8,
        len: *mut u32,
    ) -> i64;
    pub fn isar_free_json(ptr: *mut u8, len: u32);
    pub fn isar_free_c_object_set(set: *mut CObjectSet);
    pub fn isar_json_import(
        collection: *mut u8,
        txn: *mut u8,
        id_name: *const u8,
        json: *mut u8,
        len: u32,
    ) -> i64;
    pub fn isar_delete_all(
        collection: *mut u8,
        txn: *mut u8,
        ids: *const i64,
        ids_length: u32,
        count: *mut u32,
    ) -> i64;
    pub fn time(t: *mut i64) -> i64;
    pub fn creat(path: *const u8, mode: u32) -> i32;
    pub fn flock(fd: i32, operation: i32) -> i32;
}
