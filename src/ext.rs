//! Extension JS header parsing and local extension registration/removal.

use std::collections::HashSet;
use std::fs;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, anyhow, bail};
use serde_json::{Value, json};

use crate::Kind;
use crate::db::Db;
use crate::object::Obj;

const SOURCE_CODE_LANGUAGE_JAVASCRIPT: u8 = 1;
const APP_MIN_VER_REQ: &str = "0.5.0";

/// Values parsed leniently from the first `mangayomiSources` object.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct ParsedExtension {
    pub name: Option<String>,
    pub lang: Option<String>,
    pub base_url: Option<String>,
    pub api_url: Option<String>,
    pub icon_url: Option<String>,
    pub type_source: Option<String>,
    pub item_type: Option<i64>,
    pub version: Option<String>,
    pub pkg_path: Option<String>,
    pub notes: Option<String>,
}

/// CLI overrides for `add-ext`.
pub struct AddExtOptions {
    pub name: Option<String>,
    pub lang: Option<String>,
    pub kind: Option<Kind>,
    pub base_url: Option<String>,
    pub icon_url: Option<String>,
    pub nsfw: bool,
    pub force: bool,
}

struct SourceRecord {
    id: i64,
    name: String,
    lang: String,
    base_url: String,
    api_url: String,
    icon_url: String,
    type_source: String,
    kind: Kind,
    version: String,
    notes: String,
    source_code: String,
    nsfw: bool,
    updated_at: i64,
}

struct SourceProps {
    name: usize,
    lang: usize,
    base_url: usize,
    is_added: usize,
    is_local: usize,
}

impl SourceProps {
    fn load(db: &Db) -> Result<Self> {
        Ok(Self {
            name: db.schema.source_prop("name")?,
            lang: db.schema.source_prop("lang")?,
            base_url: db.schema.source_prop("baseUrl")?,
            is_added: db.schema.source_prop("isAdded")?,
            is_local: db.schema.source_prop("isLocal")?,
        })
    }
}

/// Parses the first `const mangayomiSources = [{...}]` entry leniently.
pub fn parse_js(text: &str) -> Result<ParsedExtension> {
    let bytes = text.as_bytes();
    let anchor = find_bytes(bytes, 0, b"mangayomiSources")
        .ok_or_else(|| anyhow!("no `mangayomiSources` array found"))?;
    let open = find_byte(bytes, anchor + "mangayomiSources".len(), b'[')
        .ok_or_else(|| anyhow!("`mangayomiSources` is not followed by an array"))?;
    let close = matching_delim(bytes, open, b'[', b']')
        .ok_or_else(|| anyhow!("unterminated `mangayomiSources` array"))?;
    let obj_open = find_byte_range(bytes, open + 1, close, b'{')
        .ok_or_else(|| anyhow!("`mangayomiSources` has no object entry"))?;
    let obj_close = matching_delim(bytes, obj_open, b'{', b'}')
        .ok_or_else(|| anyhow!("unterminated mangayomiSources entry"))?;
    parse_source_object(&bytes[obj_open..=obj_close])
}

fn parse_source_object(buf: &[u8]) -> Result<ParsedExtension> {
    let mut parsed = ParsedExtension::default();
    let mut i = 1usize;
    loop {
        i = skip_ws(buf, i);
        if i >= buf.len() {
            bail!("unterminated extension object");
        }
        if buf[i] == b'}' {
            break;
        }
        if buf[i] == b',' {
            i += 1;
            continue;
        }
        let (key, next) = parse_key(buf, i)?;
        i = skip_ws(buf, next);
        if i >= buf.len() || buf[i] != b':' {
            bail!("missing `:` after `{key}`");
        }
        i = skip_ws(buf, i + 1);
        if i >= buf.len() {
            bail!("missing value for `{key}`");
        }
        let c = buf[i];
        if c == b'"' || c == b'\'' || c == b'`' {
            let (value, next) = parse_js_string(buf, i)?;
            assign_string(&mut parsed, &key, value);
            i = next;
        } else if c == b'[' || c == b'{' {
            let (lo, hi) = if c == b'[' {
                (b'[', b']')
            } else {
                (b'{', b'}')
            };
            let close = matching_delim(buf, i, lo, hi)
                .ok_or_else(|| anyhow!("unterminated `{key}` value"))?;
            i = close + 1;
        } else {
            let start = i;
            while i < buf.len() {
                let b = buf[i];
                if b == b',' || b == b'}' || b == b'\n' || b == b'\r' {
                    break;
                }
                i += 1;
            }
            let raw = String::from_utf8_lossy(&buf[start..i]).into_owned();
            if key == "itemType" {
                parsed.item_type = raw.trim().parse::<i64>().ok();
            }
        }
        i = skip_ws(buf, i);
        if i < buf.len() && buf[i] == b',' {
            i += 1;
        }
    }
    Ok(parsed)
}

