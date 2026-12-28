//! `render/env.ts`.

use preman_api::environments::{EnvironmentView, EnvironmentWrite};
use serde_json::json;

use super::to_json;
use crate::color::{bold, cyan, dim, yellow};
use crate::terminal::{lined, one_line};
use crate::text::js_sorted;

pub fn render_environment(env: &EnvironmentView, json: bool) -> String {
    if json {
        return to_json(&json!({ "name": env.name, "file": env.file, "values": env.values }));
    }
    let mut lines = vec![bold(&env.name), dim(&env.file), String::new()];
    if env.values.is_empty() {
        lines.push(yellow("(no variables)"));
    }
    for key in js_sorted(env.values.keys()) {
        let value = &env.values[key];
        let shown = if value.is_empty() {
            dim("(empty)")
        } else {
            value.clone()
        };
        lines.push(format!("  {} = {shown}", cyan(key)));
    }
    lined(&lines)
}

pub fn render_environment_set(write: &EnvironmentWrite, json: bool) -> String {
    if json {
        return to_json(write);
    }
    // The value is what the user just typed, and is shown as typed.
    format!(
        "set {}={} in {}",
        cyan(&one_line(&write.key)),
        write.value,
        one_line(&format!(
            "{} {}",
            write.name,
            dim(&format!("({})", write.file))
        ))
    )
}
