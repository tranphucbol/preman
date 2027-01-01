# 131: SQL requests are preman's own kind, with variables placed by position and held writes

Status: Proposed

## Decision

preman runs SQL against MySQL, TiDB, Postgres and SQLite from a request file with
`$kind: sql-request`, the fourth kind beside `grpc-request`, `http-request` and `kafka-request`.
Everything SQL lives in one engine crate, `preman-sql`. Plan 038 has the phases.

- **The kind is preman's, the setting names are Postman's.** The file holds `connection`,
  `query`, `scripts` and `settings` (`rowLimit`, `queryTimeoutMs`, `mutationsEnabled`, `schema`),
  the last four named as in Postman 12's `data-request`.
- **Connections are named in `.postman/connections.yaml`.** A request names one; the url there
  resolves `{{vars}}` from the active environment, so secrets stay in a personal environment.
  The url's scheme is the dialect.
- **`{{vars}}` in the query resolve by position, never as raw text.** Where a name goes (after
  `FROM`, `JOIN`, `INTO`, `UPDATE`, `TABLE`, or inside identifier quotes) the value becomes a
  quoted identifier with its quote character doubled. Inside a string literal the whole
  literal becomes one bound parameter. Anywhere else the value is a bound parameter.
- **Reads are read-only, writes are held.** The server enforces read-only where it can; on MySQL and
  TiDB preman also refuses writes itself, because DDL commits a read-only transaction there and
  TiDB ignores `READ ONLY`. That check reads the text of executable comments as code, accepts
  only plain code in them (an allowed set, not a list of bad shapes), and refuses what servers may
  read in more than one way. The driver cannot turn off several statements in one message, so a
  read-only text without `{{vars}}` is prepared first, because a prepare takes one statement only.
  That costs a round trip, and TiDB runs a subquery that names no outer column while it prepares, so
  such a subquery runs twice. A server with no prepared statement left refuses the read; preman never
  sends the text unchecked. On Postgres preman refuses `COPY`, `DO`, `ANALYZE`, `REINDEX`, `CLUSTER`
  and `PREPARE TRANSACTION`, whose effect can outlive the rollback. With `mutationsEnabled` the
  statement runs in a transaction the user commits or rolls back; the desktop rolls back after 60 s,
  the CLI unless `--commit`.
- **A rejected statement exits 3.** Unreachable, TLS and timeout exit 2.
- **Three drivers:** `tokio-postgres`, `mysql_async`, `rusqlite`.

## Rationale

Postman 12 has a `data-request`, and preman's practice is to read Postman's file as Postman
writes it (record 124). Four things kept it from fitting here:

- Postman pastes `{{vars}}` into the SQL as text. An environment value with a quote then breaks
  the statement or injects into it, and the same request behaves differently per environment.
- Its connection string sits in the request file, so a committed request carries a host and,
  usually, a password. A named connection keeps both out of `postman/`.
- It has no scripts, and preman's flows and tests assert on rows.
- Its source list has no SQLite, which preman's committed tests need to run without Docker.

A preman-only `preman` key on a `data-request` (the Kafka way) was weighed. It would have meant
a file Postman opens but runs differently: text against bound variables, a url it cannot see.
A file that looks compatible and is not is worse than one Postman plainly does not know.

`sqlx` was weighed as the one driver. It builds its own rustls config, sends session settings on
connect that TableCraft has not tested on TiDB 4, and binds a Rust string as `TEXT`, which
Postgres refuses against an integer column. `tokio-postgres` takes preman-tls's config and
reports parameter types, so a variable's text binds to the column's type.

Server-side read-only was chosen over parsing for writes, because a parser misses what a server
does not. TiDB is the exception: it ignores `SET TRANSACTION READ ONLY` before 5.0 and refuses
it after, so preman classifies statements there, as TableCraft does.

## Consequences

- Postman lists these files as an unsupported kind. A converter to `data-request` would rename
  the settings and resolve the connection; it is not built.
- `SELECT * FROM {{table}}` works and cannot inject, but a name is always quoted, so Postgres
  matches it case-sensitively. A bare token in a select list is a value; a column name is
  written inside identifier quotes. Plain bind-everything was weighed and dropped because a
  table name could not be a variable.
- A write in a collection run is rolled back unless the run commits.
- Every build compiles SQLite from C (`rusqlite`'s `bundled`).
- MySQL, MariaDB, TiDB and Postgres are tested by hand: `#[ignore]` live tests read
  `PREMAN_SQL_*_URL` from the environment or `.env.local`. Committed tests use SQLite.
- The live TiDB is the shared remote one TableCraft tests on, not a container. It is TiDB 4, which
  differs from later versions in what it parses and how it reports a timeout. On a server that is not
  on this machine each test works in a scratch database it drops afterwards, and the tests that set a
  global, create a user or write a file skip it. Those run only against a server on this machine.
- TiDB 4 prepares a text as if a backslash escaped, even under `NO_BACKSLASH_ESCAPES`. The check of
  a read-only text can miss a second statement there, and the classification is what refuses it.
- `mysql_async` looks for `:name` parameters in every query it binds values to, and misreads a quote
  right after a `/` or a `-`. preman asks the driver's own scanner first and binds the queries it
  misreads with SQL's `PREPARE` and `EXECUTE ... USING` session variables. Changing the text was
  dropped: a space can turn `5--'3'` into a comment and renames a column that has no alias. It costs
  a direct dependency on `mysql_common`, a second round trip like the driver's own, and rows sent as
  text, as they are without `{{vars}}`. Upstream has the fix unreleased; with it, `driver_misreads`
  and what it leads to can go.
- `VERIFY_CA` is two logins. The first checks the host too, because it also trusts the public
  authorities, and anybody can get a certificate from those. When the host is the one fault and the
  user named a certificate authority, a second login skips the host and trusts that authority alone;
  the driver still checks the chain, the dates and the signatures. It costs those servers a second
  connection. `mysql_async` 0.37 skips the host only for a host name preman gives it; a release that
  needs no such name lets that go, and the two logins stay. Checking the certificate in preman was
  dropped, because the driver takes no verifier of ours.
- Agents run SQL read-only. Writes behind an approval prompt are follow-up work.