fn assign_string(parsed: &mut ParsedExtension, key: &str, value: String) {
    match key {
        "name" => parsed.name = Some(value),
        "lang" => parsed.lang = Some(value),
        "baseUrl" => parsed.base_url = Some(value),
        "apiUrl" => parsed.api_url = Some(value),
        "iconUrl" => parsed.icon_url = Some(value),
        "typeSource" => parsed.type_source = Some(value),
        "version" => parsed.version = Some(value),
        "pkgPath" => parsed.pkg_path = Some(value),
        "notes" => parsed.notes = Some(value),
        _ => {}
    }
}

fn parse_key(buf: &[u8], i: usize) -> Result<(String, usize)> {
    if i >= buf.len() {
        bail!("unexpected end of extension object");
    }
    let c = buf[i];
    if c == b'"' || c == b'\'' {
        return parse_js_string(buf, i);
    }
    let mut end = i;
    while end < buf.len() {
        let b = buf[end];
        if b == b':' || b.is_ascii_whitespace() {
            break;
        }
        end += 1;
    }
    if end == i {
        bail!("empty key in extension object");
    }
    let key = String::from_utf8_lossy(&buf[i..end]).into_owned();
    Ok((key, end))
}

fn parse_js_string(buf: &[u8], quote: usize) -> Result<(String, usize)> {
    let q = buf[quote];
    let mut out: Vec<u8> = Vec::new();
    let mut i = quote + 1;
    while i < buf.len() {
        let c = buf[i];
        if c == q {
            return Ok((String::from_utf8_lossy(&out).into_owned(), i + 1));
        }
        if c != b'\\' {
            out.push(c);
            i += 1;
            continue;
        }
        i += 1;
        if i >= buf.len() {
            bail!("unterminated escape in string literal");
        }
        let esc = buf[i];
        match esc {
            b'n' => {
                out.push(b'\n');
                i += 1;
            }
            b'r' => {
                out.push(b'\r');
                i += 1;
            }
            b't' => {
                out.push(b'\t');
                i += 1;
            }
            b'b' => {
                out.push(0x08);
                i += 1;
            }
            b'f' => {
                out.push(0x0c);
                i += 1;
            }
            b'v' => {
                out.push(0x0b);
                i += 1;
            }
            b'0' => {
                out.push(0);
                i += 1;
            }
            b'x' => {
                let code = hex_value(buf, i + 1, 2)?;
                push_code_point(&mut out, code);
                i += 3;
            }
            b'u' => {
                if buf.get(i + 1) == Some(&b'{') {
                    let end = find_byte(buf, i + 2, b'}')
                        .ok_or_else(|| anyhow!("unterminated `\\u{{...}}` escape"))?;
                    let digits = String::from_utf8_lossy(&buf[i + 2..end]);
                    let code = u32::from_str_radix(digits.trim(), 16)
                        .map_err(|_| anyhow!("invalid `\\u{{...}}` escape"))?;
                    push_code_point(&mut out, code);
                    i = end + 1;
                } else if buf.get(i + 5) == Some(&b'\\') && buf.get(i + 6) == Some(&b'u') {
                    let code = hex_value(buf, i + 1, 4)?;
                    if (0xD800..=0xDBFF).contains(&code) {
                        let low = hex_value(buf, i + 7, 4)?;
                        if (0xDC00..=0xDFFF).contains(&low) {
                            let combined = 0x10000 + ((code - 0xD800) << 10) + (low - 0xDC00);
                            push_code_point(&mut out, combined);
                            i += 11;
                        } else {
                            push_code_point(&mut out, code);
                            i += 5;
                        }
                    } else {
                        push_code_point(&mut out, code);
                        i += 5;
                    }
                } else {
                    let code = hex_value(buf, i + 1, 4)?;
                    push_code_point(&mut out, code);
                    i += 5;
                }
            }
            b'\n' => i += 1,
            _ => {
                out.push(esc);
                i += 1;
            }
        }
    }
    bail!("unterminated string literal in extension header");
}

