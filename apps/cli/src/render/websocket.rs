//! How a `websocket-request` run reads in a terminal (record 152): the messages were printed as they
//! came, so the report says how the connection ended and how many went each way.
//!
//! What the server wrote is printed with its control characters escaped: a message or a close
//! reason must not move the cursor or clear the screen. `--json` keeps the text as it came.

use indexmap::IndexMap;
use preman_errors::Exit;
use preman_http::invoke::NO_RESPONSE_STATUS;
use preman_runner::wire::SseFrame;
use preman_runner::{WebSocketHeading, WebSocketRunOutcome};
use preman_scripts::send::HeaderValue;
use serde_json::Value;

use crate::color::{bold, cyan, dim, green, red, yellow};
use crate::render::outcome::{
    NO_RESPONSE_LABEL, colorize_json, header_entries, parse_json, path_and_search, render_entries,
};

const WEBSOCKET_METHOD_LABEL: &str = "WS";
const BINARY_LABEL: &str = "binary, shown as base64:";
const CANCELLED: &str = "cancelled";

const ESCAPE: char = '\u{1b}';

/// `text` with every control character but a tab and a line break written as `\u001b`.
fn printable(text: &str) -> String {
    let mut shown = String::with_capacity(text.len());
    let mut rest = text.chars().peekable();
    while let Some(next) = rest.next() {
        let breaks = matches!(next, '\n' | '\t') || (next == '\r' && rest.peek() == Some(&'\n'));
        if next.is_control() && !breaks {
            shown.push_str(&format!("\\u{:04x}", u32::from(next)));
        } else {
            shown.push(next);
        }
    }
    shown
}

/// [`printable`] for text that is already coloured and holds no ESC of the server's: laid-out JSON
/// escapes it, and an HTTP header cannot carry one.
fn printable_coloured(text: &str) -> String {
    text.split(ESCAPE)
        .map(printable)
        .collect::<Vec<_>>()
        .join(&ESCAPE.to_string())
}

fn shown_json(value: &Value) -> String {
    printable_coloured(&colorize_json(Some(value)))
}

fn render_headers(label: &str, headers: &IndexMap<String, HeaderValue>, out: &mut Vec<String>) {
    let mut lines = Vec::new();
    render_entries(label, header_entries(headers), &mut lines);
    out.extend(lines.iter().map(|line| printable_coloured(line)));
}

pub fn websocket_heading(path: &str, outcome: &WebSocketRunOutcome) -> WebSocketHeading {
    WebSocketHeading {
        path: path.to_owned(),
        url: outcome.handshake.url.clone(),
        target: outcome.target.clone(),
        protocol: outcome.protocol.clone(),
    }
}

/// The two lines naming a connection: path and url, then the server and the protocol it picked.
pub fn websocket_header_lines(heading: &WebSocketHeading) -> Vec<String> {
    let tls = if heading.target.tls {
        "tls"
    } else {
        "plaintext"
    };
    let call = format!("{WEBSOCKET_METHOD_LABEL} {}", path_and_search(&heading.url));
    let mut target = format!(
        "target {} [{tls}] ({})",
        heading.target.origin, heading.target.source
    );
    if let Some(protocol) = &heading.protocol {
        target.push_str(&format!(" · protocol {}", printable(protocol)));
    }
    vec![
        format!("{}  {}  {}", bold(&heading.path), dim("→"), cyan(&call)),
        dim(&target),
    ]
}

/// One message: a JSON object or array laid out, other text as it came, bytes as base64.
pub fn websocket_message(frame: &SseFrame) -> String {
    if frame.base64 {
        return format!("{}\n{}", dim(BINARY_LABEL), frame.data);
    }
    match parse_json(&frame.data) {
        Some(value @ (Value::Object(_) | Value::Array(_))) => shown_json(&value),
        _ => printable(&frame.data),
    }
}

/// The code the connection closed with and the counts, or how the handshake was refused.
pub fn websocket_label(outcome: &WebSocketRunOutcome) -> String {
    let handshake = &outcome.handshake;
    match &outcome.close {
        Some(close) => format!(
            "{} · sent {}, received {}",
            close.code, outcome.sent, outcome.received
        ),
        None if handshake.status_code == NO_RESPONSE_STATUS => NO_RESPONSE_LABEL.to_owned(),
        None => {
            let label = format!("{} {}", handshake.status_code, handshake.status_message);
            printable(label.trim())
        }
    }
}

pub fn websocket_status_label(outcome: &WebSocketRunOutcome, exit: Exit, ms: &str) -> String {
    let label = websocket_label(outcome);
    let cancelled = outcome
        .close
        .as_ref()
        .is_some_and(|close| close.ended_by == CANCELLED);
    let mark = match exit {
        Exit::Ok if cancelled => yellow(&format!("■ {label}")),
        Exit::Ok => green(&format!("✓ {label}")),
        Exit::Transport => red(&format!("✗ {label}")),
        _ => yellow(&format!("✗ {label}")),
    };
    format!("{mark} {}", dim(ms))
}

/// Under `--verbose`: the handshake's headers. The messages were printed as they were sent.
pub fn websocket_request_lines(outcome: &WebSocketRunOutcome, out: &mut Vec<String>) {
    render_headers("request headers", &outcome.handshake.request_headers, out);
}

pub fn websocket_response_lines(
    outcome: &WebSocketRunOutcome,
    verbose: bool,
    out: &mut Vec<String>,
) {
    if let Some(failure) = &outcome.failure {
        out.push(red(&printable(&failure.message)));
        for detail in &failure.details {
            out.push(dim(&format!("  {}", printable(detail))));
        }
    } else if let Some(close) = &outcome.close {
        let mut ended = format!("ended by {}", close.ended_by);
        if !close.reason.is_empty() {
            ended.push_str(&format!(" · {}", printable(&close.reason)));
        }
        out.push(dim(&ended));
    }
    let body = &outcome.handshake.body;
    if outcome.close.is_none() && !body.is_empty() {
        out.push(parse_json(body).map_or_else(|| printable(body), |value| shown_json(&value)));
    }
    if verbose {
        render_headers("response headers", &outcome.handshake.headers, out);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn given_control_characters_when_printed_then_all_but_tabs_and_line_breaks_are_escaped() {
        assert_eq!(
            printable("a\tb\r\nc\nd\re\u{1b}[2J\u{7f}\u{9b}é"),
            "a\tb\r\nc\nd\\u000de\\u001b[2J\\u007f\\u009bé"
        );
    }

    #[test]
    fn given_json_with_control_characters_when_printed_then_none_is_left() {
        let value = serde_json::json!({ "a": "\u{1b}[2J\u{9b}" });
        assert!(!shown_json(&value).contains(['\u{1b}', '\u{9b}']));
    }
}
