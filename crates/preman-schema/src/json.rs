//! The JSON Schema of a file type, in draft-07: the oldest draft with `if` and `then`, which
//! editors' YAML support reads.
//!
//! A schema never refuses what the reader takes. It allows keys it does not know, as the reader
//! does, and an open list of values is offered, not enforced.

use preman_yaml::check::{Default, Field, Presence, Schema};
use serde_json::{Map, Value, json};

use crate::{FileType, Pick, Shape};

const DRAFT: &str = "http://json-schema.org/draft-07/schema#";

/// The schema of a whole file.
pub fn document(file: &FileType) -> Value {
    let body = match &file.shape {
        Shape::One(schema) => node(schema),
        Shape::Pick(pick) => picked(pick),
        Shape::Entries(pick) => {
            json!({ "type": "object", "additionalProperties": picked(pick) })
        }
    };
    headed(&format!("{}: {}", file.name, file.about), body)
}

/// The schema of what one field holds.
pub fn of_field(field: &Field) -> Value {
    headed("", property(field))
}

/// The schema of a key the check leaves loose, one of a field's `known`.
pub fn of_known(field: &Field) -> Value {
    headed("", described(field))
}

/// The schema of the tree `pick` chooses for `case`. Alone it takes no other case.
pub fn of_case(title: &str, pick: &Pick, case: &str, schema: &Schema) -> Value {
    let mut body = node(schema);
    let kind = &mut body["properties"][pick.key];
    let about = kind["description"].take();
    *kind = json!({ "const": case, "description": about });
    headed(title, body)
}

fn headed(title: &str, body: Value) -> Value {
    let mut out = Map::new();
    out.insert("$schema".to_owned(), DRAFT.into());
    if !title.is_empty() {
        out.insert("title".to_owned(), title.into());
    }
    if let Value::Object(body) = body {
        out.extend(body);
    }
    Value::Object(out)
}

fn type_name(schema: &Schema) -> Option<&'static str> {
    match schema {
        Schema::Str => Some("string"),
        Schema::Num => Some("number"),
        Schema::Bool => Some("boolean"),
        Schema::Null => Some("null"),
        _ => None,
    }
}

fn node(schema: &Schema) -> Value {
    match schema {
        Schema::Unknown => json!({}),
        Schema::Literal(text) => json!({ "const": text }),
        Schema::Enum(values) => json!({ "enum": values }),
        Schema::Array(item) => json!({ "type": "array", "items": node(item) }),
        Schema::Record(item) => json!({ "type": "object", "additionalProperties": node(item) }),
        Schema::Object(fields) => object(fields),
        Schema::Union(options) => {
            let types: Option<Vec<&str>> = options.iter().map(type_name).collect();
            match types {
                Some(types) => json!({ "type": types }),
                None => json!({ "anyOf": options.iter().map(node).collect::<Vec<_>>() }),
            }
        }
        Schema::Str | Schema::Num | Schema::Bool | Schema::Null => {
            json!({ "type": type_name(schema) })
        }
    }
}

fn object(fields: &[Field]) -> Value {
    let properties: Map<String, Value> = fields
        .iter()
        .map(|field| (field.key.to_owned(), property(field)))
        .collect();
    // The check lets a required field of any type be missing.
    let required: Vec<&str> = fields
        .iter()
        .filter(|field| {
            matches!(field.presence, Presence::Required) && !matches!(field.schema, Schema::Unknown)
        })
        .map(|field| field.key)
        .collect();
    let mut out = json!({ "type": "object", "properties": properties });
    if !required.is_empty() {
        out["required"] = required.into();
    }
    out
}

fn property(field: &Field) -> Value {
    let mut out = if field.values.is_empty() {
        node(&field.schema)
    } else {
        offered(field.values, node(&field.schema))
    };
    if !field.known.is_empty() {
        out["properties"] = field
            .known
            .iter()
            .map(|field| (field.key.to_owned(), described(field)))
            .collect::<Map<_, _>>()
            .into();
    }
    if let Presence::Default(default) = &field.presence {
        out["default"] = match default {
            Default::Str(text) => json!(text),
            Default::EmptyArray => json!([]),
        };
    }
    out["description"] = field.about.into();
    out
}

/// A key the check leaves loose: words and values to offer, and nothing that could refuse it.
fn described(field: &Field) -> Value {
    let mut out = if field.values.is_empty() {
        json!({})
    } else {
        offered(field.values, json!({}))
    };
    out["description"] = field.about.into();
    out
}

fn offered(values: &[&str], any: Value) -> Value {
    json!({ "anyOf": [{ "enum": values }, any] })
}

/// One `if` for each case. The kinds are exclusive, so at most one `then` applies.
fn picked(pick: &Pick) -> Value {
    let names: Vec<&str> = pick.cases.iter().map(|(name, _)| *name).collect();
    let key = pick.key;
    let mut kind = offered(&names, node(&Schema::Str));
    kind["description"] = pick.about.into();
    if let Some(absent) = pick.absent {
        kind["default"] = absent.into();
    }
    let mut cases: Vec<Value> = pick
        .cases
        .iter()
        .map(|(name, schema)| {
            // `properties` says nothing about a missing key, so the default case needs no more.
            let mut when = json!({ "properties": { key: { "const": name } } });
            if pick.absent != Some(*name) {
                when["required"] = json!([key]);
            }
            json!({ "if": when, "then": node(schema) })
        })
        .collect();
    cases.push(json!({
        "if": {
            "properties": { key: { "type": "string", "not": { "enum": names } } },
            "required": [key],
        },
        "then": node(pick.other),
    }));
    let mut out = json!({ "type": "object", "properties": { key: kind } });
    if pick.absent.is_none() {
        out["required"] = json!([key]);
    }
    out["allOf"] = cases.into();
    out
}
