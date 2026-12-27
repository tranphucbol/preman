# Kafka requests

One request either publishes records (`mode: producer`) or reads them (`mode: consumer`). The cluster is a
[saved connection](connections.md).

1. [Publish](#publish)
2. [Read](#read)
3. [Values in other formats](#values-in-other-formats)
4. [Scripts](#scripts)
5. [Check and run](#check-and-run)
6. [Postman](#postman)

## Publish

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

- A JSON key or value is sent exactly as written, comments too.
- Without a `partition` the key picks it as Java's client does; without a key it is partition 0.
- `preman schema kafka messages` has the rest: `hex` and `base64` for a key or value, `partition`, and `timestamp` in
  milliseconds.
- A header named twice keeps only the last value.
- Several `messages` are written one after the other. When one fails, those before it stay written.
- There is no dry run and no undo: every run adds records that real consumers read.

## Read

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

**A read starts at the end unless `startPosition` says otherwise**, so it waits for new records only.

| `startPosition`                               | Starts at                                               |
| --------------------------------------------- | ------------------------------------------------------- |
| `type: beginning`, `type: end`                | the oldest record kept, or only what comes from now on  |
| `type: timestamp`, `timestamp: 1767225600000` | the first record at or after that time, in milliseconds |

A topic entry may also have `partitions: [0, 1]`, and `startOffset` and `endOffset`, written as text (`"120"`). The
record at `endOffset` is read too, and once every partition is past its own, the read ends. A name is a plain topic
name: a pattern that starts with `^` is refused.

**Always bound a read with `stopAfter`.** Reaching the newest record does not end it. It ends at `maxRecords` (1000 by
default), after `maxDurationMs` (30000) or after `idleMs` without a new record, whichever comes first. When it kept
nothing by then, it exits `2` and says how many records it looked at. To read what is there now and stop, start at the
beginning and set `idleMs: 2000`. It joins no consumer group and commits no offset,
so it takes nothing from the service's own consumers.

## Values in other formats

preman's own settings sit under `preman`. **Postman refuses a file with any but `connection`**, and lint then warns
`kafka-preman-fields`, so `--strict` fails: use them only when needed and say so in the report.

A message whose value is protobuf or Avro is written as JSON, and preman encodes it:

```text
value:
  contentType: json
  content: |-
    { "id": "ord-1001", "status": "created" }
preman:
  value:
    format: protobuf
    proto: ../../../../api/orders/v1/orders.proto
    message: orders.v1.Order
```

`proto` is relative to the request file; `message` is the full name, with its package. A consumer has the same
`value` and `key` under its `preman`, to decode with. `format: avro` takes `subject` on a message and
nothing on a consumer; both need `schemaRegistry` on the connection. A consumer's `preman` can also hold:

| Key                                  | What it does                                                                                  |
| ------------------------------------ | --------------------------------------------------------------------------------------------- |
| `startPosition: run-start`           | read from the moment the run, or the flow around it, began. For "do this, then see its event" |
| `filter` with `key`, `valueContains` | keep only records whose key is equal and whose value contains the text                        |
| `stopAfter: never`                   | read until `stopAfter.maxDurationMs`, which it then needs                                     |

## Scripts

`beforeProduce` and `afterProduce` for a producer, `beforeConsume` and `afterConsume` for a consumer. In
`afterProduce`, `pm.response.json()` is the first record written, with `topic`, `partition` and `offset`; in
`afterConsume` it is the list of records kept, each with `topic`, `partition`, `offset`, `key`, `value` and `headers`.

## Check and run

```bash
preman lint --strict
preman connections show orders_events
preman run "Orders/Events/Latest Orders" -e LOCAL --no-save
```

Lint knows an unknown connection, a consumer without a topic, a topic pattern and an endless read, but not whether a
topic exists. A run is a live call; publishing changes data. Exit `2` covers a broker out of reach, a refused login and a read
that found nothing.

## Postman

A request that names a connection takes brokers, login, TLS and registry from it and may not set `url` or `auth`
as well (`kafka-connection-mixed`). Postman cannot send such a request. When Postman must send it too, leave `preman` out and
write the cluster in the request:

```text
url:
  - "{{kafka_broker}}"
auth:
  type: sasl
  credentials:
    mechanism: scram-sha-256
    username: orders_app
    password: "{{orders_events_password}}"
settings:
  secureConnection: true
```

Without a login it is `type: noauth`. Write it out: an HTTP `auth` inherited from the collection is an error here
(`kafka-auth-unsupported`).
