//! One open connection, read and written until something ends it.
//!
//! [`Session::next`] gives one event at a time. Silence is counted from the first call after an event, so
//! a script that runs in between costs neither the limit nor a message: what arrives waits in the socket.

use std::collections::VecDeque;
use std::task::{Context, Poll, ready};
use std::time::Duration;

use futures::{SinkExt, StreamExt};
use preman_errors::PremanError;
use preman_http::invoke::{AbortSignal, Upgraded};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::time::{Instant, sleep_until, timeout_at};
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::error::{CapacityError, Error, ProtocolError};
use tokio_tungstenite::tungstenite::protocol::frame::CloseFrame;
use tokio_tungstenite::tungstenite::protocol::{Message, Role, WebSocketConfig};

use crate::content::Payload;
use crate::wire::{Wire, may_be_replaced};

/// The close codes preman sends or reports (RFC 6455 section 7.4.1).
pub const NORMAL: u16 = 1000;
const PROTOCOL_ERROR: u16 = 1002;
/// Never on the wire: the server's close frame had no code.
pub const NO_CODE: u16 = 1005;
/// Never on the wire: the connection ended without a close frame.
pub const DROPPED: u16 = 1006;
const NOT_UTF8: u16 = 1007;
const TOO_LARGE: u16 = 1009;
/// How long the server has to answer preman's close.
const CLOSE_WAIT: Duration = Duration::from_secs(1);
const MEGABYTE: usize = 1024 * 1024;
const DEFAULT_MAX_PAYLOAD_MB: usize = 10;
/// What `maxPayload: 0` stands for: Postman's "no limit" still needs one here, or one message could
/// take all the memory there is.
const LARGEST_PAYLOAD_MB: usize = 256;
/// Said when the server's code is lost: tungstenite reports 1002 for each it does not take.
const UNKNOWN_CODE: &str = "the server closed with 1002, or with a code preman cannot report";
const DRAIN_CHUNK: usize = 16 * 1024;
/// Room beside the largest message to send, for the answers to pings a server sends and never reads
/// the answers of. Once it is full, only the last ping is answered.
const PONG_ROOM: usize = MEGABYTE;

/// The bytes a request's `settings.maxPayload`, in megabytes, allows one message.
pub fn max_payload_bytes(megabytes: Option<usize>) -> usize {
    match megabytes {
        None => DEFAULT_MAX_PAYLOAD_MB,
        Some(0) => LARGEST_PAYLOAD_MB,
        Some(megabytes) => megabytes,
    }
    .saturating_mul(MEGABYTE)
}

/// What ends a session that neither the server nor a cancel ends. `None` is no limit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// Received messages. Every queued message is still sent, and what arrives meanwhile is dropped.
    pub messages: Option<usize>,
    /// Silence: the time since the last message in either direction, once nothing is left to send.
    pub idle: Option<Duration>,
    /// Time since the connection opened.
    pub total: Option<Duration>,
    /// The bytes of one received message.
    pub payload: usize,
    /// The bytes of the largest message to send. It bounds the memory unread answers take.
    pub outgoing: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// The next queued message is handed to the system, whole.
    Sent,
    Received(Payload),
    /// The last event.
    Ended(End),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct End {
    pub by: EndedBy,
    /// The close code: the server's when it closed first, preman's otherwise.
    pub code: u16,
    pub reason: String,
    /// What went wrong, when something did.
    pub fault: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EndedBy {
    Messages,
    Idle,
    Time,
    /// It closed, or its connection went away.
    Server,
    Cancelled,
    /// [`Session::finish`] was called.
    User,
    /// It sent something preman cannot take.
    Fault,
}

impl EndedBy {
    /// The word scripts and reports use.
    pub fn name(self) -> &'static str {
        match self {
            Self::Messages => "messages",
            Self::Idle => "idle",
            Self::Time => "time",
            Self::Server => "server",
            Self::Cancelled => "cancelled",
            Self::User => "user",
            Self::Fault => "error",
        }
    }
}

impl End {
    fn by_preman(by: EndedBy) -> Self {
        Self {
            by,
            code: NORMAL,
            reason: String::new(),
            fault: None,
        }
    }

    fn dropped(why: Option<String>) -> Self {
        let fault = "the connection ended without a close frame";
        Self {
            by: EndedBy::Server,
            code: DROPPED,
            reason: String::new(),
            fault: Some(why.map_or_else(|| fault.to_owned(), |why| format!("{fault}: {why}"))),
        }
    }

    fn fault(code: u16, fault: String) -> Self {
        Self {
            by: EndedBy::Fault,
            code,
            reason: String::new(),
            fault: Some(fault),
        }
    }

    fn of(error: Error) -> Self {
        match error {
            Error::Capacity(CapacityError::MessageTooLong { size, max_size }) => Self::fault(
                TOO_LARGE,
                format!("the server sent a message of {size} bytes; the limit is {max_size}"),
            ),
            Error::Utf8(_) => Self::fault(
                NOT_UTF8,
                "the server sent text that is not UTF-8".to_owned(),
            ),
            Error::Protocol(error) => Self::fault(
                PROTOCOL_ERROR,
                format!("the server broke the WebSocket protocol: {error}"),
            ),
            error => Self::dropped(Some(error.to_string())),
        }
    }
}

