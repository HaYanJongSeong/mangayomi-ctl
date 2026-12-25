//! Extension JS header parsing and local extension registration/removal.

use crate::db::Db;
use crate::ffi::time;
use crate::json::{elements, find_bytes, member, parse_i64};
use crate::obj::Obj;
use crate::schema_data::*;
use crate::util::ascii_lower;
use std::fs;

pub struct AddExtArgs {
    pub file: String,
    pub name: String,
    pub lang: String,
    pub kind: i32,
    pub base_url: String,
    pub icon_url: String,
    pub nsfw: bool,
    pub force: bool,
}

struct ParsedSource {
    name: String,
    lang: String,
    base_url: String,
    api_url: String,
    icon_url: String,
    type_source: String,
    item_type: i64,
    has_item_type: bool,
    version: String,
    pkg_path: String,
    notes: String,
}

struct SourceRecord {
    id: i64,
    name: String,
    lang: String,
    base_url: String,
    api_url: String,
    icon_url: String,
    type_source: String,
    kind: i32,
    version: String,
    notes: String,
    source_code: String,
    nsfw: bool,
    updated_at: i64,
}

/// Escapes a string as a JSON string literal (including quotes).
pub fn json_escape(text: &str) -> String {
    let mut out: Vec<u8> = Vec::new();
    out.push(b'"');
    let bytes = text.as_bytes();
    let mut i: usize = 0;
    while i < bytes.len() {
        let c = bytes[i];
        if c == b'"' {
            out.push(b'\\');
            out.push(b'"');
        } else if c == b'\\' {
            out.push(b'\\');
            out.push(b'\\');
        } else if c == b'\n' {
            out.push(b'\\');
            out.push(b'n');
        } else if c == b'\r' {
            out.push(b'\\');
            out.push(b'r');
        } else if c == b'\t' {
            out.push(b'\\');
            out.push(b't');
        } else if c < 32 {
            out.push(b'\\');
            out.push(b'u');
            out.push(b'0');
            out.push(b'0');
            let hi: u8 = c / 16;
            let lo: u8 = c % 16;
            if hi < 10 {
                out.push(b'0' + hi);
            } else {
                out.push(b'a' + (hi - 10));
            }
            if lo < 10 {
                out.push(b'0' + lo);
            } else {
                out.push(b'a' + (lo - 10));
            }
        } else {
            out.push(c);
        }
        i += 1;
    }
    out.push(b'"');
    String::from_utf8_lossy(&out).to_string()
}

fn kind_label(kind: i32) -> &'static str {
    if kind == 1 {
        return "anime";
    }
    if kind == 2 {
        return "novel";
    }
    "manga"
}

fn skip_string(bytes: &[u8], quote: usize) -> Option<usize> {
    let q = bytes[quote];
    let mut i = quote + 1;
    while i < bytes.len() {
        let c = bytes[i];
        if c == b'\\' {
            i += 2;
            continue;
        }
        if c == q {
            return Some(i + 1);
        }
        i += 1;
    }
    None
}

fn matching_delim(bytes: &[u8], open: usize) -> Option<usize> {
    let mut depth: i64 = 0;
    let mut i = open;
    while i < bytes.len() {
        let c = bytes[i];
        if c == b'"' || c == b'\'' || c == b'`' {
            match skip_string(bytes, i) {
                Some(next) => {
                    i = next;
                    continue;
                }
                None => return None,
            }
        }
        if c == b'{' || c == b'[' {
            depth += 1;
        } else if c == b'}' || c == b']' {
            depth -= 1;
            if depth == 0 {
                return Some(i);
            }
        }
        i += 1;
    }
    None
}

