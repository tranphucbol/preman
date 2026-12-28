//! A `websocket-request` (record 152): run the pre-request scripts, open the connection, send the
//! saved messages the request names, read until something ends the session, then the post-response
//! scripts.

use std::collections::VecDeque;
use std::path::Path;
use std::time::{Duration, Instant};

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use preman_errors::{Exit, PremanError};
use preman_http::invoke::{HttpInvokeOptions, HttpInvokeResult, NO_RESPONSE_STATUS};
use preman_http::request::{
    BuildHttpRequestOptions, ResolvedHttpRequest, build_live_http_request, resolve_http_request,
};
use preman_http::target::Schemes;
use preman_scripts::chain::{
    MESSAGE_SCRIPT_TYPES, POST_SCRIPT_TYPES, PRE_SCRIPT_TYPES, Protocol, has_script_of,
    resolve_script_chain,
};
use preman_scripts::live::LiveRequest;
use preman_scripts::sandbox::ScriptResponse;
use preman_tls::certs::TlsCertOptions;
use preman_vars::store::VariableStore;
use preman_websocket::content::{Payload, encode};
use preman_websocket::handshake::{Outcome, connect};
use preman_websocket::session::{
    DROPPED, End, EndedBy, Event, Limits, NO_CODE, NORMAL, Session, max_payload_bytes,
};
use preman_workspace::collections::RequestEntry;
use preman_workspace::files::{ResolvedAuth, resolve_auth};
use preman_workspace::limits::{
    Limit, WEBSOCKET_HANDSHAKE, WEBSOCKET_IDLE, WEBSOCKET_MAX_DURATION, WEBSOCKET_MAX_MESSAGES,
    WEBSOCKET_MAX_PAYLOAD,
};
use preman_workspace::messages::{MessageEntry, messages_of, pick_messages};
use preman_yaml::Value as Yaml;
use serde_json::{Value, json};
use tokio::sync::mpsc;

use crate::emit::{Emitter, RequestEvents, timings};
use crate::events::flatten_headers;
use crate::faker::SharedFaker;
use crate::grpc_stream::{
    BACKLOG_FULL, BODY_CONTENT_TYPE, BODY_INDENT, HEADERS_TIMING, LEFT_OUT_WARNING, NO_FRAME_ID,
    OPEN_STREAM_BACKLOG, RECEIVED_EVENT, SENT_EVENT, STREAM_BODY_BYTES, STREAM_BODY_MESSAGES,
    StreamMessage, next_typed, now_ms,
};
use crate::http::{
    DURATION_TIMING, InitialBody, content_type_of, sync_final_http_request, whole_ms,
};
use crate::kafka::{resolve, string_list};
use crate::kafka_read::{DEFAULT_READ_MS, READ_CEILING_MS};
use crate::outcome::{
    RunOutcome, RunReport, WebSocketClose, WebSocketHeading, WebSocketMessage, WebSocketRunOutcome,
};
use crate::runner::{
    Machine, RequestRun, RunOptions, ancestor_scripts, field, persist, request_scripts,
};
use crate::scripts::{ScriptSink, ThrowPolicy};
use crate::wire::{FailureStage, SentRequest, SseFrame, Status, StreamClose};

const AUTH_FIELD: &str = "auth";
const MESSAGES_FIELD: &str = "messages";
const SETTINGS_FIELD: &str = "settings";
const PREMAN_FIELD: &str = "preman";
const SEND_FIELD: &str = "send";
const STRICT_SSL_FIELD: &str = "strictSSL";
const JSON_CONTENT: &str = "json";
/// A message whose comments are gone and whose variables are filled is sent as it stands.
const READY_CONTENT: &str = "text";
/// How long a session without `preman.stopAfter.idleMs` waits in silence.
const DEFAULT_IDLE_MS: u64 = 2_000;
const NOT_SET: i64 = 0;
const TYPED_SUBJECT: &str = "the message";
/// `max_payload_bytes`' name for as much as preman takes: a message typed later may be any size.
const NO_LIMIT: Option<usize> = Some(0);
/// What the run list and the history show where an HTTP request shows its method.
const WEBSOCKET_VERB: &str = "WS";
/// The close codes of a server that is done rather than unhappy (RFC 6455 section 7.4.1).
const GOING_AWAY: u16 = 1001;
const GOOD_CLOSES: [u16; 3] = [NORMAL, GOING_AWAY, NO_CODE];
const SKIPPED_NO_ANSWER: &str = "afterResponse scripts skipped: no response was received";

