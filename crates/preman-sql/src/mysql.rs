//! MySQL, MariaDB and TiDB through mysql_async, on rustls.

use std::borrow::Cow;
use std::fmt::Write as _;
use std::time::Duration;

use mysql_async::consts::{ColumnFlags, ColumnType, StatusFlags};
use mysql_async::prelude::{Protocol, Queryable};
use mysql_async::{
    ClientIdentity, Conn, DriverError, Opts, OptsBuilder, Params, QueryResult, SslOpts,
    Value as MyValue,
};
use mysql_common::named_params::ParsedNamedParams;
use preman_errors::{Exit, PremanError, SourceLocation};
use serde_json::Value;

use crate::bind::Param;
use crate::kept::failed_before_a_change;
use crate::login::log_in;
use crate::probe::{CertCheck, TlsFacts, engine_label, host_of};
use crate::statement::{Refusal, moves_a_sequence, refusal};
use crate::tidb::{Kill, is_mariadb, kill_for, server_label, tidb_version};
use crate::value::{self, Collector};
use crate::{
    Column, Decision, Dialect, ENDED_BEFORE_IT_FAILED, Ending, Finish, Kept, KeptPolicy,
    KeptStatement, LEFT_ROWS, Query, SqlResult, Stop, UNKNOWN_END, WriteMode, ending_for,
    kept_statement, left_behind, refused_comment, refused_kept, refused_too_long, refused_unclear,
    refused_write, rejected, timed_out, too_long,
};

const MYSQL_SCHEME: &str = "mysql";
/// The url parameter MySQL's own clients read; mysql_async refuses parameters it does not know.
const SSL_MODE_PARAMS: [&str; 2] = ["ssl-mode", "sslmode"];
/// MySQL's charset number for binary strings: such a column's bytes are not text.
const BINARY_CHARSET: u16 = 63;
/// The server ended the statement at `max_execution_time` or at MariaDB's `max_statement_time`, or
/// a kill interrupted it.
const TIMEOUT_CODES: [u16; 3] = [3024, 1969, 1317];
/// How TiDB 4 ends a write at `max_execution_time`. The code is the one TiDB gives any error without
/// a code of its own, so only the message tells.
const TIDB_4_TIMEOUT: (u16, &str) = (1105, "context canceled");
/// The server does not have the variable a `SET` names.
const UNKNOWN_VARIABLE_CODE: u16 = 1193;
const MS_PER_SECOND: u64 = 1000;
/// How long a kill on a second connection may take before preman stops waiting for it.
const KILL_TIMEOUT: Duration = Duration::from_secs(2);
/// The server knows the statement but does not prepare its kind.
const NOT_PREPARABLE_CODE: u16 = 1295;
/// The session variable and the prepared statement that check a read-only text.
const CHECK_NAME: &str = "preman_check";
/// The prepared statement of a query mysql_async would misread, and the session variable that holds
/// its text; a value's variable adds its place.
const BOUND_NAME: &str = "preman_bound";
/// Ends the transaction the check ran in. A server whose `completion_type` is not the default would
/// close the connection or open another transaction after a bare `ROLLBACK`.
const END_CHECK: &str = "ROLLBACK AND NO CHAIN NO RELEASE";
/// Marks the transaction a write runs in. It is gone once the statement, or a procedure it called,
/// ended that transaction, even when another one was started after it.
const MARK: &str = "SAVEPOINT preman_start";
const RELEASE_MARK: &str = "RELEASE SAVEPOINT preman_start";
/// The server knows no such savepoint.
const NO_SAVEPOINT_CODE: u16 = 1305;
/// The rollback left rows in a table whose engine has no transactions, such as MyISAM.
const NOT_ALL_ROLLED_BACK_CODE: u16 = 1196;
/// The byte in front of a query's text that says the message is a query.
const COMMAND_BYTES: u64 = 1;
/// Makes a session read and print UTF-8, which is all preman sends, whatever `init_connect` or the
/// login set. The client charset alone is not enough: rows would still come back in the results
/// charset, and MySQL turns a character the connection charset lacks into `?`. A connection charset
/// that is UTF-8 already keeps its collation, which `SET NAMES` would replace with the server's
/// default; any other gets the one mysql_async logs in with.
const SPEAK_UTF8: &str = "SET character_set_client = utf8mb4, character_set_results = utf8mb4, \
     collation_connection = IF(@@character_set_connection = 'utf8mb4', @@collation_connection, 'utf8mb4_general_ci')";
const ROW_LIMIT_PADDING: u64 = 1;
const TYPE_PREFIX: &str = "MYSQL_TYPE_";
/// The only statement a connection test runs.
const VERSION_PROBE: &str = "SELECT VERSION()";
/// The same, with the session's TLS version, when TLS is on.
const VERSION_AND_TLS_PROBE: &str = "SELECT VERSION(), (SELECT VARIABLE_VALUE FROM performance_schema.session_status WHERE VARIABLE_NAME = 'Ssl_version')";
/// The TLS version on MariaDB, whose `performance_schema` is off and empty by default.
const MARIADB_TLS_PROBE: &str = "SHOW SESSION STATUS LIKE 'Ssl_version'";

/// MySQL makes up a login method for a user it does not know, so that nobody can tell which exist.
const UNSUPPORTED_LOGIN: &str = "MySQL asked for a login method preman does not support. It also does this for a user that does not exist, so check the user name.";

/// Why a statement someone was asked about did not run.
const ANSWERED_NO: &str = "you chose not to run it, so it was not sent";

/// The one way a query preman bound can name another number of parameters than it has.
const OWN_MARK: &str = "each {{variable}} is sent as a ?, so the query cannot hold a ? of its own: write a {{variable}} there";

/// How a url's `ssl-mode` asks for TLS.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SslMode {
    Disabled,
    /// Encrypt, trust any certificate (`REQUIRED`, MySQL's own meaning).
    Required,
    /// Encrypt, check the certificate chain but not the host name.
    VerifyCa,
    /// Encrypt and check both.
    VerifyIdentity,
}

/// The url mysql_async reads (scheme `mysql`, no `ssl-mode`), and the mode it named.
fn split_url(url: &str) -> Result<(String, SslMode), url::ParseError> {
    let mut parsed = url::Url::parse(url)?;
    let mut mode = SslMode::Disabled;
    let kept = parsed
        .query_pairs()
        .filter_map(|(key, value)| {
            if SSL_MODE_PARAMS.contains(&key.as_ref()) {
                mode = match value.to_ascii_uppercase().replace('-', "_").as_str() {
                    "REQUIRED" | "REQUIRE" | "PREFERRED" | "PREFER" => SslMode::Required,
                    "VERIFY_CA" => SslMode::VerifyCa,
                    "VERIFY_IDENTITY" | "VERIFY_FULL" => SslMode::VerifyIdentity,
                    _ => SslMode::Disabled,
                };
                None
            } else {
                Some((key.into_owned(), value.into_owned()))
            }
        })
        .collect::<Vec<_>>();
    if kept.is_empty() {
        parsed.set_query(None);
    } else {
        parsed.query_pairs_mut().clear().extend_pairs(kept);
    }
    let rest = parsed.as_str().split_once(':').map_or("", |(_, rest)| rest);
    Ok((format!("{MYSQL_SCHEME}:{rest}"), mode))
}

fn options(query: &Query) -> Result<Opts, PremanError> {
    let (url, mode) = split_url(query.url.as_str()).map_err(|error| query.unparsed(error))?;
    let opts = Opts::from_url(&url).map_err(|error| query.unparsed(error))?;
    let ssl = match mode {
        SslMode::Disabled => None,
        _ => Some(ssl_options(query, mode)?),
    };
    Ok(OptsBuilder::from_opts(opts)
        .prefer_socket(false)
        .stmt_cache_size(0)
        .init(vec![SPEAK_UTF8])
        .ssl_opts(ssl)
        .into())
}

/// The run's `--ssl-*` layers as mysql_async takes them: it builds its own rustls config, so the
/// layers are handed over one by one rather than as preman-tls's `ClientConfig`.
fn ssl_options(query: &Query, mode: SslMode) -> Result<SslOpts, PremanError> {
    let tls = &query.tls;
    let mut ssl = SslOpts::default();
    if let Some(pem) = &tls.extra_ca_certs {
        ssl = ssl.with_root_certs(vec![pem.clone().into()]);
    }
    if let (Some(cert), Some(key)) = (&tls.client_cert, &tls.client_key) {
        ssl = ssl.with_client_identity(Some(ClientIdentity::new(
            cert.clone().into(),
            key.clone().into(),
        )));
    }
    let insecure = tls.insecure || mode == SslMode::Required;
    Ok(ssl
        .with_danger_accept_invalid_certs(insecure)
        .with_danger_skip_domain_validation(insecure || mode == SslMode::VerifyCa))
}