fn skip_ws_comments(buf: &[u8], mut i: usize) -> usize {
    loop {
        while i < buf.len() {
            let c = buf[i];
            if c == b' ' || c == b'\t' || c == b'\r' || c == b'\n' {
                i += 1;
            } else {
                break;
            }
        }
        if i + 1 < buf.len() && buf[i] == b'/' && buf[i + 1] == b'/' {
            i += 2;
            while i < buf.len() && buf[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        if i + 1 < buf.len() && buf[i] == b'/' && buf[i + 1] == b'*' {
            i += 2;
            while i + 1 < buf.len() && !(buf[i] == b'*' && buf[i + 1] == b'/') {
                i += 1;
            }
            i = i + 2;
            if i > buf.len() {
                i = buf.len();
            }
            continue;
        }
        break;
    }
    i
}

fn hex_n(bytes: &[u8], from: usize, n: usize) -> Result<u32, String> {
    if from + n > bytes.len() {
        return Err(String::from("short hex escape in string literal"));
    }
    let mut value: u32 = 0;
    let mut k: usize = 0;
    while k < n {
        let c = bytes[from + k];
        let d: u32;
        if c >= b'0' && c <= b'9' {
            d = (c - b'0') as u32;
        } else if c >= b'a' && c <= b'f' {
            d = (c - b'a' + 10) as u32;
        } else if c >= b'A' && c <= b'F' {
            d = (c - b'A' + 10) as u32;
        } else {
            return Err(String::from("invalid hex escape in string literal"));
        }
        value = (value << 4) | d;
        k += 1;
    }
    Ok(value)
}

fn push_codepoint(out: &mut Vec<u8>, code: u32) {
    if code <= 0x7F {
        out.push(code as u8);
    } else if code <= 0x7FF {
        let b0: u32 = 0xC0 | (code >> 6);
        let b1: u32 = 0x80 | (code & 0x3F);
        out.push(b0 as u8);
        out.push(b1 as u8);
    } else if code <= 0xFFFF {
        let b0: u32 = 0xE0 | (code >> 12);
        let b1: u32 = 0x80 | ((code >> 6) & 0x3F);
        let b2: u32 = 0x80 | (code & 0x3F);
        out.push(b0 as u8);
        out.push(b1 as u8);
        out.push(b2 as u8);
    } else {
        let b0: u32 = 0xF0 | (code >> 18);
        let b1: u32 = 0x80 | ((code >> 12) & 0x3F);
        let b2: u32 = 0x80 | ((code >> 6) & 0x3F);
        let b3: u32 = 0x80 | (code & 0x3F);
        out.push(b0 as u8);
        out.push(b1 as u8);
        out.push(b2 as u8);
        out.push(b3 as u8);
    }
}

fn parse_js_string(bytes: &[u8], quote: usize) -> Result<(String, usize), String> {
    let q = bytes[quote];
    let mut out: Vec<u8> = Vec::new();
    let mut i = quote + 1;
    while i < bytes.len() {
        let c = bytes[i];
        if c == q {
            return Ok((String::from_utf8_lossy(&out).to_string(), i + 1));
        }
        if c != b'\\' {
            out.push(c);
            i += 1;
            continue;
        }
        i += 1;
        if i >= bytes.len() {
            return Err(String::from("unterminated escape in string literal"));
        }
        let e = bytes[i];
        if e == b'n' {
            out.push(b'\n');
            i += 1;
        } else if e == b'r' {
            out.push(b'\r');
            i += 1;
        } else if e == b't' {
            out.push(b'\t');
            i += 1;
        } else if e == b'b' {
            out.push(8);
            i += 1;
        } else if e == b'f' {
            out.push(12);
            i += 1;
        } else if e == b'v' {
            out.push(11);
            i += 1;
        } else if e == b'0' {
            out.push(0);
            i += 1;
        } else if e == b'x' {
            let code = hex_n(bytes, i + 1, 2)?;
            push_codepoint(&mut out, code);
            i += 3;
        } else if e == b'u' {
            let mut consumed: usize = 5;
            let mut code = hex_n(bytes, i + 1, 4)?;
            if code >= 0xD800 && code <= 0xDBFF && i + 10 < bytes.len() && bytes[i + 5] == b'\\' && bytes[i + 6] == b'u' {
                let low = hex_n(bytes, i + 7, 4)?;
                if low >= 0xDC00 && low <= 0xDFFF {
                    code = 0x10000 + ((code - 0xD800) << 10) + (low - 0xDC00);
                    consumed = 11;
                }
            }
            push_codepoint(&mut out, code);
            i += consumed;
        } else if e == b'\n' {
            i += 1;
        } else {
            out.push(e);
            i += 1;
        }
    }
    Err(String::from("unterminated string literal in extension header"))
}

fn parse_source_object(buf: &[u8]) -> Result<ParsedSource, String> {
    let mut out = ParsedSource {
        name: String::new(),
        lang: String::new(),
        base_url: String::new(),
        api_url: String::new(),
        icon_url: String::new(),
        type_source: String::new(),
        item_type: 0,
        has_item_type: false,
        version: String::new(),
        pkg_path: String::new(),
        notes: String::new(),
    };
    let mut i: usize = 1;
    loop {
        i = skip_ws_comments(buf, i);
        if i >= buf.len() {
            return Err(String::from("unterminated extension object"));
        }
        if buf[i] == b'}' {
            break;
        }
        if buf[i] == b',' {
            i += 1;
            continue;
        }
        let key: String;
        if buf[i] == b'"' || buf[i] == b'\'' {
            let pair = parse_js_string(buf, i)?;
            key = pair.0;
            i = pair.1;
        } else {
            let start = i;
            while i < buf.len() {
                let b = buf[i];
                if b == b':' || b == b' ' || b == b'\t' || b == b'\r' || b == b'\n' {
                    break;
                }
                i += 1;
            }
            if i == start {
                return Err(String::from("empty key in extension object"));
            }
            key = String::from_utf8_lossy(&buf[start..i]).to_string();
        }
        i = skip_ws_comments(buf, i);
        if i >= buf.len() || buf[i] != b':' {
            return Err(format!("missing `:` after `{}`", key));
        }
        i = skip_ws_comments(buf, i + 1);
        if i >= buf.len() {
            return Err(format!("missing value for `{}`", key));
        }
        let c = buf[i];
        if c == b'"' || c == b'\'' || c == b'`' {
            let pair = parse_js_string(buf, i)?;
            let value = pair.0;
            if key.as_str() == "name" {
                out.name = value;
            } else if key.as_str() == "lang" {
                out.lang = value;
            } else if key.as_str() == "baseUrl" {
                out.base_url = value;
            } else if key.as_str() == "apiUrl" {
                out.api_url = value;
            } else if key.as_str() == "iconUrl" {
                out.icon_url = value;
            } else if key.as_str() == "typeSource" {
                out.type_source = value;
            } else if key.as_str() == "version" {
                out.version = value;
            } else if key.as_str() == "pkgPath" {
                out.pkg_path = value;
            } else if key.as_str() == "notes" {
                out.notes = value;
            }
            i = pair.1;
        } else if c == b'{' || c == b'[' {
            let close = match matching_delim(buf, i) {
                Some(v) => v,
                None => return Err(format!("unterminated `{}` value", key)),
            };
            i = close + 1;
        } else {
            let start = i;
            while i < buf.len() {
                let b = buf[i];
                if b == b',' || b == b'}' || b == b'\r' || b == b'\n' {
                    break;
                }
                i += 1;
            }
            let raw_string = String::from_utf8_lossy(&buf[start..i]).to_string();
            let token = raw_string.as_str().trim();
            if key.as_str() == "itemType" {
                match token.parse::<i64>() {
                    Ok(value) => {
                        out.item_type = value;
                        out.has_item_type = true;
                    }
                    Err(_) => {}
                }
            }
        }
        i = skip_ws_comments(buf, i);
        if i < buf.len() && buf[i] == b',' {
            i += 1;
        }
    }
    Ok(out)
}

/// Parses the first `const mangayomiSources = [{...}]` entry leniently.
pub fn parse_js(text: &str) -> Result<ParsedSource, String> {
    let bytes = text.as_bytes();
    let anchor = match find_bytes(bytes, 0, b"mangayomiSources") {
        Some(v) => v,
        None => return Err(String::from("no `mangayomiSources` array found")),
    };
    let mut open: Option<usize> = None;
    let mut i = anchor + "mangayomiSources".len();
    while i < bytes.len() {
        if bytes[i] == b'[' {
            open = Some(i);
            break;
        }
        i += 1;
    }
    let Some(open_pos) = open else {
        return Err(String::from("`mangayomiSources` is not followed by an array"));
    };
    let close = match matching_delim(bytes, open_pos) {
        Some(v) => v,
        None => return Err(String::from("unterminated `mangayomiSources` array")),
    };
    let mut obj_open: Option<usize> = None;
    let mut j = open_pos + 1;
    while j < close {
        if bytes[j] == b'{' {
            obj_open = Some(j);
            break;
        }
        j += 1;
    }
    let Some(obj_pos) = obj_open else {
        return Err(String::from("`mangayomiSources` has no object entry"));
    };
    let obj_close = match matching_delim(bytes, obj_pos) {
        Some(v) => v,
        None => return Err(String::from("unterminated mangayomiSources entry")),
    };
    parse_source_object(&bytes[obj_pos..obj_close + 1])
}

fn fnv_hash(mut hash: u32, bytes: &[u8]) -> u32 {
    let mut i: usize = 0;
    while i < bytes.len() {
        hash = hash ^ (bytes[i] as u32);
        hash = hash.wrapping_mul(0x0100_0193);
        i += 1;
    }
    hash
}

fn hash_source_id(name: &str, base_url: &str) -> i64 {
    let mut hash: u32 = 0x811c_9dc5;
    hash = fnv_hash(hash, name.as_bytes());
    hash = fnv_hash(hash, &[0u8]);
    hash = fnv_hash(hash, base_url.as_bytes());
    let masked: u32 = hash & 0x7fff_ffff;
    if masked == 0 {
        return 1;
    }
    masked as i64
}

fn contains_i64(items: &Vec<i64>, value: i64) -> bool {
    let mut i: usize = 0;
    while i < items.len() {
        if items[i] == value {
            return true;
        }
        i += 1;
    }
    false
}

fn source_json(r: &SourceRecord) -> Vec<u8> {
    let mut s = String::new();
    s.push_str("{\"id\":");
    s.push_str(format!("{}", r.id).as_str());
    s.push_str(",\"name\":");
    s.push_str(json_escape(r.name.as_str()).as_str());
    s.push_str(",\"baseUrl\":");
    s.push_str(json_escape(r.base_url.as_str()).as_str());
    s.push_str(",\"lang\":");
    s.push_str(json_escape(r.lang.as_str()).as_str());
    s.push_str(",\"typeSource\":");
    s.push_str(json_escape(r.type_source.as_str()).as_str());
    s.push_str(",\"iconUrl\":");
    s.push_str(json_escape(r.icon_url.as_str()).as_str());
    s.push_str(",\"dateFormat\":\"\",\"dateFormatLocale\":\"\"");
    s.push_str(",\"isNsfw\":");
    if r.nsfw {
        s.push_str("true");
    } else {
        s.push_str("false");
    }
    s.push_str(",\"hasCloudflare\":false,\"sourceCodeUrl\":");
    s.push_str(json_escape(r.base_url.as_str()).as_str());
    s.push_str(",\"apiUrl\":");
    s.push_str(json_escape(r.api_url.as_str()).as_str());
    s.push_str(",\"version\":");
    s.push_str(json_escape(r.version.as_str()).as_str());
    s.push_str(",\"isManga\":");
    if r.kind == 0 {
        s.push_str("true");
    } else {
        s.push_str("false");
    }
    s.push_str(",\"itemType\":");
    s.push_str(format!("{}", r.kind).as_str());
    s.push_str(",\"isFullData\":false,\"appMinVerReq\":\"0.5.0\",\"additionalParams\":\"\"");
    s.push_str(",\"sourceCodeLanguage\":1,\"notes\":");
    s.push_str(json_escape(r.notes.as_str()).as_str());
    s.push_str(",\"isActive\":true,\"isAdded\":true,\"isPinned\":false,\"lastUsed\":false");
    s.push_str(",\"versionLast\":");
    s.push_str(json_escape(r.version.as_str()).as_str());
    s.push_str(",\"isObsolete\":false,\"isLocal\":true,\"sourceCode\":");
    s.push_str(json_escape(r.source_code.as_str()).as_str());
    s.push_str(",\"headers\":\"\",\"updatedAt\":");
    s.push_str(format!("{}", r.updated_at).as_str());
    s.push_str(",\"supportLatest\":true}");
    s.as_bytes().to_vec()
}

pub fn add_ext(db: &Db, args: &AddExtArgs) -> Result<(), String> {
    let raw = match fs::read(args.file.as_str()) {
        Ok(b) => b,
        Err(e) => return Err(format!("cannot read extension file {}: {}", args.file, e)),
    };
    let text = String::from_utf8_lossy(&raw).to_string();
    let parsed = match parse_js(text.as_str()) {
        Ok(p) => p,
        Err(e) => return Err(format!("cannot parse extension header in {}: {}", args.file, e)),
    };
    let _pkg_path = parsed.pkg_path.as_str().to_string();
    let mut name = parsed.name;
    if args.name.len() > 0 {
        name = args.name.clone();
    }
    if name.trim().len() == 0 {
        return Err(String::from("extension name is missing (use --name)"));
    }
    let mut lang = parsed.lang;
    if args.lang.len() > 0 {
        lang = args.lang.clone();
    }
    if lang.len() == 0 {
        lang = String::from("ko");
    }
    let mut kind: i32 = 0;
    if args.kind >= 0 {
        kind = args.kind;
    } else if parsed.has_item_type && parsed.item_type >= 0 && parsed.item_type <= 2 {
        kind = parsed.item_type as i32;
    }
    let mut base_url = parsed.base_url;
    if args.base_url.len() > 0 {
        base_url = args.base_url.clone();
    }
    let mut icon_url = parsed.icon_url;
    if args.icon_url.len() > 0 {
        icon_url = args.icon_url.clone();
    }
    let api_url = parsed.api_url;
    let type_source = parsed.type_source;
    let mut version = parsed.version;
    if version.len() == 0 {
        version = String::from("0.0.1");
    }
    let notes = parsed.notes;
    let nsfw = args.nsfw;

    let mut txn = db.begin(true)?;
    let rows = db.find_all_sources(&txn)?;
    let offsets = &db.sources.offsets;
    let mut by_base: i64 = 0;
    let mut by_lang: i64 = 0;
    let mut base_local: bool = false;
    let mut lang_local: bool = false;
    let mut ids: Vec<i64> = Vec::new();
    let mut r: usize = 0;
    while r < rows.len() {
        let (row_id, bytes) = &rows[r];
        ids.push(*row_id);
        let object = Obj::new(bytes.as_slice());
        let existing_name = match object.string(offsets, SRC_NAME) {
            Some(s) => s,
            None => String::from(""),
        };
        if existing_name.as_str() == name.as_str() {
            let existing_base = match object.string(offsets, SRC_BASE_URL) {
                Some(s) => s,
                None => String::from(""),
            };
            let existing_lang = match object.string(offsets, SRC_LANG) {
                Some(s) => s,
                None => String::from(""),
            };
            let existing_local = object.bool(offsets, SRC_IS_LOCAL) == Some(true);
            if by_base == 0 && existing_base.as_str() == base_url.as_str() {
                by_base = *row_id;
                base_local = existing_local;
            }
            if by_lang == 0 && existing_lang.as_str() == lang.as_str() {
                by_lang = *row_id;
                lang_local = existing_local;
            }
        }
        r += 1;
    }
    let mut existing: i64 = 0;
    let mut existing_local: bool = false;
    if by_base != 0 {
        existing = by_base;
        existing_local = base_local;
    } else {
        existing = by_lang;
        existing_local = lang_local;
    }
    if existing != 0 && !existing_local && !args.force {
        return Err(format!(
            "refusing to overwrite non-local source {} `{}` ({}): isLocal=false; pass --force to override an official/repository source",
            existing, name, lang
        ));
    }
    let updated = existing != 0;
    let mut id: i64 = existing;
    if id == 0 {
        id = hash_source_id(name.as_str(), base_url.as_str());
        while contains_i64(&ids, id) {
            id = id % 0x7fff_ffff + 1;
        }
    }
    let secs = unsafe { time(core::ptr::null_mut()) };
    let updated_at: i64 = secs * 1000;
    let record = SourceRecord {
        id,
        name: name.clone(),
        lang: lang.clone(),
        base_url,
        api_url,
        icon_url,
        type_source,
        kind,
        version: version.clone(),
        notes,
        source_code: text,
        nsfw,
        updated_at,
    };
    let row_bytes = source_json(&record);
    let mut payload: Vec<u8> = Vec::new();
    payload.push(b'[');
    let mut p: usize = 0;
    while p < row_bytes.len() {
        payload.push(row_bytes[p]);
        p += 1;
    }
    payload.push(b']');
    db.import_sources_json(&txn, &mut payload)?;
    db.commit(&mut txn)?;
    if updated {
        println!(
            "updated extension {} | {} | {} | {} | v{}",
            id, name, lang, kind_label(kind), version
        );
    } else {
        println!(
            "added extension {} | {} | {} | {} | v{}",
            id, name, lang, kind_label(kind), version
        );
    }
    Ok(())
}

pub fn rm_ext(db: &Db, target: &str) -> Result<(), String> {
    let mut txn = db.begin(true)?;
    let rows = db.find_all_sources(&txn)?;
    let offsets = &db.sources.offsets;
    let mut numeric: i64 = 0;
    let mut is_numeric = false;
    match target.trim().parse::<i64>() {
        Ok(v) => {
            numeric = v;
            is_numeric = true;
        }
        Err(_) => {}
    }
    let needle = ascii_lower(target);
    let mut matched_ids: Vec<i64> = Vec::new();
    let mut matched_names: Vec<String> = Vec::new();
    let mut matched_added: Vec<bool> = Vec::new();
    let mut i: usize = 0;
    while i < rows.len() {
        let (row_id, bytes) = &rows[i];
        let object = Obj::new(bytes.as_slice());
        let name = match object.string(offsets, SRC_NAME) {
            Some(s) => s,
            None => String::from(""),
        };
        let mut hit = false;
        if is_numeric {
            hit = *row_id == numeric;
        } else {
            hit = needle.len() > 0 && ascii_lower(name.as_str()).contains(needle.as_str());
        }
        if hit {
            let added = object.bool(offsets, SRC_IS_ADDED) == Some(true);
            matched_ids.push(*row_id);
            matched_names.push(name);
            matched_added.push(added);
        }
        i += 1;
    }
    if matched_ids.len() == 0 {
        return Err(format!("no source matched `{}`", target));
    }
    let deleted = db.delete_sources(&txn, &matched_ids)?;
    if deleted as usize != matched_ids.len() {
        return Err(format!(
            "expected to delete {} sources, isar deleted {}",
            matched_ids.len(),
            deleted
        ));
    }
    db.commit(&mut txn)?;
    let mut k: usize = 0;
    while k < matched_ids.len() {
        let added_text: &str;
        if matched_added[k] {
            added_text = "true";
        } else {
            added_text = "false";
        }
        println!(
            "removed source {} | {} | added={}",
            matched_ids[k], matched_names[k], added_text
        );
        k += 1;
    }
    println!("removed {} source(s)", matched_ids.len());
    Ok(())
}

pub fn cleanup_lang(db: &Db, json_path: &str, keep: &str) -> Result<(), String> {
    let raw = match fs::read(json_path) {
        Ok(b) => b,
        Err(e) => return Err(format!("cannot read {}: {}", json_path, e)),
    };
    let payload = raw.as_slice();
    let ext_member = match member(payload, "extensions") {
        Some(m) => m,
        None => return Err(String::from("backup JSON has no `extensions` array")),
    };
    if ext_member.is_string || ext_member.end <= ext_member.start || payload[ext_member.start] != b'[' {
        return Err(String::from("backup JSON has no `extensions` array"));
    }
    let spans = elements(payload, ext_member.start, ext_member.end - 1);
    let mut ids: Vec<i64> = Vec::new();
    let mut e: usize = 0;
    while e < spans.len() {
        let (s, en) = spans[e];
        let entry = &payload[s..en];
        let id_m = match member(entry, "id") {
            Some(m) => m,
            None => return Err(format!("extensions[{}] has no numeric `id`", e)),
        };
        if id_m.is_string {
            return Err(format!("extensions[{}] has a non-numeric `id`", e));
        }
        let id = match parse_i64(&entry[id_m.start..id_m.end]) {
            Some(v) => v,
            None => return Err(format!("extensions[{}] has an invalid `id`", e)),
        };
        ids.push(id);
        e += 1;
    }
    let keep_lower = ascii_lower(keep);
    let mut txn = db.begin(true)?;
    let rows = db.find_all_sources(&txn)?;
    let offsets = &db.sources.offsets;
    let mut doomed: Vec<i64> = Vec::new();
    let mut i: usize = 0;
    while i < rows.len() {
        let (row_id, bytes) = &rows[i];
        if contains_i64(&ids, *row_id) {
            let object = Obj::new(bytes.as_slice());
            if object.bool(offsets, SRC_IS_ADDED) == Some(true) {
                let lang = match object.string(offsets, SRC_LANG) {
                    Some(s) => s,
                    None => String::from(""),
                };
                if !ascii_lower(lang.as_str()).starts_with(keep_lower.as_str()) {
                    doomed.push(*row_id);
                }
            }
        }
        i += 1;
    }
    let deleted = db.delete_sources(&txn, &doomed)?;
    db.commit(&mut txn)?;
    println!("deleted {} non-{} extensions", deleted, keep);
    Ok(())
}
