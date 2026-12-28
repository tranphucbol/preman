# 152: A WebSocket request is a session with an end

Status: Proposed

## Decision

preman runs a Postman `websocket-request`: it opens the connection, sends the saved messages the request
names, reads until something ends the session, and closes. The frames come from `tokio-tungstenite`;
the handshake, the limits and the codes are preman's, in the engine crate `preman-websocket`.

- **The messages stay in Postman's own files**, one `*.message.yaml` each, in the folder the request's
  `messages` names. Postman sends a message by a click, so its format has no place for which ones a run
  sends or when a run stops. Those are preman's own key, `preman: {send, stopAfter}`, in the request.
- **A message is sent by its name.** A name that is missing, or that two files have, is an error that
  lists the candidates. So is a message file that does not read, which Postman skips without a word.
- **A session always ends**, at the first of: `maxMessages` received, `idleMs` of silence (2 s),
  `maxDurationMs` (30 s), the server's close, a cancel. preman then closes with 1000 and waits one
  second for the answer.
- **Silence is counted from the last message in either direction**, and only once everything is sent. A
  ping is not a message. The time a script takes is not silence.
- **Every message is sent, whatever the server says first.** `maxMessages` counts received messages, so
  a server that greets with three does not stop a request that waits for one from sending its own. What
  arrives after the limit while the rest goes out is read and dropped.
- **preman reads while it writes.** A server that echoes stops reading while nobody reads its echo.
- **The handshake is an HTTP exchange of `preman-http`**, `upgrade()`, so redirects, cookies,
  certificates, the hints for a bad one and a refusal's body are those of every HTTP request.
- **The handshake's own headers are preman's**: `Upgrade`, `Connection`, `Sec-WebSocket-Key`,
  `Sec-WebSocket-Version` and `Sec-WebSocket-Extensions`. A file that sets one gets a warning.
- **A `101` is checked**: the key's answer, no extension, and no protocol that was not offered. A server
  that picks none of the offered protocols is a warning, as the RFC allows it.
- **A message over `settings.maxPayload` ends the session** with 1009, text that is not UTF-8 with 1007
  and a broken frame with 1002. The limit is 10 MB unless the file says otherwise, and 256 MB for `0`.

- **The exit code says whose end it was.** A run that ends by its own limit is `0`, and so is a server's close
  with 1000, 1001 or no code. `2` is no connection, a connection lost without a close frame, an ending
  `error`, and a message not sent before the end, unless a cancel ended it: that passes with a warning that
  counts them. `3` is a refused handshake or any other close code, and `4` a
  failed `pm.test`.
- **Auth and scripts are those of an HTTP request**, inherited from the collection and its folders. A login set
  there is sent to the WebSocket's host. Group scripts carry the prefix `websocket:`.
- **A script reads and does not send.** `onMessage` runs once per message received, `afterResponse` once at the
  end, as for a gRPC stream (record 128), and nothing is read while one runs.

## Rationale

**Own handshake.** `tokio-tungstenite` can do it, with TLS of its own. The `--ssl-*` options, the extra
roots, the cookie jar and the hints would then have to be made again beside it, and a `401` would lose
its body. `preman-http` needed one flag and one more result.

**Not own frames.** Masking, fragments and the close states are small to write and easy to get wrong, and
the library is what most of the ecosystem runs on. It is taken without its features, so it brings no TLS
and no handshake.

**A session that ends.** A run without a person needs an exit code. Reading until the server
closes would hang on most servers, which never do.

**A lost connection fails, and silence does not.** A WebSocket has a close frame, so a server that leaves it
out is the fault people look for; an event stream has no such thing and passes (record 052). Silence is the
normal end of a server that never closes. When messages were sent and nothing came back it may also be a
broken server, so the output and the JSON report carry a warning.

**A message not sent fails the run.** The file says it is sent. A run that passes without it would
say something untrue.

**A person's connection has no limits.** In the desktop app a person decides when it ends, so `stopAfter` and the
request timeout do not, and the listed messages are not sent: the person sends them. `Disconnect` sends what is
queued, closes with 1000 and lets `afterResponse` run. It is the call that ends a gRPC stream by hand, not
`cancel`, which drops the socket and loses the close code and the tests. A message that cannot be sent as its
format is refused alone, and the connection goes on.

**It ends when the window leaves the workspace.** Nobody could see it or end it there. The engine closes it as
`Disconnect` does, and cancels it after five seconds if the server has not let go. gRPC streams held open by hand end the
same way. Closing a tab ends nothing: the request opens again on its conversation.

**The window keeps a conversation by count and by size.** It holds the last 1,000 messages and at most 32 MiB of their
text, and lets the oldest go first; the newest stays at any size. The size is two of the largest messages preman takes by
default, one sent and its answer, 10 MB each and a third longer in base64. The shell cuts its batch of at most 500
messages in 32 ms by the same rule, so a fast burst keeps fewer. The rule is one function for WebSocket, gRPC and SSE.

**`wscat` is its command line.** `curl` cannot hold a WebSocket conversation in a form people paste, and wscat is the
client whose commands server docs show. Import turns every `-x` into a saved message, all of them sent; a message that
cannot be written takes the request back, which would name one it does not have. Copy writes `-x` only for a
single text message: before 6.1 wscat sends the last `-x` alone, and part of a conversation is another one.

**A migration leaves saved messages in Postman, and says so.** No answer of the real cloud with a message in it has been
seen, so how it hands them out is not guessed at. Each request is named, with the count when the cloud gave one. A
request that does not read as a file is skipped and named, and does not stop the rest.

**Extensions are refused, not ignored.** With `permessage-deflate` agreed, every frame would be one
preman cannot read.

## Consequences

- A collection that held such a request went on past it as skipped. It now opens a connection, takes up to
  30 seconds, and can fail.
- The request timeout covers the handshake and the session. After the connection opens it only shortens the session,
  which is then a normal end, with a warning.
- A saved message follows its request: a copy gets messages of its own, a move takes them along. A folder that
  another request of the workspace names, or may name because its file does not read, stays where it is, and so
  does one behind a link. A group is not deleted while a request outside it uses, or may use, messages inside it.
  When it moves or is renamed, such a request is told the new place; one that does not read cannot be, so the
  group stays and the error names the file.
- A server that answers slower than `idleMs` looks like one that does not answer.
- After preman ends a session for a fault it reads on for up to a second and throws that away. Closing
  the socket with bytes left to read would reset it, and the server would never see the code.
- tungstenite reports 1002 for every close code it does not take: those the RFC keeps off the wire, those
  outside the ranges, and 1014, which is registered. preman reads the code again from the last bytes of
  the connection. When they do not say, the end is 1002 with a sentence that the code may be another.
- A failed write does not end a session. The server's last messages and its close are often still to be
  read, and tungstenite, which answers a ping before it reads, would hide them.
- The answers to pings a server never reads take at most 1 MB beside the largest message to send. After
  that only the last ping is answered.
- Two more endings stand beside messages, idle, time, server and cancelled: `error`, when what the server sent
  could not be taken, and `user`, when a person disconnected.
- Compression, proxies and HTTP/2 are not supported.
- The release `preman` for macOS on Apple silicon grows by about 240 KB, from 26.2 MB to 26.4 MB (0.9 %).
- Tests run against `preman-websocket-fake`, whose frames are written by hand, so it cannot share a
  mistake with tungstenite. The endings by time are tested on tokio's paused clock.
