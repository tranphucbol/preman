//! What `preman schema` prints. A field is one line, however long, so that `| grep` finds all of it.

use preman_schema::words::{about, children, holds, is_map_or_rows};
use preman_schema::{FILE_TYPES, FileType, Pick, Shape};
use preman_yaml::check::{Field, Schema};
use serde_json::{Value, json};

use super::to_json;
use crate::color::{bold, cyan, dim};
use crate::text::{pad_end, utf16_len};

const INDENT: &str = "  ";
/// A longer type, a list of values, pushes only its own line.
const TYPE_WIDTH: usize = 24;

pub fn render_types(json: bool) -> String {
    if json {
        let types: Vec<Value> = FILE_TYPES
            .iter()
            .map(|file| json!({ "type": file.name, "about": file.about, "path": file.path }))
            .collect();
        return to_json(&json!({ "types": types }));
    }
    let width = |text: fn(&FileType) -> &str| {
        FILE_TYPES
            .iter()
            .map(|file| utf16_len(text(file)))
            .max()
            .unwrap_or(0)
    };
    let names = width(|file| file.name);
    let paths = width(|file| file.path);
    let mut lines = vec![bold("file types preman reads"), String::new()];
    lines.extend(FILE_TYPES.iter().map(|file| {
        format!(
            "{INDENT}{}  {}  {}",
            cyan(&pad_end(file.name, names)),
            dim(&pad_end(file.path, paths)),
            file.about
        )
    }));
    lines.push(String::new());
    lines.push(
        "preman schema <type> [<field>] shows its fields; --json prints a JSON Schema.".to_owned(),
    );
    lines.join("\n")
}

pub fn render_type(file: &FileType) -> String {
    let mut lines = vec![
        format!("{}  {}", bold(file.name), file.about),
        dim(file.path),
        String::new(),
    ];
    match &file.shape {
        Shape::One(schema) => {
            lines.extend(rows(schema.fields(), None));
            lines.extend(row_hint(file.name, "", schema.fields()));
        }
        Shape::Pick(pick) => {
            lines.push(format!("{} picks the fields:", pick.key));
            lines.push(String::new());
            lines.extend(pointers(pick));
            return lines.join("\n");
        }
        Shape::Entries(pick) => {
            lines.push(format!(
                "A map of names. The fields of an entry depend on its {}:",
                pick.key
            ));
            for (name, schema) in pick.cases {
                let absent = if pick.absent == Some(*name) {
                    ", or left out"
                } else {
                    ""
                };
                lines.push(String::new());
                lines.push(format!(
                    "{}{absent}",
                    bold(&format!("{}: {name}", pick.key))
                ));
                lines.extend(rows(schema.fields(), Some(pick.key)));
            }
        }
    }
    lines.extend(example(file.example.lines()));
    lines.join("\n")
}

/// The type that shows the fields of each kind.
fn pointers(pick: &Pick) -> Vec<String> {
    let width = pick
        .cases
        .iter()
        .map(|(kind, _)| utf16_len(kind))
        .max()
        .unwrap_or(0);
    let names = FILE_TYPES.iter().map(|file| utf16_len(file.name)).max();
    FILE_TYPES
        .iter()
        .filter_map(|file| Some((file.kind()?, file)))
        .map(|(kind, file)| {
            format!(
                "{INDENT}{}  preman schema {}  {}",
                cyan(&pad_end(kind, width)),
                pad_end(file.name, names.unwrap_or(0)),
                file.about
            )
        })
        .collect()
}

/// The fields of one kind.
pub fn render_tree(file: &FileType, path: &str, schema: &Schema) -> String {
    let mut lines = vec![bold(&format!("{} {path}", file.name)), String::new()];
    lines.extend(rows(schema.fields(), None));
    lines.extend(row_hint(file.name, &format!("{path}."), schema.fields()));
    lines.join("\n")
}

pub fn render_field(file: &FileType, path: &str, field: &Field) -> String {
    let mut lines = vec![format!(
        "{}  {}  {}",
        bold(&format!("{} {path}", file.name)),
        dim(&holds(&field.schema)),
        about(field)
    )];
    let below = children(field);
    if !below.is_empty() {
        lines.push(String::new());
        if is_map_or_rows(field) {
            let note = if field.known.is_empty() {
                "As a map: name: value. As rows, each has:"
            } else {
                "As a map, or as rows of key and value:"
            };
            lines.extend([note.to_owned(), String::new()]);
        }
        lines.extend(rows(below, None));
        lines.extend(row_hint(file.name, &format!("{path}."), below));
    }
    if matches!(file.shape, Shape::One(_)) {
        lines.extend(example(block(file.example, path)));
    }
    lines.join("\n")
}

/// How to see what a map or rows hold, which the list of `fields` leaves out, by the first of them.
fn row_hint(file: &str, above: &str, fields: &'static [Field]) -> Vec<String> {
    fn first(fields: &'static [Field], above: &str) -> Option<String> {
        fields.iter().find_map(|field| {
            let path = format!("{above}{}", field.key);
            if is_map_or_rows(field) {
                Some(path)
            } else {
                first(children(field), &format!("{path}."))
            }
        })
    }
    first(fields, above).map_or_else(Vec::new, |path| {
        vec![
            String::new(),
            format!("map or rows: preman schema {file} {path} shows both forms."),
        ]
    })
}

/// The lines of a top-level field in an example, when it has them.
fn block<'a>(example: &'a str, key: &str) -> impl Iterator<Item = &'a str> {
    let start = format!("{key}:");
    let mut lines = example
        .lines()
        .skip_while(move |line| !line.starts_with(&start));
    let first = lines.next();
    first
        .into_iter()
        .chain(lines.take_while(|line| line.starts_with(' ')))
}

fn example<'a>(lines: impl Iterator<Item = &'a str>) -> Vec<String> {
    let mut out: Vec<String> = lines.map(|line| format!("{INDENT}{line}")).collect();
    if !out.is_empty() {
        out.splice(0..0, [String::new(), bold("example")]);
    }
    out
}

/// A line for each field and those under it, without the top one named `except`.
fn rows(fields: &'static [Field], except: Option<&str>) -> Vec<String> {
    let mut found = Vec::new();
    for field in fields.iter().filter(|field| Some(field.key) != except) {
        collect(field, 1, &mut found);
    }
    let name = |(depth, field): &(usize, &Field)| depth * INDENT.len() + utf16_len(field.key);
    let names = found.iter().map(name).max().unwrap_or(0);
    found
        .iter()
        .map(|row| {
            let (depth, field) = row;
            format!(
                "{}{}{}  {}  {}",
                INDENT.repeat(*depth),
                cyan(field.key),
                " ".repeat(names - name(row)),
                dim(&pad_end(&holds(&field.schema), TYPE_WIDTH)),
                about(field)
            )
        })
        .collect()
}

fn collect(field: &'static Field, depth: usize, found: &mut Vec<(usize, &'static Field)>) {
    found.push((depth, field));
    // Every such map has the same rows, and its sentence names the keys that matter.
    if !is_map_or_rows(field) {
        for below in children(field) {
            collect(below, depth + 1, found);
        }
    }
}
