# SQL, Kafka, Redis and saved connections

## Saved connections

Databases, Kafka clusters and Redis servers are kept by name in one committed file. A password is a
`{{variable}}` with its value in a [personal environment](variables-and-secrets.md#where-a-secret-goes).

```yaml
# .postman/connections.yaml
orders_db:
  url: "postgres://app:{{orders_db_password}}@localhost:5432/orders"
  label: Orders
orders_events:
  kind: kafka
  brokers:
    - localhost:9092
  label: Order events
order_cache:
  kind: redis
  url: redis://localhost:6379/0
  label: Order cache
```

An entry with no `kind` is a database: `mysql://`, `mariadb://`, `tidb://`, `postgres://`, or
`sqlite:` and a path. A Kafka entry can also have `secureConnection`, `strictSSL`, `sasl`
(`mechanism`, `username`, `password`) and `schemaRegistry.url`. `rediss://` is Redis over TLS.

```bash
preman connections                       # list them; passwords are masked
preman connections show orders_db
preman connections add session_cache --url redis://localhost:6379/1
preman connections test orders_db        # connects once: a live call, so ask first
```

`rename` and `delete` list the requests that still use the old name; they do not change them.

## SQL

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

- One statement per request.
- A `{{token}}` is sent as a bound value, so do not put quotes round it. After `FROM` and the like it
  becomes a quoted name.
- A write needs `settings.mutationsEnabled: true`, and still rolls back unless the run has `--commit`.
- `pm.response` has `json()` (the rows), `columns`, `rowsAffected` and `truncated`. Large integers,
  decimals and dates are strings.
- Other settings: `rowLimit`, `queryTimeoutMs`, and `schema` for Postgres.

## Kafka

A producer writes `messages`:

```yaml
# postman/collections/Orders/Events/Order Created.request.yaml
$kind: kafka-request
name: Order Created
description: Writes one event to the orders topic, as internal/events/publish.go:18 does. Changes data.
mode: producer
preman:
  connection: orders_events
messages:
  - $kind: kafka-message
    name: order
    topic: orders
    key:
      contentType: text
      content: ord-1001
    value:
      contentType: json
      content: |-
        { "id": "ord-1001", "status": "created" }
    headers:
      - key: source
        value: preman
scripts:
  - type: afterProduce
    language: text/javascript
    code: |-
      pm.test("the record was written", () => {
        pm.expect(pm.response.json().topic).to.equal("orders");
      });
order: 1000
```

A consumer reads `topics` without joining a consumer group. Always bound it:

```yaml
# postman/collections/Orders/Events/Latest Orders.request.yaml
$kind: kafka-request
name: Latest Orders
description: Reads the orders topic from the start. Read-only, commits no offset.
mode: consumer
preman:
  connection: orders_events
topics:
  - name: orders
startPosition:
  type: beginning
stopAfter:
  maxRecords: 10
  maxDurationMs: 5000
scripts:
  - type: afterConsume
    language: text/javascript
    code: |-
      pm.test("orders came back", () => {
        pm.expect(pm.response.json()).to.be.an("array");
      });
order: 2000
```

- A request that names a connection takes brokers, login, TLS and registry from it, and may not set
  `url` or `auth` as well. Postman cannot send such a request. One that must also run in Postman keeps
  its own brokers in `url`, a list.
- preman's own additions go under `preman`: `startPosition: run-start`, `filter` (`key`,
  `valueContains`), and `key` or `value` with `format: protobuf` (`proto`, `message`) or `avro`. Postman
  refuses a file with them, and lint warns `kafka-preman-fields`.

## Redis

```yaml
# postman/collections/Orders/Data/Cached Order.request.yaml
$kind: redis-request
name: Cached Order
description: The cached order, written by internal/cache/orders.go:22. Read-only.
connection: order_cache
command: HGETALL order:{{order_id}}
scripts:
  - type: afterResponse
    language: text/javascript
    code: |-
      pm.test("the order is cached", () => {
        pm.expect(pm.response.json().status).to.be.a("string");
      });
order: 2000
```

One command per request. A command that changes data needs `settings.mutationsEnabled: true`, runs at
once and cannot be rolled back. Lint refuses it without the setting.

Postman does not open `sql-request` and `redis-request` files; they are preman's own.
