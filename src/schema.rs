//! Embedded isar schema and property-index lookup derived from it.

use anyhow::{Context, Result, anyhow};
use serde_json::Value;

/// Schema JSON handed to `isar_instance_create` (generated from the app models).
pub const SCHEMA_JSON: &str = include_str!("../schema.json");

/// Collection ids from the generated Mangayomi schema (`*.g.dart`).
pub const SOURCES_ID: u64 = 897_746_782_445_124_704;
pub const SETTINGS_ID: u64 = (-8_656_046_621_518_759_136_i64).cast_unsigned();

/// Property metadata of the collections the CLI reads by offset.
pub struct SchemaInfo {
    sources_props: Vec<String>,
}

impl SchemaInfo {
    /// Parses the embedded schema JSON into property-name tables.
    pub fn load() -> Result<Self> {
        let entries: Vec<Value> =
            serde_json::from_str(SCHEMA_JSON).context("invalid embedded schema.json")?;
        let sources = collection(&entries, "Sources")?;
        Ok(Self {
            sources_props: prop_names(sources)?,
        })
    }

    /// Number of `Sources` properties (ids are positional in schema order).
    pub fn sources_property_count(&self) -> usize {
        self.sources_props.len()
    }

    /// Property id of a `Sources` field in the embedded schema.
    pub fn source_prop(&self, name: &str) -> Result<usize> {
        self.sources_props
            .iter()
            .position(|p| p == name)
            .ok_or_else(|| anyhow!("Sources has no property `{name}` in embedded schema"))
    }
}

fn collection<'a>(entries: &'a [Value], name: &str) -> Result<&'a Value> {
    entries
        .iter()
        .find(|e| e.get("name").and_then(Value::as_str) == Some(name))
        .ok_or_else(|| anyhow!("collection `{name}` missing from embedded schema"))
}

fn prop_names(schema: &Value) -> Result<Vec<String>> {
    let props = schema
        .get("properties")
        .and_then(Value::as_array)
        .ok_or_else(|| anyhow!("schema entry has no properties array"))?;
    props
        .iter()
        .map(|p| {
            p.get("name")
                .and_then(Value::as_str)
                .map(str::to_owned)
                .ok_or_else(|| anyhow!("property without name in schema"))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::SchemaInfo;

    #[test]
    fn source_property_ids_match_generated_schema() {
        let info = SchemaInfo::load().unwrap();
        assert_eq!(info.sources_property_count(), 37);
        assert_eq!(info.source_prop("isAdded").unwrap(), 11);
        assert_eq!(info.source_prop("isLocal").unwrap(), 13);
        assert_eq!(info.source_prop("itemType").unwrap(), 19);
        assert_eq!(info.source_prop("lang").unwrap(), 20);
        assert_eq!(info.source_prop("name").unwrap(), 22);
        assert_eq!(info.source_prop("version").unwrap(), 35);
        assert_eq!(info.source_prop("sourceCode").unwrap(), 27);
    }

    #[test]
    fn unknown_property_is_an_error() {
        let info = SchemaInfo::load().unwrap();
        assert!(info.source_prop("noSuchField").is_err());
    }
}
