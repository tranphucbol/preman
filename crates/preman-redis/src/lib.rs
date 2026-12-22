//! Redis requests (record 138): the text of a request split into commands ([`command`]), each
//! judged a read or a write before anything is sent ([`classify`]), then sent in order over one
//! connection, their replies kept up to a size and a time limit.
//!
//! The crate takes a resolved connection url and bound commands; which file named them and where
//! the variables came from is the runner's business.

pub mod address;
pub mod classify;
mod client;
pub mod command;
pub mod probe;
pub mod reply;
mod resp;

use std::future::Future;
use std::pin::Pin;
use std::time::{Duration, Instant};

use preman_errors::{Exit, PremanError};
use preman_tls::certs::TlsCertOptions;
use serde_json::{Map, Value};

pub use address::{Address, MASKED_PASSWORD, is_redis_url, mask_password};
pub use classify::{Access, classify};
pub use command::{Command, CommandLine, SyntaxError, parse};
pub use probe::{Probe, ProbeOutcome, Tls, probe};
pub use reply::Reply;

use client::{Connection, rejected, unreachable};

/// How long a request may run when its settings name no timeout, as a SQL request may.
pub const DEFAULT_TIMEOUT_MS: u64 = 30_000;
/// The longest a connect may take, whatever the request's own timeout: a wrong host should not be
/// waited for as long as a blocking command is.
pub const CONNECT_TIMEOUT_MS: u64 = 10_000;
/// What the replies of one request may take in memory: what the history keeps of a body.
pub const MAX_REPLY_BYTES: usize = 10 * 1024 * 1024;
/// The media type of the body a Redis result publishes to the window and the history.
pub const CONTENT_TYPE: &str = "application/vnd.preman.redis+json";

/// A request's `settings`, resolved.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Settings {
    /// For the whole request; 0 sets no limit.
    pub timeout_ms: u64,
    /// Off, only commands known to read are sent.
    pub mutations_enabled: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            timeout_ms: DEFAULT_TIMEOUT_MS,
            mutations_enabled: false,
        }
    }
}

/// The commands of one request.
#[derive(Clone, Debug)]
pub struct Batch {
    /// The connection url with its variables resolved.
    pub url: String,
    pub commands: Vec<Command>,
    pub settings: Settings,
    /// The run's `--ssl-*` layers, which a TLS connection trusts as HTTP and gRPC do.
    pub tls: TlsCertOptions,
}

/// A command and what the server answered.
#[derive(Clone, Debug, PartialEq)]
pub struct Answer {
    /// The command's line in the request, 1-based.
    pub line: usize,
    /// The command as it was sent, its passwords masked and long arguments cut.
    pub command: String,
    pub reply: Reply,
    /// Part of the reply went past [`MAX_REPLY_BYTES`] and was not kept.
    pub truncated: bool,
    /// The first error the reply holds: the reply itself, or one inside what `EXEC` returned.
    pub error: Option<String>,
    pub duration_ms: u64,
}

/// What a request's commands returned.
#[derive(Clone, Debug, PartialEq)]
pub struct RedisResult {
    /// `Redis 7.4.1`; `Redis` from a server too old to say in its greeting.
    pub server: String,
    /// The protocol spoken, 2 or 3. RESP2 has no map: `HGETALL` answers with a flat list.
    pub protocol: u8,
    /// One per command that was sent, in order. The last may be an error: the run stops there.
    pub answers: Vec<Answer>,
    /// The commands after an error, which were not sent.
    pub not_sent: usize,
    pub duration_ms: u64,
}

impl RedisResult {
    /// The body the window draws and the history keeps, its replies as [`Reply::typed`] writes them.
    pub fn body(&self) -> Value {
        let replies = self
            .answers
            .iter()
            .map(|answer| {
                let mut entry = Map::new();
                entry.insert("line".into(), Value::from(answer.line));
                entry.insert("command".into(), Value::String(answer.command.clone()));
                entry.insert("reply".into(), answer.reply.typed());
                entry.insert("truncated".into(), Value::Bool(answer.truncated));
                entry.insert("durationMs".into(), Value::from(answer.duration_ms));
                Value::Object(entry)
            })
            .collect();
        let mut body = Map::new();
        body.insert("server".into(), Value::String(self.server.clone()));
        body.insert("protocol".into(), Value::from(self.protocol));
        body.insert("replies".into(), Value::Array(replies));
        body.insert("notSent".into(), Value::from(self.not_sent));
        Value::Object(body)
    }

    /// What `pm.response.json()` returns: one entry per command, even when there is only one.
    pub fn records(&self) -> Value {
        self.answers
            .iter()
            .map(|answer| answer.reply.plain())
            .collect()
    }

