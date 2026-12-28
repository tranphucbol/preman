//! How a `websocket-request` run reads in a terminal (record 152): the messages were printed as they
//! came, so the report says how the connection ended and how many went each way.
//!
//! What the server wrote is never marked for [`crate::terminal`], so its control characters are escaped
//! in a pipe too: messages are printed between preman's own lines, and `--json` has them as they came.

use preman_errors::Exit;
use preman_http::invoke::NO_RESPONSE_STATUS;
use preman_protobuf::json::stringify;
use preman_runner::wire::SseFrame;
use preman_runner::{WebSocketHeading, WebSocketRunOutcome};
use serde_json::Value;

use crate::color::{bold, cyan, dim, green, red, yellow};
use crate::render::outcome::{
    JSON_INDENT, NO_RESPONSE_LABEL, header_entries, paint_json, parse_json, path_and_search,
    render_entries,
};
use crate::terminal::printable_line;

const WEBSOCKET_METHOD_LABEL: &str = "WS";
const BINARY_LABEL: &str = "binary, shown as base64:";
const CANCELLED: &str = "cancelled";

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
        target.push_str(&format!(" · protocol {protocol}"));
    }
    vec![
        format!(
            "{}  {}  {}",
            bold(&printable_line(&heading.path)),
            dim("→"),
            cyan(&printable_line(&call))
        ),
        dim(&printable_line(&target)),
    ]
}

fn laid_out(value: &Value) -> String {
    paint_json(stringify(value, JSON_INDENT))
}

/// One message: a JSON object or array laid out, other text as it came, bytes as base64.
pub fn websocket_message(frame: &SseFrame) -> String {
    if frame.base64 {
        return format!("{}\n{}", dim(BINARY_LABEL), frame.data);
    }
    match parse_json(&frame.data) {
        Some(value @ (Value::Object(_) | Value::Array(_))) => laid_out(&value),
        _ => frame.data.clone(),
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
            printable_line(label.trim())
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
    let headers = header_entries(&outcome.handshake.request_headers);
    render_entries("request headers", headers, out);
}

pub fn websocket_response_lines(
    outcome: &WebSocketRunOutcome,
    verbose: bool,
    out: &mut Vec<String>,
) {
    if let Some(failure) = &outcome.failure {
        out.push(red(&failure.message));
        for detail in &failure.details {
            out.push(dim(&format!("  {detail}")));
        }
    } else if let Some(close) = &outcome.close {
        let mut ended = format!("ended by {}", close.ended_by);
        if !close.reason.is_empty() {
            ended.push_str(&format!(" · {}", printable_line(&close.reason)));
        }
        out.push(dim(&ended));
    }
    let body = &outcome.handshake.body;
    if outcome.close.is_none() && !body.is_empty() {
        out.push(parse_json(body).map_or_else(|| body.clone(), |value| laid_out(&value)));
    }
    if verbose {
        let headers = header_entries(&outcome.handshake.headers);
        render_entries("response headers", headers, out);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terminal::settled;

    #[test]
    fn given_messages_with_control_characters_when_written_then_none_is_left_in_a_pipe_either() {
        for data in ["{\"a\":\"\\u001b[2J\u{9b}\"}", "\u{1b}[2J\u{9b}"] {
            let frame = SseFrame {
                seq: 1,
                at: 0.0,
                event: "received".to_owned(),
                data: data.to_owned(),
                id: String::new(),
                base64: false,
            };
            let written = settled(&websocket_message(&frame));
            assert!(written.contains("\\u001b[2J\\u009b"), "{written:?}");
            assert!(!written.contains(['\u{1b}', '\u{9b}']), "{written:?}");
        }
    }
}
