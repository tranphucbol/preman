//! A server's reply, and the two ways it leaves as JSON: plain for scripts, and with the types JSON
//! cannot tell apart named for the window and the history.

use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use serde_json::{Map, Number, Value, json};

use crate::command::Command;

/// The largest integer JavaScript holds exactly; one beyond it becomes text, as in a SQL cell.
const MAX_SAFE_INTEGER: u64 = 9_007_199_254_740_991;

/// One reply. RESP2 answers with the first six kinds, RESP3 with any.
#[derive(Clone, Debug, PartialEq)]
pub enum Reply {
    /// A short line such as `OK` or `QUEUED`.
    Status(String),
    Error(String),
    Integer(i64),
    Bulk(Vec<u8>),
    Null,
    Array(Vec<Reply>),
    Map(Vec<(Reply, Reply)>),
    Set(Vec<Reply>),
    Double(f64),
    Boolean(bool),
    /// An integer of any size, as digits.
    BigNumber(String),
    /// Text with the format the server gave it, `txt` or `mkd`.
    Verbatim {
        format: String,
        text: Vec<u8>,
    },
}

/// `4 items`, `1 item`: `noun` in the number `count` needs.
fn counted(count: usize, noun: &str) -> String {
    let plural = if count == 1 { "" } else { "s" };
    format!("{count} {noun}{plural}")
}

impl Reply {
    /// The reply with the passwords of its command masked in its error texts, nested ones too.
    pub(crate) fn without_secrets(self, command: &Command) -> Self {
        let masked = |reply: Self| reply.without_secrets(command);
        match self {
            Self::Error(error) => Self::Error(command.without_secrets(&error)),
            Self::Array(items) => Self::Array(items.into_iter().map(masked).collect()),
            Self::Set(items) => Self::Set(items.into_iter().map(masked).collect()),
            Self::Map(pairs) => Self::Map(
                pairs
                    .into_iter()
                    .map(|(key, value)| (masked(key), masked(value)))
                    .collect(),
            ),
            reply => reply,
        }
    }

    /// The reply's kind and size in a few words, such as `String, 70 bytes`.
    pub fn summary(&self) -> String {
        match self {
            Self::Status(_) => "Status".to_owned(),
            Self::Error(_) => "Error".to_owned(),
            Self::Integer(_) | Self::BigNumber(_) => "Integer".to_owned(),
            Self::Bulk(bytes) | Self::Verbatim { text: bytes, .. } => {
                format!("String, {}", counted(bytes.len(), "byte"))
            }
            Self::Null => "Nil".to_owned(),
            Self::Array(items) => format!("Array, {}", counted(items.len(), "item")),
            Self::Map(pairs) => format!("Map, {}", counted(pairs.len(), "field")),
            Self::Set(items) => format!("Set, {}", counted(items.len(), "member")),
            Self::Double(_) => "Double".to_owned(),
            Self::Boolean(_) => "Boolean".to_owned(),
        }
    }

    /// What a script reads: a map as an object when its keys are text, an error as
    /// `{ "error": text }`, bytes that are not UTF-8 as base64.
    pub fn plain(&self) -> Value {
        match self {
            Self::Status(text) | Self::BigNumber(text) => Value::String(text.clone()),
            Self::Error(text) => json!({ "error": text }),
            Self::Integer(value) => integer(*value),
            Self::Bulk(bytes) | Self::Verbatim { text: bytes, .. } => {
                Value::String(text_of(bytes).map_or_else(|| BASE64.encode(bytes), str::to_owned))
            }
            Self::Null => Value::Null,
            Self::Array(items) | Self::Set(items) => items.iter().map(Self::plain).collect(),
            Self::Map(pairs) => pairs
                .iter()
                .map(|(key, value)| Some((key.key()?, value.plain())))
                .collect::<Option<Map<_, _>>>()
                .map_or_else(
                    || {
                        pairs
                            .iter()
                            .map(|(key, value)| json!([key.plain(), value.plain()]))
                            .collect()
                    },
                    Value::Object,
                ),
            Self::Double(value) => double(*value),
            Self::Boolean(value) => Value::Bool(*value),
        }
    }

