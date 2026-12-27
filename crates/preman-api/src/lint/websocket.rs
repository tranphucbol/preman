//! A WebSocket request: what its run would refuse before it connects, and what the file says for
//! nothing (record 152).

use std::path::Path;

use preman_errors::PremanError;
use preman_http::target::{ResolveHttpUrlOptions, Schemes, resolve_http_url};
use preman_websocket::content::encode;
use preman_websocket::handshake::OWNED_HEADERS;
use preman_workspace::collections::RequestEntry;
use preman_workspace::limits::WEBSOCKET_LIMITS;
use preman_workspace::messages::{MessageEntry, pick_messages, read_messages};
use preman_workspace::schemas::WEBSOCKET_REQUEST;
use preman_yaml::Value;
use preman_yaml::check::Field;

use super::{LintFinding, LintSeverity, finding, header_keys, is_templated, rules, trim};

const URL_FIELD: &str = "url";
const MESSAGES_FIELD: &str = "messages";
const SEND_FIELD: &str = "preman.send";
const PREMAN_FIELD: &str = "preman";
const STOP_FIELD: &str = "stopAfter";
const RETRY_FIELD: &str = "settings.retryCount";
/// Keys preman reads in the shape of an HTTP request's. Postman has neither here.
const NOT_POSTMANS: [&str; 2] = ["auth", "scripts"];
/// The content types whose text must decode; a variable in one is only known at run time.
const ENCODED: [&str; 2] = ["hex", "base64"];

pub(super) fn lint_websocket(
    entry: &RequestEntry,
    request: &Value,
    root: &str,
) -> Vec<LintFinding> {
    let mut findings = lint_url(request);
    findings.extend(lint_messages(entry, request, root));
    findings.extend(WEBSOCKET_LIMITS.iter().filter_map(|limit| {
        let error = limit.read(request).err()?;
        Some(refused(rules::WEBSOCKET_LIMIT_INVALID, limit.path, error))
    }));
    findings.extend(lint_own_keys(request));
    let retries = request
        .get("settings")
        .and_then(|settings| settings.get("retryCount"));
    if matches!(retries, Some(Value::Num(count)) if *count > 0.0) {
        findings.push(finding(
            rules::WEBSOCKET_RETRY_IGNORED,
            LintSeverity::Warning,
            Some(RETRY_FIELD),
            "preman does not connect again after a failed or lost connection".to_owned(),
            "set settings.retryCount to 0, or keep it for Postman".to_owned(),
        ));
    }
    let authored = header_keys(request.get("headers"));
    for owned in OWNED_HEADERS {
        if authored.contains(&owned.to_lowercase()) {
            findings.push(finding(
                rules::WEBSOCKET_HEADER_IGNORED,
                LintSeverity::Warning,
                Some(&format!("headers.{owned}")),
                format!("{owned} is not sent: a WebSocket handshake sets it itself"),
                "delete the header".to_owned(),
            ));
        }
    }
    for key in NOT_POSTMANS {
        if request
            .get(key)
            .is_some_and(|value| !matches!(value, Value::Null))
        {
            findings.push(finding(
                rules::WEBSOCKET_POSTMAN_DROPS,
                LintSeverity::Warning,
                Some(key),
                format!(
                    "a Postman WebSocket request has no {key}; Postman may drop it when it saves this file"
                ),
                format!("save the file in preman only, or put {key} on the folder or the collection"),
            ));
        }
    }
    findings
}

/// Keys under `preman` that no run reads. The rest of the file is Postman's, which may know more keys
/// than preman does.
fn lint_own_keys(request: &Value) -> Vec<LintFinding> {
    let unknown = |value: Option<&Value>, fields: &'static [Field], path: &str| {
        let known: Vec<&str> = fields.iter().map(|field| field.key).collect();
        value
            .and_then(Value::as_map)
            .into_iter()
            .flat_map(|map| map.iter())
            .filter(|(key, _)| !known.contains(&key.as_str()))
            .map(|(key, _)| {
                finding(
                    rules::WEBSOCKET_UNKNOWN_KEY,
                    LintSeverity::Warning,
                    Some(&format!("{path}.{key}")),
                    format!("a WebSocket request has no \"{path}.{key}\", so a run ignores it"),
                    format!("remove it, or use one of: {}", known.join(", ")),
                )
            })
            .collect::<Vec<_>>()
    };
    let own = request.get(PREMAN_FIELD);
    let declared = WEBSOCKET_REQUEST.field(PREMAN_FIELD);
    let stop = declared.and_then(|own| own.schema.field(STOP_FIELD));
    let mut findings = unknown(
        own,
        declared.map_or(&[], |own| own.schema.fields()),
        PREMAN_FIELD,
    );
    findings.extend(unknown(
        own.and_then(|own| own.get(STOP_FIELD)),
        stop.map_or(&[], |stop| stop.schema.fields()),
        &format!("{PREMAN_FIELD}.{STOP_FIELD}"),
    ));
    findings
}

