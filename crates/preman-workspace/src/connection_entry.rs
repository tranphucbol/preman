//! One entry of `.postman/connections.yaml`: read by the schema of its kind, and written from what
//! the connection holds (record 137).
//!
//! A new kind adds its schema to [`schema_of`]. Everything else works on the entry's JSON shape,
//! which `preman_connection` gives each kind.

use preman_connection::{ConnectionKind, ConnectionSpec};
use preman_yaml::check::{Issue, Schema, safe_parse};
use preman_yaml::{Map, Value};

use super::js;
use super::schemas::{KAFKA_CONNECTION, REDIS_CONNECTION, SQL_CONNECTION, UNKNOWN_CONNECTION};

const KIND_KEY: &str = "kind";
const LABEL_KEY: &str = "label";

fn schema_of(kind: ConnectionKind) -> &'static Schema {
    match kind {
        ConnectionKind::Sql => &SQL_CONNECTION,
        ConnectionKind::Kafka => &KAFKA_CONNECTION,
        ConnectionKind::Redis => &REDIS_CONNECTION,
    }
}

/// What an entry holds and its label. One without a `kind` is a database.
pub(crate) fn read(entry: &Value) -> Result<(ConnectionSpec, Option<String>), Vec<Issue>> {
    let written = entry.get(KIND_KEY).and_then(Value::as_str);
    let kind = match written {
        Some(name) => ConnectionKind::of_name(name),
        None => Some(ConnectionKind::Sql),
    };
    let entry = safe_parse(kind.map_or(&UNKNOWN_CONNECTION, schema_of), entry)?;
    let label = entry
        .get(LABEL_KEY)
        .and_then(Value::as_str)
        .map(str::to_owned);
    let Some(kind) = kind else {
        let name = written.unwrap_or_default().to_owned();
        return Ok((ConnectionSpec::Unknown { name }, label));
    };
    let mut json = entry.to_json(&js::number);
    json[KIND_KEY] = kind.name().into();
    let spec = serde_json::from_value(json).map_err(|error| {
        vec![Issue {
            path: Vec::new(),
            message: error.to_string(),
        }]
    })?;
    Ok((spec, label))
}

/// The entry as a new one is written: no `kind` for a database, as every file had it before there
/// were others, and the label last.
pub(crate) fn written(spec: &ConnectionSpec, label: Option<&str>) -> Map {
    let json = serde_json::to_value(spec).unwrap_or_default();
    let mut entry = match Value::from_json(&json) {
        Value::Map(map) => map,
        _ => Map::new(),
    };
    if spec.kind() == Some(ConnectionKind::Sql) {
        entry.remove(KIND_KEY);
    }
    if let Some(label) = label {
        entry.insert(LABEL_KEY, Value::Str(label.to_owned()));
    }
    entry
}