pub(crate) async fn execute<F: Finish>(
    query: &Query,
    stop: &mut Stop<'_>,
    finish: &mut F,
) -> Result<SqlResult, PremanError> {
    let opts = options(query)?;
    let mut conn = stop
        .guard(async {
            log_in(&opts)
                .await
                .map_err(|error| not_connected(&error, query))
        })
        .await?;
    let timeout_ms = stop.timeout_ms();
    let (version, connection_id, server_packet): (String, u64, u64) = stop
        .guard(async {
            conn.query_first("SELECT VERSION(), CONNECTION_ID(), @@max_allowed_packet")
                .await
                .map_err(|error| failure(&error, query, "", timeout_ms))
                .map(Option::unwrap_or_default)
        })
        .await?;
    let max_packet = opts
        .max_allowed_packet()
        .map_or(server_packet, |own| server_packet.min(own as u64));
    let confirmed = match confirm_kept(query, &version, stop).await {
        Ok(confirmed) => confirmed,
        Err(refusal) => {
            let _ = conn.disconnect().await;
            return Err(refusal);
        }
    };
    let query = confirmed.as_ref().unwrap_or(query);
    let ran = stop
        .guard(statement(
            &mut conn, query, &version, max_packet, timeout_ms,
        ))
        .await;
    let (mut result, in_transaction) = match ran {
        Ok(ran) => ran,
        Err(mut error) => {
            let writes = query.write != WriteMode::ReadOnly && refusal(&query.bound.sql).is_some();
            if stop.interrupted.is_some() {
                kill(&opts, &version, connection_id).await;
                // The connection is still busy with the statement, so nobody can ask it.
                if writes {
                    error.details.push(UNKNOWN_END.to_owned());
                }
            } else {
                let rolled_back = conn.query_drop("ROLLBACK").await.is_ok();
                if writes
                    && left_behind(&error).is_none()
                    && rolled_back
                    && left_rows(&mut conn).await
                {
                    error.details.push(LEFT_ROWS.to_owned());
                }
                let _ = conn.disconnect().await;
            }
            return Err(error);
        }
    };
    result.duration_ms = stop.elapsed_ms();
    let decision = if !in_transaction {
        Decision::Rollback
    } else if query.write == WriteMode::Commit {
        Decision::Commit
    } else {
        finish.decide(&result).await
    };
    let end = match decision {
        Decision::Commit => "COMMIT",
        Decision::Rollback => "ROLLBACK",
    };
    conn.query_drop(end)
        .await
        .map_err(|error| failure(&error, query, &result.server, 0))?;
    result.ending = match ending_for(query.write, decision) {
        Ending::RolledBack if !in_transaction || left_rows(&mut conn).await => {
            Ending::NotRolledBack
        }
        ending => ending,
    };
    let _ = conn.disconnect().await;
    Ok(result)
}

/// Settles what becomes of a statement the server keeps at once, before anything of it is sent:
/// none when `query` runs as it is, the committing query after a yes, or the refusal.
async fn confirm_kept(
    query: &Query,
    version: &str,
    stop: &mut Stop<'_>,
) -> Result<Option<Query>, PremanError> {
    if !may_roll_back(query.write) {
        return Ok(None);
    }
    let name = match kept_statement(&query.bound.sql, version) {
        Kept::No => return Ok(None),
        // Nobody can say yes to a statement that preman cannot name.
        Kept::Unclear(comment) => return Err(refused_unclear(comment.as_deref())),
        Kept::Yes(name) => name,
    };
    let kept = KeptStatement {
        name,
        server: server_label(version),
    };
    match &query.kept {
        KeptPolicy::Refuse(advice) => Err(refused_kept(&kept, advice)),
        KeptPolicy::Ask(ask) => match stop.paused(ask(kept.clone())).await? {
            Ok(true) => Ok(Some(Query {
                write: WriteMode::Commit,
                ..query.clone()
            })),
            _ => Err(refused_kept(&kept, ANSWERED_NO)),
        },
    }
}

fn may_roll_back(write: WriteMode) -> bool {
    matches!(write, WriteMode::Rollback | WriteMode::Hold)
}

/// Whether the rollback just sent says that it could not undo everything.
async fn left_rows(conn: &mut Conn) -> bool {
    if conn.get_warnings() == 0 {
        return false;
    }
    let warnings: Result<Vec<(String, u16, String)>, _> = conn.query("SHOW WARNINGS").await;
    // A warning that cannot be read may be that one.
    warnings.map_or(true, |warnings| {
        warnings
            .iter()
            .any(|(_, code, _)| *code == NOT_ALL_ROLLED_BACK_CODE)
    })
}

/// Whether the transaction `begin` started is still the one the session is in. `marked` says
/// whether [`MARK`] was set: TiDB before 6.2 has no savepoints, and there the server's own flag
/// tells, which misses a transaction that was ended and followed by another.
async fn in_transaction(conn: &mut Conn, marked: bool) -> Result<bool, mysql_async::Error> {
    if marked {
        return match conn.query_drop(RELEASE_MARK).await {
            Ok(()) => Ok(true),
            Err(mysql_async::Error::Server(error)) if error.code == NO_SAVEPOINT_CODE => Ok(false),
            Err(error) => Err(error),
        };
    }
    conn.query_drop("DO 0").await?;
    Ok(conn.last_ok_packet().is_some_and(|ok| {
        ok.status_flags()
            .contains(StatusFlags::SERVER_STATUS_IN_TRANS)
    }))
}

/// A connection test (record 134): connect, read the version, and with TLS on the session's TLS
/// version in the same statement, then close. MariaDB is asked for the TLS version on its own; any
/// other server without `performance_schema` gets the version alone.
pub(crate) async fn probe(
    query: &Query,
    stop: &mut Stop<'_>,
) -> Result<(String, Option<TlsFacts>), PremanError> {
    let (_, mode) = split_url(query.url.as_str()).map_err(|error| query.unparsed(error))?;
    let opts = options(query)?;
    let mut conn = stop
        .guard(async {
            log_in(&opts)
                .await
                .map_err(|error| connect_failure(&error, query))
        })
        .await?;
    let (version, tls_version) = stop
        .guard(async {
            if mode == SslMode::Disabled {
                let version: Option<String> = conn
                    .query_first(VERSION_PROBE)
                    .await
                    .map_err(|error| connect_failure(&error, query))?;
                return Ok((version.unwrap_or_default(), None));
            }
            let (version, tls_version) = match conn
                .query_first::<(String, Option<String>), _>(VERSION_AND_TLS_PROBE)
                .await
            {
                Ok(row) => row.unwrap_or_default(),
                Err(_) => conn
                    .query_first::<String, _>(VERSION_PROBE)
                    .await
                    .map(|version| (version.unwrap_or_default(), None))
                    .map_err(|error| connect_failure(&error, query))?,
            };
            if tls_version.is_some() || !is_mariadb(&version) {
                return Ok((version, tls_version));
            }
            let status = conn
                .query_first::<(String, String), _>(MARIADB_TLS_PROBE)
                .await;
            Ok((version, status.ok().flatten().map(|(_, value)| value)))
        })
        .await?;
    let _ = conn.disconnect().await;
    let tls = match mode {
        SslMode::Disabled => TlsFacts::Off,
        _ => TlsFacts::On {
            version: tls_version.filter(|v| !v.is_empty()),
            check: match mode {
                _ if query.tls.insecure => CertCheck::NotChecked,
                SslMode::VerifyIdentity => CertCheck::Host(host_of(query.url.as_str())),
                SslMode::VerifyCa => CertCheck::Chain,
                _ => CertCheck::NotChecked,
            },
        },
    };
    Ok((server_label(&version), Some(tls)))
}

/// A refusal while connecting carries the server's own message and code, as a statement's does;
/// a login method preman does not speak ended the login at a server that was reached; anything else
/// could not reach the server.
fn connect_failure(error: &mysql_async::Error, query: &Query) -> PremanError {
    match error {
        mysql_async::Error::Server(server_error) => rejected(
            &server_error.message,
            vec![format!(
                "{} {}, SQLSTATE {}",
                engine_label(query.url.as_str()),
                server_error.code,
                server_error.state
            )],
        ),
        other if unsupported_login(other) => {
            let failure = not_connected(other, query).with_exit_code(Exit::Business);
            // A connection test shows one line under the message.
            let line = failure.details.join(". ");
            failure.with_details([line])
        }
        other => not_connected(other, query),
    }
}

fn unsupported_login(error: &mysql_async::Error) -> bool {
    matches!(
        error,
        mysql_async::Error::Driver(mysql_async::DriverError::UnknownAuthPlugin { .. })
    )
}

fn not_connected(error: &mysql_async::Error, query: &Query) -> PremanError {
    let mut failure = query.unreachable(Dialect::Mysql, error);
    if unsupported_login(error) {
        failure.details.push(UNSUPPORTED_LOGIN.to_owned());
    }
    failure
}

async fn statement(
    conn: &mut Conn,
    query: &Query,
    version: &str,
    max_packet: u64,
    timeout_ms: u64,
) -> Result<(SqlResult, bool), PremanError> {
    if query.write == WriteMode::ReadOnly {
        match refusal(&query.bound.sql) {
            Some(Refusal::Write) => return Err(refused_write()),
            Some(Refusal::Comment(comment)) => return Err(refused_comment(comment)),
            None if tidb_version(version).is_some() && moves_a_sequence(&query.bound.sql) => {
                return Err(refused_write());
            }
            None => {}
        }
    }
    send(conn, query, version, max_packet, timeout_ms).await
}

