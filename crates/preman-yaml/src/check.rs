//! The part of zod 3 preman's schemas use, written out: objects that pass unknown keys through,
//! arrays, records, unions, literals, enums and primitives, with zod's issue messages, paths and
//! order (ADR-013). A schema is a `static` tree of `Schema` values.
//!
//! A tree also says what each field is for ([`Field::about`]), which `preman schema` and the JSON
//! Schemas print (record 151). The check never looks at that.

#[cfg(debug_assertions)]
use std::collections::HashSet;
#[cfg(debug_assertions)]
use std::sync::{Mutex, PoisonError};

use crate::value::{Map, Other, Value};

#[derive(Debug)]
pub enum Schema {
    Str,
    Num,
    Bool,
    Null,
    Unknown,
    Literal(&'static str),
    Enum(&'static [&'static str]),
    Array(&'static Schema),
    Record(&'static Schema),
    Object(&'static [Field]),
    Union(&'static [Schema]),
}

impl Schema {
    /// The fields of an object; none for anything else.
    pub fn fields(&self) -> &'static [Field] {
        match self {
            Schema::Object(fields) => fields,
            _ => &[],
        }
    }

    /// The object's field `key`.
    pub fn field(&self, key: &str) -> Option<&'static Field> {
        self.fields().iter().find(|field| field.key == key)
    }
}

#[derive(Debug)]
pub struct Field {
    pub key: &'static str,
    pub schema: Schema,
    pub presence: Presence,
    /// What the field is for, in a sentence.
    pub about: &'static str,
    /// The values preman knows for a text. The check takes any text.
    pub values: &'static [&'static str],
    /// The keys preman knows under a value the check leaves loose.
    pub known: &'static [Field],
    /// Nothing reads the field: it is kept as written.
    pub unread: bool,
}

impl Field {
    const fn new(key: &'static str, schema: Schema, presence: Presence) -> Field {
        Field {
            key,
            schema,
            presence,
            about: "",
            values: &[],
            known: &[],
            unread: false,
        }
    }

    #[must_use]
    pub const fn about(mut self, about: &'static str) -> Field {
        self.about = about;
        self
    }

    #[must_use]
    pub const fn values(mut self, values: &'static [&'static str]) -> Field {
        self.values = values;
        self
    }

    #[must_use]
    pub const fn known(mut self, known: &'static [Field]) -> Field {
        self.known = known;
        self
    }

    #[must_use]
    pub const fn unread(mut self) -> Field {
        self.unread = true;
        self
    }
}

/// The fields read so far, by address: what the test that looks for a field nobody reads asks.
#[cfg(debug_assertions)]
static READ: Mutex<Option<HashSet<usize>>> = Mutex::new(None);

/// Starts keeping which declared fields are read. Debug builds only.
#[cfg(debug_assertions)]
pub fn watch_reads() {
    READ.lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get_or_insert_default();
}

/// Whether anything read `field` since [`watch_reads`]. Debug builds only.
#[cfg(debug_assertions)]
pub fn was_read(field: &'static Field) -> bool {
    READ.lock()
        .unwrap_or_else(PoisonError::into_inner)
        .as_ref()
        .is_some_and(|read| read.contains(&std::ptr::from_ref(field).addr()))
}

#[cfg(debug_assertions)]
pub(crate) fn note_read(field: &'static Field) {
    if let Some(read) = READ.lock().unwrap_or_else(PoisonError::into_inner).as_mut() {
        read.insert(std::ptr::from_ref(field).addr());
    }
}

#[derive(Debug)]
pub enum Presence {
    Required,
    /// `.optional()`.
    Optional,
    /// `.optional().default(...)`.
    Default(Default),
}

#[derive(Debug)]
pub enum Default {
    Str(&'static str),
    EmptyArray,
}

/// `field(key, schema)` is required; see `optional` and `default`.
pub const fn field(key: &'static str, schema: Schema) -> Field {
    Field::new(key, schema, Presence::Required)
}

pub const fn optional(key: &'static str, schema: Schema) -> Field {
    Field::new(key, schema, Presence::Optional)
}

pub const fn default(key: &'static str, schema: Schema, value: Default) -> Field {
    Field::new(key, schema, Presence::Default(value))
}

/// One zod issue: where, and zod's message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Issue {
    pub path: Vec<String>,
    pub message: String,
}

impl Issue {
    /// `${path.join(".") || root}: ${message}`.
    pub fn line(&self, root: &str) -> String {
        let path = self.path.join(".");
        format!(
            "{}: {}",
            if path.is_empty() { root } else { &path },
            self.message
        )
    }
}

/// `schema.safeParse(value)`: the output (defaults applied) or every issue, in zod's order.
pub fn safe_parse(schema: &Schema, value: &Value) -> Result<Value, Vec<Issue>> {
    let mut issues = Vec::new();
    let mut path = Vec::new();
    match parse(schema, Some(value), &mut path, &mut issues) {
        Out::Value(v) if issues.is_empty() => Ok(v),
        Out::Undefined if issues.is_empty() => Ok(Value::Null),
        _ => Err(issues),
    }
}