/// What the run stops at, in the run's own words.
fn refused(rule: &'static str, field: &str, error: PremanError) -> LintFinding {
    let remedy = if error.details.is_empty() {
        format!("correct {field}")
    } else {
        error.details.join("; ")
    };
    finding(
        rule,
        LintSeverity::Error,
        Some(field),
        error.message,
        remedy,
    )
}

fn lint_url(request: &Value) -> Vec<LintFinding> {
    let url = request
        .get(URL_FIELD)
        .and_then(Value::as_str)
        .unwrap_or_default();
    if trim(url).is_empty() {
        return vec![finding(
            rules::WEBSOCKET_URL_INVALID,
            LintSeverity::Error,
            Some(URL_FIELD),
            "url is empty, so there is no server to connect to".to_owned(),
            "write a ws:// or wss:// url, or run with --url".to_owned(),
        )];
    }
    if is_templated(url) {
        return Vec::new();
    }
    resolve_http_url(&ResolveHttpUrlOptions {
        raw_url: url.to_owned(),
        override_url: None,
        tls_override: None,
        schemes: Schemes::WebSocket,
    })
    .err()
    .map(|error| refused(rules::WEBSOCKET_URL_INVALID, URL_FIELD, error))
    .into_iter()
    .collect()
}

fn lint_messages(entry: &RequestEntry, request: &Value, root: &str) -> Vec<LintFinding> {
    let folder = request.get(MESSAGES_FIELD).and_then(Value::as_str);
    let saved = match read_messages(Path::new(root), entry, folder) {
        Ok(saved) => saved,
        Err(error) => {
            return vec![refused(
                rules::WEBSOCKET_MESSAGES_FOLDER,
                MESSAGES_FIELD,
                error,
            )];
        }
    };
    let mut findings = Vec::new();
    if saved.no_folder {
        findings.push(finding(
            rules::WEBSOCKET_MESSAGES_FOLDER,
            LintSeverity::Warning,
            Some(MESSAGES_FIELD),
            format!(
                "messages names \"{}\", which is not there, so the request has no saved messages",
                folder.unwrap_or_default()
            ),
            "correct the path, or delete messages".to_owned(),
        ));
    }
    let whole = saved.unreadable.is_empty();
    findings.extend(
        saved
            .unreadable
            .into_iter()
            .map(|error| refused(rules::WEBSOCKET_MESSAGE_INVALID, MESSAGES_FIELD, error)),
    );
    findings.extend(saved.messages.iter().filter_map(lint_content));
    // With a file that does not read, a name may be that file's.
    if whole {
        let names = request
            .get(PREMAN_FIELD)
            .and_then(|own| own.get("send"))
            .map_or(&[][..], |send| match send {
                Value::Seq(names) => names,
                _ => &[],
            });
        let mut told = Vec::new();
        for name in names.iter().filter_map(Value::as_str) {
            if told.contains(&name) {
                continue;
            }
            told.push(name);
            if let Err(error) = pick_messages(entry, &saved.messages, &[name.to_owned()]) {
                findings.push(refused(rules::WEBSOCKET_MESSAGE_UNKNOWN, SEND_FIELD, error));
            }
        }
    }
    findings
}

fn lint_content(message: &MessageEntry) -> Option<LintFinding> {
    if ENCODED.contains(&message.content_type.as_str()) && is_templated(&message.content) {
        return None;
    }
    let subject = format!("message \"{}\"", message.name);
    let error = encode(&subject, &message.content_type, &message.content).err()?;
    Some(refused(
        rules::WEBSOCKET_MESSAGE_INVALID,
        MESSAGES_FIELD,
        error.with_details([format!("correct {}", message.file)]),
    ))
}