/// The result, and whether the transaction it ran in is still open.
async fn send(
    conn: &mut Conn,
    query: &Query,
    version: &str,
    max_packet: u64,
    timeout_ms: u64,
) -> Result<(SqlResult, bool), PremanError> {
    let fail = |error: mysql_async::Error, server: &str| failure(&error, query, server, timeout_ms);
    let server = server_label(version);
    let tidb = tidb_version(version).is_some();
    let sql = &query.bound.sql;
    let limit = if timeout_ms > 0 {
        limit_time(conn, version, timeout_ms)
            .await
            .map_err(|error| fail(error, &server))?
    } else {
        None
    };
    if query.settings.row_limit > 0 {
        let cap = query.settings.row_limit + ROW_LIMIT_PADDING;
        conn.query_drop(format!("SET SESSION sql_select_limit = {cap}"))
            .await
            .map_err(|error| fail(error, &server))?;
    }
    // TiDB ignores (4.x) or refuses (5.x and later) READ ONLY; the classification above guards it.
    let begin = if query.write == WriteMode::ReadOnly && !tidb {
        "START TRANSACTION READ ONLY"
    } else {
        "START TRANSACTION"
    };
    if query.write == WriteMode::ReadOnly && query.bound.params.is_empty() {
        let check = format!("{begin}; {}", prepare_only(sql, tidb));
        // Sending a longer message would fail as if the server had gone away.
        if check.len() as u64 + COMMAND_BYTES >= max_packet {
            return Err(refused_too_long(sql.len(), max_packet));
        }
        holds_one_statement(conn, check)
            .await
            .map_err(|error| fail(error, &server))?;
        // A new transaction, whose start clears the warnings the prepare may have left.
        conn.query_drop(format!("{END_CHECK}; {begin}")).await
    } else {
        conn.query_drop(begin).await
    }
    .map_err(|error| fail(error, &server))?;
    let params = &query.bound.params;
    let fits = |message: &str| {
        // The driver would drop the connection over a longer message.
        if message.len() as u64 + COMMAND_BYTES >= max_packet {
            return Err(too_long(message.len(), max_packet));
        }
        Ok(())
    };
    fits(sql)?;
    let text = if params.is_empty() {
        Some(Cow::Borrowed(sql.as_str()))
    } else if driver_misreads(sql) {
        let prepare = prepare_bound(sql, params, tidb);
        fits(&prepare)?;
        conn.query_drop(prepare)
            .await
            .map_err(|error| fail(error, &server))?;
        Some(Cow::Owned(execute_bound(params.len())))
    } else {
        None
    };
    // A commit sets it too: when the statement fails, it tells whether a change went in before that.
    let writes = query.write != WriteMode::ReadOnly;
    let marked = writes && conn.query_drop(MARK).await.is_ok();
    let collected = if let Some(text) = text {
        match conn.query_iter(text).await {
            Ok(result) => collect(result, query.settings.row_limit).await,
            Err(error) => Err(error),
        }
    } else {
        let params = Params::Positional(params.iter().map(param).collect());
        match conn.exec_iter(sql.as_str(), params).await {
            Ok(result) => collect(result, query.settings.row_limit).await,
            Err(error) => Err(error),
        }
    };
    let (columns, rows, rows_affected, truncated) = match collected {
        Ok(collected) => collected,
        Err(error) => {
            // The server's own error already says that nothing changed.
            let harmless = matches!(&error, mysql_async::Error::Server(e)
                if failed_before_a_change(e.code, sql));
            let mut failed = fail(error, &server);
            if writes {
                let left = match in_transaction(conn, marked).await {
                    Ok(true) => None,
                    Ok(false) if harmless => None,
                    Ok(false) => Some(ENDED_BEFORE_IT_FAILED),
                    Err(_) => Some(UNKNOWN_END),
                };
                failed.details.extend(left.map(str::to_owned));
            }
            return Err(failed);
        }
    };
    let still_open = !may_roll_back(query.write)
        || in_transaction(conn, marked).await.map_err(|error| {
            let mut failed = fail(error, &server);
            failed.details.push(UNKNOWN_END.to_owned());
            failed
        })?;
    // The timeout is the statement's. MariaDB would hold a commit to it too, which MySQL does not.
    if limit == Some(TimeLimit::MaxStatementTime) && writes {
        conn.query_drop("SET SESSION max_statement_time = DEFAULT")
            .await
            .map_err(|error| fail(error, &server))?;
    }
    let result = SqlResult {
        dialect: Dialect::Mysql,
        server,
        columns,
        rows,
        rows_affected,
        truncated,
        ending: Ending::ReadOnly,
        duration_ms: 0,
    };
    Ok((result, still_open))
}

/// The variable a server ends a slow statement by.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TimeLimit {
    /// MySQL and TiDB, in milliseconds. MySQL holds only a `SELECT` to it.
    MaxExecutionTime,
    /// MariaDB, in seconds. It holds every statement to it, writes and commits included.
    MaxStatementTime,
}

impl TimeLimit {
    /// The likelier one first. A version string can be made up, by a proxy or by MariaDB's own
    /// `--version`, so it only decides which one is asked for first.
    fn candidates(version: &str) -> [Self; 2] {
        if is_mariadb(version) {
            [Self::MaxStatementTime, Self::MaxExecutionTime]
        } else {
            [Self::MaxExecutionTime, Self::MaxStatementTime]
        }
    }

    fn set(self, timeout_ms: u64) -> String {
        match self {
            Self::MaxExecutionTime => format!("SET SESSION max_execution_time = {timeout_ms}"),
            Self::MaxStatementTime => format!(
                "SET SESSION max_statement_time = {}.{:03}",
                timeout_ms / MS_PER_SECOND,
                timeout_ms % MS_PER_SECOND
            ),
        }
    }
}

/// Has the server itself end a statement at `timeout_ms`, and says by which variable. A server that
/// knows neither still runs the statement: [`Stop`] ends that one a moment later, with a kill from a
/// second connection, so the request keeps its timeout.
async fn limit_time(
    conn: &mut Conn,
    version: &str,
    timeout_ms: u64,
) -> Result<Option<TimeLimit>, mysql_async::Error> {
    for limit in TimeLimit::candidates(version) {
        match conn.query_drop(limit.set(timeout_ms)).await {
            Ok(()) => return Ok(Some(limit)),
            Err(mysql_async::Error::Server(error)) if error.code == UNKNOWN_VARIABLE_CODE => {}
            Err(error) => return Err(error),
        }
    }
    Ok(None)
}

/// Sends `check`, a transaction's start and the [`prepare_only`] of a text, and fails unless the
/// server itself reads that text as one statement. mysql_async lets every text query hold several
/// and cannot turn that off, so a second one the classification missed would run. A prepare takes
/// one only, and the statement itself waits for its execute. A server may work out a part of the
/// text while it prepares it, as TiDB does with the subqueries that name no outer column, so the
/// prepare stands in a transaction like the statement's own. The text is sent as text all the same,
/// for the values the two protocols print differently.
async fn holds_one_statement(conn: &mut Conn, check: String) -> Result<(), mysql_async::Error> {
    match conn.query_drop(check).await {
        Err(mysql_async::Error::Server(error)) if error.code == NOT_PREPARABLE_CODE => Ok(()),
        checked => checked,
    }
}

/// Prepares `sql` and lets it go, in one message. Not mysql_async's own prepare: that one looks for
/// `:name` parameters first, misreads some strings and refuses or rewrites the text. The text goes
/// as hex, so nothing in it can end the literal. The server converts it to the client charset before
/// it reads it and does not convert the text that runs, so the session is set to UTF-8 here again:
/// in any other charset the two could be read differently.
fn prepare_only(sql: &str, tidb: bool) -> String {
    format!(
        "{SPEAK_UTF8}; SET @{CHECK_NAME} = {}; PREPARE {CHECK_NAME} FROM @{CHECK_NAME}; DEALLOCATE PREPARE {CHECK_NAME}",
        hex_literal(sql, tidb)
    )
}

/// `text` as a literal nothing in the text can end, whatever `sql_mode` says about quotes. TiDB 4
/// refuses a charset in front of a hex literal, so TiDB is asked to convert the bytes instead.
fn hex_literal(text: &str, tidb: bool) -> String {
    let (open, close) = if tidb {
        ("CONVERT(x'", "' USING utf8mb4)")
    } else {
        ("_utf8mb4 x'", "'")
    };
    let mut literal = String::with_capacity(open.len() + text.len() * 2 + close.len());
    literal.push_str(open);
    for byte in text.bytes() {
        let _ = write!(literal, "{byte:02x}");
    }
    literal.push_str(close);
    literal
}

/// Whether mysql_async finds a `:name` parameter in `sql`. It looks for them before it prepares any
/// query, and then refuses the query or changes its text. preman binds by `?` alone, so each one it
/// finds is a misreading: its scanner skips the character after a `/` or a `-`, so a quote there
/// goes unseen and the strings behind it are read as code. mysql_common reads them right since the
/// first release after 0.38.2; with that one, only a `:name` that is no string is left, which the
/// server should be the one to refuse.
fn driver_misreads(sql: &str) -> bool {
    ParsedNamedParams::parse(sql.as_bytes()).map_or(true, |parsed| !parsed.params().is_empty())
}

/// Prepares `sql` by its name on the server and stores its values, for [`execute_bound`]: what
/// mysql_async's own prepare does, past its scanner. The text goes to the server as written, and a
/// value is only ever the value of a session variable. The cast gives a text the collation a value
/// mysql_async binds has: the connection's, and on TiDB always `utf8mb4_bin`.
fn prepare_bound(sql: &str, params: &[Param], tidb: bool) -> String {
    let collate = if tidb { " COLLATE utf8mb4_bin" } else { "" };
    let mut message = format!(
        "{SPEAK_UTF8}; SET @{BOUND_NAME} = {}",
        hex_literal(sql, tidb)
    );
    for (place, param) in params.iter().enumerate() {
        let _ = match param {
            Param::Text(text) => write!(
                message,
                ", @{BOUND_NAME}{place} = CAST({} AS CHAR){collate}",
                hex_literal(text, tidb)
            ),
            Param::Integer(number) => write!(message, ", @{BOUND_NAME}{place} = {number}"),
        };
    }
    let _ = write!(message, "; PREPARE {BOUND_NAME} FROM @{BOUND_NAME}");
    message
}

