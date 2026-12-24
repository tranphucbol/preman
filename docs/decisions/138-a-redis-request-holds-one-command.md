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
- **Redis 5.0 is the oldest version supported.** It speaks only RESP2 and has one password and no
  users. The user `default` is sent by name first, and as the password alone when the server takes one
  word only. A server with users that has `HELLO` turned off refuses the short form when its
  default user needs no password. Any other user is never sent as less than it says: a server without
  users refuses it, with an error that says why.
- **The replies a script reads by shape have one shape on every version.** RESP2 sends a hash, a set, a
  stream and scores as flat lists of text. The engine gives them the kinds RESP3 has, by the command
  that was sent, before anything reads the reply: the window, the CLI, `--json`, scripts, MCP and history
  see the same value.
- **A reply is read up to 10 MiB**, the size history keeps. Past that preman stops reading, returns
  the start and marks it cut.
- **The window shapes the reply by its type.** A string is shown as text, a number as a figure, and a
  list, a hash and a stream in SQL's grid. A stream's entries have no type of their own, so the page
  knows them by their shape, an id and its fields. It still reads a flat `HGETALL` as a hash, for
  replies kept in history before the engine shaped them.
- **The form writes only urls the engine reads.** A user without a password is written `app:@host`,
  because a lone word before `@` could be either. TLS is the scheme, so the form offers off and
  verified and no unverified TLS.
- **A Cluster's redirects are followed, at most five of them.** `MOVED` and `ASK` say that the node ran
  nothing and which node will, so sending the command there is safe for a write too. Nothing else
  sends a command a second time, a lost connection least of all. The next node gets the same login, TLS,
  database and masking, and what is left of the one timeout. The write check comes before the first
  connection and the command does not change on the way, so a redirect cannot pass it.
- **No node gets a script twice.** A script can write and then return an error in the words of a `MOVED`,
  and nothing tells it from the real one. No node sends a client to itself, so a redirect that names the
  node that gave it is not followed, for any command. An `EVAL`, `EVALSHA` or `FCALL` goes to no node it
  has already been to, and when it is stopped the error says it may have run.
- **What a server announces is shown masked.** A server can name anything as the next host, the url's
  password too, and an error, the history and an agent would repeat it.
- **The announced address is the only one tried.** A node inside Docker or behind NAT may announce one
  that this machine cannot reach. The error names it and the node that gave it. Trying the first host
  with the new port was weighed: it could reach another server, with the login and a write in hand.
- **A command without a key answers for one node.** `KEYS`, `SCAN`, `DBSIZE` and `FLUSHALL` run on the node
  the connection names. preman does not ask every node: one request has one reply.
- **Sentinel is out.** preman does not ask one for the primary.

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
  5.0, 6.2, 7.4 and 8 no command the server marks as a write is called a read, apart from `SORT` and
  `GEORADIUS`, which preman reads as writes only with `STORE`. The table of 5.0 is committed, so an
  ordinary test holds that end.
- The list is a guard against a slip, not a permission system. A server that must not be written to
  needs an ACL user that cannot write.
- A write that times out may have run. The error says so and names the command.
- Shaping RESP2 needs a second list, of the commands whose replies change. It covers what Redis 5 has
  and is closed: later servers speak RESP3. A server from Redis 6 on that refuses `HELLO`, or a proxy
  in front of one, shows the replies of newer commands as RESP2 sends them. Some replies of Redis 5
  are left as it sends them, and the guide names them: the coordinates of `GEOPOS` and `GEORADIUS`, the
  entries of `MODULE LIST`, and, in `--json` only, the flags of `COMMAND` and the reports that RESP3
  calls verbatim.
- A reply cut at the limit loses the last score with its member. Its text may be the start of a longer
  number, which would read as another score.
- The first release left the flat list to scripts and `--json`, and only the window shaped it. A script
  written against that list on an old server has to read an object now. One script that works on
  every version was worth that.
- The first release showed `MOVED` and `ASK` as errors, so only the keys of the named node could be used.
  preman keeps no map of the slots: each request to another node's key costs a second connection, and
  a third while the slot is being moved.
- The login goes to whichever address a node announces, as with every cluster client. A connection to a
  server nobody trusts was unsafe before this and is now unsafe for one more reason.
- A script that returns a `MOVED` of its own can still run on up to six different nodes, once on each. It
  can run twice on a node that has two addresses, when TLS or NAT hides that they are one. A module's
  own script command is not known to be a script.
- A standalone server whose script returns such an error is followed too. preman does not ask the server
  whether it is a cluster, because that would cost every redirect one more command.
- A script started at the node a slot is moving to is stopped when that node sends it away and the old
  one sends it back with an `ASK`. Naming another node, or running it after the move, works.
- A read is never sent to a replica: preman does not send `READONLY`, and a replica sends it to its primary.
- The result does not say which node answered.
- Sockets on a path, a client-side cache and Sentinel are not supported. A Sentinel's own port answers
  its commands like any server.
- Tests run against `preman-redis-fake`, a server in the test process. The live tests are
  ignored by default and read `PREMAN_REDIS_URL`. The fake can answer with a cluster's redirects.