/// An open connection. It belongs to the runtime the handshake ran on.
pub struct Session {
    stream: WebSocketStream<Wire>,
    limits: Limits,
    signal: Option<AbortSignal>,
    opened: Instant,
    queue: VecDeque<Payload>,
    /// The front of the queue is taken, but not all of it is written.
    sending: bool,
    received: usize,
    /// Set by [`Session::finish`]: when the session closes at the latest.
    finish_by: Option<Instant>,
    /// When [`Session::next`] first waited since the last event.
    quiet_since: Option<Instant>,
    /// The end, from the moment it is known until it is given out, and when that is at the latest.
    ending: Option<(End, Instant)>,
    over: bool,
}

impl Session {
    pub async fn open(connection: Upgraded, limits: Limits, signal: Option<AbortSignal>) -> Self {
        let config = WebSocketConfig::default()
            .max_message_size(Some(limits.payload))
            .max_frame_size(Some(limits.payload))
            .max_write_buffer_size(limits.outgoing.saturating_add(PONG_ROOM));
        let stream = WebSocketStream::from_partially_read(
            Wire::new(connection.io, &connection.leftover),
            connection.leftover,
            Role::Client,
            Some(config),
        )
        .await;
        Self {
            stream,
            limits,
            signal,
            opened: Instant::now(),
            queue: VecDeque::new(),
            sending: false,
            received: 0,
            finish_by: None,
            quiet_since: None,
            ending: None,
            over: false,
        }
    }

    /// Queues a message. It is sent while [`Session::next`] runs, before anything waits for silence.
    pub fn send(&mut self, payload: Payload) -> Result<(), PremanError> {
        let (size, most) = (payload.len(), self.limits.outgoing);
        if size > most {
            return Err(PremanError::new(format!(
                "a message of {size} bytes is over this connection's limit of {most}"
            )));
        }
        self.queue.push_back(payload);
        self.quiet_since = None;
        Ok(())
    }

    /// Closes with 1000 once what is queued is out. A server that reads nothing does not hold it open.
    pub fn finish(&mut self) {
        self.finish_by
            .get_or_insert_with(|| Instant::now() + CLOSE_WAIT);
    }

    /// How many queued messages were not sent, or not whole.
    pub fn unsent(&self) -> usize {
        self.queue.len() + usize::from(self.sending)
    }

    /// The next thing that happens, `None` after the end. Dropping the future loses nothing: silence
    /// goes on being counted from where it began.
    pub async fn next(&mut self) -> Option<Event> {
        if self.over {
            return None;
        }
        while self.ending.is_none() {
            match self.step().await {
                Step::Happened(event) => {
                    self.quiet_since = None;
                    return Some(event);
                }
                Step::Again => {}
                Step::End(end) => self.ending = Some((end, Instant::now() + CLOSE_WAIT)),
            }
        }
        let (end, latest) = self.ending.clone()?;
        // A server that never answers the close must not keep the run.
        let _ = timeout_at(latest, self.close(&end)).await;
        self.over = true;
        Some(Event::Ended(end))
    }

    async fn step(&mut self) -> Step {
        let Limits { idle, total, .. } = self.limits;
        let deadline = total.map(|total| self.opened + total);
        let quiet = self.unsent() == 0 || self.write_error().is_some();
        self.quiet_since = quiet.then(|| self.quiet_since.unwrap_or_else(Instant::now));
        let silence = self
            .quiet_since
            .and_then(|since| idle.map(|idle| since + idle));
        let signal = self.signal.clone();
        let finish = self.finish_by;
        let ended = tokio::select! {
            biased;
            () = async { signal.as_ref().expect("guarded").cancelled().await }, if signal.is_some() =>
                return Step::End(End::by_preman(EndedBy::Cancelled)),
            () = async { sleep_until(deadline.expect("guarded")).await }, if deadline.is_some() =>
                EndedBy::Time,
            () = async { sleep_until(finish.expect("guarded")).await }, if finish.is_some() =>
                EndedBy::User,
            step = std::future::poll_fn(|cx| self.poll_step(cx, quiet)) => return step,
            () = async { sleep_until(silence.expect("guarded")).await }, if silence.is_some() =>
                EndedBy::Idle,
        };
        Step::End(match self.write_error() {
            Some(error) => End::dropped(Some(error.to_owned())),
            None => End::by_preman(ended),
        })
    }

    /// Why nothing more can be sent. What the server said before is still to read.
    fn write_error(&self) -> Option<&str> {
        self.stream.get_ref().write_error()
    }

