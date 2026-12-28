//! `task/http-request@2`: one saved request, run by the runner as `preman run` runs it. Its
//! request variables are the run's local scope (`--var`'s), each fed by a port or by its own
//! value; the response goes out of `success`, a transport or business failure out of `failure`
//! when something is connected there, else it fails the run.

use std::borrow::Cow;
use std::path::Path;

use futures::future::LocalBoxFuture;
use indexmap::IndexMap;
use preman_errors::{Exit, PremanError};
use preman_runner::RunOutcome;
use preman_runner::events::flatten_headers;
use preman_scripts::TestStatus;
use preman_workspace::collections::RequestEntry;
use preman_workspace::messages::{MESSAGES_KEY, read_messages};
use preman_workspace::request_file::WEBSOCKET_KIND;
use serde_json::{Map, Value, json};

use super::as_text;
use super::vars::{self, Variables};
use crate::engine::{Inputs, NodeCtx, NodeError, PortDef, Ports, RequestJob, WorkspaceView};
use crate::file::RawNode;
use crate::kind::{
    Behaviour, CompiledNode, Concurrency, DynamicPorts, FieldKind, FieldSpec, FireRule, Glyph,
    KindDescriptor, NodeKind, PaletteGroup, PortRole, PortSide, PortSource, PortSpec, Role,
    ValueShape, text,
};
use crate::wire::{FailedTest, SettingLayer};

const ELEMENT: &str = "element";
const VARIABLES: &str = "requestVariables";
const VARIABLE_PREFIX: &str = "requestVariables|";
const PARSE_BODY: &str = "parseBody";
const IGNORE_TESTS: &str = "ignoreTestResults";
/// Postman's "Allow scripts to update environment variables". A block without it takes the
/// flow's, then the workspace's, then Postman's default, which is on (record 115).
const SCRIPTS_WRITE: &str = "scriptsModifyEnvVars";
/// What a new request block starts with. `trackGlobalEnvironment`, which every Postman block has,
/// is kept for Postman and read by nothing here. No `scriptsModifyEnvVars`: a new block takes the
/// flow's and the workspace's say until someone sets its own (record 115).
const STARTS: &str = r#"{"trackGlobalEnvironment":true}"#;
const SUCCESS: &str = "success";
const FAILURE: &str = "failure";
/// Postman's port for "run after": the samples connect it without a value.
const TRIGGER: &str = "@";
const PARSE_AUTO: &str = "auto";
const PARSE_JSON: &str = "json";
const PARSE_TEXT: &str = "text";
/// A Kafka request's `status`, as the runner names it for the window and `pm.response.status`.
const KAFKA_WRITTEN: &str = "WRITTEN";
const KAFKA_READ: &str = "READ";
const KAFKA_FAILED: &str = "FAILED";
/// The parts of a request file that are sent, so whose `{{variables}}` it uses: not its scripts,
/// docs or settings.
const SENT_PARTS: [&str; 8] = [
    "url",
    "queryParams",
    "pathVariables",
    "headers",
    "body",
    "auth",
    "metadata",
    "message",
];
/// A row the request keeps but does not send.
const DISABLED: &str = "disabled";
/// The mark of a dynamic variable, `{{$guid}}`: it has no value to feed.
const DYNAMIC: &str = "$";
/// A used variable no entry names gets the port `requestVariables|{{name}}`: braces no entry id
/// has, so the two never meet.
const USED_OPEN: &str = "{{";
const USED_CLOSE: &str = "}}";

