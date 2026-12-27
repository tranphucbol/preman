# Redis requests

One command to one Redis server, a [saved connection](connections.md). Postman does not open these files; they are
preman's own.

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

## The command

- One command per request (`redis-multiple-commands`). For several, make a folder of requests.
- Quotes work as in `redis-cli`: `SET note "two words"`. The command is split first and its `{{variables}}` are filled in
  after, so a value with spaces stays one argument and needs no quotes.
- Every request opens its own connection. `SELECT`, `MULTI` and `WATCH` do not reach the next request: the database
  number belongs in the connection's url.
- On a cluster name any node; preman goes to the one that holds the key. The keys of one command need one hash tag,
  `order:{1001}:lines`. A command without a key, such as `SCAN`, asks only the node named.
- `KEYS` blocks a busy server. Use `SCAN 0 MATCH order:* COUNT 100`.

## Reading and writing

`settings` and their defaults: `timeoutMs: 30000`, `mutationsEnabled: false`.

- Without `mutationsEnabled: true`, preman refuses a command that changes data, a script (`EVAL`, `FCALL`), server
  administration (`CONFIG`) and any command it does not know, with exit `3` and nothing sent. Lint says
  `redis-read-only`.
- With it, the command runs at once. **There is no rollback, and `--commit` means nothing here**, so ask before the
  setting and before each run.
- `SUBSCRIBE`, `PSUBSCRIBE` and `MONITOR` never run.
- preman's MCP tools only read.

## Scripts

`pm.response.json()` is the reply: text, a number, `null` for a missing key, a list, or an object for a hash.
`pm.response.text()` is the reply as text. A missing key is a normal answer with exit `0`, so test for it.

## Check and run

```bash
preman lint --strict
preman connections show order_cache
preman run "Orders/Data/Cached Order" -e LOCAL --no-save
```

A run is a live call. It exits `2` when the server cannot be reached or does not answer in time, and `3` when it
answers with an error, such as `WRONGTYPE`.