enum Out {
    Value(Value),
    Undefined,
    Invalid,
}

/// zod's `getParsedType`, the `received` of its messages.
pub fn parsed_type(value: Option<&Value>) -> &'static str {
    match value {
        None => "undefined",
        Some(Value::Null) => "null",
        Some(Value::Bool(_)) => "boolean",
        Some(Value::Num(n)) if n.is_nan() => "nan",
        Some(Value::Num(_)) => "number",
        Some(Value::Str(_)) => "string",
        Some(Value::Seq(_)) => "array",
        Some(Value::Map(_) | Value::Other(Other::Binary)) => "object",
        Some(Value::Other(Other::Set)) => "set",
        Some(Value::Other(Other::OrderedMap)) => "map",
        Some(Value::Other(Other::Date)) => "date",
    }
}

fn invalid_type(
    expected: &str,
    value: Option<&Value>,
    path: &[String],
    issues: &mut Vec<Issue>,
) -> Out {
    let received = parsed_type(value);
    let message = if received == "undefined" {
        "Required".to_string()
    } else {
        format!("Expected {expected}, received {received}")
    };
    issues.push(Issue {
        path: path.to_vec(),
        message,
    });
    Out::Invalid
}

fn parse(
    schema: &Schema,
    value: Option<&Value>,
    path: &mut Vec<String>,
    issues: &mut Vec<Issue>,
) -> Out {
    let primitive = |expected: &str, ok: bool, issues: &mut Vec<Issue>| match value {
        Some(v) if ok => Out::Value(v.clone()),
        _ => invalid_type(expected, value, path, issues),
    };
    match schema {
        Schema::Str => primitive("string", matches!(value, Some(Value::Str(_))), issues),
        Schema::Num => primitive(
            "number",
            matches!(value, Some(Value::Num(n)) if !n.is_nan()),
            issues,
        ),
        Schema::Bool => primitive("boolean", matches!(value, Some(Value::Bool(_))), issues),
        Schema::Null => primitive("null", matches!(value, Some(Value::Null)), issues),
        Schema::Unknown => value.map_or(Out::Undefined, |v| Out::Value(v.clone())),
        Schema::Literal(expected) => match value {
            Some(Value::Str(s)) if s == expected => Out::Value(Value::Str(s.clone())),
            _ => {
                let message = format!(
                    "Invalid literal value, expected {}",
                    serde_json::Value::from(*expected)
                );
                issues.push(Issue {
                    path: path.clone(),
                    message,
                });
                Out::Invalid
            }
        },
        Schema::Enum(options) => {
            let joined = options
                .iter()
                .map(|o| format!("'{o}'"))
                .collect::<Vec<_>>()
                .join(" | ");
            match value {
                Some(Value::Str(s)) if options.contains(&s.as_str()) => {
                    Out::Value(Value::Str(s.clone()))
                }
                Some(Value::Str(s)) => {
                    let message = format!("Invalid enum value. Expected {joined}, received '{s}'");
                    issues.push(Issue {
                        path: path.clone(),
                        message,
                    });
                    Out::Invalid
                }
                _ => invalid_type(&joined, value, path, issues),
            }
        }
        Schema::Array(item) => {
            let Some(Value::Seq(items)) = value else {
                return invalid_type("array", value, path, issues);
            };
            let mut out = Vec::with_capacity(items.len());
            let mut ok = true;
            for (i, v) in items.iter().enumerate() {
                path.push(i.to_string());
                match parse(item, Some(v), path, issues) {
                    Out::Value(v) => out.push(v),
                    Out::Undefined => out.push(Value::Null),
                    Out::Invalid => ok = false,
                }
                path.pop();
            }
            if ok {
                Out::Value(Value::Seq(out))
            } else {
                Out::Invalid
            }
        }
        Schema::Record(item) => {
            let empty = Map::new();
            let entries = match value {
                Some(Value::Map(map)) => map,
                Some(Value::Other(Other::Binary)) => &empty,
                _ => return invalid_type("object", value, path, issues),
            };
            let mut out = Map::new();
            let mut ok = true;
            for (k, v) in entries.iter() {
                path.push(k.clone());
                match parse(item, Some(v), path, issues) {
                    Out::Value(v) => out.insert(k.clone(), v),
                    Out::Undefined => {}
                    Out::Invalid => ok = false,
                }
                path.pop();
            }
            if ok {
                Out::Value(Value::Map(out))
            } else {
                Out::Invalid
            }
        }
        Schema::Object(fields) => {
            let empty = Map::new();
            let input = match value {
                Some(Value::Map(map)) => map,
                Some(Value::Other(Other::Binary)) => &empty,
                _ => return invalid_type("object", value, path, issues),
            };
            let mut out = Map::new();
            let mut ok = true;
            for f in fields.iter() {
                let given = input.peek(f.key);
                path.push(f.key.to_string());
                let result = match (&f.presence, given) {
                    (Presence::Optional, None) => Out::Undefined,
                    (Presence::Default(d), None) => Out::Value(match d {
                        Default::Str(s) => Value::Str((*s).into()),
                        Default::EmptyArray => Value::Seq(Vec::new()),
                    }),
                    _ => parse(&f.schema, given, path, issues),
                };
                path.pop();
                match result {
                    Out::Value(v) => out.insert(f.key, v),
                    Out::Undefined if given.is_some() => out.insert(f.key, Value::Null),
                    Out::Undefined => {}
                    Out::Invalid => ok = false,
                }
            }
            for (k, v) in input.iter() {
                if !fields.iter().any(|f| f.key == k) {
                    out.insert(k.clone(), v.clone());
                }
            }
            #[cfg(debug_assertions)]
            out.declare(fields);
            if ok {
                Out::Value(Value::Map(out))
            } else {
                Out::Invalid
            }
        }
        Schema::Union(options) => {
            for option in options.iter() {
                let mut scratch = Vec::new();
                if let Out::Value(v) = parse(option, value, path, &mut scratch)
                    && scratch.is_empty()
                {
                    return Out::Value(v);
                }
            }
            issues.push(Issue {
                path: path.clone(),
                message: "Invalid input".into(),
            });
            Out::Invalid
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parse::{Mode, parse as yaml};

    static SCRIPT: Schema =
        Schema::Object(&[field("type", Schema::Str), optional("code", Schema::Str)]);
    static KV_ROW: Schema =
        Schema::Object(&[field("key", Schema::Str), optional("value", Schema::Str)]);
    static GROUP: Schema = Schema::Object(&[
        field("$kind", Schema::Literal("grpc-request")),
        optional("order", Schema::Num),
        optional("scripts", Schema::Array(&SCRIPT)),
        optional(
            "headers",
            Schema::Union(&[Schema::Record(&Schema::Str), Schema::Array(&KV_ROW)]),
        ),
        default(
            "type",
            Schema::Enum(&["text", "file"]),
            Default::Str("text"),
        ),
        field("name", Schema::Str),
    ]);

    fn lines(text: &str) -> Vec<String> {
        let value = yaml(text, Mode::Strict).unwrap_or(Value::Null);
        match safe_parse(&GROUP, &value) {
            Ok(_) => vec![],
            Err(issues) => issues.iter().map(|i| i.line("<root>")).collect(),
        }
    }

    #[test]
    fn reports_every_issue_in_schema_order_with_zods_messages() {
        assert_eq!(
            lines("order: .nan\nscripts: [{}]\nheaders: [{key: 1}]\ntype: blob\n"),
            [
                "$kind: Invalid literal value, expected \"grpc-request\"",
                "order: Expected number, received nan",
                "scripts.0.type: Required",
                "headers: Invalid input",
                "type: Invalid enum value. Expected 'text' | 'file', received 'blob'",
                "name: Required",
            ]
        );
        assert_eq!(lines("[]"), ["<root>: Expected object, received array"]);
        assert_eq!(
            lines("$kind: grpc-request\nname: 3\ntype: 4\n"),
            [
                "type: Expected 'text' | 'file', received number",
                "name: Expected string, received number"
            ]
        );
    }

    #[test]
    fn applies_defaults_and_passes_unknown_keys_through() {
        let value =
            yaml("extra: 1\nname: n\n$kind: grpc-request\n", Mode::Strict).unwrap_or(Value::Null);
        let out = safe_parse(&GROUP, &value).unwrap_or(Value::Null);
        let keys: Vec<&str> = out
            .as_map()
            .map(|m| m.iter().map(|(k, _)| k.as_str()).collect())
            .unwrap_or_default();
        assert_eq!(keys, ["$kind", "type", "name", "extra"]);
        assert_eq!(out.get("type"), Some(&Value::Str("text".into())));
    }

    #[test]
    #[cfg(debug_assertions)]
    #[should_panic(expected = "\"extra\" is read here, but its check tree does not declare it")]
    fn given_a_checked_map_when_an_undeclared_key_is_read_then_it_panics() {
        let value = yaml("{$kind: grpc-request, name: n, extra: 1}", Mode::Strict);
        let out = safe_parse(&GROUP, &value.unwrap_or(Value::Null)).unwrap_or(Value::Null);
        let _ = out.clone().get("extra");
    }

    #[test]
    fn given_a_checked_map_when_checked_again_and_compared_then_the_first_check_does_not_matter() {
        let value = yaml("{type: text, code: x, own: 1}", Mode::Strict).unwrap_or(Value::Null);
        let once = safe_parse(&SCRIPT, &value).unwrap_or(Value::Null);
        assert_eq!(once, value);
        assert_eq!(format!("{once:?}"), format!("{value:?}"));
        static OTHER: Schema = Schema::Object(&[field("own", Schema::Num)]);
        assert!(safe_parse(&OTHER, &once).is_ok());
    }
}
