//! Redis requests (record 138): the text of a request read as its one command ([`command`]), judged
//! a read or a write before anything is sent ([`classify`]), then sent over a connection of its own,
//! its reply kept up to a size and a time limit.
//!
//! The crate takes a resolved connection url and a bound command; which file named them and where
//! the variables came from is the runner's business.

pub mod address;
pub mod classify;
mod client;
pub mod command;
pub mod probe;
pub mod reply;
mod resp;
mod shape;

use std::future::Future;
use std::pin::Pin;
use std::time::{Duration, Instant};

use preman_errors::{Exit, PremanError};
use preman_tls::certs::TlsCertOptions;
use serde_json::{Map, Value};

pub use address::{Address, MASKED_PASSWORD, ResolvedUrl, shown_url};
pub use classify::{Access, classify};
pub use client::blames_password;
pub use command::{Command, CommandText, Fault, SyntaxError, parse};
pub use probe::{Probe, ProbeOutcome, Tls, probe};
pub use reply::Reply;

use client::{Connection, OLDEST_PROTOCOL, rejected, unreachable};

/// How long a request may run when its settings name no timeout, as a SQL request may.
pub const DEFAULT_TIMEOUT_MS: u64 = 30_000;
/// The longest a connect may take, whatever the request's own timeout: a wrong host should not be
/// waited for as long as a blocking command is.
pub const CONNECT_TIMEOUT_MS: u64 = 10_000;
/// What a reply may take in memory: what the history keeps of a body.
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

/// One request, ready to run.
#[derive(Clone, Debug)]
pub struct Request {
    pub url: ResolvedUrl,
    pub command: Command,
    pub settings: Settings,
    /// The run's `--ssl-*` layers, which a TLS connection trusts as HTTP and gRPC do.
    pub tls: TlsCertOptions,
}

/// What the server answered.
#[derive(Clone, Debug, PartialEq)]
pub struct RedisResult {
    /// `Redis 7.4.1`; `Redis` from a server too old to say in its greeting.
    pub server: String,
    /// The protocol spoken, 2 or 3. The reply has the kinds of RESP3 whichever it was.
    pub protocol: u8,
    /// The command as it was sent, its passwords masked and long arguments cut.
    pub command: String,
    pub reply: Reply,
    /// The reply went past [`MAX_REPLY_BYTES`]; this is its start.
    pub truncated: bool,
    /// From connecting to the reply.
    pub duration_ms: u64,
}

impl RedisResult {
    /// The body the window draws and the history keeps, its reply as [`Reply::typed`] writes it.
    pub fn body(&self) -> Value {
        let mut body = Map::new();
        body.insert("server".into(), Value::String(self.server.clone()));
        body.insert("protocol".into(), Value::from(self.protocol));
        body.insert("command".into(), Value::String(self.command.clone()));
        body.insert("reply".into(), self.reply.typed());
        body.insert("truncated".into(), Value::Bool(self.truncated));
        Value::Object(body)
    }

    /// What `pm.response.json()` returns: the reply itself.
    pub fn value(&self) -> Value {
        self.reply.plain()
    }

    /// The failure an error reply exits with. An error inside an array, which a script can return,
    /// is a value like the ones beside it.
    pub fn failure(&self) -> Option<PremanError> {
        match &self.reply {
            Reply::Error(error) => Some(rejected(error, Vec::new())),
            _ => None,
        }
    }
}

/// A future that resolves, with the error to return, when the run is cancelled.
pub type Cancel<'a> = Pin<Box<dyn Future<Output = PremanError> + 'a>>;

/// Sends the command and reads its reply. It is judged before the connection is opened, so a refused
/// request has sent nothing. An error reply is a result, which [`RedisResult::failure`] tells.
pub async fn run(request: &Request, mut cancel: Cancel<'_>) -> Result<RedisResult, PremanError> {
    let started = Instant::now();
    let Settings {
        timeout_ms,
        mutations_enabled,
    } = request.settings;
    let command = &request.command;
    classify::permit(command, mutations_enabled)?;
    let address = Address::parse(&request.url)?;
    let mut connection = connect(
        &address,
        timeout_ms,
        &mut cancel,
        Connection::open(&address, &request.tls, MAX_REPLY_BYTES),
    )
    .await?;

    let deadline = (timeout_ms > 0).then(|| started + Duration::from_millis(timeout_ms));
    let shown = command.shown();
    let unanswered = || format!("the command was sent and may have run: {shown}");
    let answer = match guard(&mut cancel, deadline, connection.call(&command.arguments)).await {
        Ok(Ok(answer)) => answer,
        Ok(Err(cause)) => {
            return Err(PremanError::new(format!(
                "lost the connection to {} at {}",
                connection.server,
                address.authority()
            ))
            .with_exit_code(Exit::Transport)
            .with_details([cause, unanswered()]));
        }
        Err(Halt::Cancelled(error)) => return Err(error),
        Err(Halt::TimedOut) => {
            return Err(PremanError::new(format!(
                "the request ran past its {timeout_ms} ms timeout"
            ))
            .with_exit_code(Exit::Transport)
            .with_details([
                unanswered(),
                "raise settings.timeoutMs in the request".to_owned(),
            ]));
        }
    };
    let reply = match connection.protocol {
        OLDEST_PROTOCOL => shape::shaped(answer.reply, command, answer.truncated),
        _ => answer.reply,
    };
    Ok(RedisResult {
        server: connection.server,
        protocol: connection.protocol,
        command: shown,
        reply: reply.without_secrets(command),
        truncated: answer.truncated,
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
    address: &Address,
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
        Err(Halt::TimedOut) => Err(unreachable(
            address,
            [format!("no answer within {limit} ms")],
        )),
    }
}

fn elapsed_ms(since: Instant) -> u64 {
    u64::try_from(since.elapsed().as_millis()).unwrap_or(u64::MAX)
}
