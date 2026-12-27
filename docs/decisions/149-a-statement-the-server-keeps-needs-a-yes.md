# 149: A Statement The Server Keeps Needs A Yes

Status: Accepted. Amends [131](131-sql-requests-are-premans-own-kind.md).

## Decision

MySQL, MariaDB and TiDB commit some statements by themselves: `CREATE`, `ALTER`, `DROP`, `RENAME`,
`TRUNCATE`, `GRANT` and others. preman ran them in a transaction, rolled that back and said that
nothing had changed. Now:

- **Before the statement.** After connecting, preman reads the version the server reports and the text
  it is about to send. When this server keeps such a statement at once, a run that would roll back is
  refused, and the error names the statement and the server. `--commit` runs it.
- **What acts outside the transaction counts as kept**: `SELECT ... INTO OUTFILE`, `PURGE BINARY LOGS`,
  `KILL`, `SET GLOBAL`.
- **A comment that hides the statement is refused**, when it can be read in more than one way and stands
  before the words that decide. The app refuses it too and does not ask: a question that cannot name the
  statement is not one a person can answer. `--commit` runs it.
- **In the app**, one request sent by a person asks first. A yes runs it as a commit. A no, Escape, a
  closed page or another workspace is a no. The engine asks through a port the window gives it; with
  no port it refuses, so a page that forgets to ask changes nothing.
- **A flow and a collection run in the app refuse**, because neither can commit. An agent's run is
  read-only, as before.
- **After the statement.** preman sets a savepoint when the transaction starts and releases it
  afterwards. If the server no longer knows it, the transaction ended during the statement, and the
  result is `not-rolled-back`, with a warning. So is a rollback that the server says left rows in a
  table without transactions. TiDB before 6.2 has no savepoints; there the server's in-transaction flag
  decides.
- **A statement that fails or times out** says in its error that a change may be kept, when the transaction
  was gone, or when preman could not see what became of it. `--commit` changes nothing about that. The error
  leaves it out where the server's own words settle it, as `Table 'orders' already exists`. A list keeps
  it: `DROP TABLE a, b` without a `b` drops `a` on MariaDB and TiDB. Only a short list of plain
  statements about one thing stays silent. One with a query, a comment or a second statement never does.

`kept.rs` in `preman-sql` holds the list of statements per server.

## Rationale

The list alone misses a procedure that drops a table, and the check alone comes too late to stop
anything. Together the list prevents the common case and the check keeps the report true.

The list was measured on MySQL 8.4, MariaDB 11.4 and TiDB 8.5, because their manuals leave gaps: TiDB
keeps `SET PASSWORD` and `ANALYZE TABLE` while its transaction stays open, and MariaDB commits on
`CREATE TEMPORARY SEQUENCE`. It names only what surely is kept. An unknown statement runs, and the
check judges it.

The savepoint was chosen over the in-transaction flag because the flag misses a procedure that commits
and starts a new transaction.

Asking inside the run was chosen over refusing and running again after a yes. A second run would run
the pre-request scripts twice, and the text could differ from the one the question was about.

## Consequences

- **A flow that created or emptied a table as its set-up on these servers stops working.** Make the
  table with `preman run <request> --commit` before the flow. The same holds for a collection run without `--commit`.
- `--commit` on a collection commits all its writes. There is no way to commit one of them.
- A write costs one more round trip for the savepoint, with `--commit` too, and one that rolls back a
  second one for its release.
- A run waits for its answer without a time limit, and the other runs of that workspace wait with it.
  Cancel ends it.
- A harmless statement behind such a comment is refused too, until the comment is reworded.
- The list has to follow the servers. When one starts to commit a statement the list lacks, the
  result is `not-rolled-back` instead of a refusal.
- Some effects are outside a transaction and nothing reports them: a function that sets a global
  variable, a sequence or an auto-increment counter that moved.