/// A time limit: `None` when it is left out or 0.
fn span(limit: &Limit, request: &Yaml) -> Result<Option<u64>, PremanError> {
    Ok(limit
        .read(request)?
        .filter(|value| *value > NOT_SET)
        .and_then(|value| u64::try_from(value).ok()))
}

/// The request's `settings` and `preman.stopAfter`, the way a run uses them.
struct Plan {
    limits: Limits,
    /// The whole handshake, redirects included.
    handshake_ms: u64,
    /// The request timeout. The handshake and the session share it.
    run_ms: Option<u64>,
}

impl Plan {
    /// Why the session closed before its own time: the request timeout was up.
    fn cut_by_timeout(&self, end: &End, total: Option<Duration>) -> Option<String> {
        let (run_ms, own) = (self.run_ms?, self.limits.total?);
        (end.by == EndedBy::Time && total? < own).then(|| {
            format!(
                "the request timeout of {run_ms} ms closed the connection before {} ({} ms)",
                WEBSOCKET_MAX_DURATION.path,
                own.as_millis()
            )
        })
    }
}

fn plan(
    options: &RunOptions<'_>,
    request: &Yaml,
    warnings: &mut Vec<String>,
) -> Result<Plan, PremanError> {
    let messages = WEBSOCKET_MAX_MESSAGES
        .read(request)?
        .and_then(|count| usize::try_from(count).ok());
    let idle_ms = span(&WEBSOCKET_IDLE, request)?.unwrap_or(DEFAULT_IDLE_MS);
    let payload = WEBSOCKET_MAX_PAYLOAD
        .read(request)?
        .and_then(|megabytes| usize::try_from(megabytes).ok());
    let handshake = span(&WEBSOCKET_HANDSHAKE, request)?;

    let run_ms = (options.timeout_ms > 0).then_some(options.timeout_ms);
    let mut total_ms = span(&WEBSOCKET_MAX_DURATION, request)?.unwrap_or(DEFAULT_READ_MS);
    if total_ms > READ_CEILING_MS {
        total_ms = READ_CEILING_MS;
        if run_ms.is_none_or(|run_ms| run_ms >= READ_CEILING_MS) {
            warnings.push(format!(
                "a WebSocket stays open at most {READ_CEILING_MS} ms; this one closes then"
            ));
        }
    }
    Ok(Plan {
        limits: Limits {
            messages,
            idle: Some(Duration::from_millis(idle_ms)),
            total: Some(Duration::from_millis(total_ms)),
            payload: max_payload_bytes(payload),
            outgoing: 0,
        },
        handshake_ms: handshake
            .into_iter()
            .chain(run_ms)
            .min()
            .unwrap_or(READ_CEILING_MS),
        run_ms,
    })
}

/// The saved messages `preman.send` names, in its order.
fn ticked(
    options: &RunOptions<'_>,
    entry: &RequestEntry,
    request: &Yaml,
) -> Result<Vec<MessageEntry>, PremanError> {
    let names = string_list(field(request, PREMAN_FIELD).and_then(|own| field(own, SEND_FIELD)));
    if names.is_empty() {
        return Ok(Vec::new());
    }
    let folder = field(request, MESSAGES_FIELD).and_then(Yaml::as_str);
    let messages = messages_of(Path::new(&options.workspace.root), entry, folder)?;
    Ok(pick_messages(entry, &messages, &names)?
        .into_iter()
        .cloned()
        .collect())
}