static DESCRIPTOR: KindDescriptor = KindDescriptor {
    type_id: text("task/http-request@2"),
    title: text("Request"),
    group: PaletteGroup::Requests,
    behaviour: Behaviour::Task,
    inputs: Cow::Borrowed(&[PortSpec {
        id: text(TRIGGER),
        label: text("Run after"),
        role: PortRole::Trigger,
        required: false,
        shape: ValueShape::Any,
    }]),
    outputs: Cow::Borrowed(&[
        PortSpec {
            id: text(SUCCESS),
            label: text("Response"),
            role: PortRole::Data,
            required: false,
            shape: ValueShape::Object,
        },
        PortSpec {
            id: text(FAILURE),
            label: text("Failure"),
            role: PortRole::Data,
            required: false,
            shape: ValueShape::Object,
        },
    ]),
    dynamic_ports: Cow::Borrowed(&[DynamicPorts {
        side: PortSide::Input,
        prefix: text(VARIABLE_PREFIX),
        shape: ValueShape::Text,
        source: PortSource::ConfigList {
            list: text(VARIABLES),
            label: text("key"),
        },
        modes: Some(vars::MODES),
    }]),
    fields: Cow::Borrowed(&[
        FieldSpec {
            key: text(ELEMENT),
            label: text("Request"),
            kind: FieldKind::RequestRef,
            required: true,
            help: None,
        },
        FieldSpec {
            key: text("environment"),
            label: text("Environment"),
            kind: FieldKind::EnvironmentRef,
            required: false,
            help: None,
        },
        FieldSpec {
            key: text(PARSE_BODY),
            label: text("Parse body"),
            kind: FieldKind::Choice {
                options: Cow::Borrowed(&[text(PARSE_AUTO), text(PARSE_JSON), text(PARSE_TEXT)]),
                labels: Cow::Borrowed(&[]),
            },
            required: false,
            help: None,
        },
        FieldSpec {
            key: text(VARIABLES),
            label: text("Request variables"),
            kind: FieldKind::KeyValues,
            required: false,
            help: None,
        },
        FieldSpec {
            key: text(SCRIPTS_WRITE),
            label: text("Allow scripts to update environment variables"),
            kind: FieldKind::Layered,
            required: false,
            help: Some(text(
                "What its scripts set with pm.environment.set is written to the run's environment, for the blocks after it and the next run. Its request variables never are. Unset, it takes the flow's setting, then the workspace's, then on.",
            )),
        },
        FieldSpec {
            key: text(IGNORE_TESTS),
            label: text("Ignore test results"),
            kind: FieldKind::Bool,
            required: false,
            help: None,
        },
    ]),
    feature: None,
    item_noun: None,
    summary_field: None,
    aliases: Cow::Borrowed(&[]),
    blurb: text("Send a saved request"),
    glyph: Glyph::Group,
    fire: FireRule::All,
    concurrency: Concurrency::Serial,
    role: Role::Router,
    starts: Some(text(STARTS)),
};

pub struct Request;

struct RequestNode {
    ports: Ports,
    file: String,
    name: String,
    variables: Variables,
    parse_body: String,
    ignore_tests: bool,
    saves: bool,
    /// Where `saves` came from, for the note a refused write leaves.
    saves_from: SettingLayer,
}

impl NodeKind for Request {
    fn descriptor(&self) -> &'static KindDescriptor {
        &DESCRIPTOR
    }

    fn compile(
        &self,
        node: &RawNode,
        ws: &WorkspaceView<'_>,
    ) -> Result<Box<dyn CompiledNode>, PremanError> {
        let config = node.config();
        let entry = ws.resolve_request(&config[ELEMENT])?;
        let mut ports = Ports::of(&DESCRIPTOR);
        let (variable_ports, mut variables) =
            Variables::compile(node, ws, VARIABLES, VARIABLE_PREFIX, "request variable")?;
        ports.inputs.extend(variable_ports);
        // As in Postman, every variable the request uses is an input, set or not.
        let listed: Vec<String> = variables.keys().map(str::to_owned).collect();
        for name in used_variables(ws, &entry) {
            if listed.contains(&name) {
                continue;
            }
            let port = used_port(&name);
            ports.inputs.push(PortDef::new(
                port.clone(),
                name.clone(),
                PortRole::Data,
                false,
            ));
            variables.imply(port, &name);
        }
        let parse_body = config
            .get(PARSE_BODY)
            .and_then(Value::as_str)
            .filter(|mode| !mode.is_empty())
            .unwrap_or(PARSE_AUTO)
            .to_owned();
        if ![PARSE_AUTO, PARSE_JSON, PARSE_TEXT].contains(&parse_body.as_str()) {
            return Err(PremanError::new(format!(
                "parseBody \"{parse_body}\" is not one of {PARSE_AUTO}, {PARSE_JSON}, {PARSE_TEXT}"
            )));
        }
        let (saves, saves_from) = ws
            .scripts_write()?
            .of(config.get(SCRIPTS_WRITE).and_then(Value::as_bool));
        Ok(Box::new(RequestNode {
            ports,
            file: entry.file.clone(),
            name: entry.name.clone(),
            variables,
            parse_body,
            ignore_tests: config
                .get(IGNORE_TESTS)
                .and_then(Value::as_bool)
                .unwrap_or(false),
            saves,
            saves_from,
        }))
    }
}

