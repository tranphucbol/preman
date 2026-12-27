//! SQL requests (record 131): one statement against MySQL, TiDB, Postgres or SQLite, its
//! `{{tokens}}` placed by where they stand ([`bind`]), its rows capped, its time bounded, and its
//! writes refused, rolled back, committed or held open for the window to decide.
//!
//! The crate takes a resolved connection url and a bound statement; which file named them and
//! where the variables came from is the runner's business.

pub mod bind;
pub mod dialect;
pub mod format;
mod hold;
mod kept;
mod login;
mod mysql;
mod postgres;
pub mod probe;
mod sqlite;
pub mod statement;
pub mod tidb;
mod value;

use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::Arc;
use std::time::{Duration, Instant};

use preman_errors::{Exit, PremanError};
use preman_tls::certs::TlsCertOptions;
use serde_json::{Map, Value, json};

pub use bind::{Bound, Param, TokenKind, TokenUse};
pub use dialect::{Brand, Dialect, MASKED_PASSWORD, mask_password};
pub use hold::{HOLD_SECONDS, finish_hold, hold_is_open};
pub use kept::{Kept, kept_statement};
pub use preman_sql_url::ResolvedUrl;
pub use probe::{CertCheck, Probe, ProbeOutcome, TlsFacts, probe};
pub use value::MAX_RESULT_BYTES;

/// Rows a request keeps when its settings name no limit; Postman's default too.
pub const DEFAULT_ROW_LIMIT: u64 = 1000;
/// How long a statement may run when its settings name no timeout.
pub const DEFAULT_TIMEOUT_MS: u64 = 30_000;
/// The media type of the body a SQL result publishes to the window and the history.
pub const CONTENT_TYPE: &str = "application/vnd.preman.sql+json";
/// How long the client waits past the server's own limit before it drops the connection: the
/// server's error says more, so it gets the first chance.
const CLIENT_GRACE_MS: u64 = 1000;
/// The longest limit every server takes, about 24 days: Postgres and SQLite count milliseconds in
/// 32 bits, and MariaDB refuses more than a year. A longer one is held to it.
const MAX_TIMEOUT_MS: u64 = i32::MAX as u64;

/// A request's `settings`, resolved.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Settings {
    /// 0 keeps every row up to [`MAX_RESULT_BYTES`].
    pub row_limit: u64,
    /// 0 sets no limit; a limit past [`MAX_TIMEOUT_MS`] counts as that.
    pub timeout_ms: u64,
    /// Postgres only: the schema unqualified names resolve against.
    pub schema: Option<String>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            row_limit: DEFAULT_ROW_LIMIT,
            timeout_ms: DEFAULT_TIMEOUT_MS,
            schema: None,
        }
    }
}

/// A statement that is about to run and that the server keeps at once, whatever preman does after.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeptStatement {
    /// Its verb and the kind of object it works on: `DROP TABLE`.
    pub name: String,
    /// The server, as [`SqlResult::server`] names it.
    pub server: String,
}

/// Asks someone whether a [`KeptStatement`] may run. The answer is a yes only when it is `true`.
pub type AskKept = Arc<dyn Fn(KeptStatement) -> tokio::sync::oneshot::Receiver<bool> + Send + Sync>;

/// What a run that would roll back does with a [`KeptStatement`].
#[derive(Clone)]
pub enum KeptPolicy {
    /// Refuses it, with this advice on how to run it.
    Refuse(String),
    Ask(AskKept),
}

/// What happens to what the statement changed. A statement the server keeps at once
/// ([`kept_statement`]) runs under `Rollback` and `Hold` only after a yes to [`KeptPolicy::Ask`],
/// and is committed then.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WriteMode {
    /// A statement that changes data is refused (the default: `mutationsEnabled` off).
    ReadOnly,
    /// The statement runs in a transaction that is rolled back (the CLI without `--commit`).
    Rollback,
    /// The statement runs in a transaction that is committed.
    Commit,
    /// The transaction stays open for [`finish_hold`], and rolls back after [`HOLD_SECONDS`].
    Hold,
}

/// One statement to run.
#[derive(Clone)]
pub struct Query {
    /// The connection url with its variables resolved.
    pub url: ResolvedUrl,
    /// Where a relative SQLite path starts: the workspace root.
    pub base_dir: PathBuf,
    pub bound: Bound,
    pub settings: Settings,
    pub write: WriteMode,
    /// The run's `--ssl-*` layers, which a TLS connection trusts as HTTP and gRPC do.
    pub tls: TlsCertOptions,
    /// What becomes of a [`KeptStatement`] unless `write` commits.
    pub kept: KeptPolicy,
}

impl Query {
    pub(crate) fn unparsed(&self, cause: impl std::fmt::Display) -> PremanError {
        PremanError::new(format!(
            "connection url \"{}\" does not parse",
            self.url.shown()
        ))
        .with_details(self.causes(cause))
    }

