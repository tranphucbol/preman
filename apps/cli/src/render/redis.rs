//! How a `redis-request` run reads in a terminal (record 138): the connection above, the reply
//! below as its kind asks for, the server's refusal in its own words.

use preman_errors::Exit;
use preman_redis::Reply;
use preman_runner::RedisRunOutcome;
use serde_json::Value;

use crate::color::{bold, cyan, dim, green, red, yellow};
use crate::terminal::{data, printable_line};
use crate::text::{pad_end, pad_start, utf16_len};

const REDIS_METHOD_LABEL: &str = "REDIS";
const NIL_LABEL: &str = "nil";
const EMPTY_LABEL: &str = "empty";
const BASE64_LABEL: &str = "not text, shown as base64:";
const TRUNCATED_LABEL: &str = "the rest was not read";
const COLUMN_GAP: &str = "  ";

/// The heading: which request, on which connection, at which url.
pub fn redis_header_lines(path: &str, outcome: &RedisRunOutcome) -> Vec<String> {
    let call = format!("{REDIS_METHOD_LABEL} {}", outcome.connection);
    // The server names itself once connected; before that the url is all there is.
    let target = match &outcome.result {
        Some(result) => format!("{} at {}", printable_line(&result.server), outcome.url),
        None => outcome.url.clone(),
    };
    vec![
        format!("{}  {}  {}", bold(path), dim("→"), cyan(&call)),
        dim(&target),
    ]
}

/// What the status line says after the mark: the status, then what kind of reply came.
pub fn redis_label(outcome: &RedisRunOutcome) -> String {
    match &outcome.result {
        Some(result) => format!("{} {}", outcome.status(), result.reply.summary()),
        None => outcome.status().to_owned(),
    }
}

pub fn redis_status_label(outcome: &RedisRunOutcome, exit: Exit, ms: &str) -> String {
    let label = redis_label(outcome);
    let mark = if outcome.failure.is_some() {
        red(&format!("✗ {label}"))
    } else if exit == Exit::Ok {
        green(&format!("✓ {label}"))
    } else {
        yellow(&format!("✗ {label}"))
    };
    format!("{mark} {}", dim(ms))
}

/// Under `--verbose`: the command as the server received it, a password in it masked.
pub fn redis_request_lines(outcome: &RedisRunOutcome, out: &mut Vec<String>) {
    out.push(dim(&format!("request command: {}", outcome.command)));
}

pub fn redis_response_lines(outcome: &RedisRunOutcome, out: &mut Vec<String>) {
    if let Some(result) = &outcome.result {
        reply_lines(&result.reply, out);
        if result.truncated {
            out.push(dim(TRUNCATED_LABEL));
        }
    }
    if let Some(failure) = &outcome.failure {
        out.push(red(&failure.message));
        for detail in &failure.details {
            out.push(dim(&format!("  {detail}")));
        }
    }
}

/// A list one numbered item to a line, a map one field to a line, and anything else as it is.
fn reply_lines(reply: &Reply, out: &mut Vec<String>) {
    match reply {
        Reply::Array(items) | Reply::Set(items) => {
            let width = items.len().to_string().len();
            out.extend(items.iter().enumerate().map(|(index, item)| {
                let place = pad_start(&(index + 1).to_string(), width);
                format!("{}{COLUMN_GAP}{}", dim(&place), one_line(item))
            }));
            if items.is_empty() {
                out.push(dim(EMPTY_LABEL));
            }
        }
        Reply::Map(pairs) => {
            let names: Vec<String> = pairs.iter().map(|(name, _)| one_line(name)).collect();
            let width = names.iter().map(|name| utf16_len(name)).max().unwrap_or(0);
            out.extend(names.iter().zip(pairs).map(|(name, (_, value))| {
                format!(
                    "{}{COLUMN_GAP}{}",
                    bold(&pad_end(name, width)),
                    one_line(value)
                )
            }));
            if pairs.is_empty() {
                out.push(dim(EMPTY_LABEL));
            }
        }
        Reply::Null => out.push(dim(NIL_LABEL)),
        Reply::Bulk(bytes) if std::str::from_utf8(bytes).is_err() => {
            out.push(dim(BASE64_LABEL));
            out.push(one_line(reply));
        }
        _ => match reply.plain() {
            Value::String(text) => out.extend(data(&text).split('\n').map(str::to_owned)),
            other => out.push(other.to_string()),
        },
    }
}

/// A reply inside another: text as it is with its breaks escaped, the rest as compact JSON.
fn one_line(reply: &Reply) -> String {
    match reply.plain() {
        Value::Null => dim(NIL_LABEL),
        Value::String(text) => printable_line(&text).replace('\t', "\\t"),
        other => other.to_string(),
    }
}