fn hex_value(buf: &[u8], from: usize, len: usize) -> Result<u32> {
    let end = from
        .checked_add(len)
        .ok_or_else(|| anyhow!("hex escape overflow"))?;
    let slice = buf
        .get(from..end)
        .ok_or_else(|| anyhow!("short hex escape in string literal"))?;
    let text = String::from_utf8_lossy(slice);
    u32::from_str_radix(text.as_ref(), 16)
        .map_err(|_| anyhow!("invalid hex escape in string literal"))
}

fn push_code_point(out: &mut Vec<u8>, code: u32) {
    if let Some(ch) = char::from_u32(code) {
        let mut buf = [0u8; 4];
        out.extend_from_slice(ch.encode_utf8(&mut buf).as_bytes());
    }
}

fn skip_ws(buf: &[u8], mut i: usize) -> usize {
    loop {
        while i < buf.len() && matches!(buf[i], b' ' | b'\t' | b'\r' | b'\n') {
            i += 1;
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
            i = (i + 2).min(buf.len());
            continue;
        }
        break;
    }
    i
}

fn skip_js_string(buf: &[u8], quote: usize) -> Option<usize> {
    let q = buf[quote];
    let mut i = quote + 1;
    while i < buf.len() {
        let c = buf[i];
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

fn matching_delim(buf: &[u8], open: usize, lo: u8, hi: u8) -> Option<usize> {
    let mut depth = 0usize;
    let mut i = open;
    while i < buf.len() {
        let c = buf[i];
        if c == b'"' || c == b'\'' || c == b'`' {
            i = skip_js_string(buf, i)?;
            continue;
        }
        if c == lo {
            depth += 1;
        } else if c == hi {
            depth = depth.checked_sub(1)?;
            if depth == 0 {
                return Some(i);
            }
        }
        i += 1;
    }
    None
}

fn find_bytes(buf: &[u8], from: usize, needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || from >= buf.len() {
        return None;
    }
    let mut i = from;
    while i + needle.len() <= buf.len() {
        if &buf[i..i + needle.len()] == needle {
            return Some(i);
        }
        i += 1;
    }
    None
}

fn find_byte(buf: &[u8], from: usize, byte: u8) -> Option<usize> {
    find_byte_range(buf, from, buf.len(), byte)
}

fn find_byte_range(buf: &[u8], from: usize, to: usize, byte: u8) -> Option<usize> {
    let mut i = from;
    let end = to.min(buf.len());
    while i < end {
        if buf[i] == byte {
            return Some(i);
        }
        i += 1;
    }
    None
}

/// FNV-1a 32-bit over `name`, NUL, `baseUrl`, masked to a positive 31-bit id.
pub fn hash_source_id(name: &str, base_url: &str) -> i64 {
    let mut hash: u32 = 0x811c_9dc5;
    hash = fnv1a32_update(hash, name.as_bytes());
    hash = fnv1a32_update(hash, &[0]);
    hash = fnv1a32_update(hash, base_url.as_bytes());
    let masked = hash & 0x7fff_ffff;
    i64::from(if masked == 0 { 1 } else { masked })
}

fn fnv1a32_update(mut hash: u32, bytes: &[u8]) -> u32 {
    for byte in bytes {
        hash ^= u32::from(*byte);
        hash = hash.wrapping_mul(0x0100_0193);
    }
    hash
}

fn now_millis() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| {
            i64::try_from(elapsed.as_millis()).unwrap_or(i64::MAX)
        })
}

fn fresh_id(name: &str, base_url: &str, taken: &HashSet<i64>) -> i64 {
    let mut id = hash_source_id(name, base_url);
    while taken.contains(&id) {
        id = id % 0x7fff_ffff + 1;
    }
    id
}