    /// The reply with nothing lost: text, numbers, null, booleans and arrays as JSON has them, and
    /// every other kind as `{ "type": ..., "value": ... }`. An object is always such a pair.
    pub fn typed(&self) -> Value {
        let tagged = |kind: &str, value: Value| json!({ "type": kind, "value": value });
        match self {
            Self::Status(text) => tagged("status", Value::String(text.clone())),
            Self::Error(text) => tagged("error", Value::String(text.clone())),
            Self::BigNumber(text) => tagged("number", Value::String(text.clone())),
            Self::Integer(value) => match integer(*value) {
                text @ Value::String(_) => tagged("number", text),
                number => number,
            },
            Self::Double(value) => match double(*value) {
                text @ Value::String(_) => tagged("number", text),
                number => number,
            },
            Self::Bulk(bytes) => match text_of(bytes) {
                Some(text) => Value::String(text.to_owned()),
                None => tagged("base64", Value::String(BASE64.encode(bytes))),
            },
            Self::Verbatim { format, text } => json!({
                "type": "verbatim",
                "format": format,
                "value": String::from_utf8_lossy(text),
            }),
            Self::Null => Value::Null,
            Self::Boolean(value) => Value::Bool(*value),
            Self::Array(items) => items.iter().map(Self::typed).collect(),
            Self::Set(items) => tagged("set", items.iter().map(Self::typed).collect()),
            Self::Map(pairs) => tagged(
                "map",
                pairs
                    .iter()
                    .map(|(key, value)| Value::Array(vec![key.typed(), value.typed()]))
                    .collect(),
            ),
        }
    }

    /// The reply as an object's key, when it is text or a whole number.
    fn key(&self) -> Option<String> {
        match self {
            Self::Status(text) => Some(text.clone()),
            Self::Bulk(bytes) => text_of(bytes).map(str::to_owned),
            Self::Integer(value) => Some(value.to_string()),
            _ => None,
        }
    }

    /// The value of `name` in a map, or in the flat list RESP2 writes a map as.
    pub(crate) fn field(&self, name: &str) -> Option<&Reply> {
        let named = |key: &Reply| key.key().as_deref() == Some(name);
        match self {
            Self::Map(pairs) => pairs
                .iter()
                .find_map(|(key, value)| named(key).then_some(value)),
            Self::Array(items) => items
                .as_chunks::<2>()
                .0
                .iter()
                .find_map(|[key, value]| named(key).then_some(value)),
            _ => None,
        }
    }

    /// The reply's text, when it is one.
    pub(crate) fn text(&self) -> Option<String> {
        match self {
            Self::Verbatim { text, .. } => text_of(text).map(str::to_owned),
            Self::Status(_) | Self::Bulk(_) => self.key(),
            _ => None,
        }
    }
}

fn text_of(bytes: &[u8]) -> Option<&str> {
    std::str::from_utf8(bytes).ok()
}

fn integer(value: i64) -> Value {
    if value.unsigned_abs() > MAX_SAFE_INTEGER {
        Value::String(value.to_string())
    } else {
        Value::from(value)
    }
}