/// Runs what [`prepare_bound`] prepared with its `count` values.
fn execute_bound(count: usize) -> String {
    let values = (0..count)
        .map(|place| format!("@{BOUND_NAME}{place}"))
        .collect::<Vec<_>>()
        .join(", ");
    format!("EXECUTE {BOUND_NAME} USING {values}")
}

fn param(param: &Param) -> MyValue {
    match param {
        Param::Text(text) => MyValue::Bytes(text.clone().into_bytes()),
        Param::Integer(number) => MyValue::Int(*number),
    }
}

type Collected = (Vec<Column>, Vec<Vec<Value>>, Option<u64>, bool);

async fn collect<P: Protocol>(
    mut result: QueryResult<'_, 'static, P>,
    row_limit: u64,
) -> Result<Collected, mysql_async::Error> {
    let raw_columns = result
        .columns()
        .map(|columns| columns.to_vec())
        .unwrap_or_default();
    let columns = raw_columns
        .iter()
        .map(|column| Column {
            name: column.name_str().into_owned(),
            type_name: type_name(column.column_type()),
        })
        .collect::<Vec<_>>();
    let mut collector = Collector::new(row_limit);
    while let Some(row) = result.next().await? {
        let cells = row
            .unwrap()
            .into_iter()
            .zip(&raw_columns)
            .map(|(cell, column)| convert(cell, column))
            .collect();
        if !collector.push(cells) {
            break;
        }
    }
    let rows_affected = columns.is_empty().then(|| result.affected_rows());
    result.drop_result().await?;
    Ok((columns, collector.rows, rows_affected, collector.truncated))
}

fn type_name(column_type: ColumnType) -> String {
    let debug = format!("{column_type:?}");
    debug.strip_prefix(TYPE_PREFIX).unwrap_or(&debug).to_owned()
}

/// A cell as JSON. The text protocol sends every value as its text, so the column type decides
/// what the text is.
fn convert(cell: MyValue, column: &mysql_async::Column) -> Value {
    let column_type = column.column_type();
    let unsigned = column.flags().contains(ColumnFlags::UNSIGNED_FLAG);
    match cell {
        MyValue::NULL => Value::Null,
        MyValue::Int(number) => value::integer(number),
        MyValue::UInt(number) => value::unsigned(number),
        MyValue::Float(number) => value::float(f64::from(number)),
        MyValue::Double(number) => value::float(number),
        MyValue::Date(year, month, day, hour, minute, second, micros) => {
            let date = value::format_date(i64::from(year), month.into(), day.into());
            if column_type == ColumnType::MYSQL_TYPE_DATE {
                Value::String(date)
            } else {
                let time = value::format_time(hour.into(), minute.into(), second.into(), micros);
                Value::String(format!("{date} {time}"))
            }
        }
        MyValue::Time(negative, days, hours, minutes, seconds, micros) => {
            let hours = u64::from(days) * 24 + u64::from(hours);
            let sign = if negative { "-" } else { "" };
            Value::String(format!(
                "{sign}{}",
                value::format_time(hours, minutes.into(), seconds.into(), micros)
            ))
        }
        MyValue::Bytes(bytes) => text_cell(&bytes, column_type, unsigned, column.character_set()),
    }
}

fn text_cell(bytes: &[u8], column_type: ColumnType, unsigned: bool, charset: u16) -> Value {
    let text = std::str::from_utf8(bytes).ok();
    match (column_type, text) {
        (
            ColumnType::MYSQL_TYPE_TINY
            | ColumnType::MYSQL_TYPE_SHORT
            | ColumnType::MYSQL_TYPE_INT24
            | ColumnType::MYSQL_TYPE_LONG
            | ColumnType::MYSQL_TYPE_LONGLONG
            | ColumnType::MYSQL_TYPE_YEAR,
            Some(text),
        ) => {
            let parsed = if unsigned {
                text.parse::<u64>().ok().map(value::unsigned)
            } else {
                text.parse::<i64>().ok().map(value::integer)
            };
            parsed.unwrap_or_else(|| Value::String(text.to_owned()))
        }
        (ColumnType::MYSQL_TYPE_FLOAT | ColumnType::MYSQL_TYPE_DOUBLE, Some(text)) => text
            .parse::<f64>()
            .map_or_else(|_| Value::String(text.to_owned()), value::float),
        (ColumnType::MYSQL_TYPE_JSON, Some(text)) => value::json_text(text),
        // DECIMAL, dates and times arrive as text with the binary charset; they are still text.
        (
            ColumnType::MYSQL_TYPE_DECIMAL
            | ColumnType::MYSQL_TYPE_NEWDECIMAL
            | ColumnType::MYSQL_TYPE_DATE
            | ColumnType::MYSQL_TYPE_NEWDATE
            | ColumnType::MYSQL_TYPE_TIME
            | ColumnType::MYSQL_TYPE_TIME2
            | ColumnType::MYSQL_TYPE_DATETIME
            | ColumnType::MYSQL_TYPE_DATETIME2
            | ColumnType::MYSQL_TYPE_TIMESTAMP
            | ColumnType::MYSQL_TYPE_TIMESTAMP2,
            Some(text),
        ) => Value::String(text.to_owned()),
        (ColumnType::MYSQL_TYPE_BIT, _) => value::blob(bytes),
        (_, Some(text)) if charset != BINARY_CHARSET => Value::String(text.to_owned()),
        _ => value::blob(bytes),
    }
}

/// Stops the statement on the server, best effort, then lets the connection go.
async fn kill(opts: &Opts, server_version: &str, connection_id: u64) {
    if connection_id == 0 {
        return;
    }
    let Kill::Statement(sql) = kill_for(server_version, connection_id) else {
        return;
    };
    let attempt = async {
        if let Ok(mut killer) = log_in(opts).await {
            let _ = killer.query_drop(sql).await;
            let _ = killer.disconnect().await;
        }
    };
    let _ = tokio::time::timeout(KILL_TIMEOUT, attempt).await;
}

fn failure(
    error: &mysql_async::Error,
    query: &Query,
    server: &str,
    timeout_ms: u64,
) -> PremanError {
    match error {
        mysql_async::Error::Server(server_error) => {
            if timeout_ms > 0 && ended_at_timeout(server_error) {
                return timed_out(timeout_ms);
            }
            let engine = server.split(' ').next().unwrap_or("MySQL");
            let mut error = rejected(
                &server_error.message,
                vec![format!(
                    "{engine} {}, SQLSTATE {}",
                    server_error.code, server_error.state
                )],
            );
            if let Some((line, column)) = error_position(&server_error.message) {
                error = error.with_location(Some(SourceLocation {
                    file: String::new(),
                    line: u32::try_from(line).ok(),
                    column: u32::try_from(column).ok().filter(|column| *column > 0),
                }));
            }
            error
        }
        mysql_async::Error::Driver(refusal) if refused_unsent(refusal) => {
            let mut error = PremanError::new(format!(
                "{} did not run the query: the driver refused it",
                server_or(server)
            ))
            .with_details([query.url.cause(refusal)]);
            if matches!(refusal, DriverError::StmtParamsMismatch { .. }) {
                error.details.push(OWN_MARK.to_owned());
            }
            error
        }
        other => PremanError::new(format!("{} stopped answering", server_or(server)))
            .with_exit_code(Exit::Transport)
            .with_details([query.url.cause(other), query.url.shown().to_owned()]),
    }
}

fn ended_at_timeout(error: &mysql_async::ServerError) -> bool {
    TIMEOUT_CODES.contains(&error.code) || (error.code, error.message.as_str()) == TIDB_4_TIMEOUT
}

/// Whether the driver gave up on the query itself, with the server still there to answer.
fn refused_unsent(refusal: &DriverError) -> bool {
    matches!(
        refusal,
        DriverError::MixedParams
            | DriverError::Params(_)
            | DriverError::StmtParamsMismatch { .. }
            | DriverError::StmtParamsNumberExceedsLimit { .. }
    )
}

fn server_or(server: &str) -> &str {
    if server.is_empty() { "MySQL" } else { server }
}

