# Querying a database

A SQL request runs one statement against MySQL, MariaDB, TiDB, Postgres or SQLite, from the desktop
app or with `preman run`, and its scripts and tests read the rows the way an HTTP request's read its
body.
[Decision 131](../decisions/131-sql-requests-are-premans-own-kind.md) explains why it is built this
way.

<img src="../media/sql.gif" alt="Running a SQL request against SQLite and reading the rows it returned" width="900">

Postman has its own data requests, but it keeps their connection string inside each request and
fills `{{variables}}` into the SQL as text. preman's SQL request is its own kind, so Postman does
not open these files.

## Connections

A request names a connection; the connection lives once per workspace, in
`.postman/connections.yaml`:

```yaml
orders_db:
  url: "{{ordersDbUrl}}"
  label: Orders on QC
ledger:
  url: postgres://reader:{{ledgerPassword}}@ledger-qc.db.internal:5432/ledger?sslmode=verify-full
shop:
  url: sqlite:shop.db
```

The url's scheme picks the database:

| Scheme                           | Database                                        |
| -------------------------------- | ----------------------------------------------- |
| `mysql://`, `mariadb://`         | MySQL, and MariaDB 10.11 or later               |
| `tidb://`                        | TiDB (`mysql://` works too; the server is read) |
| `postgres://`, `postgresql://`   | Postgres                                        |
| `sqlite:path`, `sqlite::memory:` | a SQLite file, relative to the workspace root   |

The url takes `{{variables}}` from the environment, so a password stays in a personal environment
and the file can be committed. preman never creates a SQLite file: a missing one is an error.

TLS comes from the url: `ssl-mode=DISABLED|REQUIRED|VERIFY_CA|VERIFY_IDENTITY` on MySQL, MariaDB and
TiDB, `sslmode=disable|prefer|require|verify-ca|verify-full` on Postgres. A private certificate
authority or a client certificate comes from the same `--ssl-*` options and `.postman/preman.yaml`
as every other request.

`VERIFY_CA` checks the certificate and not the host it names, which suits the certificates MySQL makes
for itself. It needs that authority in `--ssl-extra-ca-certs`: a certificate for another host is then
taken from that authority only. With the public ones alone preman still checks the host, because
anybody can get a certificate from those. `VERIFY_IDENTITY` always checks the host, `REQUIRED`
encrypts and checks nothing, and `verify-ca` on Postgres checks the host as `verify-full` does.

`preman connections` lists, tests and edits them: see [Saved connections](connections.md).

## A request

```yaml
$kind: sql-request
name: Orders By Merchant
connection: orders_db
query: |
  SELECT id, status, amount
  FROM {{table}}
  WHERE merchant_id = {{merchantId}}
  ORDER BY id
settings:
  rowLimit: 1000
  queryTimeoutMs: 30000
  mutationsEnabled: false
scripts:
  - type: test
    code: |
      pm.test("four orders", () => pm.expect(pm.response.json()).to.have.length(4));
```

`connection` may be a `{{variable}}` too, to point the same requests at another database per
environment.

| Setting            | Default | What it does                                                                |
| ------------------ | ------- | --------------------------------------------------------------------------- |
| `rowLimit`         | `1000`  | rows kept; a longer result is cut and says so. `0` keeps every row          |
| `queryTimeoutMs`   | `30000` | the server stops the statement after it. `0` waits for ever                 |
| `mutationsEnabled` | `false` | off, a statement that changes data is refused; on, it runs in a transaction |
| `schema`           | none    | Postgres only: the schema unqualified names resolve against                 |

One request runs one statement. A query with two is an error that names where each starts.