fn source_json(record: &SourceRecord) -> Value {
    json!({
        "id": record.id,
        "name": &record.name,
        "baseUrl": &record.base_url,
        "lang": &record.lang,
        "typeSource": &record.type_source,
        "iconUrl": &record.icon_url,
        "dateFormat": "",
        "dateFormatLocale": "",
        "isNsfw": record.nsfw,
        "hasCloudflare": false,
        "sourceCodeUrl": &record.base_url,
        "apiUrl": &record.api_url,
        "version": &record.version,
        "isManga": record.kind == Kind::Manga,
        "itemType": record.kind.index(),
        "isFullData": false,
        "appMinVerReq": APP_MIN_VER_REQ,
        "additionalParams": "",
        "sourceCodeLanguage": SOURCE_CODE_LANGUAGE_JAVASCRIPT,
        "notes": &record.notes,
        "isActive": true,
        "isAdded": true,
        "isPinned": false,
        "lastUsed": false,
        "versionLast": &record.version,
        "isObsolete": false,
        "isLocal": true,
        "sourceCode": &record.source_code,
        "headers": "",
        "updatedAt": record.updated_at,
        "supportLatest": true
    })
}

/// Refuses to overwrite a non-local (official/repository) source unless forced.
fn guard_non_local(
    existing: Option<(i64, bool)>,
    force: bool,
    name: &str,
    lang: &str,
) -> Result<()> {
    if let Some((id, false)) = existing {
        if !force {
            bail!(
                "refusing to overwrite non-local source {id} `{name}` ({lang}): isLocal=false; pass --force to override an official/repository source"
            );
        }
    }
    Ok(())
}

/// Registers or updates a local JavaScript extension from `file`.
pub fn add_ext(db: &Db, file: &Path, options: &AddExtOptions) -> Result<()> {
    let text = fs::read_to_string(file)
        .with_context(|| format!("cannot read extension file {}", file.display()))?;
    let parsed = parse_js(&text)
        .with_context(|| format!("cannot parse extension header in {}", file.display()))?;
    let _pkg_path = parsed.pkg_path.as_deref().unwrap_or("");
    let name = options
        .name
        .clone()
        .filter(|value| !value.trim().is_empty())
        .or_else(|| parsed.name.clone().filter(|value| !value.trim().is_empty()))
        .ok_or_else(|| anyhow!("extension name is missing (use --name)"))?;
    let lang = options
        .lang
        .clone()
        .filter(|value| !value.is_empty())
        .or_else(|| parsed.lang.clone().filter(|value| !value.is_empty()))
        .unwrap_or_else(|| "ko".to_owned());
    let kind = options
        .kind
        .or_else(|| parsed.item_type.and_then(Kind::from_item_type))
        .unwrap_or(Kind::Manga);
    let base_url = options
        .base_url
        .clone()
        .or(parsed.base_url)
        .unwrap_or_default();
    let icon_url = options
        .icon_url
        .clone()
        .or(parsed.icon_url)
        .unwrap_or_default();
    let api_url = parsed.api_url.unwrap_or_default();
    let type_source = parsed.type_source.unwrap_or_default();
    let version = parsed
        .version
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "0.0.1".to_owned());
    let notes = parsed.notes.unwrap_or_default();
    let updated_at = now_millis();

    let props = SourceProps::load(db)?;
    let txn = db.begin(true)?;
    let rows = db.find_all(&txn, &db.sources)?;
    let offsets = db.sources.offsets();
    let mut taken = HashSet::new();
    let mut by_base: Option<(i64, bool)> = None;
    let mut by_lang: Option<(i64, bool)> = None;
    for (row_id, bytes) in &rows {
        taken.insert(*row_id);
        let object = Obj::new(bytes);
        let Some(existing_name) = object.string(offsets, props.name) else {
            continue;
        };
        if existing_name != name {
            continue;
        }
        let existing_base = object.string(offsets, props.base_url).unwrap_or_default();
        let existing_lang = object.string(offsets, props.lang).unwrap_or_default();
        let is_local = object.bool(offsets, props.is_local) == Some(true);
        if by_base.is_none() && existing_base == base_url {
            by_base = Some((*row_id, is_local));
        }
        if by_lang.is_none() && existing_lang == lang {
            by_lang = Some((*row_id, is_local));
        }
    }
    let existing = by_base.or(by_lang);
    guard_non_local(existing, options.force, &name, &lang)?;
    let updated = existing.is_some();
    let id = existing.map_or_else(|| fresh_id(&name, &base_url, &taken), |(row_id, _)| row_id);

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
        nsfw: options.nsfw,
        updated_at,
    };
    let payload = serde_json::to_vec(&Value::Array(vec![source_json(&record)]))
        .context("cannot serialize extension payload")?;
    db.import_json(&txn, &db.sources, "id", &payload)
        .context("importing extension failed")?;
    txn.commit()?;
    if updated {
        println!(
            "updated extension {id} | {name} | {lang} | {} | v{version}",
            kind.label()
        );
    } else {
        println!(
            "added extension {id} | {name} | {lang} | {} | v{version}",
            kind.label()
        );
    }
    Ok(())
}

