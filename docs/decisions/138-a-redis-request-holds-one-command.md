# 138: A Redis request holds one command, sent by preman's own client

Status: Proposed

## Decision

preman sends commands to a Redis server from a request file with `$kind: redis-request`, the fifth
kind it runs. Everything Redis lives in one engine crate, `preman-redis`. Plan 041 has the screens.

- **The kind is preman's own.** Postman has none. The file holds `connection`, `command`,
  `settings` (`mutationsEnabled`, `timeoutMs`) and `scripts`.
- **A saved connection holds one url** (record 137). The request names it, as a SQL request does:

  ```yaml
  # .postman/connections.yaml
  cache:
    kind: redis
    url: rediss://app:{{cachePassword}}@cache.example.internal:6380/2
    label: Order cache
  ```

- **One request holds one command and gets one reply.** Words are quoted as `redis-cli` quotes
  them. Blank lines and lines that start with `#` may stand around the command. A line break inside
  quotes is part of the argument; any other line break ends the command, and text after it is
  refused with exit 1, naming the line.
- **The line is split before `{{vars}}` resolve.** A value with a space or a quote stays inside its
  argument and never adds one.
- **A command that changes data is refused unless `mutationsEnabled` is on.** preman decides that
  itself, from its own list, before it connects. Scripts (`EVAL`, `EVALSHA`, `FCALL`), administration
  (`CONFIG`, `SHUTDOWN`, `DEBUG`, `ACL SETUSER`) and any command preman does not know count as
  changing data. `EVAL_RO`, `EVALSHA_RO` and `FCALL_RO` count as scripts as well. The server only keeps
  them from writing keys: on Redis 7.4 an `EVAL_RO` ran `SLOWLOG RESET`, and an endless one kept the
  server blocked for every client after the one that sent it was gone. The cost is that a script that
  only reads needs the switch too, and an agent cannot run one. `FLUSHALL` and `PUBLISH` are writes like any other.
- **The file's switch alone decides, except for an agent.** `--commit` does not apply, because there
  is no transaction to commit. Over MCP a Redis request is always read-only, whatever its settings say.
- **A command that never stops answering is always refused:** `SUBSCRIBE`, `PSUBSCRIBE`,
  `SSUBSCRIBE`, `MONITOR` and the replication commands, with exit 1.
- **An error reply exits 3**, a refused login and a refused write among them. Unreachable, TLS and
  timeout exit 2.
- **Scripts see the command and the reply.** A pre-request script reads and changes the command as
  `pm.request.body.raw`; a post-response script reads the reply as `pm.response.json()`. After an
  error reply the post-response scripts are skipped, as they are for SQL.
- **The client is preman's own.** It asks for RESP3 with `HELLO 3` and falls back to RESP2 on a server
  that does not know it. TLS is preman-tls's config, as for HTTP and gRPC.
- **A reply is read up to 10 MiB**, the size history keeps. Past that preman stops reading, returns
  the start and marks it cut.
- **The window shapes the reply by its type.** A string is shown as text, a number as a figure, and a
  list, a hash and a stream in SQL's grid. Over RESP2, where a hash is a flat list, the page reads
  the command's name (`HGETALL`) and an entry's shape (an id and its fields) instead.
- **The form writes only urls the engine reads.** A user without a password is written `app:@host`,
  because a lone word before `@` could be either. TLS is the scheme, so the form offers off and
  verified and no unverified TLS.
- **One node.** Cluster and Sentinel are out. A `MOVED` or `ASK` is shown as the error it is, with a
  detail that says preman does not follow it.

## Rationale

**One command.** Several per request, one on each line, was built first and taken out. It needs a
list of replies, a rule for the commands after a failed one, and an account of what had been changed
when a timeout falls between two of them. Redis cannot roll any of that back. One command makes
the reply the response, so `pm.response.json()` is the value itself, and a collection run already does
several in order, with scripts and assertions between them.

**No line continuation.** Joining an indented line, or one after a backslash, was weighed.
`redis-cli` does neither, and a second command pasted with an indent would silently become arguments
of the first: `DEL a` over `  GET b` would delete three keys. A line break in quotes has one reading.

**Own client.** The `redis` crate was the alternative. It builds its own rustls config from
certificates, so `--ssl-*`, the extra roots and the hints preman gives for a bad certificate would
have to be made again beside it. It reads a whole reply into memory before handing it over, so one
`KEYS *` or `LRANGE` on a large server could not be bounded. What preman needs is one connection and one
command, and the wire format is small. The crate adds no dependency to the build.

**preman's own list of commands.** Redis has no read-only mode a client can ask for, short of a
different user. Asking the server with `COMMAND INFO` was weighed: it costs a round trip, lint has no
server to ask, a proxy or an old server may not answer, and a module can declare its commands wrongly.
An unknown command is refused rather than guessed. `CONFIG GET` is administration although it only
reads, because it returns the server's password.

## Consequences

- `MULTI`, `WATCH`, `SELECT` and `AUTH` run and have no lasting effect, because every request has its
  own connection. Steps that must happen together go in `EVAL`. A sequence of commands is a folder of
  requests, one file each, and each opens its own connection.
- A long command without quotes stays on one line.
- The list ages. A command a new Redis adds is refused in a read-only request until preman learns it.
  An ignored live test compares the list with the server's own `COMMAND` table; against Redis
  7.4 no command the server marks as a write is called a read, apart from `SORT` and `GEORADIUS`,
  which preman reads as writes only with `STORE`.
- The list is a guard against a slip, not a permission system. A server that must not be written to
  needs an ACL user that cannot write.
- A write that times out may have run. The error says so and names the command.
- Over RESP2 a map arrives as a flat array, so `HGETALL` has one shape on Redis 6 and later and another
  before it. The result names the protocol, and a script sees the list: only the window reshapes it.
- Sockets on a path, a client-side cache, Cluster and Sentinel are not supported. A Sentinel's own port
  answers its commands like any server.
- Tests run against `preman-redis-fake`, a server in the test process. The live tests are
  ignored by default and read `PREMAN_REDIS_URL`.
