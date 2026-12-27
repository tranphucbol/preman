//! The fields of a file in words: what one holds, what is known of it, and what is under it.

use preman_yaml::check::{Default, Field, Presence, Schema};

use crate::{FILE_TYPES, FileType, REQUEST, REQUEST_KINDS, Shape};

impl FileType {
    /// The type a person names: `http`, its `$kind` `http-request`, or `request` for all kinds.
    pub fn named(name: &str) -> Option<&'static FileType> {
        if name == REQUEST.name {
            return Some(&REQUEST);
        }
        FILE_TYPES
            .iter()
            .find(|file| file.name == name || file.kind() == Some(name))
    }

    /// The `$kind` of a request's type.
    pub fn kind(&self) -> Option<&'static str> {
        let Shape::One(schema) = self.shape else {
            return None;
        };
        REQUEST_KINDS
            .cases
            .iter()
            .find(|(_, case)| std::ptr::eq(*case, schema))
            .map(|(kind, _)| *kind)
    }
}

/// The fields under a field: those of its map, or of each entry of its list or map.
pub fn children(field: &Field) -> &'static [Field] {
    if field.known.is_empty() {
        below(&field.schema)
    } else {
        field.known
    }
}

fn below(schema: &Schema) -> &'static [Field] {
    match schema {
        Schema::Object(fields) => fields,
        Schema::Array(item) | Schema::Record(item) => below(item),
        Schema::Union(options) => options
            .iter()
            .map(below)
            .find(|fields| !fields.is_empty())
            .unwrap_or(&[]),
        _ => &[],
    }
}

/// Whether a field is names with values, written as a map or as rows: headers, credentials.
pub fn is_map_or_rows(field: &Field) -> bool {
    matches!(
        field.schema,
        Schema::Union([Schema::Record(_), Schema::Array(_)])
    )
}

/// Whether any name may stand under a field, beside the rows it can also be written as.
pub fn takes_any_name(field: &Field) -> bool {
    match field.schema {
        Schema::Union(options) => options.iter().any(|one| matches!(one, Schema::Record(_))),
        _ => false,
    }
}

/// Whether the fields under a field are those of each entry of its list or map.
pub fn has_entries(field: &Field) -> bool {
    matches!(
        field.schema,
        Schema::Array(Schema::Object(_)) | Schema::Record(Schema::Object(_))
    )
}

/// What a field holds: `text`, `list of maps`, `producer | consumer`.
pub fn holds(schema: &Schema) -> String {
    match schema {
        Schema::Str => "text".to_owned(),
        Schema::Num => "number".to_owned(),
        Schema::Bool => "true/false".to_owned(),
        Schema::Null => "nothing".to_owned(),
        Schema::Unknown => "anything".to_owned(),
        Schema::Literal(text) => (*text).to_owned(),
        Schema::Enum(values) => values.join(" | "),
        Schema::Object(_) => "map".to_owned(),
        Schema::Array(item) => match item {
            Schema::Object(_) => "list of maps".to_owned(),
            _ => format!("list of {}s", holds(item)),
        },
        Schema::Record(item) => match item {
            Schema::Object(_) => "map of maps".to_owned(),
            _ => "map".to_owned(),
        },
        Schema::Union(options) => {
            let rows = options.iter().any(|one| matches!(one, Schema::Record(_)));
            let options: Vec<String> = options
                .iter()
                // Nothing after the colon is how YAML writes null: not worth a word on each line.
                .filter(|one| !matches!(one, Schema::Null))
                .map(|one| match one {
                    Schema::Array(_) if rows => "rows".to_owned(),
                    _ => holds(one),
                })
                .collect();
            match options.split_last() {
                Some((last, rest)) if last == "rows" || rest.len() == 1 => {
                    format!("{} or {last}", rest.join(", "))
                }
                _ => options.join(", "),
            }
        }
    }
}

/// The field's sentence, with what the tree holds beside it: required, known values, default.
pub fn about(field: &Field) -> String {
    let mut out = String::new();
    // The check lets a required field of any type be missing.
    if matches!(field.presence, Presence::Required) && !matches!(field.schema, Schema::Unknown) {
        out.push_str("Required. ");
    }
    out.push_str(field.about);
    if !field.values.iter().all(|value| says(field.about, value)) {
        out.push_str(&format!(" Values: {}.", field.values.join(", ")));
    }
    if let Presence::Default(default) = &field.presence {
        let default = match default {
            Default::Str("") | Default::EmptyArray => "empty",
            Default::Str(text) => text,
        };
        out.push_str(&format!(" Default: {default}."));
    }
    out
}

/// Whether `value` stands in `sentence` as a word of its own.
fn says(sentence: &str, value: &str) -> bool {
    let inside = |c: char| c.is_alphanumeric() || c == '-';
    sentence.match_indices(value).any(|(at, _)| {
        !sentence[..at].ends_with(inside) && !sentence[at + value.len()..].starts_with(inside)
    })
}

#[cfg(test)]
mod tests {
    use preman_yaml::check::{default, field, optional};

    use super::*;

    #[test]
    fn given_a_field_when_put_in_words_then_what_the_tree_holds_is_said_once() {
        let url = field("url", Schema::Str).about("Address.");
        assert_eq!(about(&url), "Required. Address.");
        let method = default("method", Schema::Str, Default::Str("GET"))
            .about("GET or POST.")
            .values(&["GET", "POST"]);
        assert_eq!(about(&method), "GET or POST. Default: GET.");
        let kind = optional("type", Schema::Str)
            .about("Any but api-key.")
            .values(&["api", "key"]);
        assert_eq!(about(&kind), "Any but api-key. Values: api, key.");
        let query = default("query", Schema::Str, Default::Str("")).about("One statement.");
        assert_eq!(about(&query), "One statement. Default: empty.");
    }

    #[test]
    fn given_a_type_of_field_when_put_in_words_then_a_person_can_write_it() {
        const ROWS: Schema = Schema::Array(&Schema::Object(&[]));
        assert_eq!(holds(&ROWS), "list of maps");
        assert_eq!(holds(&Schema::Array(&Schema::Num)), "list of numbers");
        assert_eq!(holds(&Schema::Enum(&["a", "b"])), "a | b");
        assert_eq!(
            holds(&Schema::Union(&[
                Schema::Str,
                Schema::Num,
                Schema::Bool,
                Schema::Null
            ])),
            "text, number, true/false"
        );
        assert_eq!(
            holds(&Schema::Union(&[Schema::Record(&Schema::Str), ROWS])),
            "map or rows"
        );
        assert_eq!(
            holds(&Schema::Union(&[
                Schema::Str,
                Schema::Record(&Schema::Str),
                ROWS
            ])),
            "text, map or rows"
        );
        assert_eq!(
            holds(&Schema::Union(&[Schema::Str, Schema::Array(&Schema::Str)])),
            "text or list of texts"
        );
    }

    #[test]
    fn given_the_name_or_the_kind_of_a_request_when_looked_up_then_both_find_its_type() {
        for name in ["http", "http-request"] {
            assert_eq!(FileType::named(name).map(|file| file.name), Some("http"));
        }
        assert_eq!(
            FileType::named("request").map(|file| file.name),
            Some("request")
        );
        assert!(FileType::named("htpp").is_none());
        assert_eq!(FileType::named("mock").and_then(FileType::kind), None);
    }
}
