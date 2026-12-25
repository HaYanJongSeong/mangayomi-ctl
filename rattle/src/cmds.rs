//! mgctl subcommands for the Rattle build.

use crate::db::Db;
use crate::ext::json_escape;
use crate::json::{apply_edits, elements, member, matching, parse_i64, skip_ws};
use crate::obj::Obj;
use crate::schema_data::*;
use crate::util::{ascii_lower, mdbx_version_text, version_text};

const ITEM_TYPES: [&str; 3] = ["manga", "anime", "novel"];
const REPO_LABELS: [&str; 3] = ["manga", "anime", "novel"];
const REPO_KEYS: [&str; 3] = [
    "mangaExtensionsRepo",
    "animeExtensionsRepo",
    "novelExtensionsRepo",
];

const SETTINGS_ROW: i64 = 227;

pub struct InstallReport {
    pub requested: usize,
    pub skipped_existing: usize,
    pub skipped_duplicate: usize,
    pub installed: usize,
    pub repos_added: [usize; 3],
    pub repos_total: [usize; 3],
}

/// (start, end) of the settings row with id 227 inside the export array.
fn settings_row(json: &[u8]) -> Option<(usize, usize)> {
    let open = skip_ws(json, 0);
    if open >= json.len() || json[open] != b'[' {
        return None;
    }
    let close = matching(json, open)?;
    let elems = elements(json, open, close);
    let mut i: usize = 0;
    while i < elems.len() {
        let (s, e) = elems[i];
        let row = &json[s..e];
        if let Some(m) = member(row, "id") {
            if parse_i64(&row[m.start..m.end]) == Some(SETTINGS_ROW) {
                return Some((s, e));
            }
        }
        i += 1;
    }
    None
}

fn member_str(buf: &[u8], key: &str) -> String {
    match member(buf, key) {
        Some(m) => {
            if m.is_string {
                String::from_utf8_lossy(&buf[m.start..m.end]).to_string()
            } else {
                String::from("?")
            }
        }
        None => String::from("?"),
    }
}

fn member_bool(buf: &[u8], key: &str) -> bool {
    match member(buf, key) {
        Some(m) => {
            if !m.is_string && m.end > m.start {
                buf[m.start] == b't'
            } else {
                false
            }
        }
        None => false,
    }
}

fn array_len(buf: &[u8], key: &str) -> usize {
    match member(buf, key) {
        Some(m) => {
            if !m.is_string && m.end > m.start && buf[m.start] == b'[' {
                let close = m.end - 1;
                elements(buf, m.start, close).len()
            } else {
                0
            }
        }
        None => 0,
    }
}

fn added_count(db: &Db, rows: &Vec<(i64, Vec<u8>)>) -> usize {
    let mut count: usize = 0;
    let mut i: usize = 0;
    while i < rows.len() {
        let (_, bytes) = &rows[i];
        if Obj::new(bytes.as_slice()).bool(&db.sources.offsets, SRC_IS_ADDED) == Some(true) {
            count += 1;
        }
        i += 1;
    }
    count
}

pub fn status(db: &Db) -> Result<(), String> {
    let mut txn = db.begin(false)?;
    let total = db.count_sources(&txn)?;
    let rows = db.find_all_sources(&txn)?;
    let settings = db.export_settings_json(&txn)?;
    db.commit(&mut txn)?;
    let added = added_count(db, &rows);
    println!("isar: {} (libmdbx {})", version_text(), mdbx_version_text());
    println!("sources: total={} added={}", total, added);
    match settings_row(&settings) {
        Some((s, e)) => {
            let row = &settings[s..e];
            let id = match member(row, "id").and_then(|m| parse_i64(&row[m.start..m.end])) {
                Some(v) => v,
                None => 0,
            };
            let nsfw = member_bool(row, "showNSFW");
            println!("settings: id={} showNSFW={}", id, nsfw);
            println!(
                "repos: manga={} anime={} novel={}",
                array_len(row, "mangaExtensionsRepo"),
                array_len(row, "animeExtensionsRepo"),
                array_len(row, "novelExtensionsRepo")
            );
        }
        None => println!("settings: none"),
    }
    Ok(())
}

