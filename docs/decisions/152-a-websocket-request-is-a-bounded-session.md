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

## Rationale

**Own handshake.** `tokio-tungstenite` can do it, with TLS of its own. The `--ssl-*` options, the extra
roots, the cookie jar and the hints would then have to be made again beside it, and a `401` would lose
its body. `preman-http` needed one flag and one more result.

**Not own frames.** Masking, fragments and the close states are small to write and easy to get wrong, and
the library is what most of the ecosystem runs on. It is taken without its features, so it brings no TLS
and no handshake.

**A session that ends.** A run without a person needs an exit code. Reading until the server
closes would hang on most servers, which never do.

**Extensions are refused, not ignored.** With `permessage-deflate` agreed, every frame would be one
preman cannot read.

## Consequences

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
- A sixth ending, `error`, stands beside messages, idle, time, server and cancelled: what the server sent
  could not be taken.
- Compression, proxies and HTTP/2 are not supported.
- Tests run against `preman-websocket-fake`, whose frames are written by hand, so it cannot share a
  mistake with tungstenite. The endings by time are tested on tokio's paused clock.
