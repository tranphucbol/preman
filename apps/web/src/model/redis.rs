//! A Redis request's command as the editor reads and writes it, and its reply as the pane draws it
//! (record 138). Pure: no DOM, so every kind of reply is tested without a window.

use protocol::FieldEdit;
use serde_json::{Map, Value};

use crate::model::format::{format_json_template, stringify_pretty};
use crate::model::request::{edit, read_text, steps};
use crate::model::sql::{Cell, CellKind, GridColumn};

/// The content type the engine gives a Redis reply (`preman_redis::CONTENT_TYPE`).
pub const REDIS_CONTENT_TYPE: &str = "application/vnd.preman.redis+json";
const COMMAND: &str = "command";
pub const TIMEOUT_MS: &str = "timeoutMs";
/// The engine's default (`preman_redis::DEFAULT_TIMEOUT_MS`), shown as the field's placeholder.
pub const DEFAULT_TIMEOUT_MS: &str = "30000";
/// How a missing value reads: not an empty string, which the server also answers with.
pub const NIL: &str = "nil";
/// A run now names a hash whatever the server, but one kept in the history from before it did is a
/// flat list from a server older than Redis 6, and only the command says it is one.
const HASH_COMMAND: &str = "HGETALL";
const VALUE_COLUMN: &str = "Value";
const FIELD_COLUMN: &str = "Field";
const MEMBER_COLUMN: &str = "Member";
const ID_COLUMN: &str = "ID";
const STREAM_COLUMN: &str = "Stream";

pub fn read_command(data: &Value) -> String {
    read_text(data, &[COMMAND])
}

pub fn edit_command(typed: &str) -> FieldEdit {
    edit(steps(&[COMMAND]), Some(Value::String(typed.to_owned())))
}

