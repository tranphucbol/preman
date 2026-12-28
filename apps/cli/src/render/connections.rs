//! What `preman connections` prints; every connection reaches it with its passwords masked.

use preman_api::connections::{
    ConnectionPlace, ConnectionTest, ConnectionUse, ConnectionView, NameGone, VariableSource,
};
use serde_json::json;

use super::to_json;
use crate::color::{bold, cyan, dim, green, red, yellow};
use crate::terminal::{lined, one_line};
use crate::text::{pad_end, utf16_len};

const FACT_WIDTH: usize = 16;

fn missing(tokens: &[String]) -> String {
    yellow(&format!("not set: {}", tokens.join(", ")))
}

pub fn render_connections(places: &[ConnectionPlace], json: bool) -> String {
    if json {
        return to_json(&json!({ "connections": places }));
    }
    if places.is_empty() {
        return yellow("(no connections)");
    }
    let width = |text: fn(&ConnectionPlace) -> &str| {
        places
            .iter()
            .map(|place| utf16_len(text(place)))
            .max()
            .unwrap_or(0)
    };
    let names = width(|place| &place.name);
    let kinds = width(|place| place.spec.kind_label());
    places
        .iter()
        .map(|place| {
            let at = if place.missing.is_empty() {
                place.place.clone().unwrap_or_default()
            } else {
                missing(&place.missing)
            };
            let label = place
                .label
                .as_ref()
                .map_or_else(String::new, |label| format!("  {}", dim(label)));
            let line = format!(
                "{}  {}  {at}{label}",
                cyan(&pad_end(&place.name, names)),
                pad_end(place.spec.kind_label(), kinds),
            );
            one_line(line.trim_end())
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn fact(label: &str, value: &str) -> String {
    format!("  {} {value}", dim(&pad_end(label, FACT_WIDTH)))
}

fn variable(source: &VariableSource) -> String {
    let from = match (source.scope, &source.environment) {
        (None, _) => yellow("not set"),
        (Some(_), Some(environment)) if source.personal => format!("{environment} (personal)"),
        (Some(_), Some(environment)) => environment.clone(),
        (Some(scope), None) => scope.to_owned(),
    };
    format!("  {} {}", cyan(&source.token), dim(&from))
}

fn request(used: &ConnectionUse) -> String {
    format!("  {}/{}", used.location, used.name)
}

pub fn render_connection(view: &ConnectionView, json: bool) -> String {
    if json {
        return to_json(view);
    }
    let label = view
        .label
        .as_ref()
        .map_or_else(String::new, |label| format!("  {}", dim(label)));
    let mut lines = vec![format!("{}{label}", bold(&view.name))];
    lines.push(fact("Kind", view.spec.kind_label()));
    lines.extend(
        view.spec
            .rows()
            .iter()
            .map(|(label, value)| fact(label, value)),
    );
    if let Some(place) = &view.place {
        lines.push(fact("Reaches", place));
    }
    if !view.variables.is_empty() {
        lines.extend([String::new(), bold("variables")]);
        lines.extend(view.variables.iter().map(variable));
    }
    if !view.used_by.is_empty() {
        lines.extend([String::new(), bold("used by")]);
        lines.extend(view.used_by.iter().map(request));
    }
    lined(&lines)
}

pub fn render_connection_test(name: &str, test: &ConnectionTest, json: bool) -> String {
    if json {
        return to_json(test);
    }
    let took = dim(&format!("{} ms", test.duration_ms));
    if test.ok {
        let mut lines = vec![format!("{} {name} {took}", green("connected"))];
        lines.extend(test.facts.rows().iter().map(|row| {
            let value = if row.warning {
                yellow(&row.value)
            } else {
                row.value.clone()
            };
            fact(row.label, &value)
        }));
        return lined(&lines);
    }
    let mut lines = vec![one_line(&format!("{} {name} {took}", red("failed")))];
    lines.extend(test.message.iter().map(|message| format!("  {message}")));
    lines.extend(test.detail.iter().map(|detail| dim(&format!("  {detail}"))));
    // One that is not set is what the message says already.
    if let Some(source) = test
        .variable
        .as_ref()
        .filter(|source| source.scope.is_some())
    {
        lines.push(one_line(&variable(source)));
    }
    lines.join("\n")
}

/// What `add`, `edit` and `duplicate` did to one connection.
pub fn render_connection_saved(done: &str, view: &ConnectionView, json: bool) -> String {
    if json {
        return to_json(view);
    }
    one_line(&format!(
        "{done} {} connection {}",
        view.spec.kind_label(),
        cyan(&view.name)
    ))
}

pub fn render_name_gone(gone: &NameGone, json: bool) -> String {
    if json {
        return to_json(gone);
    }
    let mut lines = vec![gone.renamed_to.as_ref().map_or_else(
        || format!("deleted connection {}", cyan(&gone.name)),
        |renamed| format!("renamed {} to {}", cyan(&gone.name), cyan(renamed)),
    )];
    if !gone.still_named_by.is_empty() {
        lines.push(yellow(&format!("these requests still name {}:", gone.name)));
        lines.extend(gone.still_named_by.iter().map(request));
    }
    lined(&lines)
}