/// What one saved message is on the wire. Comments go before the variables are filled, as in an HTTP
/// body: one may name a variable nobody set, and a value may look like a comment.
fn payload_of(message: &MessageEntry, store: &VariableStore) -> Result<Payload, PremanError> {
    let subject = format!("message \"{}\"", message.name);
    let content = without_comments(&subject, &message.content_type, &message.content)
        .map_err(|error| in_file(error, message))?;
    let filled = resolve(&content, store, &subject)?;
    encode(&subject, ready(&message.content_type), &filled).map_err(|error| in_file(error, message))
}

fn in_file(error: PremanError, message: &MessageEntry) -> PremanError {
    error.with_details([format!("file: {}", message.file)])
}

/// The same for a message typed into an open connection.
fn typed_payload(typed: &StreamMessage, store: &VariableStore) -> Result<Payload, PremanError> {
    let format = typed.format.as_deref().unwrap_or(READY_CONTENT);
    let content = without_comments(TYPED_SUBJECT, format, &typed.text)?;
    let filled = resolve(&content, store, TYPED_SUBJECT)?;
    encode(TYPED_SUBJECT, ready(format), &filled)
}

fn without_comments(
    subject: &str,
    content_type: &str,
    content: &str,
) -> Result<String, PremanError> {
    if content_type != JSON_CONTENT {
        return Ok(content.to_owned());
    }
    preman_json::mask_comments(content.to_owned())
        .map_err(|why| PremanError::new(format!("{subject} {why}")))
}

fn ready(content_type: &str) -> &str {
    if content_type == JSON_CONTENT {
        READY_CONTENT
    } else {
        content_type
    }
}

fn build_options<'a>(
    request: &'a Yaml,
    auth: Option<&'a ResolvedAuth>,
    store: &'a VariableStore,
    options: &'a RunOptions<'_>,
    dynamic: &'a mut SharedFaker,
) -> BuildHttpRequestOptions<'a> {
    BuildHttpRequestOptions {
        request,
        auth,
        store,
        url_override: options.url_override,
        tls_override: options.tls_override,
        schemes: Schemes::WebSocket,
        files: Some(options.files),
        boundary: None,
        dynamic,
    }
}

/// `n message` or `n messages`.
fn messages(count: u64) -> String {
    format!(
        "{count} {}",
        if count == 1 { "message" } else { "messages" }
    )
}

/// The text a frame and the body show for a payload, and whether it is base64.
fn shown(payload: &Payload) -> (String, bool) {
    match payload {
        Payload::Text(text) => (text.clone(), false),
        Payload::Binary(bytes) => (STANDARD.encode(bytes), true),
    }
}

/// A JSON object or array is read, so a script and a report get its fields. Anything else, a bare
/// number included, stays the text that came.
fn data_of(text: String) -> Value {
    if text.trim_start().starts_with(['{', '['])
        && let Ok(value) = preman_protobuf::json::parse(&text)
    {
        return value;
    }
    Value::String(text)
}

fn script_message(message: &WebSocketMessage) -> Value {
    json!({ "data": message.data, "type": message.kind(), "timestamp": message.at })
}

/// The run's side of an open connection: frames out, messages counted and kept.
struct Conversation<'e> {
    events: Option<&'e Emitter>,
    frames: u64,
    frame_bytes: u64,
    /// What is queued to be sent, as its frame will show it.
    queued: VecDeque<(String, bool)>,
    sent: u64,
    received: u64,
    kept: VecDeque<(WebSocketMessage, usize)>,
    kept_bytes: usize,
    left_out: u64,
}

impl<'e> Conversation<'e> {
    fn new(events: Option<&'e Emitter>) -> Self {
        Self {
            events,
            frames: 0,
            frame_bytes: 0,
            queued: VecDeque::new(),
            sent: 0,
            received: 0,
            kept: VecDeque::new(),
            kept_bytes: 0,
            left_out: 0,
        }
    }

    fn frame(&mut self, event: &str, at: f64, data: String, base64: bool) {
        self.frames += 1;
        self.frame_bytes += data.len() as u64;
        if let Some(events) = self.events {
            let frame = SseFrame {
                seq: self.frames,
                at,
                event: event.to_owned(),
                data,
                id: NO_FRAME_ID.to_owned(),
                base64,
            };
            events.frames(vec![frame], self.frame_bytes);
        }
    }