/// The line (and column, on TiDB) a syntax error names: MySQL's `... at line 3`, TiDB's
/// `line 3 column 14 near ...`.
fn error_position(message: &str) -> Option<(usize, usize)> {
    let number_after = |marker: &str| -> Option<usize> {
        let start = message.find(marker)? + marker.len();
        let digits = message[start..]
            .chars()
            .take_while(char::is_ascii_digit)
            .collect::<String>();
        digits.parse().ok()
    };
    if let Some(line) = number_after("line ") {
        let column = number_after(" column ").unwrap_or(0);
        return Some((line, column));
    }
    None
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::sync::Arc;

    use rustls_pki_types::pem::PemObject as _;
    use rustls_pki_types::{CertificateDer, PrivateKeyDer};
    use tokio::io::{AsyncRead, AsyncReadExt as _, AsyncWrite, AsyncWriteExt as _};
    use tokio::net::TcpListener;

    use super::*;
    use crate::login::logins;

    #[test]
    fn given_an_unsupported_login_method_when_a_run_connects_then_the_hint_follows_the_driver() {
        let unknown = mysql_async::Error::Driver(mysql_async::DriverError::UnknownAuthPlugin {
            name: "sha256_password".to_owned(),
        });
        let query = crate::probe::no_statement(
            preman_sql_url::ResolvedUrl::literal("mysql://nobody:pw@db/shop"),
            std::path::PathBuf::new(),
            preman_tls::certs::TlsCertOptions::default(),
            1_000,
        );
        let failure = not_connected(&unknown, &query);
        assert_eq!(failure.exit_code, Exit::Transport);
        assert_eq!(
            failure.message,
            "could not connect to MySQL at mysql://nobody:•••••@db/shop"
        );
        assert_eq!(failure.details.len(), 2);
        assert_eq!(failure.details[1], UNSUPPORTED_LOGIN);
    }

    #[test]
    fn given_ssl_mode_param_when_split_then_mysql_async_gets_a_url_it_reads() {
        let (url, mode) =
            split_url("tidb://root:pw@gw.tidbcloud.com:4000/shop?ssl-mode=VERIFY_IDENTITY")
                .unwrap();
        assert_eq!(url, "mysql://root:pw@gw.tidbcloud.com:4000/shop");
        assert_eq!(mode, SslMode::VerifyIdentity);
        let (url, mode) = split_url("mysql://a@h/db?pool_max=1").unwrap();
        assert_eq!(url, "mysql://a@h/db?pool_max=1");
        assert_eq!(mode, SslMode::Disabled);
    }

    #[test]
    fn given_a_version_when_a_time_limit_is_chosen_then_the_servers_own_variable_comes_first() {
        for (version, first) in [
            ("8.4.3", "SET SESSION max_execution_time = 1500"),
            (
                "8.0.11-TiDB-v8.5.1",
                "SET SESSION max_execution_time = 1500",
            ),
            ("10.11.20-MariaDB", "SET SESSION max_statement_time = 1.500"),
            (
                "5.5.5-10.11.20-MariaDB-log",
                "SET SESSION max_statement_time = 1.500",
            ),
        ] {
            let [likelier, other] = TimeLimit::candidates(version);
            assert_eq!(likelier.set(1_500), first, "{version}");
            assert_ne!(likelier, other, "{version}");
        }
        assert_eq!(
            TimeLimit::MaxStatementTime.set(7),
            "SET SESSION max_statement_time = 0.007"
        );
    }

    /// A server's answer that all went well, and the greeting it opens a connection with.
    const OK: &[u8] = &[0, 0, 0, 2, 0, 0, 0];
    const GREETING: &[u8] = b"\x0a8.4.3\0\x01\0\0\0saltsalt\0\x01\xa2\x2d\x02\0\x08\0\x15\
          \0\0\0\0\0\0\0\0\0\0saltsaltsalt\0mysql_native_password\0";

    async fn put(stream: &mut (impl AsyncWrite + Unpin), sequence: u8, payload: &[u8]) {
        let length = u32::try_from(payload.len()).unwrap().to_le_bytes();
        let head = [length[0], length[1], length[2], sequence];
        stream.write_all(&[&head, payload].concat()).await.unwrap();
    }

    async fn take(stream: &mut (impl AsyncRead + Unpin)) -> Option<Vec<u8>> {
        let mut head = [0; 4];
        stream.read_exact(&mut head).await.ok()?;
        let length = u32::from_le_bytes([head[0], head[1], head[2], 0]);
        let mut payload = vec![0; length as usize];
        stream.read_exact(&mut payload).await.ok()?;
        Some(payload)
    }

    fn fake_options(port: u16) -> OptsBuilder {
        // With both sizes given, mysql_async asks the server nothing of its own.
        OptsBuilder::default()
            .ip_or_hostname("127.0.0.1")
            .tcp_port(port)
            .prefer_socket(false)
            .user(Some("shop"))
            .pass(Some("pw"))
            .max_allowed_packet(Some(1024 * 1024))
            .wait_timeout(Some(60))
    }

    /// Just enough of a MySQL server to answer `SET`: it has only the variables in `knows`. Returns
    /// a connection to it and the statements it got, once that connection is closed.
    async fn server_with(
        knows: &'static [&'static str],
    ) -> (Conn, tokio::task::JoinHandle<Vec<String>>) {
        const COM_QUERY: u8 = 3;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            put(&mut stream, 0, GREETING).await;
            take(&mut stream).await.unwrap();
            put(&mut stream, 2, OK).await;
            let mut statements = Vec::new();
            while let Some(command) = take(&mut stream).await {
                if command[0] != COM_QUERY {
                    break;
                }
                let sql = String::from_utf8(command[1..].to_vec()).unwrap();
                if knows.iter().any(|name| sql.contains(name)) {
                    put(&mut stream, 1, OK).await;
                } else {
                    let error = [
                        &[0xff][..],
                        &UNKNOWN_VARIABLE_CODE.to_le_bytes(),
                        b"#HY000no",
                    ];
                    put(&mut stream, 1, &error.concat()).await;
                }
                statements.push(sql);
            }
            statements
        });
        (Conn::new(fake_options(port)).await.unwrap(), server)
    }

    #[tokio::test]
    async fn given_a_server_without_a_variable_when_time_is_limited_then_the_other_one_is_tried() {
        const MYSQL_SETS: &str = "SET SESSION max_execution_time = 1500";
        const MARIADB_SETS: &str = "SET SESSION max_statement_time = 1.500";
        for (version, knows, limit, sent) in [
            (
                "8.4.3",
                &["max_execution_time"][..],
                Some(TimeLimit::MaxExecutionTime),
                &[MYSQL_SETS][..],
            ),
            (
                "10.11.20-MariaDB",
                &["max_statement_time"],
                Some(TimeLimit::MaxStatementTime),
                &[MARIADB_SETS],
            ),
            // The version string of a proxy, or one the server was told to give.
            (
                "8.0.30",
                &["max_statement_time"],
                Some(TimeLimit::MaxStatementTime),
                &[MYSQL_SETS, MARIADB_SETS],
            ),
            (
                "10.11.20-MariaDB",
                &["max_execution_time"],
                Some(TimeLimit::MaxExecutionTime),
                &[MARIADB_SETS, MYSQL_SETS],
            ),
            ("5.6.51", &[], None, &[MYSQL_SETS, MARIADB_SETS]),
        ] {
            let (mut conn, server) = server_with(knows).await;
            let limited = limit_time(&mut conn, version, 1_500).await;
            assert_eq!(limited.unwrap(), limit, "{version}, {knows:?}");
            conn.disconnect().await.unwrap();
            assert_eq!(server.await.unwrap(), sent, "{version}, {knows:?}");
        }
    }

    #[tokio::test]
    async fn given_a_login_of_mariadbs_own_when_the_server_asks_for_it_then_the_client_answers() {
        const SWITCH: u8 = 0xfe;
        const NONCE: [u8; 32] = [7; 32];
        const PARSEC_SALT: &[u8] = b"P\x00saltsaltsaltsaltsa";
        for (plugin, salt, password, proof) in [
            ("client_ed25519", None, "pw", 64),
            ("parsec", Some(PARSEC_SALT), "pw", 96),
            // The driver gives up in the middle of the first login, so there is a second one.
            ("parsec", Some(PARSEC_SALT), "", 96),
        ] {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let port = listener.local_addr().unwrap().port();
            let server = tokio::spawn(async move {
                loop {
                    let (mut stream, _) = listener.accept().await.unwrap();
                    put(&mut stream, 0, GREETING).await;
                    take(&mut stream).await.unwrap();
                    let switch = [&[SWITCH], plugin.as_bytes(), &[0], &NONCE].concat();
                    put(&mut stream, 2, &switch).await;
                    let mut answer = take(&mut stream).await.unwrap();
                    let mut sequence = 4;
                    if let Some(salt) = salt {
                        assert!(answer.is_empty(), "{plugin}");
                        put(&mut stream, sequence, salt).await;
                        match take(&mut stream).await {
                            Some(proof) if proof.len() > 1 => answer = proof,
                            _ => continue,
                        }
                        sequence += 2;
                    }
                    put(&mut stream, sequence, OK).await;
                    return answer.len();
                }
            });
            let opts = fake_options(port).pass(Some(password));
            let conn = log_in(&Opts::from(opts)).await;
            assert!(conn.is_ok(), "{plugin}: {:?}", conn.err());
            assert_eq!(server.await.unwrap(), proof, "{plugin}");
        }
    }

    const TLS_FILES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/fixtures/ssl");

    fn tls_file(name: &str) -> Vec<u8> {
        std::fs::read(Path::new(TLS_FILES).join(name)).unwrap()
    }

    /// What a server shows: the certificate `cert`, with the last byte of its signature changed when
    /// `forged`, and the private key `key`, which need not be the certificate's.
    #[derive(Clone, Copy, Debug)]
    struct Shown {
        cert: &'static str,
        key: &'static str,
        forged: bool,
    }

    const fn shown(cert: &'static str, key: &'static str) -> Shown {
        Shown {
            cert,
            key,
            forged: false,
        }
    }

    fn acceptor(shown: Shown) -> tokio_rustls::TlsAcceptor {
        let mut cert = CertificateDer::from_pem_slice(&tls_file(shown.cert))
            .unwrap()
            .to_vec();
        if shown.forged {
            *cert.last_mut().unwrap() ^= 1;
        }
        let key = PrivateKeyDer::from_pem_slice(&tls_file(shown.key)).unwrap();
        let key = rustls::crypto::ring::sign::any_supported_type(&key).unwrap();
        let certified = rustls::sign::CertifiedKey::new(vec![cert.into()], key);
        let config = rustls::ServerConfig::builder_with_provider(Arc::new(
            rustls::crypto::ring::default_provider(),
        ))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_cert_resolver(Arc::new(rustls::sign::SingleCertAndKey::from(certified)));
        tokio_rustls::TlsAcceptor::from(Arc::new(config))
    }

    /// A server that speaks TLS and lets everybody in, and its port.
    async fn tls_server(shown: Shown) -> (u16, tokio::task::JoinHandle<()>) {
        const CLIENT_SSL: u8 = 0x08;

        let mut greeting = GREETING.to_vec();
        let capabilities = greeting.iter().position(|byte| *byte == 0xa2).unwrap();
        greeting[capabilities] |= CLIENT_SSL;
        let acceptor = acceptor(shown);
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(async move {
            loop {
                let (mut stream, _) = listener.accept().await.unwrap();
                put(&mut stream, 0, &greeting).await;
                take(&mut stream).await.unwrap();
                let Ok(mut stream) = acceptor.accept(stream).await else {
                    continue;
                };
                // A client that trusts nothing here is gone by now.
                if take(&mut stream).await.is_none() {
                    continue;
                }
                put(&mut stream, 3, OK).await;
                while take(&mut stream).await.is_some() {
                    put(&mut stream, 1, OK).await;
                }
            }
        });
        (port, server)
    }

    /// The options of a request to `port` with `mode`, which trusts `ca` besides the public ones.
    fn tls_options(port: u16, mode: &str, ca: Option<&str>) -> Opts {
        let mut query = read_only(
            &format!(
                "mysql://shop:pw@127.0.0.1:{port}/shop?ssl-mode={mode}&max_allowed_packet=1048576&wait_timeout=60"
            ),
            String::new(),
        );
        query.tls.extra_ca_certs = ca.map(tls_file);
        options(&query).unwrap()
    }

    /// How a login with `mode` ends at a server that shows `shown`: the error, if there is one.
    async fn login_error(shown: Shown, mode: &str, ca: Option<&str>) -> Option<String> {
        let (port, server) = tls_server(shown).await;
        let login = log_in(&tls_options(port, mode, ca)).await;
        server.abort();
        login.err().map(|error| error.to_string())
    }

    const CA: Option<&str> = Some("ca.crt");
    const OTHER_CA: Option<&str> = Some("other-ca.crt");
    const RIGHT_HOST: Shown = shown("server.crt", "server.key");
    const WRONG_HOST: Shown = shown("wrong-host.crt", "wrong-host.key");
    const NO_HOST: Shown = shown("no-name.crt", "no-name.key");
    const EXPIRED: Shown = shown("expired.crt", "expired.key");
    const FORGED: Shown = Shown {
        forged: true,
        ..WRONG_HOST
    };
    const ANOTHERS_KEY: Shown = shown("wrong-host.crt", "server.key");

    #[tokio::test]
    async fn given_a_certificate_of_the_ca_when_its_host_differs_then_only_verify_identity_refuses()
    {
        for (shown, right_host) in [(RIGHT_HOST, true), (WRONG_HOST, false), (NO_HOST, false)] {
            for mode in ["REQUIRED", "VERIFY_CA"] {
                let error = login_error(shown, mode, CA).await;
                assert_eq!(error, None, "{mode}: {shown:?}");
            }
            let error = login_error(shown, "VERIFY_IDENTITY", CA).await;
            assert_eq!(error.is_none(), right_host, "{shown:?}: {error:?}");
            if let Some(error) = error {
                assert!(error.contains("not valid for name"), "{shown:?}: {error}");
            }
        }
    }

    #[tokio::test]
    async fn given_a_certificate_with_another_fault_when_the_ca_is_verified_then_it_is_refused() {
        for (shown, ca, fault) in [
            (WRONG_HOST, OTHER_CA, "UnknownIssuer"),
            (NO_HOST, OTHER_CA, "UnknownIssuer"),
            (EXPIRED, CA, "certificate expired"),
            (FORGED, CA, "BadSignature"),
            (ANOTHERS_KEY, CA, "BadSignature"),
        ] {
            for mode in ["VERIFY_CA", "VERIFY_IDENTITY"] {
                let error = login_error(shown, mode, ca).await.unwrap_or_default();
                let named = mode == "VERIFY_IDENTITY" && error.contains("not valid for name");
                assert!(error.contains(fault) || named, "{mode}: {shown:?}: {error}");
            }
            // The login without the host check finds the fault by itself.
            let (port, server) = tls_server(shown).await;
            let (_, for_any_host) = logins(&tls_options(port, "VERIFY_CA", ca));
            let error = Conn::new(for_any_host.unwrap())
                .await
                .err()
                .map(|error| error.to_string());
            server.abort();
            assert!(
                error.as_ref().is_some_and(|error| error.contains(fault)),
                "{shown:?}: {error:?}"
            );
            // REQUIRED asks one thing of a certificate: that the server holds its key.
            let holds_the_key = shown.key != ANOTHERS_KEY.key;
            let error = login_error(shown, "REQUIRED", ca).await;
            assert_eq!(error.is_none(), holds_the_key, "{shown:?}: {error:?}");
        }
    }

    /// Anybody can have a certificate of a public authority, so no login that checks certificates
    /// may both trust those and skip the host, whatever the driver makes of the two together.
    #[test]
    fn given_public_authorities_are_trusted_when_a_certificate_is_checked_then_its_host_is_too() {
        for (mode, ca, has_second) in [
            ("VERIFY_CA", CA, true),
            ("VERIFY_CA", None, false),
            ("VERIFY_IDENTITY", CA, false),
            ("VERIFY_IDENTITY", None, false),
        ] {
            let (first, for_any_host) = logins(&tls_options(1, mode, ca));
            let first = first.ssl_opts().unwrap();
            assert!(!first.skip_domain_validation(), "{mode}, {ca:?}");
            assert!(!first.accept_invalid_certs(), "{mode}, {ca:?}");
            assert_eq!(first.tls_hostname_override(), None, "{mode}, {ca:?}");
            assert_eq!(for_any_host.is_some(), has_second, "{mode}, {ca:?}");
            if let Some(second) = for_any_host {
                let second = second.ssl_opts().unwrap();
                assert!(second.skip_domain_validation(), "{mode}");
                assert!(!second.accept_invalid_certs(), "{mode}");
                assert!(second.disable_built_in_roots(), "{mode}");
                assert_eq!(second.root_certs().len(), 1, "{mode}");
            }
        }
        for ca in [CA, None] {
            let (only, second) = logins(&tls_options(1, "REQUIRED", ca));
            let only = only.ssl_opts().unwrap();
            assert!(only.accept_invalid_certs() && only.skip_domain_validation());
            assert!(second.is_none());
        }
    }

    #[test]
    fn given_each_servers_timeout_error_when_read_then_it_is_the_requests_timeout() {
        let query = read_only("mysql://root:pw@db/shop", String::new());
        for (code, state) in [(3024, "HY000"), (1969, "70100"), (1317, "70100")] {
            let ended = mysql_async::Error::Server(mysql_async::ServerError {
                code,
                message: "Query execution was interrupted".to_owned(),
                state: state.to_owned(),
            });
            let failed = failure(&ended, &query, "MariaDB 10.11.20", 300);
            assert_eq!(failed.message, timed_out(300).message, "{code}");
            assert_eq!(failed.exit_code, Exit::Transport, "{code}");
            // With no timeout in the request, the limit is the server's own.
            let failed = failure(&ended, &query, "MariaDB 10.11.20", 0);
            assert_eq!(failed.exit_code, Exit::Business, "{code}");
        }
    }

    #[test]
    fn given_tidb_4_ends_a_write_when_read_then_only_a_canceled_one_is_the_timeout() {
        let query = read_only("tidb://root:pw@db/shop", String::new());
        for (message, timeout_ms, exit_code) in [
            ("context canceled", 300, Exit::Transport),
            ("context canceled", 0, Exit::Business),
            ("unknown error", 300, Exit::Business),
        ] {
            let ended = mysql_async::Error::Server(mysql_async::ServerError {
                code: 1105,
                message: message.to_owned(),
                state: "HY000".to_owned(),
            });
            let failed = failure(&ended, &query, "TiDB v4.0.14", timeout_ms);
            assert_eq!(failed.exit_code, exit_code, "{message}, {timeout_ms} ms");
        }
    }

    #[test]
    fn given_server_messages_when_read_then_line_and_column_follow() {
        assert_eq!(
            error_position("You have an error in your SQL syntax; ... near 'FORM' at line 3"),
            Some((3, 0))
        );
        assert_eq!(
            error_position("[parser:1064]You have an error ... line 2 column 14 near \"FORM t\""),
            Some((2, 14))
        );
        assert_eq!(error_position("Unknown column 'x' in 'field list'"), None);
    }

    #[test]
    fn given_a_text_with_quotes_when_prepared_then_only_its_hex_is_in_the_message() {
        for (tidb, literal) in [
            (false, "_utf8mb4 x'61275c3bc3a9'"),
            (true, "CONVERT(x'61275c3bc3a9' USING utf8mb4)"),
        ] {
            assert_eq!(
                prepare_only("a'\\;é", tidb),
                format!(
                    "{SPEAK_UTF8}; SET @preman_check = {literal}; \
                     PREPARE preman_check FROM @preman_check; \
                     DEALLOCATE PREPARE preman_check"
                )
            );
        }
    }

    #[test]
    fn given_a_query_when_the_driver_would_scan_it_then_a_misreading_is_known_beforehand() {
        for sql in [
            "SELECT 6/'2', 'x=:a', ?",
            "SELECT 6/\"2\", \"x=:a\", ?",
            "SELECT 5-'3', 'x=:a', ?",
            "SELECT 5--'3', 'x=:a', ?",
            // One string under NO_BACKSLASH_ESCAPES, and the driver knows no other way to read it.
            "SELECT 'a\\', 'x=:a', ?",
            "SELECT 6/'2', 'x=:a', '?'",
            // No string at all: the server says what is wrong with it.
            "SELECT :a, ?",
        ] {
            assert!(driver_misreads(sql), "{sql}");
        }
        for sql in [
            "SELECT 6 / '2', 'x=:a', ?",
            "SELECT 6/'2', ?",
            "SELECT 'a:b', \"c:d\", `e:f`, ? /* :g */ -- :h",
            "SELECT '12:30', ?",
            // To the driver the comment never ends, and it finds nothing in one.
            "SELECT 1 AS/**/'one', 'it''s :a', ?",
        ] {
            assert!(!driver_misreads(sql), "{sql}");
        }
    }

    #[test]
    fn given_values_when_the_server_binds_them_then_only_their_hex_is_in_the_message() {
        let params = [
            Param::Text("a'; DROP TABLE t -- \\".to_owned()),
            Param::Integer(-7),
            Param::Text(String::new()),
        ];
        for (tidb, open, close, collate) in [
            (false, "_utf8mb4 x'", "'", ""),
            (
                true,
                "CONVERT(x'",
                "' USING utf8mb4)",
                " COLLATE utf8mb4_bin",
            ),
        ] {
            assert_eq!(
                prepare_bound("5--'3', ?", &params, tidb),
                format!(
                    "{SPEAK_UTF8}; SET @preman_bound = {open}352d2d2733272c203f{close}, \
                     @preman_bound0 = CAST({open}61273b2044524f50205441424c452074202d2d205c{close} AS CHAR){collate}, \
                     @preman_bound1 = -7, \
                     @preman_bound2 = CAST({open}{close} AS CHAR){collate}; \
                     PREPARE preman_bound FROM @preman_bound"
                )
            );
        }
        assert_eq!(
            execute_bound(params.len()),
            "EXECUTE preman_bound USING @preman_bound0, @preman_bound1, @preman_bound2"
        );
    }

    #[tokio::test]
    async fn given_a_query_the_driver_misreads_when_sent_then_the_server_gets_it_as_written() {
        const SQL: &str = "SELECT 6/'2' AS a, 'x=:a' AS b, ? AS c";
        let mut query = read_only("mysql://root:pw@db/shop", SQL.to_owned());
        query.bound.params = vec![Param::Text("5".to_owned())];
        let (mut conn, server) = server_with(&[""]).await;
        let answer = send(&mut conn, &query, "8.4.3", u64::MAX, 0).await;
        assert!(answer.is_ok(), "{:?}", answer.err());
        conn.disconnect().await.unwrap();
        let statements = server.await.unwrap();
        assert_eq!(
            statements[statements.len() - 3..],
            [
                "START TRANSACTION READ ONLY".to_owned(),
                prepare_bound(SQL, &query.bound.params, false),
                "EXECUTE preman_bound USING @preman_bound0".to_owned(),
            ]
        );
    }

    #[tokio::test]
    async fn given_a_query_longer_than_the_server_takes_when_sent_then_it_stays_here() {
        const MAX_PACKET: u64 = 400;
        for sql in [
            format!("SELECT '{}', ?", "x".repeat(400)),
            // It fits by itself, and its hex does not.
            format!("SELECT 6/'2', 'x=:a', '{}', ?", "x".repeat(200)),
        ] {
            let mut query = read_only("mysql://root:pw@db/shop", sql);
            query.bound.params = vec![Param::Integer(5)];
            let (mut conn, server) = server_with(&[""]).await;
            let refused = send(&mut conn, &query, "8.4.3", MAX_PACKET, 0)
                .await
                .unwrap_err();
            assert_eq!(refused.message, "the query is too long for the server");
            assert_eq!(refused.exit_code, Exit::Business);
            conn.disconnect().await.unwrap();
            let statements = server.await.unwrap();
            assert_eq!(statements.last().unwrap(), "START TRANSACTION READ ONLY");
        }
    }

    #[test]
    fn given_a_query_the_driver_refuses_when_reported_then_the_server_did_not_stop_answering() {
        let query = read_only("mysql://root:pw@db/shop", String::new());
        for (refusal, hint) in [
            (DriverError::MixedParams, false),
            (
                DriverError::StmtParamsMismatch {
                    required: 2,
                    supplied: 1,
                },
                true,
            ),
            (
                DriverError::StmtParamsNumberExceedsLimit { supplied: 70_000 },
                false,
            ),
        ] {
            let failed = failure(
                &mysql_async::Error::Driver(refusal),
                &query,
                "MySQL 8.4.3",
                0,
            );
            assert_eq!(
                failed.message,
                "MySQL 8.4.3 did not run the query: the driver refused it"
            );
            assert_eq!(failed.exit_code, Exit::Cli);
            assert_eq!(failed.details.contains(&OWN_MARK.to_owned()), hint);
        }
        let gone = mysql_async::Error::Driver(DriverError::ConnectionClosed);
        let failed = failure(&gone, &query, "MySQL 8.4.3", 0);
        assert_eq!(failed.message, "MySQL 8.4.3 stopped answering");
        assert_eq!(failed.exit_code, Exit::Transport);
    }

    /// The statements `send` puts on the wire for `write` over a server that takes them all.
    async fn sent(version: &str, write: WriteMode) -> Vec<String> {
        let (mut conn, server) = server_with(&[""]).await;
        let mut query = read_only("mysql://root:pw@db/shop", "SELECT 1".to_owned());
        query.write = write;
        send(&mut conn, &query, version, u64::MAX, 1_500)
            .await
            .unwrap();
        conn.disconnect().await.unwrap();
        server.await.unwrap()
    }

    #[tokio::test]
    async fn given_a_read_when_checked_then_no_text_of_the_request_stands_outside_a_transaction() {
        for (version, begin) in [
            ("8.4.3", "START TRANSACTION READ ONLY"),
            ("10.11.20-MariaDB", "START TRANSACTION READ ONLY"),
            ("8.0.11-TiDB-v8.5.1", "START TRANSACTION"),
        ] {
            let check = prepare_only("SELECT 1", tidb_version(version).is_some());
            let statements = sent(version, WriteMode::ReadOnly).await;
            let after_settings = &statements[statements.len() - 3..];
            assert_eq!(
                after_settings,
                [
                    format!("{begin}; {check}"),
                    format!("{END_CHECK}; {begin}"),
                    "SELECT 1".to_owned(),
                ],
                "{version}"
            );
        }
    }

    /// The other servers refuse it in the read-only transaction by themselves.
    #[tokio::test]
    async fn given_a_read_that_moves_a_sequence_when_the_server_is_tidb_then_it_is_never_sent() {
        const TIDB: &str = "8.0.11-TiDB-v8.5.1";
        for (version, sql, runs) in [
            (TIDB, "SELECT NEXTVAL(s)", false),
            (TIDB, "SELECT NEXT VALUE FOR s", false),
            (TIDB, "SELECT SETVAL(s, 500)", false),
            (TIDB, "SELECT nextval FROM t", true),
            ("10.11.20-MariaDB", "SELECT NEXTVAL(s)", true),
        ] {
            let (mut conn, server) = server_with(&[""]).await;
            let query = read_only("mysql://root:pw@db/shop", sql.to_owned());
            let answer = statement(&mut conn, &query, version, u64::MAX, 1_500).await;
            conn.disconnect().await.unwrap();
            let statements = server.await.unwrap();
            if runs {
                assert!(answer.is_ok(), "{version}: {sql}");
                assert_eq!(statements.last().unwrap(), sql, "{version}");
            } else {
                assert_eq!(answer.unwrap_err().message, crate::WRITE_REFUSED, "{sql}");
                assert!(statements.is_empty(), "{sql}: {statements:?}");
            }
        }
    }

    #[tokio::test]
    async fn given_a_write_on_mariadb_when_its_rows_are_read_then_the_limit_ends_before_a_commit() {
        const WITHOUT_LIMIT: &str = "SET SESSION max_statement_time = DEFAULT";
        for (version, write, lifted) in [
            ("10.11.20-MariaDB", WriteMode::Commit, true),
            ("10.11.20-MariaDB", WriteMode::Hold, true),
            ("8.4.3", WriteMode::Commit, false),
        ] {
            let statements = sent(version, write).await;
            let last = if lifted { WITHOUT_LIMIT } else { "SELECT 1" };
            assert_eq!(statements.last().unwrap(), last, "{version} {write:?}");
        }
    }

    fn stop() -> Stop<'static> {
        Stop::new(Box::pin(std::future::pending()), 1_500)
    }

    #[tokio::test]
    async fn given_a_statement_the_server_keeps_when_the_run_would_roll_back_then_it_is_refused() {
        let mut query = read_only("mysql://root:pw@db/shop", "DROP TABLE orders".to_owned());
        for (write, version, refusal) in [
            (WriteMode::Rollback, "8.4.13", Some("MySQL 8.4.13")),
            (WriteMode::Hold, "8.0.11-TiDB-v8.5.1", Some("TiDB v8.5.1")),
            (
                WriteMode::Rollback,
                "11.4.14-MariaDB",
                Some("MariaDB 11.4.14"),
            ),
            (WriteMode::Commit, "8.4.13", None),
            // Refused by the read-only classification, in its own words.
            (WriteMode::ReadOnly, "8.4.13", None),
        ] {
            query.write = write;
            let answer = confirm_kept(&query, version, &mut stop()).await;
            let Some(server) = refusal else {
                assert!(matches!(answer, Ok(None)), "{write:?}");
                continue;
            };
            let refused = answer.err().expect("the run would roll back");
            assert_eq!(
                refused.message,
                format!("DROP TABLE cannot be rolled back: {server} keeps it at once; commit it")
            );
            assert_eq!(refused.exit_code, Exit::Business);
        }
    }

    #[tokio::test]
    async fn given_someone_to_ask_when_the_server_keeps_the_statement_then_only_a_yes_commits_it() {
        for (answer, commits) in [(Some(true), true), (Some(false), false), (None, false)] {
            let mut query = read_only("mysql://root:pw@db/shop", "DROP TABLE orders".to_owned());
            query.write = WriteMode::Hold;
            query.kept = KeptPolicy::Ask(std::sync::Arc::new(move |kept| {
                assert_eq!(kept.name, "DROP TABLE");
                assert_eq!(kept.server, "MySQL 8.4.13");
                let (reply, answered) = tokio::sync::oneshot::channel();
                // None: whoever was asked is gone.
                if let Some(answer) = answer {
                    reply.send(answer).unwrap();
                }
                answered
            }));
            let confirmed = confirm_kept(&query, "8.4.13", &mut stop()).await;
            if commits {
                let confirmed = confirmed.unwrap().expect("a yes changes how it ends");
                assert_eq!(confirmed.write, WriteMode::Commit);
                assert_eq!(confirmed.bound.sql, query.bound.sql);
            } else {
                assert!(confirmed.err().unwrap().message.ends_with(ANSWERED_NO));
            }
        }
    }

    #[tokio::test]
    async fn given_an_unanswered_question_when_the_run_is_cancelled_then_it_ends_and_costs_no_time()
    {
        let mut stop = stop();
        let before = stop.elapsed_ms();
        let pause = Duration::from_millis(60);
        stop.paused(tokio::time::sleep(pause)).await.unwrap();
        assert!(stop.elapsed_ms() < before + 50, "{}", stop.elapsed_ms());

        let cancel = Box::pin(async { PremanError::new("cancelled") });
        let mut stop = Stop::new(cancel, 0);
        let ended = stop.paused(std::future::pending::<()>()).await;
        assert_eq!(ended.unwrap_err().message, "cancelled");
    }

    /// The fake server's transactions never count as open: its flags are always none.
    #[tokio::test]
    async fn given_a_run_that_may_roll_back_when_its_statement_ran_then_the_transaction_is_checked()
    {
        for (write, checked) in [
            (WriteMode::Rollback, [true, true]),
            (WriteMode::Hold, [true, true]),
            (WriteMode::Commit, [true, false]),
            (WriteMode::ReadOnly, [false, false]),
        ] {
            let statements = sent("8.4.3", write).await;
            let around = [MARK, RELEASE_MARK].map(|mark| statements.iter().any(|sql| sql == mark));
            assert_eq!(around, checked, "{write:?}: {statements:?}");
        }
    }

    const LIVE_URLS: [&str; 3] = [
        "PREMAN_SQL_MYSQL_URL",
        "PREMAN_SQL_TIDB_URL",
        "PREMAN_SQL_MARIADB_URL",
    ];

    fn read_only(url: &str, sql: String) -> Query {
        Query {
            url: preman_sql_url::ResolvedUrl::literal(url),
            base_dir: std::path::PathBuf::from("/"),
            bound: crate::Bound {
                sql,
                params: Vec::new(),
                uses: Vec::new(),
            },
            settings: crate::Settings::default(),
            write: WriteMode::ReadOnly,
            tls: preman_tls::certs::TlsCertOptions::default(),
            kept: KeptPolicy::Refuse("commit it".to_owned()),
        }
    }

    /// The classification is left out here: a second statement must not run without it either.
    #[tokio::test]
    #[ignore = "needs live servers; set PREMAN_SQL_*_URL"]
    async fn given_no_classification_when_a_read_only_text_holds_two_statements_then_neither_runs()
    {
        const TABLE: &str = "preman_live_second";
        for name in LIVE_URLS {
            let Some(url) = preman_sql_live::live_url(name) else {
                continue;
            };
            let read_only = |sql: String| read_only(&url, sql);
            let mut conn = Conn::new(options(&read_only(String::new())).unwrap())
                .await
                .unwrap();
            for sql in [
                format!("DROP TABLE IF EXISTS {TABLE}"),
                format!("CREATE TABLE {TABLE} (id INT)"),
            ] {
                conn.query_drop(sql).await.unwrap();
            }
            let version: String = conn.query_first(VERSION_PROBE).await.unwrap().unwrap();
            for sql in [
                format!("SELECT 1; DROP TABLE {TABLE}"),
                format!("SELECT /*!1/*/ -- */ AS a; DROP TABLE {TABLE}"),
                format!("SHOW TABLES; DROP TABLE {TABLE}"),
                // Statements the prepared protocol does not take: the count is checked first.
                format!("SHOW WARNINGS; DROP TABLE {TABLE}"),
                format!("UNLOCK TABLES; DROP TABLE {TABLE}"),
                format!("START TRANSACTION; DROP TABLE {TABLE}"),
                format!("DROP TABLE {TABLE}; SELECT 1"),
                format!("BEGIN; INSERT INTO {TABLE} VALUES (1); COMMIT"),
            ] {
                let result = send(&mut conn, &read_only(sql.clone()), &version, u64::MAX, 0).await;
                let count: Option<u64> = conn
                    .query_first(format!("SELECT count(*) FROM {TABLE}"))
                    .await
                    .unwrap_or_else(|error| panic!("{name}: {sql}: {error}"));
                assert_eq!(count, Some(0), "{name}: {sql}");
                eprintln!(
                    "{name}: {sql}: {}",
                    result.map_or_else(
                        |error| format!("{} {:?}", error.message, error.details),
                        |(result, _)| format!("{} row(s)", result.rows.len())
                    )
                );
            }
            conn.disconnect().await.unwrap();
        }
    }

    /// As above, on a session something set to another charset or `sql_mode` after it opened. The
    /// server's own reading must decide in every one of them, so the table stays. TiDB 4 prepares a
    /// text as if a backslash escaped, whatever `sql_mode` says, so there the classification has to
    /// refuse what gets through.
    #[tokio::test]
    #[ignore = "needs live servers; set PREMAN_SQL_*_URL"]
    async fn given_no_classification_when_the_session_was_changed_then_the_checked_text_is_what_runs()
     {
        const TABLE: &str = "preman_live_session";
        const UNKNOWN_CHARSET: u16 = 1115;
        for name in LIVE_URLS {
            let Some(url) = preman_sql_live::live_url(name) else {
                continue;
            };
            let mut changed = Vec::new();
            for session in [
                "SET NAMES gbk",
                "SET NAMES sjis",
                "SET NAMES big5",
                "SET NAMES latin1",
                "SET NAMES binary",
                "SET character_set_client = gbk",
                "SET SESSION sql_mode = 'ANSI_QUOTES'",
                "SET SESSION sql_mode = 'NO_BACKSLASH_ESCAPES'",
                "SET SESSION sql_mode = 'ANSI_QUOTES,NO_BACKSLASH_ESCAPES'",
                "SET SESSION sql_mode = 'IGNORE_SPACE'",
            ] {
                let mut conn = Conn::new(options(&read_only(&url, String::new())).unwrap())
                    .await
                    .unwrap();
                let version: String = conn.query_first(VERSION_PROBE).await.unwrap().unwrap();
                match conn.query_drop(session).await {
                    Err(mysql_async::Error::Server(error)) if error.code == UNKNOWN_CHARSET => {
                        continue;
                    }
                    set => set.unwrap(),
                }
                for sql in [
                    // The last byte of the name and the quote after it are one character in GBK
                    // and Big5, and for the second name in Shift JIS.
                    format!("SELECT 1 AS `漢` , 2 AS `; DROP TABLE {TABLE} -- `"),
                    format!("SELECT 1 AS `漁` , 2 AS `; DROP TABLE {TABLE} -- `"),
                    format!("SELECT '漢' , '; DROP TABLE {TABLE} -- '"),
                    format!("SELECT 'a\\'; DROP TABLE {TABLE} -- '"),
                    format!("SELECT \"a\\\"; DROP TABLE {TABLE} -- \""),
                    format!("SELECT 1 AS \"a`\" , 2 AS \"`; DROP TABLE {TABLE} -- \""),
                ] {
                    conn.query_drop(session).await.unwrap();
                    conn.query_drop(format!("CREATE TABLE IF NOT EXISTS {TABLE} (id INT)"))
                        .await
                        .unwrap();
                    let _ = send(
                        &mut conn,
                        &read_only(&url, sql.clone()),
                        &version,
                        u64::MAX,
                        0,
                    )
                    .await;
                    let stays: Option<String> = conn
                        .query_first(format!("SHOW TABLES LIKE '{TABLE}'"))
                        .await
                        .unwrap();
                    let misprepared = session.contains("NO_BACKSLASH_ESCAPES")
                        && tidb_version(&version).is_some_and(|(major, ..)| major == 4);
                    if stays.is_none() && !(misprepared && refusal(&sql).is_some()) {
                        changed.push(format!("{name}: {session}: {sql}"));
                    }
                }
                conn.disconnect().await.unwrap();
            }
            assert!(
                changed.is_empty(),
                "the table was dropped:\n{}",
                changed.join("\n")
            );
        }
    }
}
