# SQL requests

One statement against MySQL, MariaDB, TiDB, Postgres or SQLite. The server is a
[saved connection](connections.md). Postman does not open these files; they are preman's own.

```yaml
# postman/collections/Orders/Data/Open Orders.request.yaml
$kind: sql-request
name: Open Orders
description: Reads the orders table, see migrations/001_orders.sql. Read-only.
connection: orders_db
query: |-
  SELECT id, status, created_at
  FROM orders
  WHERE status = 'open' OR id = {{order_id}}
  LIMIT 20
scripts:
  - type: afterResponse
    language: text/javascript
    code: |-
      pm.test("no more than the limit", () => {
        pm.expect(pm.response.json().length).to.be.at.most(20);
      });
order: 1000
```

## Databases

| Url in `connections.yaml`            | Database and what differs                                                   |
| ------------------------------------ | --------------------------------------------------------------------------- |
| `mysql://app@localhost:3306/shop`    | MySQL. `mariadb://` for MariaDB 10.11 or later                              |
| `tidb://app@localhost:4000/shop`     | TiDB. `mysql://` works as well                                              |
| `postgres://app@localhost:5432/shop` | Postgres. `settings.schema` names the schema for unqualified names          |
| `sqlite:data/shop.db`                | A file, from the workspace root. preman never creates one, so make it first |

TLS is part of the url: `?ssl-mode=REQUIRED`, `VERIFY_CA` or `VERIFY_IDENTITY` for MySQL, MariaDB and TiDB,
`?sslmode=require` or `verify-full` for Postgres.

## A `{{token}}` in a query

It is never pasted in as text. Its place decides what is sent:

| Place                                   | Example                   | Sent as                                                                                  |
| --------------------------------------- | ------------------------- | ---------------------------------------------------------------------------------------- |
| a value                                 | `WHERE id = {{order_id}}` | a bound value, so write no quotes                                                        |
| inside a string                         | `LIKE '%{{word}}%'`       | the whole string as one bound value                                                      |
| after `FROM`, `JOIN`, `INTO`, `UPDATE`  | `FROM {{table}}`          | a quoted name                                                                            |
| after `LIMIT`, `OFFSET`                 | `LIMIT {{page_size}}`     | a bound whole number                                                                     |
| in the select list, or after `ORDER BY` | `SELECT {{column}}`       | a value: every row shows the same text. For a name, put it in the database's name quotes |

On MySQL, MariaDB and TiDB a query with a `{{token}}` cannot also hold a bare `?`.

## Reading and writing

`settings` and their defaults: `rowLimit: 1000`, `queryTimeoutMs: 30000`, `mutationsEnabled: false`, and `schema`.

A statement that changes data needs all three, and each is a decision of the user's:

1. `settings.mutationsEnabled: true`, or it is refused with exit `3`.
2. An approved run. It happens in a transaction, which `preman run` rolls back.
3. `--commit` on that run, to keep the change.

A flow rolls back too and cannot commit. preman's MCP tools only read.

**MySQL, MariaDB and TiDB keep `CREATE`, `ALTER`, `DROP`, `RENAME`, `TRUNCATE`, `GRANT` and others at once**, and no
rollback undoes them. So `preman run` refuses one with exit `3` and sends nothing, unless `--commit` is passed: tell the
user it is final, and ask for that. **A flow always refuses one**, so create a table outside it, with `preman run …
--commit`. `SELECT ... INTO OUTFILE`, `PURGE` and `KILL` count as kept too. `CREATE TEMPORARY TABLE` runs as any write. Postgres and SQLite roll them back.

When it refuses because of a comment that can be read in more than one way, reword the comment; do not reach for `--commit`.

preman cannot see into a `CALL`. When a procedure ended the transaction, the status is `NOT ROLLED BACK`, with a warning:
the change may be kept. A failed or timed-out statement says the same in its error. Report that; do not call it a
trial, and do not run it again before the data was checked.

## Scripts

`pm.response.json()` is the rows, as objects by column name. `columns`, `rowsAffected`, `truncated` and `transaction`
(`read-only`, `rolled-back`, `committed` or `not-rolled-back`) are beside it. Decimals, dates and integers past 2^53 are strings: compare
them as strings.

## Check and run

```bash
preman lint --strict
preman connections show orders_db
preman run "Orders/Data/Open Orders" -e LOCAL --no-save
```

Lint knows an unknown connection (`sql-connection-unknown`), a second statement (`sql-multiple-statements`) and a token
in the select list (`sql-token-in-select-list`). It does not parse SQL or know the tables: compare names with the
migrations. A run is a live call. It exits `2` when the server cannot be reached or the time is up, and `3` when the server
refuses the statement.
