//! `preman schema`: the fields of every workspace file, from the trees that check them (record 151).

use preman_errors::{Exit, PremanError};
use preman_schema::words::{children, has_entries, takes_any_name};
use preman_schema::{FILE_TYPES, FileType, Pick, REQUEST, Shape, json};
use preman_yaml::check::{Field, Schema};

use crate::cli::out;
use crate::render::schema::{render_field, render_tree, render_type, render_types};
use crate::render::to_json;

pub fn help() -> String {
    "preman schema — the fields of the YAML files preman reads, from the code that reads them

Usage
  preman schema                      the types of file, and where each is
  preman schema <type>               every field of it, and an example
  preman schema <type> <field>       one field and those below it: preman schema http body.graphql
  preman schema <type> --json        a JSON Schema of it (draft-07), for an editor or a checker

A request's type can also be its $kind, such as http-request. request is every kind of request in
one: preman schema request --json is what an editor needs for *.request.yaml. A field is named by
its path with dots, and an entry of a list needs no number. A connection's fields start with its
kind: preman schema connections kafka.sasl.

It reads no file and needs no workspace. A key that is not listed is kept and stops no run; preman
lint warns about one in a Redis request, under preman in a WebSocket request, or among a mock's
conditions.

A .flow file is not here. For the fields of a flow's blocks: preman flow kinds --json.

Options
  --json               machine-readable output; without a type, the list

Exit codes
  0  ok        1  usage, or an unknown type or field"
        .to_owned()
}

pub fn command(rest: &[String], json: bool) -> Result<Exit, PremanError> {
    let words: Vec<&str> = rest.iter().map(String::as_str).collect();
    let text = match words.as_slice() {
        [] => render_types(json),
        [name] => {
            let file = file_type(name)?;
            if json {
                to_json(&json::document(file))
            } else {
                render_type(file)
            }
        }
        [name, path] => {
            let file = file_type(name)?;
            match (find(file, path)?, json) {
                (Found::Tree(pick, schema), true) => {
                    let title = format!("{} {path}", file.name);
                    to_json(&json::of_case(&title, pick, path, schema))
                }
                (Found::Tree(_, schema), false) => render_tree(file, path, schema),
                (Found::Field(field), true) => to_json(&json::of_field(field)),
                (Found::Known(field), true) => to_json(&json::of_known(field)),
                (Found::Field(field) | Found::Known(field), false) => {
                    render_field(file, path, field)
                }
            }
        }
        _ => {
            return Err(
                PremanError::new("usage: preman schema [<type> [<field>]] [--json]")
                    .with_details(["a field below another is one word: body.graphql"]),
            );
        }
    };
    out(&format!("{text}\n"));
    Ok(Exit::Ok)
}

fn file_type(name: &str) -> Result<&'static FileType, PremanError> {
    FileType::named(name).ok_or_else(|| {
        let names: Vec<&str> = FILE_TYPES.iter().map(|file| file.name).collect();
        PremanError::new(format!("unknown file type \"{name}\"")).with_details([format!(
            "expected {} or {}",
            names.join(", "),
            REQUEST.name
        )])
    })
}

/// What a path names.
enum Found {
    /// All the fields of one kind.
    Tree(&'static Pick, &'static Schema),
    Field(&'static Field),
    /// A key the check leaves loose.
    Known(&'static Field),
}

fn find(file: &'static FileType, path: &str) -> Result<Found, PremanError> {
    let mut words = path.split('.');
    let mut above = file.name.to_owned();
    let unknown = |details: String| {
        PremanError::new(format!("{} has no field \"{path}\"", file.name)).with_details([details])
    };
    let mut found = match &file.shape {
        Shape::One(_) => None,
        Shape::Pick(pick) | Shape::Entries(pick) => {
            let kind = words.next().unwrap_or_default();
            let Some(tree) = tree(pick, kind) else {
                return Err(unknown(format!(
                    "its fields depend on {}: start with {}",
                    pick.key,
                    kinds(pick)
                )));
            };
            kind.clone_into(&mut above);
            Some(Found::Tree(pick, tree))
        }
    };
    for word in words {
        let fields = match (&found, &file.shape) {
            (Some(Found::Tree(_, schema)), _) | (None, Shape::One(schema)) => schema.fields(),
            (Some(Found::Field(field) | Found::Known(field)), _) => children(field),
            (None, _) => &[],
        };
        let Some(field) = fields.iter().find(|field| field.key == word) else {
            let holder = match &found {
                Some(Found::Field(field) | Found::Known(field)) => Some(*field),
                _ => None,
            };
            return Err(unknown(what_is_below(&above, holder, fields)));
        };
        let loose = match &found {
            Some(Found::Field(above)) => !above.known.is_empty(),
            Some(Found::Known(_)) => true,
            _ => false,
        };
        found = Some(if loose {
            Found::Known(field)
        } else {
            Found::Field(field)
        });
        word.clone_into(&mut above);
    }
    // INFALLIBLE in practice: a split has at least one word.
    found.ok_or_else(|| unknown(String::new()))
}

/// What can stand after `name` in a path. `field` is what it names, unless that is a whole file.
fn what_is_below(name: &str, field: Option<&Field>, fields: &[Field]) -> String {
    if fields.is_empty() {
        return format!("{name} has no fields that preman knows");
    }
    let keys: Vec<&str> = fields.iter().map(|field| field.key).collect();
    let keys = keys.join(", ");
    match field {
        Some(field) if takes_any_name(field) && field.known.is_empty() => {
            format!("{name} takes any name; a row has {keys}")
        }
        Some(field) if takes_any_name(field) => {
            format!("{name} takes any name; preman knows {keys}")
        }
        Some(field) if has_entries(field) => format!("each entry of {name} has {keys}"),
        _ => format!("{name} has {keys}"),
    }
}

fn tree(pick: &Pick, kind: &str) -> Option<&'static Schema> {
    let (_, schema) = pick.cases.iter().find(|(name, _)| *name == kind)?;
    Some(schema)
}

fn kinds(pick: &Pick) -> String {
    let names: Vec<&str> = pick.cases.iter().map(|(name, _)| *name).collect();
    match names.split_last() {
        Some((last, rest)) if !rest.is_empty() => format!("{} or {last}", rest.join(", ")),
        _ => names.concat(),
    }
}
