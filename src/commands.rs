//! Implementations of the mgctl subcommands.

use std::path::Path;

use anyhow::{Context, Result, anyhow};
use serde_json::Value;

use crate::db::{Db, Txn};
use crate::install;
use crate::object::Obj;

const SETTINGS_ROW_ID: i64 = 227;
const ITEM_TYPES: [&str; 3] = ["manga", "anime", "novel"];
const REPO_KEYS: [(&str, &str); 3] = [
    ("manga", "mangaExtensionsRepo"),
    ("anime", "animeExtensionsRepo"),
    ("novel", "novelExtensionsRepo"),
];

struct SourceProps {
    name: usize,
    lang: usize,
    version: usize,
    is_added: usize,
    item_type: usize,
}

impl SourceProps {
    fn load(db: &Db) -> Result<Self> {
        Ok(Self {
            name: db.schema.source_prop("name")?,
            lang: db.schema.source_prop("lang")?,
            version: db.schema.source_prop("version")?,
            is_added: db.schema.source_prop("isAdded")?,
            item_type: db.schema.source_prop("itemType")?,
        })
    }
}

/// Prints the database summary.
pub fn status(db: &Db) -> Result<()> {
    let txn = db.begin(false)?;
    let total = db.count(&txn, &db.sources)?;
    let props = SourceProps::load(db)?;
    let offsets = db.sources.offsets();
    let added = db
        .find_all(&txn, &db.sources)?
        .iter()
        .filter(|(_, bytes)| Obj::new(bytes).bool(offsets, props.is_added) == Some(true))
        .count();
    let settings = settings_rows(db, &txn)?;
    txn.commit()?;

    println!(
        "isar: {} (libmdbx {})",
        db.sys().version_text(),
        db.sys().mdbx_version_text()
    );
    println!("sources: total={total} added={added}");
    if let Some(row) = settings.first() {
        let id = row
            .get("id")
            .and_then(Value::as_i64)
            .map_or_else(|| "?".to_owned(), |v| v.to_string());
        let nsfw = row
            .get("showNSFW")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        println!("settings: id={id} showNSFW={nsfw}");
        println!(
            "repos: manga={} anime={} novel={}",
            repo_len(row, "mangaExtensionsRepo"),
            repo_len(row, "animeExtensionsRepo"),
            repo_len(row, "novelExtensionsRepo")
        );
    } else {
        println!("settings: none");
    }
    Ok(())
}

/// Writes `settings.showNSFW` and reports the previous value.
pub fn set_nsfw(db: &Db, on: bool) -> Result<()> {
    let txn = db.begin(true)?;
    let mut rows = settings_rows(db, &txn)?;
    let row = rows
        .iter_mut()
        .find(|row| row.get("id").and_then(Value::as_i64) == Some(SETTINGS_ROW_ID))
        .ok_or_else(|| anyhow!("settings row {SETTINGS_ROW_ID} not found"))?;
    let object = row
        .as_object_mut()
        .ok_or_else(|| anyhow!("settings row is not an object"))?;
    let old = object.get("showNSFW").and_then(Value::as_bool);
    object.insert("showNSFW".to_owned(), Value::Bool(on));
    let bytes = serde_json::to_vec(&Value::Array(rows))?;
    db.import_json(&txn, &db.settings, "id", &bytes)
        .context("writing settings failed")?;
    txn.commit()?;
    let old_text = old.map_or_else(|| "unknown".to_owned(), |v| v.to_string());
    println!("showNSFW: {old_text} -> {on}");
    Ok(())
}

/// Lists the three extension repository lists from settings.
pub fn repos(db: &Db) -> Result<()> {
    let txn = db.begin(false)?;
    let rows = settings_rows(db, &txn)?;
    txn.commit()?;
    let row = rows
        .first()
        .ok_or_else(|| anyhow!("settings row not found"))?;
    for (label, key) in REPO_KEYS {
        println!("{label}:");
        let empty = Vec::new();
        let list = row.get(key).and_then(Value::as_array).unwrap_or(&empty);
        for repo in list {
            let name = repo.get("name").and_then(Value::as_str).unwrap_or("?");
            let url = repo.get("jsonUrl").and_then(Value::as_str).unwrap_or("?");
            let hidden = repo.get("hidden").and_then(Value::as_bool).unwrap_or(false);
            println!("  {name} | {url} | hidden={hidden}");
        }
    }
    Ok(())
}

/// Searches sources whose name contains `query` (case-insensitive).
pub fn search(db: &Db, query: &str, limit: usize) -> Result<()> {
    let txn = db.begin(false)?;
    let props = SourceProps::load(db)?;
    let rows = db.find_all(&txn, &db.sources)?;
    txn.commit()?;
    let needle = query.to_lowercase();
    let offsets = db.sources.offsets();
    let mut shown = 0usize;
    for (id, bytes) in rows {
        let object = Obj::new(&bytes);
        let name = object.string(offsets, props.name).unwrap_or_default();
        if !name.to_lowercase().contains(&needle) {
            continue;
        }
        let lang = object.string(offsets, props.lang).unwrap_or_default();
        let version = object.string(offsets, props.version).unwrap_or_default();
        let added = object.bool(offsets, props.is_added) == Some(true);
        let item_type = object
            .byte(offsets, props.item_type)
            .and_then(|i| ITEM_TYPES.get(usize::from(i)))
            .copied()
            .unwrap_or("?");
        println!("{id} | {name} | {lang} | v{version} | added={added} | {item_type}");
        shown += 1;
        if shown >= limit {
            break;
        }
    }
    Ok(())
}

/// Runs isar's integrity verification.
pub fn verify(db: &Db) -> Result<()> {
    let txn = db.begin(false)?;
    db.verify(&txn)?;
    txn.commit()?;
    println!("verify: ok");
    Ok(())
}

/// Installs extensions and repositories from a parsed backup JSON.
pub fn install(db: &Db, payload: &Value, backup_path: &Path) -> Result<()> {
    let report = install::install(db, payload).with_context(|| {
        format!(
            "install failed and was rolled back; backup kept at {}",
            backup_path.display()
        )
    })?;
    let [manga_added, anime_added, novel_added] = report.repos_added;
    let [manga_total, anime_total, novel_total] = report.repos_total;
    println!(
        "installed {} extensions (requested {}, already added {}, duplicate ids {})",
        report.installed, report.requested, report.skipped_existing, report.skipped_duplicate
    );
    println!("repos added: manga={manga_added} anime={anime_added} novel={novel_added}");
    println!("repos total: manga={manga_total} anime={anime_total} novel={novel_total}");
    Ok(())
}

fn settings_rows(db: &Db, txn: &Txn<'_>) -> Result<Vec<Value>> {
    let raw = db.export_json(txn, &db.settings, "id")?;
    serde_json::from_slice(&raw).context("settings export is not valid JSON")
}

fn repo_len(row: &Value, key: &str) -> usize {
    row.get(key).and_then(Value::as_array).map_or(0, Vec::len)
}
