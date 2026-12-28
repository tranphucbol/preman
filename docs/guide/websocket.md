# Talking to a WebSocket

A WebSocket request opens a connection, sends saved messages, and reads what the server sends until
something ends the session. It runs with `preman run`, alone or in a collection.

**A collection run used to skip these requests. It now connects to their servers, takes up to 30 seconds for each
unless the file says otherwise, and fails when one fails.**

[Decision 152](../decisions/152-a-websocket-request-is-a-bounded-session.md) explains why it is built this
way. The file is Postman's own; the keys that Postman may drop [are named below](#in-postman).

In the desktop app you connect and send by hand instead: [A WebSocket request](desktop.md#a-websocket-request).

## A request

```yaml
$kind: websocket-request
name: Order Updates
url: "{{ws_url}}/orders"
headers:
  Sec-WebSocket-Protocol: orders.v1
messages: ./.resources/Order Updates.resources/messages
preman:
  send:
    - Subscribe
  stopAfter:
    maxMessages: 3
```

A url without a scheme is `ws://`. `http://` and `https://` are taken as `ws://` and `wss://`. A `:name` in the
path is text, not a variable: Postman has no path variables here.

The handshake is an HTTP request, so headers, query parameters, cookies, redirects, `--url`, `--tls` and the
`--ssl-*` options work as they do for HTTP. **Auth is inherited too: a login set on the collection or a folder is
sent to the WebSocket's host.** Set `auth: {type: noauth}` on the request to send none.

preman sets `Upgrade`, `Connection`, `Sec-WebSocket-Key`, `Sec-WebSocket-Version` and `Sec-WebSocket-Extensions`
itself. One in the file is not sent, and the run and lint both say so. Name the protocols you offer in
`Sec-WebSocket-Protocol`; a server that picks one you did not offer fails the handshake.

| Setting                     | Default | What it does                                                                            |
| --------------------------- | ------- | --------------------------------------------------------------------------------------- |
| `settings.handshakeTimeout` | `0`     | milliseconds the handshake may take, redirects included. `0` leaves `--timeout-request` |
| `settings.maxPayload`       | `10`    | the largest message to take, in MB. `0` is 256 MB                                       |
| `settings.strictSSL`        | `true`  | `false` skips the check of the server's certificate                                     |
| `settings.retryCount`       | `0`     | not honoured: preman does not connect again, because that would hide a lost connection  |

## The messages

Each saved message is a file of its own, in the folder `messages` names:

```yaml
$kind: websocket-message
name: Subscribe
contentType: json
content: |-
  {
    // every status of one order
    "subscribe": "orders",
    "orderId": "{{order_id}}"
  }
```

| `contentType`         | Sent as                                                             |
| --------------------- | ------------------------------------------------------------------- |
| `text`, `xml`, `html` | a text message, as written                                          |
| `json`                | a text message, with its comments blanked out by spaces             |
| `hex`, `base64`       | a binary message of those bytes. Spaces and line breaks are ignored |

`{{variables}}` are filled in every one of them. `json` is not checked: what is written is what is sent.

**A run sends only the messages listed in `preman.send`**, by name and in that order, without waiting for an answer
in between. With nothing listed it only listens, and the output says `sent 0`. A name that no message has, or that
two have, is an error that lists the candidates, before anything is sent.

A copied request gets messages of its own, and a moved or deleted one takes its messages with it. They stay where
they are when another request uses them too, or may because its file does not read, and when they are behind a link.

A folder or a collection cannot be deleted while a request outside it uses the messages in it. A request file that
preman cannot read may use them, so it stops the delete too, and a move or a rename; the error names it.

## When a run ends

Most servers never close, so a run ends at the first of these:

| What                                                                                                       | Default                     | `endedBy`   |
| ---------------------------------------------------------------------------------------------------------- | --------------------------- | ----------- |
| `stopAfter.maxMessages` received                                                                           | none                        | `messages`  |
| `stopAfter.idleMs` without a message in either direction                                                   | `2000`                      | `idle`      |
| `stopAfter.maxDurationMs` open                                                                             | `30000`, at most 30 minutes | `time`      |
| the server closes, or the connection is lost                                                               |                             | `server`    |
| <kbd>Ctrl</kbd>+<kbd>C</kbd>                                                                               |                             | `cancelled` |
| `Disconnect` in the desktop app                                                                            |                             | `user`      |
| the server sends what cannot be taken: a message over `maxPayload`, text that is not UTF-8, a broken frame |                             | `error`     |

preman then closes with 1000 and waits up to a second for the server's answer. After an `error` it closes with 1009,
1007 or 1002 instead.

A connection opened in the desktop app has none of the `stopAfter` limits: it stays open until you disconnect, the
server closes, or the window leaves the workspace. It sends what you send by hand, and not the listed messages.

- Every listed message is sent, even when the server has already sent `maxMessages`. What arrives meanwhile is not
  kept.
- The silence is counted once everything is sent. Pings are answered, and are neither messages nor a break in the
  silence.
- `--timeout-request` covers the handshake and the session. When it is what ends an open session, the run warns and
  `endedBy` is `time`.
- A cancelled run passes with a warning, which also counts the messages that were not sent.
- When messages were sent and none came back, the run still passes, with a warning. A server slower than two seconds
  needs a longer `idleMs`.

## From the terminal

```console
$ preman run "orders/Order Updates" -e local
orders/Order Updates  →  WS /echo
target ws://localhost:8765 [plaintext] (request url) · protocol orders.v1
{
  "action": "subscribe",
  "orderId": "1001"
}
binary, shown as base64:
AQL/

✓ 1000 · sent 2, received 2 4ms
ended by messages
```

Messages print as they arrive: a JSON object or array laid out, other text as it is, bytes as base64. `--verbose`
adds the messages sent, with `↑ sent` and `↓ received` above each, and the headers. Control characters from
the server or a script are printed as text, such as `\u001b`, also when the output goes to a pipe or a file;
`--json` holds each message exactly as it came. [Control characters](cli.md#control-characters) has the rest.

`--json` holds `messages`, `sent`, `received`, `leftOut`, `close` and any `warnings`. The newest 10,000 messages that
fit in 10 MiB are kept, as for a [gRPC stream](../reference.md#streaming-methods).

## Scripts and tests

`beforeRequest` runs before the handshake, `onMessage` once for each message received, and `afterResponse` once at the
end. On a collection or folder they are `websocket:beforeRequest`, `websocket:onMessage` and
`websocket:afterResponse`; its `http:` scripts do not run for a WebSocket request.

```js
pm.test("two updates came", () => {
  pm.expect(pm.response.json().map((update) => update.status)).to.eql(["PAID", "SENT"]);
  pm.expect(pm.response.close.endedBy).to.equal("messages");
});
```

| In a script                       | Is                                                                                            |
| --------------------------------- | --------------------------------------------------------------------------------------------- |
| `pm.message.data`, in `onMessage` | the message: read when it is a JSON object or array, else its text; base64 for bytes          |
| `pm.message.type`, in `onMessage` | `text` or `binary`                                                                            |
| `pm.response.messages`            | those messages, by `.idx(0)`, `.count()` or `.all()`; in `onMessage` only the one it runs for |
| `pm.response.json()`              | the `data` of each message, as a list                                                         |
| `pm.response.close`               | `{code, reason, endedBy}`, in `afterResponse`                                                 |
| `pm.response.code`                | `101`, or the status of a server that refused, with its body in `pm.response.text()`          |

Nothing is read while a script runs, and that time is not silence. A script cannot send a message or end the run.

## In Postman

Postman opens these files and knows nothing of three keys: `preman`, `auth` and `scripts`. It ignores them and **may
drop them when it saves the file**. Lint warns about the request's own `auth` and `scripts`; on the collection or a
folder they are safe.

## Exit codes

| Code | When                                                                                                                                                                                               |
| ---- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `0`  | the run ended by itself, or the server closed with 1000, 1001 or no code                                                                                                                           |
| `1`  | the url, a limit, a message or its name is wrong, or a variable has no value; nothing was sent                                                                                                     |
| `2`  | no connection, TLS failed, the handshake took too long, the connection was lost without a close, an `error`, a header is not valid, or a message was not sent before the end, unless you cancelled |
| `3`  | the server refused the handshake, or closed with any other code                                                                                                                                    |
| `4`  | the session was fine and a `pm.test` failed                                                                                                                                                        |

## What it does not do

There is no compression, no proxy and no WebSocket over HTTP/2. Socket.IO is another protocol, and preman skips its
requests. [`preman copy`](import-and-copy.md) prints one as a `wscat` command and `preman import` reads
one. [`preman migrate`](migrate.md) brings the requests over and leaves their saved messages in Postman.