    /// The server could not be reached or refused the connection.
    pub(crate) fn unreachable(
        &self,
        dialect: Dialect,
        cause: impl std::fmt::Display,
    ) -> PremanError {
        PremanError::new(format!(
            "could not connect to {} at {}",
            dialect.label(),
            self.url.shown()
        ))
        .with_exit_code(Exit::Transport)
        .with_details(self.causes(cause))
    }

    /// The driver's cause, and what to do when a password in the url is behind it.
    fn causes(&self, cause: impl std::fmt::Display) -> Vec<String> {
        let advice = self.url.advice().map(str::to_owned);
        std::iter::once(self.url.cause(cause))
            .chain(advice)
            .collect()
    }
}

/// One result column.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Column {
    pub name: String,
    /// The server's name for the column's type, as it reports it.
    pub type_name: String,
}

/// What became of the transaction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ending {
    /// A read in a read-only transaction.
    ReadOnly,
    RolledBack,
    /// It was to be rolled back, but the statement ended it by itself, or the server could not undo
    /// all of it: what the statement changed may be kept.
    NotRolledBack,
    Committed,
    /// Still open: commit or roll back with [`finish_hold`] before `seconds` pass.
    Held {
        id: u64,
        seconds: u64,
    },
}

impl Ending {
    /// The name the wire, the history and the CLI carry.
    pub fn name(self) -> &'static str {
        match self {
            Self::ReadOnly => "read-only",
            Self::RolledBack => "rolled-back",
            Self::NotRolledBack => "not-rolled-back",
            Self::Committed => "committed",
            Self::Held { .. } => "open",
        }
    }
}

/// What a statement returned.
#[derive(Clone, Debug, PartialEq)]
pub struct SqlResult {
    pub dialect: Dialect,
    /// The server as the response line names it: `MySQL 8.4.3`, `TiDB v8.5.1`, `Postgres 16.4`.
    pub server: String,
    pub columns: Vec<Column>,
    pub rows: Vec<Vec<Value>>,
    /// Rows a statement without a result set changed.
    pub rows_affected: Option<u64>,
    /// Rows past the row limit or [`MAX_RESULT_BYTES`] were not kept.
    pub truncated: bool,
    pub ending: Ending,
    pub duration_ms: u64,
}

impl SqlResult {
    /// The body the window draws its grid from and the history keeps.
    pub fn body(&self) -> Value {
        let columns = self
            .columns
            .iter()
            .map(|column| json!({ "name": column.name, "type": column.type_name }))
            .collect::<Vec<_>>();
        let mut body = Map::new();
        body.insert("server".into(), Value::String(self.server.clone()));
        body.insert("columns".into(), Value::Array(columns));
        body.insert(
            "rows".into(),
            Value::Array(self.rows.iter().cloned().map(Value::Array).collect()),
        );
        body.insert(
            "rowsAffected".into(),
            self.rows_affected.map_or(Value::Null, Value::from),
        );
        body.insert("truncated".into(), Value::Bool(self.truncated));
        body.insert(
            "transaction".into(),
            Value::String(self.ending.name().into()),
        );
        if let Ending::Held { id, seconds } = self.ending {
            body.insert("holdId".into(), Value::from(id));
            body.insert("holdSeconds".into(), Value::from(seconds));
        }
        Value::Object(body)
    }

    /// What `pm.response.json()` returns: one object per row, keyed by column name. A later column
    /// of the same name wins, as it does in the Node drivers.
    pub fn records(&self) -> Value {
        Value::Array(
            self.rows
                .iter()
                .map(|row| {
                    let object = self
                        .columns
                        .iter()
                        .zip(row)
                        .map(|(column, cell)| (column.name.clone(), cell.clone()))
                        .collect::<Map<_, _>>();
                    Value::Object(object)
                })
                .collect(),
        )
    }
}

/// A future that resolves, with the error to return, when the run is cancelled.
pub type Cancel<'a> = Pin<Box<dyn Future<Output = PremanError> + 'a>>;

/// Runs `query`. `cancel` resolving stops it, as a server-side kill where the dialect has one.
pub async fn run(query: Query, cancel: Cancel<'_>) -> Result<SqlResult, PremanError> {
    let dialect = Dialect::of_url(query.url.shown())?;
    if query.write == WriteMode::Hold {
        return hold::run_held(query, dialect, cancel).await;
    }
    let decision = match query.write {
        WriteMode::Commit => Decision::Commit,
        _ => Decision::Rollback,
    };
    execute(&query, dialect, cancel, &mut Fixed(decision)).await
}

