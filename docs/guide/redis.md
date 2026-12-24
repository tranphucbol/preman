# Sending a Redis command

A Redis request sends one command to a Redis server and shows its reply, from the desktop app or
with `preman run`. Its scripts and tests read the reply the way an HTTP request's read its body.
[Decision 138](../decisions/138-a-redis-request-holds-one-command.md) explains why it is built this
way. Postman has no Redis request, so it does not open these files.

preman works with Redis 5.0 and every later version. [On Redis 5](#on-redis-5) lists what differs on
the oldest one.

## A request

The server is a [saved connection](connections.md#redis) in `.postman/connections.yaml`, and the
request names it:

```yaml
$kind: redis-request
name: Session By User
connection: sessions
command: HGETALL session:{{userId}}
settings:
  timeoutMs: 30000
  mutationsEnabled: false
scripts:
  - type: afterResponse
    code: |
      pm.test("the session is on iOS", () => pm.expect(pm.response.json().device).to.equal("ios"));
```

`connection` may be a `{{variable}}` too, to point the same requests at another server per
environment.

| Setting            | Default | What it does                                                                          |
| ------------------ | ------- | ------------------------------------------------------------------------------------- |
| `timeoutMs`        | `30000` | how long preman waits for the reply. `0` waits for ever                               |
| `mutationsEnabled` | `false` | off, a command that changes data is refused; on, it is sent and cannot be rolled back |

## The command

Words are split and quoted as `redis-cli` does it: `"..."` with escapes such as `\n` and `\x00`,
and `'...'` for text taken as it is. Blank lines and lines that start with `#` may stand around the
command.

A request holds one command. A line break inside quotes is part of the argument; any other line
break ends the command, and a second one is an error that names its line. To send several commands,
make a folder of requests. Each request opens its own connection, so `MULTI`, `WATCH` and `SELECT`
have no effect on the next one; steps that must happen together go in a script with `EVAL`.

The command is split before its `{{variables}}` are filled in, so a value with a space or a quote
stays inside the argument it is written in.

## Commands that change data

With `mutationsEnabled` off, preman refuses these before it connects, with exit `3`:

- a command that writes, such as `SET`, `DEL`, `PUBLISH` or `FLUSHALL`;
- a script (`EVAL`, `EVALSHA`, `FCALL`), since it may write. `EVAL_RO`, `EVALSHA_RO` and `FCALL_RO`
  are refused too: they cannot write keys, but they can change the server's own state, and one that
  never ends blocks the server for every client;
- server administration, such as `CONFIG`, `SHUTDOWN` or `ACL SETUSER`;
- a command preman does not know.

With it on, the command is sent as it is. `--commit` does not apply, because Redis has no
transaction to roll back. Over [MCP](mcp.md) a Redis request is always read-only, whatever its
settings say.

This guards against a slip. A server that must not be written to needs a user that cannot write.

`SUBSCRIBE`, `PSUBSCRIBE`, `SSUBSCRIBE` and `MONITOR` are always refused: they keep the connection
open, and a request waits for one reply.

## In the app

**New request** → **Redis** makes one. The bar holds the connection's name, the
workspace's Redis connections a click away, and **Run**, which turns into **Cancel** while the
command waits. The tabs are **Command**, **Scripts**, **Settings**, with
**Allow writes** and the timeout, and **YAML**.

**Reply** says what kind of value came back and shows it:

| Reply                    | Shown as                                                                           |
| ------------------------ | ---------------------------------------------------------------------------------- |
| a string                 | its text; JSON is laid out and highlighted, and **Copy reply** copies the original |
| a number                 | the figure                                                                         |
| nothing, for no such key | `nil`, which is not an empty string                                                |
| a list or a set          | one value per row                                                                  |
| a hash                   | a row per field                                                                    |
| a stream's entries       | a row per entry, with a column for each field any of them has                      |

Click a cell to see its whole value.

When the server answers with an error, its code, such as `WRONGTYPE`, stands beside the message.

## From the terminal

```console
$ preman run "shop/Order Fields" -e local
shop/Order Fields  →  REDIS cache
Redis 7.4.1 at redis://127.0.0.1:6379/2

✓ OK Map, 2 fields 1ms
note    gift wrap, "fragile"
status  paid

✓ the order is paid
1 test · 1 passed
```

`--json` carries the reply with the type of each value.

## Scripts and tests

| In a script           | Is                                                                    |
| --------------------- | --------------------------------------------------------------------- |
| `pm.response.json()`  | the reply: a string, a number, `null`, a list, or a hash as an object |
| `pm.response.text()`  | a string reply as it is; any other as JSON                            |
| `pm.request.body.raw` | the command; a pre-request script that changes it runs that           |

Integers past 2^53 arrive as strings, so no digit is lost, and bytes that are not UTF-8 arrive as
base64. After an error reply the post-response scripts are skipped.

A reply is read up to 10 MiB. Past that preman stops reading and shows the start.

## On a Redis Cluster

Name any node in the connection, a replica too. When another node holds the key, preman sends the
command there, with the same login, TLS and certificate checks. `timeoutMs` covers the whole request,
however many nodes it takes. Reads go to the node that owns the key's slot, never to a replica.

- A command without a key, such as `KEYS`, `SCAN`, `DBSIZE` or `FLUSHALL`, runs on the node the
  connection names and on no other. `DBSIZE` counts that node's keys, not the cluster's.
- The keys of one command must be in one slot. Give them the same hash tag, as in `{user1}:name` and
  `{user1}:mail`; otherwise the server answers `CROSSSLOT`.
- A cluster has database `0` only on Redis. Leave the number out of the url.
- The nodes tell preman each other's addresses, and preman uses those and no others. Nodes in Docker or
  behind NAT often announce an address that only works inside. The error names it; set
  `cluster-announce-ip` and `cluster-announce-port` on the nodes to an address you can reach.
- The login goes to whatever address a node announces. `rediss://` with certificate checks on stops a host
  that has no trusted certificate for that address; `redis://` stops none.
- With `rediss://`, each node's certificate must name the address the node announces. From Redis 7 on,
  `cluster-announce-hostname` with `cluster-preferred-endpoint-type hostname` announces a name.
- A script goes to no node twice, because it can write and then return a `MOVED` of its own. When preman
  stops one, the error says it may have run: look at its keys before you send it again.
  This also stops a script that starts at the node a slot is being moved to. Name another node, or wait
  until the move ends.
- The connection test checks the one node the url names, not the rest of the cluster.

preman does not ask a Sentinel for the primary. Write the primary's own address.

## On Redis 5

Redis 5 sends a hash, a set, a stream and the scores of a sorted set as plain lists of text. preman
reads them back, so a script or a test that uses them works the same on Redis 5 as on later versions.

These things differ in the connection:

- Redis 5 has one password and no users. Write `redis://:password@host`, or `default` as the user. Any
  other user is refused with an error that says so.
- A url with a password is refused by a Redis 5 server that has none set.
- Redis 5 has no TLS of its own. `rediss://` works when a TLS proxy stands in front of it.
- A run names the server `Redis`, without its version. The connection test names the version.

These replies differ:

- The coordinates in a reply to `GEOPOS`, or to `GEORADIUS` with `WITHCOORD`, are strings, not numbers.
- Each module in a reply to `MODULE LIST` is a flat list of names and values, not an object.
- In `--json` only, the flags in a reply to `COMMAND` are a list and not a set. A report written for
  people, such as `INFO`, `CLIENT LIST`, `LOLWUT`, `MEMORY DOCTOR`, `MEMORY MALLOC-STATS`,
  `LATENCY DOCTOR` or `LATENCY GRAPH`, is a string there and not a `verbatim`.

## Exit codes

| Code | When                                                                                      |
| ---- | ----------------------------------------------------------------------------------------- |
| `0`  | the server replied, `nil` included                                                        |
| `1`  | the request, its connection or a token is wrong, or the command is one that is never sent |
| `2`  | the server could not be reached, TLS failed, or no reply came within the timeout          |
| `3`  | the server answered with an error or refused the login, or preman refused a write         |
| `4`  | the server replied and a `pm.test` failed                                                 |