/// The port of a variable the request uses that no entry of its list names.
fn used_port(name: &str) -> String {
    format!("{VARIABLE_PREFIX}{USED_OPEN}{name}{USED_CLOSE}")
}

/// The `{{variables}}` the request in `file` uses where it is sent from: its URL, params,
/// headers, body in any mode, auth, a gRPC call's metadata and message, and the saved messages a
/// WebSocket request sends, but not a disabled row. Each once, in the file's order, without the dynamic ones. Text is scanned as text, so a raw body that is not
/// JSON (`"id": {{id}}`) reads as well as one that is. A file that does not read gives none: the
/// run says why.
pub(crate) fn used_variables(ws: &WorkspaceView<'_>, request: &RequestEntry) -> Vec<String> {
    let root = Path::new(&ws.workspace.root);
    let Ok(text) = std::fs::read_to_string(root.join(&request.file)) else {
        return Vec::new();
    };
    let Ok(doc) = preman_yaml::parse::parse(&text, preman_yaml::parse::Mode::Lenient) else {
        return Vec::new();
    };
    let mut names = Vec::new();
    if let preman_yaml::Value::Map(parts) = &doc {
        for (part, value) in parts.iter() {
            if SENT_PARTS.contains(&part.as_str()) {
                collect_used(value, &mut names);
            }
        }
    }
    if request.kind == WEBSOCKET_KIND {
        for content in sent_messages(root, request, &doc) {
            tokens_used(&content, &mut names);
        }
    }
    names
}

/// What the messages named in `preman.send` hold, in its order, as the run fills them in: JSON goes
/// out without its comments, so a variable in one is no input.
fn sent_messages(root: &Path, request: &RequestEntry, doc: &preman_yaml::Value) -> Vec<String> {
    use preman_yaml::Value::{Seq, Str};
    const JSON: &str = "json";
    let named = doc.get(MESSAGES_KEY).and_then(preman_yaml::Value::as_str);
    let names: Vec<String> = match doc.get("preman").and_then(|own| own.get("send")) {
        Some(Seq(names)) => names
            .iter()
            .filter_map(preman_yaml::Value::js_string)
            .collect(),
        Some(Str(one)) => vec![one.clone()],
        _ => return Vec::new(),
    };
    let Ok(saved) = read_messages(root, request, named) else {
        return Vec::new();
    };
    names
        .iter()
        .filter_map(|name| saved.messages.iter().find(|message| message.name == *name))
        .map(|message| {
            let written = message.content.clone();
            if message.content_type != JSON {
                return written;
            }
            // Text whose comments cannot be told apart fails the run, which says why.
            preman_json::mask_comments(written.clone()).unwrap_or(written)
        })
        .collect()
}

fn tokens_used(text: &str, names: &mut Vec<String>) {
    let mut rest = text;
    while let Some((_, end, inner)) = preman_vars::interpolate::next_token(rest) {
        let name = inner.trim();
        if !name.is_empty() && !name.starts_with(DYNAMIC) && !names.iter().any(|seen| seen == name)
        {
            names.push(name.to_owned());
        }
        rest = &rest[end..];
    }
}

fn collect_used(value: &preman_yaml::Value, names: &mut Vec<String>) {
    match value {
        preman_yaml::Value::Str(text) => tokens_used(text, names),
        preman_yaml::Value::Seq(items) => {
            for item in items {
                let disabled = item
                    .get(DISABLED)
                    .is_some_and(|flag| matches!(flag, preman_yaml::Value::Bool(true)));
                if !disabled {
                    collect_used(item, names);
                }
            }
        }
        preman_yaml::Value::Map(map) => {
            for (key, inner) in map.iter() {
                tokens_used(key, names);
                collect_used(inner, names);
            }
        }
        _ => {}
    }
}