pub(crate) async fn execute<F: Finish>(
    query: &Query,
    dialect: Dialect,
    cancel: Cancel<'_>,
    finish: &mut F,
) -> Result<SqlResult, PremanError> {
    let mut stop = Stop::new(cancel, query.settings.timeout_ms);
    match dialect {
        Dialect::Mysql => mysql::execute(query, &mut stop, finish).await,
        Dialect::Postgres => postgres::execute(query, &mut stop, finish).await,
        Dialect::Sqlite => sqlite::execute(query, &mut stop, finish).await,
    }
}

/// Commit or roll back.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Decision {
    Commit,
    Rollback,
}

/// Decides, once the result is in, what becomes of the transaction.
pub(crate) trait Finish {
    fn decide(&mut self, result: &SqlResult) -> impl Future<Output = Decision>;
}

struct Fixed(Decision);

impl Finish for Fixed {
    async fn decide(&mut self, _result: &SqlResult) -> Decision {
        self.0
    }
}

/// The ending a decision leaves, given the request's write mode.
pub(crate) fn ending_for(write: WriteMode, decision: Decision) -> Ending {
    match (write, decision) {
        (WriteMode::ReadOnly, _) => Ending::ReadOnly,
        (_, Decision::Commit) => Ending::Committed,
        (_, Decision::Rollback) => Ending::RolledBack,
    }
}

/// Why a guarded step stopped early.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Interrupt {
    Cancelled,
    TimedOut,
}

/// The cancel future and the deadline every step from connecting to the last row runs under.
pub(crate) struct Stop<'a> {
    cancel: Cancel<'a>,
    deadline: Option<tokio::time::Instant>,
    timeout_ms: u64,
    started: Instant,
    pub interrupted: Option<Interrupt>,
}

impl<'a> Stop<'a> {
    fn new(cancel: Cancel<'a>, timeout_ms: u64) -> Self {
        let timeout_ms = timeout_ms.min(MAX_TIMEOUT_MS);
        let deadline = (timeout_ms > 0).then(|| {
            tokio::time::Instant::now() + Duration::from_millis(timeout_ms + CLIENT_GRACE_MS)
        });
        Self {
            cancel,
            deadline,
            timeout_ms,
            started: Instant::now(),
            interrupted: None,
        }
    }