    /// Writes and reads as far as the socket lets it. Both in one poll: a server that echoes stops
    /// reading while nobody reads its echo. `quiet` is that silence is being counted.
    fn poll_step(&mut self, cx: &mut Context<'_>, quiet: bool) -> Poll<Step> {
        if self.write_error().is_none() {
            match self.poll_send(cx) {
                Poll::Ready(Ok(true)) => return Poll::Ready(Step::Happened(Event::Sent)),
                Poll::Ready(Err(error)) => self.stream.get_mut().fail(error.to_string()),
                Poll::Ready(Ok(false)) | Poll::Pending => {}
            }
        }
        if self.finish_by.is_some() && self.unsent() == 0 {
            return Poll::Ready(Step::End(End::by_preman(EndedBy::User)));
        }
        let enough = self
            .limits
            .messages
            .is_some_and(|most| self.received >= most);
        if enough && self.unsent() == 0 {
            return Poll::Ready(Step::End(End::by_preman(EndedBy::Messages)));
        }
        let read = self.poll_receive(cx);
        if read.is_pending() && !quiet && self.write_error().is_some() {
            return Poll::Ready(Step::Again);
        }
        match ready!(read) {
            Ok(_) if enough => Poll::Ready(Step::Again),
            Ok(payload) => {
                self.received += 1;
                Poll::Ready(Step::Happened(Event::Received(payload)))
            }
            Err(end) => Poll::Ready(Step::End(end)),
        }
    }

    fn poll_receive(&mut self, cx: &mut Context<'_>) -> Poll<Result<Payload, End>> {
        loop {
            return Poll::Ready(match ready!(self.stream.poll_next_unpin(cx)) {
                Some(Ok(Message::Text(text))) => Ok(Payload::Text(text.as_str().to_owned())),
                Some(Ok(Message::Binary(bytes))) => Ok(Payload::Binary(bytes.into())),
                // A ping's answer goes out with the next poll of the stream.
                Some(Ok(Message::Ping(_) | Message::Pong(_) | Message::Frame(_))) => continue,
                Some(Ok(Message::Close(frame))) => Err(self.closed(frame)),
                Some(Err(Error::Protocol(ProtocolError::ResetWithoutClosingHandshake))) | None => {
                    Err(End::dropped(self.write_error().map(str::to_owned)))
                }
                Some(Err(error)) => Err(End::of(error)),
            });
        }
    }

    /// The server's close, with its own code where tungstenite put another in its place.
    fn closed(&self, frame: Option<CloseFrame>) -> End {
        let (code, reason) = frame.map_or((NO_CODE, String::new()), |frame| {
            (frame.code.into(), frame.reason.to_string())
        });
        let (code, reason, fault) = if may_be_replaced(code, &reason) {
            match self.stream.get_ref().last_close() {
                Some((code, reason)) => (code, reason, None),
                None => (code, reason, Some(UNKNOWN_CODE.to_owned())),
            }
        } else {
            (code, reason, None)
        };
        End {
            by: EndedBy::Server,
            code,
            reason,
            fault,
        }
    }

    /// Whether a queued message went out whole; `false` is an empty queue.
    fn poll_send(&mut self, cx: &mut Context<'_>) -> Poll<Result<bool, Error>> {
        if !self.sending {
            if self.queue.is_empty() {
                return Poll::Ready(Ok(false));
            }
            // Answers to pings may fill the buffer; a message only fits once they are out.
            ready!(self.stream.poll_flush_unpin(cx))?;
            ready!(self.stream.poll_ready_unpin(cx))?;
            let message = match self.queue.pop_front() {
                Some(Payload::Text(text)) => Message::Text(text.into()),
                Some(Payload::Binary(bytes)) => Message::Binary(bytes.into()),
                None => return Poll::Ready(Ok(false)),
            };
            self.sending = true;
            self.stream.start_send_unpin(message)?;
        }
        ready!(self.stream.poll_flush_unpin(cx))?;
        if self.write_error().is_some() {
            return Poll::Ready(Ok(false));
        }
        self.sending = false;
        Poll::Ready(Ok(true))
    }

    async fn close(&mut self, end: &End) {
        match end.by {
            // The answer to its close is queued already.
            EndedBy::Server => {
                let _ = self.stream.flush().await;
            }
            EndedBy::Fault => {
                self.send_close(end.code).await;
                let io = self.stream.get_mut();
                let _ = io.shutdown().await;
                // Closing a socket with bytes left to read resets it, and the server would never see
                // the code.
                let mut rest = vec![0; DRAIN_CHUNK];
                while io.read(&mut rest).await.is_ok_and(|read| read > 0) {}
                return;
            }
            _ => {
                self.send_close(end.code).await;
                while let Some(Ok(message)) = self.stream.next().await {
                    if message.is_close() {
                        break;
                    }
                }
            }
        }
        let _ = self.stream.get_mut().shutdown().await;
    }

    async fn send_close(&mut self, code: u16) {
        let frame = CloseFrame {
            code: code.into(),
            reason: "".into(),
        };
        let _ = self.stream.send(Message::Close(Some(frame))).await;
    }
}

enum Step {
    Happened(Event),
    /// Nothing to tell, but the limits may count differently now.
    Again,
    End(End),
}