    fn sent(&mut self) {
        self.sent += 1;
        if let Some((data, base64)) = self.queued.pop_front() {
            self.frame(SENT_EVENT, now_ms(), data, base64);
        }
    }

    fn received(&mut self, payload: &Payload) -> WebSocketMessage {
        self.received += 1;
        let at = now_ms();
        let (text, binary) = shown(payload);
        let bytes = text.len();
        self.frame(RECEIVED_EVENT, at, text.clone(), binary);
        let data = if binary {
            Value::String(text)
        } else {
            data_of(text)
        };
        let message = WebSocketMessage { data, binary, at };
        self.kept.push_back((message.clone(), bytes));
        self.kept_bytes += bytes;
        // The newest message stays even alone over the byte cap: a body of nothing says less.
        while self.kept.len() > 1
            && (self.kept.len() > STREAM_BODY_MESSAGES || self.kept_bytes > STREAM_BODY_BYTES)
        {
            if let Some((_, bytes)) = self.kept.pop_front() {
                self.kept_bytes -= bytes;
                self.left_out += 1;
            }
        }
        message
    }
}

/// Where the scripts of a run go: the request's store, its read-only request and its sink.
struct Scripts<'s, 'a> {
    sink: &'s ScriptSink<'a>,
    store: &'s mut VariableStore,
    live: &'s mut LiveRequest,
}

enum Step {
    Happened(Option<Event>),
    /// A message sent by hand, or `None` once the port let go of the inbox.
    Typed(Option<StreamMessage>),
}

/// Checks a message sent by hand as a run checks a saved one, then queues it. A refused message
/// leaves the connection as it was.
fn queue_typed(
    typed: &StreamMessage,
    session: &mut Session,
    conversation: &mut Conversation<'_>,
    store: &VariableStore,
) -> Result<(), PremanError> {
    let payload = typed_payload(typed, store)?;
    if session.unsent() >= OPEN_STREAM_BACKLOG {
        return Err(PremanError::new(BACKLOG_FULL));
    }
    let text = shown(&payload);
    session.send(payload)?;
    conversation.queued.push_back(text);
    Ok(())
}

/// Sends and reads until the session ends. `inbox` is where a person's messages come from. A script never runs inside `block_on`: a `pm.sendRequest`
/// blocks on the same runtime. Nothing is read while one runs.
fn converse(
    machine: &mut Machine,
    mut session: Session,
    mut inbox: Option<mpsc::UnboundedReceiver<StreamMessage>>,
    conversation: &mut Conversation<'_>,
    scripts: &mut Scripts<'_, '_>,
    handshake: &HttpInvokeResult,
    started: Instant,
) -> Result<(End, usize), PremanError> {
    loop {
        let step = machine.runtime.block_on(async {
            tokio::select! {
                biased;
                typed = next_typed(&mut inbox) => Step::Typed(typed),
                happened = session.next() => Step::Happened(happened),
            }
        });
        let happened = match step {
            Step::Happened(happened) => happened,
            Step::Typed(Some(typed)) => {
                let queued = queue_typed(&typed, &mut session, conversation, scripts.store);
                // The caller may have stopped waiting; the connection does not care.
                let _ = typed.done.send(queued);
                continue;
            }
            Step::Typed(None) => {
                inbox = None;
                session.finish();
                continue;
            }
        };
        match happened {
            Some(Event::Sent) => conversation.sent(),
            Some(Event::Received(payload)) => {
                let message = conversation.received(&payload);
                let response = ScriptResponse::WebSocket {
                    code: i64::from(handshake.status_code),
                    code_name: handshake.status_message.clone(),
                    message: String::new(),
                    duration_ms: whole_ms(ms_since(started)),
                    headers: handshake.headers.clone(),
                    messages: vec![script_message(&message)],
                    close: None,
                    body: None,
                };
                scripts.sink.run(
                    machine,
                    scripts.store,
                    scripts.live,
                    &MESSAGE_SCRIPT_TYPES,
                    Some(&response),
                    ThrowPolicy::Record,
                )?;
            }
            Some(Event::Ended(end)) => return Ok((end, session.unsent())),
            None => unreachable!("a session gives its end once, and the loop stops there"),
        }
    }
}

