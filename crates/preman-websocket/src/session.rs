//! One open connection, read and written until something ends it.
//!
//! [`Session::next`] gives one event at a time and holds no clock between two calls, so a script that
//! runs in between costs neither the silence limit nor a message: what arrives waits in the socket.

use std::collections::VecDeque;
use std::task::{Context, Poll};
use std::time::Duration;

use futures::{SinkExt, StreamExt};
use preman_http::invoke::{AbortSignal, Io, Upgraded};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::time::{Instant, sleep, sleep_until, timeout};
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::error::{CapacityError, Error, ProtocolError};
use tokio_tungstenite::tungstenite::protocol::frame::CloseFrame;
use tokio_tungstenite::tungstenite::protocol::{Message, Role, WebSocketConfig};

use crate::content::Payload;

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
const DRAIN_CHUNK: usize = 16 * 1024;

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
    /// Received messages; every queued message is still sent.
    pub messages: Option<usize>,
    /// Silence: the time since the last message in either direction, once nothing is left to send.
    pub idle: Option<Duration>,
    /// Time since the connection opened.
    pub total: Option<Duration>,
    /// The bytes of one received message.
    pub payload: usize,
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
            Error::Protocol(ProtocolError::ResetWithoutClosingHandshake) => Self::dropped(None),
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
    stream: WebSocketStream<Box<dyn Io>>,
    limits: Limits,
    signal: Option<AbortSignal>,
    opened: Instant,
    queue: VecDeque<Payload>,
    /// The front of the queue is taken, but not all of it is written.
    sending: bool,
    /// A write failed. What the server said before is still to read.
    write_failed: bool,
    received: usize,
    /// The end, from the moment it is known until it is given out.
    ending: Option<End>,
    over: bool,
}

impl Session {
    pub async fn open(connection: Upgraded, limits: Limits, signal: Option<AbortSignal>) -> Self {
        let config = WebSocketConfig::default()
            .max_message_size(Some(limits.payload))
            .max_frame_size(Some(limits.payload));
        let stream = WebSocketStream::from_partially_read(
            connection.io,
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
            write_failed: false,
            received: 0,
            ending: None,
            over: false,
        }
    }

    /// Queues a message. It is sent while [`Session::next`] runs, before anything waits for silence.
    pub fn send(&mut self, payload: Payload) {
        self.queue.push_back(payload);
    }

    /// How many queued messages were not sent, or not whole.
    pub fn unsent(&self) -> usize {
        self.queue.len() + usize::from(self.sending)
    }

    /// The next thing that happens, `None` after the end. Dropping the future loses nothing.
    pub async fn next(&mut self) -> Option<Event> {
        if self.over {
            return None;
        }
        if self.ending.is_none() {
            match self.step().await {
                Step::Happened(event) => return Some(event),
                Step::End(end) => self.ending = Some(end),
            }
        }
        let end = self.ending.clone()?;
        // A server that never answers the close must not keep the run.
        let _ = timeout(CLOSE_WAIT, self.close(&end)).await;
        self.over = true;
        Some(Event::Ended(end))
    }

    async fn step(&mut self) -> Step {
        let Limits { idle, total, .. } = self.limits;
        let deadline = total.map(|total| self.opened + total);
        let idle = idle.filter(|_| self.unsent() == 0 || self.write_failed);
        let signal = self.signal.clone();
        tokio::select! {
            biased;
            () = async { signal.as_ref().expect("guarded").cancelled().await }, if signal.is_some() =>
                Step::End(End::by_preman(EndedBy::Cancelled)),
            () = async { sleep_until(deadline.expect("guarded")).await }, if deadline.is_some() =>
                Step::End(End::by_preman(EndedBy::Time)),
            step = std::future::poll_fn(|cx| self.poll_step(cx)) => step,
            () = async { sleep(idle.expect("guarded")).await }, if idle.is_some() =>
                Step::End(End::by_preman(EndedBy::Idle)),
        }
    }

    /// Writes and reads as far as the socket lets it. Both in one poll: a server that echoes stops
    /// reading while nobody reads its echo.
    fn poll_step(&mut self, cx: &mut Context<'_>) -> Poll<Step> {
        if !self.write_failed {
            match self.poll_send(cx) {
                Poll::Ready(Ok(true)) => return Poll::Ready(Step::Happened(Event::Sent)),
                Poll::Ready(Err(_)) => self.write_failed = true,
                Poll::Ready(Ok(false)) | Poll::Pending => {}
            }
        }
        if self
            .limits
            .messages
            .is_some_and(|most| self.received >= most)
        {
            return if self.write_failed || self.unsent() == 0 {
                Poll::Ready(Step::End(End::by_preman(EndedBy::Messages)))
            } else {
                Poll::Pending
            };
        }
        loop {
            let payload = match std::task::ready!(self.stream.poll_next_unpin(cx)) {
                Some(Ok(Message::Text(text))) => Payload::Text(text.as_str().to_owned()),
                Some(Ok(Message::Binary(bytes))) => Payload::Binary(bytes.into()),
                // A ping's answer goes out with the next poll of the stream.
                Some(Ok(Message::Ping(_) | Message::Pong(_) | Message::Frame(_))) => continue,
                Some(Ok(Message::Close(frame))) => {
                    return Poll::Ready(Step::End(End {
                        by: EndedBy::Server,
                        code: frame.as_ref().map_or(NO_CODE, |frame| frame.code.into()),
                        reason: frame.map_or_else(String::new, |frame| frame.reason.to_string()),
                        fault: None,
                    }));
                }
                Some(Err(error)) => return Poll::Ready(Step::End(End::of(error))),
                None => return Poll::Ready(Step::End(End::dropped(None))),
            };
            self.received += 1;
            return Poll::Ready(Step::Happened(Event::Received(payload)));
        }
    }

    /// Whether a queued message went out whole; `false` is an empty queue.
    fn poll_send(&mut self, cx: &mut Context<'_>) -> Poll<Result<bool, Error>> {
        if !self.sending {
            if self.queue.is_empty() {
                return Poll::Ready(Ok(false));
            }
            std::task::ready!(self.stream.poll_ready_unpin(cx))?;
            let message = match self.queue.pop_front() {
                Some(Payload::Text(text)) => Message::Text(text.into()),
                Some(Payload::Binary(bytes)) => Message::Binary(bytes.into()),
                None => return Poll::Ready(Ok(false)),
            };
            self.sending = true;
            self.stream.start_send_unpin(message)?;
        }
        std::task::ready!(self.stream.poll_flush_unpin(cx))?;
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
    End(End),
}