/// JSON has no NaN or infinity; they become the words Redis writes.
fn double(value: f64) -> Value {
    Number::from_f64(value).map_or_else(
        || Value::String(value.to_string().to_ascii_lowercase()),
        Value::Number,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bulk(text: &str) -> Reply {
        Reply::Bulk(text.as_bytes().to_vec())
    }

    #[test]
    fn given_every_kind_when_written_plain_then_a_script_reads_ordinary_json() {
        for (reply, expected) in [
            (Reply::Status("OK".into()), json!("OK")),
            (Reply::Error("ERR no".into()), json!({ "error": "ERR no" })),
            (Reply::Integer(-3), json!(-3)),
            (Reply::Integer(i64::MAX), json!("9223372036854775807")),
            (Reply::Bulk(vec![0xff, 0]), json!("/wA=")),
            (Reply::Null, Value::Null),
            (Reply::Double(1.5), json!(1.5)),
            (Reply::Double(f64::NEG_INFINITY), json!("-inf")),
            (Reply::Double(f64::NAN), json!("nan")),
            (Reply::Boolean(true), json!(true)),
            (
                Reply::BigNumber("12345678901234567890".into()),
                json!("12345678901234567890"),
            ),
            (
                Reply::Verbatim {
                    format: "txt".into(),
                    text: b"hi".to_vec(),
                },
                json!("hi"),
            ),
            (
                Reply::Set(vec![bulk("a"), Reply::Integer(1)]),
                json!(["a", 1]),
            ),
            (
                Reply::Map(vec![
                    (bulk("id"), bulk("1")),
                    (Reply::Integer(2), Reply::Null),
                ]),
                json!({ "id": "1", "2": null }),
            ),
            (
                Reply::Map(vec![(Reply::Array(vec![]), bulk("1"))]),
                json!([[[], "1"]]),
            ),
        ] {
            assert_eq!(reply.plain(), expected, "{reply:?}");
        }
    }

    #[test]
    fn given_kinds_json_mixes_up_when_written_typed_then_each_is_named() {
        for (reply, expected) in [
            (bulk("OK"), json!("OK")),
            (Reply::Integer(3), json!(3)),
            (
                Reply::Status("OK".into()),
                json!({ "type": "status", "value": "OK" }),
            ),
            (
                Reply::Integer(i64::MIN),
                json!({ "type": "number", "value": "-9223372036854775808" }),
            ),
            (
                Reply::Double(f64::INFINITY),
                json!({ "type": "number", "value": "inf" }),
            ),
            (
                Reply::Bulk(vec![0xff, 0]),
                json!({ "type": "base64", "value": "/wA=" }),
            ),
            (
                Reply::Map(vec![(bulk("a"), Reply::Set(vec![bulk("b")]))]),
                json!({ "type": "map", "value": [["a", { "type": "set", "value": ["b"] }]] }),
            ),
            (
                Reply::Verbatim {
                    format: "mkd".into(),
                    text: b"# hi".to_vec(),
                },
                json!({ "type": "verbatim", "format": "mkd", "value": "# hi" }),
            ),
        ] {
            assert_eq!(reply.typed(), expected, "{reply:?}");
        }
    }

    #[test]
    fn given_a_map_or_a_flat_list_when_a_field_is_read_then_both_answer() {
        let pairs = [
            bulk("server"),
            bulk("redis"),
            bulk("proto"),
            Reply::Integer(3),
        ];
        let list = Reply::Array(pairs.to_vec());
        let map = Reply::Map(vec![
            (pairs[0].clone(), pairs[1].clone()),
            (pairs[2].clone(), pairs[3].clone()),
        ]);
        for reply in [list, map] {
            assert_eq!(
                reply.field("server").and_then(Reply::text).as_deref(),
                Some("redis")
            );
            assert_eq!(reply.field("proto"), Some(&Reply::Integer(3)));
            assert_eq!(reply.field("redis"), None);
        }
    }

    #[test]
    fn given_replies_when_summed_up_then_kind_and_size_are_named() {
        for (reply, summary) in [
            (Reply::Bulk(b"a".to_vec()), "String, 1 byte"),
            (Reply::Bulk(Vec::new()), "String, 0 bytes"),
            (Reply::Null, "Nil"),
            (Reply::Integer(3), "Integer"),
            (
                Reply::Array(vec![Reply::Null, Reply::Null]),
                "Array, 2 items",
            ),
            (Reply::Map(vec![(Reply::Null, Reply::Null)]), "Map, 1 field"),
        ] {
            assert_eq!(reply.summary(), summary);
        }
    }
}