fn ms_since(started: Instant) -> f64 {
    started.elapsed().as_secs_f64() * 1000.0
}

/// `n messages not sent`, when there are any.
fn left_unsent(unsent: usize) -> Option<String> {
    let count = u64::try_from(unsent).unwrap_or(u64::MAX);
    (count > 0).then(|| format!("{} not sent", messages(count)))
}

/// Why a session that ended this way failed; `None` when it did not.
fn failure_of(end: &End, unsent: usize) -> Option<PremanError> {
    if end.by == EndedBy::Cancelled {
        return None;
    }
    let left = left_unsent(unsent);
    let dropped = end.by == EndedBy::Server && end.code == DROPPED;
    if let Some(fault) = &end.fault
        && (dropped || end.by == EndedBy::Fault)
    {
        return Some(
            PremanError::new(fault.clone())
                .with_exit_code(Exit::Transport)
                .with_details(left),
        );
    }
    if end.by == EndedBy::Server && !GOOD_CLOSES.contains(&end.code) {
        let reason = if end.reason.is_empty() {
            String::new()
        } else {
            format!(": {}", end.reason)
        };
        return Some(
            PremanError::new(format!(
                "the server closed the connection with {}{reason}",
                end.code
            ))
            .with_exit_code(Exit::Business)
            .with_details(end.fault.clone().into_iter().chain(left)),
        );
    }
    left.map(|left| {
        let when = match end.by {
            EndedBy::Server => "the server closed the connection",
            EndedBy::User => "you disconnected",
            _ => "the time was up",
        };
        PremanError::new(format!("{left} before {when}")).with_exit_code(Exit::Transport)
    })
}

/// What the outcome warns of beyond the handshake's own warnings.
fn session_warnings(
    conversation: &Conversation<'_>,
    end: &End,
    unsent: usize,
    failed: bool,
) -> Vec<String> {
    let mut warnings = Vec::new();
    if conversation.left_out > 0 {
        warnings.push(format!(
            "{} {LEFT_OUT_WARNING}; scripts and the report see the newest {}",
            conversation.left_out,
            conversation.kept.len()
        ));
    }
    if end.by == EndedBy::Cancelled {
        warnings.push(format!(
            "the connection was closed by a cancel after {}{}",
            messages(conversation.received),
            left_unsent(unsent).map_or_else(String::new, |left| format!(", with {left}"))
        ));
    } else if conversation.sent > 0
        && conversation.received == 0
        && end.by != EndedBy::User
        && !failed
    {
        warnings.push(format!(
            "{} sent and nothing came back; a slow server may need a longer preman.stopAfter.idleMs",
            messages(conversation.sent)
        ));
    }
    warnings
}

