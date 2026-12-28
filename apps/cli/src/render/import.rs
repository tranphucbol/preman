//! `render/import.ts`: what an import wrote, and what it did not bring.

use preman_api::import::ImportPlan;
use preman_api::mutate::RequestKind;
use preman_protobuf::jsval::is_js_space;
use serde::Serialize;

use super::command::{aligned_lines, warning_lines};
use super::to_json;
use crate::color::{bold, cyan, dim, yellow};

const GRPC_LABEL: &str = "gRPC";
const WEBSOCKET_LABEL: &str = "WS";
const DEFAULT_METHOD: &str = "GET";

#[derive(Serialize)]
pub struct ImportReport<'a> {
    pub plan: &'a ImportPlan,
    /// The name the file carries, which `--name` may have overridden.
    pub name: String,
    /// The destination group's display path.
    pub destination: String,
    /// The written file, workspace-relative; `None` on a dry run.
    pub file: Option<String>,
}

/// The badge the app's sidebar would show: the HTTP verb, `gRPC` or `WS`.
fn label(plan: &ImportPlan) -> String {
    match plan.kind {
        RequestKind::Grpc => return GRPC_LABEL.to_string(),
        RequestKind::WebSocket => return WEBSOCKET_LABEL.to_string(),
        _ => {}
    }
    plan.request
        .get("method")
        .and_then(|m| m.as_str())
        .unwrap_or(DEFAULT_METHOD)
        .to_uppercase()
}

fn spec_lines(plan: &ImportPlan) -> Vec<String> {
    match &plan.specs {
        Some(specs) if !specs.entries.is_empty() => {
            std::iter::once(format!("  {}", bold("Protos")))
                .chain(
                    specs
                        .entries
                        .iter()
                        .map(|e| format!("    {}", dim(&e.declared))),
                )
                .collect()
        }
        _ => Vec::new(),
    }
}

/// The messages are files of their own, so the request's YAML does not show them.
fn message_lines(plan: &ImportPlan) -> Vec<String> {
    let rows: Vec<(String, String)> = plan
        .messages
        .iter()
        .map(|message| (message.name.clone(), message.content.clone()))
        .collect();
    aligned_lines(&bold("Messages"), &rows)
}

pub fn render_import(report: &ImportReport<'_>, json: bool) -> String {
    if json {
        return to_json(report);
    }
    let badge = cyan(&label(report.plan));
    let headline = match &report.file {
        None => format!(
            "Would import {badge} {} into {}",
            bold(&report.name),
            report.destination
        ),
        Some(file) => format!("Imported {badge} {} -> {file}", bold(&report.name)),
    };
    let dropped: Vec<(String, String)> = report
        .plan
        .dropped
        .iter()
        .map(|d| (d.flag.clone(), d.reason.clone()))
        .collect();
    let sections = [
        aligned_lines(&yellow("Not imported"), &dropped),
        warning_lines(&report.plan.warnings),
        spec_lines(report.plan),
        message_lines(report.plan),
    ];
    let mut lines = vec![headline];
    for section in sections.into_iter().filter(|s| !s.is_empty()) {
        lines.push(String::new());
        lines.extend(section);
    }
    if report.file.is_none() {
        lines.push(String::new());
        lines.push(
            report
                .plan
                .contents
                .trim_end_matches(is_js_space)
                .to_string(),
        );
    }
    lines.join("\n")
}