/// Deletes sources by exact numeric id or case-insensitive name substring.
pub fn rm_ext(db: &Db, target: &str) -> Result<()> {
    let props = SourceProps::load(db)?;
    let txn = db.begin(true)?;
    let rows = db.find_all(&txn, &db.sources)?;
    let offsets = db.sources.offsets();
    let numeric_id = target.trim().parse::<i64>().ok();
    let needle = target.to_lowercase();
    let mut matches: Vec<(i64, String, bool)> = Vec::new();
    for (row_id, bytes) in &rows {
        let object = Obj::new(bytes);
        let name = object.string(offsets, props.name).unwrap_or_default();
        let hit = match numeric_id {
            Some(id) => *row_id == id,
            None => !needle.is_empty() && name.to_lowercase().contains(&needle),
        };
        if hit {
            let added = object.bool(offsets, props.is_added) == Some(true);
            matches.push((*row_id, name, added));
        }
    }
    if matches.is_empty() {
        bail!("no source matched `{target}`");
    }
    let ids: Vec<i64> = matches.iter().map(|(id, _, _)| *id).collect();
    let deleted = db.delete_ids(&txn, &db.sources, &ids)?;
    if usize::try_from(deleted).unwrap_or(usize::MAX) != ids.len() {
        bail!(
            "expected to delete {} sources, isar deleted {deleted}",
            ids.len()
        );
    }
    txn.commit()?;
    for (row_id, name, added) in &matches {
        println!("removed source {row_id} | {name} | added={added}");
    }
    println!("removed {} source(s)", matches.len());
    Ok(())
}

/// Deletes added sources listed in `payload` whose lang differs from `keep`.
pub fn cleanup_lang(db: &Db, payload: &Value, keep: &str) -> Result<usize> {
    let ids = extension_ids(payload)?;
    let keep_lower = keep.to_lowercase();
    let props = SourceProps::load(db)?;
    let txn = db.begin(true)?;
    let rows = db.find_all(&txn, &db.sources)?;
    let offsets = db.sources.offsets();
    let mut doomed = Vec::new();
    for (row_id, bytes) in &rows {
        if !ids.contains(row_id) {
            continue;
        }
        let object = Obj::new(bytes);
        if object.bool(offsets, props.is_added) != Some(true) {
            continue;
        }
        let lang = object.string(offsets, props.lang).unwrap_or_default();
        if !lang.to_lowercase().starts_with(&keep_lower) {
            doomed.push(*row_id);
        }
    }
    let deleted = db.delete_ids(&txn, &db.sources, &doomed)?;
    txn.commit()?;
    println!("deleted {deleted} non-{keep} extensions");
    Ok(usize::try_from(deleted).unwrap_or(usize::MAX))
}

fn extension_ids(payload: &Value) -> Result<HashSet<i64>> {
    let list = payload
        .get("extensions")
        .and_then(Value::as_array)
        .ok_or_else(|| anyhow!("backup JSON has no `extensions` array"))?;
    let mut ids = HashSet::new();
    for (index, entry) in list.iter().enumerate() {
        let id = entry
            .get("id")
            .and_then(Value::as_i64)
            .ok_or_else(|| anyhow!("extensions[{index}] has no numeric `id`"))?;
        ids.insert(id);
    }
    Ok(ids)
}

#[cfg(test)]
mod tests {
    use super::{
        ParsedExtension, SourceRecord, extension_ids, guard_non_local, hash_source_id, parse_js,
        parse_source_object, source_json,
    };
    use crate::Kind;
    use serde_json::json;

    const SAMPLE: &str = r#"
const mangayomiSources = [
  {
    // comment between entries
    "name": "테스트 (Test)",
    "lang": "ko",
    'baseUrl': 'https://example.net',
    "apiUrl": "",
    "iconUrl": "https://example.net/favicon.png",
    "typeSource": "single",
    "itemType": 1,
    "version": "1.2.3",
    "pkgPath": "manga/src/ko/Test.js",
    "notes": "line1\n\"quoted\" \\ end"
  }
];
class DefaultExtension extends MProvider {}
"#;