A statement that runs past `queryTimeoutMs` exits `2`, and a write that does is rolled back, except
for [what a rollback does not undo](#what-a-rollback-does-not-undo). The
server ends it where it can. MySQL and TiDB time only reads, so preman ends a write there itself, a
second later, and does the same on a server that has no statement timeout at all. The longest
timeout is 2147483647, about 24 days; a longer one counts as that. When MySQL, MariaDB or TiDB may have
kept a change all the same, the error says so. Look at the data before you run it again.

## Variables in a query

A `{{token}}` is never pasted into the SQL as text. Where it stands decides what it becomes:

| Where the token stands                                                 | What is sent                            |
| ---------------------------------------------------------------------- | --------------------------------------- |
| where a value goes: `WHERE id = {{id}}`                                | a bound parameter                       |
| where a name goes: after `FROM`, `JOIN`, `INTO`, `UPDATE`, or by a `.` | a quoted identifier: `` `orders` ``     |
| inside quotes you wrote: `` `{{column}}` ``                            | that identifier, escaped                |
| inside a string: `'%{{q}}%'`                                           | the whole string as one bound parameter |
| after `LIMIT` or `OFFSET`                                              | a bound whole number                    |
| in a comment                                                           | left alone                              |

So `WHERE note = {{note}}` is safe whatever the note holds, and `FROM {{table}}` names the table.
A name token that is empty is an error, and a dotted value such as `shop.orders` is quoted part by
part. `preman lint` warns when a token in the select list will be sent as a value, which shows the
same value on every row instead of naming a column.

A colon needs no care: in `'12:30'` or `'x=:a'` it is a part of the string, whatever stands before the
quote. On MySQL, MariaDB and TiDB a query with a `{{token}}` cannot hold a `?` of its own outside a
string: write a `{{token}}` there too.

## Writes

With `mutationsEnabled` off, preman asks the server for a read-only transaction (and on MySQL,
MariaDB and TiDB also refuses a statement that changes data before sending it), so an `UPDATE` exits
`3` and no row changes. More is refused with it off:

- on MySQL, MariaDB and TiDB, a comment that servers may read in more than one way: one that opens
  another comment, and one the server runs (`/*! ... */`, `/*M! ... */`, `/*T! ... */`) unless it
  holds plain code only, with no quotes, backslashes, semicolons or comments in it. The message
  names the comment. `SELECT /*!40001 SQL_NO_CACHE */ ...` runs, and the words in such a comment
  count as part of the statement;
- on TiDB, a query that takes a value from a sequence or sets one (`NEXTVAL`, `NEXT VALUE FOR`,
  `SETVAL`), because TiDB moves the sequence even though the transaction rolls back;
- on Postgres, `COPY`, `DO`, `ANALYZE`, `REINDEX`, `CLUSTER` and `PREPARE TRANSACTION`, because what
  they do can stay even when a read-only transaction rolls back.

preman reads the query, not what the query calls, and a read-only transaction guards rows, not the
server. Two things can still change under a request with `mutationsEnabled` off:

- a stored function that runs with its owner's rights can write a file or change a server setting
  when a `SELECT` calls it, and no rollback undoes that. It can write the file even when the login
  itself has no `FILE` right. So give the login an agent uses no `FILE` right, no `EXECUTE` right on
  such a function, and no view that calls one;
- on TiDB, a view or a column default that takes the next value of a sequence moves it.

On MySQL, MariaDB and TiDB the server also checks that a query without `{{vars}}` is a single
statement: preman prepares it, in a read-only transaction of its own, before it runs it. That is one
more round trip, and TiDB runs a subquery that uses no column of the outer query during the prepare
as well, so a slow one takes twice as long. When the server has no prepared statement left
(`max_prepared_stmt_count`, error 1461), the query is refused with that error and not sent; it runs
again once other sessions let theirs go. The check sends the query at twice its length, so one
longer than about half of `max_allowed_packet` is refused too.

A few queries with `{{vars}}` are sent another way on these servers: those the driver would misread,
such as `SELECT 6/'2', 'x=:a', {{id}}`, where a quote right after a `/` or a `-` comes before a string
with a `:name` in it. For them preman prepares the query and stores the values in session variables
(`PREPARE` and `EXECUTE`), so the values are bound all the same, and the same limit on the length
applies.

With it on, the statement runs in a transaction, and what happens next depends on who ran it:

- in the app, **Run** shows the rows changed with **Commit** and **Roll back**; a change to rows is
  kept only when you commit, and the transaction rolls back by itself after 60 seconds;
- `preman run` rolls back and says so, unless you pass `--commit`;
- a [flow](flows.md) rolls back, and cannot commit;
- an agent's `run`, `send_tab` and `run_flow` over [MCP](mcp.md) run read-only, whatever the request
  says.

### What a rollback does not undo

MySQL, MariaDB and TiDB keep some statements at once: `CREATE`, `ALTER`, `DROP`, `RENAME`, `TRUNCATE`,
`GRANT`, `REVOKE`, `FLUSH`, `LOCK TABLES`, `ANALYZE TABLE`, `SET GLOBAL` and others like them. Others
act outside the transaction: `SELECT ... INTO OUTFILE`, `PURGE BINARY LOGS`, `KILL`. No rollback undoes them, so preman does not run one until you say that the change may stay:

- in the app, **Run** asks first. After a yes the statement runs and shows as committed, with no
  **Commit** or **Roll back**; after a no nothing is sent;
- `preman run` refuses it with exit `3`, unless you pass `--commit`:

  ```text
  ✗ ERROR 13ms
  DROP TABLE cannot be rolled back: MySQL 8.4.13 keeps it at once; --commit runs it and keeps the change
  ```

- a flow, and a collection run in the app, refuse it, because neither can commit. Run the request on
  its own instead.

The version the server reports decides, not the url: TiDB is often reached through `mysql://`. What
these servers do roll back runs as any write does, `CREATE TEMPORARY TABLE` among it. Postgres and
SQLite roll all of these back, except the few that Postgres itself refuses in a transaction.

Some comments can be read in two ways, such as one with a second `/*` in it. When one stands before
the words that say what the statement is, preman cannot tell whether a rollback would undo it. It then
refuses the statement, in the app too, and shows the comment. Take the comment out or reword it, or
pass `--commit`.

preman reads the statement as it is sent, after scripts and `{{vars}}`, but not what it calls. A
procedure that drops a table looks like any other `CALL`. So after the statement preman asks the
server whether its transaction is still open. When it is not, the status is `NOT ROLLED BACK` and a
warning says that the change may be kept. The same is said when rows changed in a table without
transactions, such as MyISAM. A statement that fails or times out says it in its error.

preman cannot see every effect. A procedure that changes a server setting, a sequence or an
auto-increment counter that moved: these stay after a rollback, and preman does not say so.

## In the app

**New request** → **SQL** makes one. The bar shows the database the connection points at, the
connection name with the workspace's connections a click away, and **Run**. The tabs are **Query**
(the SQL, with variable autocomplete), **Scripts**, **Settings** and **YAML**.

### Which database

The bar names the product the request reaches, with its logo: MySQL, MariaDB, TiDB, Postgres or
SQLite. It is read in the active environment, so a connection named `{{db}}` shows the database
`db` points at there, and changes when you switch environments. The url's scheme names the product
until a run; after one, the server's own answer wins for that connection and environment until the
window reloads, so a TiDB reached through `mysql://` shows TiDB once it has run.

Hover or focus the chip to see each variable it went through and the url with its password hidden. A variable the
environment does not set shows **Not set**, and the card says which, for example
`{{db}} is not set in Staging`. The connection picker names each connection's product the same way.

The sidebar row and the tab keep **SQL**. To see the database's logo there instead, open **Settings
→ Appearance** and set **SQL requests show** to **Database logo**.

### Editing connections

The sidebar's **Connections** section lists `.postman/connections.yaml`. A row that does not
resolve in the active environment says so, for example `not set in QC`. Click a row to open the
connection in a tab, or `+` to make one; right-click for **Rename**, **Duplicate** and **Delete**.
The picker in a SQL request's bar shows where each connection reaches in the active environment,
a pencil on the current one to open it, and **+ New connection**.

A connection tab holds the url and the same url split into fields: host, port, user, password,
database, TLS, and for Postgres the schema. Edit either and the other follows. Paste a url into a
new connection to fill the fields, and pick the database to set its default port; SQLite takes one
file path, relative to the workspace root. Saving changes only that connection's lines in the
file.

**Test** connects once in the active environment with the same driver a run uses, asks for the
server's version and closes. It shows the server, the url it reached with the password hidden, and
the TLS version and whether the certificate was checked. A failure shows the server's message and
code, and names the variable behind the password or host when there is one, with a button to edit
it.

A password written into the url is allowed but warned about, because the file goes into git.
**Move to personal environment** writes it into the active personal environment as
`<name>Pw` (`ordersPw` for `orders_db`) and puts `{{ordersPw}}` in the url; with a shared
environment selected the button stays off.

**Used by** lists the requests that name the connection, directly or through a variable that
resolves to it in the active environment. Deleting a connection lists them first; they stop
running until they name another one. Renaming does not rewrite them.

### Format

**Format** in the toolbar over the query (`⇧⌥F` in the editor) lays the statement out: keywords in
capitals, one clause per line, two-space indents. It formats the selection when there is one, and
`⌘Z` undoes it in one step. It never changes what runs: every `{{variable}}` and every comment
comes back as written, and when the formatter cannot read the text, or its layout would change a
single token, it leaves the query as it is and says why.

The response's **Rows** tab is a grid: figures right-aligned, `NULL` set apart from an empty
string, a click on a cell shows its whole value, and the copy button copies the rows as
tab-separated text for a spreadsheet. A server error names its code and, when the server says,
the line of the query.

## From the terminal

```console
$ preman run "Orders By Merchant" -e local
shop/Orders By Merchant  →  SQL mysql
MySQL 8.4.13 at mysql://root:•••••@127.0.0.1:13306/shop

✓ OK 4 rows 33ms
id    status    amount     note        created_at
1001  paid      150000.00  NULL        2026-12-01
1002  paid       89000.50  gift wrap   2026-12-02
1003  refunded   42000.00  NULL        2026-12-03
1005  pending    12000.00  retry card  2026-12-04

✓ merchant 1207 has four orders
1 test · 1 passed
```

`--json` carries the columns and rows; `-v` prints the statement as sent and its bound values.

## Scripts and tests

| In a script                | Is                                                                   |
| -------------------------- | -------------------------------------------------------------------- |
| `pm.response.json()`       | the rows, as objects keyed by column name                            |
| `pm.response.columns`      | `[{ name, type }]`                                                   |
| `pm.response.rowsAffected` | rows a write changed, or `null` for a read                           |
| `pm.response.truncated`    | whether `rowLimit` cut the result                                    |
| `pm.response.transaction`  | `read-only`, `rolled-back`, `committed`, `open` or `not-rolled-back` |
| `pm.request.body.raw`      | the query; a pre-request script that changes it runs that            |

DECIMAL, dates and integers past 2^53 arrive as strings, so no digit is lost; JSON columns arrive
parsed, except on MariaDB, which stores JSON as text and sends it as text; binary columns arrive as
base64.

## Exit codes

| Code | When                                                                               |
| ---- | ---------------------------------------------------------------------------------- |
| `0`  | the statement ran, including a rollback or a cut result                            |
| `1`  | the request, the connections file or a token is wrong, before anything is sent     |
| `2`  | the server could not be reached, TLS failed, or the statement ran past its timeout |
| `3`  | the server refused the statement: a syntax error, a missing table, a refused write |
| `4`  | the statement ran and a `pm.test` failed                                           |
