//! The fields of every file type, one by one.

use preman_schema::{FILE_TYPES, Shape};
use preman_yaml::check::{Field, Schema};

/// One field and where it is: `http body.content`.
pub struct Described {
    pub path: String,
    pub field: &'static Field,
}

fn walk(at: &str, schema: &'static Schema, out: &mut Vec<Described>) {
    match schema {
        Schema::Object(fields) => {
            for field in *fields {
                let path = format!("{at}{}", field.key);
                let below = format!("{path}.");
                out.push(Described { path, field });
                walk(&below, &field.schema, out);
                for known in field.known {
                    out.push(Described {
                        path: format!("{below}{}", known.key),
                        field: known,
                    });
                }
            }
        }
        Schema::Array(item) | Schema::Record(item) => walk(at, item, out),
        Schema::Union(options) => {
            for option in *options {
                walk(at, option, out);
            }
        }
        _ => {}
    }
}

pub fn every_field() -> Vec<Described> {
    let mut out = Vec::new();
    for file in &FILE_TYPES {
        match &file.shape {
            Shape::One(schema) => walk(&format!("{} ", file.name), schema, &mut out),
            Shape::Pick(pick) | Shape::Entries(pick) => {
                for (name, schema) in pick.cases {
                    walk(&format!("{} {name}: ", file.name), schema, &mut out);
                }
                walk(&format!("{} other: ", file.name), pick.other, &mut out);
            }
        }
    }
    out
}