    #[test]
    fn parses_mangayomi_sources_header() {
        let parsed = parse_js(SAMPLE).unwrap();
        assert_eq!(
            parsed,
            ParsedExtension {
                name: Some("테스트 (Test)".to_owned()),
                lang: Some("ko".to_owned()),
                base_url: Some("https://example.net".to_owned()),
                api_url: Some(String::new()),
                icon_url: Some("https://example.net/favicon.png".to_owned()),
                type_source: Some("single".to_owned()),
                item_type: Some(1),
                version: Some("1.2.3".to_owned()),
                pkg_path: Some("manga/src/ko/Test.js".to_owned()),
                notes: Some("line1\n\"quoted\" \\ end".to_owned()),
            }
        );
    }

    #[test]
    fn parses_unicode_escapes_and_quoted_keys() {
        let source =
            r#"const mangayomiSources = [{"name": "\ud55c\uae00 \u{1F600}", "itemType": 2}];"#;
        let parsed = parse_js(source).unwrap();
        assert_eq!(parsed.name.as_deref(), Some("한글 \u{1F600}"));
        assert_eq!(parsed.item_type, Some(2));
    }

    #[test]
    fn rejects_missing_or_broken_header() {
        assert!(parse_js("const otherSources = [];").is_err());
        assert!(parse_js("const mangayomiSources = [];").is_err());
        assert!(parse_js("const mangayomiSources = [{").is_err());
        assert!(parse_source_object(b"{\"name\": \"x\"").is_err());
    }

    #[test]
    fn hashes_source_id_to_positive_31_bit() {
        let first = hash_source_id("툰코 (Toonkor)", "https://020.toonkor.net");
        assert_eq!(
            first,
            hash_source_id("툰코 (Toonkor)", "https://020.toonkor.net")
        );
        assert!(first > 0 && first <= 0x7fff_ffff);
        let second = hash_source_id("툰코 (Toonkor)", "https://other.example");
        assert_ne!(first, second);
    }

    #[test]
    fn source_json_matches_dart_mgdb_fields() {
        let source = parse_js(SAMPLE).unwrap();
        let record = SourceRecord {
            id: 7,
            name: source.name.unwrap(),
            lang: source.lang.unwrap(),
            base_url: source.base_url.unwrap(),
            api_url: source.api_url.unwrap(),
            icon_url: source.icon_url.unwrap(),
            type_source: source.type_source.unwrap(),
            kind: Kind::Anime,
            version: source.version.unwrap(),
            notes: source.notes.unwrap(),
            source_code: "code".to_owned(),
            nsfw: true,
            updated_at: 123,
        };
        let value = source_json(&record);
        assert_eq!(value["id"], 7);
        assert_eq!(value["itemType"], 1);
        assert_eq!(value["isManga"], false);
        assert_eq!(value["isActive"], true);
        assert_eq!(value["isAdded"], true);
        assert_eq!(value["isLocal"], true);
        assert_eq!(value["isNsfw"], true);
        assert_eq!(value["sourceCodeLanguage"], 1);
        assert_eq!(value["appMinVerReq"], "0.5.0");
        assert_eq!(value["versionLast"], "1.2.3");
        assert_eq!(value["headers"], "");
        assert_eq!(value["supportLatest"], true);
        assert_eq!(value["sourceCodeUrl"], "https://example.net");
        assert_eq!(value["updatedAt"], 123);
        assert_eq!(value["sourceCode"], "code");
    }

    #[test]
    fn guard_refuses_non_local_without_force() {
        assert!(guard_non_local(None, false, "X", "ko").is_ok());
        assert!(guard_non_local(Some((7, true)), false, "X", "ko").is_ok());
        let err = guard_non_local(Some((9, false)), false, "MangaDex", "hr").unwrap_err();
        assert!(err.to_string().contains("isLocal=false"));
        assert!(err.to_string().contains("--force"));
        assert!(guard_non_local(Some((9, false)), true, "MangaDex", "hr").is_ok());
    }

    #[test]
    fn cleanup_rejects_json_without_extensions() {
        let payload = json!({"version": 2});
        assert!(extension_ids(&payload).is_err());
        let with_bad_id = json!({"extensions": [{"name": "A"}]});
        assert!(extension_ids(&with_bad_id).is_err());
        let good = json!({"extensions": [{"id": 7}, {"id": 9}]});
        let ids = extension_ids(&good).unwrap();
        assert!(ids.contains(&7) && ids.contains(&9));
    }
}