/// How the pane draws a reply.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Shown {
    /// `json` when the text is a JSON object or list, laid out to be read.
    Text {
        text: String,
        json: bool,
    },
    Figure(String),
    /// A word such as `OK`.
    Word(String),
    Nil,
    Grid {
        columns: Vec<GridColumn>,
        rows: Vec<Vec<Cell>>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RedisReply {
    /// What came back and how much of it: `Map, 6 fields`.
    pub kind: String,
    pub server: String,
    /// The reply for the clipboard: a string as the server holds it, a list as JSON.
    pub copy: String,
    pub shown: Shown,
}

impl RedisReply {
    /// `None` when the body is not a Redis reply, so the pane falls back to the plain viewer.
    pub fn parse(body: &str) -> Option<Self> {
        let value: Value = serde_json::from_str(body).ok()?;
        let reply = value.get("reply")?;
        let command = value.get(COMMAND)?.as_str()?;
        let cut = value.get("truncated").and_then(Value::as_bool).unwrap_or(false);
        let drawn = draw(command, reply, cut);
        Some(Self {
            kind: drawn.kind,
            server: value
                .get("server")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
            copy: drawn.copy,
            shown: drawn.shown,
        })
    }
}

struct Drawn {
    kind: String,
    copy: String,
    shown: Shown,
}

fn drawn(kind: impl Into<String>, copy: impl Into<String>, shown: Shown) -> Drawn {
    Drawn {
        kind: kind.into(),
        copy: copy.into(),
        shown,
    }
}

/// The engine writes text, numbers, booleans, null and lists as JSON has them, and every other
/// kind as `{type, value}`.
fn tagged(reply: &Value) -> Option<(&str, &Value)> {
    Some((reply.get("type")?.as_str()?, reply.get("value")?))
}

fn draw(command: &str, reply: &Value, cut: bool) -> Drawn {
    match reply {
        Value::Null => drawn("Nil", NIL, Shown::Nil),
        Value::Bool(flag) => drawn("Boolean", flag.to_string(), Shown::Word(flag.to_string())),
        Value::Number(number) => {
            let kind = if number.is_f64() { "Double" } else { "Integer" };
            drawn(kind, number.to_string(), Shown::Figure(number.to_string()))
        }
        Value::String(text) => draw_text(text, cut),
        Value::Array(items) => draw_list(command, items, cut),
        Value::Object(_) => match tagged(reply) {
            Some(("map", Value::Array(pairs))) => {
                if let Some(streams) = streams(pairs) {
                    return draw_streams(&streams, reply, cut);
                }
                draw_map(&pairs.iter().filter_map(pair).collect::<Vec<_>>(), cut)
            }
            Some(("set", Value::Array(members))) => draw_column("Set", "member", MEMBER_COLUMN, members, cut),
            Some((kind, value)) => {
                let text = plain_text(value);
                match kind {
                    "status" => drawn("Status", text.clone(), Shown::Word(text)),
                    "error" => drawn("Error", text.clone(), Shown::Word(text)),
                    "number" => drawn("Number", text.clone(), Shown::Figure(text)),
                    "base64" => drawn(
                        format!("Binary, {} as base64", counted(base64_bytes(&text), "byte", cut)),
                        text.clone(),
                        Shown::Text { text, json: false },
                    ),
                    _ => draw_text(&text, cut),
                }
            }
            None => draw_text(&reply.to_string(), cut),
        },
    }
}

fn draw_text(text: &str, cut: bool) -> Drawn {
    let laid_out = laid_out_json(text);
    drawn(
        format!("String, {}", counted(text.len(), "byte", cut)),
        text,
        Shown::Text {
            json: laid_out.is_some(),
            text: laid_out.unwrap_or_else(|| text.to_owned()),
        },
    )
}

fn draw_list(command: &str, items: &[Value], cut: bool) -> Drawn {
    let hash = command
        .split_whitespace()
        .next()
        .is_some_and(|word| word.eq_ignore_ascii_case(HASH_COMMAND));
    if hash && items.len().is_multiple_of(2) {
        let pairs: Vec<_> = items
            .as_chunks::<2>()
            .0
            .iter()
            .map(|[field, value]| (field, value))
            .collect();
        return draw_map(&pairs, cut);
    }
    let whole = || Value::Array(items.to_vec());
    if let Some(entries) = entries(items) {
        return draw_streams(&[(String::new(), entries)], &whole(), cut);
    }
    if let Some(streams) = streams(items) {
        return draw_streams(&streams, &whole(), cut);
    }
    draw_column("Array", "item", VALUE_COLUMN, items, cut)
}

fn draw_column(kind: &str, unit: &str, column: &str, items: &[Value], cut: bool) -> Drawn {
    let copy = Value::Array(items.iter().map(plain).collect());
    drawn(
        format!("{kind}, {}", counted(items.len(), unit, cut)),
        stringify_pretty(&copy),
        grid(
            vec![column.to_owned()],
            items.iter().map(|item| vec![cell(item)]).collect(),
        ),
    )
}

fn draw_map(pairs: &[(&Value, &Value)], cut: bool) -> Drawn {
    drawn(
        format!("Map, {}", counted(pairs.len(), "field", cut)),
        stringify_pretty(&plain_map(pairs)),
        grid(
            vec![FIELD_COLUMN.to_owned(), VALUE_COLUMN.to_owned()],
            pairs
                .iter()
                .map(|(field, value)| vec![cell(field), cell(value)])
                .collect(),
        ),
    )
}

struct Entry<'a> {
    id: &'a str,
    fields: Vec<(&'a str, &'a Value)>,
}

/// A stream's entries: every item is an id and the entry's fields and values in one flat list.
fn entries(items: &[Value]) -> Option<Vec<Entry<'_>>> {
    if items.is_empty() {
        return None;
    }
    items
        .iter()
        .map(|item| {
            let (id, fields) = pair(item)?;
            let id = id.as_str().filter(|id| is_entry_id(id))?;
            let fields = fields.as_array().filter(|fields| fields.len().is_multiple_of(2))?;
            Some(Entry {
                id,
                fields: fields
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|[field, value]| Some((field.as_str()?, value)))
                    .collect::<Option<_>>()?,
            })
        })
        .collect()
}