pub fn set_nsfw(db: &Db, on: bool) -> Result<(), String> {
    let mut txn = db.begin(true)?;
    let json = db.export_settings_json(&txn)?;
    let Some((row_s, row_e)) = settings_row(&json) else {
        return Err(String::from("settings row 227 not found"));
    };
    let row = &json[row_s..row_e];
    let Some(m) = member(row, "showNSFW") else {
        return Err(String::from("settings row has no showNSFW property"));
    };
    let old = !m.is_string && m.start < m.end && row[m.start] == b't';
    let mut rep: Vec<u8> = Vec::new();
    let text = if on { "true" } else { "false" };
    let tb = text.as_bytes();
    let mut i: usize = 0;
    while i < tb.len() {
        rep.push(tb[i]);
        i += 1;
    }
    let mut edits: Vec<(usize, usize, Vec<u8>)> = Vec::new();
    edits.push((row_s + m.start, row_s + m.end, rep));
    let mut new_json = apply_edits(&json, &edits);
    db.import_settings_json(&txn, &mut new_json)?;
    db.commit(&mut txn)?;
    println!(
        "showNSFW: {} -> {}",
        if old { "true" } else { "false" },
        text
    );
    Ok(())
}

pub fn repos(db: &Db) -> Result<(), String> {
    let mut txn = db.begin(false)?;
    let json = db.export_settings_json(&txn)?;
    db.commit(&mut txn)?;
    let Some((row_s, row_e)) = settings_row(&json) else {
        return Err(String::from("settings row 227 not found"));
    };
    let row = &json[row_s..row_e];
    let mut idx: usize = 0;
    while idx < 3 {
        let key = REPO_KEYS[idx];
        let label = REPO_LABELS[idx];
        println!("{}:", label);
        if let Some(m) = member(row, key) {
            if !m.is_string && m.start < m.end && row[m.start] == b'[' {
                let elems = elements(row, m.start, m.end - 1);
                let mut i: usize = 0;
                while i < elems.len() {
                    let (a, b) = elems[i];
                    let item = &row[a..b];
                    println!(
                        "  {} | {} | hidden={}",
                        member_str(item, "name"),
                        member_str(item, "jsonUrl"),
                        member_bool(item, "hidden")
                    );
                    i += 1;
                }
            }
        }
        idx += 1;
    }
    Ok(())
}

pub fn search(db: &Db, query: &str, limit: usize) -> Result<(), String> {
    let mut txn = db.begin(false)?;
    let rows = db.find_all_sources(&txn)?;
    db.commit(&mut txn)?;
    let needle = ascii_lower(query);
    let mut shown: usize = 0;
    let mut i: usize = 0;
    while i < rows.len() {
        let (id, bytes) = &rows[i];
        let object = Obj::new(bytes.as_slice());
        let name = match object.string(&db.sources.offsets, SRC_NAME) {
            Some(s) => s,
            None => String::new(),
        };
        if ascii_lower(name.as_str()).contains(needle.as_str()) {
            let lang = match object.string(&db.sources.offsets, SRC_LANG) {
                Some(s) => s,
                None => String::new(),
            };
            let version = match object.string(&db.sources.offsets, SRC_VERSION) {
                Some(s) => s,
                None => String::new(),
            };
            let added = object.bool(&db.sources.offsets, SRC_IS_ADDED) == Some(true);
            let item_type = match object.byte(&db.sources.offsets, SRC_ITEM_TYPE) {
                Some(v) => {
                    let ix = v as usize;
                    if ix < 3 {
                        ITEM_TYPES[ix]
                    } else {
                        "?"
                    }
                }
                None => "?",
            };
            println!(
                "{} | {} | {} | v{} | added={} | {}",
                id, name, lang, version, added, item_type
            );
            shown += 1;
            if shown >= limit {
                break;
            }
        }
        i += 1;
    }
    Ok(())
}