pub(crate) fn run_websocket_request(
    machine: &mut Machine,
    options: &RunOptions<'_>,
    run: RequestRun<'_>,
    request: &Yaml,
    events: &RequestEvents,
) -> Result<RunOutcome, PremanError> {
    let RequestRun {
        entry,
        store,
        iteration,
        iteration_count,
        save,
    } = run;
    let request_script_list = request_scripts(request);
    let chain = resolve_script_chain(
        &ancestor_scripts(entry),
        request_script_list.as_deref(),
        Protocol::WebSocket,
    );
    let mut warnings = chain.warnings.clone();
    // A bad limit or a name no message has stops the run before a script does anything.
    let plan = plan(options, request, &mut warnings)?;
    // A person sends what they pick, so connecting sends nothing and waits for them.
    let port = options.streams.as_ref();
    let picked = match port {
        Some(_) => Vec::new(),
        None => ticked(options, entry, request)?,
    };
    let auth = resolve_auth(entry, field(request, AUTH_FIELD));
    let mut live = build_live_http_request(build_options(
        request,
        auth.as_ref(),
        store,
        options,
        &mut SharedFaker,
    ))?;
    let sink = ScriptSink::new(
        &chain.scripts,
        &entry.name,
        options,
        iteration,
        iteration_count,
        events,
    );

    // 1. Scripts edit the handshake as authored, `{{variables}}` and all.
    sink.run(
        machine,
        store,
        &mut live.request,
        &PRE_SCRIPT_TYPES,
        None,
        ThrowPolicy::Propagate,
    )?;

    // 2. Resolved once, after the scripts. Every message is made before the connection opens, so one
    // that cannot be sent is a mistake in the file and not half a conversation.
    let ResolvedHttpRequest {
        request: mut sent_request,
        sent: built,
    } = resolve_http_request(
        &live,
        build_options(request, auth.as_ref(), store, options, &mut SharedFaker),
    )?;
    let payloads = picked
        .iter()
        .map(|message| payload_of(message, store))
        .collect::<Result<Vec<_>, _>>()?;
    warnings.extend(built.warnings.iter().cloned());

    // 3. The handshake.
    let url = built.url.as_str().to_owned();
    if let Some(events) = events {
        events.sent(
            format!("{WEBSOCKET_VERB} {url}"),
            SentRequest::WebSocket {
                url: url.clone(),
                headers: built
                    .headers
                    .iter()
                    .map(|header| (header.key.clone(), header.value.clone()))
                    .collect(),
            },
        );
    }
    let strict = field(request, SETTINGS_FIELD)
        .and_then(|settings| field(settings, STRICT_SSL_FIELD))
        != Some(&Yaml::Bool(false));
    let tls_certs = TlsCertOptions {
        insecure: options.tls_certs.insecure || !strict,
        ..(*options.tls_certs).clone()
    };
    let started = Instant::now();
    let opened = machine.runtime.block_on(connect(HttpInvokeOptions {
        url: built.url,
        method: built.method,
        headers: built.headers,
        body: None,
        timeout_ms: plan.handshake_ms,
        jar: Some(&machine.jar),
        max_redirects: None,
        tls_certs: &tls_certs,
        signal: options.signal.clone(),
        stream: None,
        pool: None,
    }));
    let handshake = opened.response;
    warnings.extend(handshake.warnings.iter().cloned());
    sync_final_http_request(&mut sent_request, &handshake, &InitialBody::None)?;
    sent_request.freeze();
    let head = |timing: &str, ms: f64, streaming: bool| {
        if let Some(events) = events {
            events.head(
                Status::Code(handshake.status_code),
                flatten_headers(&handshake.headers),
                timings(timing, ms),
                streaming,
            );
        }
    };

    // 4. The conversation.
    let mut conversation = Conversation::new(events.as_ref());
    let mut negotiated = None;
    let mut close = None;
    let mut body = None;
    let failure = match opened.outcome {
        Outcome::Open {
            connection,
            protocol,
        } => {
            negotiated = protocol;
            if let Some(events) = events {
                events.websocket_opened(&WebSocketHeading {
                    path: entry.path.clone(),
                    url,
                    target: built.target.clone(),
                    protocol: negotiated.clone(),
                });
            }
            head(HEADERS_TIMING, handshake.duration_ms, true);
            let mut limits = plan.limits;
            limits.outgoing = payloads.iter().map(Payload::len).max().unwrap_or(0);
            // The request timeout runs from the start of the handshake.
            let left = plan
                .run_ms
                .map(|ms| Duration::from_millis(ms).saturating_sub(started.elapsed()));
            limits.total = limits.total.into_iter().chain(left).min();
            if port.is_some() {
                limits = Limits {
                    messages: None,
                    idle: None,
                    total: None,
                    payload: limits.payload,
                    outgoing: max_payload_bytes(NO_LIMIT),
                };
            }
            let total = limits.total;
            let mut session =
                machine
                    .runtime
                    .block_on(Session::open(connection, limits, options.signal.clone()));
            for payload in payloads {
                conversation.queued.push_back(shown(&payload));
                session.send(payload)?;
            }
            let inbox = port.map(|port| {
                let (inbox, typed) = mpsc::unbounded_channel();
                port.opened(inbox);
                typed
            });
            let (end, unsent) = converse(
                machine,
                session,
                inbox,
                &mut conversation,
                &mut Scripts {
                    sink: &sink,
                    store,
                    live: &mut sent_request,
                },
                &handshake,
                started,
            )?;
            let failure = failure_of(&end, unsent);
            warnings.extend(plan.cut_by_timeout(&end, total));
            warnings.extend(session_warnings(
                &conversation,
                &end,
                unsent,
                failure.is_some(),
            ));
            close = Some(WebSocketClose {
                code: end.code,
                reason: end.reason,
                ended_by: end.by.name(),
            });
            failure
        }
        Outcome::Refused(why) => {
            head(DURATION_TIMING, handshake.duration_ms, false);
            body = Some(handshake.body.clone());
            Some(PremanError::new(why).with_exit_code(Exit::Business))
        }
        Outcome::Failed(why) => Some(PremanError::new(why).with_exit_code(Exit::Transport)),
    };
    let duration_ms = ms_since(started);
    let kept: Vec<WebSocketMessage> = conversation
        .kept
        .into_iter()
        .map(|(message, _)| message)
        .collect();
    if let Some(events) = events {
        if let Some(close) = &close {
            let cut_short = failure.as_ref().map(|error| error.message.clone());
            let close = StreamClose {
                code: close.code,
                reason: close.reason.clone(),
                ended_by: close.ended_by.to_owned(),
            };
            events.stream_end(conversation.frames, duration_ms, cut_short, Some(close));
        }
        if handshake.status_code != NO_RESPONSE_STATUS {
            events.body(|| match &body {
                Some(body) => (
                    body.clone().into_bytes(),
                    content_type_of(&handshake.headers),
                ),
                None => {
                    let all = kept.iter().map(|message| message.data.clone()).collect();
                    let text = preman_protobuf::json::stringify(&Value::Array(all), BODY_INDENT);
                    (text.into_bytes(), Some(BODY_CONTENT_TYPE.to_owned()))
                }
            });
        }
        if let Some(error) = &failure {
            events.failure(
                FailureStage::Transport,
                &error.message,
                &error.details,
                Vec::new(),
            );
        }
    }

    // 5. Post-response scripts see the whole conversation, or the refusal.
    if handshake.status_code == NO_RESPONSE_STATUS {
        if has_script_of(&chain.scripts, &POST_SCRIPT_TYPES) {
            warnings.push(SKIPPED_NO_ANSWER.to_owned());
        }
    } else if has_script_of(&chain.scripts, &POST_SCRIPT_TYPES) {
        let response = ScriptResponse::WebSocket {
            code: i64::from(handshake.status_code),
            code_name: handshake.status_message.clone(),
            message: failure
                .as_ref()
                .map_or_else(String::new, |error| error.message.clone()),
            duration_ms: whole_ms(duration_ms),
            headers: handshake.headers.clone(),
            messages: kept.iter().map(script_message).collect(),
            close: close.as_ref().map(|close| {
                json!({ "code": close.code, "reason": close.reason, "endedBy": close.ended_by })
            }),
            body,
        };
        sink.run(
            machine,
            store,
            &mut sent_request,
            &POST_SCRIPT_TYPES,
            Some(&response),
            ThrowPolicy::Record,
        )?;
    }

    // 6. Persist variables the scripts changed.
    let persisted = persist(save, options.environment, store)?;
    let exit_code = match &failure {
        Some(error) => error.exit_code,
        None if sink.failed_tests() > 0 => Exit::Test,
        None => Exit::Ok,
    };
    let collected = sink.collected();
    Ok(RunOutcome::WebSocket(Box::new(WebSocketRunOutcome {
        report: RunReport {
            entry: entry.clone(),
            warnings,
            console_lines: collected.console_lines,
            tests: collected.tests,
            side_requests: collected.side_requests,
            saved_vars: persisted.saved_vars,
            saved_to: persisted.saved_to,
            unsaved_vars: persisted.unsaved_vars,
            tls_sources: options.tls_certs.sources.clone(),
            exit_code,
        },
        target: built.target,
        handshake,
        protocol: negotiated,
        sent: conversation.sent,
        received: conversation.received,
        kept,
        left_out: conversation.left_out,
        close,
        failure,
        duration_ms,
    })))
}
