//! Redis requests (record 138): the text of a request read as its one command ([`command`]), judged
//! a read or a write before anything is sent ([`classify`]), then sent over a connection of its own,
//! its reply kept up to a size and a time limit.
//!
//! The crate takes a resolved connection url and a bound command; which file named them and where
//! the variables came from is the runner's business.

pub mod address;
pub mod classify;
mod client;
mod cluster;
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

use address::Secrets;
use client::{Connection, OLDEST_PROTOCOL, rejected, unreachable};
use cluster::{MAX_REDIRECTS, Node, Redirect};
use resp::Decoded;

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
///
/// A node of a cluster that does not hold the key names the one that does, and the same command goes
/// there. Nothing else is sent twice: after any other failure the command may have run. A script can
/// return the same error after it ran, so it goes to no node a second time.
pub async fn run(request: &Request, mut cancel: Cancel<'_>) -> Result<RedisResult, PremanError> {
    let mut limit = Limit::starting_now(request.settings.timeout_ms);
    let command = &request.command;
    classify::permit(command, request.settings.mutations_enabled)?;
    let mut address = Address::parse(&request.url)?;
    let mut connection = connect(
        &address,
        &limit,
        &mut cancel,
        Connection::open(&address, &request.tls, MAX_REPLY_BYTES),
    )
    .await??;
    let passwords = command
        .secrets()
        .into_iter()
        .chain(address.password.clone());
    let secrets = Secrets::new(passwords.collect());
    let mut tried = Vec::new();
    let answer = loop {
        let answer = ask(request, &mut connection, &address, &limit, &mut cancel).await?;
        let Some(redirect) = Redirect::read(&answer.reply, command, &secrets) else {
            break answer;
        };
        if tried.len() == MAX_REDIRECTS {
            return Err(redirect.too_many(&address));
        }
        limit.partly_used = true;
        let next = redirect.address(&address, &secrets)?;
        tried.push(Node {
            address: address.clone(),
            peer: connection.peer,
        });
        if redirect.goes_back(&tried, |node| node.is_named(&next)) {
            return Err(redirect.went_back(&address));
        }
        connection = connect(
            &next,
            &limit,
            &mut cancel,
            redirect.follow(&next, &request.tls),
        )
        .await?
        .map_err(|error| redirect.explain(error, &address, &next))?;
        if redirect.goes_back(&tried, |node| node.is_reached(&next, connection.peer)) {
            return Err(redirect.went_back(&address));
        }
        address = next;
    };
    let answer = Decoded {
        reply: cluster::without_secrets(answer.reply, &secrets),
        ..answer
    };
    let reply = match connection.protocol {
        OLDEST_PROTOCOL => shape::shaped(answer.reply, command, answer.truncated),
        _ => answer.reply,
    };
    Ok(RedisResult {
        server: connection.server,
        protocol: connection.protocol,
        command: command.shown(),
        reply: reply.without_secrets(command),
        truncated: answer.truncated,
        duration_ms: limit.elapsed_ms(),
    })
}

/// Sends the request's command to the node at `address`, once.
async fn ask(
    request: &Request,
    connection: &mut Connection,
    address: &Address,
    limit: &Limit,
    cancel: &mut Cancel<'_>,
) -> Result<Decoded, PremanError> {
    let command = &request.command;
    let unanswered = || format!("the command was sent and may have run: {}", command.shown());
    match guard(cancel, limit.end(), connection.call(&command.arguments)).await {
        Ok(Ok(answer)) => Ok(answer),
        Ok(Err(cause)) => Err(PremanError::new(format!(
            "lost the connection to {} at {}",
            connection.server,
            address.authority()
        ))
        .with_exit_code(Exit::Transport)
        .with_details([cause, unanswered()])),
        Err(Halt::Cancelled(error)) => Err(error),
        Err(Halt::TimedOut) => Err(PremanError::new(format!(
            "the request ran past its {} ms timeout",
            limit.timeout_ms
        ))
        .with_exit_code(Exit::Transport)
        .with_details([
            unanswered(),
            "raise settings.timeoutMs in the request".to_owned(),
        ])),
    }
}

/// The time a request or a test may take, however many nodes it goes to.
struct Limit {
    started: Instant,
    /// 0 sets no limit.
    timeout_ms: u64,
    /// A node has answered, so the next one gets what is left.
    partly_used: bool,
}

impl Limit {
    fn starting_now(timeout_ms: u64) -> Self {
        Self {
            started: Instant::now(),
            timeout_ms,
            partly_used: false,
        }
    }

    fn end(&self) -> Option<Instant> {
        (self.timeout_ms > 0).then(|| self.started + Duration::from_millis(self.timeout_ms))
    }

    fn elapsed_ms(&self) -> u64 {
        u64::try_from(self.started.elapsed().as_millis()).unwrap_or(u64::MAX)
    }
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

/// Runs the connecting step `work` until `limit` ends, and for [`CONNECT_TIMEOUT_MS`] at most.
/// The outer error is the run's being cancelled, the inner one the step's own.
async fn connect<T>(
    address: &Address,
    limit: &Limit,
    cancel: &mut Cancel<'_>,
    work: impl Future<Output = Result<T, PremanError>>,
) -> Result<Result<T, PremanError>, PremanError> {
    let longest = Instant::now() + Duration::from_millis(CONNECT_TIMEOUT_MS);
    let (until, why) = match limit.end() {
        Some(end) if end < longest && limit.partly_used => (
            end,
            format!(
                "no answer before the request's limit of {} ms, which covers every node it goes to",
                limit.timeout_ms
            ),
        ),
        Some(end) if end < longest => (end, format!("no answer within {} ms", limit.timeout_ms)),
        _ => (longest, format!("no answer within {CONNECT_TIMEOUT_MS} ms")),
    };
    match guard(cancel, Some(until), work).await {
        Ok(result) => Ok(result),
        Err(Halt::Cancelled(error)) => Err(error),
        Err(Halt::TimedOut) => Ok(Err(unreachable(address, [why]))),
    }
}