    /// Runs `work` until it ends, the run is cancelled or the deadline passes.
    pub async fn guard<T>(
        &mut self,
        work: impl Future<Output = Result<T, PremanError>>,
    ) -> Result<T, PremanError> {
        let deadline = async {
            match self.deadline {
                Some(at) => tokio::time::sleep_until(at).await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            result = work => result,
            error = &mut self.cancel => {
                self.interrupted = Some(Interrupt::Cancelled);
                Err(error)
            }
            () = deadline => {
                self.interrupted = Some(Interrupt::TimedOut);
                Err(timed_out(self.timeout_ms))
            }
        }
    }

    /// Runs `wait`, someone's answer, until the run is cancelled. It takes nothing off the
    /// statement's time.
    pub async fn paused<T>(&mut self, wait: impl Future<Output = T>) -> Result<T, PremanError> {
        let asked = Instant::now();
        let answer = tokio::select! {
            answer = wait => Ok(answer),
            error = &mut self.cancel => {
                self.interrupted = Some(Interrupt::Cancelled);
                Err(error)
            }
        };
        let waited = asked.elapsed();
        self.started += waited;
        self.deadline = self.deadline.map(|deadline| deadline + waited);
        answer
    }

    pub fn elapsed_ms(&self) -> u64 {
        u64::try_from(self.started.elapsed().as_millis()).unwrap_or(u64::MAX)
    }

    pub fn timeout_ms(&self) -> u64 {
        self.timeout_ms
    }
}

/// The statement ran past `queryTimeoutMs`.
pub(crate) fn timed_out(timeout_ms: u64) -> PremanError {
    PremanError::new(format!(
        "the statement ran past its {timeout_ms} ms timeout"
    ))
    .with_exit_code(Exit::Transport)
    .with_details(["raise settings.queryTimeoutMs in the request, or narrow the query"])
}

/// The server rejected the statement: exit 3, with the server's own words (decision 12).
pub(crate) fn rejected(message: &str, details: Vec<String>) -> PremanError {
    PremanError::new(message.trim().to_owned())
        .with_exit_code(Exit::Business)
        .with_details(details)
}

pub const WRITE_REFUSED: &str = "the statement changes data, and this request is read-only";

/// A write in a request whose `mutationsEnabled` is off, refused before it is sent.
pub(crate) fn refused_write() -> PremanError {
    rejected(
        WRITE_REFUSED,
        vec!["set settings.mutationsEnabled to true to run it in a transaction".to_owned()],
    )
}

/// A statement the server keeps at once, in a run that would roll it back, refused before it is
/// sent. `advice` says how to run it, or why it did not.
/// The advice is in the message: a flow shows no details of a request that failed.
pub(crate) fn refused_kept(kept: &KeptStatement, advice: &str) -> PremanError {
    rejected(
        &format!(
            "{} cannot be rolled back: {} keeps it at once; {advice}",
            kept.name, kept.server
        ),
        Vec::new(),
    )
}

/// A statement whose kind preman cannot read, in a run that would roll it back, refused before it is
/// sent: it may be one the server keeps. `comment` is the one that hides it.
pub(crate) fn refused_unclear(comment: Option<&str>) -> PremanError {
    let message = match comment {
        Some(comment) => {
            let line = comment.split_whitespace().collect::<Vec<_>>().join(" ");
            format!(
                "servers may read a comment in the statement in more than one way, so preman cannot \
                 tell whether a rollback would undo it; take the comment out or reword it: {}",
                cut_comment(&line)
            )
        }
        None => {
            "preman cannot tell which statement this is, so nor whether a rollback would undo it; \
                 take out the ; or the control character before it"
                .to_owned()
        }
    };
    rejected(&message, Vec::new())
}

/// What a failed statement may have left, as the last of its details.
pub(crate) const LEFT_BEHIND: [&str; 3] = [
    "it ended the transaction before it failed, so what it had changed by then may be kept",
    "it changed a table that has no transactions, so what it had changed by then is kept",
    "preman could not see what became of its transaction, so a change it made may be kept",
];
pub(crate) const ENDED_BEFORE_IT_FAILED: &str = LEFT_BEHIND[0];
pub(crate) const LEFT_ROWS: &str = LEFT_BEHIND[1];
pub(crate) const UNKNOWN_END: &str = LEFT_BEHIND[2];

/// What the statement that failed with `error` may have changed all the same, or none when nothing
/// says that it did.
pub fn left_behind(error: &PremanError) -> Option<&str> {
    let mut details = error.details.iter().map(String::as_str);
    details.find(|detail| LEFT_BEHIND.contains(detail))
}

/// How much of a comment a refusal shows.
const SHOWN_COMMENT_CHARS: usize = 80;

/// A read whose `comment` may hide a write, refused before it is sent.
pub(crate) fn refused_comment(comment: &str) -> PremanError {
    rejected(
        "servers may read a comment in the statement in more than one way, and this request is read-only",
        vec![format!(
            "take the comment out or reword it: {}",
            cut_comment(comment)
        )],
    )
}

fn cut_comment(comment: &str) -> String {
    let mut shown = comment
        .chars()
        .take(SHOWN_COMMENT_CHARS)
        .collect::<String>();
    if shown.len() < comment.len() {
        shown.push('…');
    }
    shown
}

/// A read of `length` bytes whose check does not fit in a message of `max_packet` bytes, refused
/// before it is sent.
pub(crate) fn refused_too_long(length: usize, max_packet: u64) -> PremanError {
    rejected(
        "the query is too long for the server to check, and this request is read-only",
        vec![format!(
            "the check takes twice the query's {length} bytes, and max_allowed_packet is {max_packet}: \
             shorten the query or raise max_allowed_packet"
        )],
    )
}

/// A message of `length` bytes that is longer than the server takes, refused before it is sent.
pub(crate) fn too_long(length: usize, max_packet: u64) -> PremanError {
    rejected(
        "the query is too long for the server",
        vec![format!(
            "it takes {length} bytes to send, and max_allowed_packet is {max_packet}: shorten the \
             query or raise max_allowed_packet"
        )],
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn given_a_comment_when_a_read_is_refused_for_it_then_the_error_shows_it_cut() {
        let error = refused_comment("/* logs/*.gz */");
        assert_eq!(error.exit_code, Exit::Business);
        assert_eq!(
            error.message,
            "servers may read a comment in the statement in more than one way, and this request is read-only"
        );
        assert_eq!(
            error.details,
            ["take the comment out or reword it: /* logs/*.gz */"]
        );
        let long = refused_comment(&"đ".repeat(SHOWN_COMMENT_CHARS + 1));
        assert!(long.details[0].ends_with("đ…"), "{}", long.details[0]);
    }
    #[test]
    fn given_a_timeout_past_every_servers_maximum_when_a_run_starts_then_it_is_held_to_it() {
        for (asked, held) in [
            (0, 0),
            (DEFAULT_TIMEOUT_MS, DEFAULT_TIMEOUT_MS),
            (MAX_TIMEOUT_MS, MAX_TIMEOUT_MS),
            (MAX_TIMEOUT_MS + 1, MAX_TIMEOUT_MS),
            (u64::MAX, MAX_TIMEOUT_MS),
        ] {
            let stop = Stop::new(Box::pin(std::future::pending()), asked);
            assert_eq!(stop.timeout_ms(), held, "{asked}");
            assert_eq!(stop.deadline.is_some(), asked > 0, "{asked}");
        }
    }
}