/// What `XREAD` answers: streams by name, each with its entries.
fn streams(items: &[Value]) -> Option<Vec<(String, Vec<Entry<'_>>)>> {
    if items.is_empty() {
        return None;
    }
    items
        .iter()
        .map(|item| {
            let (name, found) = pair(item)?;
            Some((name.as_str()?.to_owned(), entries(found.as_array()?)?))
        })
        .collect()
}

fn is_entry_id(id: &str) -> bool {
    let digits = |part: &str| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit());
    id.split_once('-')
        .is_some_and(|(time, sequence)| digits(time) && digits(sequence))
}

/// One column for each field any entry has, in the order they are first seen. An entry may hold
/// a field twice, so a column is a name and how many of that name came before it.
fn draw_streams(streams: &[(String, Vec<Entry<'_>>)], whole: &Value, cut: bool) -> Drawn {
    let named = streams.len() > 1;
    let mut fields: Vec<(&str, usize)> = Vec::new();
    let mut placed = Vec::new();
    for (stream, entries) in streams {
        for entry in entries {
            let mut lead = Vec::new();
            if named {
                lead.push(Cell::new(CellKind::Text, stream.clone()));
            }
            lead.push(Cell::new(CellKind::Text, entry.id.to_owned()));
            let mut values: Vec<(usize, Cell)> = Vec::new();
            for (at, (name, value)) in entry.fields.iter().enumerate() {
                let before = entry.fields[..at].iter().filter(|(other, _)| other == name).count();
                let column = fields
                    .iter()
                    .position(|field| *field == (*name, before))
                    .unwrap_or_else(|| {
                        fields.push((*name, before));
                        fields.len() - 1
                    });
                values.push((column, cell(value)));
            }
            placed.push((lead, values));
        }
    }
    let count = placed.len();
    let rows = placed
        .into_iter()
        .map(|(mut row, values)| {
            let from = row.len();
            // A field this entry does not have stays empty: the server said nothing about it.
            row.resize(from + fields.len(), Cell::new(CellKind::Text, String::new()));
            for (column, value) in values {
                row[from + column] = value;
            }
            row
        })
        .collect();
    let mut columns: Vec<String> = Vec::new();
    if named {
        columns.push(STREAM_COLUMN.to_owned());
    }
    columns.push(ID_COLUMN.to_owned());
    columns.extend(fields.iter().map(|(name, _)| (*name).to_owned()));
    let entries = if cut { "first " } else { "" };
    let unit = if count == 1 { "entry" } else { "entries" };
    drawn(
        format!("Stream, {entries}{count} {unit}"),
        stringify_pretty(&plain(whole)),
        grid(columns, rows),
    )
}

fn grid(columns: Vec<String>, rows: Vec<Vec<Cell>>) -> Shown {
    Shown::Grid {
        columns: columns
            .into_iter()
            .enumerate()
            .map(|(at, name)| GridColumn::of(name, String::new(), &rows, at))
            .collect(),
        rows,
    }
}

fn pair(item: &Value) -> Option<(&Value, &Value)> {
    match item.as_array()?.as_slice() {
        [first, second] => Some((first, second)),
        _ => None,
    }
}

fn counted(count: usize, unit: &str, cut: bool) -> String {
    let first = if cut { "first " } else { "" };
    let plural = if count == 1 { "" } else { "s" };
    format!("{first}{count} {unit}{plural}")
}

/// A JSON object or list laid out over lines, its values as they were written.
fn laid_out_json(text: &str) -> Option<String> {
    let nested = matches!(text.trim_start().bytes().next(), Some(b'{' | b'['));
    (nested && serde_json::from_str::<serde::de::IgnoredAny>(text).is_ok())
        .then(|| format_json_template(text).ok())
        .flatten()
}

/// Text stays text, so an id that is all digits lines up with the ids beside it.
fn cell(value: &Value) -> Cell {
    match plain(value) {
        Value::Null => Cell::new(CellKind::Null, NIL.to_owned()),
        Value::Bool(flag) => Cell::new(CellKind::Text, flag.to_string()),
        Value::Number(number) => Cell::new(CellKind::Number, number.to_string()),
        Value::String(text) => Cell::new(CellKind::Text, text),
        nested => Cell::new(CellKind::Json, nested.to_string()),
    }
}

/// A reply as the JSON a reader expects of it, without the engine's type tags.
fn plain(value: &Value) -> Value {
    match value {
        Value::Array(items) => Value::Array(items.iter().map(plain).collect()),
        Value::Object(_) => match tagged(value) {
            Some(("map", Value::Array(pairs))) => plain_map(&pairs.iter().filter_map(pair).collect::<Vec<_>>()),
            Some((_, inner)) => plain(inner),
            None => value.clone(),
        },
        _ => value.clone(),
    }
}

/// An object, unless a key is itself a list.
fn plain_map(pairs: &[(&Value, &Value)]) -> Value {
    let named: Option<Map<String, Value>> = pairs
        .iter()
        .map(|(key, value)| match plain(key) {
            Value::String(name) => Some((name, plain(value))),
            Value::Number(name) => Some((name.to_string(), plain(value))),
            _ => None,
        })
        .collect();
    named.map_or_else(
        || {
            Value::Array(
                pairs
                    .iter()
                    .map(|(key, value)| Value::Array(vec![plain(key), plain(value)]))
                    .collect(),
            )
        },
        Value::Object,
    )
}

fn plain_text(value: &Value) -> String {
    value.as_str().map_or_else(|| value.to_string(), str::to_owned)
}

const BASE64_CHARS: usize = 4;
const BASE64_BYTES: usize = 3;

fn base64_bytes(text: &str) -> usize {
    let padding = text.bytes().rev().take_while(|byte| *byte == b'=').count();
    (text.len() / BASE64_CHARS * BASE64_BYTES).saturating_sub(padding)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn reply(command: &str, reply: &Value) -> RedisReply {
        let body =
            json!({ "server": "Redis 7.2.4", "protocol": 3, "command": command, "reply": reply, "truncated": false });
        RedisReply::parse(&body.to_string()).expect("a Redis reply")
    }

    /// The grid as text: its column names, then each row.
    fn table(reply: &RedisReply) -> Vec<Vec<String>> {
        let Shown::Grid { columns, rows } = &reply.shown else {
            panic!("{:?} is not a grid", reply.shown);
        };
        let head = columns.iter().map(|column| column.name.clone()).collect();
        let cells = |row: &Vec<Cell>| row.iter().map(|cell| cell.full.clone()).collect();
        std::iter::once(head).chain(rows.iter().map(cells)).collect()
    }

    #[test]
    fn given_nil_and_an_empty_string_when_parsed_then_they_read_apart() {
        let nil = reply("GET order:1", &Value::Null);
        assert_eq!((nil.kind.as_str(), &nil.shown), ("Nil", &Shown::Nil));
        let empty = reply("GET order:1", &json!(""));
        assert_eq!(empty.kind, "String, 0 bytes");
        assert!(matches!(&empty.shown, Shown::Text { text, json: false } if text.is_empty()));
    }

    #[test]
    fn given_a_string_that_holds_json_when_parsed_then_it_is_laid_out_and_copies_as_it_was() {
        let held = r#"{"id":12345678901234567890,"total":12.50}"#;
        let read = reply("GET order:1", &json!(held));
        assert_eq!(read.kind, "String, 41 bytes");
        assert_eq!(read.copy, held);
        assert_eq!(
            read.shown,
            Shown::Text {
                text: "{\n  \"id\": 12345678901234567890,\n  \"total\": 12.50\n}".to_owned(),
                json: true,
            }
        );
        assert!(matches!(
            reply("GET n", &json!("42")).shown,
            Shown::Text { json: false, .. }
        ));
    }

    #[test]
    fn given_numbers_and_words_when_parsed_then_each_has_its_kind() {
        let integer = reply("SCARD cart", &json!(3));
        assert_eq!(
            (integer.kind.as_str(), integer.shown),
            ("Integer", Shown::Figure("3".to_owned()))
        );
        assert_eq!(reply("ZSCORE a b", &json!(1.5)).kind, "Double");
        let status = reply("SET a b", &json!({ "type": "status", "value": "OK" }));
        assert_eq!(
            (status.kind.as_str(), status.shown),
            ("Status", Shown::Word("OK".to_owned()))
        );
        let binary = reply("GET a", &json!({ "type": "base64", "value": "/wA=" }));
        assert_eq!(binary.kind, "Binary, 2 bytes as base64");
    }

    #[test]
    fn given_a_list_when_parsed_then_each_item_is_a_row_and_nested_ones_are_compact_json() {
        let list = reply("LRANGE a 0 -1", &json!(["sku-1", null, ["a", 1]]));
        assert_eq!(list.kind, "Array, 3 items");
        assert_eq!(table(&list), [["Value"], ["sku-1"], ["nil"], [r#"["a",1]"#]]);
        let set = reply("SMEMBERS a", &json!({ "type": "set", "value": ["red"] }));
        assert_eq!(set.kind, "Set, 1 member");
        assert_eq!(table(&set), [["Member"], ["red"]]);
    }

    #[test]
    fn given_a_hash_from_an_old_or_a_new_server_when_parsed_then_both_are_fields_and_values() {
        let new = reply(
            "HGETALL order:1",
            &json!({ "type": "map", "value": [["status", "paid"], ["lines", { "type": "map", "value": [["a", 1]] }]] }),
        );
        assert_eq!(new.kind, "Map, 2 fields");
        assert_eq!(
            table(&new),
            [["Field", "Value"], ["status", "paid"], ["lines", r#"{"a":1}"#]]
        );
        let old = reply("hgetall order:1", &json!(["status", "paid"]));
        assert_eq!(old.kind, "Map, 1 field");
        assert_eq!(table(&old), [["Field", "Value"], ["status", "paid"]]);
        assert_eq!(old.copy, "{\n  \"status\": \"paid\"\n}");
    }

    #[test]
    fn given_stream_entries_with_different_fields_when_parsed_then_the_columns_are_their_union() {
        let entries = json!([
            ["1-0", ["status", "paid", "amount", "125000"]],
            ["2-0", ["status", "failed", "reason", ""]]
        ]);
        let stream = reply("XRANGE orders - +", &entries);
        assert_eq!(stream.kind, "Stream, 2 entries");
        assert_eq!(
            table(&stream),
            [
                ["ID", "status", "amount", "reason"],
                ["1-0", "paid", "125000", ""],
                ["2-0", "failed", "", ""],
            ]
        );
    }

    #[test]
    fn given_xread_of_two_streams_when_parsed_then_each_row_names_its_stream() {
        let value = json!([
            ["orders", [["1-0", ["a", "1"]]]],
            ["refunds", [["2-0", ["a", "2", "a", "3"]]]]
        ]);
        let expected = [
            ["Stream", "ID", "a", "a"],
            ["orders", "1-0", "1", ""],
            ["refunds", "2-0", "2", "3"],
        ];
        assert_eq!(table(&reply("XREAD STREAMS orders refunds 0 0", &value)), expected);
        let map = json!({ "type": "map", "value": value });
        assert_eq!(table(&reply("XREAD STREAMS orders refunds 0 0", &map)), expected);
    }

    #[test]
    fn given_a_cut_reply_when_parsed_then_its_kind_says_first() {
        let body = r#"{"server":"","command":"KEYS *","reply":["a","b"],"truncated":true}"#;
        assert_eq!(RedisReply::parse(body).expect("parsed").kind, "Array, first 2 items");
        assert_eq!(RedisReply::parse(r#"{"rows":[]}"#), None);
    }
}
