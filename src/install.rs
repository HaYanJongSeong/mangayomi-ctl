//! Backup JSON merge: extensions into `Sources`, repositories into `Settings`.

use std::collections::HashSet;

use anyhow::{Context, Result, anyhow, bail};
use serde_json::{Value, json};

use crate::db::{Db, Txn};
use crate::object::Obj;

const CHUNK_SIZE: usize = 64;
const REPO_KEYS: [&str; 3] = [
    "mangaExtensionsRepo",
    "animeExtensionsRepo",
    "novelExtensionsRepo",
];

/// Counts of one install run.
#[derive(Debug)]
pub struct InstallReport {
    pub requested: usize,
    pub skipped_existing: usize,
    pub skipped_duplicate: usize,
    pub installed: usize,
    pub repos_added: [usize; 3],
    pub repos_total: [usize; 3],
}

/// Merges the backup payload into the DB inside one write transaction.
///
/// Extensions whose id is already present with `isAdded == true` are skipped;
/// repositories already listed by `jsonUrl` are not duplicated.
pub fn install(db: &Db, payload: &Value) -> Result<InstallReport> {
    let extensions = parse_extensions(payload)?;
    let requested = extensions.len();
    let txn = db.begin(true)?;
    let added_ids = existing_added_ids(db, &txn)?;
    let (settings_update, repos_added, repos_total) = merge_repos(db, &txn, payload)?;

    let mut seen = HashSet::new();
    let mut skipped_existing = 0usize;
    let mut skipped_duplicate = 0usize;
    let mut candidates = Vec::new();
    for (id, value) in extensions {
        if added_ids.contains(&id) {
            skipped_existing += 1;
        } else if seen.insert(id) {
            candidates.push(value);
        } else {
            skipped_duplicate += 1;
        }
    }
    let installed = candidates.len();

    for chunk in candidates.chunks(CHUNK_SIZE) {
        let bytes = serde_json::to_vec(&Value::Array(chunk.to_vec()))
            .context("cannot serialize extension chunk")?;
        db.import_json(&txn, &db.sources, "id", &bytes)
            .context("importing extensions failed")?;
    }
    if let Some(rows) = settings_update {
        let bytes =
            serde_json::to_vec(&Value::Array(rows)).context("cannot serialize settings update")?;
        db.import_json(&txn, &db.settings, "id", &bytes)
            .context("updating extension repositories failed")?;
    }
    txn.commit()?;

    Ok(InstallReport {
        requested,
        skipped_existing,
        skipped_duplicate,
        installed,
        repos_added,
        repos_total,
    })
}

fn parse_extensions(payload: &Value) -> Result<Vec<(i64, Value)>> {
    let list = payload
        .get("extensions")
        .and_then(Value::as_array)
        .ok_or_else(|| anyhow!("backup JSON has no `extensions` array"))?;
    list.iter()
        .enumerate()
        .map(|(i, entry)| {
            let id = entry
                .get("id")
                .and_then(Value::as_i64)
                .ok_or_else(|| anyhow!("extensions[{i}] has no numeric `id`"))?;
            if entry.get("name").and_then(Value::as_str).is_none() {
                bail!("extensions[{i}] has no string `name`");
            }
            Ok((id, entry.clone()))
        })
        .collect()
}

fn existing_added_ids(db: &Db, txn: &Txn<'_>) -> Result<HashSet<i64>> {
    let prop = db.schema.source_prop("isAdded")?;
    let rows = db.find_all(txn, &db.sources)?;
    let offsets = db.sources.offsets();
    Ok(rows
        .into_iter()
        .filter(|(_, bytes)| Obj::new(bytes).bool(offsets, prop) == Some(true))
        .map(|(id, _)| id)
        .collect())
}

type RepoMerge = (Option<Vec<Value>>, [usize; 3], [usize; 3]);

fn merge_repos(db: &Db, txn: &Txn<'_>, payload: &Value) -> Result<RepoMerge> {
    let raw = db.export_json(txn, &db.settings, "id")?;
    let mut rows: Vec<Value> =
        serde_json::from_slice(&raw).context("settings export is not valid JSON")?;
    let Some(settings) = rows
        .iter_mut()
        .find(|row| row.get("id").and_then(Value::as_i64) == Some(227))
    else {
        bail!("settings row 227 not found");
    };
    let incoming_root = payload.get("extension_repositories");
    let mut added = [0usize; 3];
    let mut total = [0usize; 3];
    for (index, key) in REPO_KEYS.iter().enumerate() {
        let list = repo_list(settings, key)?;
        let mut known: HashSet<String> = list
            .iter()
            .filter_map(|repo| {
                repo.get("jsonUrl")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
            })
            .collect();
        let incoming = incoming_root
            .and_then(|root| root.get(*key))
            .and_then(Value::as_array);
        if let Some(items) = incoming {
            for repo in items {
                let Some(url) = repo.get("jsonUrl").and_then(Value::as_str) else {
                    continue;
                };
                if !known.insert(url.to_owned()) {
                    continue;
                }
                list.push(repo.clone());
                added[index] += 1;
            }
        }
        total[index] = list.len();
    }
    let changed = added.iter().any(|count| *count > 0);
    Ok((changed.then_some(rows), added, total))
}

fn repo_list<'a>(settings: &'a mut Value, key: &str) -> Result<&'a mut Vec<Value>> {
    let object = settings
        .as_object_mut()
        .ok_or_else(|| anyhow!("settings row is not an object"))?;
    let slot = object.entry(key.to_owned()).or_insert_with(|| json!([]));
    if slot.is_null() {
        *slot = json!([]);
    }
    slot.as_array_mut()
        .ok_or_else(|| anyhow!("settings.{key} is not an array"))
}

#[cfg(test)]
mod tests {
    use super::parse_extensions;
    use serde_json::json;

    #[test]
    fn parses_extensions_with_ids() {
        let payload = json!({"extensions": [{"id": 7, "name": "A"}, {"id": 9, "name": "B"}]});
        let parsed = parse_extensions(&payload).unwrap();
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].0, 7);
    }

    #[test]
    fn rejects_extension_without_numeric_id() {
        let payload = json!({"extensions": [{"name": "A"}]});
        assert!(parse_extensions(&payload).is_err());
    }

    #[test]
    fn rejects_payload_without_extensions() {
        let payload = json!({"version": 1});
        assert!(parse_extensions(&payload).is_err());
    }
}