    /// The error the run stopped at, as the failure it exits with.
    pub fn failure(&self) -> Option<PremanError> {
        self.answers.iter().find_map(|answer| {
            let error = answer.error.as_deref()?;
            let mut details = vec![format!("line {}: {}", answer.line, answer.command)];
            match self.not_sent {
                0 => {}
                1 => details.push("the command after it was not sent".to_owned()),
                count => details.push(format!("the {count} commands after it were not sent")),
            }
            Some(rejected(error, details))
        })
    }
}

/// A future that resolves, with the error to return, when the run is cancelled.
pub type Cancel<'a> = Pin<Box<dyn Future<Output = PremanError> + 'a>>;

/// Sends `batch` in order over one connection and stops at the first error reply, which
/// [`RedisResult::failure`] tells. Every command is judged before the connection is opened, so a
/// refused request has sent nothing.
pub async fn run(batch: &Batch, mut cancel: Cancel<'_>) -> Result<RedisResult, PremanError> {
    let started = Instant::now();
    let Settings {
        timeout_ms,
        mutations_enabled,
    } = batch.settings;
    if batch.commands.is_empty() {
        return Err(PremanError::new("the request holds no command")
            .with_details(["write one command per line, such as GET order:1"]));
    }
    for command in &batch.commands {
        classify::permit(command, mutations_enabled)?;
    }
    let address = Address::parse(&batch.url)?;
    let url = batch.url.as_str();
    let mut connection = connect(
        url,
        timeout_ms,
        &mut cancel,
        Connection::open(&address, url, &batch.tls, MAX_REPLY_BYTES),
    )
    .await?;

    let deadline = (timeout_ms > 0).then(|| started + Duration::from_millis(timeout_ms));
    let total = batch.commands.len();
    let mut answers: Vec<Answer> = Vec::new();
    for command in &batch.commands {
        let sent = Instant::now();
        let progress = || {
            format!(
                "{} of {total} commands were answered; line {} was not, and may have run: {}",
                answers.len(),
                command.line,
                command.shown()
            )
        };
        let decoded = match guard(&mut cancel, deadline, connection.call(&command.arguments)).await
        {
            Ok(Ok(decoded)) => decoded,
            Ok(Err(cause)) => {
                return Err(PremanError::new(format!(
                    "lost the connection to {} at {}",
                    connection.server,
                    mask_password(url)
                ))
                .with_exit_code(Exit::Transport)
                .with_details([cause, progress()]));
            }
            Err(Halt::Cancelled(error)) => return Err(error),
            Err(Halt::TimedOut) => {
                return Err(PremanError::new(format!(
                    "the request ran past its {timeout_ms} ms timeout"
                ))
                .with_exit_code(Exit::Transport)
                .with_details([
                    progress(),
                    "raise settings.timeoutMs in the request".to_owned(),
                ]));
            }
        };
        let failed = decoded.error.is_some();
        answers.push(Answer {
            line: command.line,
            command: command.shown(),
            reply: decoded.reply,
            truncated: decoded.truncated,
            error: decoded.error,
            duration_ms: elapsed_ms(sent),
        });
        if failed {
            break;
        }
    }
    Ok(RedisResult {
        server: connection.server,
        protocol: connection.protocol,
        not_sent: total - answers.len(),
        answers,
        duration_ms: elapsed_ms(started),
    })
}

/// Why a guarded step stopped early.
enum Halt {
    Cancelled(PremanError),
    TimedOut,
}

/// Runs `work` until it ends, the run is cancelled or `deadline` passes.
async fn guard<T>(
    cancel: &mut Cancel<'_>,
    deadline: Option<Instant>,
    work: impl Future<Output = T>,
) -> Result<T, Halt> {
    let passed = async {
        match deadline {
            Some(at) => tokio::time::sleep_until(at.into()).await,
            None => std::future::pending().await,
        }
    };
    tokio::select! {
        result = work => Ok(result),
        error = cancel => Err(Halt::Cancelled(error)),
        () = passed => Err(Halt::TimedOut),
    }
}

/// Runs the connecting step `work` within the request's timeout and [`CONNECT_TIMEOUT_MS`].
async fn connect<T>(
    url: &str,
    timeout_ms: u64,
    cancel: &mut Cancel<'_>,
    work: impl Future<Output = Result<T, PremanError>>,
) -> Result<T, PremanError> {
    let limit = if timeout_ms == 0 {
        CONNECT_TIMEOUT_MS
    } else {
        timeout_ms.min(CONNECT_TIMEOUT_MS)
    };
    let deadline = Instant::now() + Duration::from_millis(limit);
    match guard(cancel, Some(deadline), work).await {
        Ok(result) => result,
        Err(Halt::Cancelled(error)) => Err(error),
        Err(Halt::TimedOut) => Err(unreachable(url, [format!("no answer within {limit} ms")])),
    }
}

fn elapsed_ms(since: Instant) -> u64 {
    u64::try_from(since.elapsed().as_millis()).unwrap_or(u64::MAX)
}