impl RequestNode {
    /// The request's variables as the runner takes them, each as text.
    fn variables(
        &self,
        ctx: &NodeCtx,
        inputs: &Inputs,
    ) -> Result<IndexMap<String, String>, PremanError> {
        let vars = self.variables.resolve(ctx, inputs)?;
        Ok(vars
            .into_iter()
            .map(|(key, value)| (key, as_text(&value)))
            .collect())
    }

    fn body(&self, raw: &str) -> Result<Value, PremanError> {
        match self.parse_body.as_str() {
            PARSE_TEXT => Ok(Value::String(raw.to_owned())),
            PARSE_JSON => serde_json::from_str(raw).map_err(|error| {
                PremanError::new(format!(
                    "{}: the response body is not JSON: {error}",
                    self.name
                ))
            }),
            _ => Ok(serde_json::from_str(raw).unwrap_or_else(|_| Value::String(raw.to_owned()))),
        }
    }

    /// The response as the next node reads it: `status`, `headers`, `body`, `time`, `tests`.
    fn packet(&self, outcome: &RunOutcome) -> Result<Value, PremanError> {
        let tests: Vec<Value> = outcome
            .report()
            .tests
            .iter()
            .map(|test| json!({ "name": test.name, "status": test_status(test.status) }))
            .collect();
        Ok(match outcome {
            RunOutcome::Http(http) => {
                let invoke = &http.invoke;
                let headers: Map<String, Value> = flatten_headers(&invoke.headers)
                    .into_iter()
                    .map(|(name, value)| (name, Value::String(value)))
                    .collect();
                json!({
                    "status": invoke.status_code,
                    "statusText": invoke.status_message,
                    "headers": headers,
                    "body": self.body(&invoke.body)?,
                    "time": invoke.duration_ms,
                    "tests": tests,
                })
            }
            RunOutcome::Grpc(grpc) => json!({
                "status": grpc.invoke.code_name,
                "returnCode": grpc.return_code,
                "headers": grpc.invoke.metadata,
                // A stream's body is its kept messages, as the window's Body tab shows them.
                "body": match &grpc.stream {
                    Some(stream) => Value::Array(stream.kept.clone()),
                    None => grpc.invoke.response.clone().unwrap_or(Value::Null),
                },
                "time": grpc.invoke.duration_ms,
                "tests": tests,
            }),
            RunOutcome::Kafka(kafka) => {
                // A consumer's body is what its scripts saw as `pm.response.json()`.
                let (records, done): (Vec<Value>, _) = if kafka.consumer {
                    (
                        kafka
                            .read
                            .as_ref()
                            .map(|read| read.messages())
                            .unwrap_or_default(),
                        KAFKA_READ,
                    )
                } else {
                    (
                        kafka.written.iter().map(|w| w.to_json()).collect(),
                        KAFKA_WRITTEN,
                    )
                };
                json!({
                    "status": if kafka.failure.is_none() { done } else { KAFKA_FAILED },
                    "headers": {},
                    "body": records,
                    "time": kafka.duration_ms,
                    "tests": tests,
                })
            }
            // The body is the rows, as the request's own scripts saw them.
            RunOutcome::Sql(sql) => json!({
                "status": sql.status(),
                "headers": {},
                "body": sql.records(),
                "time": sql.duration_ms,
                "tests": tests,
            }),
            // The body is the reply, as the request's own scripts saw it.
            RunOutcome::Redis(redis) => json!({
                "status": redis.status(),
                "headers": {},
                "body": redis.value(),
                "time": redis.duration_ms,
                "tests": tests,
            }),
            // The body is the received messages, or what a server that refused answered. The status
            // is the code the connection closed with, or the refusal's.
            RunOutcome::WebSocket(socket) => {
                let headers: Map<String, Value> = flatten_headers(&socket.handshake.headers)
                    .into_iter()
                    .map(|(name, value)| (name, Value::String(value)))
                    .collect();
                json!({
                    "status": socket.close.as_ref().map_or(
                        i64::from(socket.handshake.status_code),
                        |close| i64::from(close.code),
                    ),
                    "headers": headers,
                    "body": match &socket.close {
                        Some(_) => socket.kept.iter().map(|m| m.data.clone()).collect(),
                        None => self.body(&socket.handshake.body)?,
                    },
                    "time": socket.duration_ms,
                    "tests": tests,
                    // Null when the connection never opened.
                    "close": socket.close.as_ref().map(|close| json!({
                        "code": close.code,
                        "reason": close.reason,
                        "endedBy": close.ended_by,
                    })),
                })
            }
        })
    }
}