pub fn verify(db: &Db) -> Result<(), String> {
    let mut txn = db.begin(false)?;
    db.verify(&txn)?;
    db.commit(&mut txn)?;
    println!("verify: ok");
    Ok(())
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

fn contains_str(items: &Vec<String>, value: &str) -> bool {
    let mut i: usize = 0;
    while i < items.len() {
        if items[i].as_str() == value {
            return true;
        }
        i += 1;
    }
    false
}

pub fn install(db: &Db, path: &str) -> Result<InstallReport, String> {
    let payload = match std::fs::read(path) {
        Ok(b) => b,
        Err(e) => return Err(format!("cannot read {}: {}", path, e)),
    };
    let ext = match member(&payload, "extensions") {
        Some(m) if !m.is_string && m.start < m.end && payload[m.start] == b'[' => m,
        _ => return Err(String::from("backup JSON has no `extensions` array")),
    };
    let ext_spans = elements(&payload, ext.start, ext.end - 1);
    let requested = ext_spans.len();

    let mut entries: Vec<(i64, usize, usize)> = Vec::new();
    let mut i: usize = 0;
    while i < ext_spans.len() {
        let (s, e) = ext_spans[i];
        let item = &payload[s..e];
        let Some(id_m) = member(item, "id") else {
            return Err(format!("extensions[{}] has no numeric `id`", i));
        };
        if id_m.is_string {
            return Err(format!("extensions[{}] has a non-numeric `id`", i));
        }
        let Some(id) = parse_i64(&item[id_m.start..id_m.end]) else {
            return Err(format!("extensions[{}] has an invalid `id`", i));
        };
        match member(item, "name") {
            Some(nm) if nm.is_string => {}
            _ => return Err(format!("extensions[{}] has no string `name`", i)),
        }
        entries.push((id, s, e));
        i += 1;
    }

    let mut txn = db.begin(true)?;
    let rows = db.find_all_sources(&txn)?;
    let mut added_ids: Vec<i64> = Vec::new();
    let mut r: usize = 0;
    while r < rows.len() {
        let (id, bytes) = &rows[r];
        if Obj::new(bytes.as_slice()).bool(&db.sources.offsets, SRC_IS_ADDED) == Some(true) {
            added_ids.push(*id);
        }
        r += 1;
    }

    let mut candidates: Vec<(usize, usize)> = Vec::new();
    let mut skipped_existing: usize = 0;
    let mut skipped_duplicate: usize = 0;
    let mut seen_ids: Vec<i64> = Vec::new();
    let mut e: usize = 0;
    while e < entries.len() {
        let (id, s, end) = entries[e];
        if contains_i64(&added_ids, id) {
            skipped_existing += 1;
        } else if contains_i64(&seen_ids, id) {
            skipped_duplicate += 1;
        } else {
            seen_ids.push(id);
            candidates.push((s, end));
        }
        e += 1;
    }

    let settings_json = db.export_settings_json(&txn)?;
    let (repos_added, repos_total, settings_update) = merge_repos(&payload, &settings_json)?;

    let mut c: usize = 0;
    while c < candidates.len() {
        let end_c = if c + 64 < candidates.len() {
            c + 64
        } else {
            candidates.len()
        };
        let mut chunk: Vec<u8> = Vec::new();
        chunk.push(b'[');
        let mut k: usize = c;
        while k < end_c {
            if k > c {
                chunk.push(b',');
            }
            let (s, en) = candidates[k];
            let mut p: usize = s;
            while p < en {
                chunk.push(payload[p]);
                p += 1;
            }
            k += 1;
        }
        chunk.push(b']');
        db.import_sources_json(&txn, &mut chunk)?;
        c = end_c;
    }
    let installed = candidates.len();
    if let Some(mut updated) = settings_update {
        db.import_settings_json(&txn, &mut updated)?;
    }
    db.commit(&mut txn)?;
    Ok(InstallReport {
        requested,
        skipped_existing,
        skipped_duplicate,
        installed,
        repos_added,
        repos_total,
    })
}

fn merge_repos(
    payload: &[u8],
    settings_json: &[u8],
) -> Result<([usize; 3], [usize; 3], Option<Vec<u8>>), String> {
    let Some((row_s, row_e)) = settings_row(settings_json) else {
        return Err(String::from("settings row 227 not found"));
    };
    let row = &settings_json[row_s..row_e];
    let mut added = [0usize; 3];
    let mut total = [0usize; 3];
    let mut edits: Vec<(usize, usize, Vec<u8>)> = Vec::new();

    let mut idx: usize = 0;
    while idx < 3 {
        let key = REPO_KEYS[idx];
        let m = match member(row, key) {
            Some(m) => m,
            None => return Err(format!("settings has no `{}` member", key)),
        };
        let is_array = !m.is_string && m.start < m.end && row[m.start] == b'[';
        let span_start = row_s + m.start;
        let span_end = row_s + m.end;
        let mut existing_inner: Vec<u8> = Vec::new();
        let existing_count;
        if is_array {
            existing_count = elements(row, m.start, m.end - 1).len();
            let mut p: usize = m.start + 1;
            while p + 1 < m.end {
                existing_inner.push(row[p]);
                p += 1;
            }
        } else {
            existing_count = 0;
        }

        let mut known_urls: Vec<String> = Vec::new();
        if is_array {
            let items = elements(row, m.start, m.end - 1);
            let mut i: usize = 0;
            while i < items.len() {
                let (a, b) = items[i];
                let item = &row[a..b];
                if let Some(u) = member(item, "jsonUrl") {
                    if u.is_string {
                        known_urls.push(String::from_utf8_lossy(&item[u.start..u.end]).to_string());
                    }
                }
                i += 1;
            }
        }

        let mut additions: Vec<Vec<u8>> = Vec::new();
        if let Some(root) = member(payload, "extension_repositories") {
            if !root.is_string && root.start < root.end && payload[root.start] == b'{' {
                let root_bytes = &payload[root.start..root.end];
                if let Some(arr) = member(root_bytes, key) {
                    if !arr.is_string && arr.start < arr.end && root_bytes[arr.start] == b'[' {
                        let items = elements(root_bytes, arr.start, arr.end - 1);
                        let mut k: usize = 0;
                        while k < items.len() {
                            let (a, b) = items[k];
                            let repo_bytes = &root_bytes[a..b];
                            if let Some(u) = member(repo_bytes, "jsonUrl") {
                                if u.is_string {
                                    let url = String::from_utf8_lossy(&repo_bytes[u.start..u.end]).to_string();
                                    if !contains_str(&known_urls, url.as_str()) {
                                        known_urls.push(url);
                                        additions.push(repo_bytes.to_vec());
                                    }
                                }
                            }
                            k += 1;
                        }
                    }
                }
            }
        }

        let added_count = additions.len();
        added[idx] = added_count;
        total[idx] = existing_count + added_count;
        if added_count > 0 {
            let mut new_array: Vec<u8> = Vec::new();
            new_array.push(b'[');
            let mut non_empty = false;
            let mut t: usize = 0;
            let mut has_existing = false;
            while t < existing_inner.len() {
                let c = existing_inner[t];
                if c != b' ' && c != b'\n' && c != b'\r' && c != b'\t' {
                    has_existing = true;
                    break;
                }
                t += 1;
            }
            if has_existing {
                let mut q: usize = 0;
                while q < existing_inner.len() {
                    new_array.push(existing_inner[q]);
                    q += 1;
                }
                non_empty = true;
            }
            let mut ai: usize = 0;
            while ai < additions.len() {
                if non_empty {
                    new_array.push(b',');
                }
                let mut q: usize = 0;
                while q < additions[ai].len() {
                    new_array.push(additions[ai][q]);
                    q += 1;
                }
                non_empty = true;
                ai += 1;
            }
            new_array.push(b']');
            edits.push((span_start, span_end, new_array));
        }
        idx += 1;
    }

    if edits.len() == 0 {
        return Ok((added, total, None));
    }
    let n = edits.len();
    let mut order: Vec<usize> = Vec::new();
    let mut i: usize = 0;
    while i < n {
        order.push(i);
        i += 1;
    }
    let mut a: usize = 0;
    while a < n {
        let mut b: usize = 0;
        while b + 1 < n - a {
            let x = order[b];
            let y = order[b + 1];
            if edits[x].0 > edits[y].0 {
                order[b] = y;
                order[b + 1] = x;
            }
            b += 1;
        }
        a += 1;
    }
    let mut ordered: Vec<(usize, usize, Vec<u8>)> = Vec::new();
    let mut k: usize = 0;
    while k < n {
        let ix = order[k];
        ordered.push((edits[ix].0, edits[ix].1, edits[ix].2.as_slice().to_vec()));
        k += 1;
    }
    let updated = apply_edits(settings_json, &ordered);
    Ok((added, total, Some(updated)))
}

pub fn print_install(report: &InstallReport, backup_path: &str) {
    let [manga_added, anime_added, novel_added] = report.repos_added;
    let [manga_total, anime_total, novel_total] = report.repos_total;
    println!(
        "installed {} extensions (requested {}, already added {}, duplicate ids {})",
        report.installed, report.requested, report.skipped_existing, report.skipped_duplicate
    );
    println!(
        "repos added: manga={} anime={} novel={}",
        manga_added, anime_added, novel_added
    );
    println!(
        "repos total: manga={} anime={} novel={}",
        manga_total, anime_total, novel_total
    );
    println!("backup: {}", backup_path);
}

fn repo_kind_index(kind: &str) -> Result<usize, String> {
    if kind == "manga" {
        return Ok(0);
    }
    if kind == "anime" {
        return Ok(1);
    }
    if kind == "novel" {
        return Ok(2);
    }
    Err(format!(
        "type must be manga|anime|novel (got `{}`)",
        kind
    ))
}

pub fn add_repo(
    db: &Db,
    type_name: &str,
    name: &str,
    website: &str,
    url: &str,
) -> Result<(), String> {
    let idx = repo_kind_index(type_name)?;
    let key = REPO_KEYS[idx];
    let mut txn = db.begin(true)?;
    let json = db.export_settings_json(&txn)?;
    let Some((row_s, row_e)) = settings_row(&json) else {
        return Err(String::from("settings row 227 not found"));
    };
    let row = &json[row_s..row_e];
    let Some(m) = member(row, key) else {
        return Err(format!("settings has no `{}` member", key));
    };
    if m.is_string || m.start >= m.end || row[m.start] != b'[' {
        return Err(format!("settings.{} is not an array", key));
    }
    let elems = elements(row, m.start, m.end - 1);
    let mut duplicate = false;
    let mut i: usize = 0;
    while i < elems.len() {
        let (a, b) = elems[i];
        let item = &row[a..b];
        if let Some(u) = member(item, "jsonUrl") {
            if u.is_string {
                let found = String::from_utf8_lossy(&item[u.start..u.end]).to_string();
                if found.as_str() == url {
                    duplicate = true;
                    break;
                }
            }
        }
        i += 1;
    }
    if duplicate {
        db.commit(&mut txn)?;
        println!("already exists: {}", url);
        return Ok(());
    }
    let mut new_array: Vec<u8> = Vec::new();
    new_array.push(b'[');
    let mut inner_s: usize = m.start + 1;
    let mut inner_e: usize = m.end - 1;
    while inner_s < inner_e {
        let c = row[inner_s];
        if c == b' ' || c == b'\n' || c == b'\r' || c == b'\t' {
            inner_s += 1;
        } else {
            break;
        }
    }
    while inner_e > inner_s {
        let c = row[inner_e - 1];
        if c == b' ' || c == b'\n' || c == b'\r' || c == b'\t' {
            inner_e -= 1;
        } else {
            break;
        }
    }
    if inner_e > inner_s {
        let mut p: usize = inner_s;
        while p < inner_e {
            new_array.push(row[p]);
            p += 1;
        }
        new_array.push(b',');
    }
    let repo_json = format!(
        "{{\"name\":{},\"website\":{},\"jsonUrl\":{},\"hidden\":false}}",
        json_escape(name),
        json_escape(website),
        json_escape(url)
    );
    let rb = repo_json.as_bytes();
    let mut k: usize = 0;
    while k < rb.len() {
        new_array.push(rb[k]);
        k += 1;
    }
    new_array.push(b']');
    let mut edits: Vec<(usize, usize, Vec<u8>)> = Vec::new();
    edits.push((row_s + m.start, row_s + m.end, new_array));
    let mut updated = apply_edits(&json, &edits);
    db.import_settings_json(&txn, &mut updated)?;
    db.commit(&mut txn)?;
    println!("added repo [{}] {} -> {}", type_name, name, url);
    Ok(())
}

pub fn rm_repo(db: &Db, url: &str) -> Result<(), String> {
    let mut txn = db.begin(true)?;
    let json = db.export_settings_json(&txn)?;
    let Some((row_s, row_e)) = settings_row(&json) else {
        return Err(String::from("settings row 227 not found"));
    };
    let row = &json[row_s..row_e];
    let mut edits: Vec<(usize, usize, Vec<u8>)> = Vec::new();
    let mut removed: usize = 0;
    let mut idx: usize = 0;
    while idx < 3 {
        let key = REPO_KEYS[idx];
        if let Some(m) = member(row, key) {
            if !m.is_string && m.start < m.end && row[m.start] == b'[' {
                let elems = elements(row, m.start, m.end - 1);
                let mut kept: Vec<Vec<u8>> = Vec::new();
                let mut i: usize = 0;
                while i < elems.len() {
                    let (a, b) = elems[i];
                    let item = &row[a..b];
                    let mut drop = false;
                    if let Some(u) = member(item, "jsonUrl") {
                        if u.is_string {
                            let found = String::from_utf8_lossy(&item[u.start..u.end]).to_string();
                            if found.as_str() == url {
                                drop = true;
                            }
                        }
                    }
                    if drop {
                        removed += 1;
                    } else {
                        kept.push(item.to_vec());
                    }
                    i += 1;
                }
                if kept.len() != elems.len() {
                    let mut new_array: Vec<u8> = Vec::new();
                    new_array.push(b'[');
                    let mut k: usize = 0;
                    while k < kept.len() {
                        if k > 0 {
                            new_array.push(b',');
                        }
                        let mut p: usize = 0;
                        while p < kept[k].len() {
                            new_array.push(kept[k][p]);
                            p += 1;
                        }
                        k += 1;
                    }
                    new_array.push(b']');
                    edits.push((row_s + m.start, row_s + m.end, new_array));
                }
            }
        }
        idx += 1;
    }
    if edits.len() == 0 {
        db.commit(&mut txn)?;
        println!("removed {} repo entries for {}", removed, url);
        return Ok(());
    }
    let n = edits.len();
    let mut order: Vec<usize> = Vec::new();
    let mut oi: usize = 0;
    while oi < n {
        order.push(oi);
        oi += 1;
    }
    let mut a: usize = 0;
    while a < n {
        let mut b: usize = 0;
        while b + 1 < n - a {
            let x = order[b];
            let y = order[b + 1];
            if edits[x].0 > edits[y].0 {
                order[b] = y;
                order[b + 1] = x;
            }
            b += 1;
        }
        a += 1;
    }
    let mut ordered: Vec<(usize, usize, Vec<u8>)> = Vec::new();
    let mut q: usize = 0;
    while q < n {
        let ix = order[q];
        ordered.push((edits[ix].0, edits[ix].1, edits[ix].2.as_slice().to_vec()));
        q += 1;
    }
    let mut updated = apply_edits(&json, &ordered);
    db.import_settings_json(&txn, &mut updated)?;
    db.commit(&mut txn)?;
    println!("removed {} repo entries for {}", removed, url);
    Ok(())
}