fn test_status(status: TestStatus) -> &'static str {
    match status {
        TestStatus::Passed => "passed",
        TestStatus::Failed => "failed",
        TestStatus::Skipped => "skipped",
    }
}

/// What went wrong on the wire or in the business answer, as the stop sentence says it.
fn failure_message(outcome: &RunOutcome) -> String {
    match outcome {
        RunOutcome::Http(http) if !http.invoke.message.is_empty() => http.invoke.message.clone(),
        RunOutcome::Http(http) => format!(
            "HTTP {} {}",
            http.invoke.status_code, http.invoke.status_message
        ),
        RunOutcome::Grpc(grpc) => match &grpc.return_code {
            Some(code) => format!("return code {code}"),
            None => format!("{} {}", grpc.invoke.code_name, grpc.invoke.message),
        },
        RunOutcome::Kafka(kafka) => kafka
            .failure
            .as_ref()
            .map_or_else(String::new, |failure| failure.message.clone()),
        RunOutcome::Sql(sql) => sql
            .failure
            .as_ref()
            .map_or_else(String::new, |failure| failure.message.clone()),
        RunOutcome::Redis(redis) => redis
            .failure
            .as_ref()
            .map_or_else(String::new, |failure| failure.message.clone()),
        RunOutcome::WebSocket(socket) => socket
            .failure
            .as_ref()
            .map_or_else(String::new, |failure| failure.message.clone()),
    }
}

fn tests_failed(outcome: &RunOutcome) -> NodeError {
    let tests = &outcome.report().tests;
    let failed: Vec<_> = tests
        .iter()
        .filter(|test| test.status == TestStatus::Failed)
        .collect();
    NodeError::TestsFailed {
        failed: u32::try_from(failed.len()).unwrap_or(u32::MAX),
        total: u32::try_from(tests.len()).unwrap_or(u32::MAX),
        first: failed.first().map(|test| FailedTest {
            name: test.name.clone(),
            error: test.error.clone().unwrap_or_default(),
        }),
    }
}

impl CompiledNode for RequestNode {
    fn ports(&self) -> Ports {
        self.ports.clone()
    }

    fn name(&self) -> Option<String> {
        Some(self.name.clone())
    }

    fn fire<'a>(
        &'a self,
        ctx: &'a NodeCtx,
        inputs: Inputs,
    ) -> LocalBoxFuture<'a, Result<(), NodeError>> {
        Box::pin(async move {
            let vars = self.variables(ctx, &inputs)?;
            let result = ctx
                .run_request(RequestJob {
                    file: self.file.clone(),
                    vars,
                    save: self.saves,
                    save_from: self.saves_from,
                })
                .await;
            let result = match result {
                Err(_) if ctx.stopped() => return Err(NodeError::Stopped),
                other => other?,
            };
            let Some(outcome) = result.outcome else {
                return Err(PremanError::new(format!("{} did not run", self.name))
                    .with_exit_code(result.exit_code)
                    .into());
            };
            if ctx.stopped() {
                return Err(NodeError::Stopped);
            }
            match outcome.exit_code() {
                Exit::Ok => ctx.emit(SUCCESS, self.packet(&outcome)?),
                Exit::Test if self.ignore_tests => ctx.emit(SUCCESS, self.packet(&outcome)?),
                Exit::Test => return Err(tests_failed(&outcome)),
                exit @ (Exit::Transport | Exit::Business) => {
                    if ctx.is_connected(FAILURE) {
                        let mut packet = self.packet(&outcome).unwrap_or_else(|_| json!({}));
                        packet["error"] = Value::String(failure_message(&outcome));
                        ctx.emit(FAILURE, packet);
                    } else {
                        return Err(PremanError::new(failure_message(&outcome))
                            .with_exit_code(exit)
                            .into());
                    }
                }
                exit @ Exit::Cli => {
                    return Err(PremanError::new(failure_message(&outcome))
                        .with_exit_code(exit)
                        .into());
                }
            }
            Ok(())
        })
    }
}
